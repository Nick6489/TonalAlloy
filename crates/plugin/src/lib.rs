// SPDX-License-Identifier: AGPL-3.0-only
//! The plugin shell: one library that is both a CLAP and a VST3 plugin.
//!
//! The audio path is 64-bit from the host's buffer to the
//! [`Equalizer`](tonal_alloy_dsp::Equalizer) and back. The plugin holds all state; its window
//! has a single native button, which opens the editor, a program of its own.

mod clap;
mod engine;
#[cfg(windows)]
mod link;
mod vst;
#[cfg(windows)]
mod window;

use tonal_alloy_protocol::params;

const NAME: &str = "Tonal Alloy";
const VENDOR: &str = "Nick Giannak III and contributors";
const URL: &str = "https://github.com/Nick6489/TonalAlloy";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What the button says.
#[cfg(windows)]
const BUTTON: &str = "Edit in Tonal Alloy";
