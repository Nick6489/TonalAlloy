// SPDX-License-Identifier: AGPL-3.0-only
//! The analog prototypes: what every digital filter is measured against.

use crate::response::{Complex, Response};

/// An analog section, with `s` in radians per sample so that it compares directly with a
/// digital one.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub enum AnalogSection {
    /// `(b1 s + b0) / (s + a0)`.
    First { a0: f64, b1: f64, b0: f64 },
    /// `(b2 s² + b1 s + b0) / (s² + a1 s + a0)`.
    Second {
        a1: f64,
        a0: f64,
        b2: f64,
        b1: f64,
        b0: f64,
    },
}

impl Default for AnalogSection {
    fn default() -> Self {
        Self::gain(1.0)
    }
}

impl AnalogSection {
    pub(crate) const fn gain(gain: f64) -> Self {
        Self::First {
            a0: 1.0,
            b1: gain,
            b0: gain,
        }
    }

    pub(crate) fn scaled(mut self, by: f64) -> Self {
        match &mut self {
            Self::First { b1, b0, .. } => {
                *b1 *= by;
                *b0 *= by;
            }
            Self::Second { b2, b1, b0, .. } => {
                *b2 *= by;
                *b1 *= by;
                *b0 *= by;
            }
        }
        self
    }
}

impl Response for AnalogSection {
    fn response(&self, w: f64) -> Complex {
        let c = |re, im| Complex { re, im };
        match *self {
            Self::First { a0, b1, b0 } => c(b0, b1 * w) / c(a0, w),
            Self::Second { a1, a0, b2, b1, b0 } => {
                c(b0 - b2 * w * w, b1 * w) / c(a0 - w * w, a1 * w)
            }
        }
    }
}
