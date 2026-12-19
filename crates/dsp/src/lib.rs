// SPDX-License-Identifier: AGPL-3.0-only
//! Real-time filter processing for Tonal Alloy.
//!
//! [`ParametricFilter`] runs one filter and smooths its values. [`Band`] adds what a user can
//! do to it: change its type or slope, bypass it, switch it off, all without a click.
//! [`Equalizer`] runs many bands on one or two channels.
//!
//! Everything here is safe to call from an audio thread: no allocation, no locks, no I/O and
//! work bounded by the block length. Nothing depends on a plugin framework. Samples are `f64`
//! and are never clipped.

mod band;
mod delay;
mod dynamics;
mod equalizer;
mod filter;
mod linear;
mod loudness;
mod smooth;
mod solo;
mod spots;

pub use band::{Band, BandState};
pub use dynamics::{Dynamics, DynamicsState, Link, MAX_KNEE_DB, MAX_RMS_MS, Spectral, Threshold};
pub use equalizer::{BAND_COUNT, ChannelMode, Equalizer};
pub use filter::{MAX_CHANNELS, ParametricFilter};
pub use linear::LinearPhase;
pub use smooth::{Path, Smoothing};
pub use solo::Audition;
