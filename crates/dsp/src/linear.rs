// SPDX-License-Identifier: AGPL-3.0-only
//! Static bands in linear phase: the same curve as otherwise, without turning any phase.
//!
//! The input is cut into overlapping segments that fade into each other. Each one is filtered by a
//! symmetric kernel through a fast Fourier transform, long enough that nothing wraps around, and
//! the results are added up. While the bands rest this is one exact filter. When they change, the
//! segments fade from the old curve to the new one, so nothing needs to be smoothed.
//!
//! The curves have no phase, so the order of the bands does not matter except between left or right
//! and mid or side. All of them together are one real 2 by 2 matrix for each frequency.
//!
//! The work for a segment is cut into jobs, which are done at fixed samples until the next segment.
//! No block of the host has to do all of it, and the block size does not show in the sound.

use crate::delay::Delay;
use crate::equalizer::{BAND_COUNT, ChannelMode};
use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::f64::consts::PI;
use std::sync::Arc;
use tonal_alloy_design::{FilterSpec, design_factors};

/// A band as it is heard. `None` changes nothing.
pub(crate) type Setting = Option<(FilterSpec, ChannelMode)>;

/// What a stage gives.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Role {
    /// The sound after all bands.
    All,
    /// Only what one band changes, where it is among the others.
    Delta(usize),
}

/// How many pieces the time between two segments has for the jobs: one for the curve of each band,
/// one to combine them, two for each of four kernels, one for each input and output channel. The
/// rest is reserve.
const SLOTS: usize = 40;
const COMBINE: usize = BAND_COUNT;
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
    asked: [Setting; BAND_COUNT],
    /// What was asked for when the jobs began.
    taken: [Setting; BAND_COUNT],
    /// What `curves` contains.
    known: [Setting; BAND_COUNT],
    curves: Vec<Vec<f64>>,
    is_new: bool,
    /// The product of the curves in each channel mode.
    groups: [Vec<f64>; 5],
    /// From left to left, from right to left, from left to right, from right to right.
    matrix: [Vec<f64>; 4],
    /// The same as spectra of the kernels.
    gains: [Vec<f64>; 4],
    /// Whether both channels have the first of these, and nothing crosses over.
    is_single: bool,
    /// The newest segment of the input, from `newest` on around the end.
    recent: [Vec<f64>; 2],
    newest: usize,
    /// The segment being worked on, with its fades.
    segment: [Vec<f64>; 2],
    spectra: [Vec<Complex<f64>>; 2],
    /// The sum of the filtered segments, from `at` on around the end.
    sum: [Vec<f64>; 2],
    at: usize,
    /// Where the segment being worked on goes in `sum`.
    to: usize,
    /// Samples since the last segment.
    time: usize,
    slot: usize,
    channels: usize,
    short: Vec<Complex<f64>>,
    long: Vec<Complex<f64>>,
    kernel: Vec<f64>,
    work: Vec<f64>,
    scratch: Vec<Complex<f64>>,
}

const fn segment_of(half: usize) -> usize {
    half / 4
}

impl Stage {
    fn new(half: usize, sample_rate: f64) -> Self {
        let segment = segment_of(half);
        let hop = segment / 2;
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
            is_new: true,
            groups: std::array::from_fn(|_| zeros(half + 1)),
            matrix: std::array::from_fn(|_| zeros(half + 1)),
            gains: std::array::from_fn(|_| zeros(bins)),
            is_single: true,
            recent: std::array::from_fn(|_| zeros(segment)),
            newest: 0,
            segment: std::array::from_fn(|_| zeros(segment)),
            spectra: std::array::from_fn(|_| vec![Complex::default(); bins]),
            sum: std::array::from_fn(|_| zeros(len + hop)),
            at: 0,
            to: 0,
            time: 0,
            slot: 0,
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
        for x in self.recent.iter_mut().chain(&mut self.segment) {
            x.fill(0.0);
        }
        self.sum.iter_mut().for_each(|x| x.fill(0.0));
        // a kernel may have been half done
        self.is_new = true;
        (self.at, self.to, self.newest, self.time, self.slot) = (0, 0, 0, 0, 0);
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
        copy(&mut self.segment, &other.segment);
        copy(&mut self.sum, &other.sum);
        for (to, from) in self.spectra.iter_mut().zip(&other.spectra) {
            to.copy_from_slice(from);
        }
        // between two jobs this may hold a kernel that is half done
        self.kernel.copy_from_slice(&other.kernel);
        (self.asked, self.taken, self.known) = (other.asked, other.taken, other.known);
        (self.is_new, self.is_single) = (other.is_new, other.is_single);
        (self.role, self.channels) = (other.role, other.channels);
        (self.newest, self.at, self.to) = (other.newest, other.at, other.to);
        (self.time, self.slot) = (other.time, other.slot);
    }

    fn run<const C: usize>(&mut self, io: &mut [&mut [f64]; C]) {
        if self.channels != C {
            self.channels = C;
            self.reset();
        }
        let (n, size) = (io[0].len(), self.sum[0].len());
        let mut done = 0;
        while done < n {
            while self.slot < SLOTS && self.slot * self.hop / SLOTS <= self.time {
                self.work_on(self.slot);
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
            done += count;
            self.time += count;
            self.newest = (self.newest + count) % self.recent[0].len();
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
            let sound = early.iter().chain(late);
            for ((to, x), w) in self.segment[c].iter_mut().zip(sound).zip(&self.window) {
                *to = x * w;
            }
        }
    }

    fn work_on(&mut self, slot: usize) {
        if slot == 0 {
            self.taken = self.asked;
        }
        if slot < COMBINE {
            self.draw(slot);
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
        } else if slot < OUTPUTS + self.channels {
            self.render(slot - OUTPUTS);
        }
    }

    /// The curve of a band, if it has changed.
    fn draw(&mut self, band: usize) {
        let wanted = self.taken[band];
        if wanted == self.known[band] {
            return;
        }
        self.known[band] = wanted;
        self.is_new = true;
        let curve = &mut self.curves[band];
        curve.fill(1.0);
        let Some((spec, _)) = wanted else { return };
        for section in design_factors(&spec, self.sample_rate).sections() {
            for (power, sine) in curve.iter_mut().zip(&self.sines) {
                *power *= section.power(*sine);
            }
        }
        curve.iter_mut().for_each(|x| *x = x.sqrt());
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
                Role::All => true,
                Role::Delta(of) => place(of).is_some_and(|of| at < of),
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
            if let Role::Delta(of) = self.role {
                let x = self.curves[of][k] - 1.0;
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
        self.work.fill(0.0);
        let segment = &self.segment[channel];
        // half a kernel further, for what comes before the segment
        self.work[self.half..self.half + segment.len()].copy_from_slice(segment);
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
        for (sum, x) in end.iter_mut().chain(start).zip(&self.work) {
            *sum += x;
        }
    }
}

/// Everything that linear phase needs, for one length of its kernels. It takes some megabytes and
/// milliseconds to make, so that is nothing for an audio thread.
pub struct LinearPhase {
    half: usize,
    main: Stage,
    /// The same once more, for a solo that needs another curve or another input.
    aside: Stage,
    aside_role: Option<Role>,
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
        let latency = Self::latency_of(half);
        Self {
            half,
            main: Stage::new(half, sample_rate),
            aside: Stage::new(half, sample_rate),
            aside_role: None,
            dry: Delay::new(latency, latency, 1.0),
            solo: Delay::new(latency, latency, 1.0),
        }
    }

    /// The latency in samples: half a kernel, a segment, and the time to work on it.
    pub const fn latency_of(half: usize) -> usize {
        half + segment_of(half) + segment_of(half) / 2
    }

    /// The latency in samples.
    pub fn latency(&self) -> usize {
        Self::latency_of(self.half)
    }

    pub(crate) fn settle(&mut self) {
        self.main.reset();
        self.aside_role = None;
        self.dry.settle();
        self.solo.settle();
    }

    pub(crate) fn ask(&mut self, band: usize, setting: Setting) {
        self.main.asked[band] = setting;
        self.aside.asked[band] = setting;
    }

    /// Gets the second stage ready, before the first one runs.
    pub(crate) fn prepare_aside(&mut self, role: Option<Role>) {
        if self.aside_role == role {
            return;
        }
        self.aside_role = role;
        match role {
            // it goes on from the same past, so that the difference of the two starts at nothing
            Some(Role::All) => self.aside.copy_from(&self.main),
            Some(role) => {
                self.aside.role = role;
                self.aside.reset();
            }
            None => {}
        }
    }

    pub(crate) fn run_main<const C: usize>(&mut self, io: &mut [&mut [f64]; C]) {
        self.main.run(io);
    }

    pub(crate) fn run_aside<const C: usize>(&mut self, io: &mut [&mut [f64]; C]) {
        self.aside.run(io);
    }
}
