// SPDX-License-Identifier: AGPL-3.0-only
//! The plugin shell: one library that is both a CLAP and a VST3 plugin.
//!
//! The audio path is 64-bit from the host's buffer to the
//! [`Equalizer`](tonal_alloy_dsp::Equalizer) and back. The plugin holds all state; its window
//! has a single native button, which will open the editor.

mod clap;
mod engine;
mod params;
mod vst;
#[cfg(windows)]
mod window;

const NAME: &str = "Tonal Alloy";
const VENDOR: &str = "Tonal Alloy contributors";
const URL: &str = "https://github.com/Nick6489/TonalAlloy";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What the button asks, until there is an editor to open.
#[cfg(windows)]
const QUESTION: &str = "The editor does not exist yet. Until then, every setting is in the host's \
    list of parameters.\n\nTurn band 1 into a 12 dB bell at 1 kHz, so that there is something to \
    hear?";

/// What band 1 becomes if the answer is yes.
#[cfg(windows)]
const EXAMPLE: [(usize, f64); 6] = {
    use params::*;
    [
        (of_band(0, TYPE), 0.0),
        (of_band(0, SLOPE), 1.0),
        (of_band(0, FREQUENCY), 1000.0),
        (of_band(0, GAIN), 12.0),
        (of_band(0, Q), 1.0),
        (of_band(0, STATE), 2.0),
    ]
};
