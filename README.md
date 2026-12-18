# Tonal Alloy

**Precision Dynamic Equalization.**

Tonal Alloy will be a parametric and dynamic equalizer plugin for mixing, mastering, restoration and broadcasting, with a native, fully accessible interface. It is written in Rust and based on the filter design of [ZL Equalizer 2](https://github.com/ZL-Audio/ZLEqualizer).

**There is no equalizer to install yet.** The filter engine exists and is verified against the reference. `crates/plugin` is a trial that only changes the gain, made to test the VST3 and CLAP shell. The equalizer plugin and its interface come next.

## What works today

- 11 filter types with slopes from 6 to 96 dB per octave.
- A response that follows the analog prototype up to the top of the spectrum.
- Two filter structures: direct form and state variable.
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

## License

AGPL-3.0-only. [ATTRIBUTION.md](ATTRIBUTION.md) says which parts come from ZL Equalizer 2 and which are new. Tonal Alloy is not affiliated with ZL Audio.
