// SPDX-License-Identifier: AGPL-3.0-only
//! What the editor knows and can do, without any window.

use tonal_alloy_protocol::Track;
use tonal_alloy_protocol::params::{
    CHANNELS, COUNT, FREQUENCY, GAIN, Q, SLOPE, STATE, TYPE, index_of, of_band, param,
};

/// How many bands there are.
pub const BANDS: usize = 24;
/// How many parameters a band has.
const FIELDS: usize = 7;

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

/// One instance of the plugin, as the editor sees it.
pub struct Instance {
    pub id: u64,
    pub track: Track,
    pub values: Values,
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

    /// The first band that is not in use.
    pub fn free_band(&self) -> Option<usize> {
        (0..BANDS).find(|b| self.band(*b)[STATE] == OFF)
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
        if b[STATE] == BYPASSED {
            line += ", bypassed";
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

/// A frequency as one says it: `80 Hz`, `1.25 kHz`.
pub fn frequency(hz: f64) -> String {
    if hz >= 1000.0 {
        format!("{} kHz", short(hz / 1000.0, 3))
    } else {
        format!("{} Hz", short(hz, 1))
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

/// The steps of the arrow keys and of Page Up and Page Down at a frequency: a tenth and a
/// whole of its leading digit's place, so that round numbers stay round.
pub fn frequency_steps(hz: f64) -> (f64, f64) {
    let decade = 10f64.powf((hz * (1.0 + 1e-9)).log10().floor());
    ((decade / 10.0).max(1.0), decade)
}

/// The same for Q, which has the same steps at every size.
pub fn q_steps(q: f64) -> (f64, f64) {
    let decade = 10f64.powf((q * (1.0 + 1e-9)).log10().floor());
    ((decade / 10.0).max(0.001), decade)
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
    fn unknown_parameters_from_the_plugin_are_ignored() {
        let mut i = Instance::new(1);
        assert!(!i.receive(&[(9999, 1.0)]));
        assert!(i.receive(&[(64, ON)]));
        assert!(!i.receive(&[(64, ON)]));
        assert_eq!(i.bands(), [0]);
    }

    #[test]
    fn steps_suit_the_number() {
        assert_eq!(frequency_steps(1000.0), (100.0, 1000.0));
        assert_eq!(frequency_steps(440.0), (10.0, 100.0));
        assert_eq!(frequency_steps(45.0), (1.0, 10.0));
        assert_eq!(frequency_steps(20_000.0), (1000.0, 10_000.0));
        let (arrow, page) = q_steps(0.7);
        assert!((arrow - 0.01).abs() < 1e-12 && (page - 0.1).abs() < 1e-12);
    }
}
