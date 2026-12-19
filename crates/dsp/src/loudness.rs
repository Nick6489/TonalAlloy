// SPDX-License-Identifier: AGPL-3.0-only
//! How much louder the bands make the sound: estimated from their curves, or measured.
//!
//! Loudness is that of ITU-R BS.1770: the power after a shelf and a high pass that stand for the
//! head and the ear.

use crate::equalizer::{BAND_COUNT, ChannelMode};
use crate::filter::{CHUNK, ParametricFilter};
use crate::smooth::Smoothing;
use tonal_alloy_design::{
    Cascade, Complex, FilterSpec, FilterType, Realization, Response, Slope, StateVariable,
    db_to_gain, design_factors, design_parallel,
};

/// The two filters of BS.1770. A shelf there is named by its poles, at 1681.97 Hz, and here by the
/// middle of its slope.
const WEIGHTING: [FilterSpec; 2] = [
    FilterSpec {
        kind: FilterType::HighShelf,
        slope: Slope::Db12,
        frequency_hz: 1499.1,
        gain_db: 3.999_84,
        q: std::f64::consts::FRAC_1_SQRT_2,
        strength: 1.0,
    },
    FilterSpec {
        kind: FilterType::HighPass,
        slope: Slope::Db12,
        frequency_hz: 38.135,
        gain_db: 0.0,
        q: 0.500_33,
        strength: 1.0,
    },
];

const POINTS: usize = 64;
/// How much of the power of typical music is in the middle. The sides are 9.5 dB below it.
const MIDDLE: f64 = 0.9;
/// A cut that leaves almost nothing must not be answered with any gain at all.
const MOST_DB: f64 = 20.0;

/// A band as the estimate needs it.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Heard {
    pub(crate) spec: FilterSpec,
    pub(crate) mode: ChannelMode,
    pub(crate) is_parallel: bool,
}

/// Estimates the loudness for sound with the same power in every octave, which is close to most
/// music. It does not know the real sound, but it never moves by itself.
pub(crate) struct Estimate {
    sample_rate: f64,
    /// Radians per sample.
    at: [f64; POINTS],
    weights: [f64; POINTS],
    known: [Option<(FilterSpec, bool)>; BAND_COUNT],
    /// What each band makes of the power, or what it adds to the sound in parallel form.
    curves: Vec<[Complex; POINTS]>,
}

impl Estimate {
    pub(crate) fn new(sample_rate: f64) -> Self {
        let top = 20_000f64.min(0.45 * sample_rate);
        let at: [f64; POINTS] = std::array::from_fn(|i| {
            let hz = 20.0 * (top / 20.0).powf(i as f64 / (POINTS - 1) as f64);
            std::f64::consts::TAU * hz / sample_rate
        });
        let weighting = WEIGHTING.map(|spec| design_factors(&spec, sample_rate));
        let weights = at.map(|w| weighting.iter().map(|f| power(f, w)).product());
        Self {
            sample_rate,
            at,
            weights,
            known: [None; BAND_COUNT],
            curves: vec![[Complex::default(); POINTS]; BAND_COUNT],
        }
    }

    /// How much louder these bands make a mono or stereo sound, in dB.
    pub(crate) fn of(&mut self, bands: &[Option<Heard>; BAND_COUNT], is_mono: bool) -> f64 {
        for (band, heard) in bands.iter().enumerate() {
            let wanted = heard.map(|h| (h.spec, h.is_parallel));
            if wanted.is_some() && wanted != self.known[band] {
                self.known[band] = wanted;
                self.draw(band);
            }
        }
        let (mut before, mut after) = (0.0, 0.0);
        for i in 0..POINTS {
            // for each channel mode, the bands beside each other and those after them
            let mut beside = [Complex::real(1.0); 5];
            let mut powers = [1.0; 5];
            for (band, heard) in bands.iter().enumerate() {
                let Some(heard) = heard else { continue };
                let mode = if is_mono {
                    ChannelMode::Stereo
                } else {
                    heard.mode
                };
                let curve = self.curves[band][i];
                let group = ChannelMode::ALL.iter().position(|m| *m == mode);
                let group = group.unwrap_or_default();
                if heard.is_parallel {
                    beside[group] = beside[group] + curve;
                } else {
                    powers[group] *= curve.re;
                }
            }
            let all: [f64; 5] = std::array::from_fn(|g| powers[g] * beside[g].norm_sqr());
            let [both, left, right, mid, side] = all;
            let (l, r) = (left.sqrt(), right.sqrt());
            let (same, other) = (0.25 * (l + r) * (l + r), 0.25 * (l - r) * (l - r));
            let sides = 1.0 - MIDDLE;
            let sum =
                mid * (same * MIDDLE + other * sides) + side * (other * MIDDLE + same * sides);
            before += self.weights[i];
            after += self.weights[i] * both * sum;
        }
        let db = 10.0 * (after / before).max(1e-12).log10();
        db.clamp(-MOST_DB, MOST_DB)
    }

    fn draw(&mut self, band: usize) {
        let Some((spec, is_parallel)) = self.known[band] else {
            return;
        };
        self.curves[band] = if is_parallel {
            let cascade: Cascade<StateVariable> = design_parallel(&spec, self.sample_rate);
            let gain = db_to_gain(spec.gain_db) - 1.0;
            self.at.map(|w| cascade.response(w) * gain)
        } else {
            let cascade = design_factors(&spec, self.sample_rate);
            self.at.map(|w| Complex::real(power(&cascade, w)))
        };
    }
}

fn power(cascade: &Cascade<tonal_alloy_design::Factors>, w: f64) -> f64 {
    let sine = (0.5 * w).sin().powi(2);
    cascade.sections().iter().map(|s| s.power(sine)).product()
}

/// A tenth of a second counts if its loudness before the bands is above -70 LUFS.
const SILENCE: f64 = 1.17e-7;

/// Measures how much louder the sound is after the bands than before them.
pub(crate) struct Meter<R> {
    before: [ParametricFilter<R>; 2],
    after: [ParametricFilter<R>; 2],
    /// Samples in a tenth of a second.
    block: usize,
    samples: usize,
    sums: [f64; 2],
    totals: [f64; 2],
    blocks: usize,
}

impl<R: Realization> Meter<R> {
    pub(crate) fn new(sample_rate: f64) -> Self {
        let filters =
            || WEIGHTING.map(|spec| ParametricFilter::new(spec, sample_rate, Smoothing::default()));
        Self {
            before: filters(),
            after: filters(),
            block: (sample_rate / 10.0).round().max(1.0) as usize,
            samples: 0,
            sums: [0.0; 2],
            totals: [0.0; 2],
            blocks: 0,
        }
    }

    pub(crate) fn reset(&mut self) {
        for filter in self.before.iter_mut().chain(&mut self.after) {
            filter.reset();
        }
        (self.samples, self.blocks) = (0, 0);
        (self.sums, self.totals) = ([0.0; 2], [0.0; 2]);
    }

    pub(crate) fn hear<const C: usize>(
        &mut self,
        before: &[[f64; CHUNK]; C],
        after: &[&mut [f64]; C],
    ) {
        let n = after[0].len();
        let mut sounds = [*before; 2];
        for (sound, after) in sounds[1].iter_mut().zip(after) {
            sound[..n].copy_from_slice(after);
        }
        let filters = [&mut self.before, &mut self.after];
        for (sound, filters) in sounds.iter_mut().zip(filters) {
            for filter in filters {
                filter.run(sound.each_mut().map(|c| &mut c[..n]));
            }
        }
        for i in 0..n {
            for (sum, sound) in self.sums.iter_mut().zip(&sounds) {
                *sum += sound.iter().map(|c| c[i] * c[i]).sum::<f64>();
            }
            self.samples += 1;
            if self.samples == self.block {
                if self.sums[0] > SILENCE * self.block as f64 && self.sums[1].is_finite() {
                    self.totals[0] += self.sums[0];
                    self.totals[1] += self.sums[1];
                    self.blocks += 1;
                }
                (self.samples, self.sums) = (0, [0.0; 2]);
            }
        }
    }

    /// How much louder it is, in dB, and how many seconds of sound say so.
    pub(crate) fn result(&self) -> (f64, f64) {
        if self.blocks == 0 {
            return (0.0, 0.0);
        }
        let ratio = (self.totals[1] / self.totals[0]).max(1e-12);
        (10.0 * ratio.log10(), self.blocks as f64 / 10.0)
    }
}
