// SPDX-License-Identifier: AGPL-3.0-only
//! The parameters, their values and their saved form.
//!
//! A parameter has an *identifier*, which projects and automation refer to and which never
//! changes, and an *index*, its place in the list, which may. Values are *plain* (in Hz, dB and
//! so on, or the number of a choice) or *normalized* to 0 to 1.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use tonal_alloy_dsp::BAND_COUNT;

/// The values a parameter can have.
#[derive(Clone, Copy)]
pub enum Range {
    Choice(&'static [&'static str]),
    Linear(f64, f64),
    /// Equal ratios are equal distances.
    Log(f64, f64),
    /// The same for the value plus the third number, so that it can reach 0.
    Shifted(f64, f64, f64),
}

/// A parameter, or the same parameter of every band.
pub struct Field {
    pub name: &'static str,
    pub unit: &'static str,
    pub range: Range,
    pub default: f64,
}

const fn field(name: &'static str, unit: &'static str, range: Range, default: f64) -> Field {
    Field {
        name,
        unit,
        range,
        default,
    }
}

const OFF_ON: Range = Range::Choice(&["Off", "On"]);

/// The position in this list is the identifier. Only ever add at the end.
static GLOBAL: [Field; 11] = [
    field("Bypass", "", OFF_ON, 0.0),
    field("Output Gain", "dB", Range::Linear(-30.0, 30.0), 0.0),
    field("Gain Scale", "%", Range::Linear(-100.0, 200.0), 100.0),
    field("Invert Polarity", "", OFF_ON, 0.0),
    field("Parallel Form", "", OFF_ON, 0.0),
    field("Lookahead", "ms", Range::Shifted(0.0, 20.0, 2.0), 0.0),
    field("Phase", "", Range::Choice(&["Minimum", "Linear"]), 0.0),
    field(
        "Linear Phase Resolution",
        "",
        Range::Choice(&["Low", "Medium", "High", "Very High"]),
        1.0,
    ),
    field("Linear Phase Dynamics", "", OFF_ON, 0.0),
    field("Loudness Compensation", "", OFF_ON, 0.0),
    field("Output Channels", "", CHANNEL_MODES, 0.0),
];
pub const BYPASS: usize = 0;
pub const OUTPUT_GAIN: usize = 1;
pub const GAIN_SCALE: usize = 2;
pub const INVERT: usize = 3;
pub const PARALLEL: usize = 4;
pub const LOOKAHEAD: usize = 5;
pub const PHASE: usize = 6;
pub const RESOLUTION: usize = 7;
pub const LINEAR_DYNAMICS: usize = 8;
pub const COMPENSATION: usize = 9;
pub const OUTPUT_CHANNELS: usize = 10;

/// How many parameters a band has.
pub const FIELDS: usize = 33;

const SLOPES: Range = Range::Choice(&[
    "6 dB/oct",
    "12 dB/oct",
    "24 dB/oct",
    "36 dB/oct",
    "48 dB/oct",
    "72 dB/oct",
    "96 dB/oct",
]);
const CHANNEL_MODES: Range = Range::Choice(&["Stereo", "Left", "Right", "Mid", "Side"]);

/// The position in this list is part of the identifier. Only ever add at the end, also to the
/// choices.
static BAND: [Field; FIELDS] = [
    field("State", "", Range::Choice(&["Off", "Bypassed", "On"]), 0.0),
    field(
        "Type",
        "",
        Range::Choice(&[
            "Bell",
            "Low Shelf",
            "Low Pass",
            "High Shelf",
            "High Pass",
            "Notch",
            "Band Pass",
            "Tilt Shelf",
            "Flat Tilt",
            "All Pass",
            "Flat Gain",
        ]),
        0.0,
    ),
    field("Slope", "", SLOPES, 1.0),
    field("Channels", "", CHANNEL_MODES, 0.0),
    field("Frequency", "Hz", Range::Log(10.0, 160_000.0), 1000.0),
    field("Gain", "dB", Range::Linear(-30.0, 30.0), 0.0),
    field(
        "Q",
        "",
        Range::Log(0.025, 25.0),
        std::f64::consts::FRAC_1_SQRT_2,
    ),
    field(
        "Dynamics",
        "",
        Range::Choice(&["Off", "Bypassed", "On"]),
        0.0,
    ),
    field("Target Gain", "dB", Range::Linear(-30.0, 30.0), 0.0),
    field(
        "Threshold Mode",
        "",
        Range::Choice(&["Manual", "Automatic"]),
        1.0,
    ),
    field(
        "Threshold Reference",
        "",
        Range::Choice(&["Absolute", "Relative"]),
        0.0,
    ),
    field("Threshold", "dB", Range::Linear(-80.0, 0.0), -40.0),
    field("Relative Threshold", "dB", Range::Linear(-80.0, 0.0), -10.0),
    field("Threshold Offset", "dB", Range::Linear(-12.0, 12.0), 0.0),
    field("Knee", "dB", Range::Shifted(0.0, 32.0, 1.0), 8.0),
    field("Knee Scale", "%", Range::Linear(0.0, 200.0), 100.0),
    field("Attack", "ms", Range::Shifted(0.0, 1000.0, 20.0), 100.0),
    field("Release", "ms", Range::Shifted(0.0, 5000.0, 100.0), 500.0),
    field("Smoothness", "%", Range::Linear(0.0, 100.0), 100.0),
    field("RMS Length", "ms", Range::Shifted(0.0, 40.0, 4.0), 0.0),
    field("RMS Mix", "%", Range::Linear(0.0, 100.0), 50.0),
    field(
        "Detector Source",
        "",
        Range::Choice(&["Internal", "External"]),
        0.0,
    ),
    field("Detector Channels", "", CHANNEL_MODES, 0.0),
    field(
        "Detector Filter",
        "",
        Range::Choice(&["Own", "Like Band"]),
        1.0,
    ),
    field(
        "Detector Type",
        "",
        Range::Choice(&["Band Pass", "Low Pass", "High Pass", "Everything"]),
        0.0,
    ),
    field("Detector Slope", "", SLOPES, 1.0),
    field(
        "Detector Frequency",
        "Hz",
        Range::Log(10.0, 160_000.0),
        1000.0,
    ),
    field(
        "Detector Q",
        "",
        Range::Log(0.025, 25.0),
        std::f64::consts::FRAC_1_SQRT_2,
    ),
    field(
        "Detector Link",
        "",
        Range::Choice(&["Sum", "Average", "Maximum"]),
        0.0,
    ),
    field("Spectral Dynamics", "", OFF_ON, 0.0),
    field("Spectral Threshold", "dB", Range::Linear(0.0, 24.0), 4.0),
    field("Spectral Width", "oct", Range::Log(0.05, 1.0), 0.2),
    field("Strength", "%", Range::Linear(0.0, 100.0), 100.0),
];
pub const STATE: usize = 0;
pub const TYPE: usize = 1;
pub const SLOPE: usize = 2;
pub const CHANNELS: usize = 3;
pub const FREQUENCY: usize = 4;
pub const GAIN: usize = 5;
pub const Q: usize = 6;
pub const DYNAMICS: usize = 7;
pub const TARGET_GAIN: usize = 8;
pub const THRESHOLD_MODE: usize = 9;
pub const THRESHOLD_REFERENCE: usize = 10;
pub const THRESHOLD: usize = 11;
pub const RELATIVE_THRESHOLD: usize = 12;
pub const THRESHOLD_OFFSET: usize = 13;
pub const KNEE: usize = 14;
pub const KNEE_SCALE: usize = 15;
pub const ATTACK: usize = 16;
pub const RELEASE: usize = 17;
pub const SMOOTHNESS: usize = 18;
pub const RMS_LENGTH: usize = 19;
pub const RMS_MIX: usize = 20;
pub const DETECTOR_SOURCE: usize = 21;
pub const DETECTOR_CHANNELS: usize = 22;
pub const DETECTOR_FILTER: usize = 23;
pub const DETECTOR_TYPE: usize = 24;
pub const DETECTOR_SLOPE: usize = 25;
pub const DETECTOR_FREQUENCY: usize = 26;
pub const DETECTOR_Q: usize = 27;
pub const DETECTOR_LINK: usize = 28;
pub const SPECTRAL: usize = 29;
pub const SPECTRAL_THRESHOLD: usize = 30;
pub const SPECTRAL_WIDTH: usize = 31;
/// Of a low or high pass.
pub const STRENGTH: usize = 32;

/// How many parameters there are.
pub const COUNT: usize = GLOBAL.len() + BAND_COUNT * BAND.len();

/// Identifiers per band: room for what later versions add.
const IDS_PER_BAND: usize = 64;

/// The index of a parameter of a band, both counted from 0.
pub const fn of_band(band: usize, field: usize) -> usize {
    GLOBAL.len() + band * BAND.len() + field
}

/// One parameter in the list.
#[derive(Clone, Copy)]
pub struct Param {
    pub index: usize,
    /// Counted from 0.
    pub band: Option<usize>,
    pub field: &'static Field,
}

/// The parameter at an index below [`COUNT`].
pub fn param(index: usize) -> Param {
    let (band, field) = match index.checked_sub(GLOBAL.len()) {
        None => (None, &GLOBAL[index]),
        Some(i) => (Some(i / BAND.len()), &BAND[i % BAND.len()]),
    };
    Param { index, band, field }
}

/// The index of the parameter with this identifier.
pub fn index_of(id: u32) -> Option<usize> {
    let id = id as usize;
    let (group, field) = (id / IDS_PER_BAND, id % IDS_PER_BAND);
    match group.checked_sub(1) {
        None => (field < GLOBAL.len()).then_some(field),
        Some(band) => (band < BAND_COUNT && field < BAND.len()).then(|| of_band(band, field)),
    }
}

impl Param {
    pub fn id(&self) -> u32 {
        let id = match self.band {
            None => self.index,
            Some(band) => (band + 1) * IDS_PER_BAND + self.index - of_band(band, 0),
        };
        id as u32
    }

    pub fn name(&self) -> String {
        match self.band {
            None => self.field.name.into(),
            Some(_) => format!("{} {}", self.group(), self.field.name),
        }
    }

    /// `Band 1` and so on; empty for the parameters of the whole equalizer.
    pub fn group(&self) -> String {
        self.band
            .map_or(String::new(), |b| format!("Band {}", b + 1))
    }

    /// Whether a host may change it during playback. What sets the latency is not for that.
    pub fn is_automatable(&self) -> bool {
        let is_spectral = self
            .band
            .is_some_and(|b| self.index == of_band(b, SPECTRAL));
        ![LOOKAHEAD, PHASE, RESOLUTION].contains(&self.index) && !is_spectral
    }

    /// The number of steps between choices; 0 for a continuous parameter.
    pub fn steps(&self) -> usize {
        match self.field.range {
            Range::Choice(names) => names.len() - 1,
            _ => 0,
        }
    }

    /// The nearest value the parameter can have. Not a number becomes the default.
    pub fn legal(&self, plain: f64) -> f64 {
        if plain.is_nan() {
            return self.field.default;
        }
        match self.field.range {
            Range::Choice(names) => plain.round().clamp(0.0, (names.len() - 1) as f64),
            Range::Linear(min, max) | Range::Log(min, max) | Range::Shifted(min, max, _) => {
                plain.clamp(min, max)
            }
        }
    }

    pub fn to_plain(self, normalized: f64) -> f64 {
        let n = normalized.clamp(0.0, 1.0);
        self.legal(match self.field.range {
            // every choice gets an equal share, as VST3 prescribes
            Range::Choice(names) => (n * names.len() as f64).floor(),
            Range::Linear(min, max) => min + n * (max - min),
            Range::Log(min, max) => min * (max / min).powf(n),
            Range::Shifted(min, max, by) => (min + by) * ((max + by) / (min + by)).powf(n) - by,
        })
    }

    pub fn to_normalized(self, plain: f64) -> f64 {
        let x = self.legal(plain);
        match self.field.range {
            Range::Choice(names) => x / (names.len() - 1) as f64,
            Range::Linear(min, max) => (x - min) / (max - min),
            Range::Log(min, max) => (x / min).ln() / (max / min).ln(),
            Range::Shifted(min, max, by) => {
                ((x + by) / (min + by)).ln() / ((max + by) / (min + by)).ln()
            }
        }
    }

    /// The value as CLAP hosts see it. They draw and step every parameter linearly, so a
    /// logarithmic one is normalized; the others stay plain.
    pub fn to_clap(self, plain: f64) -> f64 {
        match self.field.range {
            Range::Log(..) | Range::Shifted(..) => self.to_normalized(plain),
            _ => self.legal(plain),
        }
    }

    pub fn clap_to_plain(&self, value: f64) -> f64 {
        match self.field.range {
            Range::Log(..) | Range::Shifted(..) => self.to_plain(value),
            _ => self.legal(value),
        }
    }

    pub fn clap_range(&self) -> (f64, f64) {
        match self.field.range {
            Range::Choice(names) => (0.0, (names.len() - 1) as f64),
            Range::Linear(min, max) => (min, max),
            Range::Log(..) | Range::Shifted(..) => (0.0, 1.0),
        }
    }

    /// The value as text, without its unit.
    pub fn format(&self, plain: f64) -> String {
        let x = self.legal(plain);
        let decimals = match (self.field.range, self.field.unit) {
            (Range::Choice(names), _) => return names[x as usize].into(),
            (_, "Hz") if x >= 1000.0 => 0,
            (_, "Hz") if x >= 100.0 => 1,
            (_, "dB" | "Hz" | "ms") => 2,
            (_, "%") => 1,
            _ => 3,
        };
        let text = format!("{x:.decimals$}");
        // a value that rounds to zero has no sign
        match text.strip_prefix('-') {
            Some(digits) if digits.bytes().all(|b| b"0.".contains(&b)) => digits.into(),
            _ => text,
        }
    }

    /// Reads what [`format`](Self::format) writes, or a user: the unit may follow, and
    /// frequencies may be in kHz (`1.2k`, `1.2 kHz`).
    pub fn parse(&self, text: &str) -> Option<f64> {
        let text = text.trim().to_ascii_lowercase();
        if let Range::Choice(names) = self.field.range {
            let found = names.iter().position(|n| n.eq_ignore_ascii_case(&text))?;
            return Some(found as f64);
        }
        let unit = self.field.unit.to_ascii_lowercase();
        let mut number = text.strip_suffix(&unit).unwrap_or(&text).trim_end();
        let mut factor = 1.0;
        if unit == "hz"
            && let Some(n) = number.strip_suffix('k')
        {
            number = n.trim_end();
            factor = 1000.0;
        }
        let value: f64 = number.parse().ok()?;
        value.is_finite().then(|| self.legal(value * factor))
    }
}

/// A plain value of every parameter, readable and writable from any thread.
pub struct Values([AtomicU64; COUNT]);

impl Default for Values {
    fn default() -> Self {
        Self(std::array::from_fn(|i| {
            AtomicU64::new(param(i).field.default.to_bits())
        }))
    }
}

/// `TALO`, then a version, then pairs of identifier and value, little-endian.
const MAGIC: [u8; 4] = *b"TALO";
const STATE_VERSION: u32 = 1;

impl Values {
    pub fn get(&self, index: usize) -> f64 {
        f64::from_bits(self.0[index].load(Relaxed))
    }

    pub fn set(&self, index: usize, plain: f64) {
        self.0[index].store(param(index).legal(plain).to_bits(), Relaxed);
    }

    pub fn save(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend(STATE_VERSION.to_le_bytes());
        for i in 0..COUNT {
            out.extend(param(i).id().to_le_bytes());
            out.extend(self.get(i).to_le_bytes());
        }
        out
    }

    /// Takes over a saved state. Parameters it does not know are skipped, and those it lacks
    /// take their default, so older and newer versions read each other. Returns whether this
    /// was a state at all; if not, nothing changed.
    pub fn load(&self, state: &[u8]) -> bool {
        let Some((head, rest)) = state.split_at_checked(8) else {
            return false;
        };
        if head[..4] != MAGIC || rest.len() % 12 != 0 {
            return false;
        }
        let mut values: [f64; COUNT] = std::array::from_fn(|i| param(i).field.default);
        for pair in rest.as_chunks::<12>().0 {
            let [a, b, c, d, value @ ..] = *pair;
            if let Some(i) = index_of(u32::from_le_bytes([a, b, c, d])) {
                values[i] = f64::from_le_bytes(value);
            }
        }
        for (i, v) in values.into_iter().enumerate() {
            self.set(i, v);
        }
        true
    }
}

/// The other of the settings A and B: the one that is not heard.
#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    /// Whether it is A, so that B is heard.
    pub is_a: bool,
    /// The plain value of every parameter.
    pub values: Box<[f64; COUNT]>,
}

/// Added to the identifiers of the other setting in a saved state. Versions that do not know it skip
/// what they find there.
const OTHER: u32 = 1 << 24;
/// Says which one it is.
const OTHER_IS_A: u32 = 1 << 25;

impl Other {
    /// Adds it to a saved state.
    pub fn save(&self, state: &mut Vec<u8>) {
        let mut add = |id: u32, value: f64| {
            state.extend(id.to_le_bytes());
            state.extend(value.to_le_bytes());
        };
        add(OTHER_IS_A, f64::from(u8::from(self.is_a)));
        for i in 0..COUNT {
            add(param(i).id() | OTHER, self.values[i]);
        }
    }

    /// Finds it in a saved state, if there is one.
    pub fn load(state: &[u8]) -> Option<Self> {
        let (head, rest) = state.split_at_checked(8)?;
        if head[..4] != MAGIC || rest.len() % 12 != 0 {
            return None;
        }
        let mut is_a = None;
        let mut values = Box::new(std::array::from_fn(|i| param(i).field.default));
        for pair in rest.as_chunks::<12>().0 {
            let [a, b, c, d, value @ ..] = *pair;
            let (id, value) = (u32::from_le_bytes([a, b, c, d]), f64::from_le_bytes(value));
            if id == OTHER_IS_A {
                is_a = Some(value >= 0.5);
            } else if let Some(i) = id.checked_sub(OTHER).and_then(index_of) {
                values[i] = param(i).legal(value);
            }
        }
        is_a.map(|is_a| Self { is_a, values })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Changing anything here breaks the projects and automation of users.
    #[test]
    fn identifiers_and_ranges_never_change() {
        let described: Vec<_> = (0..of_band(1, 0))
            .map(|i| {
                let p = param(i);
                (
                    p.id(),
                    p.name(),
                    p.format(p.to_plain(0.0)),
                    p.format(p.to_plain(1.0)),
                )
            })
            .collect();
        let expected = [
            (0, "Bypass", "Off", "On"),
            (1, "Output Gain", "-30.00", "30.00"),
            (2, "Gain Scale", "-100.0", "200.0"),
            (3, "Invert Polarity", "Off", "On"),
            (4, "Parallel Form", "Off", "On"),
            (5, "Lookahead", "0.00", "20.00"),
            (6, "Phase", "Minimum", "Linear"),
            (7, "Linear Phase Resolution", "Low", "Very High"),
            (8, "Linear Phase Dynamics", "Off", "On"),
            (9, "Loudness Compensation", "Off", "On"),
            (10, "Output Channels", "Stereo", "Side"),
            (64, "Band 1 State", "Off", "On"),
            (65, "Band 1 Type", "Bell", "Flat Gain"),
            (66, "Band 1 Slope", "6 dB/oct", "96 dB/oct"),
            (67, "Band 1 Channels", "Stereo", "Side"),
            (68, "Band 1 Frequency", "10.00", "160000"),
            (69, "Band 1 Gain", "-30.00", "30.00"),
            (70, "Band 1 Q", "0.025", "25.000"),
            (71, "Band 1 Dynamics", "Off", "On"),
            (72, "Band 1 Target Gain", "-30.00", "30.00"),
            (73, "Band 1 Threshold Mode", "Manual", "Automatic"),
            (74, "Band 1 Threshold Reference", "Absolute", "Relative"),
            (75, "Band 1 Threshold", "-80.00", "0.00"),
            (76, "Band 1 Relative Threshold", "-80.00", "0.00"),
            (77, "Band 1 Threshold Offset", "-12.00", "12.00"),
            (78, "Band 1 Knee", "0.00", "32.00"),
            (79, "Band 1 Knee Scale", "0.0", "200.0"),
            (80, "Band 1 Attack", "0.00", "1000.00"),
            (81, "Band 1 Release", "0.00", "5000.00"),
            (82, "Band 1 Smoothness", "0.0", "100.0"),
            (83, "Band 1 RMS Length", "0.00", "40.00"),
            (84, "Band 1 RMS Mix", "0.0", "100.0"),
            (85, "Band 1 Detector Source", "Internal", "External"),
            (86, "Band 1 Detector Channels", "Stereo", "Side"),
            (87, "Band 1 Detector Filter", "Own", "Like Band"),
            (88, "Band 1 Detector Type", "Band Pass", "Everything"),
            (89, "Band 1 Detector Slope", "6 dB/oct", "96 dB/oct"),
            (90, "Band 1 Detector Frequency", "10.00", "160000"),
            (91, "Band 1 Detector Q", "0.025", "25.000"),
            (92, "Band 1 Detector Link", "Sum", "Maximum"),
            (93, "Band 1 Spectral Dynamics", "Off", "On"),
            (94, "Band 1 Spectral Threshold", "0.00", "24.00"),
            (95, "Band 1 Spectral Width", "0.050", "1.000"),
            (96, "Band 1 Strength", "0.0", "100.0"),
        ]
        .map(|(id, a, b, c)| (id, a.to_string(), b.to_string(), c.to_string()));
        assert_eq!(described, expected);
        assert_eq!(param(COUNT - 1).id(), 24 * 64 + 32);
        assert_eq!(param(COUNT - 1).name(), "Band 24 Strength");
    }

    #[test]
    fn identifiers_lead_back() {
        for i in 0..COUNT {
            assert_eq!(index_of(param(i).id()), Some(i));
        }
        for id in [11, 63, 64 + 33, 25 * 64, u32::MAX] {
            assert_eq!(index_of(id), None);
        }
    }

    #[test]
    fn every_value_survives_every_form() {
        for i in 0..COUNT {
            let p = param(i);
            for n in 0..=100 {
                let plain = p.to_plain(f64::from(n) / 100.0);
                let near = |x: f64, by: f64| {
                    assert!(
                        (x - plain).abs() <= by * plain.abs().max(1.0),
                        "{} {plain} {x}",
                        p.name()
                    );
                };
                near(p.to_plain(p.to_normalized(plain)), 1e-12);
                near(p.clap_to_plain(p.to_clap(plain)), 1e-12);
                near(p.parse(&p.format(plain)).unwrap(), 0.0051);
            }
        }
    }

    #[test]
    fn text_is_read_as_users_write_it() {
        let f = param(of_band(0, FREQUENCY));
        assert_eq!(f.parse("1.25 kHz"), Some(1250.0));
        assert_eq!(f.parse("3K"), Some(3000.0));
        assert_eq!(f.parse("80 hz"), Some(80.0));
        assert_eq!(f.parse("1"), Some(10.0));
        let gain = param(of_band(0, GAIN));
        assert_eq!(gain.parse(" -6.25 dB "), Some(-6.25));
        assert_eq!(gain.parse("loud"), None);
        assert_eq!(gain.parse("NaN"), None);
        assert_eq!(gain.format(-0.001), "0.00");
        assert_eq!(param(of_band(2, TYPE)).parse("high pass"), Some(4.0));
    }

    #[test]
    fn the_other_setting_is_saved_beside_the_heard_one() {
        let heard = Values::default();
        heard.set(OUTPUT_GAIN, 3.0);
        let mut state = heard.save();
        assert_eq!(Other::load(&state), None);
        let mut values = Box::new(std::array::from_fn(|i| param(i).field.default));
        values[OUTPUT_GAIN] = -7.123_456_789;
        values[of_band(23, STATE)] = 2.0;
        for is_a in [false, true] {
            let other = Other {
                is_a,
                values: values.clone(),
            };
            let mut state = state.clone();
            other.save(&mut state);
            assert_eq!(Other::load(&state), Some(other));
            // and what does not know of it reads the heard one
            let again = Values::default();
            assert!(again.load(&state));
            assert_eq!(again.get(OUTPUT_GAIN), 3.0);
            assert_eq!(again.get(of_band(23, STATE)), 0.0);
        }
        // garbage is no setting
        state.extend([1, 2, 3]);
        assert_eq!(Other::load(&state), None);
        assert_eq!(Other::load(b"TALO"), None);
    }

    /// A state of version 1.0, with every parameter away from its default. All versions that begin
    /// with 1 promise to read it: never replace this file.
    #[test]
    fn a_state_of_version_1_0_is_read_completely() {
        let state = include_bytes!("../tests/state-1.0");
        let values = Values::default();
        assert!(values.load(state));
        let pairs = state[8..].as_chunks::<12>().0;
        assert_eq!(pairs.len(), 803);
        for pair in pairs {
            let [a, b, c, d, value @ ..] = *pair;
            let index = index_of(u32::from_le_bytes([a, b, c, d])).expect("a known parameter");
            let value = f64::from_le_bytes(value);
            assert_eq!(values.get(index), value, "{}", param(index).name());
            assert_ne!(value, param(index).field.default, "{}", param(index).name());
        }
    }

    #[test]
    fn state_survives_versions_and_garbage() {
        let gain = of_band(3, GAIN);
        let a = Values::default();
        a.set(gain, -7.123_456_789);
        let mut saved = a.save();
        saved.extend(9999u32.to_le_bytes());
        saved.extend(5.0f64.to_le_bytes());
        let b = Values::default();
        assert!(b.load(&saved));
        assert_eq!(b.get(gain), -7.123_456_789);

        for bad in [
            &b""[..],
            b"TALO",
            b"something else entirely",
            &saved[..saved.len() - 1],
        ] {
            assert!(!b.load(bad));
            assert_eq!(b.get(gain), -7.123_456_789);
        }
        assert!(b.load(&saved[..8]));
        assert_eq!(b.get(gain), 0.0);
    }
}
