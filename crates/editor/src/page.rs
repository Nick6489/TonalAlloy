// SPDX-License-Identifier: AGPL-3.0-only
//! One tab: the bands of an instance, the settings of the selected one, and the output.

use crate::app::id_of_command;
use crate::model::{
    self, ATTACK_STEPS, BYPASSED, Band, FREQUENCY_STEPS, GAIN_STEPS, Instance, OFF, ON, Q_STEPS,
    RELEASE_STEPS, RMS_STEPS, SCALE_STEPS, Steps, Values, WIDTH_STEPS, real_slope, set_band, uses,
    uses_dynamic, uses_hidden,
};
use crate::speech::say;
use exact_slider::{ExactSlider, Mapping};
use quiet_list::{QuietList, Select, Step};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use tonal_alloy_design::FilterSpec;
use tonal_alloy_dsp::Audition;
use tonal_alloy_preset as preset;
use tonal_alloy_protocol::params::*;
use tonal_alloy_protocol::{Edit, Loudness, Message, Track};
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
    /// By its place in [`model::SOLOS`].
    Solo(usize),
    Invert,
    Reset,
    SplitLeftRight,
    SplitMidSide,
    GoToList,
    Previous,
    Next,
    Dynamics,
    SpeakMovement,
    MatchLoudness,
    SpeakCompensation,
    Switch,
    CopyToOther,
}

impl Command {
    /// Every command with its menu item and help.
    pub const ALL: [(Self, &str, &str); 29] = [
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
            Self::Solo(1),
            "&Range of the Band\tF6",
            "Hear only the part of the sound that the band works on",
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
        (
            Self::Dynamics,
            "D&ynamics\tCtrl+T",
            "Let the gain of the band follow the level of the sound, or not",
        ),
        (
            Self::Solo(2),
            "&Detector\tShift+F6",
            "Hear what the detector of the band hears",
        ),
        (
            Self::Solo(3),
            "De&lta of the Band\tCtrl+F6",
            "Hear only what the band changes",
        ),
        (
            Self::Solo(4),
            "Delta of Its D&ynamics\tCtrl+Shift+F6",
            "Hear only what the dynamics of the band do",
        ),
        (
            Self::Solo(5),
            "Delta &Without Dynamics\tCtrl+Alt+F6",
            "Hear only what the band would do if its gain did not move",
        ),
        (
            Self::Solo(6),
            "Delta of the &Equalizer\tAlt+F6",
            "Hear only what all bands together change",
        ),
        (
            Self::Solo(7),
            "Delta of &All Dynamics\tAlt+Shift+F6",
            "Hear only what the dynamics of all bands do",
        ),
        (
            Self::Solo(8),
            "Delta of the Equalizer Without Dyna&mics\tCtrl+Alt+Shift+F6",
            "Hear only what all bands would do if no gain moved",
        ),
        (
            Self::SpeakMovement,
            "&Speak Gain Movement\tF7",
            "Say how far the dynamics move the gain of the band",
        ),
        (
            Self::MatchLoudness,
            "&Match Loudness\tCtrl+M",
            "Listen to the sound, and then make it as loud after the equalizer as before",
        ),
        (
            Self::SpeakCompensation,
            "S&peak Loudness Compensation\tShift+F7",
            "Say how much gain the loudness compensation adds",
        ),
        (
            Self::Switch,
            "&Switch Between A and B\tF8",
            "Hear the other of two settings of the whole equalizer",
        ),
        (
            Self::CopyToOther,
            "&Copy to the Other Setting\tShift+F8",
            "Make the other of the settings A and B equal to this one",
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

/// How the undo step of an imported preset begins.
const IMPORT: &str = "Import preset ";

/// This many seconds of sound are needed to match the loudness.
const ENOUGH: f64 = 2.0;

pub struct Page {
    panel: Panel,
    model: RefCell<Instance>,
    edits: RefCell<Sender<Message>>,
    clipboard: Rc<Cell<Option<Band>>>,
    /// A row is a band in a set of bands.
    list: QuietList<(u32, usize)>,
    /// Counts the sets. The list keeps the row with the focus as it was read; after a preset
    /// replaces all bands, rows of a new set are read anew.
    set: Cell<u32>,
    add: Button,
    delete: Button,
    /// Settings of the selected band, by field.
    choices: Vec<(usize, Choice)>,
    sliders: Vec<(usize, ExactSlider)>,
    /// The labels of the choices that are not always shown.
    labels: Vec<(usize, StaticText)>,
    /// Which of the settings that are not always shown are.
    shown: RefCell<Vec<usize>>,
    bypass: CheckBox,
    solo: Choice,
    /// How far the dynamics move the gain, for the eye.
    moved_label: StaticText,
    /// Settings of the whole equalizer, by index.
    output: [(usize, ExactSlider); 3],
    switches: [(usize, CheckBox); 5],
    /// The phase, its resolution, which is only shown for linear phase, as is the last switch, and
    /// the channels that are let through.
    phase: [(usize, StaticText, Choice); 3],
    /// Which of the settings A and B is heard.
    setting: Choice,
    /// How much gain the compensation adds, for the eye.
    compensation_label: StaticText,
    /// Whether the plugin is measuring the loudness for us.
    listens: Cell<bool>,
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

/// A choice with its label, which can be hidden while it does nothing.
fn hidden_choice(form: &Form<Panel>, parent: &Panel, index: usize) -> (StaticText, Choice) {
    let name = sentence(param(index).field.name);
    let label = StaticText::builder(parent).with_label(&name).build();
    let control = Choice::builder(parent).build();
    if let Range::Choice(names) = param(index).field.range {
        names.iter().for_each(|n| control.append(n));
    }
    control.set_accessibility_label(&name);
    let sides = SizerFlag::Left | SizerFlag::Right | SizerFlag::Top;
    form.sizer().add(&label, 0, sides, 8);
    form.sizer().add(&control, 0, sides | SizerFlag::Expand, 4);
    (label, control)
}

/// `Target Gain` as it looks in the window: `Target gain`. Abbreviations stay.
fn sentence(name: &str) -> String {
    let mut words = name.split(' ');
    let first = words.next().unwrap_or_default().to_string();
    words.fold(first, |text, word| {
        let is_short = word.chars().all(|c| c.is_uppercase());
        let word = if is_short {
            word.into()
        } else {
            word.to_lowercase()
        };
        format!("{text} {word}")
    })
}

/// How the dynamics look: in the order of the Tab key, the second half in a column of its own.
const DYNAMIC_ROWS: [[usize; 14]; 2] = [
    [
        TARGET_GAIN,
        SPECTRAL,
        SPECTRAL_THRESHOLD,
        SPECTRAL_WIDTH,
        THRESHOLD_MODE,
        THRESHOLD_REFERENCE,
        THRESHOLD,
        RELATIVE_THRESHOLD,
        THRESHOLD_OFFSET,
        KNEE,
        KNEE_SCALE,
        ATTACK,
        RELEASE,
        SMOOTHNESS,
    ],
    [
        RMS_LENGTH,
        RMS_MIX,
        DETECTOR_SOURCE,
        DETECTOR_CHANNELS,
        DETECTOR_LINK,
        DETECTOR_FILTER,
        DETECTOR_TYPE,
        DETECTOR_SLOPE,
        DETECTOR_FREQUENCY,
        DETECTOR_Q,
        // the rest of the array
        0,
        0,
        0,
        0,
    ],
];

fn look_of(field: usize) -> Look {
    let (resolution, precision, steps) = match field {
        DETECTOR_FREQUENCY => (0.001, 3, FREQUENCY_STEPS),
        DETECTOR_Q => (0.001, 3, Q_STEPS),
        ATTACK => (0.01, 2, ATTACK_STEPS),
        RELEASE => (0.01, 2, RELEASE_STEPS),
        RMS_LENGTH => (0.01, 2, RMS_STEPS),
        SPECTRAL_WIDTH => (0.001, 3, WIDTH_STEPS),
        KNEE_SCALE | SMOOTHNESS | RMS_MIX | STRENGTH => (0.01, 2, SCALE_STEPS),
        _ => (0.01, 2, GAIN_STEPS),
    };
    let detent = matches!(field, TARGET_GAIN | THRESHOLD_OFFSET).then_some(0.0);
    Look {
        name: sentence(param(of_band(0, field)).field.name),
        resolution,
        precision,
        steps,
        detent: if field == KNEE_SCALE {
            Some(100.0)
        } else {
            detent
        },
    }
}

struct Look {
    name: String,
    resolution: f64,
    precision: u32,
    steps: Steps,
    detent: Option<f64>,
}

fn slider(form: &Form<Panel>, parent: &Panel, index: usize, look: &Look) -> ExactSlider {
    let p = param(index);
    let (min, max, mapping) = match p.field.range {
        Range::Log(min, max) => (min, max, Mapping::Logarithmic),
        // from 0, so no ratios. The keys have fixed steps anyway
        Range::Linear(min, max) | Range::Shifted(min, max, _) => (min, max, Mapping::Linear),
        Range::Choice(_) => unreachable!("a choice is no slider"),
    };
    let slider = ExactSlider::builder(parent)
        .with_name(look.name.as_str())
        .with_range(min, max)
        .with_value(p.field.default)
        .with_default_value(p.field.default)
        .with_detent(look.detent)
        .with_resolution(look.resolution)
        .with_precision(look.precision as _)
        .with_step(look.steps.arrow)
        .with_page_step(look.steps.page)
        .with_unit(p.field.unit)
        .with_mapping(mapping)
        .with_value_label(true)
        .build()
        .expect("the ranges and steps are fixed and valid");
    let sides = SizerFlag::Expand | SizerFlag::Left | SizerFlag::Right | SizerFlag::Top;
    form.sizer().add(&slider, 0, sides, 8);
    slider.on_validation_error(|problem| say(&problem));
    // ExactSlider leaves keys with modifiers alone. They are caught where it catches its own: at
    // the window inside it that has the focus and bears its name. While a number is typed, the
    // focus is elsewhere, and Shift selects text.
    let host = slider
        .find_window_by_name(&look.name)
        .and_then(|w| w.as_widget::<Host>())
        .expect("a slider contains a window of its name");
    let (moved, steps) = (slider.clone(), look.steps);
    let on_key = move |event: WindowEventData| {
        let step = if let WindowEventData::Keyboard(key) = &event {
            step_of(key, &steps)
        } else {
            None
        };
        event.skip(step.is_none());
        if let Some(step) = step {
            // in range, so it cannot fail
            let _ = moved.set_value_notify((moved.value() + step).clamp(min, max), true);
        }
    };
    host.on_char_hook(on_key.clone());
    host.on_key_down(on_key);
    slider
}

/// The window inside an ExactSlider that has the focus.
#[cfg(windows)]
type Host = Panel;
#[cfg(not(windows))]
type Host = Slider;

/// How far a key with modifiers moves a slider, if it does.
fn step_of(key: &wxdragon::event::window_events::KeyboardEvent, steps: &Steps) -> Option<f64> {
    let (is_page, sign) = match key.get_key_code()? {
        WXK_UP | WXK_RIGHT | WXK_NUMPAD_UP | WXK_NUMPAD_RIGHT => (false, 1.0),
        WXK_DOWN | WXK_LEFT | WXK_NUMPAD_DOWN | WXK_NUMPAD_LEFT => (false, -1.0),
        WXK_PAGEUP | WXK_NUMPAD_PAGEUP => (true, 1.0),
        WXK_PAGEDOWN | WXK_NUMPAD_PAGEDOWN => (true, -1.0),
        _ => return None,
    };
    if key.alt_down() {
        return None;
    }
    let step = steps.with_modifiers(is_page, key.shift_down(), key.control_down())?;
    Some(sign * step)
}

impl Page {
    pub fn new(
        tabs: &Notebook,
        model: Instance,
        edits: Sender<Message>,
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
            name: "Frequency".into(),
            resolution: 0.001,
            precision: 3,
            steps: FREQUENCY_STEPS,
            detent: None,
        };
        let gain = Look {
            name: "Gain".into(),
            resolution: 0.01,
            precision: 2,
            steps: GAIN_STEPS,
            detent: Some(0.0),
        };
        let q = Look {
            name: "Q".into(),
            resolution: 0.001,
            precision: 3,
            steps: Q_STEPS,
            detent: None,
        };
        let mut sliders: Vec<_> = [(FREQUENCY, frequency), (GAIN, gain), (Q, q)]
            .map(|(field, look)| (field, slider(&form, &panel, of_band(0, field), &look)))
            .into();
        let slope = choice(&form, "&Slope", SLOPE);
        let strength = slider(&form, &panel, of_band(0, STRENGTH), &look_of(STRENGTH));
        strength.show(false);
        sliders.push((STRENGTH, strength));
        let channels = choice(&form, "C&hannels", CHANNELS);
        let dynamics = choice(&form, "Dyna&mics", DYNAMICS);
        let mut choices = vec![kind, slope, channels, dynamics];
        let mut labels = Vec::new();
        let moved_label = StaticText::builder(&panel)
            .with_label(&movement_text(0.0))
            .build();
        moved_label.show(false);
        let columns = DYNAMIC_ROWS.map(|fields| {
            let form = Form::new(panel);
            if fields[0] == TARGET_GAIN {
                let sides = SizerFlag::Expand | SizerFlag::Left | SizerFlag::Top;
                form.sizer().add(&moved_label, 0, sides, 8);
            }
            for field in fields.into_iter().filter(|f| *f != 0) {
                let index = of_band(0, field);
                if matches!(param(index).field.range, Range::Choice(_)) {
                    let (label, control) = hidden_choice(&form, &panel, index);
                    label.show(false);
                    control.show(false);
                    labels.push((field, label));
                    choices.push((field, control));
                } else {
                    let control = slider(&form, &panel, index, &look_of(field));
                    control.show(false);
                    sliders.push((field, control));
                }
            }
            form.sizer()
        });
        let bypass = form.check_box("B&ypass band");
        let solo = form.labeled_above("S&olo", false, |p| Choice::builder(p).build());
        model::SOLOS.iter().for_each(|name| solo.append(name));
        solo.set_accessibility_label("Solo");
        let right = form;

        let form = Form::new(panel);
        let setting = form.labeled_above("Setting A or B", false, |p| Choice::builder(p).build());
        ["A", "B"].iter().for_each(|name| setting.append(name));
        setting.set_accessibility_label("Setting A or B");
        let output_gain = Look {
            name: "Output gain".into(),
            resolution: 0.01,
            precision: 2,
            steps: GAIN_STEPS,
            detent: Some(0.0),
        };
        let scale = Look {
            name: "Gain scale".into(),
            resolution: 0.01,
            precision: 2,
            steps: SCALE_STEPS,
            detent: Some(100.0),
        };
        let lookahead = Look {
            name: "Lookahead".into(),
            resolution: 0.01,
            precision: 2,
            steps: RMS_STEPS,
            detent: None,
        };
        let output = [
            (OUTPUT_GAIN, output_gain),
            (GAIN_SCALE, scale),
            (LOOKAHEAD, lookahead),
        ]
        .map(|(index, look)| (index, slider(&form, &panel, index, &look)));
        let compensation = form.check_box("Loudness compensation");
        let compensation_label = StaticText::builder(&panel)
            .with_label(&compensation_text(0.0))
            .build();
        compensation_label.show(false);
        let sides = SizerFlag::Expand | SizerFlag::Left | SizerFlag::Top;
        form.sizer().add(&compensation_label, 0, sides, 8);
        let global_choice = |index| {
            let (label, control) = hidden_choice(&form, &panel, index);
            (index, label, control)
        };
        let [phase, resolution] = [PHASE, RESOLUTION].map(global_choice);
        let linear_dynamics = form.check_box("Linear phase for dynamic bands");
        let parallel = form.check_box("Pa&rallel form");
        let through = global_choice(OUTPUT_CHANNELS);
        let invert = form.check_box("Invert &polarity");
        let bypass_all = form.check_box("Byp&ass equalizer");
        let below = form;

        let column = BoxSizer::builder(Orientation::Vertical).build();
        column.add_sizer(&left.sizer(), 1, SizerFlag::Expand, 0);
        column.add_sizer(&below.sizer(), 0, SizerFlag::Expand, 0);
        let row = BoxSizer::builder(Orientation::Horizontal).build();
        row.add_sizer(&column, 1, SizerFlag::Expand, 0);
        row.add_sizer(&right.sizer(), 1, SizerFlag::Expand, 0);
        for column in &columns {
            row.add_sizer(column, 1, SizerFlag::Expand, 0);
        }
        panel.set_sizer(row, true);

        let page = Rc::new(Self {
            panel,
            model: RefCell::new(model),
            edits: RefCell::new(edits),
            clipboard,
            list,
            set: Cell::default(),
            add,
            delete,
            choices,
            sliders,
            labels,
            shown: RefCell::default(),
            bypass,
            solo,
            moved_label,
            output,
            switches: [
                (PARALLEL, parallel),
                (INVERT, invert),
                (BYPASS, bypass_all),
                (LINEAR_DYNAMICS, linear_dynamics),
                (COMPENSATION, compensation),
            ],
            phase: [phase, resolution, through],
            setting,
            compensation_label,
            listens: Cell::default(),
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
        let (on, solo) = (page.clone(), self.solo);
        solo.on_selection_changed(move |_| {
            on(&|p| {
                if let Some(place) = solo.get_selection() {
                    p.choose_solo(place as usize);
                }
            });
        });
        let (on, setting) = (page.clone(), self.setting);
        setting.on_selection_changed(move |_| {
            on(&|p| {
                if setting.get_selection() != Some(u32::from(p.model.borrow().is_b)) {
                    p.switch();
                }
            });
        });
        for &(index, _, control) in &self.phase {
            let on = page.clone();
            control.on_selection_changed(move |_| {
                on(&|p| {
                    if let Some(value) = control.get_selection() {
                        p.change(&param(index).name(), &[(index, f64::from(value))]);
                    }
                });
            });
        }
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

    pub fn reconnect(&self, edits: Sender<Message>) {
        self.edits.replace(edits);
        // the plugin has ended it, too
        self.model.borrow_mut().solo = None;
        self.listens.set(false);
        self.held.borrow_mut().clear();
        self.recent.borrow_mut().clear();
    }

    fn selected(&self) -> Option<usize> {
        Some(self.list.selected()?.1)
    }

    pub fn values(&self) -> Values {
        self.let_go(true);
        self.model.borrow().values
    }

    /// What to call a preset of this track.
    pub fn file_name(&self) -> String {
        preset::file_name(&self.model.borrow().track.name)
    }

    /// How many bands are not in use.
    pub fn free_bands(&self) -> usize {
        self.model.borrow().free_bands().len()
    }

    /// Adds bands beside those that are there, as one change with undo, and goes to the first.
    /// Those for which there is no room are left out.
    pub fn add_bands(&self, what: &str, filters: &[FilterSpec]) {
        let free = self.model.borrow().free_bands();
        let Some(&first) = free.first() else { return };
        let to: Vec<_> = free
            .iter()
            .zip(filters)
            .flat_map(|(place, filter)| set_band(*place, model::band_of(filter)))
            .collect();
        self.change(what, &to);
        self.list.select(Some(&(self.set.get(), first)));
        self.show_band(false);
        self.focus();
    }

    /// The bands with what each does at a frequency, as lines to choose from.
    pub fn bands_at(&self, hz: f64) -> Vec<(usize, String)> {
        self.let_go(true);
        self.model.borrow().bands_at(hz)
    }

    /// Goes to a band in the list, if it is still there.
    pub fn go_to_band(&self, band: usize) {
        self.list.select(Some(&(self.set.get(), band)));
        self.show_band(false);
        self.focus();
    }

    /// Replaces everything by a preset, as one change with undo.
    pub fn import(&self, name: &str, to: &[(usize, f64)]) {
        if self.model.borrow().solo.is_some() {
            // it would go on with another band of the same number
            self.set_solo(None);
        }
        self.set.set(self.set.get() + 1);
        self.change(&format!("{IMPORT}{name}"), to);
        self.show_list();
        self.list.step(Step::Home);
        self.show_band(false);
        self.focus();
    }

    // ---- to the plugin

    fn send(&self, edit: Edit) {
        // without a connection the tab is about to go
        let _ = self.edits.borrow().send(Message::Edit(edit));
    }

    fn set_solo(&self, what: Option<Audition>) {
        self.model.borrow_mut().solo = what;
        let _ = self.edits.borrow().send(Message::Solo(what));
        self.show_all(false);
    }

    /// Solos what stands at a place in the window, if the selected band has it.
    fn choose_solo(&self, place: usize) {
        let what = model::solo_at(place, self.selected().unwrap_or(0));
        let is_for_band = what.is_some_and(|w| w.band().is_some());
        if is_for_band && self.selected().is_none() {
            say("No band selected");
            return self.show_band(false);
        }
        let problem = what.and_then(|w| self.model.borrow().problem_with(w));
        if let Some(problem) = problem {
            say(problem);
            // back to what is heard
            return self.show_band(false);
        }
        self.set_solo(what);
    }

    /// A key for a solo: the first time it begins, the second time it ends.
    fn toggle_solo(&self, place: usize) {
        let now = self.model.borrow().solo;
        let what = model::solo_at(place, self.selected().unwrap_or(0));
        if what.is_some() && what == now {
            self.set_solo(None);
            // the words of OSARA
            return say("Unsoloed");
        }
        self.choose_solo(place);
        let model = self.model.borrow();
        if model.solo != what {
            return;
        }
        let Some(what) = what else { return };
        let band = what.band().map(|b| model.band(b));
        let is_held = band.is_some_and(|b| b[STATE] == BYPASSED);
        let is_range = matches!(what, Audition::Range(_) | Audition::Detector(_));
        let but = if model.values[BYPASS] >= 0.5 {
            ", but the equalizer is bypassed"
        } else if is_held && !is_range {
            ", but the band is bypassed"
        } else {
            ""
        };
        let text = format!("Soloed {}", model::solo_name(what));
        say(&format!("{}{but}", text.trim_end()));
    }

    pub fn receive_movement(&self, moved: &[(u32, f64)]) {
        let now = Instant::now();
        self.model.borrow_mut().receive_movement(moved, now);
        self.show_movement();
    }

    fn show_movement(&self) {
        let Some(band) = self.selected() else { return };
        let (current, _) = self.model.borrow().movement(band, Instant::now());
        let text = movement_text(current);
        if self.moved_label.get_label() != text {
            self.moved_label.set_label(&text);
        }
    }

    pub fn receive_loudness(&self, loudness: Loudness) {
        self.model.borrow_mut().loudness = loudness;
        self.show_compensation();
    }

    pub fn receive_other(&self, other: Option<Other>) {
        self.model.borrow_mut().set_other(other);
        self.show_all(true);
    }

    /// Has the plugin save the setting that is not heard.
    fn tell_other(&self) {
        let other = self.model.borrow().other();
        let _ = self.edits.borrow().send(Message::Other(other));
    }

    fn show_compensation(&self) {
        let (is_on, db) = {
            let model = self.model.borrow();
            let is_on = model.values[COMPENSATION] >= 0.5;
            (is_on, model.loudness.compensation_db)
        };
        let text = compensation_text(db);
        if self.compensation_label.get_label() != text {
            self.compensation_label.set_label(&text);
        }
        if self.compensation_label.is_shown() != is_on {
            self.compensation_label.show(is_on);
            self.panel.layout();
        }
    }

    /// Has the plugin measure the loudness from here on, or end it.
    fn listen(&self, is_on: bool) {
        self.listens.set(is_on);
        self.model.borrow_mut().loudness.seconds = 0.0;
        let _ = self.edits.borrow().send(Message::Measure(is_on));
    }

    /// The first time it listens, the second time it sets the output gain.
    fn match_loudness(&self) {
        if !self.listens.get() {
            self.listen(true);
            return say("Listening. Play the sound, then press Ctrl+M again");
        }
        let heard = self.model.borrow().loudness;
        if heard.seconds < ENOUGH {
            return say("Not enough sound yet. Still listening");
        }
        self.listen(false);
        let wanted = (heard.difference_db * -100.0).round() / 100.0;
        let gain = param(OUTPUT_GAIN).legal(wanted);
        // what is measured replaces what is estimated
        self.change(
            "Match loudness",
            &[(OUTPUT_GAIN, gain), (COMPENSATION, 0.0)],
        );
        let limit = if gain == wanted {
            ""
        } else {
            ", as far as it goes"
        };
        say(&format!("Output gain {} dB{limit}", model::short(gain, 2)));
    }

    /// Goes to the other of the settings A and B.
    fn switch(&self) {
        self.let_go(true);
        if self.model.borrow().solo.is_some() {
            // it would go on with another band of the same number
            self.set_solo(None);
        }
        let band = self.selected();
        let row = |band: Option<usize>| band.map(|b| self.model.borrow().describe(b));
        let before = row(band);
        let changed = self.model.borrow_mut().switch();
        self.tell_other();
        let is_there = band.is_some_and(|b| self.model.borrow().bands().contains(&b));
        if !is_there || row(band) != before {
            // the list keeps the row with the focus as it was read
            self.set.set(self.set.get() + 1);
        }
        self.tell(&changed);
        if is_there {
            self.list.select(band.map(|b| (self.set.get(), b)).as_ref());
        } else {
            self.list.step(Step::Home);
        }
        self.show_band(false);
        let model = self.model.borrow();
        let (this, other) = (model.letter(false), model.letter(true));
        say(&if changed.is_empty() {
            format!("{this}, the same as {other}")
        } else {
            this.into()
        });
    }

    /// One whole change, with undo.
    fn change(&self, what: &str, to: &[(usize, f64)]) {
        self.let_go(true);
        let changed = self.model.borrow_mut().change(what, to);
        self.tell(&changed);
    }

    /// Tells the plugin and shows what has changed here.
    fn tell(&self, changed: &[usize]) {
        if self.listens.get() && !changed.is_empty() {
            // what was heard until now is about other settings
            self.listen(true);
        }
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
        if self.listens.get() {
            self.listen(true);
        }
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
        if field == DYNAMICS && value == ON {
            return self.switch_on_dynamics(band);
        }
        let mut to = vec![(of_band(band, field), value)];
        if field == TYPE {
            // the new type may not exist at the old slope
            let slope = self.model.borrow().band(band)[SLOPE];
            to.push((of_band(band, SLOPE), real_slope(value, slope)));
        }
        self.change(&param(of_band(band, field)).name(), &to);
    }

    fn switch_on_dynamics(&self, band: usize) {
        let to = model::switch_on_dynamics(&self.model.borrow().band(band));
        let to: Vec<_> = to
            .into_iter()
            .map(|(field, value)| (of_band(band, field), value))
            .collect();
        self.change(&format!("Dynamics of band {}", band + 1), &to);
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
        let is_gone = {
            let model = self.model.borrow();
            model.solo.is_some_and(|what| {
                let is_there = |b| model.bands().contains(&b);
                !what.band().is_none_or(is_there) || model.problem_with(what).is_some()
            })
        };
        if is_gone {
            return self.set_solo(None);
        }
        self.show_list();
        self.show_band(moves);
        let values = self.model.borrow().values;
        for (index, slider) in &self.output {
            show_slider(slider, values[*index], moves);
        }
        for (index, control) in &self.switches {
            show_check(control, values[*index] >= 0.5);
        }
        self.show_phase(&values);
        self.show_compensation();
        let is_b = u32::from(self.model.borrow().is_b);
        if self.setting.get_selection() != Some(is_b) {
            self.setting.set_selection(is_b);
        }
    }

    fn show_phase(&self, values: &Values) {
        for (index, _, control) in &self.phase {
            let value = values[*index] as u32;
            if control.get_selection() != Some(value) {
                control.set_selection(value);
            }
        }
        let is_linear = values[PHASE] >= 0.5;
        // in linear phase there is no parallel form
        enable(&self.switches[0].1, !is_linear);
        let (_, label, control) = &self.phase[1];
        let (_, dynamics) = &self.switches[3];
        // spectral dynamics use the same filter, whatever the phase is
        let is_spectral = (0..model::BANDS).any(|b| values[of_band(b, SPECTRAL)] >= 0.5);
        let has_resolution = is_linear || is_spectral;
        if control.is_shown() != has_resolution || dynamics.is_shown() != is_linear {
            // a hidden control cannot keep the focus
            let lost = !has_resolution && control.has_focus() || !is_linear && dynamics.has_focus();
            label.show(has_resolution);
            control.show(has_resolution);
            dynamics.show(is_linear);
            self.panel.layout();
            if lost {
                self.phase[0].2.set_focus();
            }
        }
    }

    fn show_list(&self) {
        let rows = {
            let model = self.model.borrow();
            let bands = model.bands();
            bands
                .iter()
                .map(|b| ((self.set.get(), *b), model.describe(*b)))
                .collect()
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
            let is_used = match *field {
                SLOPE => uses.slope,
                DYNAMICS => uses.gain,
                _ => true,
            };
            enable(control, band.is_some() && is_used);
        }
        for (field, slider) in &self.sliders {
            show_slider(slider, values[*field], moves);
            let is_used = match *field {
                FREQUENCY => uses.frequency,
                GAIN => uses.gain,
                Q => uses.q,
                _ => true,
            };
            enable(slider, band.is_some() && is_used);
        }
        self.show_dynamics(band.is_some().then_some(&values));
        self.show_movement();
        show_check(&self.bypass, values[STATE] == BYPASSED);
        enable(&self.bypass, band.is_some());
        let place = model::solo_place(self.model.borrow().solo, band) as u32;
        if self.solo.get_selection() != Some(place) {
            self.solo.set_selection(place);
        }
        enable(&self.delete, band.is_some());
    }

    /// Shows the strength and the dynamics where they do something, and hides the others, so that the
    /// Tab key does not stop at them.
    fn show_dynamics(&self, band: Option<&Band>) {
        let fields = (TARGET_GAIN..FIELDS).filter(|f| band.is_some_and(|b| uses_hidden(b, *f)));
        let wanted: Vec<_> = fields.collect();
        if *self.shown.borrow() == wanted {
            return;
        }
        let is_shown = |field: &usize| *field < TARGET_GAIN || wanted.contains(field);
        // a hidden control cannot keep the focus
        let is_lost = |field: &usize, has_focus: bool| has_focus && !is_shown(field);
        let lost = self.choices.iter().any(|(f, c)| is_lost(f, c.has_focus()))
            || self.sliders.iter().any(|(f, c)| is_lost(f, c.has_focus()));
        for (field, control) in &self.choices {
            control.show(is_shown(field));
        }
        for (field, label) in &self.labels {
            label.show(is_shown(field));
        }
        for (field, control) in &self.sliders {
            control.show(is_shown(field));
        }
        self.moved_label.show(is_shown(&TARGET_GAIN));
        self.shown.replace(wanted);
        self.panel.layout();
        if lost {
            self.focus();
        }
    }

    fn context_menu(&self) {
        let mut menu = Menu::builder();
        for (i, (command, label, help)) in Command::ALL.iter().enumerate() {
            let is_for_band = !matches!(
                command,
                Command::GoToList
                    | Command::Previous
                    | Command::Next
                    | Command::SpeakMovement
                    | Command::MatchLoudness
                    | Command::SpeakCompensation
                    | Command::Switch
                    | Command::CopyToOther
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
            Command::Solo(place) => return self.toggle_solo(place),
            Command::MatchLoudness => return self.match_loudness(),
            Command::Switch => return self.switch(),
            Command::CopyToOther => {
                self.let_go(true);
                self.model.borrow_mut().copy_to_other();
                self.tell_other();
                let model = self.model.borrow();
                let (this, other) = (model.letter(false), model.letter(true));
                return say(&format!("{this} copied to {other}"));
            }
            Command::SpeakCompensation => {
                let model = self.model.borrow();
                return say(&if model.values[COMPENSATION] >= 0.5 {
                    compensation_text(model.loudness.compensation_db)
                } else {
                    "Loudness compensation is off".into()
                });
            }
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
            Command::SpeakMovement => {
                if !uses_dynamic(&values, TARGET_GAIN) {
                    return say("This band is not dynamic");
                }
                let (now, farthest) = self.model.borrow().movement(band, Instant::now());
                say(&spoken_movement(now, farthest));
            }
            Command::Invert => {
                if !uses(values[TYPE], values[SLOPE]).gain {
                    return say("This type has no gain");
                }
                let gain = -values[GAIN];
                let what = format!("Invert gain of band {number}");
                let mut to = vec![(of_band(band, GAIN), gain)];
                if values[DYNAMICS] != OFF {
                    to.push((of_band(band, TARGET_GAIN), -values[TARGET_GAIN]));
                }
                self.change(&what, &to);
                say(&format!("{} dB", model::short(gain, 2)));
            }
            Command::Dynamics => {
                if !uses(values[TYPE], values[SLOPE]).gain {
                    return say("This type has no gain that could be dynamic");
                }
                if values[DYNAMICS] == OFF {
                    self.switch_on_dynamics(band);
                    let target = self.model.borrow().band(band)[TARGET_GAIN];
                    say(&format!(
                        "Dynamics on, target {} dB",
                        model::short(target, 2)
                    ));
                } else {
                    let what = format!("Dynamics of band {number}");
                    self.change(&what, &[(of_band(band, DYNAMICS), OFF)]);
                    say("Dynamics off");
                }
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
        self.list.select(Some(&(self.set.get(), band)));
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
        if what.starts_with(IMPORT) {
            self.set.set(self.set.get() + 1);
        }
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

fn compensation_text(db: f64) -> String {
    format!("Compensation: {} dB", signed(db))
}

fn movement_text(db: f64) -> String {
    format!("Gain moves by {} dB", signed(db))
}

/// Where the gain is now, and how far it went in the last seconds if that was farther.
fn spoken_movement(now: f64, farthest: f64) -> String {
    if now.abs() < 0.05 && farthest.abs() < 0.05 {
        return "The gain is not moving".into();
    }
    let text = format!("{} dB", signed(now));
    if (farthest - now).abs() < 0.1 {
        text
    } else {
        format!("{text}, up to {} dB", signed(farthest))
    }
}

/// With a sign in front, since it is a change.
fn signed(db: f64) -> String {
    let text = model::short(db, 1);
    if text.starts_with('-') || text == "0" {
        text
    } else {
        format!("+{text}")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movement_is_said_in_few_words() {
        for (now, farthest, text) in [
            (0.0, 0.0, "The gain is not moving"),
            (-3.24, -3.24, "-3.2 dB"),
            (-1.0, -6.5, "-1 dB, up to -6.5 dB"),
            (0.0, 4.0, "0 dB, up to +4 dB"),
        ] {
            assert_eq!(spoken_movement(now, farthest), text);
        }
    }

    /// Two commands on one key would hide one of them.
    #[test]
    fn every_key_does_one_thing() {
        let keys = Command::ALL.map(|(_, label, _)| label.split('\t').nth(1).unwrap_or_default());
        for (i, key) in keys.iter().enumerate() {
            assert!(!key.is_empty() && !keys[..i].contains(key), "{key}");
        }
    }
}
