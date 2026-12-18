// SPDX-License-Identifier: AGPL-3.0-only
//! One tab: the bands of an instance, the settings of the selected one, and the output.

use crate::app::id_of_command;
use crate::model::{
    self, BYPASSED, Band, Instance, ON, frequency_steps, q_steps, real_slope, set_band, uses,
};
use crate::speech::say;
use exact_slider::{ExactSlider, Mapping};
use quiet_list::{QuietList, Select, Step};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use tonal_alloy_protocol::params::{
    BYPASS, CHANNELS, FREQUENCY, GAIN, GAIN_SCALE, INVERT, OUTPUT_GAIN, Q, Range, SLOPE, STATE,
    TYPE, index_of, of_band, param,
};
use tonal_alloy_protocol::{Edit, Track};
use wx_utils::form::Form;
use wxdragon::prelude::*;

/// What the menus and keys do.
#[derive(Clone, Copy, PartialEq)]
pub enum Command {
    Undo,
    Redo,
    Copy,
    Paste,
    Add,
    Duplicate,
    Delete,
    Bypass,
    Invert,
    Reset,
    SplitLeftRight,
    SplitMidSide,
    GoToList,
    Previous,
    Next,
}

impl Command {
    /// Every command with its menu item and help.
    pub const ALL: [(Self, &str, &str); 15] = [
        (Self::Undo, "&Undo\tCtrl+Z", "Take back the last change"),
        (
            Self::Redo,
            "&Redo\tCtrl+Y",
            "Do the change taken back again",
        ),
        (
            Self::Copy,
            "&Copy Band\tCtrl+Shift+C",
            "Copy the settings of the band",
        ),
        (
            Self::Paste,
            "&Paste as New Band\tCtrl+Shift+V",
            "Add a band with the copied settings, also in another tab",
        ),
        (Self::Add, "&Add Band\tCtrl+N", "Add a bell at 1 kHz"),
        (
            Self::Duplicate,
            "&Duplicate\tCtrl+D",
            "Add a second band like this one",
        ),
        (Self::Delete, "De&lete\tCtrl+Del", "Remove the band"),
        (
            Self::Bypass,
            "&Bypass\tCtrl+B",
            "Silence the band, or let it be heard again",
        ),
        (
            Self::Invert,
            "&Invert Gain\tCtrl+I",
            "Turn a boost into a cut or back",
        ),
        (
            Self::Reset,
            "&Reset\tCtrl+R",
            "Give the band the settings of a new one",
        ),
        (
            Self::SplitLeftRight,
            "Split into Left and Ri&ght\tCtrl+Shift+L",
            "Replace a stereo band by one for each channel",
        ),
        (
            Self::SplitMidSide,
            "Split into &Mid and Side\tCtrl+Shift+M",
            "Replace a stereo band by one for the middle and one for the sides",
        ),
        (
            Self::GoToList,
            "Band &List\tCtrl+L",
            "Go to the list of bands",
        ),
        (
            Self::Previous,
            "&Previous Band\tCtrl+Up",
            "Select the band before, from anywhere",
        ),
        (
            Self::Next,
            "&Next Band\tCtrl+Down",
            "Select the band after, from anywhere",
        ),
    ];
}

/// The user has let go of a slider after this long without a change.
const HOLD: Duration = Duration::from_millis(400);
/// What the plugin reports of a parameter waits for this long after our own change: it may
/// still be an echo of an earlier one.
const ECHO: Duration = Duration::from_millis(700);
/// The control with the focus follows automation only when that has rested for this long, so
/// that the screen reader does not read every step.
const REST: Duration = Duration::from_millis(600);

pub struct Page {
    panel: Panel,
    model: RefCell<Instance>,
    edits: RefCell<Sender<Edit>>,
    clipboard: Rc<Cell<Option<Band>>>,
    list: QuietList<usize>,
    add: Button,
    delete: Button,
    /// Settings of the selected band, by field.
    choices: [(usize, Choice); 3],
    sliders: [(usize, ExactSlider); 3],
    bypass: CheckBox,
    /// Settings of the whole equalizer, by index.
    output: [(usize, ExactSlider); 2],
    switches: [(usize, CheckBox); 2],
    /// The parameters the user holds, with the time of the last change.
    held: RefCell<HashMap<usize, Instant>>,
    /// Our own recent changes, each with what the plugin has reported since.
    recent: RefCell<HashMap<usize, (Instant, Option<f64>)>>,
    /// When the plugin last changed something.
    moved: Cell<Option<Instant>>,
}

fn choice(form: &Form<Panel>, label: &str, field: usize) -> (usize, Choice) {
    let control = form.labeled_above(label, false, |p| Choice::builder(p).build());
    if let Range::Choice(names) = param(of_band(0, field)).field.range {
        names.iter().for_each(|n| control.append(n));
    }
    control.set_accessibility_label(&label.replace('&', ""));
    (field, control)
}

struct Look {
    name: &'static str,
    resolution: f64,
    precision: u32,
    steps: (f64, f64),
    detent: Option<f64>,
}

fn slider(form: &Form<Panel>, parent: &Panel, index: usize, look: &Look) -> ExactSlider {
    let p = param(index);
    let (min, max, mapping) = match p.field.range {
        Range::Log(min, max) => (min, max, Mapping::Logarithmic),
        Range::Linear(min, max) => (min, max, Mapping::Linear),
        Range::Choice(_) => unreachable!("a choice is no slider"),
    };
    let slider = ExactSlider::builder(parent)
        .with_name(look.name)
        .with_range(min, max)
        .with_value(p.field.default)
        .with_default_value(p.field.default)
        .with_detent(look.detent)
        .with_resolution(look.resolution)
        .with_precision(look.precision as _)
        .with_step(look.steps.0)
        .with_page_step(look.steps.1)
        .with_unit(p.field.unit)
        .with_mapping(mapping)
        .with_value_label(true)
        .build()
        .expect("the ranges and steps are fixed and valid");
    let sides = SizerFlag::Expand | SizerFlag::Left | SizerFlag::Right | SizerFlag::Top;
    form.sizer().add(&slider, 0, sides, 8);
    slider.on_validation_error(|problem| say(&problem));
    slider
}

impl Page {
    pub fn new(
        tabs: &Notebook,
        model: Instance,
        edits: Sender<Edit>,
        clipboard: Rc<Cell<Option<Band>>>,
    ) -> Rc<Self> {
        let panel = Panel::builder(tabs).build();
        // the list can only be described to screen readers if it is created while not visible; the
        // tabs show the page when it is added
        panel.show(false);
        // created in the order of the Tab key: the list, the band, the output. All directly on the
        // page: a panel of its own for the band would take the focus itself when no band is
        // selected and everything in it is disabled
        let left = Form::new(panel);
        let list = left.labeled_above("Ba&nds", true, |p| QuietList::new(p, "Bands"));
        let button = |label| Button::builder(&panel).with_label(label).build();
        let (add, delete) = (button("A&dd band"), button("De&lete band"));
        let buttons = BoxSizer::builder(Orientation::Horizontal).build();
        buttons.add(&add, 0, SizerFlag::Right, 8);
        buttons.add(&delete, 0, SizerFlag::Right, 0);
        let sides = SizerFlag::Left | SizerFlag::Right | SizerFlag::Top;
        left.sizer().add_sizer(&buttons, 0, sides, 8);

        let form = Form::new(panel);
        let kind = choice(&form, "&Type", TYPE);
        let frequency = Look {
            name: "Frequency",
            resolution: 0.1,
            precision: 1,
            steps: frequency_steps(1000.0),
            detent: None,
        };
        let gain = Look {
            name: "Gain",
            resolution: 0.01,
            precision: 2,
            steps: (0.5, 3.0),
            detent: Some(0.0),
        };
        let q = Look {
            name: "Q",
            resolution: 0.001,
            precision: 3,
            steps: q_steps(0.7),
            detent: None,
        };
        let sliders = [(FREQUENCY, frequency), (GAIN, gain), (Q, q)]
            .map(|(field, look)| (field, slider(&form, &panel, of_band(0, field), &look)));
        let slope = choice(&form, "&Slope", SLOPE);
        let channels = choice(&form, "C&hannels", CHANNELS);
        let bypass = form.check_box("B&ypass band");
        let right = form;

        let form = Form::new(panel);
        let output_gain = Look {
            name: "Output gain",
            resolution: 0.01,
            precision: 2,
            steps: (0.5, 3.0),
            detent: Some(0.0),
        };
        let scale = Look {
            name: "Gain scale",
            resolution: 0.1,
            precision: 1,
            steps: (1.0, 10.0),
            detent: Some(100.0),
        };
        let output = [(OUTPUT_GAIN, output_gain), (GAIN_SCALE, scale)]
            .map(|(index, look)| (index, slider(&form, &panel, index, &look)));
        let invert = form.check_box("Invert &polarity");
        let bypass_all = form.check_box("Byp&ass equalizer");
        let below = form;

        let column = BoxSizer::builder(Orientation::Vertical).build();
        column.add_sizer(&left.sizer(), 1, SizerFlag::Expand, 0);
        column.add_sizer(&below.sizer(), 0, SizerFlag::Expand, 0);
        let row = BoxSizer::builder(Orientation::Horizontal).build();
        row.add_sizer(&column, 1, SizerFlag::Expand, 0);
        row.add_sizer(&right.sizer(), 1, SizerFlag::Expand, 0);
        panel.set_sizer(row, true);

        let page = Rc::new(Self {
            panel,
            model: RefCell::new(model),
            edits: RefCell::new(edits),
            clipboard,
            list,
            add,
            delete,
            choices: [kind, slope, channels],
            sliders,
            bypass,
            output,
            switches: [(INVERT, invert), (BYPASS, bypass_all)],
            held: RefCell::default(),
            recent: RefCell::default(),
            moved: Cell::default(),
        });
        page.bind();
        page.show_all(false);
        page
    }

    fn bind(self: &Rc<Self>) {
        // weak, or the page would keep itself alive after its tab is gone
        let weak = Rc::downgrade(self);
        let page = move |f: &dyn Fn(&Self)| {
            if let Some(page) = weak.upgrade() {
                f(&page);
            }
        };

        let on = page.clone();
        self.list
            .on_selection_changed(move || on(&|p| p.show_band(false)));
        let on = page.clone();
        self.list.on_space(move || on(&|p| p.run(Command::Bypass)));
        let on = page.clone();
        self.list.on_activate(move || on(&Self::enter_band));
        let on = page.clone();
        self.list.on_context_menu(move || on(&Self::context_menu));
        let on = page.clone();
        self.list.on_key_down(move |event| {
            let WindowEventData::Keyboard(key) = event else {
                return false;
            };
            let has_shift_or_alt = key.shift_down() || key.alt_down();
            let action: &dyn Fn(&Self) = match (key.get_key_code(), key.control_down()) {
                _ if has_shift_or_alt => return false,
                (Some(WXK_DELETE), false) => &|p| p.run(Command::Delete),
                (Some(WXK_INSERT), false) => &|p| p.run(Command::Add),
                (Some(WXK_RETURN), false) => &Self::enter_band,
                // C and V
                (Some(67), true) => &|p| p.run(Command::Copy),
                (Some(86), true) => &|p| p.run(Command::Paste),
                _ => return false,
            };
            on(action);
            true
        });

        let on = page.clone();
        self.add.on_click(move |_| on(&|p| p.run(Command::Add)));
        let on = page.clone();
        self.delete.on_click(move |_| {
            on(&|p| {
                p.run(Command::Delete);
                // without a band left the button is disabled and cannot keep the focus
                if p.selected().is_none() {
                    p.focus();
                }
            });
        });

        for &(field, control) in &self.choices {
            let on = page.clone();
            control.on_selection_changed(move |_| {
                on(&|p| {
                    if let Some(value) = control.get_selection() {
                        p.choose(field, f64::from(value));
                    }
                });
            });
        }
        for (field, control) in &self.sliders {
            let (on, field) = (page.clone(), *field);
            control.on_value_changed(move |value| {
                on(&|p| {
                    if let Some(band) = p.selected() {
                        p.slide(of_band(band, field), value);
                        p.set_steps(field, value);
                    }
                });
            });
        }
        for (index, control) in &self.output {
            let (on, index) = (page.clone(), *index);
            control.on_value_changed(move |value| on(&|p| p.slide(index, value)));
        }
        let (on, bypass) = (page.clone(), self.bypass);
        bypass.on_toggled(move |_| on(&|p| p.set_bypassed(bypass.is_checked())));
        for &(index, control) in &self.switches {
            let on = page.clone();
            control.on_toggled(move |_| {
                let value = f64::from(u8::from(control.is_checked()));
                on(&|p| p.change(&param(index).name(), &[(index, value)]));
            });
        }
    }

    pub fn id(&self) -> u64 {
        self.model.borrow().id
    }

    pub fn panel(&self) -> &Panel {
        &self.panel
    }

    pub fn title(&self) -> String {
        self.model.borrow().title()
    }

    pub fn track_number(&self) -> u32 {
        self.model.borrow().track.number
    }

    pub fn set_track(&self, track: Track) {
        self.model.borrow_mut().track = track;
    }

    pub fn focus(&self) {
        self.list.set_focus();
    }

    /// Goes from the list to the settings of the band.
    fn enter_band(&self) {
        if self.selected().is_some() {
            self.choices[0].1.set_focus();
        }
    }

    pub fn reconnect(&self, edits: Sender<Edit>) {
        self.edits.replace(edits);
        self.held.borrow_mut().clear();
        self.recent.borrow_mut().clear();
    }

    fn selected(&self) -> Option<usize> {
        self.list.selected()
    }

    // ---- to the plugin

    fn send(&self, edit: Edit) {
        // without a connection the tab is about to go
        let _ = self.edits.borrow().send(edit);
    }

    /// One whole change, with undo.
    fn change(&self, what: &str, to: &[(usize, f64)]) {
        self.let_go(true);
        let changed = self.model.borrow_mut().change(what, to);
        self.tell(&changed);
    }

    /// Tells the plugin and shows what has changed here.
    fn tell(&self, changed: &[usize]) {
        for &i in changed {
            let id = param(i).id();
            let value = self.model.borrow().values[i];
            self.send(Edit::Begin { id });
            self.send(Edit::Set { id, value });
            self.send(Edit::End { id });
            self.recent.borrow_mut().insert(i, (Instant::now(), None));
        }
        self.show_all(false);
    }

    /// One step of a slider. All steps until the user lets go are one change.
    fn slide(&self, index: usize, value: f64) {
        let id = param(index).id();
        let now = Instant::now();
        if self.held.borrow_mut().insert(index, now).is_none() {
            self.model.borrow_mut().remember(&param(index).name());
            self.send(Edit::Begin { id });
        }
        // the grid of the slider leaves digits such as 82.40000000000001
        let value = (value * 1e6).round() / 1e6;
        self.model.borrow_mut().values[index] = value;
        self.send(Edit::Set { id, value });
        self.recent.borrow_mut().insert(index, (now, None));
        self.show_list();
    }

    /// Ends the changes that have come to rest, or all.
    fn let_go(&self, all: bool) {
        let mut ended = Vec::new();
        self.held.borrow_mut().retain(|i, last| {
            let keep = !all && last.elapsed() < HOLD;
            if !keep {
                ended.push(*i);
            }
            keep
        });
        for i in ended {
            self.send(Edit::End { id: param(i).id() });
        }
    }

    fn choose(&self, field: usize, value: f64) {
        let Some(band) = self.selected() else { return };
        let mut to = vec![(of_band(band, field), value)];
        if field == TYPE {
            // the new type may not exist at the old slope
            let slope = self.model.borrow().band(band)[SLOPE];
            to.push((of_band(band, SLOPE), real_slope(value, slope)));
        }
        self.change(&param(of_band(band, field)).name(), &to);
    }

    // ---- from the plugin

    pub fn receive(&self, values: &[(u32, f64)]) {
        let mut fresh = Vec::new();
        for &(id, value) in values {
            let mut recent = self.recent.borrow_mut();
            match index_of(id).and_then(|i| recent.get_mut(&i)) {
                Some((_, reported)) => *reported = Some(value),
                None => fresh.push((id, value)),
            }
        }
        if self.model.borrow_mut().receive(&fresh) {
            self.moved.set(Some(Instant::now()));
            self.show_all(true);
        }
    }

    /// Looks after everything that takes time.
    pub fn tick(&self) {
        self.let_go(false);
        let mut reported = Vec::new();
        self.recent.borrow_mut().retain(|i, (since, report)| {
            let keep = since.elapsed() < ECHO;
            if let (false, Some(value)) = (keep, *report) {
                reported.push((param(*i).id(), value));
            }
            keep
        });
        if !reported.is_empty() {
            self.receive(&reported);
        }
        if self.moved.get().is_some_and(|t| t.elapsed() > REST) {
            self.moved.set(None);
            self.show_all(false);
        }
    }

    // ---- on the screen

    /// Shows everything. While automation `moves` values, the control with the focus stays as
    /// it is.
    fn show_all(&self, moves: bool) {
        self.show_list();
        self.show_band(moves);
        let values = self.model.borrow().values;
        for (index, slider) in &self.output {
            show_slider(slider, values[*index], moves);
        }
        for (index, control) in &self.switches {
            show_check(control, values[*index] >= 0.5);
        }
    }

    fn show_list(&self) {
        let rows = {
            let model = self.model.borrow();
            let bands = model.bands();
            bands.iter().map(|b| (*b, model.describe(*b))).collect()
        };
        self.list.update_labelled(rows, Select::Keep);
    }

    fn show_band(&self, moves: bool) {
        let band = self.selected();
        let mut values = band.map_or_else(model::default_band, |b| self.model.borrow().band(b));
        values[SLOPE] = real_slope(values[TYPE], values[SLOPE]);
        let uses = uses(values[TYPE], values[SLOPE]);
        for (field, control) in &self.choices {
            let value = values[*field] as u32;
            if control.get_selection() != Some(value) {
                control.set_selection(value);
            }
            enable(control, band.is_some() && (*field != SLOPE || uses.slope));
        }
        for (field, slider) in &self.sliders {
            show_slider(slider, values[*field], moves);
            self.set_steps(*field, values[*field]);
            let is_used = match *field {
                FREQUENCY => uses.frequency,
                GAIN => uses.gain,
                _ => uses.q,
            };
            enable(slider, band.is_some() && is_used);
        }
        show_check(&self.bypass, values[STATE] == BYPASSED);
        enable(&self.bypass, band.is_some());
        enable(&self.delete, band.is_some());
    }

    /// Fits the steps of the keys to the size of the number.
    fn set_steps(&self, field: usize, value: f64) {
        let (arrow, page) = match field {
            FREQUENCY => frequency_steps(value),
            Q => q_steps(value),
            _ => return,
        };
        for (_, slider) in self.sliders.iter().filter(|(f, _)| *f == field) {
            // both are valid for every value in range
            let _ = slider.set_step(arrow);
            let _ = slider.set_page_step(page);
        }
    }

    fn context_menu(&self) {
        let mut menu = Menu::builder();
        for (i, (command, label, help)) in Command::ALL.iter().enumerate() {
            let is_for_band = !matches!(
                command,
                Command::GoToList | Command::Previous | Command::Next
            );
            if is_for_band {
                menu = menu.append_item(id_of_command(i), label, help);
            }
        }
        self.list.popup_menu(&mut menu.build());
    }

    // ---- commands

    pub fn run(&self, command: Command) {
        match command {
            Command::Undo | Command::Redo => return self.travel(command == Command::Undo),
            Command::Add => return self.add("Add band", model::new_band()),
            Command::Paste => {
                return match self.clipboard.get() {
                    Some(band) => self.add("Paste band", band),
                    None => say("No band has been copied"),
                };
            }
            Command::GoToList => return self.focus(),
            _ => {}
        }
        let Some(band) = self.selected() else {
            return say("No band selected");
        };
        let values = self.model.borrow().band(band);
        let number = band + 1;
        match command {
            Command::Copy => {
                self.clipboard.set(Some(values));
                say(&format!("Band {number} copied"));
            }
            Command::Duplicate => self.add("Duplicate band", values),
            Command::Delete => {
                say(&format!("Band {number} deleted"));
                let what = format!("Delete band {number}");
                self.change(&what, &set_band(band, model::default_band()));
            }
            Command::Bypass => {
                let is_bypassed = values[STATE] != BYPASSED;
                self.set_bypassed(is_bypassed);
                say(if is_bypassed { "Bypassed" } else { "On" });
            }
            Command::Invert => {
                if !uses(values[TYPE], values[SLOPE]).gain {
                    return say("This type has no gain");
                }
                let gain = -values[GAIN];
                let what = format!("Invert gain of band {number}");
                self.change(&what, &[(of_band(band, GAIN), gain)]);
                say(&format!("{} dB", model::short(gain, 2)));
            }
            Command::Reset => {
                let what = format!("Reset band {number}");
                self.change(&what, &set_band(band, model::new_band()));
                say(&format!("Band {number} reset"));
            }
            Command::SplitLeftRight => self.split(band, false),
            Command::SplitMidSide => self.split(band, true),
            Command::Previous => self.step(Step::Up),
            Command::Next => self.step(Step::Down),
            _ => {}
        }
    }

    fn step(&self, step: Step) {
        self.list.step(step);
        // in the list the screen reader reads the row itself
        if !self.list.has_focus()
            && let Some(row) = self.list.selected_label()
        {
            say(&row);
        }
    }

    fn set_bypassed(&self, is_bypassed: bool) {
        let Some(band) = self.selected() else { return };
        let what = format!("Bypass of band {}", band + 1);
        let state = if is_bypassed { BYPASSED } else { ON };
        self.change(&what, &[(of_band(band, STATE), state)]);
    }

    /// Puts a band in the first free place, and goes there.
    fn add(&self, what: &str, values: Band) {
        let free = self.model.borrow().free_band();
        let Some(band) = free else {
            return say("All 24 bands are in use");
        };
        self.change(what, &set_band(band, values));
        self.list.select(Some(&band));
        self.show_band(false);
        self.focus();
    }

    fn split(&self, band: usize, mid_side: bool) {
        let (values, free) = {
            let model = self.model.borrow();
            (model.band(band), model.free_band())
        };
        let Some([first, second]) = model::split(values, mid_side) else {
            return say("Only a stereo band can be split");
        };
        let Some(free) = free else {
            return say("All 24 bands are in use");
        };
        let mut to = set_band(band, first);
        to.extend(set_band(free, second));
        self.change(&format!("Split band {}", band + 1), &to);
        let (one, other) = if mid_side {
            ("Mid", "side")
        } else {
            ("Left", "right")
        };
        say(&format!(
            "{one} is band {}, {other} is band {}",
            band + 1,
            free + 1
        ));
    }

    fn travel(&self, back: bool) {
        self.let_go(true);
        let step = {
            let mut model = self.model.borrow_mut();
            if back { model.undo() } else { model.redo() }
        };
        let Some((what, changed)) = step else {
            return say(if back {
                "Nothing to undo"
            } else {
                "Nothing to redo"
            });
        };
        self.tell(&changed);
        say(&format!(
            "{}: {what}",
            if back { "Undone" } else { "Redone" }
        ));
    }
}

fn show_slider(slider: &ExactSlider, value: f64, moves: bool) {
    if (slider.value() - value).abs() > 1e-9 && !(moves && slider.has_focus()) {
        // a value between two steps of the slider is shown as the nearest
        let _ = slider.set_value(value);
    }
}

fn show_check(control: &CheckBox, is_checked: bool) {
    if control.is_checked() != is_checked {
        control.set_value(is_checked);
    }
}

fn enable(control: &dyn WxWidget, enabled: bool) {
    if control.is_enabled() != enabled {
        control.enable(enabled);
    }
}
