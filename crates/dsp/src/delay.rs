// SPDX-License-Identifier: AGPL-3.0-only
//! A delay of whole samples that can change without a click.

use crate::MAX_CHANNELS;
use crate::band::fade_curve;
use crate::smooth::Ramp;

/// Holds sound back. Memory is allocated when it is created and never again.
pub(crate) struct Delay {
    past: [Vec<f64>; MAX_CHANNELS],
    at: usize,
    current: usize,
    /// Where it goes. During a crossfade, a newer wish waits for its end.
    next: usize,
    wanted: usize,
    /// 0 to 1 while `next` takes over, at rest at 0 otherwise.
    takeover: Ramp,
    fade_samples: f64,
}

impl Delay {
    /// A delay of `samples`, which can later be up to `most`.
    pub(crate) fn new(samples: usize, most: usize, fade_samples: f64) -> Self {
        let samples = samples.min(most);
        Self {
            past: std::array::from_fn(|_| vec![0.0; most + 1]),
            at: 0,
            current: samples,
            next: samples,
            wanted: samples,
            takeover: Ramp::at(0.0),
            fade_samples,
        }
    }

    /// What it is, or is going to be.
    pub(crate) fn samples(&self) -> usize {
        self.wanted
    }

    pub(crate) fn go(&mut self, samples: usize) {
        self.wanted = samples.min(self.past[0].len() - 1);
    }

    /// Arrives at once, and forgets the sound.
    pub(crate) fn settle(&mut self) {
        self.past.iter_mut().for_each(|p| p.fill(0.0));
        (self.current, self.next) = (self.wanted, self.wanted);
        self.takeover = Ramp::at(0.0);
    }

    pub(crate) fn run<const C: usize>(&mut self, io: &mut [&mut [f64]; C]) {
        let len = self.past[0].len();
        for i in 0..io[0].len() {
            if self.takeover.remaining() == 0 && self.wanted != self.current {
                self.next = self.wanted;
                self.takeover = Ramp::at(0.0);
                self.takeover.go_over(1.0, self.fade_samples);
            }
            let is_moving = self.takeover.remaining() > 0;
            let k = if is_moving {
                fade_curve(self.takeover.next())
            } else {
                0.0
            };
            let back = |by: usize| {
                if self.at >= by {
                    self.at - by
                } else {
                    self.at + len - by
                }
            };
            let (old, new) = (back(self.current), back(self.next));
            for (io, past) in io.iter_mut().zip(&mut self.past) {
                // also without a delay, so that a later one has a past
                past[self.at] = io[i];
                io[i] = if is_moving {
                    past[old] + k * (past[new] - past[old])
                } else {
                    past[old]
                };
            }
            if is_moving && self.takeover.remaining() == 0 {
                self.current = self.next;
            }
            self.at = if self.at + 1 == len { 0 } else { self.at + 1 };
        }
    }
}
