# SPDX-License-Identifier: AGPL-3.0-only
# Runs the editor with two simulated plugins on a desktop of its own, where it disturbs nobody,
# and reports what a screen reader finds there through UI Automation. Needs Windows PowerShell 5.
#   powershell -ExecutionPolicy Bypass -File tools/editor-check/check.ps1 <editor.exe> <fake_plugin.exe>
param([Parameter(Mandatory)][string]$Editor, [Parameter(Mandatory)][string]$FakePlugin)
$ErrorActionPreference = 'Stop'

Add-Type -ReferencedAssemblies UIAutomationClient, UIAutomationTypes, WindowsBase -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Automation;

public static class Check {
    [DllImport("user32", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateDesktop(string name, IntPtr a, IntPtr b, int flags, uint access, IntPtr c);
    [DllImport("user32", SetLastError = true)] static extern bool SetThreadDesktop(IntPtr d);
    [DllImport("user32")] static extern bool CloseDesktop(IntPtr d);
    delegate bool EnumProc(IntPtr w, IntPtr l);
    [DllImport("user32")] static extern bool EnumDesktopWindows(IntPtr d, EnumProc p, IntPtr l);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w, out int pid);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr w, StringBuilder s, int n);
    [DllImport("user32")] static extern bool PostMessage(IntPtr w, uint m, IntPtr a, IntPtr b);
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct StartupInfo {
        public int cb; public string r1, desktop, title; public int x, y, w, h, cx, cy, fill, flags;
        public short show, r2; public IntPtr r3, i, o, e;
    }
    [StructLayout(LayoutKind.Sequential)] struct ProcessInfo { public IntPtr p, t; public int pid, tid; }
    [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcess(string app, StringBuilder line, IntPtr a, IntPtr b, bool inherit,
        uint flags, IntPtr env, string dir, ref StartupInfo si, out ProcessInfo pi);

    [StructLayout(LayoutKind.Sequential)] struct GuiInfo {
        public int cb, flags; public IntPtr active, focus, capture, menu, move, caret; public int l, t, r, b;
    }
    [DllImport("user32")] static extern bool GetGUIThreadInfo(uint thread, ref GuiInfo i);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr w, StringBuilder s, int n);

    // the window that keys go to; UI Automation knows the focus of the visible desktop only
    static IntPtr Focus(IntPtr window) {
        int pid; var info = new GuiInfo(); info.cb = Marshal.SizeOf(info);
        GetGUIThreadInfo(GetWindowThreadProcessId(window, out pid), ref info);
        return info.focus;
    }

    delegate bool ChildProc(IntPtr w, IntPtr l);
    [DllImport("user32")] static extern bool EnumChildWindows(IntPtr p, ChildProc f, IntPtr l);
    static string Class(IntPtr w) { var s = new StringBuilder(100); GetClassName(w, s, 100); return s.ToString(); }

    const string Name = "TonalAlloyCheck";
    static IntPtr desktop;

    static Process Start(string exe, string args) {
        var si = new StartupInfo { desktop = Name };
        si.cb = Marshal.SizeOf(si);
        ProcessInfo pi;
        if (!CreateProcess(exe, new StringBuilder("\"" + exe + "\" " + args), IntPtr.Zero, IntPtr.Zero, false, 0,
                IntPtr.Zero, null, ref si, out pi)) throw new System.ComponentModel.Win32Exception();
        started[pi.pid] = pi.p;
        return Process.GetProcessById(pi.pid);
    }

    // .NET only knows the exit codes of what it has started itself
    static readonly Dictionary<int, IntPtr> started = new Dictionary<int, IntPtr>();
    [DllImport("kernel32")] static extern bool GetExitCodeProcess(IntPtr process, out uint code);
    static string ExitCode(Process process) {
        uint code;
        return GetExitCodeProcess(started[process.Id], out code) ? "0x" + code.ToString("X") : "unknown";
    }

    static IntPtr Window(int process, string title) {
        IntPtr found = IntPtr.Zero;
        EnumDesktopWindows(desktop, (w, l) => {
            int pid; GetWindowThreadProcessId(w, out pid);
            var text = new StringBuilder(200); GetWindowText(w, text, 200);
            if (pid == process && IsWindowVisible(w) && text.ToString() == title) { found = w; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    static T Until<T>(string what, Func<T> f) where T : class {
        var watch = Stopwatch.StartNew();
        while (watch.ElapsedMilliseconds < 8000) {
            try { var x = f(); if (x != null) return x; } catch (ElementNotAvailableException) { }
            Thread.Sleep(30);
        }
        throw new Exception("timed out: " + what);
    }

    static string Value(AutomationElement e) {
        object p;
        if (e.TryGetCurrentPattern(ValuePattern.Pattern, out p)) return " = \"" + ((ValuePattern)p).Current.Value + "\"";
        if (e.TryGetCurrentPattern(TogglePattern.Pattern, out p)) return " = " + ((TogglePattern)p).Current.ToggleState;
        if (e.TryGetCurrentPattern(SelectionItemPattern.Pattern, out p)) return ((SelectionItemPattern)p).Current.IsSelected ? " (selected)" : "";
        return "";
    }

    static void Dump(AutomationElement e, int depth, Action<string> log) {
        var c = e.Current;
        var type = c.ControlType.ProgrammaticName.Replace("ControlType.", "");
        if (!c.IsOffscreen && type != "Thumb" && type != "ScrollBar")
            log(new string(' ', 2 * depth) + type + " \"" + c.Name + "\"" + Value(e)
                + (c.IsKeyboardFocusable ? " [focusable]" : "") + (c.IsEnabled ? "" : " [disabled]"));
        if (type == "MenuBar" || type == "TitleBar") return;
        for (var x = TreeWalker.ControlViewWalker.GetFirstChild(e); x != null; x = TreeWalker.ControlViewWalker.GetNextSibling(x))
            Dump(x, depth + 1, log);
    }

    static AutomationElement Find(AutomationElement root, ControlType type, string name) {
        foreach (AutomationElement e in root.FindAll(TreeScope.Descendants, new AndCondition(
                new PropertyCondition(AutomationElement.ControlTypeProperty, type),
                new PropertyCondition(AutomationElement.NameProperty, name))))
            if (!e.Current.IsOffscreen) return e;
        return null;
    }

    static List<string> Rows(AutomationElement root) {
        var rows = new List<string>();
        foreach (AutomationElement e in root.FindAll(TreeScope.Descendants,
                new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.ListItem)))
            if (!e.Current.IsOffscreen) rows.Add(e.Current.Name);
        return rows;
    }

    [DllImport("user32")] static extern IntPtr SendMessage(IntPtr w, uint m, IntPtr a, IntPtr b);
    static long Selection(IntPtr edit) { return SendMessage(edit, 0xB0, IntPtr.Zero, IntPtr.Zero).ToInt64(); }

    [DllImport("user32", CharSet = CharSet.Unicode)] static extern IntPtr SendMessage(IntPtr w, uint m, IntPtr a, StringBuilder text);

    // the entry that a box shows. UI Automation does not tell for these
    static string Chosen(AutomationElement root, string name) {
        var box = (IntPtr)Find(root, ControlType.ComboBox, name).Current.NativeWindowHandle;
        var text = new StringBuilder(200);
        SendMessage(box, 0x148, SendMessage(box, 0x147, IntPtr.Zero, IntPtr.Zero), text);
        return text.ToString();
    }

    static string Stop(IntPtr w) {
        var c = AutomationElement.FromHandle(w).Current;
        return c.ControlType.ProgrammaticName.Replace("ControlType.", "") + " \"" + c.Name + "\"";
    }

    // everything the Tab key reaches, from the list until it comes back there
    static List<string> TabStops(IntPtr window) {
        PostMessage(window, 0x111, (IntPtr)6113, IntPtr.Zero); // Band List
        Thread.Sleep(300);
        var first = Focus(window); var now = first;
        var stops = new List<string>();
        do {
            stops.Add(Stop(now));
            var before = now;
            Key(before, 9, false);
            Until("Tab moves on from " + Stop(before), () => {
                var w = Focus(window); if (w == before || w == IntPtr.Zero) return null; now = w; return ""; });
        } while (now != first && stops.Count < 50);
        return stops;
    }

    static void Key(IntPtr window, int key, bool up) {
        Hold(false, false);
        Post(window, key, up);
    }

    // what the editor takes for the held keys, whatever is held on the real keyboard. It works
    // while Share connects the two threads, and is lost when they part.
    static void Hold(bool shift, bool ctrl) {
        var keys = new byte[256];
        if (shift) keys[0x10] = keys[0xA0] = 0x80;
        if (ctrl) keys[0x11] = keys[0xA2] = 0x80;
        SetKeyboardState(keys);
    }

    static void Share(IntPtr window) {
        int pid;
        if (!AttachThreadInput(GetCurrentThreadId(), GetWindowThreadProcessId(window, out pid), true))
            throw new Exception("no shared keyboard state");
    }

    static void Post(IntPtr window, int key, bool up) {
        PostMessage(window, 0x100, (IntPtr)key, (IntPtr)1);
        if (up) PostMessage(window, 0x101, (IntPtr)key, unchecked((IntPtr)(int)0xC0000001));
    }

    [DllImport("user32")] static extern bool AttachThreadInput(uint a, uint b, bool attach);
    [DllImport("user32")] static extern bool SetKeyboardState(byte[] keys);
    [DllImport("kernel32")] static extern uint GetCurrentThreadId();

    // presses a key while Shift and Ctrl are held, as far as the editor can tell
    static void KeyWith(IntPtr window, int key, bool shift, bool ctrl, string what, Func<bool> done) {
        Hold(shift, ctrl);
        Post(Focus(window), key, true);
        Until(what, () => done() ? "" : null);
        Hold(false, false);
    }

    // goes to a button with the Tab key, from the list, and presses it with Space
    static void Press(IntPtr window, string name) {
        PostMessage(window, 0x111, (IntPtr)6113, IntPtr.Zero); // Band List
        Until("the list", () => Stop(Focus(window)) == "List \"Bands\"" ? "" : null);
        for (int i = 0; i < 3 && Stop(Focus(window)) != "Button \"" + name + "\""; i++) {
            var before = Focus(window);
            Key(before, 9, false);
            Until("Tab to " + name, () => { var w = Focus(window); return w != before && w != IntPtr.Zero ? "" : null; });
        }
        if (Stop(Focus(window)) != "Button \"" + name + "\"") throw new Exception("Tab does not reach " + name);
        Key(Focus(window), 32, true);
    }

    // types a path into a file dialog and confirms it; returns the name it proposed
    static string ChooseFile(int process, string title, string path) {
        var dialog = IntPtr.Zero;
        Until("the dialog " + title, () => (dialog = Window(process, title)) != IntPtr.Zero ? "" : null);
        var root = AutomationElement.FromHandle(dialog);
        var name = Until("the file name", () => root.FindFirst(TreeScope.Descendants, new AndCondition(
            new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.Edit),
            new OrCondition(new PropertyCondition(AutomationElement.AutomationIdProperty, "1148"),
                            new PropertyCondition(AutomationElement.AutomationIdProperty, "1001")))));
        var value = (ValuePattern)name.GetCurrentPattern(ValuePattern.Pattern);
        // a slow machine fills in the name after the dialog appears, over what is typed too early
        if (name.Current.AutomationId == "1001") Until("a proposed name", () => value.Current.Value != "" ? "" : null);
        Thread.Sleep(500);
        var proposed = value.Current.Value;
        // typed key by key: a name that is only set is shown, but not accepted by every Windows
        var edit = (IntPtr)name.Current.NativeWindowHandle;
        if (edit == IntPtr.Zero) value.SetValue(path);
        else {
            SendMessage(edit, 0xB1, IntPtr.Zero, (IntPtr)(-1)); // select all
            foreach (var c in path) PostMessage(edit, 0x102, (IntPtr)c, (IntPtr)1);
        }
        Until("the typed name, not " + value.Current.Value, () => value.Current.Value == path ? "" : null);
        PostMessage(dialog, 0x111, (IntPtr)1, IntPtr.Zero); // OK
        Until("the dialog closes", () => Window(process, title) != dialog ? "" : null);
        return proposed;
    }

    // reads a message and closes it
    static string Message(int process, string title) {
        var box = IntPtr.Zero;
        Until("the message " + title, () => (box = Window(process, title)) != IntPtr.Zero ? "" : null);
        var text = Until("its text", () => {
            var all = "";
            foreach (AutomationElement e in AutomationElement.FromHandle(box).FindAll(TreeScope.Descendants,
                    new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.Text))) all += e.Current.Name + " ";
            return all == "" ? null : all; });
        PostMessage(box, 0x10, IntPtr.Zero, IntPtr.Zero);
        Until("the message closes", () => Window(process, title) == IntPtr.Zero ? "" : null);
        return text;
    }

    static void Expect(string what, bool ok, Action<string> log, ref int failures) {
        log((ok ? "ok      " : "FAILED  ") + what);
        if (!ok) failures++;
    }

    static int Body(string editorPath, string pluginPath, Action<string> log) {
        int failures = 0;
        Process editor = null;
        var plugin = new Process();
        var edits = new List<string>();
        try {
            plugin.StartInfo = new ProcessStartInfo(pluginPath, "2:Drums 1:Vocals") {
                UseShellExecute = false, RedirectStandardInput = true, RedirectStandardOutput = true, CreateNoWindow = true };
            plugin.OutputDataReceived += (s, a) => { if (a.Data != null) lock (edits) edits.Add(a.Data); };
            Func<string, bool> said = x => { lock (edits) return edits.Contains(x); };
            var about = FileVersionInfo.GetVersionInfo(editorPath);
            Expect("the program says what it is: " + about.FileDescription + " " + about.ProductVersion + ", " + about.CompanyName, about.ProductName == "Tonal Alloy"
                && about.FileDescription == "Tonal Alloy Editor" && about.ProductVersion != null && about.FileVersion.StartsWith(about.ProductVersion), log, ref failures);
            editor = Start(editorPath, "1");
            var handle = IntPtr.Zero;
            Until("window", () => (handle = Window(editor.Id, "Tonal Alloy")) != IntPtr.Zero ? "" : null);
            var root = AutomationElement.FromHandle(handle);
            Share(handle);
            Until("waiting text", () => Find(root, ControlType.Edit, "Status") ?? Find(root, ControlType.Document, "Status"));
            Expect("without plugins it says what to do", true, log, ref failures);

            plugin.Start(); plugin.BeginOutputReadLine();
            Until("two tabs", () => Find(root, ControlType.TabItem, "2: Drums") != null && Find(root, ControlType.TabItem, "1: Vocals") != null ? "" : null);
            var tabs = new List<string>();
            foreach (AutomationElement e in root.FindAll(TreeScope.Descendants, new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.TabItem)))
                tabs.Add(e.Current.Name);
            Expect("tabs in track order: " + string.Join(" | ", tabs), string.Join("|", tabs) == "1: Vocals|2: Drums", log, ref failures);
            object pattern;
            Find(root, ControlType.TabItem, "2: Drums").TryGetCurrentPattern(SelectionItemPattern.Pattern, out pattern);
            Expect("the instance asked for is shown", ((SelectionItemPattern)pattern).Current.IsSelected, log, ref failures);
            Until("rows", () => Rows(root).Count == 2 ? "" : null);
            Expect("rows: " + string.Join(" | ", Rows(root)), Rows(root)[0] == "1: High Pass, 80 Hz, Q 0.71"
                && Rows(root)[1] == "2: Bell, 2.5 kHz, -3.5 dB, Q 0.71", log, ref failures);

            log(""); log("What a screen reader finds:");
            Dump(root, 0, log); log("");

            Expect("a high pass has no gain", !Find(root, ControlType.Slider, "Gain").Current.IsEnabled, log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)6104, IntPtr.Zero); // Add Band
            Until("a third row", () => Rows(root).Count == 3 ? "" : null);
            Expect("a new band: " + Rows(root)[2], Rows(root)[2] == "3: Bell, 1 kHz, 0 dB, Q 0.71", log, ref failures);
            Until("the plugin hears of it", () => said("Drums: Band 3 State = On") ? "" : null);
            var slider = Find(root, ControlType.Slider, "Frequency");
            Expect("the new band is the one being edited", Value(slider).Contains("1000.000 Hz"), log, ref failures);
            // Enter goes from the list to the settings. It matters below, too: the list never sends
            // the row that has the focus again, so that it is not read twice.
            log("        focus before Enter: " + Class(Focus(handle)));
            Key(Focus(handle), 13, false);
            Until("Enter leaves the list", () => Class(Focus(handle)) == "ComboBox" ? "" : null);
            Expect("Enter goes to the settings of the band", true, log, ref failures);
            ((ValuePattern)slider.GetCurrentPattern(ValuePattern.Pattern)).SetValue("123.4");
            Until("the list follows", () => Rows(root)[2].Contains("123.4 Hz") ? "" : null);
            Until("the plugin follows", () => said("Drums: Band 3 Frequency = 123.4") && said("Drums: end Band 3 Frequency") ? "" : null);
            Expect("an exact frequency arrives, as one gesture", true, log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)6107, IntPtr.Zero); // Bypass
            Until("bypassed", () => Rows(root)[2].EndsWith("bypassed") ? "" : null);
            for (int i = 0; i < 3; i++) PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
            Until("three times undone", () => Rows(root).Count == 2 ? "" : null);
            Expect("undo takes back bypass, frequency and the band", true, log, ref failures);

            PostMessage(handle, 0x111, (IntPtr)6115, IntPtr.Zero); // Next Band
            foreach (var step in new[] { new { name = "Frequency", small = 10.0, large = 100.0, at = new[] { "45", "990", "1000", "12000" } },
                                         new { name = "Q", small = 0.1, large = 1.0, at = new[] { "0.05", "0.95", "1", "12" } } }) {
                var s = Find(root, ControlType.Slider, step.name);
                var range = (RangeValuePattern)s.GetCurrentPattern(RangeValuePattern.Pattern);
                foreach (var at in step.at) {
                    ((ValuePattern)s.GetCurrentPattern(ValuePattern.Pattern)).SetValue(at);
                    Expect("steps of " + step.name + " at " + at, range.Current.Value == double.Parse(at, System.Globalization.CultureInfo.InvariantCulture)
                        && range.Current.SmallChange == step.small && range.Current.LargeChange == step.large, log, ref failures);
                }
            }
            PostMessage(handle, 0x111, (IntPtr)6113, IntPtr.Zero); // Band List
            Until("the list", () => Stop(Focus(handle)) == "List \"Bands\"" ? "" : null);
            for (int i = 0; i < 6 && Stop(Focus(handle)) != "Slider \"Frequency\""; i++) {
                var before = Focus(handle); Key(before, 9, false);
                Until("Tab", () => { var w = Focus(handle); return w != before && w != IntPtr.Zero ? "" : null; });
            }
            var hz = Find(root, ControlType.Slider, "Frequency");
            ((ValuePattern)hz.GetCurrentPattern(ValuePattern.Pattern)).SetValue("1000");
            const int up = 0x26, down = 0x28, pageUp = 0x21, pageDown = 0x22;
            foreach (var k in new[] {
                    new { key = up, shift = true, ctrl = true, to = "1000.100 Hz" }, new { key = up, shift = true, ctrl = false, to = "1001.100 Hz" },
                    new { key = up, shift = false, ctrl = false, to = "1011.100 Hz" }, new { key = pageUp, shift = false, ctrl = false, to = "1111.100 Hz" },
                    new { key = pageUp, shift = true, ctrl = false, to = "2111.100 Hz" }, new { key = pageDown, shift = true, ctrl = false, to = "1111.100 Hz" },
                    new { key = pageDown, shift = false, ctrl = false, to = "1011.100 Hz" }, new { key = down, shift = false, ctrl = false, to = "1001.100 Hz" },
                    new { key = down, shift = true, ctrl = false, to = "1000.100 Hz" }, new { key = down, shift = true, ctrl = true, to = "1000.000 Hz" } })
                KeyWith(handle, k.key, k.shift, k.ctrl, "a key to " + k.to + ", not" + Value(hz), () => Value(hz) == " = \"" + k.to + "\"");
            Expect("five sizes of steps, up and back down to 1000 Hz", true, log, ref failures);
            KeyWith(handle, 13, false, false, "Enter opens the number", () => Class(Focus(handle)) == "Edit");
            var all = Selection(Focus(handle));
            KeyWith(handle, up, true, false, "Shift selects in the number", () => Selection(Focus(handle)) != all);
            KeyWith(handle, 27, false, false, "Escape closes the number", () => Class(Focus(handle)) != "Edit");
            Expect("while a number is typed, Shift does not move the slider", Value(hz) == " = \"1000.000 Hz\"", log, ref failures);
            // from a slider, since the list never rewrites the row that has the focus
            Until("the slider has the focus", () => Stop(Focus(handle)) == "Slider \"Frequency\"" ? "" : null);
            const int f6 = 0x75;
            Func<string, string, bool> shows = (row, box) => Rows(root)[1].EndsWith("soloed") == (row == "2") && Rows(root)[0].EndsWith("soloed") == (row == "1")
                && Chosen(root, "Solo") == box;
            Func<string> last = () => { lock (edits) return edits.FindLast(x => x.Contains("solo")); };
            KeyWith(handle, f6, false, false, "F6 solos", () => last() == "Drums: solo Range(1)" && shows("2", "Range of the band"));
            PostMessage(handle, 0x111, (IntPtr)6114, IntPtr.Zero); // Previous Band
            Until("the box is for the selected band", () => shows("2", "Off") ? "" : null);
            KeyWith(handle, f6, false, false, "F6 moves the solo", () => last() == "Drums: solo Range(0)" && shows("1", "Range of the band"));
            KeyWith(handle, f6, false, false, "F6 ends the solo", () => last() == "Drums: no solo" && shows("", "Off"));
            Expect("F6 solos a band, moves to another and ends", true, log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)6115, IntPtr.Zero); // Next Band

            const int dynamics = 6116;
            Func<string, bool> has = name => Find(root, ControlType.Slider, name) != null;
            Expect("without dynamics their settings are hidden", !has("Target gain") && !has("Attack"), log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)dynamics, IntPtr.Zero);
            Until("the plugin hears of the dynamics", () => said("Drums: Band 2 Dynamics = On") && said("Drums: Band 2 Target Gain = -9.50") ? "" : null);
            Until("the settings appear", () => has("Target gain") && has("Attack") && has("Threshold offset") ? "" : null);
            Expect("with automatic thresholds no manual one is shown", !has("Threshold") && !has("Detector frequency"), log, ref failures);
            Expect("a band is not spectral at first", !has("Spectral threshold") && !has("Spectral width"), log, ref failures);
            var dynamicStops = TabStops(handle);
            Expect("Tab reaches the dynamics: " + string.Join(", ", dynamicStops), dynamicStops.Contains("Slider \"Attack\"")
                && dynamicStops.Contains("ComboBox \"Detector channels\"") && dynamicStops.Contains("ComboBox \"Detector link\"") && dynamicStops.Contains("ComboBox \"Spectral dynamics\"") && !dynamicStops.Exists(x => x.StartsWith("Pane")), log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)6113, IntPtr.Zero); // Band List
            Until("the list", () => Stop(Focus(handle)) == "List \"Bands\"" ? "" : null);
            for (int i = 0; i < 40 && Stop(Focus(handle)) != "ComboBox \"Spectral dynamics\""; i++) {
                var from = Focus(handle); Key(from, 9, false);
                Until("Tab", () => { var w = Focus(handle); return w != from && w != IntPtr.Zero ? "" : null; });
            }
            Key(Focus(handle), down, true);
            Until("spectral settings instead of the others", () => said("Drums: Band 2 Spectral Dynamics = On") && has("Spectral threshold") && has("Spectral width")
                && has("Target gain") && !has("Threshold offset") && Find(root, ControlType.ComboBox, "Linear phase resolution") != null ? "" : null);
            Expect("the focus stays on spectral dynamics", Stop(Focus(handle)) == "ComboBox \"Spectral dynamics\"", log, ref failures);
            Expect("the row: " + Rows(root)[1], Rows(root)[1].Contains("spectral to -9.5 dB"), log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
            Until("spectral dynamics are undone", () => !has("Spectral threshold") && has("Threshold offset") && Find(root, ControlType.ComboBox, "Linear phase resolution") == null ? "" : null);
            Expect("spectral dynamics, and undone", true, log, ref failures);
            Until("the movement of the gain is shown", () => Find(root, ControlType.Text, "Gain moves by -3.2 dB"));
            foreach (var k in new[] { new { shift = true, ctrl = false, what = "Detector(1)" }, new { shift = false, ctrl = true, what = "Band(1)" },
                                      new { shift = true, ctrl = true, what = "BandDynamics(1)" } })
                KeyWith(handle, f6, k.shift, k.ctrl, "F6 with modifiers solos " + k.what, () => last() == "Drums: solo " + k.what);
            // those with Alt by their menu items: a message cannot hold Alt down
            var whats = new[] { "BandStatic(1)", "All", "AllDynamics", "AllStatic" };
            for (int i = 0; i < 4; i++) {
                PostMessage(handle, 0x111, (IntPtr)(6120 + i), IntPtr.Zero);
                Until("the menu solos " + whats[i], () => last() == "Drums: solo " + whats[i] ? "" : null);
            }
            Until("the box says what is soloed", () => Chosen(root, "Solo") == "Delta of the equalizer without dynamics" ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)6123, IntPtr.Zero);
            Until("the same item again ends it", () => last() == "Drums: no solo" ? "" : null);
            Expect("eight kinds of solo, and the movement of the gain", true, log, ref failures);
            KeyWith(handle, f6, true, true, "delta of the dynamics", () => last() == "Drums: solo BandDynamics(1)");
            PostMessage(handle, 0x111, (IntPtr)dynamics, IntPtr.Zero);
            Until("without dynamics their delta ends", () => last() == "Drums: no solo" ? "" : null);
            KeyWith(handle, f6, true, false, "no detector to hear", () => !has("Target gain"));
            Expect("a band that is not dynamic has no detector to hear", last() == "Drums: no solo", log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)dynamics, IntPtr.Zero);
            Until("dynamics again", () => has("Target gain") ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)6114, IntPtr.Zero); // Previous Band: a high pass
            Until("a high pass has no dynamics", () => !has("Target gain") ? "" : null);
            Until("but a strength", () => has("Strength") ? "" : null);
            ((ValuePattern)Find(root, ControlType.Slider, "Strength").GetCurrentPattern(ValuePattern.Pattern)).SetValue("37.5");
            Until("the plugin hears of the strength", () => said("Drums: Band 1 Strength = 37.5") ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
            Until("the strength is undone", () => said("Drums: Band 1 Strength = 100.0") ? "" : null);
            Expect("a pass has a strength", true, log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)6115, IntPtr.Zero); // Next Band
            Until("they come back", () => has("Target gain") && !has("Strength") ? "" : null);
            Expect("the row: " + Rows(root)[1], Rows(root)[1].Contains("dynamic to -9.5 dB"), log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)dynamics, IntPtr.Zero);
            Until("the settings are hidden again", () => !has("Target gain") ? "" : null);
            Until("the row forgets them, too", () => { PostMessage(handle, 0x111, (IntPtr)6114, IntPtr.Zero); PostMessage(handle, 0x111, (IntPtr)6115, IntPtr.Zero);
                return !Rows(root)[1].Contains("dynamic") ? "" : null; });

            const int match = 6125, switchSides = 6127;
            Func<string> side = () => Chosen(root, "Setting A or B");
            PostMessage(handle, 0x111, (IntPtr)match, IntPtr.Zero);
            Until("the plugin measures", () => said("Drums: measure true") ? "" : null);
            Until("the loudness is matched", () => { PostMessage(handle, 0x111, (IntPtr)match, IntPtr.Zero); Thread.Sleep(200);
                return said("Drums: Output Gain = -2.50") ? "" : null; });
            PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
            Until("the match is undone", () => said("Drums: Output Gain = 0.00") ? "" : null);
            Expect("the loudness is matched, and undone", true, log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)switchSides, IntPtr.Zero);
            Until("setting B", () => side() == "B" && Rows(root).Count == 2 && said("Drums: keeps A") ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)6104, IntPtr.Zero); // Add Band
            Until("a band in B", () => Rows(root).Count == 3 ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)switchSides, IntPtr.Zero);
            Until("A without it", () => side() == "A" && Rows(root).Count == 2 && said("Drums: keeps B") ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)switchSides, IntPtr.Zero);
            Until("B with it", () => side() == "B" && Rows(root).Count == 3 ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
            Until("B undoes its own change", () => Rows(root).Count == 2 ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)switchSides, IntPtr.Zero);
            Until("back in A", () => side() == "A" ? "" : null);
            Expect("A and B are two settings", true, log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)6115, IntPtr.Zero); // Next Band

            var parallel = Find(root, ControlType.CheckBox, "Parallel form");
            PostMessage(handle, 0x111, (IntPtr)6113, IntPtr.Zero); // Band List
            Until("the list", () => Stop(Focus(handle)) == "List \"Bands\"" ? "" : null);
            for (int i = 0; i < 40 && Stop(Focus(handle)) != "CheckBox \"Parallel form\""; i++) {
                var from = Focus(handle); Key(from, 9, false);
                Until("Tab", () => { var w = Focus(handle); return w != from && w != IntPtr.Zero ? "" : null; });
            }
            Key(Focus(handle), 32, true); // Space
            Until("the plugin hears of the parallel form", () => said("Drums: Parallel Form = On") ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
            Until("the parallel form is undone", () => said("Drums: Parallel Form = Off") && Value(parallel) == " = Off" ? "" : null);
            Expect("the parallel form is switched on, and undone", true, log, ref failures);
            Func<bool> hasResolution = () => Find(root, ControlType.ComboBox, "Linear phase resolution") != null;
            Expect("in minimum phase there is no resolution", !hasResolution() && parallel.Current.IsEnabled, log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)6113, IntPtr.Zero); // Band List
            Until("the list", () => Stop(Focus(handle)) == "List \"Bands\"" ? "" : null);
            for (int i = 0; i < 40 && Stop(Focus(handle)) != "ComboBox \"Phase\""; i++) {
                var from = Focus(handle); Key(from, 9, false);
                Until("Tab", () => { var w = Focus(handle); return w != from && w != IntPtr.Zero ? "" : null; });
            }
            Key(Focus(handle), down, true);
            Until("the plugin hears of linear phase", () => said("Drums: Phase = Linear") ? "" : null);
            Until("the resolution appears", () => hasResolution() && !parallel.Current.IsEnabled ? "" : null);
            Expect("the focus stays on the phase", Stop(Focus(handle)) == "ComboBox \"Phase\"", log, ref failures);
            Expect("the resolution is " + Chosen(root, "Linear phase resolution"), Chosen(root, "Linear phase resolution") == "Medium", log, ref failures);
            const string forDynamics = "Linear phase for dynamic bands";
            for (int i = 0; i < 3 && Stop(Focus(handle)) != "CheckBox \"" + forDynamics + "\""; i++) {
                var from = Focus(handle); Key(from, 9, false);
                Until("Tab", () => { var w = Focus(handle); return w != from && w != IntPtr.Zero ? "" : null; });
            }
            Key(Focus(handle), 32, true); // Space
            Until("the plugin hears of the dynamic bands", () => said("Drums: Linear Phase Dynamics = On") ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
            Until("the dynamic bands are undone", () => said("Drums: Linear Phase Dynamics = Off") ? "" : null);
            Expect("dynamic bands in linear phase, and undone", true, log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
            Until("linear phase is undone", () => said("Drums: Phase = Minimum") && !hasResolution() && Find(root, ControlType.CheckBox, forDynamics) == null && parallel.Current.IsEnabled ? "" : null);
            Expect("linear phase with its resolution, and undone", true, log, ref failures);
            ((ValuePattern)Find(root, ControlType.Slider, "Lookahead").GetCurrentPattern(ValuePattern.Pattern)).SetValue("2.5");
            Until("the plugin hears of the lookahead", () => said("Drums: Lookahead = 2.50") ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
            Until("the lookahead is undone", () => said("Drums: Lookahead = 0.00") ? "" : null);
            Expect("the lookahead is set, and undone", true, log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)6113, IntPtr.Zero); // Band List
            Until("the list", () => Stop(Focus(handle)) == "List \"Bands\"" ? "" : null);
            for (int i = 0; i < 40 && Stop(Focus(handle)) != "ComboBox \"Output channels\""; i++) {
                var from = Focus(handle); Key(from, 9, false);
                Until("Tab", () => { var w = Focus(handle); return w != from && w != IntPtr.Zero ? "" : null; });
            }
            Key(Focus(handle), down, true);
            Until("the plugin hears of the channels", () => said("Drums: Output Channels = Left") ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
            Until("the channels are undone", () => said("Drums: Output Channels = Stereo") && Chosen(root, "Output channels") == "Stereo" ? "" : null);
            Expect("only some channels are let through, and undone", true, log, ref failures);

            var folder = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "tonal-alloy-check-" + Process.GetCurrentProcess().Id);
            System.IO.Directory.CreateDirectory(folder);
            try {
                var file = System.IO.Path.Combine(folder, "My sound.tonalalloy");
                var before = string.Join("|", Rows(root));
                PostMessage(handle, 0x111, (IntPtr)6003, IntPtr.Zero); // Export Preset
                var proposed = ChooseFile(editor.Id, "Export Preset", file);
                try { Until("the file", () => System.IO.File.Exists(file) ? "" : null); }
                catch (Exception) {
                    var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
                    foreach (var place in new[] { folder, Environment.CurrentDirectory, home, home + "\\Documents", home + "\\Desktop" })
                        foreach (var f in System.IO.Directory.GetFiles(place, "*.tonalalloy*")) log("        found " + f);
                    log("        wanted " + file + ", proposed " + proposed);
                    throw;
                }
                Expect("a preset is exported; the name proposed was " + proposed, proposed.StartsWith("Drums"), log, ref failures);
                PostMessage(handle, 0x111, (IntPtr)6106, IntPtr.Zero); // Delete
                Until("one band less", () => Rows(root).Count == 1 ? "" : null);
                PostMessage(handle, 0x111, (IntPtr)6002, IntPtr.Zero); // Import Preset
                ChooseFile(editor.Id, "Import Preset or Curve", file);
                Until("the bands are back", () => string.Join("|", Rows(root)) == before ? "" : null);
                Until("the list has the focus", () => Stop(Focus(handle)) == "List \"Bands\"" ? "" : null);
                Expect("a preset is imported", true, log, ref failures);

                var zl = System.IO.Path.Combine(folder, "Other.json");
                var settings = "";
                foreach (var x in new[] { "filter_status0:2", "freq0:440", "gain0:3", "q0:1", "dynamic_on0:1", "target_gain0:-2", "total_filter_structure:5" })
                    settings += (settings == "" ? "" : ",") + "{\"type\":\"PARAM\",\"properties\":{\"id\":\"" + x.Split(':')[0] + "\",\"value\":" + x.Split(':')[1] + "},\"children\":[]}";
                System.IO.File.WriteAllText(zl, "{\"format\":\"ZLEqualizerPreset\",\"version\":1,\"state\":{\"type\":\"ParaState\",\"properties\":{},\"children\":[{\"type\":\"Para\",\"properties\":{},\"children\":[" + settings + "]}]}}");
                PostMessage(handle, 0x111, (IntPtr)6002, IntPtr.Zero);
                ChooseFile(editor.Id, "Import Preset or Curve", zl);
                var told = Message(editor.Id, "Import Preset or Curve");
                Expect("a preset of ZL Equalizer 2: " + told.Replace('\n', ' '), told.Contains("zero phase"), log, ref failures);
                // the row with the focus, which the list otherwise leaves as it was read
                Until("the focused row is new", () => string.Join("|", Rows(root)) == "1: Bell, 440 Hz, 3 dB, Q 1, dynamic to -2 dB" ? "" : null);
                PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
                Until("undone as one step", () => string.Join("|", Rows(root)) == before ? "" : null);
                Until("the plugin follows", () => said("Drums: Band 2 State = On") ? "" : null);
                Expect("the focused row is read anew, and one undo takes the preset back", true, log, ref failures);

                var curve = System.IO.Path.GetFullPath("crates/curve/tests/files/voice-48000.wav");
                PostMessage(handle, 0x111, (IntPtr)6002, IntPtr.Zero);
                ChooseFile(editor.Id, "Import Preset or Curve", curve);
                var ask = IntPtr.Zero;
                Until("the number of bands", () => (ask = Window(editor.Id, "Number of Bands")) != IntPtr.Zero ? "" : null);
                var offered = Until("the choices", () => { var r = Rows(AutomationElement.FromHandle(ask)); return r.Count > 0 ? r : null; });
                Expect("a curve offers: " + string.Join(" | ", offered), offered.Count >= 5 && offered.Exists(x => x.StartsWith("8 bands: ")), log, ref failures);
                Expect("the list of choices has the focus", Class(Focus(ask)) == "ListBox", log, ref failures);
                Key(Focus(ask), 13, false); // Enter
                Until("eight more bands", () => Rows(root).Count == 10 ? "" : null);
                Until("the list has the focus", () => Stop(Focus(handle)) == "List \"Bands\"" ? "" : null);
                Expect("a curve becomes bands: " + string.Join(" | ", Rows(root)), string.Join("|", Rows(root)).StartsWith(before), log, ref failures);
                PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
                Until("the curve is undone", () => string.Join("|", Rows(root)) == before ? "" : null);
                // where the rest of the check expects to be
                PostMessage(handle, 0x111, (IntPtr)6114, IntPtr.Zero); // Previous Band

                System.IO.File.WriteAllText(zl, "no preset");
                PostMessage(handle, 0x111, (IntPtr)6002, IntPtr.Zero);
                ChooseFile(editor.Id, "Import Preset or Curve", zl);
                told = Message(editor.Id, "Import Preset or Curve");
                Expect("a damaged file: " + told, told.Contains("damaged") && string.Join("|", Rows(root)) == before, log, ref failures);
            } finally { System.IO.Directory.Delete(folder, true); }

            const string find = "Find Band by Frequency";
            var rowsBefore = string.Join("|", Rows(root));
            Func<string, IntPtr> opened = title => { var w = IntPtr.Zero; Until("the dialog " + title, () => (w = Window(editor.Id, title)) != IntPtr.Zero ? "" : null); return w; };
            PostMessage(handle, 0x111, (IntPtr)6004, IntPtr.Zero);
            var prompt = opened(find);
            var number = Until("the number", () => AutomationElement.FromHandle(prompt).FindFirst(TreeScope.Descendants, new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.Edit)));
            ((ValuePattern)number.GetCurrentPattern(ValuePattern.Pattern)).SetValue("60");
            Key(Focus(prompt), 13, false); // Enter
            var found = IntPtr.Zero;
            Until("the bands at 60 Hz", () => (found = Window(editor.Id, find)) != IntPtr.Zero && found != prompt ? "" : null);
            var at60 = Until("the bands", () => { var r = Rows(AutomationElement.FromHandle(found)); return r.Count > 0 ? r : null; });
            Expect("bands at 60 Hz: " + string.Join(" | ", at60), at60.Count == 2 && at60[0] == "-6.2 dB from 1: High Pass, 80 Hz, Q 0.71" && at60[1] == "0 dB from 2: Bell, 1 kHz, -3.5 dB, Q 12", log, ref failures);
            Key(Focus(found), down, true);
            Until("the second band is chosen", () => { foreach (AutomationElement e in AutomationElement.FromHandle(found).FindAll(TreeScope.Descendants, new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.ListItem)))
                if (((SelectionItemPattern)e.GetCurrentPattern(SelectionItemPattern.Pattern)).Current.IsSelected) return e.Current.Name.StartsWith("0 dB") ? "" : null; return null; });
            Key(Focus(found), 13, false); // Enter
            Until("the band is selected", () => Window(editor.Id, find) == IntPtr.Zero && Value(Find(root, ControlType.Slider, "Frequency")).Contains("1000.000 Hz") ? "" : null);
            Until("the list has the focus", () => Stop(Focus(handle)) == "List \"Bands\"" ? "" : null);
            Expect("a band is found by its frequency", true, log, ref failures);
            PostMessage(handle, 0x111, (IntPtr)6005, IntPtr.Zero);
            var choose = opened("Factory Presets");
            var presets = Until("the presets", () => { var r = Rows(AutomationElement.FromHandle(choose)); return r.Count > 0 ? r : null; });
            Expect("factory presets: " + string.Join(" | ", presets), presets.Count >= 10 && presets[0].StartsWith("Duck Music Under a Voice: "), log, ref failures);
            Key(Focus(choose), 13, false); // Enter
            Until("the preset is loaded", () => Rows(root).Count == 1 && Rows(root)[0] == "1: Bell, 2 kHz, 0 dB, Q 0.5, dynamic to -6 dB" && said("Drums: Band 1 Detector Link = Maximum") ? "" : null);
            PostMessage(handle, 0x111, (IntPtr)6100, IntPtr.Zero); // Undo
            Until("the preset is undone", () => string.Join("|", Rows(root)) == rowsBefore ? "" : null);
            Expect("a factory preset is loaded, and undone", true, log, ref failures);

            var stops = TabStops(handle);
            Expect("Tab reaches controls only: " + string.Join(", ", stops), !stops.Exists(x => x.StartsWith("Pane"))
                && stops.Contains("CheckBox \"Parallel form\"") && stops.Contains("Slider \"Lookahead\"")
                && stops.Contains("ComboBox \"Setting A or B\"") && stops.Contains("CheckBox \"Loudness compensation\""), log, ref failures);
            Press(handle, "Add band");
            Until("the button adds a band", () => Rows(root).Count == 3 ? "" : null);
            KeyWith(handle, f6, false, false, "solo of the new band", () => last() == "Drums: solo Range(2)");
            for (int left = 2; left >= 0; left--) {
                Press(handle, "Delete band");
                Until("the button deletes a band", () => Rows(root).Count == left ? "" : null);
            }
            Until("the focus goes to the list", () => Stop(Focus(handle)) == "List \"Bands\"" ? "" : null);
            Until("a deleted band is no longer soloed", () => last() == "Drums: no solo" ? "" : null);
            Expect("buttons add and delete bands", true, log, ref failures);
            stops = TabStops(handle);
            Expect("also without bands: " + string.Join(", ", stops), !stops.Exists(x => x.StartsWith("Pane")), log, ref failures);

            var second = Start(editorPath, "2");
            Expect("a second copy hands over and ends", second.WaitForExit(5000), log, ref failures);
            Until("the other tab", () => { object p; return Find(root, ControlType.TabItem, "1: Vocals").TryGetCurrentPattern(SelectionItemPattern.Pattern, out p)
                && ((SelectionItemPattern)p).Current.IsSelected ? "" : null; });
            Expect("and its instance is shown", true, log, ref failures);

            plugin.Kill();
            Until("waiting again", () => Find(root, ControlType.Edit, "Status") ?? Find(root, ControlType.Document, "Status"));
            Expect("when the plugins are gone, so are their tabs", true, log, ref failures);
            PostMessage(handle, 0x10, IntPtr.Zero, IntPtr.Zero);
            var clock = Stopwatch.StartNew();
            // a crash after the last window has closed would show nowhere else
            var isOver = editor.WaitForExit(30000);
            Expect("it ends without a crash, with code " + ExitCode(editor), isOver && ExitCode(editor) == "0x0", log, ref failures);
            var ended = clock.ElapsedMilliseconds;
            editor = Start(editorPath, "");
            Until("a window, opened again right away", () => (handle = Window(editor.Id, "Tonal Alloy")) != IntPtr.Zero ? "" : null);
            Expect("it ends after " + ended + " ms, and opens again after " + clock.ElapsedMilliseconds, true, log, ref failures);
            PostMessage(handle, 0x10, IntPtr.Zero, IntPtr.Zero);
            Expect("it closes", editor.WaitForExit(30000) && ExitCode(editor) == "0x0", log, ref failures);

            // as a host does it: the plugin is there first, and opens the editor. What is seen first is what a screen reader reads
            plugin = new Process { StartInfo = plugin.StartInfo };
            plugin.OutputDataReceived += (s, a) => { };
            plugin.Start(); plugin.BeginOutputReadLine();
            editor = Start(editorPath, "1");
            Func<string, bool> sees = type => { var yes = false; EnumChildWindows(handle, (w, l) => { if (Class(w).Contains(type) && IsWindowVisible(w)) yes = true; return true; }, IntPtr.Zero); return yes; };
            clock = Stopwatch.StartNew();
            Until("the window for a plugin", () => (handle = Window(editor.Id, "Tonal Alloy")) != IntPtr.Zero ? "" : null);
            var hasTabs = sees("SysTab");
            Expect("the window comes after " + clock.ElapsedMilliseconds + " ms, with the track in it", hasTabs, log, ref failures);
            Until("the list has the focus", () => Stop(Focus(handle)) == "List \"Bands\"" ? "" : null);
            root = AutomationElement.FromHandle(handle);
            Expect("and the instance asked for is shown", ((SelectionItemPattern)Find(root, ControlType.TabItem, "2: Drums").GetCurrentPattern(SelectionItemPattern.Pattern)).Current.IsSelected, log, ref failures);
        } catch (Exception e) {
            failures++; log("FAILED  " + e.Message);
            if (editor != null && !editor.HasExited) log("        focus: " + Class(Focus(Window(editor.Id, "Tonal Alloy"))));
            lock (edits) foreach (var x in edits) log("        plugin: " + x);
            if (editor != null) EnumDesktopWindows(desktop, (w, l) => {
                int pid; GetWindowThreadProcessId(w, out pid);
                var text = new StringBuilder(200); GetWindowText(w, text, 200);
                if (pid == editor.Id && IsWindowVisible(w) && text.ToString() != "Tonal Alloy")
                    try { Dump(AutomationElement.FromHandle(w), 4, log); } catch (Exception x) { log("        " + x.Message); }
                return true;
            }, IntPtr.Zero);
            if (editor != null && editor.HasExited) log("        the editor has ended with code " + ExitCode(editor));
            else try { Dump(AutomationElement.FromHandle(Window(editor.Id, "Tonal Alloy")), 4, log); } catch (Exception x) { log("        " + x.Message); }
        } finally {
            try { if (!plugin.HasExited) plugin.Kill(); } catch (InvalidOperationException) { }
            if (editor != null && !editor.HasExited) editor.Kill();
        }
        return failures;
    }

    public static int Run(string editor, string plugin) {
        int result = 1;
        var lines = new List<string>();
        desktop = CreateDesktop(Name, IntPtr.Zero, IntPtr.Zero, 0, 0x10000000, IntPtr.Zero);
        // the desktop can only be changed in a thread without windows
        var thread = new Thread(() => {
            SetThreadDesktop(desktop);
            result = Body(editor, plugin, lines.Add);
        });
        thread.SetApartmentState(ApartmentState.MTA);
        thread.Start(); thread.Join();
        CloseDesktop(desktop);
        foreach (var x in lines) Console.WriteLine(x);
        return result;
    }
}
'@

$env:TONAL_ALLOY_SILENT = '1'
# so that the plugins and the editor of somebody at work are left alone
$env:TONAL_ALLOY_CHANNEL = "check-$PID"
exit [Check]::Run((Resolve-Path $Editor).Path, (Resolve-Path $FakePlugin).Path)
