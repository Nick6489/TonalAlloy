# Tonal Alloy

**Precision Dynamic Equalization.**

Tonal Alloy will be a parametric and dynamic equalizer plugin for mixing, mastering, restoration and broadcasting, with a native, fully accessible interface. It is written in Rust and based on the filter design of [ZL Equalizer 2](https://github.com/ZL-Audio/ZLEqualizer).

**This is an early version.** The plugin works as a static equalizer in VST3 and CLAP on Windows, with its editor. Dynamic bands come next. Projects saved now may not load in later versions.

## What works today

- 24 bands, each on stereo, left, right, mid or side.
- 11 filter types with slopes from 6 to 96 dB per octave.
- A response that follows the analog prototype up to the top of the spectrum.
- Changes of frequency, gain, Q, type, slope and bypass without audible clicks.
- 64-bit processing that never clips.
- An editor with a tab for every instance, named after its track, and one list of all bands. It is made of native controls and is fully usable with the keyboard and a screen reader.

## Using the editor

Press "Edit in Tonal Alloy" in the plugin's window. The bands are in a list, and the controls after it belong to the selected band. On a slider, the arrow keys and Page Up and Page Down change the value, and Enter lets you type an exact one.

| Key | What it does |
|---|---|
| Ctrl+N, Insert in the list, or the Add band button | Add a band |
| Space in the list, or Ctrl+B | Bypass the band |
| Enter in the list | Go to the band's settings |
| Ctrl+L | Back to the list |
| Ctrl+Up, Ctrl+Down | Select another band from anywhere |
| Ctrl+D | Duplicate |
| Delete in the list, or Ctrl+Delete | Delete the band |
| Ctrl+I | Invert the gain |
| Ctrl+Z, Ctrl+Y | Undo, redo |
| Ctrl+Shift+C, Ctrl+Shift+V | Copy a band, paste it as a new one, also in another tab |
| Ctrl+Tab | Next track |

The arrow keys and Page Up and Page Down move a slider by the same amount at every value:

| Slider | Arrow keys | Page Up, Page Down |
|---|---|---|
| Frequency | 10 Hz | 100 Hz |
| Gain, output gain | 0.5 dB | 3 dB |
| Q | 0.1 | 1 |
| Gain scale | 1 % | 10 % |

Everything is also in the menus, and the bands have a context menu.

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

To build the plugin and its editor on Windows and put them in a folder your host scans, run `bash tools/install-plugin.sh <folder>`. This needs the C++ tools of Visual Studio with CMake. The first build takes several minutes, because it includes wxWidgets.

## License

AGPL-3.0-only. [ATTRIBUTION.md](ATTRIBUTION.md) says which parts come from ZL Equalizer 2 and which are new. Tonal Alloy is not affiliated with ZL Audio.
