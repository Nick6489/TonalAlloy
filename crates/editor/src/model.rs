// SPDX-License-Identifier: AGPL-3.0-only
//! What the editor knows and can do, without any window.

use std::time::{Duration, Instant};
use tonal_alloy_design::{
    Cascade, Complex, DirectForm, FilterSpec, FilterType, GAIN_RANGE_DB, Response, Slope,
    db_to_gain, design, design_parallel,
};
use tonal_alloy_dsp::Audition;
use tonal_alloy_protocol::params::*;
use tonal_alloy_protocol::{Loudness, Track};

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
    pub strength: bool,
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
        strength: matches!(kind as usize, 2 | 4),
    }
}

/// Whether a setting that is not always shown does anything in this band: the strength of a pass,
/// or one of the dynamics.
pub fn uses_hidden(band: &Band, field: usize) -> bool {
    if field == STRENGTH {
        uses(band[TYPE], band[SLOPE]).strength
    } else {
        uses_dynamic(band, field)
    }
}

/// Whether one of the settings of dynamics does anything in this band.
pub fn uses_dynamic(band: &Band, field: usize) -> bool {
    let is = |field: usize| band[field] >= 0.5;
    if !uses(band[TYPE], band[SLOPE]).gain {
        return false;
    }
    if field == DYNAMICS {
        return true;
    }
    if is(SPECTRAL) {
        // these have a threshold of their own, and listen to the range of the band
        return band[DYNAMICS] != OFF
            && match field {
                TARGET_GAIN | ATTACK | RELEASE | DETECTOR_SOURCE | DETECTOR_CHANNELS => true,
                DETECTOR_LINK => band[DETECTOR_CHANNELS] == 0.0,
                _ => field >= SPECTRAL,
            };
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
            // one channel has nothing to combine
            DETECTOR_LINK => band[DETECTOR_CHANNELS] == 0.0,
            DETECTOR_TYPE => !is_linked,
            SPECTRAL_THRESHOLD | SPECTRAL_WIDTH => false,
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
    (DYNAMICS..STRENGTH).all(|f| band[f] == param(of_band(0, f)).field.default)
}

/// One instance of the plugin, as the editor sees it.
pub struct Instance {
    pub id: u64,
    pub track: Track,
    pub values: Values,
    /// What is heard instead. The plugin forgets it with the connection.
    pub solo: Option<Audition>,
    /// How far the dynamics of each band have moved its gain in the last seconds, in dB.
    movement: [Vec<(Instant, f64)>; BANDS],
    /// What the plugin says of the loudness.
    pub loudness: Loudness,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The other of the settings A and B, once there is one.
    other: Option<Unheard>,
    /// Whether the present setting is B.
    pub is_b: bool,
}

/// A setting that is not heard at the moment.
struct Unheard {
    values: Values,
    undo: Vec<Step>,
    redo: Vec<Step>,
}

struct Step {
    what: String,
    before: Values,
}

/// How long the farthest movement of a gain is remembered.
const MOVEMENT_MEMORY: Duration = Duration::from_secs(3);

/// What can be soloed, as it stands in the window; the first is nothing. The places are those of
/// [`solo_at`].
pub const SOLOS: [&str; 9] = [
    "Off",
    "Range of the band",
    "What the detector hears",
    "Delta of the band",
    "Delta of its dynamics",
    "Delta without dynamics",
    "Delta of the equalizer",
    "Delta of all dynamics",
    "Delta of the equalizer without dynamics",
];

/// What stands at a place of [`SOLOS`], for a band.
pub fn solo_at(place: usize, band: usize) -> Option<Audition> {
    Some(match place {
        1 => Audition::Range(band),
        2 => Audition::Detector(band),
        3 => Audition::Band(band),
        4 => Audition::BandDynamics(band),
        5 => Audition::BandStatic(band),
        6 => Audition::All,
        7 => Audition::AllDynamics,
        8 => Audition::AllStatic,
        _ => return None,
    })
}

/// The place in [`SOLOS`] while `band` is selected. A solo of another band is none of this one.
pub fn solo_place(what: Option<Audition>, band: Option<usize>) -> usize {
    (1..SOLOS.len())
        .find(|p| what.is_some() && what == solo_at(*p, band.unwrap_or(usize::MAX)))
        .unwrap_or(0)
}

/// What is said after "Soloed". Nothing for the range of a band, the solo that everybody knows.
pub fn solo_name(what: Audition) -> &'static str {
    match what {
        Audition::Range(_) => "",
        Audition::Detector(_) => "detector",
        Audition::Band(_) => "delta",
        Audition::BandDynamics(_) => "delta of dynamics",
        Audition::BandStatic(_) => "delta without dynamics",
        Audition::All => "delta of the equalizer",
        Audition::AllDynamics => "delta of all dynamics",
        Audition::AllStatic => "delta of the equalizer without dynamics",
    }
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
            movement: std::array::from_fn(|_| Vec::new()),
            loudness: Loudness::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            other: None,
            is_b: false,
        }
    }

    /// `A` or `B`: the present setting, or the other one.
    pub fn letter(&self, is_other: bool) -> &'static str {
        if self.is_b == is_other { "A" } else { "B" }
    }

    /// Goes to the other setting, with its own undo. The first time it is a copy of this one. The
    /// bypass of the equalizer belongs to neither. Returns the parameters that are different now.
    pub fn switch(&mut self) -> Vec<usize> {
        let mut other = self.other.take().unwrap_or(Unheard {
            values: self.values,
            undo: Vec::new(),
            redo: Vec::new(),
        });
        other.values[BYPASS] = self.values[BYPASS];
        self.is_b = !self.is_b;
        let before = self.values;
        let changed = self.replace(other.values);
        self.other = Some(Unheard {
            values: before,
            undo: std::mem::replace(&mut self.undo, other.undo),
            redo: std::mem::replace(&mut self.redo, other.redo),
        });
        changed
    }

    /// The other setting, for the plugin to save.
    pub fn other(&self) -> Option<Other> {
        self.other.as_ref().map(|other| Other {
            is_a: self.is_b,
            values: Box::new(other.values),
        })
    }

    /// Takes over the other setting from the plugin.
    pub fn set_other(&mut self, other: Option<Other>) {
        if other == self.other() {
            return;
        }
        self.is_b = other.as_ref().is_some_and(|o| o.is_a);
        self.other = other.map(|other| Unheard {
            values: *other.values,
            undo: Vec::new(),
            redo: Vec::new(),
        });
    }

    /// Makes the other setting equal to this one. It can be undone there.
    pub fn copy_to_other(&mut self) {
        let what = format!("Copy from {}", self.letter(false));
        let Some(other) = &mut self.other else {
            // it will be a copy as soon as somebody goes there
            return;
        };
        if other.values != self.values {
            let before = std::mem::replace(&mut other.values, self.values);
            other.undo.push(Step { what, before });
            other.redo.clear();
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

    /// Takes note of how far gains have moved.
    pub fn receive_movement(&mut self, moved: &[(u32, f64)], now: Instant) {
        for &(band, db) in moved {
            if let Some(past) = self.movement.get_mut(band as usize) {
                // of those that are too old, the last one still says where it was then
                let old = past.iter().rposition(|(t, _)| now - *t > MOVEMENT_MEMORY);
                past.drain(..old.unwrap_or(0));
                past.push((now, db));
            }
        }
    }

    /// Where the gain of a band is now, relative to its own, and the farthest it was in the last
    /// seconds, in dB.
    pub fn movement(&self, band: usize, now: Instant) -> (f64, f64) {
        let past = &self.movement[band];
        let current = past.last().map_or(0.0, |(_, db)| *db);
        let old = past.iter().rposition(|(t, _)| now - *t > MOVEMENT_MEMORY);
        let recent = past[old.unwrap_or(0)..].iter().map(|(_, db)| *db);
        let farthest = recent.fold(current, |a, b| if b.abs() > a.abs() { b } else { a });
        (current, farthest)
    }

    /// Why something cannot be heard, or would be silence.
    pub fn problem_with(&self, what: Audition) -> Option<&'static str> {
        let band = what.band()?;
        let values = self.band(band);
        let has_gain = uses(values[TYPE], values[SLOPE]).gain;
        if what.needs_dynamics() && !has_gain {
            return Some("This type has no gain that could be dynamic");
        }
        (what.needs_dynamics() && values[DYNAMICS] == OFF).then_some("This band is not dynamic")
    }

    pub fn band(&self, band: usize) -> Band {
        std::array::from_fn(|f| self.values[of_band(band, f)])
    }

    /// The bands in use, in order.
    pub fn bands(&self) -> Vec<usize> {
        (0..BANDS).filter(|b| self.band(*b)[STATE] != OFF).collect()
    }

    /// How many dB a band changes at a frequency: with its own gain, and with its target if it is
    /// dynamic. As if it was heard, and for a sample rate so high that nothing of it shows.
    pub fn effect(&self, band: usize, hz: f64) -> (f64, Option<f64>) {
        const RATE: f64 = 384_000.0;
        let b = self.band(band);
        let w = std::f64::consts::TAU * hz / RATE;
        let is_parallel = self.values[PARALLEL] >= 0.5 && self.values[PHASE] < 0.5;
        let at = |gain: f64| {
            let (min, max) = GAIN_RANGE_DB;
            let spec = FilterSpec {
                gain_db: (gain * self.values[GAIN_SCALE] / 100.0).clamp(min, max),
                ..filter_of(&b)
            };
            let spec = spec.sanitized();
            let response = if is_parallel && spec.has_parallel_form() {
                let added: Cascade<DirectForm> = design_parallel(&spec, RATE);
                added.response(w) * (db_to_gain(spec.gain_db) - 1.0) + Complex::real(1.0)
            } else {
                design::<DirectForm>(&spec, RATE).response(w)
            };
            response.db()
        };
        let is_dynamic = uses(b[TYPE], b[SLOPE]).gain && b[DYNAMICS] == ON;
        (at(b[GAIN]), is_dynamic.then(|| at(b[TARGET_GAIN])))
    }

    /// The bands with what each does at a frequency, as lines to choose from. Those that do the
    /// most come first, and of those that do nothing the nearest.
    pub fn bands_at(&self, hz: f64) -> Vec<(usize, String)> {
        let mut found: Vec<_> = self
            .bands()
            .into_iter()
            .map(|band| {
                let (own, target) = self.effect(band, hz);
                let most = own.abs().max(target.unwrap_or(0.0).abs());
                // what is not even a tenth of a dB counts as nothing
                let most = if most < 0.05 { 0.0 } else { most };
                let distance = (self.band(band)[FREQUENCY] / hz).log2().abs();
                // -inf in the middle of a notch
                let text = |db: f64| short(db.max(-120.0), 1);
                let target =
                    target.map_or(String::new(), |t| format!(", {} at its target", text(t)));
                let line = format!("{} dB{target} from {}", text(own), self.describe(band));
                (most, distance, band, line)
            })
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.total_cmp(&b.1)));
        found
            .into_iter()
            .map(|(.., band, line)| (band, line))
            .collect()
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
        if uses.strength && b[STRENGTH] != 100.0 {
            line += &format!(", {} % strength", short(b[STRENGTH], 2));
        }
        if b[CHANNELS] != 0.0 {
            line += &format!(", {}", text(CHANNELS).to_lowercase());
        }
        if uses.gain && b[DYNAMICS] != OFF {
            let how = if b[SPECTRAL] >= 0.5 {
                "spectral"
            } else {
                "dynamic"
            };
            line += &format!(", {how} to {} dB", short(b[TARGET_GAIN], 2));
            if b[DYNAMICS] == BYPASSED {
                line += " but held";
            }
        }
        if b[STATE] == BYPASSED {
            line += ", bypassed";
        }
        match self.solo {
            Some(what) if what.band() == Some(band) => {
                line += ", soloed";
                let what = solo_name(what);
                if !what.is_empty() {
                    line += &format!(" {what}");
                }
            }
            _ => {}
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
    band[STRENGTH] = 100.0 * filter.strength;
    band
}

/// The filter of a band.
pub fn filter_of(band: &Band) -> FilterSpec {
    FilterSpec {
        kind: FilterType::ALL[band[TYPE] as usize],
        slope: Slope::ALL[band[SLOPE] as usize],
        frequency_hz: band[FREQUENCY],
        gain_db: band[GAIN],
        q: band[Q],
        strength: band[STRENGTH] / 100.0,
    }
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
pub const WIDTH_STEPS: Steps = steps([0.001, 0.005, 0.01, 0.05, 0.2]);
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
    fn bands_are_found_by_what_they_do_at_a_frequency() {
        let mut i = with(0, &[(TYPE, 4.0), (FREQUENCY, 80.0)]);
        for (band, hz, db) in [(1, 1000.0, -6.0), (2, 1400.0, 3.0), (3, 9000.0, 0.0)] {
            let mut b = new_band();
            (b[FREQUENCY], b[GAIN]) = (hz, db);
            i.change("more", &set_band(band, b));
        }
        i.change(
            "held",
            &[(of_band(3, DYNAMICS), ON), (of_band(3, TARGET_GAIN), -4.0)],
        );
        let order = |i: &Instance, hz| i.bands_at(hz).iter().map(|f| f.0).collect::<Vec<_>>();
        assert_eq!(order(&i, 1000.0), [1, 2, 3, 0]);
        assert_eq!(order(&i, 40.0)[0], 0);
        let lines = i.bands_at(9000.0);
        assert_eq!(
            lines[0].1,
            "0 dB, -4 at its target from 4: Bell, 9 kHz, 0 dB, Q 0.71, dynamic to -4 dB"
        );
        // at its own frequency a bell has its gain, also scaled and in parallel form
        for (changes, want) in [
            (&[][..], -6.0),
            (&[(GAIN_SCALE, 50.0)], -3.0),
            (&[(PARALLEL, 1.0)], -3.0),
        ] {
            i.change("other", changes);
            assert!((i.effect(1, 1000.0).0 - want).abs() < 0.01);
        }
        // nothing is infinite in the list
        i.change("notch", &[(of_band(1, TYPE), 5.0)]);
        assert!(i.bands_at(1000.0)[0].1.starts_with("-120 dB from 2: Notch"));
        assert_eq!(
            filter_of(&band_of(&filter_of(&i.band(2)))),
            filter_of(&i.band(2))
        );
    }

    #[test]
    fn a_and_b_are_two_settings_with_their_own_undo() {
        let mut i = Instance::new(1);
        i.change("louder", &[(OUTPUT_GAIN, 3.0)]);
        assert_eq!((i.letter(false), i.letter(true)), ("A", "B"));
        // the first time it is a copy
        assert!(i.switch().is_empty());
        assert_eq!((i.letter(false), i.letter(true)), ("B", "A"));
        assert!(i.undo().is_none());
        i.change("softer", &[(OUTPUT_GAIN, -3.0), (BYPASS, 1.0)]);
        // the bypass is for comparing, too, so it stays
        assert_eq!(i.switch(), [OUTPUT_GAIN]);
        assert_eq!((i.values[OUTPUT_GAIN], i.values[BYPASS]), (3.0, 1.0));
        assert_eq!(i.undo().unwrap().0, "louder");
        i.redo();
        i.copy_to_other();
        assert!(i.switch().is_empty());
        assert_eq!(i.undo().unwrap().0, "Copy from A");
        assert_eq!(i.values[OUTPUT_GAIN], -3.0);
        // another editor goes on where this one was
        let mut again = Instance::new(1);
        again.values = i.values;
        again.set_other(i.other());
        assert_eq!(again.letter(false), "B");
        assert_eq!(again.other(), i.other());
        assert_eq!(again.switch(), [OUTPUT_GAIN]);
        assert_eq!((again.letter(false), again.values[OUTPUT_GAIN]), ("A", 3.0));
        // a project without one
        again.set_other(None);
        assert_eq!((again.letter(false), again.other()), ("A", None));
    }

    #[test]
    fn a_band_is_described_by_what_matters() {
        let cases: [(&[(usize, f64)], &str); 10] = [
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
                &[(TYPE, 2.0), (STRENGTH, 37.5)],
                "3: Low Pass, 1 kHz, Q 0.71, 37.5 % strength",
            ),
            (&[(STRENGTH, 50.0)], "3: Bell, 1 kHz, 0 dB, Q 0.71"),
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
        i.change("", &[(of_band(2, SPECTRAL), 1.0)]);
        assert!(i.describe(2).ends_with("spectral to 9 dB but held"));
        let shown = |i: &Instance, field| uses_dynamic(&i.band(2), field);
        assert!(shown(&i, SPECTRAL_WIDTH) && shown(&i, ATTACK) && !shown(&i, KNEE_SCALE));
        i.change("", &[(of_band(2, SPECTRAL), 0.0)]);
        assert!(!shown(&i, SPECTRAL_WIDTH) && shown(&i, SPECTRAL) && shown(&i, KNEE_SCALE));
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
        assert!(manual.contains(&DETECTOR_LINK));
        band[DETECTOR_CHANNELS] = 1.0;
        assert!(!shown(&band).contains(&DETECTOR_LINK));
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
            WIDTH_STEPS,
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
        i.solo = Some(Audition::Range(2));
        assert_eq!(
            i.describe(2),
            "3: Bell, 1 kHz, 0 dB, Q 0.71, bypassed, soloed"
        );
        assert!(!i.describe(1).contains("soloed"));
        i.solo = Some(Audition::BandDynamics(2));
        assert!(i.describe(2).ends_with(", soloed delta of dynamics"));
        i.solo = Some(Audition::All);
        assert!(!i.describe(2).contains("soloed"));
    }

    #[test]
    fn every_solo_has_its_place() {
        for (place, name) in SOLOS.iter().enumerate().skip(1) {
            let what = solo_at(place, 4).unwrap();
            assert_eq!(solo_place(Some(what), Some(4)), place, "{name}");
            let elsewhere = solo_place(Some(what), Some(5));
            assert_eq!(elsewhere, if what.band().is_none() { place } else { 0 });
            assert_eq!(solo_place(Some(what), None), elsewhere);
        }
        assert_eq!(solo_place(None, Some(4)), 0);
        assert!(solo_at(0, 4).is_none());
    }

    #[test]
    fn solos_that_need_dynamics_say_so() {
        let mut i = with(1, &[]);
        assert!(i.problem_with(Audition::Band(1)).is_none());
        assert!(i.problem_with(Audition::AllDynamics).is_none());
        for what in [Audition::Detector(1), Audition::BandDynamics(1)] {
            assert!(i.problem_with(what).is_some());
        }
        i.change("", &[(of_band(1, DYNAMICS), ON)]);
        assert!(i.problem_with(Audition::Detector(1)).is_none());
        i.change("", &[(of_band(1, TYPE), 4.0)]);
        assert!(i.problem_with(Audition::Detector(1)).is_some());
    }

    #[test]
    fn the_farthest_movement_is_remembered_for_a_while() {
        let mut i = Instance::new(1);
        let start = Instant::now();
        let at = |s: f64| start + Duration::from_secs_f64(s);
        assert_eq!(i.movement(3, start), (0.0, 0.0));
        for (seconds, db) in [(0.0, -2.0), (1.0, -7.5), (1.2, -1.0)] {
            i.receive_movement(&[(3, db), (99, 1.0)], at(seconds));
        }
        assert_eq!(i.movement(3, at(1.3)), (-1.0, -7.5));
        assert_eq!(i.movement(2, at(1.3)), (0.0, 0.0));
        // it has rested at -1 since
        assert_eq!(i.movement(3, at(9.0)), (-1.0, -1.0));
        i.receive_movement(&[(3, 2.0)], at(9.0));
        assert_eq!(i.movement(3, at(9.1)), (2.0, 2.0));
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
