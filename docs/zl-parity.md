# What matches ZL Equalizer 2

Tonal Alloy is based on ZL Equalizer 2. This page says where the two sound the same, and how we know. "The same" is written only where the sound was compared.

## How it is measured

`tools/null-test` is a small VST3 host without a window. It loads both plugins as finished files, gives both the same settings and the same noise in double precision, and subtracts one output from the other. The level of what is left is given relative to the output of ZL Equalizer 2. For comparison: the steps of 24-bit audio are at about -144 dB.

- ZL Equalizer 2 is built from its own source, at the commit in [ATTRIBUTION.md](../ATTRIBUTION.md). That is development code after version 1.4.2. **Released versions differ**: they use an older filter design, so a null against an installed copy fails.
- ZL Equalizer 2 is set through its parameters, as a host does it. Its state then says which values it really has, and Tonal Alloy gets exactly those.
- The random setups have 1 to 24 bands of every type, slope and channel mode, 10 Hz to 160 kHz, Q 0.025 to 25, at sample rates from 44.1 to 192 kHz.

## The same

Measured on 18 December 2026, and the parallel form, lookahead, partial strength and output channels on 19 December, worst case of each group:

| Compared | Setups | What is left |
|---|---|---|
| Each of the 11 types at each of the 7 slopes | 77 | -272 dB |
| One control at a time: sample rate, channel mode, gain scale, output gain, polarity, output channels, bypassed band, extreme frequency and Q | 51 | -213 dB |
| Low and high passes at partial strength, 1 to 3 random ones, stereo and mono | 210 | -155 dB |
| Random setups, stereo | 300 | -151 dB |
| Random setups, mono | 100 | -100 dB |
| Random setups with a gain scale | 100 | -135 dB |
| ZL Equalizer 2 in state variable form | 60 | -187 dB |
| Dynamics with a lookahead, random setups | 100 | -197 dB, with the same latency |
| Parallel form, each type at each slope | 77 | -263 dB |
| Parallel form, random setups, stereo | 150 | -186 dB |
| Parallel form, random setups, mono | 60 | -156 dB |
| Parallel form with dynamics, random setups | 100 | -194 dB |
| Bypass of the equalizer | 2 | nothing |
| Dynamics, one setting at a time, also with the sidechain | 42 | -166 dB |
| Dynamics, random setups, stereo, half of them with the sidechain | 150 | -198 dB |
| Dynamics, random setups, mono | 60 | -195 dB |
| Dynamics with RMS | 60 | -149 dB |
| Dynamics with relative and automatic thresholds, blocks of one sample | 60 | -201 dB |

The gain scale and RMS leave more because ZL Equalizer 2 calculates them in single precision. The mono figure comes from one low pass at 32 Hz at 192 kHz, whose poles are so close to 1 that the last digit of a coefficient shows. The other setups of that kind are near -150 dB or below.

The dynamic setups play noise whose level jumps every 60 ms, with 1 to 6 bands. They are measured with detectors that only see the samples, see below.

**Imported presets** go through the preset reader instead of taking the exact values. At worst -97 dB is left, in that same low pass, and -116 dB otherwise, because the import rounds 9.139999 back to the 9.14 that was meant. Dynamics are imported, too.

## Different on purpose

| What | ZL Equalizer 2 | Tonal Alloy |
|---|---|---|
| Relative and automatic thresholds | Updated once per block, so the result depends on the block size of the host | Updated for every sample. Equal to ZL Equalizer 2 at a block size of 1. |
| Levels between the samples | Detectors see the samples only. The gain then moves with fast waves, and that makes tones that nobody has played: up to 9 dB below a pure tone of 19 kHz at an attack and release of 0. | Detectors look between the samples, too, and no gain moves faster than the sound can follow, see [the plan](development-plan.md). Everything else is compared with a build whose detectors work like those of ZL Equalizer 2. |
| Spectral dynamics | None | A choice for each band |
| Frequency, Q and gain of a dynamic band | Jump | Move like those of a static one |
| External sidechain | One switch for all bands | A choice for each band |
| A sidechain that is asked for but not connected | The detectors hear the input instead | They hear silence |
| A setting that moves | 1 ms ramps; type, slope and bypass switch at once | 10 to 20 ms paths and fades without clicks. A second later both null again at -296 dB. |
| Output gain | Moves by a factor of 1 in half a second, so +30 dB take 15 seconds | Moves as fast as the gain of a band |
| Zero phase | Corrects the phase towards the analog curve, fully above 190 Hz, with 8192 samples of latency | Linear phase at all frequencies, with the curve that minimum phase has here, in four resolutions. Dynamic bands are in minimum phase there; here that is the default, and they can be in linear phase, too. Tested by itself, not with a null test: the two are built differently. |
| Static gain compensation | A formula fitted to the settings of each band | The loudness of the combined curve of all bands, see [the plan](development-plan.md) |
| Automatic gain | Follows the level of the sound, and clips at 0 dBFS | Not built, because a gain that moves while one listens makes comparisons worse. Ctrl+M measures and sets a fixed gain. |

## Not the same yet

| What | State |
|---|---|
| Matched and mixed phase | Planned for Phase 4 |
| EQ matching | Will not be built. [Tone Trace](https://github.com/dgl1984/ToneTrace/) does that job. |

## Not compared

- Solo. The deltas do not exist in ZL Equalizer 2. The range of a band and its detector belong to the window of ZL Equalizer 2 and are no parameters, so a host cannot switch them on. Ours was written from the source code and is tested by itself.
- Sample rates above 192 kHz as whole plugins. The filters alone were compared.
- Everything on macOS.

## Repeat it

On Windows, from the repository root:

```sh
bash tools/reference-harness/build.sh target/reference
cmd //c 'tools\null-test\build-zl.bat'
cargo build --release -p tonal-alloy-plugin -p tonal-alloy-null-test --features tonal-alloy-plugin/reference-detectors
target/release/tonal-alloy-null-test.exe \
  "target/reference/zlbuild/ZLEqualizer_artefacts/Release/VST3/ZL Equalizer 2.vst3" \
  target/release/tonal_alloy_plugin.dll
```

The feature `reference-detectors` gives the detectors what ZL Equalizer 2 has. Build without it again before you use the plugin. With `--shrink` it looks for the fewest bands that still differ, and `--only "random, mono"` runs one group of random setups.
