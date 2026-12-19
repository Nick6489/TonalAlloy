// SPDX-License-Identifier: AGPL-3.0-only
//! Correction curves from other programs, and the bands that come closest to them.
//!
//! Tone Trace measures how one recording differs from another and makes a curve of it. Tonal
//! Alloy does not measure, but reads the result. Only the form of the files is Tone Trace's; the
//! reading and the fitting are our own.

mod fit;
mod read;

pub use fit::{Fit, choices, fits};
pub use read::{Curve, Source, load, read};
