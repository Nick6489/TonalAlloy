// SPDX-License-Identifier: AGPL-3.0-only
//! Spectral dynamics: a band that only moves where the sound stands out from its surroundings.
//!
//! The band has two curves, at its own gain and at its target. At each frequency the sound in a
//! narrow spot is compared with that of an octave on either side, without the spot and its slopes. Where the spot
//! is louder by more than the threshold, the curve goes from the first to the second by just as many
//! dB, and no farther. So the curves say where and how much, and the sound says when.
//!
//! Low frequencies need a long look to be told apart, and high ones a short look to be fast. So
//! there are two, of 171 and 43 ms, which fade into each other between 250 and 500 Hz.
//!
//! This runs beside the stage for linear phase, which needs a curve for each segment, and is always
//! one segment ahead of it.

use crate::dynamics::Link;
use crate::equalizer::BAND_COUNT;
use crate::filter::CHUNK;
use crate::linear;
use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use std::f64::consts::PI;
use std::sync::Arc;
use tonal_alloy_design::{FilterSpec, design_factors};

/// How a band with spectral dynamics works.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Setting {
    pub(crate) spec: FilterSpec,
    pub(crate) target_db: f64,
    pub(crate) threshold_db: f64,
    pub(crate) width_octaves: f64,
    pub(crate) attack_ms: f64,
    pub(crate) release_ms: f64,
    pub(crate) link: Link,
    pub(crate) is_on: bool,
}

/// What a band hears: the samples at hand, and how many channels count.
pub(crate) type Sound<'a> = Option<(&'a [[f64; CHUNK]; 2], usize)>;

/// How many dB a spot may change without a new curve.
const STILL_DB: f64 = 1e-3;
/// Sound below this mean power, -100 dB, is silence.
const SILENCE: f64 = 1e-10;

/// One way to look at the sound.
struct Look {
    /// In samples.
    size: usize,
    /// How many segments pass from one look to the next.
    every: usize,
    /// The bins it is responsible for.
    bins: std::ops::Range<usize>,
    forward: Arc<dyn RealToComplex<f64>>,
    window: Vec<f64>,
}

/// What a band has found in one of the two ways.
struct Found {
    /// The average power of each bin.
    power: Vec<f64>,
    /// By how many dB each bin stands out beyond the threshold, for the next segment and for this
    /// one.
    next: Vec<f64>,
    ready: Vec<f64>,
    /// How much wider the surroundings of each bin are than its spot, for the width below.
    ratio: Vec<f64>,
    width_octaves: f64,
    /// The farthest that the gain moves at any of these, in dB, for the next segment and for this.
    farthest: [f64; 2],
}

struct Spot {
    asked: Option<Setting>,
    /// What was asked for when this segment began.
    taken: Option<Setting>,
    /// What the two curves are drawn for.
    drawn: Option<(FilterSpec, f64)>,
    /// The natural logarithm of the curves.
    own: Vec<f64>,
    target: Vec<f64>,
    /// The curves themselves.
    ends: [Vec<f64>; 2],
    sound: [Vec<f64>; 2],
    channels: usize,
    found: [Found; 2],
    is_changed: bool,
    /// Changes with what is ready and with the curves.
    version: u64,
}

pub(crate) struct Spots {
    sample_rate: f64,
    half: usize,
    hop: usize,
    /// The long one, then the short one.
    looks: [Look; 2],
    /// How much of the long one counts at each point of a curve.
    blend: Vec<f64>,
    sines: Vec<f64>,
    bands: Vec<Spot>,
    /// Where the next sample goes.
    at: usize,
    /// The same when this segment began.
    began: usize,
    time: usize,
    /// The next band whose curves are drawn, and the next one that looks at its sound.
    slot: usize,
    band: usize,
    /// Counts the segments.
    segment: usize,
    channels: usize,
    work: Vec<f64>,
    spectrum: Vec<Complex<f64>>,
    scratch: Vec<Complex<f64>>,
    fresh: Vec<f64>,
    /// The sum of the power up to each bin.
    sums: Vec<f64>,
}

/// Where the long look ends and where the short one has taken over.
const BLEND_HZ: (f64, f64) = (250.0, 500.0);

impl Spots {
    /// For a stage with kernels of twice `half` and segments of twice `hop`. `size` is the length
    /// of the short look in samples.
    pub(crate) fn new(half: usize, hop: usize, size: usize, sample_rate: f64) -> Self {
        let mut planner = RealFftPlanner::new();
        let mut look = |size: usize, every: usize, from_hz: f64, to_hz: f64| {
            let bin = |hz: f64| (hz * size as f64 / sample_rate) as usize;
            Look {
                size,
                every,
                bins: bin(from_hz)..(bin(to_hz) + 2).min(size / 2 + 1),
                forward: planner.plan_fft_forward(size),
                // a full scale sine has a power of 1/2 in all its bins together
                window: (0..size)
                    .map(|i| (PI * i as f64 / size as f64).sin().powi(2) * (16.0 / 3.0f64).sqrt())
                    .collect(),
            }
        };
        let looks = [
            look(4 * size, 4, 0.0, BLEND_HZ.1),
            look(size, 1, BLEND_HZ.0, 0.5 * sample_rate),
        ];
        let longest = looks[0].size;
        let bins = longest / 2 + 1;
        let scratch = looks.iter().map(|l| l.forward.get_scratch_len()).max();
        let zeros = |n: usize| vec![0.0; n];
        let found = |look: &Look| {
            let bins = look.size / 2 + 1;
            Found {
                power: zeros(bins),
                next: zeros(bins),
                ready: zeros(bins),
                ratio: zeros(bins),
                width_octaves: 0.0,
                farthest: [0.0; 2],
            }
        };
        Self {
            sample_rate,
            half,
            hop,
            blend: (0..=half)
                .map(|k| {
                    let hz = 0.5 * sample_rate * k as f64 / half as f64;
                    ((BLEND_HZ.1 - hz) / (BLEND_HZ.1 - BLEND_HZ.0)).clamp(0.0, 1.0)
                })
                .collect(),
            sines: (0..=half)
                .map(|k| (0.5 * PI * k as f64 / half as f64).sin().powi(2))
                .collect(),
            bands: (0..BAND_COUNT)
                .map(|_| Spot {
                    asked: None,
                    taken: None,
                    drawn: None,
                    own: zeros(half + 1),
                    target: zeros(half + 1),
                    ends: [vec![1.0; half + 1], vec![1.0; half + 1]],
                    sound: std::array::from_fn(|_| zeros(half + longest + 2 * hop)),
                    channels: 1,
                    found: [found(&looks[0]), found(&looks[1])],
                    is_changed: false,
                    version: 0,
                })
                .collect(),
            at: 0,
            began: 0,
            time: 0,
            slot: 0,
            band: 0,
            segment: 0,
            channels: 0,
            work: zeros(longest),
            spectrum: vec![Complex::default(); bins],
            scratch: vec![Complex::default(); scratch.unwrap_or(0)],
            fresh: zeros(bins),
            sums: zeros(bins + 1),
            looks,
        }
    }

    pub(crate) fn reset(&mut self) {
        (self.at, self.began, self.time, self.segment) = (0, 0, 0, 0);
        (self.slot, self.band) = (0, 0);
        self.bands.iter_mut().for_each(Spot::forget);
    }

    pub(crate) fn ask(&mut self, band: usize, setting: Option<Setting>) {
        let spot = &mut self.bands[band];
        if setting.is_some() && spot.asked.is_none() {
            // it may have been another band when it was last used
            spot.forget();
        }
        spot.asked = setting;
    }

    /// Hears the next `n` samples of an equalizer with so many channels.
    pub(crate) fn run<'a>(
        &mut self,
        n: usize,
        channels: usize,
        sound: impl Fn(usize) -> Sound<'a>,
    ) {
        if std::mem::replace(&mut self.channels, channels) != channels {
            self.reset();
        }
        let mut done = 0;
        while done < n {
            let slot_at = |slot: usize| slot * self.hop / linear::SLOTS;
            let band_at = |band: usize| band * self.hop / BAND_COUNT;
            if self.slot < BAND_COUNT && slot_at(self.slot) <= self.time {
                if self.slot == 0 {
                    self.bands.iter_mut().for_each(|s| s.taken = s.asked);
                }
                self.draw_both(self.slot);
                self.slot += 1;
                continue;
            }
            if self.band < BAND_COUNT && band_at(self.band) <= self.time {
                self.look(self.band);
                self.band += 1;
                continue;
            }
            let mut next = self.hop;
            if self.slot < BAND_COUNT {
                next = next.min(slot_at(self.slot));
            }
            if self.band < BAND_COUNT {
                next = next.min(band_at(self.band));
            }
            let len = self.bands[0].sound[0].len();
            let count = (next - self.time).min(n - done).min(len - self.at);
            for (band, spot) in self.bands.iter_mut().enumerate() {
                if spot.asked.is_none() {
                    continue;
                }
                let heard = sound(band);
                spot.channels = heard.map_or(1, |(_, channels)| channels);
                for (c, to) in spot.sound.iter_mut().enumerate() {
                    let to = &mut to[self.at..self.at + count];
                    match heard {
                        Some((from, channels)) if c < channels => {
                            for (to, x) in to.iter_mut().zip(&from[c][done..done + count]) {
                                *to = if x.abs() < crate::filter::ABSURD {
                                    *x
                                } else {
                                    0.0
                                };
                            }
                        }
                        _ => to.fill(0.0),
                    }
                }
            }
            done += count;
            self.time += count;
            self.at = (self.at + count) % len;
            if self.time == self.hop {
                (self.time, self.slot, self.band, self.began) = (0, 0, 0, self.at);
                self.segment += 1;
                for spot in &mut self.bands {
                    if std::mem::take(&mut spot.is_changed) {
                        for found in &mut spot.found {
                            found.ready.copy_from_slice(&found.next);
                            found.farthest[1] = found.farthest[0];
                        }
                        spot.version += 1;
                    }
                }
            }
        }
    }

    /// Draws the two curves of a band if they have changed. The stage asks for them at the same
    /// sample, so that it does not matter how far this is ahead of it.
    fn draw_both(&mut self, band: usize) {
        let spot = &mut self.bands[band];
        let Some(setting) = spot.taken else { return };
        let wanted = (setting.spec, setting.target_db);
        if spot.drawn != Some(wanted) {
            spot.drawn = Some(wanted);
            spot.version += 1;
            let target = FilterSpec {
                gain_db: setting.target_db,
                ..setting.spec
            };
            let [own, far] = &mut spot.ends;
            for (curve, end, spec) in [
                (&mut spot.own, own, setting.spec),
                (&mut spot.target, far, target),
            ] {
                let sections = design_factors(&spec, self.sample_rate);
                curve.fill(1.0);
                for section in sections.sections() {
                    for (power, sine) in curve.iter_mut().zip(&self.sines) {
                        *power *= section.power(*sine);
                    }
                }
                for (x, end) in curve.iter_mut().zip(end) {
                    *x = 0.5 * x.max(1e-30).ln();
                    *end = x.exp();
                }
            }
        }
        for (found, look) in spot.found.iter_mut().zip(&self.looks) {
            if found.width_octaves != setting.width_octaves {
                found.width_octaves = setting.width_octaves;
                let bins = look.size / 2 + 1;
                for k in look.bins.clone() {
                    let e = Edges::of(k, bins, setting.width_octaves);
                    let around = e.far_high * e.near_low / (e.near_high * e.far_low);
                    // without surroundings nothing stands out
                    let around = around.log2().max(0.0);
                    found.ratio[k] = around / (e.high / e.low).log2();
                }
            }
        }
    }

    /// Finds out where the sound of a band will stand out in the next segment.
    fn look(&mut self, band: usize) {
        let Some(setting) = self.bands[band].taken else {
            return;
        };
        // the long look is taken by a few bands at a time
        for which in 0..2 {
            if (self.segment + band).is_multiple_of(self.looks[which].every) {
                self.look_at(band, which, setting);
            }
        }
    }

    fn look_at(&mut self, band: usize, which: usize, setting: Setting) {
        let spot = &mut self.bands[band];
        let look = &self.looks[which];
        let found = &mut spot.found[which];
        let bins = look.size / 2 + 1;
        // The sound ends with the segment, so that the gain does not run ahead of it. The middle of
        // that segment will be played half a kernel after this one began
        let len = spot.sound[0].len();
        let start = (self.began + 2 * len + self.hop - self.half - look.size) % len;
        let fresh = &mut self.fresh[..bins];
        fresh.fill(0.0);
        for c in 0..spot.channels {
            let (late, early) = spot.sound[c].split_at(start);
            let sound = early.iter().chain(late).zip(&look.window);
            let work = &mut self.work[..look.size];
            let spectrum = &mut self.spectrum[..bins];
            for (to, (x, w)) in work.iter_mut().zip(sound) {
                *to = x * w;
            }
            let result = look
                .forward
                .process_with_scratch(work, spectrum, &mut self.scratch);
            debug_assert!(result.is_ok());
            let scale = 1.0 / (look.size as f64 * look.size as f64);
            for (to, x) in fresh.iter_mut().zip(&*spectrum) {
                let power = x.norm_sqr() * scale;
                *to = match setting.link {
                    Link::Maximum => to.max(power),
                    Link::Sum | Link::Average => *to + power,
                };
            }
        }
        let kept = |ms: f64| {
            let hops = ms / 1000.0 * self.sample_rate / (self.hop * look.every) as f64;
            if hops < 1e-3 {
                0.0
            } else {
                (-2.0 * PI / hops).exp()
            }
        };
        let (rise, fall) = (kept(setting.attack_ms), kept(setting.release_ms));
        let mut sum = 0.0;
        let sums = &mut self.sums[..=bins];
        for ((power, fresh), after) in found.power.iter_mut().zip(&*fresh).zip(&mut sums[1..]) {
            *power = rise * (*power - fresh) + fresh;
            sum += *power;
            *after = sum;
        }
        // the power up to a place between two bins
        let up_to = |place: f64| {
            let place = (place + 0.5).clamp(0.0, bins as f64);
            let bin = (place as usize).min(bins - 1);
            sums[bin] + (place - bin as f64) * (sums[bin + 1] - sums[bin])
        };
        let spread = (0.5 * setting.width_octaves).exp2();
        let threshold = 10f64.powf(setting.threshold_db / 10.0);
        for k in look.bins.clone() {
            let e = Edges::with(k, bins, spread);
            let inside = up_to(e.high) - up_to(e.low);
            let around =
                up_to(e.far_high) - up_to(e.near_high) + up_to(e.near_low) - up_to(e.far_low);
            let ratio = inside * found.ratio[k];
            // most do not stand out, which is quickly found
            let is_out = setting.is_on && inside >= SILENCE && ratio > threshold * around;
            let out = if is_out {
                let db = 10.0 * (ratio / around.max(1e-30)).log10() - setting.threshold_db;
                db.clamp(0.0, 60.0)
            } else {
                0.0
            };
            let before = found.next[k];
            let now = if out >= before || !setting.is_on {
                out
            } else {
                fall * (before - out) + out
            };
            let now = if now < STILL_DB { 0.0 } else { now };
            if (now - before).abs() >= STILL_DB || (now == 0.0) != (before == 0.0) {
                found.next[k] = now;
                spot.is_changed = true;
            }
        }
        if spot.is_changed {
            let ratio = self.half as f64 / (bins - 1) as f64;
            let ways = look.bins.clone().map(|k| {
                let at = ((k as f64 * ratio).round() as usize).min(self.half);
                let way = (spot.target[at] - spot.own[at]) * 20.0 / std::f64::consts::LN_10;
                way.clamp(-found.next[k], found.next[k])
            });
            found.farthest[0] = ways.fold(0.0, |a, b| if b.abs() > a.abs() { b } else { a });
        }
    }

    /// A number that changes with what [`draw`](Self::draw) gives.
    pub(crate) fn version(&self, band: usize) -> u64 {
        self.bands[band].version
    }

    /// The curve of a band for this segment.
    pub(crate) fn draw(&self, band: usize, curve: &mut [f64]) {
        let spot = &self.bands[band];
        for (k, to) in curve.iter_mut().enumerate() {
            let out = self.out(spot, k);
            let way = spot.target[k] - spot.own[k];
            *to = if out == 0.0 {
                spot.ends[0][k]
            } else if out >= way.abs() {
                spot.ends[1][k]
            } else {
                (spot.own[k] + out.copysign(way)).exp()
            };
        }
    }

    /// The farthest that the gain of a band has moved at any frequency, in dB.
    pub(crate) fn movement(&self, band: usize) -> f64 {
        let [long, short] = [0, 1].map(|which| self.bands[band].found[which].farthest[1]);
        if long.abs() > short.abs() {
            long
        } else {
            short
        }
    }

    /// How far the sound stands out at one point of the curve, as a natural logarithm.
    fn out(&self, spot: &Spot, k: usize) -> f64 {
        let out = |which: usize| {
            let ready = &spot.found[which].ready;
            let place = k as f64 * (ready.len() - 1) as f64 / self.half as f64;
            let bin = (place as usize).min(ready.len() - 2);
            let (a, b) = (ready[bin], ready[bin + 1]);
            a + (place - bin as f64) * (b - a)
        };
        let out = match self.blend[k] {
            0.0 => out(1),
            1.0 => out(0),
            long => long * out(0) + (1.0 - long) * out(1),
        };
        out * std::f64::consts::LN_10 / 20.0
    }
}

/// The edges of a spot and of its surroundings, in bins.
struct Edges {
    low: f64,
    high: f64,
    near_low: f64,
    near_high: f64,
    far_low: f64,
    far_high: f64,
}

impl Edges {
    fn of(k: usize, bins: usize, width_octaves: f64) -> Self {
        Self::with(k, bins, (0.5 * width_octaves).exp2())
    }

    /// `spread` is the ratio of an edge of the spot to its middle.
    fn with(k: usize, bins: usize, spread: f64) -> Self {
        let place = (k as f64).max(0.5);
        // at low frequencies a spot is as wide as the transform can tell
        let low = (place / spread).min(place - 0.75).max(0.25);
        let high = (place * spread).max(place + 0.75);
        // a resonance has slopes, which are not its surroundings
        let (near_low, near_high) = (low * low / place, high * high / place);
        Self {
            low,
            high,
            near_low,
            near_high,
            far_low: (0.5 * near_low).max(0.05),
            far_high: (2.0 * near_high).min(bins as f64),
        }
    }
}

impl Spot {
    fn forget(&mut self) {
        self.sound.iter_mut().for_each(|x| x.fill(0.0));
        for found in &mut self.found {
            for x in [&mut found.power, &mut found.next, &mut found.ready] {
                x.fill(0.0);
            }
            found.farthest = [0.0; 2];
        }
        self.version += 1;
    }
}
