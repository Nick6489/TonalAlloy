// SPDX-License-Identifier: AGPL-3.0-only
//! The plugin shell: one library that is both a CLAP and a VST3 plugin.
//!
//! This is the trial the development plan asks for before Phase 2 builds on it. It is a gain
//! with a bypass and one native button. The audio path is the real one: 64-bit from the host's
//! buffer to a [`Band`](tonal_alloy_dsp::Band) and back.

mod clap;
mod engine;
mod params;
mod vst;
#[cfg(windows)]
mod window;

/// What hosts show. The trial must not be mistaken for the product.
const NAME: &str = "Tonal Alloy Shell Trial";
const VENDOR: &str = "Tonal Alloy contributors";
const URL: &str = "https://github.com/Nick6489/TonalAlloy";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What the button asks, until there is an editor to open.
#[cfg(windows)]
const QUESTION: &str = "The editor does not exist yet. This trial only shows that the button works.\n\n\
    Set the gain to -6 dB, to check that the host records the change as automation?";
