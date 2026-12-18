# Tonal Alloy

**Precision Dynamic Equalization.**

Tonal Alloy will be a parametric and dynamic equalizer plugin for mixing, mastering, restoration and broadcasting, with a native, fully accessible interface. It is written in Rust and based on the filter design of [ZL Equalizer 2](https://github.com/ZL-Audio/ZLEqualizer).

**This is an early version without an editor.** The plugin works as a static equalizer in VST3 and CLAP on Windows, through the host's own list of parameters. The editor and dynamic bands come next. Projects saved now may not load in later versions.

## What works today

- 24 bands, each on stereo, left, right, mid or side.
- 11 filter types with slopes from 6 to 96 dB per octave.
- A response that follows the analog prototype up to the top of the spectrum.
- Changes of frequency, gain, Q, type, slope and bypass without audible clicks.
- 64-bit processing that never clips.

The [development plan](docs/development-plan.md) explains how it works, what was measured and what comes next.

## Build and test

You need a current stable [Rust](https://rustup.rs) toolchain.

```sh
cargo test --workspace
cargo run --release -p tonal-alloy-design --example accuracy
cargo run --release -p tonal-alloy-dsp --example transitions
cargo run --release -p tonal-alloy-dsp --example bench
```

To compare with the original C++ code yourself, see [tools/reference-harness](tools/reference-harness/README.md).

To build the plugin on Windows and put it in a folder your host scans, run `bash tools/install-plugin.sh <folder>`.

## License

AGPL-3.0-only. [ATTRIBUTION.md](ATTRIBUTION.md) says which parts come from ZL Equalizer 2 and which are new. Tonal Alloy is not affiliated with ZL Audio.
