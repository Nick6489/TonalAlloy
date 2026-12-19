// SPDX-License-Identifier: AGPL-3.0-only
// The detector, its curve, the follower and both kinds of automatic levels follow
// DynamicSideHandler, PSFollower, Histogram and Controller of ZL Equalizer 2 at abc6de9d
// (Copyright (C) 2026 zsliu98, AGPL-3.0).
//! What moves the gain of a dynamic band: from a side signal to a position between the band's
//! own gain and its target.
//!
//! The reference updates levels once per block of the host. Here they are updated for every
//! sample, so the result does not depend on the block size. They also look between the samples,
//! which the reference does not. With the feature `reference-detectors` they do not either, and the
//! result is that of the reference for blocks of one sample.

use crate::band::{Band, BandState, fade_curve};
use crate::equalizer::ChannelMode;
use crate::filter::CHUNK;
use crate::smooth::{Ramp, Smoothing};
use std::f64::consts::PI;
use tonal_alloy_design::{FilterSpec, FilterType, Realization};

/// Whether the gain of a band moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynamicsState {
    /// The band is static and nothing is measured.
    Off,
    /// The band is static, but the detector follows the signal, so switching on has no onset.
    Bypassed,
    /// The gain moves.
    On,
}

/// Where the change of gain begins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Threshold {
    /// At this level, in dB.
    Manual(f64),
    /// At the usual level of the signal, which is learned all the time.
    Automatic {
        /// Moves the learned threshold, in dB.
        offset_db: f64,
        /// Multiplies the learned knee.
        knee_scale: f64,
    },
}

/// How a detector makes one level of two channels. Sound that is the same in both gives the same
/// level in every way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Their powers add up, so that it makes no difference where a sound is panned.
    Sum,
    /// Each moves the gain half of the way, so that panned sound moves it less.
    Average,
    /// The louder one counts.
    Maximum,
}

impl Link {
    /// Every way, in the order of the host parameter.
    pub const ALL: [Self; 3] = [Self::Sum, Self::Average, Self::Maximum];
}

/// Spectral dynamics: the gain moves only where the sound stands out from its surroundings, by as
/// much as it stands out, and to the target at most. This needs the filter for linear phase.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spectral {
    /// How much louder a spot may be than an octave on either side of it, in dB.
    pub threshold_db: f64,
    /// The width of a spot, in octaves.
    pub width_octaves: f64,
}

/// Everything about the dynamics of one band.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dynamics {
    /// Whether the gain moves.
    pub state: DynamicsState,
    /// The gain of the band far above the threshold, in dB.
    pub target_db: f64,
    /// Where the change begins.
    pub threshold: Threshold,
    /// Whether levels count relative to that of the whole side signal, so that the overall
    /// loudness does not matter.
    pub is_relative: bool,
    /// Half the width of the change, in dB, for a manual threshold.
    pub knee_db: f64,
    /// The time to nearly all of a rise, in milliseconds.
    pub attack_ms: f64,
    /// The time to nearly all of a fall, in milliseconds.
    pub release_ms: f64,
    /// 0 follows every peak down at once, 1 holds it for the release first and is rounder.
    pub smoothness: f64,
    /// The length of the average, in milliseconds. 0 measures peaks only.
    pub rms_ms: f64,
    /// How much of the level is the average, from 0 to 1.
    pub rms_mix: f64,
    /// Whether the detector hears the external side signal instead of the input. If there is none,
    /// it hears silence.
    pub is_external: bool,
    /// What part of the side signal the detector hears.
    pub channels: ChannelMode,
    /// What it makes of two channels.
    pub link: Link,
    /// The filter before the detector.
    pub filter: FilterSpec,
    /// Whether they are spectral. Then they have a threshold of their own, and no knee, average or
    /// filter.
    pub spectral: Option<Spectral>,
}

impl Default for Dynamics {
    fn default() -> Self {
        Self {
            state: DynamicsState::Off,
            target_db: 0.0,
            threshold: Threshold::Manual(-40.0),
            is_relative: false,
            knee_db: 8.0,
            attack_ms: 100.0,
            release_ms: 500.0,
            smoothness: 1.0,
            rms_ms: 0.0,
            rms_mix: 0.5,
            is_external: false,
            channels: ChannelMode::Stereo,
            link: Link::Sum,
            filter: FilterSpec {
                kind: FilterType::BandPass,
                ..FilterSpec::default()
            },
            spectral: None,
        }
    }
}

/// Whether the detectors only look at the samples themselves, as those of the reference do. Only for
/// comparing the two.
const IS_REFERENCE: bool = cfg!(feature = "reference-detectors");

/// The longest average.
pub const MAX_RMS_MS: f64 = 40.0;
/// The widest knee.
pub const MAX_KNEE_DB: f64 = 32.0;

const MIN_KNEE_DB: f64 = 0.01;
/// The learned knee is never narrower.
const MIN_AUTO_KNEE_DB: f64 = 5.0;
/// Levels below this teach nothing.
const MIN_AUTO_DB: f64 = -80.0;
/// No level is taken as lower than this power: -120 dB.
const MIN_RELATIVE_POWER: f64 = 1e-12;
const MIN_POWER: f64 = 1e-24;
/// How long the reference for relative levels remembers.
const RELATIVE_SECONDS: f64 = 0.1;
/// How long one level that teaches is measured.
const WINDOW_SECONDS: f64 = 0.020;
/// What is left after a second of the weight of a learned level.
const KEPT_PER_SECOND: f64 = 0.9;

fn power_to_db(power: f64) -> f64 {
    10.0 * power.log10()
}

/// The detector of one band.
pub(crate) struct Detector<R> {
    settings: Dynamics,
    sample_rate: f64,
    fade_samples: f64,
    /// Runs all the time while the detector does. A band, because its type may change.
    filter: Band<R>,
    curve: Curve,
    follower: Follower,
    /// For both channels together, or for each on its own.
    averages: [Average; 2],
    between: Between,
    rounded: Rounded,
    /// The power of the whole side signal.
    total: f64,
    learned: Learned,
    /// How much the gain follows, before the fade curve.
    engagement: Ramp,
}

impl<R: Realization> Detector<R> {
    pub(crate) fn new(sample_rate: f64, smoothing: Smoothing) -> Self {
        let settings = Dynamics::default();
        let between = Between::new(sample_rate);
        let mut detector = Self {
            settings,
            sample_rate,
            fade_samples: smoothing.fade * sample_rate,
            filter: Band::new(settings.filter, sample_rate, smoothing),
            curve: Curve::new(0.0, MIN_KNEE_DB),
            follower: Follower::new(),
            averages: [(); 2].map(|()| Average::new(sample_rate)),
            rounded: Rounded::new(sample_rate * between.count as f64),
            between,
            total: 0.0,
            learned: Learned::new(sample_rate),
            engagement: Ramp::at(0.0),
        };
        detector.apply(settings);
        detector
    }

    /// Off, and no longer fading out.
    pub(crate) fn is_idle(&self) -> bool {
        self.settings.state == DynamicsState::Off && self.engagement.remaining() == 0
    }

    pub(crate) fn settings(&self) -> &Dynamics {
        &self.settings
    }

    pub(crate) fn set(&mut self, settings: Dynamics) {
        if self.is_idle() && settings.state != DynamicsState::Off {
            self.forget();
        }
        let is_other =
            |a: &Dynamics, b: &Dynamics| a.channels != b.channels || a.is_external != b.is_external;
        if is_other(&self.settings, &settings) {
            // another signal: what was learned of the last one is worth nothing. The follower
            // stays where it is, so that the gain does not jump
            self.filter.settle();
            self.total = 0.0;
            self.learned.reset();
        }
        self.apply(settings);
        let to = f64::from(u8::from(settings.state == DynamicsState::On));
        self.engagement.go_over(to, self.fade_samples);
    }

    /// Arrives at once, and forgets the signal.
    pub(crate) fn settle(&mut self) {
        self.forget();
        self.engagement = Ramp::at(self.engagement.target());
    }

    fn forget(&mut self) {
        self.filter.settle();
        self.follower.reset();
        self.averages.iter_mut().for_each(Average::reset);
        self.between.reset();
        self.rounded.reset();
        self.total = 0.0;
        self.learned.reset();
        self.update_curve();
    }

    fn apply(&mut self, settings: Dynamics) {
        let was = std::mem::replace(&mut self.settings, settings);
        let is_automatic = |d: &Dynamics| matches!(d.threshold, Threshold::Automatic { .. });
        if is_automatic(&was) != is_automatic(&settings) || was.is_relative != settings.is_relative
        {
            self.learned.reset();
            self.total = 0.0;
        }
        self.filter.set_spec(settings.filter);
        self.filter.set_state(BandState::On);
        self.follower.set(
            self.sample_rate * self.between.count as f64,
            settings.attack_ms,
            settings.release_ms,
            settings.smoothness,
        );
        for average in &mut self.averages {
            average.set(settings.rms_ms, settings.rms_mix);
        }
        self.update_curve();
    }

    /// For what does not change with the signal.
    fn update_curve(&mut self) {
        match self.settings.threshold {
            Threshold::Manual(db) if !self.settings.is_relative => {
                self.curve = Curve::new(db, self.settings.knee_db);
            }
            Threshold::Automatic {
                offset_db,
                knee_scale,
            } if !self.settings.is_relative => {
                if let Some(level) = self.learned.threshold {
                    let threshold = (level + offset_db).clamp(MIN_AUTO_DB, 0.0);
                    self.curve = Curve::new(threshold, self.learned.knee * knee_scale);
                }
            }
            _ => {}
        }
    }

    /// The positions for the next samples: 0 is the band's own gain, 1 its target. `side` is
    /// what the detector listens to; only the first channel unless there are two. Its power
    /// counts `weight` times. Also returns what is left of it after the filter.
    pub(crate) fn run(
        &mut self,
        side: &[[f64; CHUNK]; 2],
        channels: usize,
        weight: f64,
        n: usize,
    ) -> ([f64; CHUNK], [[f64; CHUNK]; 2]) {
        let mut heard = *side;
        {
            let [a, b] = &mut heard;
            if channels == 2 {
                self.filter.process(&mut [&mut a[..n], &mut b[..n]]);
            } else {
                self.filter.process(&mut [&mut a[..n]]);
            }
        }
        let follows_signal = self.settings.is_relative
            || matches!(self.settings.threshold, Threshold::Automatic { .. });
        let mut out = [0.0; CHUNK];
        let link = if channels == 2 {
            self.settings.link
        } else {
            Link::Sum
        };
        for i in 0..n {
            let square = |x: &[[f64; CHUNK]; 2]| -> f64 {
                weight * x[..channels].iter().map(|c| c[i] * c[i]).sum::<f64>()
            };
            if follows_signal {
                let [left, right] = [0, 1].map(|c| 2.0 * heard[c][i] * heard[c][i]);
                let power = match link {
                    Link::Maximum => left.max(right),
                    Link::Sum | Link::Average => square(&heard),
                };
                self.follow_signal(power, square(side));
            }
            let count = self.between.count;
            let mut between = [[0.0; MOST]; 2];
            for c in 0..channels {
                between[c] = self.between.next(c, heard[c][i]);
            }
            // first all powers, since the average takes one value for each sample
            let mut powers = [[0.0; MOST]; 2];
            for k in 0..count {
                // each channel as if the other had the same sound
                let [left, right] = [0, 1].map(|c| 2.0 * between[c][k] * between[c][k]);
                let both = weight * between[..channels].iter().map(|c| c[k] * c[k]).sum::<f64>();
                powers[0][k] = match link {
                    Link::Maximum => left.max(right),
                    Link::Sum => both,
                    Link::Average => left,
                };
                powers[1][k] = right;
            }
            let parts = if link == Link::Average { 2 } else { 1 };
            for (average, powers) in self.averages.iter_mut().zip(&mut powers[..parts]) {
                average.next(&mut powers[..count]);
            }
            let mut position = 0.0;
            for k in 0..count {
                let level = powers[..parts]
                    .iter()
                    .map(|p| self.curve.at(p[k]))
                    .sum::<f64>();
                position = self.rounded.next(self.follower.next(level / parts as f64));
            }
            out[i] = fade_curve(self.engagement.next()) * position;
        }
        (out, heard)
    }

    /// Moves the threshold with the signal. `power` is what the detector hears, `whole` the side
    /// signal before its filter.
    fn follow_signal(&mut self, power: f64, whole: f64) {
        let Dynamics {
            threshold,
            is_relative,
            knee_db,
            ..
        } = self.settings;
        let whole = if whole.is_finite() { whole } else { 0.0 };
        let (offset_db, knee_scale) = match threshold {
            Threshold::Manual(db) => {
                let reference = self.reference_db(whole, MIN_RELATIVE_POWER);
                self.curve = Curve::new(reference + db, knee_db);
                return;
            }
            Threshold::Automatic {
                offset_db,
                knee_scale,
            } => (offset_db, knee_scale),
        };
        let has_learned = self.learned.hear(power, whole, is_relative);
        let quiet = 10f64.powf(0.1 * MIN_AUTO_DB);
        let reference = if is_relative {
            let reference = self.reference_db(whole, quiet);
            if whole <= quiet {
                return;
            }
            reference
        } else {
            // nothing else moves this threshold
            if self.learned.threshold.is_some() && !has_learned {
                return;
            }
            0.0
        };
        // until the first level is known, what there is of it so far
        let level = self
            .learned
            .threshold
            .or_else(|| self.learned.window_level(is_relative));
        if let Some(level) = level {
            let threshold = (level + offset_db).clamp(MIN_AUTO_DB, 0.0) + reference;
            self.curve = Curve::new(threshold, self.learned.knee * knee_scale);
        }
    }

    /// The level that relative ones are relative to, after one more sample.
    fn reference_db(&mut self, whole: f64, floor: f64) -> f64 {
        // starts with the first sound and not from silence
        let before = if self.total > floor {
            self.total
        } else {
            whole
        };
        let kept = (-1.0 / (RELATIVE_SECONDS * self.sample_rate)).exp();
        self.total = before * kept + whole * (1.0 - kept);
        power_to_db((0.5 * (before + self.total)).max(MIN_RELATIVE_POWER))
    }
}

/// From a level to a position: 0 up to the knee below the threshold, 1 from the knee above it,
/// and the square of a straight line over the dB between them.
#[derive(Clone, Copy)]
struct Curve {
    offset: f64,
    slope: f64,
}

impl Curve {
    fn new(threshold_db: f64, knee_db: f64) -> Self {
        let slope = 0.5 / knee_db.max(MIN_KNEE_DB);
        Self {
            offset: -(threshold_db - knee_db.max(MIN_KNEE_DB)) * slope,
            slope: slope * 10.0 / std::f64::consts::LN_10,
        }
    }

    fn at(&self, power: f64) -> f64 {
        // a power that is not a number counts as silence
        let x = (power.max(MIN_POWER).ln() * self.slope + self.offset).clamp(0.0, 1.0);
        x * x
    }
}

/// Follows the position, fast up and slowly down.
struct Follower {
    attack: f64,
    release: f64,
    smoothness: f64,
    held: f64,
    now: f64,
}

impl Follower {
    fn new() -> Self {
        Self {
            attack: 0.0,
            release: 0.0,
            smoothness: 0.0,
            held: 0.0,
            now: 0.0,
        }
    }

    fn set(&mut self, sample_rate: f64, attack_ms: f64, release_ms: f64, smoothness: f64) {
        let kept = |ms: f64| {
            if ms < 0.001 {
                0.0
            } else {
                (-2000.0 * PI / (sample_rate * ms)).exp()
            }
        };
        self.attack = kept(attack_ms);
        self.release = kept(release_ms);
        self.smoothness = smoothness.clamp(0.0, 1.0);
    }

    fn reset(&mut self) {
        (self.held, self.now) = (0.0, 0.0);
    }

    fn next(&mut self, x: f64) -> f64 {
        let toward = |from: f64, to: f64, kept: f64| kept * (from - to) + to;
        self.held = x.max(toward(self.held, x, self.release));
        let smooth = toward(self.now, self.held, self.attack);
        let kept = if x >= self.now {
            self.attack
        } else {
            self.release
        };
        let direct = toward(self.now, x, kept);
        self.now = direct + self.smoothness * (smooth - direct);
        self.now
    }
}

/// The most points in time that are looked at for each sample.
const MOST: usize = 2;
/// How many samples each of them is calculated from.
const REACH: usize = 12;

/// The sound between the samples. A tone at a quarter of the sample rate is never sampled at its
/// peaks for a while and then always, so levels of samples alone go up and down, and the gain with
/// them: that makes tones that nobody has played. The present is half of [`REACH`] late.
struct Between {
    /// How many points there are for each sample, the last of which is the sample itself.
    count: usize,
    /// For each of the last samples, how much of it is in each point.
    weights: [[f64; MOST]; REACH],
    /// Twice around, so that the last samples are always in one piece. The newest comes first.
    past: [[f64; 2 * REACH]; 2],
    at: [usize; 2],
}

impl Between {
    fn new(sample_rate: f64) -> Self {
        let count = match sample_rate {
            _ if IS_REFERENCE => 1,
            _ if sample_rate < 80_000.0 => 2,
            _ => 1,
        };
        let half = (REACH / 2) as f64;
        let weights = std::array::from_fn(|i| {
            std::array::from_fn(|k| {
                let t = i as f64 - half + (k + 1) as f64 / count as f64;
                match t {
                    0.0 => 1.0,
                    _ if t.fract() == 0.0 || t.abs() >= half => 0.0,
                    // a sinc with a Kaiser window of 5
                    _ => {
                        let sinc = (PI * t).sin() / (PI * t);
                        sinc * bessel(5.0 * (1.0 - (t / half).powi(2)).sqrt()) / bessel(5.0)
                    }
                }
            })
        });
        Self {
            count,
            weights,
            past: [[0.0; 2 * REACH]; 2],
            at: [0; 2],
        }
    }

    fn reset(&mut self) {
        self.past = [[0.0; 2 * REACH]; 2];
    }

    fn next(&mut self, channel: usize, x: f64) -> [f64; MOST] {
        if self.count == 1 {
            return [x; MOST];
        }
        let at = (self.at[channel] + REACH - 1) % REACH;
        self.at[channel] = at;
        let past = &mut self.past[channel];
        // what is not a number would stay in every sum until it is out of reach
        let x = if x.is_finite() { x } else { 0.0 };
        (past[at], past[at + REACH]) = (x, x);
        let mut out = [0.0; MOST];
        for (x, weights) in past[at..at + REACH].iter().zip(&self.weights) {
            for (out, weight) in out.iter_mut().zip(weights) {
                *out += x * weight;
            }
        }
        out
    }
}

/// The modified Bessel function of order 0.
fn bessel(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..30 {
        term *= (0.5 * x / f64::from(k)).powi(2);
        sum += term;
    }
    sum
}

/// Keeps the gain from moving faster than the sound can follow. A gain that moves at a frequency
/// makes sound at the sum and the difference of the two, and what is beyond half of the sample rate
/// comes back as another tone. Four poles without overshoot, about 0.16 ms late.
struct Rounded {
    kept: f64,
    state: [f64; 4],
}

impl Rounded {
    const HZ: f64 = 4000.0;

    /// `rate` is how many points there are in a second.
    fn new(rate: f64) -> Self {
        Self {
            kept: (-2.0 * PI * Self::HZ / rate).exp(),
            state: [0.0; 4],
        }
    }

    fn reset(&mut self) {
        self.state = [0.0; 4];
    }

    fn next(&mut self, x: f64) -> f64 {
        if IS_REFERENCE {
            return x;
        }
        // each pole takes what the one before it had a moment ago, so that the processor can do all
        // of them at once
        let from = [x, self.state[0], self.state[1], self.state[2]];
        for (state, x) in self.state.iter_mut().zip(from) {
            *state = x + self.kept * (*state - x);
        }
        self.state[3]
    }
}

/// A sliding average of the power, mixed with the power itself.
struct Average {
    past: Vec<f64>,
    at: usize,
    /// How many of the past samples count; 0 is off.
    len: usize,
    mix: f64,
    sum: f64,
    /// The sum since the start of `past` was last passed. It replaces `sum` there, so that
    /// rounding errors cannot pile up.
    fresh: f64,
    samples_per_ms: f64,
}

impl Average {
    fn new(sample_rate: f64) -> Self {
        let samples_per_ms = sample_rate / 1000.0;
        Self {
            past: vec![0.0; (MAX_RMS_MS * samples_per_ms).round() as usize + 1],
            at: 0,
            len: 0,
            mix: 0.0,
            sum: 0.0,
            fresh: 0.0,
            samples_per_ms,
        }
    }

    fn reset(&mut self) {
        self.past.fill(0.0);
        (self.at, self.sum, self.fresh) = (0, 0.0, 0.0);
    }

    fn set(&mut self, ms: f64, mix: f64) {
        self.mix = mix.clamp(0.0, 1.0);
        let len = if ms > 0.001 {
            let samples = (ms.min(MAX_RMS_MS) * self.samples_per_ms).round() as usize;
            samples.clamp(1, self.past.len())
        } else {
            0
        };
        if len != self.len {
            // the newest samples move to the start, as many as still count
            let kept = self.len.min(len);
            let all = self.past.len();
            self.past.rotate_left((self.at + all - kept) % all);
            self.past[kept..].fill(0.0);
            (self.at, self.len) = (kept % all, len);
            self.sum = self.past[..kept].iter().sum();
            self.fresh = self.sum;
        }
    }

    /// Mixes the average with the powers within one sample.
    fn next(&mut self, powers: &mut [f64]) {
        if self.len == 0 {
            return;
        }
        let power = powers.iter().sum::<f64>() / powers.len() as f64;
        let power = if power.is_finite() { power } else { 0.0 };
        let all = self.past.len();
        let oldest = (self.at + all - self.len) % all;
        self.sum += power - self.past[oldest];
        self.past[self.at] = power;
        self.fresh += power;
        self.at += 1;
        if self.at == all {
            self.at = 0;
            if self.len == all {
                self.sum = self.fresh;
            }
            self.fresh = 0.0;
        } else if self.at == self.len {
            // everything that counts has come since the start
            self.sum = self.fresh;
        }
        let average = self.sum.max(0.0) / self.len as f64 * self.mix;
        powers
            .iter_mut()
            .for_each(|p| *p = *p * (1.0 - self.mix) + average);
    }
}

/// How many steps of 1 dB levels are sorted into.
const BINS: usize = 80;

/// Learns the usual level and how far levels spread.
struct Learned {
    bins: [f64; BINS],
    weight: f64,
    kept: f64,
    window: usize,
    samples: usize,
    heard: f64,
    whole: f64,
    threshold: Option<f64>,
    knee: f64,
}

impl Learned {
    fn new(sample_rate: f64) -> Self {
        let window = (WINDOW_SECONDS * sample_rate).round().max(1.0);
        Self {
            bins: [0.0; BINS],
            weight: 0.0,
            kept: KEPT_PER_SECOND.powf(window / sample_rate),
            window: window as usize,
            samples: 0,
            heard: 0.0,
            whole: 0.0,
            threshold: None,
            knee: MIN_AUTO_KNEE_DB,
        }
    }

    fn reset(&mut self) {
        self.bins = [0.0; BINS];
        self.weight = 0.0;
        (self.samples, self.heard, self.whole) = (0, 0.0, 0.0);
        (self.threshold, self.knee) = (None, MIN_AUTO_KNEE_DB);
    }

    /// Takes one sample. Returns whether that taught something.
    fn hear(&mut self, power: f64, whole: f64, is_relative: bool) -> bool {
        self.heard += power;
        self.whole += whole;
        self.samples += 1;
        if self.samples < self.window {
            return false;
        }
        let level = self.window_level(is_relative);
        (self.samples, self.heard, self.whole) = (0, 0.0, 0.0);
        let Some(level) = level else { return false };
        self.bins.iter_mut().for_each(|b| *b *= self.kept);
        self.weight = self.weight * self.kept + 1.0;
        let bin = (level - MIN_AUTO_DB).clamp(0.0, (BINS - 1) as f64);
        self.bins[bin as usize] += 1.0;
        let [low, middle, high] = [0.1, 0.5, 0.9].map(|p| self.percentile(p));
        self.threshold = Some(middle);
        self.knee = (0.5 * (high - low)).clamp(MIN_AUTO_KNEE_DB, MAX_KNEE_DB);
        true
    }

    /// The level of the window so far. `None` if it is too quiet to say anything.
    fn window_level(&self, is_relative: bool) -> Option<f64> {
        if self.samples == 0 {
            return None;
        }
        // a level on the edge of a step must not fall to either side by a rounding error
        let snap = |db: f64| {
            let edge = db.round();
            if (db - edge).abs() < 1e-9 { edge } else { db }
        };
        let count = self.samples as f64;
        let heard = power_to_db(self.heard / count);
        let whole = if is_relative {
            power_to_db(self.whole / count)
        } else {
            0.0
        };
        let level = snap(heard - whole);
        let is_usable = level.is_finite()
            && snap(heard) > -120.0
            && snap(whole) > MIN_AUTO_DB
            && level > MIN_AUTO_DB;
        is_usable.then_some(level.min(0.0))
    }

    fn percentile(&self, p: f64) -> f64 {
        let target = self.weight * p;
        let mut sum = 0.0;
        for (i, bin) in self.bins.iter().enumerate() {
            sum += bin;
            if sum >= target {
                let part = if *bin > 1e-3 {
                    (target - (sum - bin)) / bin
                } else {
                    0.0
                };
                return MIN_AUTO_DB + i as f64 + part;
            }
        }
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: f64 = 48_000.0;

    #[test]
    fn a_quarter_of_the_way_at_the_threshold() {
        let curve = Curve::new(-30.0, 10.0);
        let at = |db: f64| curve.at(10f64.powf(db / 10.0));
        for (db, position) in [
            (-60.0, 0.0),
            (-40.0, 0.0),
            (-30.0, 0.25),
            (-20.0, 1.0),
            (6.0, 1.0),
        ] {
            assert!((at(db) - position).abs() < 1e-12, "{db}");
        }
        assert_eq!(curve.at(0.0), 0.0);
        assert_eq!(curve.at(f64::NAN), 0.0);
        // a knee of nothing is a switch
        let switch = Curve::new(-30.0, 0.0);
        assert_eq!(switch.at(10f64.powf(-3.01)), 0.0);
        assert_eq!(switch.at(10f64.powf(-2.99)), 1.0);
    }

    #[test]
    fn times_are_those_to_nearly_all_of_the_way() {
        let mut follower = Follower::new();
        follower.set(FS, 10.0, 100.0, 0.0);
        let after = |f: &mut Follower, x: f64, ms: f64| {
            (0..(ms * 48.0) as usize).fold(0.0, |_, _| f.next(x))
        };
        assert!((after(&mut follower, 1.0, 10.0) - 0.998).abs() < 0.001);
        after(&mut follower, 1.0, 100.0);
        assert!((after(&mut follower, 0.0, 100.0) - 0.002).abs() < 0.001);
        follower.set(FS, 0.0, 0.0, 0.0);
        assert_eq!(follower.next(0.7), 0.7);
        assert_eq!(follower.next(0.2), 0.2);
    }

    #[test]
    fn the_average_is_exact_for_ever() {
        for (ms, len) in [(1.0, 48), (40.0, 1920), (0.02, 1)] {
            let mut average = Average::new(FS);
            average.set(ms, 1.0);
            assert_eq!(average.len, len);
            let mut past = std::collections::VecDeque::from(vec![0.0; len]);
            let mut x = 0.5;
            for i in 0..20_000 {
                x = 3.9 * x * (1.0 - x);
                // loud, then so quiet that errors of the loud part would show
                let power = if i < 10_000 { 1e6 * x } else { 1e-9 * x };
                past.pop_front();
                past.push_back(power);
                let mut got = [power];
                average.next(&mut got);
                let [got] = got;
                if i % 997 == 0 && !(10_000..14_000).contains(&i) {
                    let want = past.iter().sum::<f64>() / len as f64;
                    assert!(
                        (got - want).abs() <= 1e-9 * want,
                        "{ms} ms at {i}: {got} {want}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_average_can_change_its_length_at_any_time() {
        let mut average = Average::new(FS);
        let next = |average: &mut Average, power: f64| {
            let mut powers = [power];
            average.next(&mut powers);
            powers[0]
        };
        average.set(10.0, 1.0);
        (0..1000).for_each(|_| _ = next(&mut average, 2.0));
        average.set(3.0, 1.0);
        assert!((next(&mut average, 2.0) - 2.0).abs() < 1e-12);
        average.set(20.0, 1.0);
        // what was forgotten counts as silence until there is enough again
        assert!(next(&mut average, 2.0) < 1.0);
        let last = (0..2000).fold(0.0, |_, _| next(&mut average, 2.0));
        assert!((last - 2.0).abs() < 1e-12);
        average.set(0.0, 1.0);
        assert_eq!(next(&mut average, 5.0), 5.0);
    }

    #[test]
    fn the_usual_level_is_learned() {
        let mut learned = Learned::new(FS);
        let mut play = |db: f64, seconds: f64| {
            for _ in 0..(seconds * FS) as usize {
                learned.hear(10f64.powf(db / 10.0), 1.0, false);
            }
            (learned.threshold, learned.knee)
        };
        assert_eq!(play(-100.0, 1.0), (None, 5.0));
        let (threshold, knee) = play(-30.5, 3.0);
        assert!((threshold.unwrap() + 30.5).abs() < 0.51);
        assert_eq!(knee, 5.0);
        // the newest levels count most
        let (threshold, _) = play(-12.5, 60.0);
        assert!((threshold.unwrap() + 12.5).abs() < 0.51);
    }
}
