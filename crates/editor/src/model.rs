// SPDX-License-Identifier: AGPL-3.0-only
//! What the editor knows and can do, without any window.

use tonal_alloy_design::{FilterSpec, FilterType, Slope};
use tonal_alloy_protocol::Track;
use tonal_alloy_protocol::params::*;

/// How many bands there are.
pub const BANDS: usize = 24;

pub const OFF: f64 = 0.0;
pub const BYPASSED: f64 = 1.0;
pub const ON: f64 = 2.0;

const LEFT: f64 = 1.0;
const RIGHT: f64 = 2.0;
const MID: f64 = 3.0;
const SIDE: f64 = 4.0;

/// The values of all parameters.
pub type Values = [f64; COUNT];
/// The values of one band.
pub type Band = [f64; FIELDS];

/// What a type makes of the other settings.
pub struct Uses {
    pub frequency: bool,
    pub gain: bool,
    pub slope: bool,
    pub q: bool,
}

/// The slope a band really has: a bell, notch or band pass starts at 12 dB per octave.
pub fn real_slope(kind: f64, slope: f64) -> f64 {
    if matches!(kind as usize, 0 | 5 | 6) {
        slope.max(1.0)
    } else {
        slope
    }
}

/// Which settings change the sound of a band with this type and slope.
pub fn uses(kind: f64, slope: f64) -> Uses {
    // in the order of the choices: bell, low shelf, low pass, high shelf, high pass, notch,
    // band pass, tilt shelf, flat tilt, all pass, flat gain
    let has_slope = !matches!(kind as usize, 8 | 10);
    Uses {
        frequency: kind as usize != 10,
        gain: matches!(kind as usize, 0 | 1 | 3 | 7 | 8 | 10),
        slope: has_slope,
        // a first-order filter has no Q
        q: has_slope && real_slope(kind, slope) >= 1.0,
    }
}

/// Whether one of the settings of dynamics does anything in this band. Only those are shown.
pub fn uses_dynamic(band: &Band, field: usize) -> bool {
    let is = |field: usize| band[field] >= 0.5;
    if !uses(band[TYPE], band[SLOPE]).gain {
        return false;
    }
    if field == DYNAMICS {
        return true;
    }
    let (is_automatic, is_relative) = (is(THRESHOLD_MODE), is(THRESHOLD_REFERENCE));
    let is_linked = is(DETECTOR_FILTER);
    let listens_to_all = if is_linked {
        // only bells and shelves have a range of their own
        !matches!(band[TYPE] as usize, 0 | 1 | 3)
    } else {
        band[DETECTOR_TYPE] >= 2.5
    };
    band[DYNAMICS] != OFF
        && match field {
            THRESHOLD => !is_automatic && !is_relative,
            RELATIVE_THRESHOLD => !is_automatic && is_relative,
            KNEE => !is_automatic,
            THRESHOLD_OFFSET | KNEE_SCALE => is_automatic,
            RMS_MIX => band[RMS_LENGTH] > 0.0,
            DETECTOR_TYPE => !is_linked,
            DETECTOR_SLOPE => !listens_to_all,
            DETECTOR_FREQUENCY => !is_linked && !listens_to_all,
            DETECTOR_Q => !is_linked && !is(DETECTOR_TYPE),
            _ => true,
        }
}

/// What switching the dynamics of a band on changes. The first time, the gain gets somewhere to
/// go, and the detector listens to the channels of the band.
pub fn switch_on_dynamics(band: &Band) -> Vec<(usize, f64)> {
    let mut to = vec![(DYNAMICS, ON)];
    let is_new = band[DYNAMICS] == OFF && (band[TARGET_GAIN] == band[GAIN] || is_untouched(band));
    if is_new {
        let target = if band[GAIN] < -24.0 { 6.0 } else { -6.0 };
        to.push((TARGET_GAIN, band[GAIN] + target));
        to.push((DETECTOR_CHANNELS, band[CHANNELS]));
    }
    to
}

/// Whether all dynamics of a band are as they start.
fn is_untouched(band: &Band) -> bool {
    (DYNAMICS..FIELDS).all(|f| band[f] == param(of_band(0, f)).field.default)
}

/// One instance of the plugin, as the editor sees it.
pub struct Instance {
    pub id: u64,
    pub track: Track,
    pub values: Values,
    /// The band heard alone. The plugin forgets it with the connection.
    pub solo: Option<usize>,
    undo: Vec<Step>,
    redo: Vec<Step>,
}

struct Step {
    what: String,
    before: Values,
}

/// Enough to go back through a long session.
const MAX_UNDO: usize = 200;

impl Instance {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            track: Track::default(),
            values: std::array::from_fn(|i| param(i).field.default),
            solo: None,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// What its tab is called: the number and name of the track, as far as the host tells.
    pub fn title(&self) -> String {
        match (self.track.number, self.track.name.trim()) {
            (0, "") => "Unnamed track".into(),
            (0, name) => name.into(),
            (number, "") => format!("Track {number}"),
            (number, name) => format!("{number}: {name}"),
        }
    }

    /// Takes over values from the plugin. Returns whether anything changed.
    pub fn receive(&mut self, values: &[(u32, f64)]) -> bool {
        let mut changed = false;
        for &(id, value) in values {
            if let Some(i) = index_of(id) {
                changed |= std::mem::replace(&mut self.values[i], value) != value;
            }
        }
        changed
    }

    pub fn band(&self, band: usize) -> Band {
        std::array::from_fn(|f| self.values[of_band(band, f)])
    }

    /// The bands in use, in order.
    pub fn bands(&self) -> Vec<usize> {
        (0..BANDS).filter(|b| self.band(*b)[STATE] != OFF).collect()
    }

    /// The bands that are not in use, in order.
    pub fn free_bands(&self) -> Vec<usize> {
        (0..BANDS).filter(|b| self.band(*b)[STATE] == OFF).collect()
    }

    /// The first band that is not in use.
    pub fn free_band(&self) -> Option<usize> {
        self.free_bands().first().copied()
    }

    /// Describes a band in one line: what matters, and nothing that does not.
    pub fn describe(&self, band: usize) -> String {
        let mut b = self.band(band);
        b[SLOPE] = real_slope(b[TYPE], b[SLOPE]);
        let text = |f: usize| param(of_band(band, f)).format(b[f]);
        let uses = uses(b[TYPE], b[SLOPE]);
        let mut line = format!("{}: {}", band + 1, text(TYPE));
        if uses.frequency {
            line += &format!(", {}", frequency(b[FREQUENCY]));
        }
        if uses.gain {
            line += &format!(", {} dB", short(b[GAIN], 2));
        }
        if uses.q {
            line += &format!(", Q {}", short(b[Q], 2));
        }
        // 12 dB per octave is what a band starts with
        if uses.slope && b[SLOPE] != 1.0 {
            line += &format!(", {}", text(SLOPE));
        }
        if b[CHANNELS] != 0.0 {
            line += &format!(", {}", text(CHANNELS).to_lowercase());
        }
        if uses.gain && b[DYNAMICS] != OFF {
            line += &format!(", dynamic to {} dB", short(b[TARGET_GAIN], 2));
            if b[DYNAMICS] == BYPASSED {
                line += " but held";
            }
        }
        if b[STATE] == BYPASSED {
            line += ", bypassed";
        }
        if self.solo == Some(band) {
            line += ", soloed";
        }
        line
    }

    /// Remembers the present for undo, before a change called `what`.
    pub fn remember(&mut self, what: &str) {
        self.redo.clear();
        if self.undo.len() == MAX_UNDO {
            self.undo.remove(0);
        }
        self.undo.push(Step {
            what: what.into(),
            before: self.values,
        });
    }

    /// Changes values as one step. Returns the parameters that are different now.
    pub fn change(&mut self, what: &str, to: &[(usize, f64)]) -> Vec<usize> {
        let mut values = self.values;
        for &(i, value) in to {
            values[i] = param(i).legal(value);
        }
        if values == self.values {
            return Vec::new();
        }
        self.remember(what);
        self.replace(values)
    }

    fn replace(&mut self, values: Values) -> Vec<usize> {
        let old = std::mem::replace(&mut self.values, values);
        (0..COUNT).filter(|i| old[*i] != values[*i]).collect()
    }

    /// Takes back the last step. Returns what it was, and the parameters that changed.
    pub fn undo(&mut self) -> Option<(String, Vec<usize>)> {
        let step = self.undo.pop()?;
        self.redo.push(Step {
            what: step.what.clone(),
            before: self.values,
        });
        Some((step.what, self.replace(step.before)))
    }

    /// Does the last step taken back again.
    pub fn redo(&mut self) -> Option<(String, Vec<usize>)> {
        let step = self.redo.pop()?;
        self.undo.push(Step {
            what: step.what.clone(),
            before: self.values,
        });
        Some((step.what, self.replace(step.before)))
    }
}

/// The changes that make `band` equal to `to`.
pub fn set_band(band: usize, to: Band) -> Vec<(usize, f64)> {
    (0..FIELDS).map(|f| (of_band(band, f), to[f])).collect()
}

/// A band made of a filter.
pub fn band_of(filter: &FilterSpec) -> Band {
    let place = |found: Option<usize>| found.map_or(0.0, |i| i as f64);
    let mut band = new_band();
    band[TYPE] = place(FilterType::ALL.iter().position(|k| *k == filter.kind));
    band[SLOPE] = place(Slope::ALL.iter().position(|s| *s == filter.slope));
    band[FREQUENCY] = filter.frequency_hz;
    band[GAIN] = filter.gain_db;
    band[Q] = filter.q;
    band
}

/// A band as it starts, switched off.
pub fn default_band() -> Band {
    std::array::from_fn(|f| param(of_band(0, f)).field.default)
}

/// A new band: a bell at 1 kHz that does nothing yet.
pub fn new_band() -> Band {
    let mut band = default_band();
    band[STATE] = ON;
    band
}

/// The two bands a stereo band splits into, which together sound the same. `None` if it is
/// not stereo.
pub fn split(band: Band, mid_side: bool) -> Option<[Band; 2]> {
    if band[CHANNELS] != 0.0 {
        return None;
    }
    let to = if mid_side { [MID, SIDE] } else { [LEFT, RIGHT] };
    Some(to.map(|channels| {
        let mut half = band;
        half[CHANNELS] = channels;
        half
    }))
}

/// How far the keys move a slider. The same at every value, so that a step up and a step down
/// always cancel out.
#[derive(Clone, Copy)]
pub struct Steps {
    /// Ctrl+Shift with an arrow key.
    pub finest: f64,
    /// Shift with an arrow key.
    pub fine: f64,
    pub arrow: f64,
    pub page: f64,
    /// Shift with Page Up or Page Down.
    pub far: f64,
}

pub const FREQUENCY_STEPS: Steps = steps([0.1, 1.0, 10.0, 100.0, 1000.0]);
pub const GAIN_STEPS: Steps = steps([0.01, 0.1, 0.5, 3.0, 10.0]);
pub const Q_STEPS: Steps = steps([0.001, 0.01, 0.1, 1.0, 5.0]);
pub const SCALE_STEPS: Steps = steps([0.01, 0.1, 1.0, 10.0, 50.0]);
pub const ATTACK_STEPS: Steps = steps([0.01, 0.1, 1.0, 10.0, 100.0]);
pub const RELEASE_STEPS: Steps = steps([0.1, 1.0, 10.0, 100.0, 1000.0]);
pub const RMS_STEPS: Steps = steps([0.01, 0.1, 1.0, 5.0, 10.0]);

const fn steps([finest, fine, arrow, page, far]: [f64; 5]) -> Steps {
    Steps {
        finest,
        fine,
        arrow,
        page,
        far,
    }
}

impl Steps {
    /// The step of an arrow or page key with modifiers. Without Shift there is none: plain keys
    /// are the slider's own, and Ctrl with an arrow key goes to another band.
    pub fn with_modifiers(&self, is_page: bool, shift: bool, ctrl: bool) -> Option<f64> {
        match (is_page, shift, ctrl) {
            (false, true, false) => Some(self.fine),
            (false, true, true) => Some(self.finest),
            (true, true, false) => Some(self.far),
            _ => None,
        }
    }
}

/// A frequency as one says it: `80 Hz`, `1.25 kHz`.
pub fn frequency(hz: f64) -> String {
    if hz >= 1000.0 {
        format!("{} kHz", short(hz / 1000.0, 6))
    } else {
        format!("{} Hz", short(hz, 3))
    }
}

/// A number without zeros that say nothing.
pub fn short(x: f64, decimals: usize) -> String {
    let text = format!("{x:.decimals$}");
    let text = match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.'),
        false => &text,
    };
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(band: usize, changes: &[(usize, f64)]) -> Instance {
        let mut i = Instance::new(1);
        let mut b = new_band();
        for &(f, v) in changes {
            b[f] = v;
        }
        i.change("set up", &set_band(band, b));
        i
    }

    #[test]
    fn a_band_is_described_by_what_matters() {
        let cases: [(&[(usize, f64)], &str); 8] = [
            (&[(GAIN, 6.0), (Q, 1.0)], "3: Bell, 1 kHz, 6 dB, Q 1"),
            (
                &[(GAIN, -2.25), (FREQUENCY, 82.4), (STATE, BYPASSED)],
                "3: Bell, 82.4 Hz, -2.25 dB, Q 0.71, bypassed",
            ),
            (
                &[(TYPE, 4.0), (SLOPE, 4.0), (FREQUENCY, 30.0), (GAIN, 5.0)],
                "3: High Pass, 30 Hz, Q 0.71, 48 dB/oct",
            ),
            (
                &[
                    (TYPE, 1.0),
                    (SLOPE, 0.0),
                    (GAIN, 3.0),
                    (FREQUENCY, 12_500.0),
                ],
                "3: Low Shelf, 12.5 kHz, 3 dB, 6 dB/oct",
            ),
            (&[(TYPE, 8.0), (GAIN, 4.0)], "3: Flat Tilt, 1 kHz, 4 dB"),
            (&[(TYPE, 10.0), (GAIN, -0.001)], "3: Flat Gain, 0 dB"),
            (&[(CHANNELS, SIDE)], "3: Bell, 1 kHz, 0 dB, Q 0.71, side"),
            // there is no notch at 6 dB per octave: it has 12, and a Q
            (&[(TYPE, 5.0), (SLOPE, 0.0)], "3: Notch, 1 kHz, Q 0.71"),
        ];
        for (changes, text) in cases {
            assert_eq!(with(2, changes).describe(2), text);
        }
    }

    #[test]
    fn undo_and_redo_go_all_the_way() {
        let mut i = Instance::new(1);
        let start = i.values;
        i.change("Add band 1", &set_band(0, new_band()));
        let one = i.values;
        let changed = i.change("Gain", &[(of_band(0, GAIN), 99.0)]);
        assert_eq!(changed, [of_band(0, GAIN)]);
        assert_eq!(i.values[of_band(0, GAIN)], 30.0);
        let two = i.values;
        // a change to what is already there is no step
        assert!(i.change("Gain", &[(of_band(0, GAIN), 30.0)]).is_empty());

        assert_eq!(i.undo().unwrap().0, "Gain");
        assert_eq!(i.values, one);
        assert_eq!(i.undo().unwrap().0, "Add band 1");
        assert_eq!(i.values, start);
        assert!(i.undo().is_none());
        i.redo();
        i.redo();
        assert_eq!(i.values, two);
        assert!(i.redo().is_none());

        i.undo();
        i.change("Q", &[(of_band(0, Q), 3.0)]);
        assert!(i.redo().is_none(), "a new change ends what could be redone");
    }

    #[test]
    fn bands_are_found_and_split() {
        let mut i = with(0, &[(GAIN, 4.0)]);
        i.change("", &set_band(2, new_band()));
        assert_eq!(i.bands(), [0, 2]);
        assert_eq!(i.free_band(), Some(1));
        let [a, b] = split(i.band(0), true).unwrap();
        assert_eq!(
            (a[CHANNELS], b[CHANNELS], a[GAIN], b[GAIN]),
            (MID, SIDE, 4.0, 4.0)
        );
        assert!(split(a, false).is_none());
        for band in 0..BANDS {
            i.change("", &set_band(band, new_band()));
        }
        assert_eq!(i.free_band(), None);
    }

    #[test]
    fn dynamics_start_with_somewhere_to_go() {
        let mut i = with(2, &[(GAIN, 3.0), (CHANNELS, MID)]);
        let on = |i: &mut Instance| {
            let to = switch_on_dynamics(&i.band(2));
            let to: Vec<_> = to.into_iter().map(|(f, v)| (of_band(2, f), v)).collect();
            i.change("", &to);
        };
        on(&mut i);
        assert_eq!(
            i.describe(2),
            "3: Bell, 1 kHz, 3 dB, Q 0.71, mid, dynamic to -3 dB"
        );
        assert_eq!(i.band(2)[DETECTOR_CHANNELS], MID);
        // what the user has chosen stays
        i.change("", &[(of_band(2, TARGET_GAIN), 9.0)]);
        i.change("", &[(of_band(2, DYNAMICS), OFF)]);
        on(&mut i);
        assert_eq!(i.band(2)[TARGET_GAIN], 9.0);
        i.change("", &[(of_band(2, DYNAMICS), BYPASSED)]);
        assert!(i.describe(2).ends_with("dynamic to 9 dB but held"));
        // a type without a gain has no dynamics
        i.change("", &[(of_band(2, TYPE), 4.0)]);
        assert!(!i.describe(2).contains("dynamic"));
    }

    #[test]
    fn only_settings_that_do_something_are_shown() {
        let mut band = new_band();
        let shown = |band: &Band| -> Vec<usize> {
            (DYNAMICS..FIELDS)
                .filter(|f| uses_dynamic(band, *f))
                .collect()
        };
        assert_eq!(shown(&band), [DYNAMICS]);
        band[DYNAMICS] = ON;
        let automatic = shown(&band);
        assert!(automatic.contains(&THRESHOLD_OFFSET) && !automatic.contains(&THRESHOLD));
        assert!(!automatic.contains(&RMS_MIX) && !automatic.contains(&DETECTOR_FREQUENCY));
        band[THRESHOLD_MODE] = 0.0;
        band[THRESHOLD_REFERENCE] = 1.0;
        band[DETECTOR_FILTER] = 0.0;
        band[RMS_LENGTH] = 5.0;
        let manual = shown(&band);
        assert!(manual.contains(&RELATIVE_THRESHOLD) && manual.contains(&KNEE));
        assert!(!manual.contains(&THRESHOLD) && !manual.contains(&KNEE_SCALE));
        assert!(manual.contains(&DETECTOR_Q) && manual.contains(&RMS_MIX));
        band[DETECTOR_TYPE] = 3.0;
        assert!(!shown(&band).contains(&DETECTOR_SLOPE));
        band[TYPE] = 4.0;
        assert!(shown(&band).is_empty());
    }

    #[test]
    fn filters_become_bands() {
        let mut i = Instance::new(1);
        for (kind, text) in [
            (FilterType::Peak, "1: Bell, 250 Hz, -2 dB, Q 3"),
            (FilterType::HighShelf, "1: High Shelf, 250 Hz, -2 dB, Q 3"),
            (FilterType::FlatGain, "1: Flat Gain, -2 dB"),
        ] {
            let filter = FilterSpec {
                kind,
                frequency_hz: 250.0,
                gain_db: -2.0,
                q: 3.0,
                ..FilterSpec::default()
            };
            i.change("", &set_band(0, band_of(&filter)));
            assert_eq!(i.describe(0), text);
        }
    }

    #[test]
    fn tabs_are_called_after_their_tracks() {
        let mut i = Instance::new(1);
        for (number, name, title) in [
            (3, "Bass", "3: Bass"),
            (3, " ", "Track 3"),
            (0, "Bass", "Bass"),
            (0, "", "Unnamed track"),
        ] {
            i.track = Track {
                number,
                name: name.into(),
            };
            assert_eq!(i.title(), title);
        }
    }

    #[test]
    fn modifiers_choose_the_step() {
        for s in [
            FREQUENCY_STEPS,
            GAIN_STEPS,
            Q_STEPS,
            SCALE_STEPS,
            ATTACK_STEPS,
            RELEASE_STEPS,
            RMS_STEPS,
        ] {
            assert!(s.finest < s.fine && s.fine < s.arrow && s.arrow < s.page && s.page < s.far);
            assert_eq!(s.with_modifiers(false, true, false), Some(s.fine));
            assert_eq!(s.with_modifiers(false, true, true), Some(s.finest));
            assert_eq!(s.with_modifiers(true, true, false), Some(s.far));
            // Ctrl+Up is the band before, Ctrl+Page Up the tab before
            for (is_page, ctrl) in [(false, true), (true, true), (false, false), (true, false)] {
                assert_eq!(s.with_modifiers(is_page, false, ctrl), None);
            }
        }
    }

    #[test]
    fn frequencies_are_exact_and_short() {
        for (hz, text) in [
            (80.0, "80 Hz"),
            (82.407, "82.407 Hz"),
            (999.9, "999.9 Hz"),
            (1000.0, "1 kHz"),
            (2500.1, "2.5001 kHz"),
            (12_345.678, "12.345678 kHz"),
        ] {
            assert_eq!(frequency(hz), text);
        }
    }

    #[test]
    fn the_soloed_band_says_so() {
        let mut i = with(2, &[(STATE, BYPASSED)]);
        i.solo = Some(2);
        assert_eq!(
            i.describe(2),
            "3: Bell, 1 kHz, 0 dB, Q 0.71, bypassed, soloed"
        );
        assert!(!i.describe(1).contains("soloed"));
    }

    #[test]
    fn unknown_parameters_from_the_plugin_are_ignored() {
        let mut i = Instance::new(1);
        assert!(!i.receive(&[(9999, 1.0)]));
        assert!(i.receive(&[(64, ON)]));
        assert!(!i.receive(&[(64, ON)]));
        assert_eq!(i.bands(), [0]);
    }
}
