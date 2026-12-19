// SPDX-License-Identifier: AGPL-3.0-only
//! The window: the tabs and the menus.

use crate::model::{self, Band, Instance};
use crate::net::Event;
use crate::page::{Command, Page};
use crate::speech::say;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use tonal_alloy_curve::{self as curve, Fit, Source};
use tonal_alloy_preset as preset;
use tonal_alloy_protocol::params::{FREQUENCY, of_band, param};
use wx_utils::{AboutBoxBuilder, show_error, show_info, window_geometry};
use wxdragon::prelude::*;
use wxdragon::timer::Timer;

struct App {
    frame: Frame,
    tabs: Notebook,
    /// Shown while there is no tab.
    waiting: TextCtrl,
    /// In the order of the tabs.
    pages: RefCell<Vec<Tab>>,
    /// The instance to show as soon as it joins.
    wanted: Cell<Option<u64>>,
    /// Until when the window waits for it before it comes to the front.
    patience: Cell<Option<Instant>>,
    clipboard: Rc<Cell<Option<Band>>>,
    warned_of_version: Cell<bool>,
    /// What to say soon, and from when.
    later: RefCell<Option<(Instant, String)>>,
    _timer: Timer<Frame>,
}

struct Tab {
    connection: u64,
    title: String,
    page: Rc<Page>,
}

impl Tab {
    /// Tracks without a number come last, and those with the same one stay in order of arrival.
    fn place(&self) -> u32 {
        match self.page.track_number() {
            0 => u32::MAX,
            n => n,
        }
    }
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn with(f: impl FnOnce(&App)) {
    // cloned, so that nothing is borrowed while a message box runs a loop of its own
    if let Some(app) = APP.with(|a| a.borrow().clone()) {
        f(&app);
    }
}

const ID_ABOUT: i32 = 6000;
const ID_CLOSE: i32 = 6001;
const ID_IMPORT: i32 = 6002;
const ID_EXPORT: i32 = 6003;
const ID_FIND: i32 = 6004;
const ID_FACTORY: i32 = 6005;
const ID_COMMANDS: i32 = 6100;

/// A plugin that has just opened the editor is there long before this. If not, the user has to know
/// that the editor runs.
const PATIENCE: Duration = Duration::from_secs(3);

/// A screen reader falls silent when a dialog closes and the window comes back, so what is said
/// about its result waits for this long.
const AFTER_DIALOG: Duration = Duration::from_millis(400);

/// The menu item of a command, by its place in [`Command::ALL`].
pub fn id_of_command(place: usize) -> i32 {
    ID_COMMANDS + place as i32
}

/// Creates the window.
pub fn start() {
    let frame = Frame::builder().with_title("Tonal Alloy").build();
    window_geometry::apply_defaults(&frame, Size::new(1120, 720), Size::new(760, 600));
    let panel = Panel::builder(&frame).build();
    let tabs = Notebook::builder(&panel).build();
    tabs.set_accessibility_label("Tracks");
    let waiting = TextCtrl::builder(&panel)
        .with_value(
            "No Tonal Alloy plugin is running.\n\nAdd Tonal Alloy to a track in your audio \
             software. Every instance gets a tab here by itself.",
        )
        .with_style(TextCtrlStyle::MultiLine | TextCtrlStyle::ReadOnly)
        .build();
    waiting.set_accessibility_label("Status");
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    sizer.add(&tabs, 1, SizerFlag::Expand | SizerFlag::All, 6);
    sizer.add(&waiting, 1, SizerFlag::Expand | SizerFlag::All, 6);
    panel.set_sizer(sizer, true);
    tabs.show(false);

    frame.set_menu_bar(menus());
    frame.on_menu(|event| {
        let id = event.get_id();
        with(|app| app.menu(id));
    });
    frame.on_close(|event| {
        // now, while there still is something to free them from. When the thread ends, wxWidgets is
        // gone, and the timer would crash the program after its last window has closed
        drop(APP.take());
        crate::speech::end();
        event.skip(true);
    });
    let timer = Timer::new(&frame);
    timer.on_tick(|_| {
        with(|app| {
            let pages: Vec<_> = app.pages.borrow().iter().map(|t| t.page.clone()).collect();
            pages.iter().for_each(|p| p.tick());
            if app
                .patience
                .get()
                .is_some_and(|until| until <= Instant::now())
            {
                // whatever there is, also if it only says that no plugin is running
                app.come_forward();
            }
            let text = app
                .later
                .borrow_mut()
                .take_if(|(from, _)| *from <= Instant::now());
            if let Some((_, text)) = text {
                say(&text);
            }
        });
    });
    timer.start(50, false);
    frame.centre();
    APP.set(Some(Rc::new(App {
        frame,
        tabs,
        waiting,
        pages: RefCell::default(),
        wanted: Cell::default(),
        patience: Cell::default(),
        clipboard: Rc::default(),
        warned_of_version: Cell::default(),
        later: RefCell::default(),
        _timer: timer,
    })));
}

fn menus() -> MenuBar {
    let mut band = Menu::builder();
    let mut edit = Menu::builder();
    let mut go = Menu::builder();
    let mut solo = Menu::builder();
    let mut compare = Menu::builder();
    for (i, (command, label, help)) in Command::ALL.iter().enumerate() {
        let id = id_of_command(i);
        match command {
            Command::Undo | Command::Redo | Command::Copy | Command::Paste => {
                edit = edit.append_item(id, label, help);
            }
            Command::GoToList | Command::Previous | Command::Next => {
                go = go.append_item(id, label, help);
            }
            Command::Solo(_) | Command::SpeakMovement => {
                solo = solo.append_item(id, label, help);
            }
            Command::Switch
            | Command::CopyToOther
            | Command::MatchLoudness
            | Command::SpeakCompensation => {
                compare = compare.append_item(id, label, help);
            }
            _ => band = band.append_item(id, label, help),
        }
    }
    go = go.append_item(
        ID_FIND,
        "&Find Band by Frequency...\tCtrl+F",
        "See what each band does at a frequency, and go to one",
    );
    let file = Menu::builder()
        .append_item(
            ID_IMPORT,
            "&Import Preset or Curve...\tCtrl+O",
            "Load a preset, or add bands for a correction curve of Tone Trace",
        )
        .append_item(
            ID_FACTORY,
            "&Factory Presets...\tCtrl+Shift+O",
            "Load one of the presets that come with Tonal Alloy",
        )
        .append_item(
            ID_EXPORT,
            "&Export Preset...\tCtrl+S",
            "Save all bands and the output settings of this track in a file",
        )
        .append_separator()
        .append_item(
            ID_CLOSE,
            "&Close\tAlt+F4",
            "Close the editor; the plugins keep running",
        )
        .build();
    let help = Menu::builder()
        .append_item(ID_ABOUT, "&About Tonal Alloy", "Version and license")
        .build();
    MenuBar::builder()
        .append(file, "&File")
        .append(edit.build(), "&Edit")
        .append(band.build(), "&Band")
        .append(solo.build(), "&Solo")
        .append(compare.build(), "&Compare")
        .append(go.build(), "&Go")
        .append(help, "&Help")
        .build()
}

/// Comes to the front, with an instance if one is given.
pub fn show(instance: Option<u64>) {
    with(|app| {
        if instance.is_some() {
            app.wanted.set(instance);
            // a screen reader would read the window without this instance, and then another one
            app.patience.set(Some(Instant::now() + PATIENCE));
            app.show_wanted();
        } else {
            app.come_forward();
        }
    });
}

/// Something came from a plugin.
pub fn happened(connection: u64, event: Event) {
    with(|app| app.happened(connection, event));
}

/// The connection point is taken.
pub fn cannot_listen() {
    with(|app| {
        show_error(
            &app.frame,
            "The editor cannot receive connections from plugins. Another copy may still be \
             running: close it and try again.",
            "Tonal Alloy",
        );
    });
}

fn bands(count: usize) -> String {
    match count {
        1 => "1 band".into(),
        n => format!("{n} bands"),
    }
}

fn describe_fit(fit: &Fit) -> String {
    // three digits say where well enough
    let digits = 10f64.powf(fit.largest_at_hz.log10().floor() - 2.0);
    let at = (fit.largest_at_hz / digits).round() * digits;
    format!(
        "{}: usually within {:.1} dB, at most {:.1} dB off at {}",
        bands(fit.bands.len()),
        fit.typical_db.max(0.1),
        fit.largest_db.max(0.1),
        model::frequency(at)
    )
}

/// What a preset is called: its file without folder and extension.
fn name_of(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl App {
    fn current(&self) -> Option<Rc<Page>> {
        let index = usize::try_from(self.tabs.selection()).ok()?;
        Some(self.pages.borrow().get(index)?.page.clone())
    }

    fn page_of(&self, connection: u64) -> Option<Rc<Page>> {
        let pages = self.pages.borrow();
        let tab = pages.iter().find(|t| t.connection == connection)?;
        Some(tab.page.clone())
    }

    fn menu(&self, id: i32) {
        match id {
            ID_CLOSE => self.frame.close(false),
            ID_IMPORT => self.import(),
            ID_EXPORT => self.export(),
            ID_FIND => self.find(),
            ID_FACTORY => self.import_factory(),
            ID_ABOUT => AboutBoxBuilder::new(&self.frame)
                .name("Tonal Alloy")
                .version(env!("CARGO_PKG_VERSION"))
                .description(
                    "Precision Dynamic Equalization.\n\nFilter design based on ZL Equalizer 2 \
                     by zsliu98. Not affiliated with ZL Audio.",
                )
                .copyright(
                    "Copyright (C) 2026 Nick Giannak III and contributors. License: AGPL-3.0-only.",
                )
                .website("https://github.com/Nick6489/TonalAlloy")
                .show(),
            _ => {
                let command = usize::try_from(id - ID_COMMANDS)
                    .ok()
                    .and_then(|i| Command::ALL.get(i));
                if let (Some((command, ..)), Some(page)) = (command, self.current()) {
                    page.run(*command);
                }
            }
        }
    }

    /// Lets the user choose a file for the page that is shown. `None` if they do not, or if the
    /// page has gone in the meantime.
    fn choose_file(&self, page: &Page, title: &str, saves: bool) -> Option<PathBuf> {
        let ours = format!("Tonal Alloy presets (*.{0})|*.{0}", preset::EXTENSION);
        let mut dialog = FileDialog::builder(&self.frame).with_message(title);
        dialog = if saves {
            dialog
                .with_default_file(&page.file_name())
                .with_wildcard(&ours)
                .with_style(FileDialogStyle::Save | FileDialogStyle::OverwritePrompt)
        } else {
            dialog
                .with_wildcard(&format!(
                    "Presets and curves (*.{0};*.json;*.wav;*.ttm)|*.{0};*.json;*.wav;*.ttm|{ours}|\
                     ZL Equalizer 2 presets (*.json)|*.json|\
                     Tone Trace curves (*.wav;*.ttm)|*.wav;*.ttm|All files (*.*)|*.*",
                    preset::EXTENSION
                ))
                .with_style(FileDialogStyle::Open | FileDialogStyle::FileMustExist)
        };
        let dialog = dialog.build();
        let path = (dialog.show_modal() == ID_OK).then(|| dialog.get_path());
        dialog.destroy();
        let path = path.flatten()?;
        self.is_there(page, title).then(|| path.into())
    }

    /// Whether the track still exists, after a dialog was open. Tells the user if not.
    fn is_there(&self, page: &Page, title: &str) -> bool {
        let is_there = self.pages.borrow().iter().any(|t| t.page.id() == page.id());
        if !is_there {
            show_error(
                &self.frame,
                "The track is no longer there, so nothing was done.",
                title,
            );
        }
        is_there
    }

    fn import(&self) {
        let title = "Import Preset or Curve";
        let Some(page) = self.current() else {
            return say("There is no track to import into");
        };
        let Some(path) = self.choose_file(&page, title, false) else {
            return;
        };
        let kind = path.extension().unwrap_or_default().to_ascii_lowercase();
        if ["wav", "ttm", "tts", "csv"].iter().any(|k| kind == *k) {
            return self.import_curve(&page, &path, title);
        }
        let preset = match preset::load(&path) {
            Ok(preset) => preset,
            Err(problem) => return show_error(&self.frame, problem, title),
        };
        let name = name_of(&path);
        page.import(&name, &preset.changes);
        let done = format!("Imported {name}, {}", bands(preset.bands));
        if preset.notes.is_empty() {
            self.say_later(done);
        } else {
            let notes = preset.notes.join("\n");
            show_info(
                &self.frame,
                format!("{done}. Not everything is the same here:\n\n{notes}"),
                title,
            );
        }
    }

    /// Turns a correction curve into bands beside those that are there.
    fn import_curve(&self, page: &Page, path: &Path, title: &str) {
        let found = match curve::load(path) {
            Ok(found) => found,
            Err(problem) => return show_error(&self.frame, problem, title),
        };
        let free = page.free_bands();
        if free == 0 {
            let text = "All 24 bands are in use. Delete some to make room for the curve.";
            return show_error(&self.frame, text, title);
        }
        let name = name_of(path);
        let fits = curve::choices(curve::fits(&found, free));
        if fits.is_empty() {
            let text = format!("{name} is flat, so it needs no bands.");
            return show_info(&self.frame, text, title);
        }
        let mut message = format!("How many bands for {name}? Your other bands stay as they are.");
        if found.source == Source::Model {
            message += "\n\nThis file holds only what Tone Trace has learned, without your edits. To get \
                        exactly what you hear in Tone Trace, include them when you export the model, \
                        or export the impulse response.";
        }
        let Some(fit) = self.choose_fit(&fits, &message) else {
            return;
        };
        if !self.is_there(page, title) {
            return;
        }
        page.add_bands(&format!("Import curve {name}"), &fit.bands);
        let count = bands(fit.bands.len());
        self.say_later(format!("Imported {name} as {count}"));
    }

    /// Lets the user choose a line. Returns its place.
    fn choose_line(
        &self,
        title: &str,
        message: &str,
        lines: &[&str],
        first: usize,
    ) -> Option<usize> {
        let dialog = SingleChoiceDialog::builder(&self.frame, message, title, lines).build();
        dialog.set_selection(first as i32);
        let is_chosen = dialog.show_modal() == ID_OK;
        let choice = usize::try_from(dialog.get_selection()).ok();
        dialog.destroy();
        choice.filter(|_| is_chosen)
    }

    fn find(&self) {
        let title = "Find Band by Frequency";
        let Some(page) = self.current() else {
            return say("There is no track to find a band on");
        };
        if page.bands_at(1000.0).is_empty() {
            return say("There are no bands");
        }
        let question = "Frequency, such as 250 or 2.4k:";
        let dialog = TextEntryDialog::builder(&self.frame, question, title)
            .with_style(TextEntryDialogStyle::Default | TextEntryDialogStyle::ProcessEnter)
            .build();
        let is_given = dialog.show_modal() == ID_OK;
        let text = dialog.get_value().unwrap_or_default();
        dialog.destroy();
        if !is_given || text.trim().is_empty() {
            return;
        }
        let Some(hz) = param(of_band(0, FREQUENCY)).parse(&text) else {
            return show_error(
                &self.frame,
                format!("\"{text}\" is not a frequency."),
                title,
            );
        };
        if !self.is_there(&page, title) {
            return;
        }
        let found = page.bands_at(hz);
        let lines: Vec<_> = found.iter().map(|(_, line)| line.as_str()).collect();
        let message = format!(
            "What each band does at {}. Those that do the most come first.",
            model::frequency(hz)
        );
        if let Some(place) = self.choose_line(title, &message, &lines, 0)
            && self.is_there(&page, title)
            && let Some((band, _)) = found.get(place)
        {
            page.go_to_band(*band);
        }
    }

    fn import_factory(&self) {
        let title = "Factory Presets";
        let Some(page) = self.current() else {
            return say("There is no track to load a preset into");
        };
        let lines = preset::FACTORY
            .each_ref()
            .map(|f| format!("{}: {}", f.name, f.purpose));
        let message = "A preset replaces all bands and the output settings. Undo takes it back.";
        let lines = lines.each_ref().map(String::as_str);
        if let Some(place) = self.choose_line(title, message, &lines, 0)
            && self.is_there(&page, title)
            && let Some(factory) = preset::FACTORY.get(place)
        {
            let preset = factory.preset();
            page.import(factory.name, &preset.changes);
            self.say_later(format!("Loaded {}, {}", factory.name, bands(preset.bands)));
        }
    }

    fn choose_fit<'a>(&self, fits: &'a [Fit], message: &str) -> Option<&'a Fit> {
        let lines: Vec<_> = fits.iter().map(describe_fit).collect();
        let lines: Vec<_> = lines.iter().map(String::as_str).collect();
        // closer than this is rarely worth more bands
        let is_close = |f: &Fit| f.largest_db <= 1.05 && f.typical_db <= 0.35;
        let usual = fits.iter().position(is_close);
        let first = usual.unwrap_or(fits.len() - 1);
        fits.get(self.choose_line("Number of Bands", message, &lines, first)?)
    }

    fn export(&self) {
        let title = "Export Preset";
        let Some(page) = self.current() else {
            return say("There is no track to export a preset from");
        };
        let Some(path) = self.choose_file(&page, title, true) else {
            return;
        };
        match preset::save(&path, &page.values()) {
            Ok(()) => self.say_later(format!("Exported {}", name_of(&path))),
            Err(e) => show_error(
                &self.frame,
                format!("The preset was not saved: {e}."),
                title,
            ),
        }
    }

    fn say_later(&self, text: String) {
        let from = Instant::now() + AFTER_DIALOG;
        self.later.replace(Some((from, text)));
    }

    fn happened(&self, connection: u64, event: Event) {
        match event {
            Event::Joined {
                instance,
                track,
                values,
                other,
                edits,
            } => {
                // a plugin that lost the connection and came back keeps its tab
                let known = self.pages.borrow_mut().iter_mut().find_map(|t| {
                    (t.page.id() == instance).then(|| {
                        t.connection = connection;
                        t.page.clone()
                    })
                });
                if let Some(page) = known {
                    page.reconnect(edits);
                    page.receive(&values);
                    page.receive_other(other);
                    page.set_track(track);
                } else {
                    let mut model = Instance::new(instance);
                    model.receive(&values);
                    model.set_other(other);
                    model.track = track;
                    let page = Page::new(&self.tabs, model, edits, self.clipboard.clone());
                    let title = page.title();
                    let tab = Tab {
                        connection,
                        title,
                        page,
                    };
                    let mut pages = self.pages.borrow_mut();
                    let at = pages.partition_point(|t| t.place() <= tab.place());
                    self.tabs
                        .insert_page(at, tab.page.panel(), &tab.title, false, None);
                    pages.insert(at, tab);
                }
                self.arrange();
                self.show_wanted();
            }
            Event::Track(track) => {
                if let Some(page) = self.page_of(connection) {
                    page.set_track(track);
                    self.arrange();
                }
            }
            Event::Values(values) => {
                if let Some(page) = self.page_of(connection) {
                    page.receive(&values);
                }
            }
            Event::Movement(moved) => {
                if let Some(page) = self.page_of(connection) {
                    page.receive_movement(&moved);
                }
            }
            Event::Loudness(loudness) => {
                if let Some(page) = self.page_of(connection) {
                    page.receive_loudness(loudness);
                }
            }
            Event::Other(other) => {
                if let Some(page) = self.page_of(connection) {
                    page.receive_other(other);
                }
            }
            Event::OtherVersion => {
                if !self.warned_of_version.replace(true) {
                    show_error(
                        &self.frame,
                        "A Tonal Alloy plugin has another version than this editor and cannot \
                         be shown. Install the plugin and the editor together.",
                        "Tonal Alloy",
                    );
                }
            }
            Event::Left => {
                let index = {
                    let pages = self.pages.borrow();
                    pages.iter().position(|t| t.connection == connection)
                };
                if let Some(index) = index {
                    let tab = self.pages.borrow_mut().remove(index);
                    self.tabs.remove_page(index);
                    tab.page.panel().destroy();
                    self.arrange();
                }
            }
        }
    }

    /// Puts the tabs in the order of the tracks and names them.
    fn arrange(&self) {
        let shown = self.current().map(|p| p.id());
        let is_sorted = self.pages.borrow().is_sorted_by_key(Tab::place);
        if !is_sorted {
            // the tab that is shown stays where it is, or the focus would leave it and come back, and
            // a screen reader would read it again
            let is_shown = |t: &Tab| Some(t.page.id()) == shown;
            for i in (0..self.pages.borrow().len()).rev() {
                if !is_shown(&self.pages.borrow()[i]) {
                    self.tabs.remove_page(i);
                }
            }
            self.pages.borrow_mut().sort_by_key(Tab::place);
            for (i, tab) in self.pages.borrow().iter().enumerate() {
                if !is_shown(tab) {
                    self.tabs
                        .insert_page(i, tab.page.panel(), &tab.page.title(), false, None);
                }
            }
        }
        let mut seen: HashMap<String, usize> = HashMap::new();
        for (i, tab) in self.pages.borrow_mut().iter_mut().enumerate() {
            let mut title = tab.page.title();
            let count = seen.entry(title.clone()).or_default();
            *count += 1;
            if *count > 1 {
                title = format!("{title} ({count})");
            }
            if tab.title != title || !is_sorted {
                self.tabs.set_page_text(i, &title);
                tab.title = title;
            }
        }
        let has_tabs = !self.pages.borrow().is_empty();
        if self.waiting.is_shown() == has_tabs {
            self.tabs.show(has_tabs);
            self.waiting.show(!has_tabs);
            if let Some(panel) = self.tabs.get_parent() {
                panel.layout();
            }
            match self.current() {
                Some(page) => page.focus(),
                None => self.waiting.set_focus(),
            }
        }
    }

    fn show_wanted(&self) {
        let Some(wanted) = self.wanted.get() else {
            return;
        };
        let index = {
            let pages = self.pages.borrow();
            pages.iter().position(|t| t.page.id() == wanted)
        };
        if let Some(index) = index {
            self.wanted.set(None);
            self.tabs.set_selection(index);
            if self.patience.get().is_some() {
                self.come_forward();
            }
            if let Some(page) = self.current() {
                page.focus();
            }
        }
    }

    fn come_forward(&self) {
        self.patience.set(None);
        self.frame.show(true);
        self.frame.iconize(false);
        self.frame.raise();
    }
}
