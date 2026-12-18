// SPDX-License-Identifier: AGPL-3.0-only
//! Parameter ramps. They advance per sample, so a block boundary never shows in them.

/// How values move. Times are in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Smoothing {
    /// Time to cross one octave of frequency. The rate is constant, so a longer way takes
    /// longer and the filter never sweeps faster than this.
    pub octave: f64,
    /// Time of a gain change, in decibels.
    pub gain: f64,
    /// Time of a Q change, in log Q.
    pub q: f64,
    /// Time of a crossfade: type, slope, bypass.
    pub fade: f64,
    /// The path gain and Q take.
    pub path: Path,
}

/// The path of a gain or Q change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    /// A straight line that ends after the given time. Its two corners are audible as a faint
    /// click, whose level falls by only 6 dB each time the line gets twice as long.
    Linear,
    /// A curve without corners, 99 % of the way there after the given time. It never leaves
    /// the range of the values it was sent to, however often the target changes on the way.
    Rounded,
}

impl Smoothing {
    /// What ZL Equalizer 2 does. It does not crossfade; `fade` is ours.
    pub const REFERENCE: Self = Self {
        octave: 0.010,
        gain: 0.001,
        q: 0.001,
        fade: 0.010,
        path: Path::Linear,
    };
}

impl Default for Smoothing {
    /// Chosen by measurement: `examples/transitions.rs`.
    fn default() -> Self {
        Self {
            gain: 0.010,
            q: 0.020,
            path: Path::Rounded,
            ..Self::REFERENCE
        }
    }
}

/// A gain or Q on its way.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Glide {
    Linear(Ramp),
    /// Two one-pole smoothers in series.
    Rounded {
        target: f64,
        first: f64,
        second: f64,
        rate: f64,
    },
}

impl Glide {
    /// Where the rounded path ends, in dB or octaves of Q: a last step of 1e-5 in amplitude.
    const CLOSE: f64 = 1e-4;

    pub(crate) fn at(value: f64, path: Path) -> Self {
        match path {
            Path::Linear => Self::Linear(Ramp::at(value)),
            Path::Rounded => Self::Rounded {
                target: value,
                first: value,
                second: value,
                rate: 1.0,
            },
        }
    }

    pub(crate) fn go(&mut self, to: f64, samples: f64) {
        match self {
            Self::Linear(ramp) => ramp.go_over(to, samples),
            Self::Rounded { target, rate, .. } => {
                *target = to;
                // (1 + t) exp(-t) = 0.01 at t = 6.64
                *rate = 1.0 - (-6.64 / samples).exp();
            }
        }
    }

    pub(crate) fn target(&self) -> f64 {
        match self {
            Self::Linear(ramp) => ramp.target(),
            Self::Rounded { target, .. } => *target,
        }
    }

    pub(crate) fn is_moving(&self) -> bool {
        match self {
            Self::Linear(ramp) => ramp.remaining() > 0,
            Self::Rounded { target, second, .. } => target != second,
        }
    }

    pub(crate) fn next(&mut self) -> f64 {
        match self {
            Self::Linear(ramp) => ramp.next(),
            Self::Rounded {
                target,
                first,
                second,
                rate,
            } => {
                *first += *rate * (*target - *first);
                *second += *rate * (*first - *second);
                if (*target - *first).abs().max((*target - *second).abs()) < Self::CLOSE {
                    *first = *target;
                    *second = *target;
                }
                *second
            }
        }
    }
}

/// A value moving to its target in equal steps. It lands on the target exactly.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ramp {
    current: f64,
    target: f64,
    step: f64,
    remaining: usize,
}

impl Ramp {
    pub(crate) const fn at(value: f64) -> Self {
        Self {
            current: value,
            target: value,
            step: 0.0,
            remaining: 0,
        }
    }

    pub(crate) fn target(&self) -> f64 {
        self.target
    }

    /// Samples until the target; 0 at rest.
    pub(crate) fn remaining(&self) -> usize {
        self.remaining
    }

    /// Moves to `target` over `samples`. The target it already has changes nothing: a host
    /// that repeats a value every block must not stretch the ramp.
    pub(crate) fn go_over(&mut self, target: f64, samples: f64) {
        if target == self.target {
            return;
        }
        let count = samples.ceil().max(1.0);
        self.target = target;
        self.step = (target - self.current) / count;
        self.remaining = count as usize;
    }

    /// Moves to `target` by at most `rate` per sample.
    pub(crate) fn go_at(&mut self, target: f64, rate: f64) {
        self.go_over(target, (target - self.current).abs() / rate);
        // full steps, with the short one last
        self.step = rate.copysign(target - self.current);
    }

    pub(crate) fn next(&mut self) -> f64 {
        match self.remaining {
            0 => {}
            1 => {
                self.current = self.target;
                self.remaining = 0;
            }
            _ => {
                self.current += self.step;
                self.remaining -= 1;
            }
        }
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ramp_lands_on_its_target_in_time() {
        let mut ramp = Ramp::at(0.1);
        ramp.go_over(0.7, 48.0);
        let values: Vec<f64> = (0..48).map(|_| ramp.next()).collect();
        assert!(values.is_sorted());
        assert_eq!(values[47], 0.7);
        assert_eq!(ramp.remaining(), 0);
    }

    #[test]
    fn repeating_the_target_does_not_restart_the_ramp() {
        let mut ramp = Ramp::at(0.0);
        for _ in 0..4 {
            ramp.go_over(1.0, 48.0);
            (0..12).for_each(|_| _ = ramp.next());
        }
        assert_eq!(ramp.next(), 1.0);
    }

    #[test]
    fn a_constant_rate_never_exceeds_its_rate_or_overshoots() {
        let mut ramp = Ramp::at(3.0);
        ramp.go_at(-0.35, 0.1);
        let mut last = 3.0;
        while ramp.remaining() > 0 {
            let x = ramp.next();
            assert!(x <= last && last - x <= 0.1 + 1e-12 && x >= -0.35);
            last = x;
        }
        assert_eq!(last, -0.35);
    }
    #[test]
    fn a_rounded_path_stays_in_range_and_arrives() {
        let mut glide = Glide::at(0.0, Path::Rounded);
        let targets = [30.0, -30.0, 30.0, 29.0, 12.0];
        for target in targets {
            glide.go(target, 480.0);
            for _ in 0..200 {
                assert!(glide.next().abs() <= 30.0);
            }
        }
        for _ in 0..1200 {
            glide.next();
        }
        assert!(!glide.is_moving());
        assert_eq!(glide.next(), 12.0);
    }
}
