// SPDX-License-Identifier: AGPL-3.0-only
//! The plugin shell: one library that is both a CLAP and a VST3 plugin.
//!
//! The audio path is 64-bit from the host's buffer to the
//! [`Equalizer`](tonal_alloy_dsp::Equalizer) and back. The plugin holds all state; its window
//! has a single native button, which opens the editor, a program of its own.

mod clap;
mod engine;
mod factory;
#[cfg(windows)]
mod link;
mod vst;
#[cfg(windows)]
mod window;

use tonal_alloy_protocol::params;

/// What it is called.
pub const NAME: &str = "Tonal Alloy";
/// Who made it. Hosts look for preset files in a folder of this name.
pub const VENDOR: &str = "Nick Giannak III and contributors";
/// The identifier of the VST3 plugin. Projects refer to it, so it never changes.
pub const VST3_CLASS: [u32; 4] = [0x2E94_D7A1, 0x5B0C_4F6E, 0x9A31_C87D, 0xE046_1B59];
const URL: &str = "https://github.com/Nick6489/TonalAlloy";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What the button says.
#[cfg(windows)]
const BUTTON: &str = "Edit in Tonal Alloy";
