// SPDX-License-Identifier: AGPL-3.0-only
// The serial processing follows SerialIIR of ZL Equalizer 2 at abc6de9d
// (Copyright (C) 2026 zsliu98, AGPL-3.0).
//! One filter of fixed type and slope, with smoothed values.

use crate::smooth::{Glide, Ramp, Smoothing};
use tonal_alloy_design::{
    Cascade, FilterSpec, GainDesign, MAX_SECTIONS, PartialPass, Realization, db_to_gain,
    design_into, design_parallel,
};

/// The most channels a filter processes together.
pub const MAX_CHANNELS: usize = 2;

/// Work is cut into pieces this long, after each of which the states are looked at.
pub(crate) const CHUNK: usize = 64;

/// States below this (-600 dB) become zero, long before they slow the processor down as
/// denormals.
const SILENCE: f64 = 1e-30;

/// No audio is 300 dB over full scale. A state there is the trace of a broken input, and could
/// ring for minutes before it came back into range.
pub(crate) const ABSURD: f64 = 1e15;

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
    gain_design: Option<GainDesign>,
    log_q: Glide,
    strength: Glide,
    /// For a pass at less than its full strength.
    partial: Option<PartialPass>,
    cascade: Cascade<R>,
    /// Whether the output is only what the filter adds to its input.
    is_parallel: bool,
    /// The gain after the sections in parallel form, which do not depend on the filter's gain.
    added: f64,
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
            gain_design: None,
            log_q: Glide::at(0.0, smoothing.path),
            strength: Glide::at(1.0, smoothing.path),
            partial: None,
            cascade: Cascade::default(),
            is_parallel: false,
            added: 0.0,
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
        self.log_frequency.remaining() > 0
            || self.gain_db.is_moving()
            || self.log_q.is_moving()
            || self.strength.is_moving()
    }

    /// Forgets the signal, as if silence had always come in.
    pub fn reset(&mut self) {
        self.state = [[[0.0; 2]; MAX_SECTIONS]; MAX_CHANNELS];
    }

    /// Gives only what the filter adds to its input, or the whole output. It needs a
    /// [`jump`](Self::jump) afterwards, to a filter that has a parallel form.
    pub(crate) fn set_parallel(&mut self, is_parallel: bool) {
        self.is_parallel = is_parallel;
    }

    pub(crate) fn is_parallel(&self) -> bool {
        self.is_parallel
    }

    /// Takes the sections and the gain of `spec`.
    fn become_spec(&mut self, spec: &FilterSpec) {
        if self.is_parallel {
            self.added = db_to_gain(spec.gain_db) - 1.0;
            self.cascade = design_parallel(spec, self.sample_rate);
        } else if self.spec.is_partial() {
            let partial = self.partial.take().filter(|p| p.fits(spec));
            let partial = partial.unwrap_or_else(|| PartialPass::new(spec, self.sample_rate));
            partial.design_into(spec, &mut self.cascade);
            self.partial = Some(partial);
        } else {
            design_into(spec, self.sample_rate, &mut self.cascade);
        }
    }

    /// Becomes `spec` at once, whatever its type, and forgets the signal.
    pub fn jump(&mut self, spec: FilterSpec) {
        self.spec = spec.sanitized();
        self.gain_design = None;
        self.log_frequency = Ramp::at(self.spec.frequency_hz.log2());
        self.gain_db = Glide::at(self.spec.gain_db, self.smoothing.path);
        self.log_q = Glide::at(self.spec.q.log2(), self.smoothing.path);
        self.strength = Glide::at(self.spec.strength, self.smoothing.path);
        let spec = self.spec;
        self.become_spec(&spec);
        self.reset();
    }

    /// Moves the frequency, gain and Q to those of `spec`. Its type and slope must be the
    /// filter's own; [`Band`](crate::Band) handles the others.
    pub fn move_to(&mut self, spec: FilterSpec) {
        let spec = spec.sanitized();
        debug_assert!(!self.spec.layout_differs(&spec));
        if self.spec.frequency_hz != spec.frequency_hz || self.spec.q != spec.q {
            self.gain_design = None;
        }
        self.spec = spec;
        let Smoothing {
            octave, gain, q, ..
        } = self.smoothing;
        self.log_frequency
            .go_at(spec.frequency_hz.log2(), 1.0 / (octave * self.sample_rate));
        self.gain_db.go(spec.gain_db, gain * self.sample_rate);
        self.log_q.go(spec.q.log2(), q * self.sample_rate);
        self.strength.go(spec.strength, gain * self.sample_rate);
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
                if self.is_parallel && !is_gliding {
                    // the sections stay as they are
                    self.added = db_to_gain(gain_db) - 1.0;
                } else if is_gliding
                    // a difference of -190 dB is not worth a design
                    || (gain_db - self.designed_db).abs() > 1e-9
                {
                    let is_there = self.log_frequency.remaining() == 0 && !self.log_q.is_moving();
                    if !is_there {
                        self.become_spec(&FilterSpec {
                            frequency_hz: log_frequency.exp2(),
                            gain_db,
                            q: log_q.exp2(),
                            ..self.spec
                        });
                    } else if self.is_parallel {
                        self.become_spec(&FilterSpec {
                            gain_db,
                            ..self.spec
                        });
                    } else {
                        self.gain_design
                            .get_or_insert_with(|| GainDesign::new(&self.spec, self.sample_rate))
                            .design_into(gain_db, &mut self.cascade);
                    }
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
            let spec = self.spec;
            self.become_spec(&spec);
        }
    }

    /// One sample through all sections.
    fn tick<const C: usize>(&mut self, io: &mut [&mut [f64]; C], n: usize) {
        let (first, second) = self.cascade.sections().split_at(self.cascade.first_order());
        for c in 0..C {
            let mut x = io[c][n];
            let (a, b) = self.state[c].split_at_mut(first.len());
            for (section, state) in first.iter().zip(a) {
                x = section.tick_first(x, state);
            }
            for (section, state) in second.iter().zip(b) {
                x = section.tick(x, state);
            }
            io[c][n] = if self.is_parallel { x * self.added } else { x };
        }
    }

    /// Section after section, so that the coefficients and states stay in registers.
    fn run_still<const C: usize>(&mut self, mut io: [&mut [f64]; C]) {
        let first = self.cascade.first_order();
        for (i, section) in self.cascade.sections().iter().enumerate() {
            let section = *section;
            let mut states: [[f64; 2]; C] = std::array::from_fn(|c| self.state[c][i]);
            let len = io[0].len();
            let io = io.each_mut().map(|c| &mut c[..len]);
            if i < first {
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
        if self.is_parallel {
            io.into_iter().flatten().for_each(|x| *x *= self.added);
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
                strength: self.strength.next(),
                ..self.spec
            };
            // at the end exactly the values asked for, not their logarithms' round trip
            self.become_spec(&if self.is_moving() { now } else { self.spec });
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

#[cfg(test)]
mod tests {
    use super::*;
    use tonal_alloy_design::{DirectForm, FilterType, Slope, StateVariable, design};

    /// Compare the samples with a fresh design at every gain, including the first block
    /// after a jump or a glide. A stale shape can sound fine until gain moves again.
    fn check_gain<R: Realization>() {
        let fs = 48_000.0;
        let mut filter =
            ParametricFilter::<R>::new(FilterSpec::default(), fs, Smoothing::default());
        let positions = std::array::from_fn::<_, CHUNK, _>(|i| i as f64 / CHUNK as f64);
        for kind in FilterType::ALL.into_iter().filter(|k| k.has_gain()) {
            for slope in Slope::ALL {
                let mut spec = FilterSpec {
                    kind,
                    slope,
                    frequency_hz: 800.0,
                    q: 1.0,
                    gain_db: 6.0,
                    strength: 1.0,
                }
                .sanitized();
                filter.jump(spec);
                filter.jump_target(-12.0);
                filter.invalidate();
                for (frequency_hz, q) in [(800.0, 1.0), (400.0, 1.0), (400.0, 2.0)] {
                    spec.frequency_hz = frequency_hz;
                    spec.q = q;
                    filter.move_to(spec);
                    while filter.is_moving() {
                        filter.run_between([&mut [0.0; CHUNK]], &positions);
                    }
                    filter.reset();
                    let mut samples = [0.125; CHUNK];
                    filter.run_between([&mut samples], &positions);
                    let mut states = [[0.0; 2]; MAX_SECTIONS];
                    for (actual, position) in samples.into_iter().zip(positions) {
                        let gain_db = 6.0 + position * -18.0;
                        let fresh = design::<R>(&FilterSpec { gain_db, ..spec }, fs);
                        let mut expected = 0.125;
                        let sections = fresh.sections().iter().zip(&mut states);
                        for (i, (section, state)) in sections.enumerate() {
                            expected = if i < fresh.first_order() {
                                section.tick_first(expected, state)
                            } else {
                                section.tick(expected, state)
                            };
                        }
                        assert_eq!(
                            actual.to_bits(),
                            expected.to_bits(),
                            "{spec:?} at {gain_db}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn changing_gain_matches_a_fresh_design_bit_for_bit() {
        check_gain::<DirectForm>();
        check_gain::<StateVariable>();
    }
}
