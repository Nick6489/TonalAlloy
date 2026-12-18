// SPDX-License-Identifier: AGPL-3.0-only
// The coefficient forms and recurrences follow SectionDesign<svf>::first/second and
// IIRProcessor of ZL Equalizer 2 at abc6de9d (Copyright (C) 2026 zsliu98, AGPL-3.0).
//! The same transfer function in the coordinates of each filter structure.

use crate::map::Factors;
use crate::response::{Complex, Response};

/// A filter structure: how a section is stored and how it advances by one sample.
pub trait Realization: Copy + Default + Response {
    /// Expresses a section in this structure.
    fn realize(section: Factors) -> Self;
    /// One sample through a second-order section.
    fn tick(&self, input: f64, state: &mut [f64; 2]) -> f64;
    /// One sample through a first-order section, which uses the first state only.
    fn tick_first(&self, input: f64, state: &mut [f64; 2]) -> f64;
}

/// Transposed direct form II: `[a1, a2, b0, b1, b2]`. The cheapest structure. Its states hold
/// past signal scaled by past coefficients, so fast modulation leaves transients.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DirectForm(pub [f64; 5]);

impl Realization for DirectForm {
    #[inline]
    fn realize(section: Factors) -> Self {
        Self(match section {
            Factors::First {
                gain,
                zero_dc,
                zero,
                pole,
            } => {
                let inv = 1.0 / (1.0 + pole);
                let scale = gain * inv;
                [
                    (1.0 - pole) * inv,
                    0.0,
                    (zero_dc + zero) * scale,
                    (zero_dc - zero) * scale,
                    0.0,
                ]
            }
            Factors::Second {
                gain,
                numerator: n,
                denominator: d,
            } => {
                let inv = 1.0 / d.leading();
                let scale = gain * inv;
                [
                    2.0 * (d.dc - d.nyquist) * inv,
                    (d.dc + d.nyquist - d.middle) * inv,
                    n.leading() * scale,
                    2.0 * (n.dc - n.nyquist) * scale,
                    (n.dc + n.nyquist - n.middle) * scale,
                ]
            }
        })
    }

    #[inline(always)]
    fn tick(&self, input: f64, s: &mut [f64; 2]) -> f64 {
        let [a1, a2, b0, b1, b2] = self.0;
        let output = input * b0 + s[0];
        s[0] = input * b1 - output * a1 + s[1];
        s[1] = input * b2 - output * a2;
        output
    }

    #[inline(always)]
    fn tick_first(&self, input: f64, s: &mut [f64; 2]) -> f64 {
        let [a1, _, b0, b1, _] = self.0;
        let output = input * b0 + s[0];
        s[0] = input * b1 - output * a1;
        output
    }
}

impl Response for DirectForm {
    fn response(&self, w: f64) -> Complex {
        let [a1, a2, b0, b1, b2] = self.0;
        let z = Complex::from_angle(-w);
        let z2 = z * z;
        (Complex::real(b0) + z * b1 + z2 * b2) / (Complex::real(1.0) + z * a1 + z2 * a2)
    }
}

/// The state variable form ZL Equalizer 2 derives from Y. Ivantsov, *On the State Space of a
/// Linear Digital Filter* (2025). Its states follow the input rather than the coefficients,
/// so they keep their meaning when the coefficients move.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StateVariable(pub [f64; 5]);

impl Realization for StateVariable {
    #[inline]
    fn realize(section: Factors) -> Self {
        Self(match section {
            Factors::First {
                gain,
                zero_dc,
                zero,
                pole,
            } => [
                0.5 * gain * (zero_dc + zero),
                0.0,
                2.0 / (1.0 + pole),
                gain * zero_dc,
                0.0,
            ],
            Factors::Second {
                gain,
                numerator: n,
                denominator: d,
            } => {
                let root = d.nyquist.sqrt();
                [
                    0.5 * gain * n.leading(),
                    2.0 / d.leading(),
                    root,
                    gain * n.nyquist / root,
                    gain * n.dc,
                ]
            }
        })
    }

    #[inline(always)]
    fn tick(&self, input: f64, s: &mut [f64; 2]) -> f64 {
        let [c0, c1, c2, c3, c4] = self.0;
        let half = c1 * (input - s[0] - c2 * s[1]);
        let output = c0 * half + c3 * s[1] + c4 * s[0];
        s[0] += half;
        s[1] = -s[1] - c2 * half;
        output
    }

    #[inline(always)]
    fn tick_first(&self, input: f64, s: &mut [f64; 2]) -> f64 {
        let [c0, _, c1, c2, _] = self.0;
        let theta = c1 * (input - s[0]);
        let output = c0 * theta + c2 * s[0];
        s[0] += theta;
        output
    }
}

impl Response for StateVariable {
    fn response(&self, w: f64) -> Complex {
        let c = self.0;
        let z = Complex::from_angle(-w);
        let one = Complex::real(1.0);
        let (minus, plus) = (one - z, one + z);
        if c[1] == 0.0 {
            // first order
            return (minus * (c[0] * c[2]) + z * (c[2] * c[3])) / (minus + z * c[2]);
        }
        let numerator = (plus * (minus * c[0] + z * c[4]) - z * minus * (c[2] * c[3])) * c[1];
        numerator / (minus * plus + z * (plus - minus * (c[2] * c[2])) * c[1])
    }
}
