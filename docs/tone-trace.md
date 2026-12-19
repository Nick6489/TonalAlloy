# Curves of Tone Trace

Tonal Alloy has no match EQ. [Tone Trace](https://github.com/dgl1984/ToneTrace/) compares two recordings and makes a correction curve, and Tonal Alloy turns that curve into ordinary bands that you can change and automate.

## Which file

In Tone Trace, choose Export on the page Capture and transfer. In the editor of Tonal Alloy, press Ctrl+O.

| File | What it holds | Import |
|---|---|---|
| Impulse response, `.wav` | Everything you hear in Tone Trace, with Correction Strength and changes by hand | Yes, the best choice |
| Correction model with edits, `.ttm` | The same curve, if you choose Include edits. Tone Trace writes this from version 2 on | Yes, just as good |
| Correction model without edits, `.ttm` | What Tone Trace has learned, without strength and changes by hand | Yes, and the editor says what is missing |
| Reference or target, `.tts` | The spectrum of a recording | No: it only becomes a correction together with a second one |
| Match preset of ZL Equalizer 2, `.csv` | Also the spectrum of a recording | No, for the same reason |

The editor then offers several numbers of bands and says how close each comes. The bands are added to those you have, as one step of undo.

## How close it is

Measured on 18 December 2026 with five curves that Tone Trace 1.3 made, one for each of its modes, at 44.1, 48 and 96 kHz. `tools/null-test` plays the bands through the finished plugin and compares with the impulse response of Tone Trace itself.

| | 8 bands | Up to 24 bands |
|---|---|---|
| Largest difference in gain, 20 Hz to 20 kHz | 0.5 to 1.1 dB | 0.3 to 0.6 dB |
| What is left of noise up to 19 kHz, at 44.1 and 48 kHz | -28 to -30 dB | -29 to -37 dB |

What the editor says about a choice is true for the plugin: it was never off by more than 0.05 dB above that.

A Correction Range that ends inside the audible range breaks the curve off in one step. Bands cannot do that: with a step of 4 dB at 16 kHz, 24 bands were up to 1.4 dB off at the step, by what the editor says, and half a dB everywhere else.

This is an approximation, not a null. Tone Trace uses a long impulse response that can follow every bump of the curve, and a handful of bands cannot. Most of the smallest bumps are chance in the recordings. Where the exact curve matters, keep Tone Trace in the chain.

**Above 20 kHz** the two go separate ways. Tone Trace returns to 0 dB where its measurement ended, near 23 kHz in the test curves. The bands go on as they are, and never boosted more there than Tone Trace does below that point. At 96 kHz this also changes the phase at the top of the audible range, so that only -9 to -31 dB of difference are reached there.

## How it works

`crates/curve` reads the files and finds the bands. Because bands run one after the other, their gains in dB add up, which makes this a problem of least squares. Bells and shelves are added one by one where they help most, and all values are then improved together by the method of Levenberg and Marquardt. Strong gain costs a little, so that no two bands work against each other. It takes about 0.2 seconds.

The form of the files was read from the source code of Tone Trace at commit `cc127fe`, and that of models with edits from a development version of December 2026. Such a model lists its finished curve for other programs, and that is what is imported. The settings beside it are not evaluated. None of its code is used: its license, Apache 2.0 with the Commons Clause, does not go together with ours.

## Repeat it

You need CMake, a C++ compiler and Python with NumPy. From the repository root:

```sh
git clone https://github.com/dgl1984/ToneTrace.git target/reference/tonetrace
git -C target/reference/tonetrace checkout cc127fe
cmake -S target/reference/tonetrace -B target/reference/ttbuild -DCMAKE_BUILD_TYPE=Release \
  -DTONETRACE_BUILD_PLUGINS=OFF -DTONETRACE_BUILD_TESTS=OFF
cmake --build target/reference/ttbuild --config Release --target tonetrace-match
python tools/null-test/recordings.py target/reference/tt-curves
```

For each mode (`voice`, `full-mix`, `drums`, `bass-synth`, `custom-max`), in the folder `target/reference/tt-curves`:

```sh
tonetrace-match match voice-reference.wav voice-target.wav voice.ttm voice 60
mkdir ir-voice
tonetrace-match export-ir voice.ttm ir-voice
```

Then:

```sh
cargo build --release -p tonal-alloy-plugin -p tonal-alloy-null-test
target/release/tonal-alloy-null-test.exe - target/release/tonal_alloy_plugin.dll \
  --curves target/reference/tt-curves
```
