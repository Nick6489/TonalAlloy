# What matches ZL Equalizer 2

Tonal Alloy is based on ZL Equalizer 2. This page says where the two sound the same, and how we know. "The same" is written only where the sound was compared.

## How it is measured

`tools/null-test` is a small VST3 host without a window. It loads both plugins as finished files, gives both the same settings and the same noise in double precision, and subtracts one output from the other. The level of what is left is given relative to the output of ZL Equalizer 2. For comparison: the steps of 24-bit audio are at about -144 dB.

- ZL Equalizer 2 is built from its own source, at the commit in [ATTRIBUTION.md](../ATTRIBUTION.md). That is development code after version 1.4.2. **Released versions differ**: they use an older filter design, so a null against an installed copy fails.
- ZL Equalizer 2 is set through its parameters, as a host does it. Its state then says which values it really has, and Tonal Alloy gets exactly those.
- The random setups have 1 to 24 bands of every type, slope and channel mode, 10 Hz to 160 kHz, Q 0.025 to 25, at sample rates from 44.1 to 192 kHz.

## The same

Measured on 18 December 2026, worst case of each group:

| Compared | Setups | What is left |
|---|---|---|
| Each of the 11 types at each of the 7 slopes | 77 | -272 dB |
| One control at a time: sample rate, channel mode, gain scale, output gain, polarity, bypassed band, extreme frequency and Q | 39 | -213 dB |
| Random setups, stereo | 300 | -172 dB |
| Random setups, mono | 100 | -176 dB |
| Random setups with a gain scale | 100 | -127 dB |
| ZL Equalizer 2 in state variable form | 60 | -196 dB |
| Bypass of the equalizer | 2 | nothing |

The gain scale leaves more because ZL Equalizer 2 calculates it in single precision.

**Imported presets** go through the preset reader instead of taking the exact values. At worst -110 dB is left over every group above and the one in parallel form below, because the import rounds 9.139999 back to the 9.14 that was meant.

## Different on purpose

| What | ZL Equalizer 2 | Tonal Alloy |
|---|---|---|
| A setting that moves | 1 ms ramps; type, slope and bypass switch at once | 10 to 20 ms paths and fades without clicks. A second later both null again at -296 dB. |
| Output gain | Moves by a factor of 1 in half a second, so +30 dB take 15 seconds | Moves as fast as the gain of a band |
| Automatic gain | Clips at 0 dBFS | Never clips. Not built yet. |

## Not the same yet

| What | State |
|---|---|
| Parallel form | Bells up to 24 dB per octave and shelves up to 12 sound different there, even a single one: about -20 dB is left. All other bands null, at -197 dB. Planned for Phase 3. |
| Dynamics, pass scale, external sidechain | Planned for Phase 3 |
| Matched, mixed and zero phase | Planned for Phase 4 |
| Static and automatic gain compensation | Planned for Phase 5 |
| Output of only left, right, mid or side | Not planned yet |
| EQ matching | Will not be built. [Tone Trace](https://github.com/dgl1984/ToneTrace/) does that job. |

## Not compared

- Solo. It belongs to the window of ZL Equalizer 2 and is no parameter, so a host cannot switch it on. Ours was written from the source code and is tested by itself.
- Sample rates above 192 kHz as whole plugins. The filters alone were compared.
- Everything on macOS.

## Repeat it

On Windows, from the repository root:

```sh
bash tools/reference-harness/build.sh target/reference
cmd //c 'tools\null-test\build-zl.bat'
cargo build --release -p tonal-alloy-plugin -p tonal-alloy-null-test
target/release/tonal-alloy-null-test.exe \
  "target/reference/zlbuild/ZLEqualizer_artefacts/Release/VST3/ZL Equalizer 2.vst3" \
  target/release/tonal_alloy_plugin.dll
```

With `--shrink` it looks for the fewest bands that still differ, and `--only "random, mono"` runs one group of random setups.
