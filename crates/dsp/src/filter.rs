// SPDX-License-Identifier: AGPL-3.0-only
// The serial processing follows SerialIIR of ZL Equalizer 2 at abc6de9d
// (Copyright (C) 2026 zsliu98, AGPL-3.0).
//! One filter of fixed type and slope, with smoothed values.

use crate::smooth::{Glide, Ramp, Smoothing};
use tonal_alloy_design::{Cascade, FilterSpec, MAX_SECTIONS, Realization, design};

/// The most channels a filter processes together.
pub const MAX_CHANNELS: usize = 2;

/// Work is cut into pieces this long, after each of which the states are looked at.
pub(crate) const CHUNK: usize = 64;

/// States below this (-600 dB) become zero, long before they slow the processor down as
/// denormals.
const SILENCE: f64 = 1e-30;

/// No audio is 300 dB over full scale. A state there is the trace of a broken input, and could
/// ring for minutes before it came back into range.
const ABSURD: f64 = 1e15;

type ChannelState = [[f64; 2]; MAX_SECTIONS];

/// One filter. The structure `R` sets how it behaves while its values move; the response at
/// rest is the same for every structure.
#[derive(Clone, Debug)]
pub struct ParametricFilter<R> {
    sample_rate: f64,
    smoothing: Smoothing,
    spec: FilterSpec,
    log_frequency: Ramp,
    gain_db: Glide,
    /// The gain at position 1, for a filter whose gain follows a detector.
    target_db: Glide,
    /// The gain that `cascade` was designed for while it follows one.
    designed_db: f64,
    log_q: Glide,
    cascade: Cascade<R>,
    state: [ChannelState; MAX_CHANNELS],
}

impl<R: Realization> ParametricFilter<R> {
    /// A filter at rest at `spec`.
    ///
    /// # Panics
    /// If the sample rate is not a positive number.
    pub fn new(spec: FilterSpec, sample_rate: f64, smoothing: Smoothing) -> Self {
        assert!(
            sample_rate.is_finite() && sample_rate > 0.0,
            "invalid sample rate {sample_rate}"
        );
        let mut filter = Self {
            sample_rate,
            smoothing,
            spec,
            log_frequency: Ramp::at(0.0),
            gain_db: Glide::at(0.0, smoothing.path),
            target_db: Glide::at(0.0, smoothing.path),
            designed_db: 0.0,
            log_q: Glide::at(0.0, smoothing.path),
            cascade: Cascade::default(),
            state: [[[0.0; 2]; MAX_SECTIONS]; MAX_CHANNELS],
        };
        filter.jump(spec);
        filter
    }

    /// What the filter is, or is moving to.
    pub fn spec(&self) -> &FilterSpec {
        &self.spec
    }

    /// The sections in use at this moment.
    pub fn cascade(&self) -> &Cascade<R> {
        &self.cascade
    }

    /// Whether a value is still moving.
    pub fn is_moving(&self) -> bool {
        self.log_frequency.remaining() > 0 || self.gain_db.is_moving() || self.log_q.is_moving()
    }

    /// Forgets the signal, as if silence had always come in.
    pub fn reset(&mut self) {
        self.state = [[[0.0; 2]; MAX_SECTIONS]; MAX_CHANNELS];
    }

    /// Becomes `spec` at once, whatever its type, and forgets the signal.
    pub fn jump(&mut self, spec: FilterSpec) {
        self.spec = spec.sanitized();
        self.log_frequency = Ramp::at(self.spec.frequency_hz.log2());
        self.gain_db = Glide::at(self.spec.gain_db, self.smoothing.path);
        self.log_q = Glide::at(self.spec.q.log2(), self.smoothing.path);
        self.cascade = design(&self.spec, self.sample_rate);
        self.reset();
    }

    /// Moves the frequency, gain and Q to those of `spec`. Its type and slope must be the
    /// filter's own; [`Band`](crate::Band) handles the others.
    pub fn move_to(&mut self, spec: FilterSpec) {
        let spec = spec.sanitized();
        debug_assert!(!self.spec.layout_differs(&spec));
        self.spec = spec;
        let Smoothing {
            octave, gain, q, ..
        } = self.smoothing;
        self.log_frequency
            .go_at(spec.frequency_hz.log2(), 1.0 / (octave * self.sample_rate));
        self.gain_db.go(spec.gain_db, gain * self.sample_rate);
        self.log_q.go(spec.q.log2(), q * self.sample_rate);
    }

    /// Sets the gain at position 1 of a detector, in dB.
    pub(crate) fn set_target(&mut self, db: f64) {
        self.target_db
            .go(db, self.smoothing.gain * self.sample_rate);
    }

    /// The same at once.
    pub(crate) fn jump_target(&mut self, db: f64) {
        self.target_db = Glide::at(db, self.smoothing.path);
    }

    /// Filters one or two channels of equal length in place.
    ///
    /// # Panics
    /// If there are more than [`MAX_CHANNELS`] channels or their lengths differ.
    pub fn process(&mut self, channels: &mut [&mut [f64]]) {
        match channels {
            [] => {}
            [a] => self.run([a]),
            [a, b] => self.run([a, b]),
            _ => panic!("at most {MAX_CHANNELS} channels"),
        }
    }

    pub(crate) fn run<const C: usize>(&mut self, mut io: [&mut [f64]; C]) {
        let len = io[0].len();
        assert!(io.iter().all(|c| c.len() == len), "channel lengths differ");
        let mut start = 0;
        while start < len {
            let mut end = (start + CHUNK).min(len);
            let chunk = io.each_mut().map(|c| &mut c[start..end]);
            if self.is_moving() {
                end = start + self.run_moving(chunk);
            } else {
                self.run_still(chunk);
            }
            self.settle(io.each_mut().map(|c| &mut c[start..end]));
            start = end;
        }
    }

    /// Filters with a gain that is, for every sample, at the given position between the filter's
    /// own gain and its target.
    pub(crate) fn run_between<const C: usize>(
        &mut self,
        mut io: [&mut [f64]; C],
        positions: &[f64],
    ) {
        let len = io[0].len();
        for start in (0..len).step_by(CHUNK) {
            let end = (start + CHUNK).min(len);
            for n in start..end {
                let is_gliding = self.log_frequency.remaining() > 0 || self.log_q.is_moving();
                let (own, target) = (self.gain_db.next(), self.target_db.next());
                let gain_db = own + positions[n] * (target - own);
                let (log_frequency, log_q) = (self.log_frequency.next(), self.log_q.next());
                // a difference of -190 dB is not worth a design
                if is_gliding || (gain_db - self.designed_db).abs() > 1e-9 {
                    let is_there = self.log_frequency.remaining() == 0 && !self.log_q.is_moving();
                    let now = if is_there {
                        FilterSpec {
                            gain_db,
                            ..self.spec
                        }
                    } else {
                        FilterSpec {
                            frequency_hz: log_frequency.exp2(),
                            gain_db,
                            q: log_q.exp2(),
                            ..self.spec
                        }
                    };
                    self.cascade = design(&now, self.sample_rate);
                    self.designed_db = gain_db;
                }
                self.tick(&mut io, n);
            }
            self.settle(io.each_mut().map(|c| &mut c[start..end]));
        }
    }

    /// Makes sure that the next sample gets a filter for its gain, whoever designed the last.
    pub(crate) fn invalidate(&mut self) {
        self.designed_db = f64::INFINITY;
    }

    /// Designs the filter for rest, after its gain has followed a detector.
    pub(crate) fn redesign(&mut self) {
        if !self.is_moving() {
            self.cascade = design(&self.spec, self.sample_rate);
        }
    }

    /// One sample through all sections.
    fn tick<const C: usize>(&mut self, io: &mut [&mut [f64]; C], n: usize) {
        let first = self.cascade.is_first_order();
        for c in 0..C {
            let mut x = io[c][n];
            for (section, state) in self.cascade.sections().iter().zip(&mut self.state[c]) {
                x = if first {
                    section.tick_first(x, state)
                } else {
                    section.tick(x, state)
                };
            }
            io[c][n] = x;
        }
    }

    /// Section after section, so that the coefficients and states stay in registers.
    fn run_still<const C: usize>(&mut self, mut io: [&mut [f64]; C]) {
        let first = self.cascade.is_first_order();
        for (i, section) in self.cascade.sections().iter().enumerate() {
            let section = *section;
            let mut states: [[f64; 2]; C] = std::array::from_fn(|c| self.state[c][i]);
            let len = io[0].len();
            let io = io.each_mut().map(|c| &mut c[..len]);
            if first {
                for n in 0..len {
                    for c in 0..C {
                        io[c][n] = section.tick_first(io[c][n], &mut states[c]);
                    }
                }
            } else {
                for n in 0..len {
                    for c in 0..C {
                        io[c][n] = section.tick(io[c][n], &mut states[c]);
                    }
                }
            }
            for c in 0..C {
                self.state[c][i] = states[c];
            }
        }
    }

    /// Designs the filter anew for every sample. Coefficients are never interpolated: every
    /// set that runs is a designed, stable one. Stops when the values arrive, and returns how
    /// far it came.
    fn run_moving<const C: usize>(&mut self, mut io: [&mut [f64]; C]) -> usize {
        let len = io[0].len();
        for n in 0..len {
            let now = FilterSpec {
                frequency_hz: self.log_frequency.next().exp2(),
                gain_db: self.gain_db.next(),
                q: self.log_q.next().exp2(),
                ..self.spec
            };
            self.cascade = if self.is_moving() {
                design(&now, self.sample_rate)
            } else {
                // exactly the values asked for, not their logarithms' round trip
                design(&self.spec, self.sample_rate)
            };
            self.tick(&mut io, n);
            if !self.is_moving() {
                return n + 1;
            }
        }
        len
    }

    /// Clears states that have died out, and recovers from input that is not a number.
    fn settle<const C: usize>(&mut self, io: [&mut [f64]; C]) {
        let used = self.cascade.sections().len();
        let mut healthy = true;
        for state in self.state[..C].iter_mut().flat_map(|c| &mut c[..used]) {
            for s in state {
                // false for NaN too
                healthy &= s.abs() < ABSURD;
                if s.abs() < SILENCE {
                    *s = 0.0;
                }
            }
        }
        if !healthy {
            self.reset();
            for x in io.into_iter().flatten() {
                if x.is_nan() || x.abs() >= ABSURD {
                    *x = 0.0;
                }
            }
        }
    }
}
