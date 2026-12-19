// SPDX-License-Identifier: AGPL-3.0-only
//! Filter design for Tonal Alloy: from a [`FilterSpec`] to analog prototype sections and
//! de-cramped digital sections. No audio processing, no allocation, no unsafe code.
//!
//! The digital design is a port of ZL Equalizer 2 (AGPL-3.0, Copyright (C) zsliu98), which
//! builds on Yuriy Ivantsov, *On the Ideal Bilinear and Biquadratic Digital Filter* (2025).
//! `ATTRIBUTION.md` lists what is derived and what is new.
//!
//! Every digital section is designed once, as a pair of minimum-phase spectral factors
//! ([`Factors`]), and only then expressed in the coordinates of a filter structure
//! ([`Realization`]). The transfer function is therefore the same whatever the structure.

mod cascade;
mod map;
mod partial;
mod prototype;
mod realize;
mod response;
mod spec;

pub use cascade::{
    Cascade, GainDesign, MAX_SECTIONS, design, design_factors, design_into, design_parallel,
    design_prototype,
};
pub use map::{Factor, Factors};
pub use partial::PartialPass;
pub use prototype::AnalogSection;
pub use realize::{DirectForm, Realization, StateVariable};
pub use response::{Complex, Response};
pub use spec::{
    FREQUENCY_RANGE_HZ, FilterSpec, FilterType, GAIN_RANGE_DB, Q_RANGE, Slope, db_to_gain,
};
