// SPDX-License-Identifier: AGPL-3.0-only
//! The plugin's whole interface on Windows: one standard button in the host's window. Also a
//! way for other threads to have something done on the thread of the user interface.

use std::ffi::{OsString, c_void};
use std::marker::PhantomData;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::Foundation::{
    ERROR_CANNOT_FIND_WND_CLASS, GetLastError, HMODULE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{COLOR_3DFACE, CreateFontIndirectW, DeleteObject, HFONT};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, SystemParametersInfoForDpi};
#[cfg(not(test))]
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_RETURN, VK_SPACE};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// What a press of the button does. It receives the window to attach dialogs to.
pub type OnPress<'a> = Rc<dyn Fn(*mut c_void) + 'a>;

/// Tells the container to run the press. It is posted, so that a dialog never opens inside the
/// keyboard hook.
const PRESSED: u32 = WM_APP + 1;

const WIDTH: i32 = 280;
const HEIGHT: i32 = 72;
const MARGIN: i32 = 16;

/// The size to ask the host for, in pixels.
pub fn size() -> (i32, i32) {
    // SAFETY: no arguments, no preconditions.
    let dpi = unsafe { GetDpiForSystem() } as i32;
    (WIDTH * dpi / 96, HEIGHT * dpi / 96)
}

/// Tells the user about a problem in a standard message box.
pub fn tell(owner: *mut c_void, problem: &str) {
    let (text, title) = (wide(problem), wide(crate::NAME));
    // SAFETY: both strings end in zero and outlive the call.
    unsafe { MessageBoxW(owner, text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
}

/// The file this library was loaded from.
pub fn library_path() -> PathBuf {
    let mut path = vec![0u16; 32_768];
    // SAFETY: the buffer is as long as stated.
    let len = unsafe { GetModuleFileNameW(this_module(), path.as_mut_ptr(), path.len() as u32) };
    OsString::from_wide(&path[..len as usize]).into()
}

/// A text in the part of the registry that is for all users, and that only administrators change.
pub fn machine_setting(key: &str, value: &str) -> Option<String> {
    let (key, value) = (wide(key), wide(value));
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: the names end with 0, and the buffer is as long as stated. The function ends the text
    // with 0 itself, and fails if it does not fit.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let len = text.iter().position(|c| *c == 0)?;
    (result == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&text[..len]))
}

/// Runs a function on the thread that created it, whenever its [`Waker`] is used.
pub struct Messenger<'a>(Container<'a>);

impl<'a> Messenger<'a> {
    pub fn new(wake_up: impl Fn() + 'a) -> Option<Self> {
        // SAFETY: the parent is the one for windows that only receive messages.
        unsafe { Container::new(HWND_MESSAGE, 0, (0, 0), Rc::new(move |_| wake_up())) }.map(Self)
    }

    pub fn waker(&self) -> Waker {
        Waker(self.0.window as isize)
    }
}

/// Wakes a [`Messenger`] from any thread, without waiting. Does nothing once it is gone.
#[derive(Clone, Copy)]
pub struct Waker(isize);

impl Waker {
    pub fn wake(self) {
        // SAFETY: a stale handle makes the call fail, nothing else.
        unsafe { PostMessageW(self.0 as HWND, PRESSED, 0, 0) };
    }
}

/// A window of our class. Dropping it removes it.
struct Container<'a> {
    window: HWND,
    on_press: *mut OnPress<'a>,
    class: Vec<u16>,
    module: HMODULE,
    _lifetime: PhantomData<OnPress<'a>>,
}

impl<'a> Container<'a> {
    /// # Safety
    /// `parent` is a window of the calling thread, or stands for none.
    unsafe fn new(
        parent: HWND,
        style: WINDOW_STYLE,
        (width, height): (i32, i32),
        on_press: OnPress<'a>,
    ) -> Option<Self> {
        let module = this_module();
        // Each copy of the library needs a class of its own, since the class points to its code.
        let class = wide(&format!("TonalAlloyShell{module:p}"));
        let on_press = Box::into_raw(Box::new(on_press));
        // SAFETY: the strings end in zero and outlive the calls; `container_proc` has the
        // signature Windows expects; `parent` is valid by the caller's promise.
        unsafe {
            let class_info = WNDCLASSW {
                lpfnWndProc: Some(container_proc),
                hInstance: module,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_3DFACE + 1) as usize as _,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            let title = wide(crate::NAME);
            let mut window = null_mut();
            // Another thread can remove the class with its last window just before ours is made.
            // No lock: creating a window calls the host, which may come back here.
            for _ in 0..100 {
                // fails when another instance has registered it already, which is fine
                RegisterClassW(&class_info);
                window = CreateWindowExW(
                    // lets the host's Tab key reach the button
                    WS_EX_CONTROLPARENT,
                    class.as_ptr(),
                    title.as_ptr(),
                    style,
                    0,
                    0,
                    width,
                    height,
                    parent,
                    null_mut(),
                    module,
                    null(),
                );
                if !window.is_null() || GetLastError() != ERROR_CANNOT_FIND_WND_CLASS {
                    break;
                }
            }
            if window.is_null() {
                drop(Box::from_raw(on_press));
                return None;
            }
            SetWindowLongPtrW(window, GWLP_USERDATA, on_press as isize);
            Some(Self {
                window,
                on_press,
                class,
                module,
                _lifetime: PhantomData,
            })
        }
    }
}

impl Drop for Container<'_> {
    fn drop(&mut self) {
        // SAFETY: the window goes first, so nothing can read the rest any more. The class
        // stays registered while other instances have windows of it.
        unsafe {
            DestroyWindow(self.window);
            UnregisterClassW(self.class.as_ptr(), self.module);
            drop(Box::from_raw(self.on_press));
        }
    }
}

/// The window with the button. Dropping it removes it.
pub struct ButtonWindow<'a> {
    container: Container<'a>,
    hook: HHOOK,
    /// After the container, since fields are dropped in order.
    font: Font,
}

impl<'a> ButtonWindow<'a> {
    /// Creates the window inside `parent`.
    ///
    /// # Safety
    /// `parent` is a window of the calling thread, and lives as long as the result.
    pub unsafe fn new(parent: *mut c_void, label: &str, on_press: OnPress<'a>) -> Option<Self> {
        // SAFETY: the strings end in zero and outlive the calls; `parent` is valid by the
        // caller's promise.
        unsafe {
            let dpi = GetDpiForWindow(parent).max(96);
            let scaled = |x: i32| x * dpi as i32 / 96;
            let style = WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN;
            let size = (scaled(WIDTH), scaled(HEIGHT));
            let this = Self {
                container: Container::new(parent, style, size, on_press)?,
                hook: SetWindowsHookExW(
                    WH_GETMESSAGE,
                    Some(keyboard_hook),
                    null_mut(),
                    GetCurrentThreadId(),
                ),
                font: Font(message_font(dpi)),
            };
            let (button_class, label) = (wide("BUTTON"), wide(label));
            let button = CreateWindowExW(
                0,
                button_class.as_ptr(),
                label.as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
                scaled(MARGIN),
                scaled(MARGIN),
                scaled(WIDTH - 2 * MARGIN),
                scaled(HEIGHT - 2 * MARGIN),
                this.container.window,
                null_mut(),
                this.container.module,
                null(),
            );
            if button.is_null() {
                return None;
            }
            SendMessageW(button, WM_SETFONT, this.font.0 as WPARAM, 0);
            // The button remembers the procedure it had, which ours passes everything on to.
            let standard = GetWindowLongPtrW(button, GWLP_WNDPROC);
            SetWindowLongPtrW(button, GWLP_USERDATA, standard);
            SetWindowLongPtrW(button, GWLP_WNDPROC, button_proc as *const () as isize);
            Some(this)
        }
    }

    /// Shows or hides the window.
    pub fn set_visible(&self, visible: bool) {
        // SAFETY: a stale handle makes the call fail, nothing else.
        unsafe {
            ShowWindow(
                self.container.window,
                if visible { SW_SHOW } else { SW_HIDE },
            )
        };
    }
}

impl Drop for ButtonWindow<'_> {
    fn drop(&mut self) {
        // SAFETY: our own hook.
        unsafe { UnhookWindowsHookEx(self.hook) };
    }
}

/// A font, which must outlive the windows that use it.
struct Font(HFONT);

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: our own font, and nothing uses it any more.
        unsafe { DeleteObject(self.0) };
    }
}

unsafe extern "system" fn container_proc(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND if (w >> 16) as u32 == BN_CLICKED => {
            // SAFETY: a message to our own window.
            unsafe { PostMessageW(window, PRESSED, 0, 0) };
            0
        }
        PRESSED => {
            // SAFETY: the pointer is set right after creation and valid until the window is
            // destroyed. Cloned, because a dialog may outlive this window.
            let on_press = unsafe {
                (GetWindowLongPtrW(window, GWLP_USERDATA) as *const OnPress<'_>)
                    .as_ref()
                    .cloned()
            };
            if let Some(on_press) = on_press {
                on_press(window);
            }
            0
        }
        WM_SETFOCUS => {
            // the focus belongs to the button, the only thing here
            // SAFETY: plain calls on our own window.
            unsafe {
                let button = GetWindow(window, GW_CHILD);
                if !button.is_null() {
                    SetFocus(button);
                }
            }
            0
        }
        // SAFETY: the arguments Windows gave us.
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

/// Whether Ctrl or Shift is held. Alt makes other messages.
#[cfg(not(test))]
fn modifier_is_down() -> bool {
    // SAFETY: no preconditions.
    unsafe { GetKeyState(VK_CONTROL.into()) < 0 || GetKeyState(VK_SHIFT.into()) < 0 }
}
#[cfg(test)]
use tests::modifier_is_down;

/// Gives the button Space and Enter before the host can take them for shortcuts.
///
/// A host looks at every message before it passes it on. REAPER starts playback at Space even
/// when a plugin's button has the focus, and swallows Enter in a VST3 plugin. This hook runs
/// when the host fetches the message. Keys for other windows, other keys and combinations with
/// Ctrl, Shift or Alt stay with the host.
unsafe extern "system" fn keyboard_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && w == PM_REMOVE as WPARAM {
        // SAFETY: for this kind of hook `l` points to the message being fetched.
        unsafe {
            let message = &mut *(l as *mut MSG);
            let is_key = matches!(message.message, WM_KEYDOWN | WM_KEYUP)
                && [VK_SPACE, VK_RETURN].contains(&(message.wParam as u16));
            let ours = button_proc as *const () as isize;
            if is_key
                && GetWindowLongPtrW(message.hwnd, GWLP_WNDPROC) == ours
                && !modifier_is_down()
            {
                SendMessageW(
                    message.hwnd,
                    message.message,
                    message.wParam,
                    message.lParam,
                );
                message.message = WM_NULL;
            }
        }
    }
    // SAFETY: the arguments Windows gave us.
    unsafe { CallNextHookEx(null_mut(), code, w, l) }
}

/// Makes Enter press the button, which otherwise only dialogs do.
unsafe extern "system" fn button_proc(button: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: the user data holds the button's standard procedure, set before this one.
    unsafe {
        if message == WM_KEYDOWN && w == WPARAM::from(VK_RETURN) {
            // bit 30: the key was already down, so this is only a repeat
            if l & (1 << 30) == 0 {
                let code = (BN_CLICKED << 16) as WPARAM;
                SendMessageW(GetParent(button), WM_COMMAND, code, button as LPARAM);
            }
            return 0;
        }
        let standard: WNDPROC = std::mem::transmute(GetWindowLongPtrW(button, GWLP_USERDATA));
        CallWindowProcW(standard, button, message, w, l)
    }
}

fn message_font(dpi: u32) -> HFONT {
    // SAFETY: the structure has the size it states.
    unsafe {
        let size = size_of::<NONCLIENTMETRICSW>() as u32;
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size,
            ..std::mem::zeroed()
        };
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS,
            size,
            (&raw mut metrics).cast(),
            0,
            dpi,
        );
        CreateFontIndirectW(&metrics.lfMessageFont)
    }
}

fn this_module() -> HMODULE {
    let mut module = null_mut();
    // SAFETY: any address inside this library identifies it.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            container_proc as *const () as *const u16,
            &mut module,
        );
    }
    module
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use windows_sys::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};

    thread_local!(static MODIFIER: Cell<bool> = const { Cell::new(false) });
    /// Stands in for the real keyboard, on which somebody may be typing meanwhile.
    pub fn modifier_is_down() -> bool {
        MODIFIER.get()
    }

    /// Takes this thread to a desktop without the real mouse and keyboard.
    fn leave_the_desktop() {
        const GENERIC_ALL: u32 = 0x1000_0000;
        let name = wide("TonalAlloyTest");
        // SAFETY: the name ends in zero, and this thread has no windows yet.
        unsafe {
            let desktop = CreateDesktopW(name.as_ptr(), null(), null(), 0, GENERIC_ALL, null());
            assert!(SetThreadDesktop(desktop) != 0);
        }
    }

    /// Handles all waiting messages as REAPER does: Space and Enter are the host's, whoever
    /// has the focus. Returns how many of them it took.
    fn run_greedy_host() -> usize {
        let mut taken = 0;
        // SAFETY: an ordinary message loop.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                let key = message.wParam as u16;
                if message.message == WM_KEYDOWN && [VK_SPACE, VK_RETURN].contains(&key) {
                    taken += 1;
                    continue;
                }
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        taken
    }

    #[test]
    fn the_button_is_a_standard_one_and_answers_mouse_and_keyboard() {
        leave_the_desktop();
        let presses = Cell::new(0);
        let (class, title) = (wide("STATIC"), wide("host"));
        // SAFETY: the host window is ours, on this thread, and outlives the button window.
        unsafe {
            let host = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                400,
                200,
                null_mut(),
                null_mut(),
                this_module(),
                null(),
            );
            assert!(!host.is_null());
            let on_press = Rc::new(|_| presses.set(presses.get() + 1));
            // twice, as a host that closes and reopens the editor does
            for _ in 0..2 {
                presses.set(0);
                let ours = ButtonWindow::new(host, "Edit", on_press.clone()).unwrap();
                let button = GetWindow(ours.container.window, GW_CHILD);

                let mut text = [0u16; 32];
                let len = GetClassNameW(button, text.as_mut_ptr(), 32) as usize;
                assert_eq!(String::from_utf16_lossy(&text[..len]), "Button");
                // what a screen reader says
                let len = GetWindowTextW(button, text.as_mut_ptr(), 32) as usize;
                assert_eq!(String::from_utf16_lossy(&text[..len]), "Edit");
                assert!(GetWindowLongPtrW(button, GWL_STYLE) as u32 & WS_TABSTOP != 0);

                SendMessageW(button, BM_CLICK, 0, 0);
                run_greedy_host();
                assert_eq!(presses.get(), 1, "mouse");
                for (key, name) in [(VK_SPACE, "Space"), (VK_RETURN, "Enter")] {
                    let before = presses.get();
                    PostMessageW(button, WM_KEYDOWN, key.into(), 1);
                    // the key repeats while it is held
                    PostMessageW(button, WM_KEYDOWN, key.into(), 1 | 1 << 30);
                    PostMessageW(button, WM_KEYUP, key.into(), 1 | 3 << 30);
                    assert_eq!(run_greedy_host(), 0, "the host took {name}");
                    assert_eq!(presses.get(), before + 1, "{name}");
                }
                // a shortcut such as Shift+Space stays with the host
                MODIFIER.set(true);
                PostMessageW(button, WM_KEYDOWN, VK_SPACE.into(), 1);
                assert_eq!(run_greedy_host(), 1);
                MODIFIER.set(false);
                // a key for the host's own window stays with the host
                PostMessageW(host, WM_KEYDOWN, VK_SPACE.into(), 1);
                assert_eq!(run_greedy_host(), 1);

                drop(ours);
                assert!(GetWindow(host, GW_CHILD).is_null());
            }
            DestroyWindow(host);
        }
    }

    #[test]
    fn another_thread_can_wake_this_one() {
        let woken = Cell::new(0);
        let messenger = Messenger::new(|| woken.set(woken.get() + 1)).unwrap();
        let waker = messenger.waker();
        std::thread::spawn(move || waker.wake()).join().unwrap();
        assert_eq!(woken.get(), 0);
        run_greedy_host();
        assert_eq!(woken.get(), 1);
        drop(messenger);
        waker.wake();
        run_greedy_host();
        assert_eq!(woken.get(), 1);
    }
}
