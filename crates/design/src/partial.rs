// SPDX-License-Identifier: AGPL-3.0-only
// Port of source/dsp/filter/scaled_pass/{coeff,design}.hpp of ZL Equalizer 2 at abc6de9d,
// Copyright (C) 2026 zsliu98, AGPL-3.0. The sections are arranged in another way.
//! Low and high passes at a part of their strength: the same curve with every dB multiplied. A
//! resonance from a Q above 0.7071 stays as it is, as in the reference.
//!
//! No filter of finite order has such a curve, since 6 dB per octave are the smallest step of a
//! slope. Below its corner, each zero is therefore moved to where one of a row of poles is, two
//! octaves apart from each other, and the row goes on beyond the range that can be heard. What is
//! left at the corner of a steep filter is the resonance of its sections, which bells take down.

use crate::cascade::{Cascade, MAX_SECTIONS, for_each_q};
use crate::map::{Factor, Factors, Map, Profile, Shape};
use crate::realize::Realization;
use crate::spec::{FilterSpec, FilterType, Slope, db_to_gain};
use std::f64::consts::{LN_2, LN_10, PI};

/// The distance of the poles, as a natural logarithm: two octaves.
const STEP: f64 = 2.0 * LN_2;
pub(crate) const MAX_TAIL: usize = 16;
const MAX_ORDER: usize = 16;

/// What the sections of one kind, slope and sample rate have in common at every strength.
#[derive(Clone, Copy, Debug)]
pub struct PartialPass {
    kind: FilterType,
    slope: Slope,
    sample_rate: f64,
    /// How many poles there are beside those of the filter itself.
    tail: usize,
}

/// `d (1 + z⁻¹) + r (1 - z⁻¹)`.
#[derive(Clone, Copy)]
struct Half {
    d: f64,
    r: f64,
}

impl Half {
    /// A zero or pole at the corner times `root`, or over it.
    fn at(map: Map, is_high: bool, root: f64) -> Self {
        let square = root * root;
        if is_high {
            let r = (map.r + map.s * square).sqrt();
            Self { d: root, r }
        } else {
            let r = (map.s + map.r * square).sqrt();
            Self { d: 1.0, r }
        }
    }

    fn times(self, other: Self) -> Factor {
        Factor::new(
            self.d * other.d,
            self.r * other.r,
            self.d * other.r + self.r * other.d,
        )
    }
}

impl PartialPass {
    /// For a [sanitized](FilterSpec::sanitized) low or high pass.
    pub fn new(spec: &FilterSpec, sample_rate: f64) -> Self {
        let profile = Profile::of(spec.kind);
        Self {
            kind: spec.kind,
            slope: spec.slope,
            sample_rate,
            tail: profile
                .tail(sample_rate, spec.slope.order(), STEP / LN_2)
                .clamp(1, MAX_TAIL),
        }
    }

    /// Whether it is the one for this filter.
    pub fn fits(&self, spec: &FilterSpec) -> bool {
        self.kind == spec.kind && self.slope == spec.slope
    }

    /// The sections at the frequency, Q and strength of `spec`, in the place of another filter.
    pub fn design_into<R: Realization>(&self, spec: &FilterSpec, out: &mut Cascade<R>) {
        out.take(&self.factors(spec), R::realize);
    }

    pub(crate) fn factors(&self, spec: &FilterSpec) -> Cascade<Factors> {
        let order = self.slope.order();
        let is_high = self.kind == FilterType::HighPass;
        let x = spec.frequency_hz / self.sample_rate;
        let map = Map::partial(x, &Profile::of(self.kind), order, spec.strength);
        let missing = 1.0 - spec.strength;
        let zeros = self.zeros(missing);
        let zero = |k: usize| Half::at(map, is_high, zeros[k]);
        let pole = |k: usize| Half::at(map, is_high, (-STEP * (k as f64 + 0.5)).exp());

        let mut out = Cascade::default();
        // the lowest of these poles are so close to DC that two of them in one section would be too
        // close to each other for the digits of a coefficient
        let mut first = |zero: Half, pole: Half| {
            out.push_first(Factors::First {
                gain: 1.0 / pole.d,
                zero_dc: zero.d,
                zero: zero.r,
                pole: pole.r / pole.d,
            });
        };
        (0..self.tail).for_each(|k| first(zero(order + k), pole(k)));
        if order == 1 {
            let r = (map.r + map.s).sqrt();
            first(zero(0), Half { d: 1.0, r });
            return out;
        }

        let Map { r, s } = map;
        let bell = |gain_db: f64, q: f64| {
            let shape = Shape {
                r,
                s,
                l: r,
                n: r * s,
            }
            .over_q(q);
            crate::cascade::bell_factors(shape, db_to_gain(gain_db))
        };
        for i in 0..order / 2 {
            // the resonance of this section of a Butterworth filter, as a natural logarithm
            let theta = PI * (2 * i + 1) as f64 / (2 * order) as f64;
            let peak = -theta.cos().ln();
            if peak <= LN_2 {
                let gain = -20.0 * peak / LN_10 * missing;
                out.push(bell(gain, 0.5 * (0.5 * peak).exp()));
                continue;
            }
            // a sharp one takes several bells
            let panels = (peak / LN_2 / 2.5).ceil();
            let width = peak / panels;
            let gain = -10.0 * width / LN_10 * missing;
            let spread = width / (4.0 * 3f64.sqrt()) * (4.0 - missing * missing).sqrt();
            for j in 0..panels as usize {
                let q = 0.5 * (width * (0.5 + j as f64)).exp();
                out.push(bell(gain, q / spread.exp()));
                out.push(bell(gain, q * spread.exp()));
            }
        }
        let mut i = 0;
        for_each_q(order, spec.q, |q| {
            let shape = Shape {
                r,
                s,
                l: r,
                n: r * s,
            }
            .over_q(q);
            out.push(Factors::Second {
                gain: 1.0,
                numerator: zero(2 * i).times(zero(2 * i + 1)),
                denominator: Factor::damped(s - r, shape.l, shape.n),
            });
            i += 1;
        });
        debug_assert!(out.sections().len() <= MAX_SECTIONS);
        out
    }

    /// Where the zeros are: first those of the filter itself, then those of the row.
    fn zeros(&self, missing: f64) -> [f64; MAX_ORDER + MAX_TAIL] {
        let order = self.slope.order();
        let shift = order as f64 * missing;
        let tail = self.tail as f64;
        std::array::from_fn(|k| {
            let t = k as f64 + 1.0 - shift;
            if t <= 0.0 {
                1.0
            } else if t < 1.0 {
                (-0.5 * STEP * t * t).exp()
            } else if t <= tail {
                (-STEP * (t - 0.5)).exp()
            } else if t < tail + 1.0 {
                // on its way to the end of the row, where it does nothing
                let s = tail + 1.0 - t;
                let bend = (5.0 - 2.0 * STEP) + (2.0 * STEP - 4.0) * s;
                (-STEP * (tail - 0.5)).exp() * s * s * bend.sqrt()
            } else {
                0.0
            }
        })
    }
}
