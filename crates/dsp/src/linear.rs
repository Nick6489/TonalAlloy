// SPDX-License-Identifier: AGPL-3.0-only
//! Bands in linear phase: the same curve as otherwise, without turning any phase.
//!
//! The output is put together from short segments that fade into each other. Each one is the sound
//! around it, filtered by a symmetric kernel through a fast Fourier transform, with enough sound on
//! both sides that nothing wraps around. While the bands rest this is one exact filter. When they
//! change, the segments fade from the old curve to the new one, so nothing needs to be smoothed.
//!
//! The gain of a dynamic band is the same for a whole segment: what its detector wanted during that
//! time, weighted like the segment, but half a segment late. So a gain hardly moves before the sound
//! that moves it. And because a filter is chosen by when the sound comes out, and not by when it
//! goes in, what a kernel rings before a hit still comes from the curve before the hit.
//!
//! The curves have no phase, so the order of the bands does not matter except between left or right
//! and mid or side. All of them together are one real 2 by 2 matrix for each frequency.
//!
//! The work for a segment is cut into jobs, which are done at fixed samples until the next segment.
//! No block of the host has to do all of it, and the block size does not show in the sound.

use crate::delay::Delay;
use crate::equalizer::{BAND_COUNT, ChannelMode};
use crate::spots::Spots;
use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::f64::consts::PI;
use std::sync::Arc;
use tonal_alloy_design::{FilterSpec, design_factors};

/// A band as it is asked for.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Setting {
    pub(crate) spec: FilterSpec,
    pub(crate) mode: ChannelMode,
    /// The gain at position 1 of its detector, in dB, if it is dynamic.
    pub(crate) target_db: Option<f64>,
    /// Whether [`Spots`] has its curve.
    pub(crate) is_spectral: bool,
}

/// A band as it is heard. `None` changes nothing.
type Drawn = Option<(FilterSpec, ChannelMode)>;

/// A smaller movement of the gain, in dB, is not worth a new curve. It is an error of -99 dB.
const STILL_DB: f64 = 1e-4;

/// What a stage gives.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Role {
    /// The sound after all bands.
    All,
    /// The same with every dynamic band held at its own gain.
    Held,
    /// Only what one band changes, where it is among the others.
    Delta(usize, Part),
}

/// Which part of what a band changes.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Part {
    Whole,
    /// What its dynamics do.
    Moving,
    /// What it would do without them.
    Fixed,
}

/// How many pieces the time between two segments has for the jobs: one for the curve of each band,
/// one for a band without its dynamics, one to combine them, two for each of four kernels, one for each input and output channel. The
/// rest is reserve.
pub(crate) const SLOTS: usize = 40;
const FIXED: usize = BAND_COUNT;
const COMBINE: usize = FIXED + 1;
const KERNELS: usize = COMBINE + 1;
const INPUTS: usize = KERNELS + 8;
const OUTPUTS: usize = INPUTS + 2;

struct Stage {
    sample_rate: f64,
    role: Role,
    /// Half the length of a kernel. Curves have this many points and one more.
    half: usize,
    hop: usize,
    to_kernel: Arc<dyn ComplexToReal<f64>>,
    forward: Arc<dyn RealToComplex<f64>>,
    inverse: Arc<dyn ComplexToReal<f64>>,
    /// The squared sine of half of each frequency of a curve.
    sines: Vec<f64>,
    /// How a segment fades in and out.
    window: Vec<f64>,
    /// How a kernel ends, from its middle outwards.
    taper: Vec<f64>,
    asked: [Option<Setting>; BAND_COUNT],
    /// What was asked for when the jobs began.
    taken: [Drawn; BAND_COUNT],
    /// What `curves` contains.
    known: [Drawn; BAND_COUNT],
    curves: Vec<Vec<f64>>,
    /// Which bands get their curve from [`Spots`].
    spectral: [bool; BAND_COUNT],
    /// Which version of it `curves` contains.
    versions: [Option<u64>; BAND_COUNT],
    /// The same for the band of a delta, held at its own gain.
    fixed_taken: Drawn,
    fixed_known: Drawn,
    fixed: Vec<f64>,
    /// Where the detectors were, as far back as the segment being worked on and its lag, from
    /// `newest_position` on around the end.
    positions: Vec<Vec<f64>>,
    newest_position: usize,
    /// Where they were on average during the segment being worked on.
    position: [f64; BAND_COUNT],
    is_new: bool,
    /// The product of the curves in each channel mode.
    groups: [Vec<f64>; 5],
    /// From left to left, from right to left, from left to right, from right to right.
    matrix: [Vec<f64>; 4],
    /// The same as spectra of the kernels.
    gains: [Vec<f64>; 4],
    /// Whether both channels have the first of these, and nothing crosses over.
    is_single: bool,
    /// The newest input, enough for one segment of the output, from `newest` on around the end.
    recent: [Vec<f64>; 2],
    newest: usize,
    /// The same for the segment being worked on, in order.
    block: [Vec<f64>; 2],
    spectra: [Vec<Complex<f64>>; 2],
    /// The sum of the filtered segments, from `at` on around the end.
    sum: [Vec<f64>; 2],
    at: usize,
    /// Where the segment being worked on goes in `sum`.
    to: usize,
    /// Samples since the last segment.
    time: usize,
    slot: usize,
    /// Whether the segment being worked on is not for this stage.
    skips: bool,
    channels: usize,
    short: Vec<Complex<f64>>,
    long: Vec<Complex<f64>>,
    kernel: Vec<f64>,
    work: Vec<f64>,
    scratch: Vec<Complex<f64>>,
}

/// The length of a segment. Short ones let dynamic bands move fast, and cost more: one transform of
/// the whole kernel for each.
const fn segment_of(half: usize, sample_rate: f64) -> usize {
    let shortest = 512 * LinearPhase::rate_factor(sample_rate);
    let segment = if half / 8 > shortest {
        half / 8
    } else {
        shortest
    };
    if segment < half / 4 {
        segment
    } else {
        half / 4
    }
}

impl Stage {
    fn new(half: usize, sample_rate: f64) -> Self {
        let segment = segment_of(half, sample_rate);
        let hop = segment / 2;
        // With half a segment, a gain has moved by 5 % at most when the sound comes that moves it.
        // Without, it would be up to 60 %
        let lag = segment / 2;
        let len = 2 * half + segment;
        let mut planner = RealFftPlanner::new();
        let to_kernel = planner.plan_fft_inverse(2 * half);
        let forward = planner.plan_fft_forward(len);
        let inverse = planner.plan_fft_inverse(len);
        let scratch = to_kernel
            .get_scratch_len()
            .max(forward.get_scratch_len())
            .max(inverse.get_scratch_len());
        let zeros = |n: usize| vec![0.0; n];
        let bins = len / 2 + 1;
        Self {
            sample_rate,
            role: Role::All,
            half,
            hop,
            to_kernel,
            forward,
            inverse,
            sines: (0..=half)
                .map(|k| (0.5 * PI * k as f64 / half as f64).sin().powi(2))
                .collect(),
            window: (0..segment)
                .map(|i| (PI * i as f64 / segment as f64).sin().powi(2))
                .collect(),
            // Level for half of the way. Measured against four others at four lengths: bells and
            // cuts below 100 Hz come out closest with it, among those without a sharp end
            taper: (0..half)
                .map(|i| {
                    let past = (2.0 * i as f64 / half as f64 - 1.0).max(0.0);
                    (0.5 * PI * past).cos().powi(2)
                })
                .collect(),
            asked: [None; BAND_COUNT],
            taken: [None; BAND_COUNT],
            known: [None; BAND_COUNT],
            curves: (0..BAND_COUNT).map(|_| vec![1.0; half + 1]).collect(),
            spectral: [false; BAND_COUNT],
            versions: [None; BAND_COUNT],
            fixed_taken: None,
            fixed_known: None,
            fixed: vec![1.0; half + 1],
            positions: (0..BAND_COUNT)
                .map(|_| zeros(half + segment + lag))
                .collect(),
            newest_position: 0,
            position: [0.0; BAND_COUNT],
            is_new: true,
            groups: std::array::from_fn(|_| zeros(half + 1)),
            matrix: std::array::from_fn(|_| zeros(half + 1)),
            gains: std::array::from_fn(|_| zeros(bins)),
            is_single: true,
            recent: std::array::from_fn(|_| zeros(len)),
            newest: 0,
            block: std::array::from_fn(|_| zeros(len)),
            spectra: std::array::from_fn(|_| vec![Complex::default(); bins]),
            sum: std::array::from_fn(|_| zeros(segment + hop)),
            at: 0,
            to: 0,
            time: 0,
            slot: 0,
            skips: false,
            channels: 0,
            short: vec![Complex::default(); half + 1],
            long: vec![Complex::default(); bins],
            kernel: zeros(2 * half),
            work: zeros(len),
            scratch: vec![Complex::default(); scratch],
        }
    }

    /// Forgets the sound. The curves stay.
    fn reset(&mut self) {
        for x in self.recent.iter_mut().chain(&mut self.block) {
            x.fill(0.0);
        }
        self.sum.iter_mut().for_each(|x| x.fill(0.0));
        self.positions.iter_mut().for_each(|x| x.fill(0.0));
        self.position = [0.0; BAND_COUNT];
        // a kernel may have been half done
        self.is_new = true;
        (self.at, self.to, self.newest, self.time, self.slot) = (0, 0, 0, 0, 0);
        self.newest_position = 0;
        self.skips = false;
    }

    /// Goes on as `other`, which has the same size, without allocating.
    fn copy_from(&mut self, other: &Self) {
        let copy = |to: &mut [Vec<f64>], from: &[Vec<f64>]| {
            for (to, from) in to.iter_mut().zip(from) {
                to.copy_from_slice(from);
            }
        };
        copy(&mut self.curves, &other.curves);
        copy(&mut self.groups, &other.groups);
        copy(&mut self.matrix, &other.matrix);
        copy(&mut self.gains, &other.gains);
        copy(&mut self.recent, &other.recent);
        copy(&mut self.block, &other.block);
        copy(&mut self.sum, &other.sum);
        copy(&mut self.positions, &other.positions);
        self.position = other.position;
        self.newest_position = other.newest_position;
        for (to, from) in self.spectra.iter_mut().zip(&other.spectra) {
            to.copy_from_slice(from);
        }
        // between two jobs this may hold a kernel that is half done
        self.kernel.copy_from_slice(&other.kernel);
        (self.asked, self.taken, self.known) = (other.asked, other.taken, other.known);
        (self.spectral, self.versions) = (other.spectral, other.versions);
        (self.is_new, self.is_single) = (other.is_new, other.is_single);
        (self.role, self.channels) = (other.role, other.channels);
        (self.newest, self.at, self.to) = (other.newest, other.at, other.to);
        (self.time, self.slot) = (other.time, other.slot);
    }

    /// `positions` says where the detector of a band is at each of these samples.
    fn run<'p, const C: usize>(
        &mut self,
        io: &mut [&mut [f64]; C],
        positions: impl Fn(usize) -> Option<&'p [f64]>,
        spots: &Spots,
    ) {
        if self.channels != C {
            self.channels = C;
            self.reset();
        }
        let (n, size) = (io[0].len(), self.sum[0].len());
        let mut done = 0;
        while done < n {
            while self.slot < SLOTS && self.slot * self.hop / SLOTS <= self.time {
                self.work_on(self.slot, spots);
                self.slot += 1;
            }
            let next = if self.slot < SLOTS {
                self.slot * self.hop / SLOTS
            } else {
                self.hop
            };
            let count = (next - self.time)
                .min(n - done)
                .min(self.recent[0].len() - self.newest)
                .min(self.positions[0].len() - self.newest_position)
                .min(size - self.at);
            for (c, io) in io.iter_mut().enumerate() {
                let io = &mut io[done..done + count];
                let recent = &mut self.recent[c][self.newest..self.newest + count];
                let sum = &mut self.sum[c][self.at..self.at + count];
                for ((io, recent), sum) in io.iter_mut().zip(recent).zip(sum) {
                    // a transform would spread one bad sample over a whole segment
                    *recent = if io.abs() < crate::filter::ABSURD {
                        *io
                    } else {
                        0.0
                    };
                    *io = std::mem::take(sum);
                }
            }
            for (band, asked) in self.asked.iter().enumerate() {
                if asked.is_some_and(|a| a.target_db.is_some()) {
                    let at = self.newest_position;
                    let to = &mut self.positions[band][at..at + count];
                    match positions(band) {
                        Some(from) => to.copy_from_slice(&from[done..done + count]),
                        None => to.fill(0.0),
                    }
                }
            }
            done += count;
            self.time += count;
            self.newest = (self.newest + count) % self.recent[0].len();
            self.newest_position = (self.newest_position + count) % self.positions[0].len();
            self.at = (self.at + count) % size;
            if self.time == self.hop {
                self.take_segment();
            }
        }
    }

    fn take_segment(&mut self) {
        (self.time, self.slot) = (0, 0);
        self.to = (self.at + self.hop) % self.sum[0].len();
        for c in 0..self.channels {
            let (late, early) = self.recent[c].split_at(self.newest);
            let (start, end) = self.block[c].split_at_mut(early.len());
            start.copy_from_slice(early);
            end.copy_from_slice(late);
        }
        for (band, asked) in self.asked.iter().enumerate() {
            if asked.is_some_and(|a| a.target_db.is_some()) {
                let (late, early) = self.positions[band].split_at(self.newest_position);
                let weighted = early.iter().chain(late).zip(&self.window);
                // the weights of a segment add up to one hop
                self.position[band] = weighted.map(|(p, w)| p * w).sum::<f64>() / self.hop as f64;
            }
        }
    }

    /// Decides on the curves for the segment being worked on.
    fn take_settings(&mut self) {
        let at_rest = |asked: Setting| (asked.spec, asked.mode);
        for band in 0..BAND_COUNT {
            let asked = self.asked[band];
            let mut now = asked.map(at_rest);
            if let (Some((spec, mode)), Some(target)) = (&mut now, asked.and_then(|a| a.target_db))
                && self.role != Role::Held
            {
                spec.gain_db += self.position[band] * (target - spec.gain_db);
                if let Some((old, old_mode)) = self.known[band] {
                    let is_still = (old.gain_db - spec.gain_db).abs() < STILL_DB;
                    let gain_db = old.gain_db;
                    if is_still && *mode == old_mode && old == (FilterSpec { gain_db, ..*spec }) {
                        spec.gain_db = gain_db;
                    }
                }
            }
            self.taken[band] = now;
            self.spectral[band] = asked.is_some_and(|a| a.is_spectral) && self.role != Role::Held;
        }
        if let Role::Delta(band, _) = self.role {
            self.fixed_taken = self.asked[band].map(at_rest);
        }
    }

    fn work_on(&mut self, slot: usize, spots: &Spots) {
        if slot == 0 {
            self.skips = false;
            self.take_settings();
        }
        if slot < FIXED && self.spectral[slot] {
            let version = Some(spots.version(slot));
            if self.versions[slot] != version || self.known[slot] != self.taken[slot] {
                (self.versions[slot], self.known[slot]) = (version, self.taken[slot]);
                spots.draw(slot, &mut self.curves[slot]);
                self.is_new = true;
            }
        } else if slot < FIXED {
            if self.versions[slot].take().is_some() {
                // the curve is not the one that the settings say
                self.known[slot] = None;
                self.is_new = true;
            }
            let (known, curve) = (&mut self.known[slot], &mut self.curves[slot]);
            self.is_new |= draw(
                self.taken[slot],
                known,
                curve,
                &self.sines,
                self.sample_rate,
            );
        } else if slot == FIXED {
            if matches!(self.role, Role::Delta(..)) {
                let (known, curve) = (&mut self.fixed_known, &mut self.fixed);
                self.is_new |= draw(
                    self.fixed_taken,
                    known,
                    curve,
                    &self.sines,
                    self.sample_rate,
                );
            }
        } else if slot == COMBINE {
            if self.is_new {
                self.combine();
            }
        } else if slot < INPUTS {
            let (which, is_second) = ((slot - KERNELS) / 2, (slot - KERNELS) % 2 == 1);
            if self.is_new && (which == 0 || !self.is_single) {
                if is_second {
                    self.finish_kernel(which);
                } else {
                    self.begin_kernel(which);
                }
            }
            if slot + 1 == INPUTS {
                self.is_new = false;
            }
        } else if slot < OUTPUTS {
            let channel = slot - INPUTS;
            if channel < self.channels {
                self.analyze(channel);
            }
        } else if slot < OUTPUTS + self.channels && !self.skips {
            self.render(slot - OUTPUTS);
        }
    }

    /// All curves as one matrix.
    fn combine(&mut self) {
        let (known, is_mono) = (self.known, self.channels == 1);
        // the group a band belongs to and its number, which is the order they work in
        let place = |band: usize| {
            let (_, mode) = known[band]?;
            let mode = if is_mono { ChannelMode::Stereo } else { mode };
            Some((ChannelMode::ALL.iter().position(|m| *m == mode)?, band))
        };
        self.is_single = (0..BAND_COUNT).all(|b| place(b).is_none_or(|(group, _)| group == 0));
        self.groups.iter_mut().for_each(|g| g.fill(1.0));
        for band in 0..BAND_COUNT {
            let Some(at) = place(band) else { continue };
            // a delta is about what comes before its band
            let is_in = match self.role {
                Role::All | Role::Held => true,
                Role::Delta(of, _) => place(of).is_some_and(|of| at < of),
            };
            if is_in {
                for (g, x) in self.groups[at.0].iter_mut().zip(&self.curves[band]) {
                    *g *= x;
                }
            }
        }
        let [both, left, right, mid, side] = &self.groups;
        for k in 0..=self.half {
            let (m, s) = (0.5 * (mid[k] + side[k]), 0.5 * (mid[k] - side[k]));
            let (l, r) = (both[k] * left[k], both[k] * right[k]);
            let mut all = [m * l, s * r, s * l, m * r];
            if let Role::Delta(of, part) = self.role {
                let x = match part {
                    Part::Whole => self.curves[of][k] - 1.0,
                    Part::Moving => self.curves[of][k] - self.fixed[k],
                    Part::Fixed => self.fixed[k] - 1.0,
                };
                let [ll, rl, lr, rr] = all.map(|g| g * x);
                let half_sum = [0.5 * (ll + lr), 0.5 * (rl + rr)];
                let half_difference = [0.5 * (ll - lr), 0.5 * (rl - rr)];
                all = match place(of).map(|(group, _)| group) {
                    None => [0.0; 4],
                    Some(0) => [ll, rl, lr, rr],
                    Some(1) => [ll, rl, 0.0, 0.0],
                    Some(2) => [0.0, 0.0, lr, rr],
                    Some(3) => [half_sum[0], half_sum[1], half_sum[0], half_sum[1]],
                    Some(_) => {
                        let [a, b] = half_difference;
                        [a, b, -a, -b]
                    }
                };
            }
            for (to, x) in self.matrix.iter_mut().zip(all) {
                to[k] = x;
            }
        }
    }

    /// From a curve to its kernel.
    fn begin_kernel(&mut self, which: usize) {
        for (to, x) in self.short.iter_mut().zip(&self.matrix[which]) {
            *to = Complex::new(*x, 0.0);
        }
        let result = self.to_kernel.process_with_scratch(
            &mut self.short,
            &mut self.kernel,
            &mut self.scratch,
        );
        debug_assert!(result.is_ok());
    }

    /// From a kernel, with its ends faded, to the spectrum that a segment is multiplied with.
    fn finish_kernel(&mut self, which: usize) {
        let len = self.work.len();
        self.work.fill(0.0);
        // around the first sample, so that the spectrum is real
        for i in 0..self.half {
            let x = self.kernel[i] * self.taper[i];
            self.work[i] = x;
            self.work[(len - i) % len] = x;
        }
        let result =
            self.forward
                .process_with_scratch(&mut self.work, &mut self.long, &mut self.scratch);
        debug_assert!(result.is_ok());
        // what the transforms to the kernel and back to the sound multiply by
        let scale = 1.0 / (2 * self.half * len) as f64;
        for (to, x) in self.gains[which].iter_mut().zip(&self.long) {
            *to = x.re * scale;
        }
    }

    fn analyze(&mut self, channel: usize) {
        self.work.copy_from_slice(&self.block[channel]);
        let result = self.forward.process_with_scratch(
            &mut self.work,
            &mut self.spectra[channel],
            &mut self.scratch,
        );
        debug_assert!(result.is_ok());
    }

    fn render(&mut self, channel: usize) {
        if self.is_single {
            let spectrum = self.spectra[channel].iter().zip(&self.gains[0]);
            for (to, (x, g)) in self.long.iter_mut().zip(spectrum) {
                *to = x * g;
            }
        } else {
            let [left, right] = &self.spectra;
            let (from_left, from_right) = (&self.gains[2 * channel], &self.gains[2 * channel + 1]);
            for (k, to) in self.long.iter_mut().enumerate() {
                *to = left[k] * from_left[k] + right[k] * from_right[k];
            }
        }
        let result =
            self.inverse
                .process_with_scratch(&mut self.long, &mut self.work, &mut self.scratch);
        debug_assert!(result.is_ok());
        let (start, end) = self.sum[channel].split_at_mut(self.to);
        // the rest has wrapped around
        let segment = self.work[self.half..].iter().zip(&self.window);
        for (sum, (x, w)) in end.iter_mut().chain(start).zip(segment) {
            *sum += x * w;
        }
    }
}

/// Draws the curve of a band, if it has changed. Returns whether it has.
fn draw(
    wanted: Drawn,
    known: &mut Drawn,
    curve: &mut [f64],
    sines: &[f64],
    sample_rate: f64,
) -> bool {
    if wanted == *known {
        return false;
    }
    *known = wanted;
    curve.fill(1.0);
    if let Some((spec, _)) = wanted {
        for section in design_factors(&spec, sample_rate).sections() {
            for (power, sine) in curve.iter_mut().zip(sines) {
                *power *= section.power(*sine);
            }
        }
        curve.iter_mut().for_each(|x| *x = x.sqrt());
    }
    true
}

/// Everything that linear phase needs, for one length of its kernels. It takes some megabytes and
/// milliseconds to make, so that is nothing for an audio thread.
pub struct LinearPhase {
    latency: usize,
    main: Stage,
    /// The same once more, for a solo that needs another curve or another input.
    aside: Stage,
    aside_role: Option<Role>,
    pub(crate) spots: Spots,
    /// The input, as late as the output.
    pub(crate) dry: Delay,
    /// What is soloed before the bands in linear phase.
    pub(crate) solo: Delay,
}

impl LinearPhase {
    /// `half` is half the length of the kernels in samples, a power of two from 512. The longer
    /// they are, the lower the frequencies at which a curve can be steep.
    ///
    /// # Panics
    /// If `half` is something else.
    pub fn new(half: usize, sample_rate: f64) -> Self {
        assert!(half.is_power_of_two() && half >= 512, "{half} samples");
        let latency = Self::latency_of(half, sample_rate);
        let hop = segment_of(half, sample_rate) / 2;
        // 43 ms, which tells frequencies 23 Hz apart
        let size = 2048 * Self::rate_factor(sample_rate);
        Self {
            latency,
            main: Stage::new(half, sample_rate),
            aside: Stage::new(half, sample_rate),
            aside_role: None,
            spots: Spots::new(half, hop, size, sample_rate),
            dry: Delay::new(latency, latency, 1.0),
            solo: Delay::new(latency, latency, 1.0),
        }
    }

    /// The latency in samples: half a kernel, a segment, and the time to work on it.
    pub const fn latency_of(half: usize, sample_rate: f64) -> usize {
        let segment = segment_of(half, sample_rate);
        half + segment + segment / 2
    }

    /// How much longer everything has to be than at 48 kHz, to take about the same time.
    pub const fn rate_factor(sample_rate: f64) -> usize {
        match sample_rate {
            r if r < 70_000.0 => 1,
            r if r < 140_000.0 => 2,
            r if r < 280_000.0 => 4,
            _ => 8,
        }
    }

    /// The latency in samples.
    pub fn latency(&self) -> usize {
        self.latency
    }

    pub(crate) fn settle(&mut self) {
        self.main.reset();
        self.spots.reset();
        self.aside_role = None;
        self.dry.settle();
        self.solo.settle();
    }

    pub(crate) fn ask(&mut self, band: usize, setting: Option<Setting>) {
        let is_dynamic = |s: Option<Setting>| s.is_some_and(|s| s.target_db.is_some());
        for stage in [&mut self.main, &mut self.aside] {
            if is_dynamic(setting) && !is_dynamic(stage.asked[band]) {
                // where it was when it was last dynamic
                stage.positions[band].fill(0.0);
                stage.position[band] = 0.0;
            }
            stage.asked[band] = setting;
        }
    }

    /// Gets the second stage ready, before the first one runs.
    pub(crate) fn prepare_aside(&mut self, role: Option<Role>) {
        if self.aside_role == role {
            return;
        }
        self.aside_role = role;
        match role {
            // it goes on from the same past, so that the difference of the two starts at nothing
            Some(Role::Held) => {
                self.aside.copy_from(&self.main);
                self.aside.role = Role::Held;
            }
            // the same sound comes in, but what comes out is another one. It fades in with the next
            // segment that is made for it
            Some(role) => {
                self.aside.copy_from(&self.main);
                self.aside.role = role;
                self.aside.is_new = true;
                self.aside.sum.iter_mut().for_each(|x| x.fill(0.0));
                self.aside.skips = self.aside.slot > 0;
            }
            None => {}
        }
    }

    pub(crate) fn run_main<'p, const C: usize>(
        &mut self,
        io: &mut [&mut [f64]; C],
        positions: impl Fn(usize) -> Option<&'p [f64]>,
    ) {
        self.main.run(io, positions, &self.spots);
    }

    pub(crate) fn run_aside<'p, const C: usize>(
        &mut self,
        io: &mut [&mut [f64]; C],
        positions: impl Fn(usize) -> Option<&'p [f64]>,
    ) {
        self.aside.run(io, positions, &self.spots);
    }
}
