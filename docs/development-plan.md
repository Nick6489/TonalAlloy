# Tonal Alloy: technical development plan

Written 18 December 2026, against ZL Equalizer 2 at commit `abc6de9d722a5cdd0a52ddba35e26138d321ac52` (17 December 2026).

That commit is the development head that will become version 1.5.0. The last tagged release is 1.4.2. We pin the newer commit because 1.5.0 replaces the de-cramping algorithm, and it is the algorithm worth porting. It is not a finished release, so a later upstream fix may need porting too.

Each statement about the reference carries its kind of evidence:

- **Measured**: produced by running the unmodified upstream code through `tools/reference-harness`.
- **Read**: established from the source, not measured.
- **Concern**: theoretical, still to be measured.

## Decisions in brief

1. Port the filter design directly. It is the best part of the reference, and the port is verified.
2. Redesign everything that happens when a parameter, type, slope or bypass changes.
3. Keep the filter structure a global setting.
4. Build a thin plugin shell of our own on `clack` (CLAP) and `vst3`, instead of adopting a framework. This needs a short trial before Phase 2 commits to it.
5. Use one helper process for all plugin instances, over named pipes or Unix domain sockets.
6. Make the kernels for linear phase in double precision, on the audio thread but spread over time. A worker thread was planned, but then the sound of a moving band would depend on how busy the computer is, also when rendering.

## How the reference works

### Filter design

A digital biquad's squared magnitude is a ratio of quadratics in `cot²(π f / fs)`. The bilinear transform equates that variable with the analog `1 / f²`, which squeezes the response towards Nyquist. Ivantsov instead derives, in closed form, a pair of numbers that place the cutoff while leaving the response above zero at Nyquist, as an analog filter does. ZL Equalizer 2 adds small fitted corrections for each filter type, continues the map smoothly past Nyquist, and fits the notch separately so that its null is exact.

Measured against the analog prototype at 48 kHz, Q 1, 12 dB of gain, over the range up to 20 kHz:

| Filter | Frequency | This design, worst error | Bilinear transform, worst error |
|---|---|---|---|
| Bell | 1 kHz | 0.02 dB | 0.04 dB |
| Bell | 10 kHz | 0.48 dB | 3.30 dB |
| Bell | 16 kHz | 0.47 dB | 6.22 dB |
| High shelf | 10 kHz | 0.22 dB | 1.34 dB |
| High shelf | 16 kHz | 0.26 dB | 3.24 dB |
| High pass | 16 kHz | 0.49 dB | 8.74 dB |

The design is not perfect. Between 20 kHz and Nyquist the 16 kHz shelves are off by up to 1.1 dB. Low and band pass filters are off by up to about 2 dB far down their skirts. `cargo run --release -p tonal-alloy-design --example accuracy` prints all figures.

### Arrangement of sections

- Pass filters and shelves spread their Q over a Butterworth bank.
- Bells steeper than 12 dB per octave are two opposite shelf banks, which gives a flat top.
- Band pass and notch filters repeat one section.
- Flat tilt is a row of first-order shelves two octaves apart.

### Structures

| Structure | What it is | Latency at 44.1 and 48 kHz |
|---|---|---|
| Minimum phase | Transposed direct form II | none |
| State variable | Ivantsov's state-space form; the same response | none |
| Parallel | Gentle bells and shelves as dry signal plus a scaled filter; everything else in series | none |
| Matched phase | Minimum phase plus a spectral correction towards the analog magnitude and phase | 512 samples |
| Mixed phase | The same, towards the analog magnitude at zero phase | 1024 samples |
| Zero phase | The same, with a longer window | 8192 samples |

The last three run the direct form filters and then a short-time Fourier transform with 75 % overlap (read). The correction fades in with frequency, so each mode is only true to its name above a certain point (read; at 48 kHz):

| Mode | No correction below | Full correction above |
|---|---|---|
| Matched phase | 190 Hz | 3 kHz |
| Mixed phase | 750 Hz | 6 kHz |
| Zero phase | 6 Hz | 190 Hz |

Bands with dynamics on receive no correction at all (read). Our documentation and labels must say both things.

### Dynamics

This is not conventional compression. The detector level moves the band's gain from a base value to a target value, where it stops, and no ratio is involved (read):

1. The side signal is filtered, and its level taken as a peak or as a mix with a sliding RMS.
2. Two channels are added as power, so identical channels read 3 dB higher than one.
3. The position is `(level - (threshold - knee)) / (2 · knee)`, limited to 0 to 1 and then squared. At the threshold itself a quarter of the change has happened.
4. An attack and release follower smooths the position. The stated time is the time to cover 99.8 %, not one time constant.
5. Gain in dB is `base + (target - base) · position`, and the filter is redesigned for every sample.

The relative threshold follows the broadband level with a 100 ms average updated once per block. The automatic threshold takes the median of a decaying histogram of 20 ms levels, and half the spread from the 10th to the 90th percentile as its knee.

## What we found wrong, and what is only different

### Clicks (measured)

A 100 Hz sine at -6 dBFS passes while one setting changes. The figure is the peak above 4 kHz, where the sine has nothing.

| Change | Reference, direct form | Reference, state variable | Tonal Alloy, direct form | Tonal Alloy, state variable |
|---|---|---|---|---|
| Filter type | -7 dBFS | -7 dBFS | -97 dBFS | -97 dBFS |
| Slope | -13 dBFS | -13 dBFS | -105 dBFS | -105 dBFS |
| Bypass | -7 dBFS | not recorded | -98 dBFS | -98 dBFS |
| Gain, 0 to 12 dB | -83 dBFS | -46 dBFS | -121 dBFS | -87 dBFS |
| Q, 0.5 to 8 | -75 dBFS | -37 dBFS | -124 dBFS | -87 dBFS |
| Frequency, 100 Hz to 1 kHz | -105 dBFS | -112 dBFS | -105 dBFS | -112 dBFS |
| Frequency, with dynamics on | -35 dBFS | -38 dBFS | Phase 3 | Phase 3 |

Causes:

- A new type or slope clears the filter's memory at once. We run the old and the new filter together for a 10 ms crossfade.
- Bypass swaps output for input between two samples. We fade.
- With dynamics on, frequency and Q jump to their targets. This confirms the suspicion in the project brief.
- Gain and Q move in a straight line over 1 ms. Making the line longer helps little, only 6 dB per doubling, because the click comes from its corners. We use a path without corners.

The state variable form is usually recommended for modulation. Here it is louder than the direct form when gain or Q moves, and quieter when frequency moves. Neither is better in general.

The trade is time. A gain change now takes 10 ms and a Q change 20 ms, instead of 1 ms.

### Other defects (read)

- Automatic gain control clips the output at 0 dBFS. Tonal Alloy never clips.
- Automatic gain control and the relative threshold update once per block, so their behaviour depends on the host's block size.
- Every parameter change restarts all running ramps of the band, so their length depends on the block size too. Ours do not, and a test proves identical output for any block size.
- Correction kernels are computed on the audio thread.
- Phase correction runs in single precision, although the filters around it use double.
- The filter code alone does nothing for a first-order bell, notch or band pass. The plugin raises the slope to 12 dB per octave before that, as we do. An earlier version of this document called it a defect of the plugin, which was wrong.

### Concerns to measure in Phase 4

- The correction multiplies spectra without zero padding, so its tail wraps around in time. The windows reduce this; how much remains audible is unknown.
- Kernels change without a crossfade beyond the overlap of the windows.

### Design choices we respect

- Filter frequencies up to 160 kHz, beyond Nyquist.
- A shelf's Q acting at half strength.
- The latency of the corrected modes. It follows from the mathematics.

## Accessibility of the reference

**Version 1.0.3 is not usable as a model.** A screen reader user who tried it on 18 December 2026 found unlabeled or poorly labeled buttons and no usable list of bands. Versions 1.4.0 to 1.4.2 contain no accessibility code of their own.

The pinned commit contains a first attempt, added on 29 November 2026 and not yet released. We have read it, not tried it with a screen reader:

- It places invisible controls over the drawn interface, all stacked in the same area, and hides the drawn controls from screen readers.
- Its controls have names, and values have units.
- There is still no list of bands. Each band is a group that holds all of its controls, so comparing or finding bands means moving through the groups.

Tonal Alloy takes nothing from this interface. What it must do better, and how we will check it:

1. One list shows every band, with type, frequency, gain, Q or slope, channel and state in a single line.
2. Moving through the list changes what the editor edits. No band's controls stand between the user and the next band.
3. Every control is a real, visible one with a name, and the same one for everybody.
4. Adding, finding, changing and deleting a band is tested with NVDA and VoiceOver before the interface counts as done.

## Retain, port or redesign

| Component | Decision | Phase |
|---|---|---|
| Filter design, prototypes, section arrangement | Direct port. Done and verified | 1 |
| Direct and state variable forms | Direct port. Done and verified | 1 |
| Parameter movement, type and slope changes, bypass | Redesigned. Done | 1 |
| Pass scale (partial strength for pass filters, new in 1.5.0) | Ported, with the sections in another arrangement | 3 |
| Channel routing | Port the order of processing, redesign the code | 2 |
| Detector, transfer curve, follower | Direct port first, then selectable channel linking | 3 |
| Relative and automatic threshold | Port, made independent of block size | 3 |
| Parallel structure | Direct port, with transitions of our own. Done | 3 |
| Phase correction | Linear phase is our own design, done for bands without dynamics. Matched phase is open | 4 |
| Static gain compensation | Replaced the fitted estimate by the real combined response. Done | 5 |
| Loudness matching | Our own, K-weighted. Done | 5 |
| Adaptive gain | Not built: it moves while one listens. Matching sets a fixed gain instead | none |
| EQ matching | Not built. Users are sent to [Tone Trace](https://github.com/dgl1984/ToneTrace/), whose [curves Tonal Alloy imports as bands](tone-trace.md). Done | 2 |
| JUCE, GUI, SIMD layer | Not used | none |

### Practical improvements

- Frequency and Q that keep moving while dynamics are on. Redesigning a bell costs about 110 ns per sample (from the last benchmark row), so 24 bands moving all the time would take about 13 % of one core at 48 kHz.
- Correction kernels swapped with a crossfade, in double precision. Done for linear phase.
- Selectable correction length. Longer windows reach lower, at the price of latency, which can be stated exactly. Done for linear phase.
- Detector linking by maximum, average, independent channels or a blend.

### Needs research

- How far SIMD lowers that cost for steep bands, whose design is several times as expensive.
- Phase correction for bands with dynamics on. It may not be worth solving.
- Loudness-based adaptive gain that does not audibly pump.

### A structure per band

Direct form and state variable have the same response, so mixing those two is safe. Parallel bands all read the same dry input, and phase correction delays the whole signal and covers all bands at once. A choice per band would make the combined result hard to predict. **The structure stays global**, as the brief prefers in that case.

## Libraries

| Need | Choice | Licence | Notes |
|---|---|---|---|
| CLAP | `clack` 0.2 | MIT or Apache-2.0 | 64-bit buffers |
| VST3 | `vst3` 0.3 | MIT or Apache-2.0 | Raw interfaces; the shell is ours to write |
| Windows | `wxdragon` 0.9.25 | MIT or Apache-2.0 | The version QuietList and ExactSlider need |
| Value controls | `exact-slider` 0.1 | MIT | Detent on the 0 key, Enter to type |
| Band list | `quiet-list` 0.1.2 | MIT | On Windows it draws itself and describes itself through AccessKit |
| Speech | `prismer` 0.1.7 | MIT; Prism itself is MPL-2.0 | Only where a native control cannot speak |
| IPC | `interprocess` 2.4 | 0BSD or Apache-2.0 | Named pipes and Unix domain sockets |
| FFT | `realfft` 3.5 | MIT | In use for linear phase |

The design and DSP crates depend on nothing but the Rust standard library.

### Why not a plugin framework

| Framework | 64-bit host audio | Licence with AGPL code | Verdict |
|---|---|---|---|
| NIH-plug | No, 32-bit only | Compatible | Fails the precision requirement |
| Truce 1.0.1 | No | Compatible (MIT or Apache-2.0) | Old, and fails the same requirement |
| Truce 1.0.2 and later | Yes in 7.0.2 | Doubtful | See below |
| CLAP wrapped as VST3 by `clap-wrapper` | No | Compatible (MIT) | Fails the same requirement |
| `clack` with `vst3` | Yes for CLAP; ours to write for VST3 | Compatible | **Recommended** |

Since 1.0.2 Truce adds a restriction on offering it as a commercial framework. It does not affect plugins. But AGPL section 7 does not allow further restrictions on a combined work, and because our filter design belongs to ZL Audio's author, we cannot grant an exception. This is an engineer's reading and not legal advice. If Truce's maintainers offered plain MIT or Apache-2.0 terms, Truce 7 would be the least work and worth reconsidering.

Our needs are narrow: one effect, a fixed parameter list, one native button. Phase 2 starts with a trial: a gain plugin with that button, checked with `clap-validator`, `pluginval`, Steinberg's validator and REAPER. If it does not pass, we revisit this choice before building on it.

**Trial, 18 December 2026.** `crates/plugin` is that plugin: one library, both formats, 64-bit audio from host to host.

- `pluginval` 1.0.4 at strictness 10, editor tests included: passed.
- `clap-validator` 0.4.1: 34 passed, none failed, 10 skipped because they concern features the plugin does not have. It found one real mistake on the way, a missing notice to the host after loading a state.
- REAPER with a screen reader, tried by hand: the button is easy to reach. At first REAPER used Space for playback in both formats, and Enter did nothing in VST3. The plugin now takes these two keys, without Ctrl, Shift or Alt, while its button has the focus. After that everything worked in both formats: both keys, the focus after the dialog, playback by Space elsewhere, and the gain in a reopened project.

**The decision is made: we keep this shell.** Still open are Steinberg's own validator and the button on macOS.

## Plugin and editor

The plugin looks for `Tonal Alloy Editor.exe` in its own folder and up to four folders above it. If it is not there, it reads the folder from the registry, where the installer writes it for all users:

| | |
|---|---|
| Key | `HKEY_LOCAL_MACHINE\Software\Tonal Alloy`, in the part for 64 bits |
| Value | `InstallFolder`, a text (`REG_SZ`) |
| Contents | The full path of the folder that contains the editor |

The installer and all versions that begin with 1 rely on these names, so they never change.

The Visual C++ runtime is inside the plugin and the editor, because a clean Windows does not have it. `.cargo/config.toml` says so, also to the C++ parts.

The editor frees its timer and its connection to the screen reader while its window closes. Before that, they were freed when the thread ended, and wxWidgets was already gone: every time, the editor crashed after its window had closed. Nobody saw it, since Windows only took a second to write its report. The window check now looks at the exit code.

The helper application is the program `Tonal Alloy Editor`.

- **One editor for all instances, with a tab for each.** A tab is called after the number and name of its track, and the tabs are in the order of the tracks. Every instance joins by itself when the host activates it. A crash of the editor affects no audio, because each plugin holds its own state, and a new editor finds all instances again within about a second.
- **Track numbers** come from the host. VST3 defines a way to pass them; CLAP passes only the name.
- **Starting it.** The button in the plugin's window starts the editor with the number of the instance. If one is running, [Doorbell](https://github.com/accessware/doorbell) hands the number over, and the running one comes to the front with that tab.
- **Transport.** A named pipe that only the same user can open, or a Unix domain socket in a folder that only the same user can open. Namplivi uses a loopback TCP port and a secret token; a pipe needs neither.
- **Versions.** The form of a frame and the greeting never change, an idea from Namplivi, so that different versions can always tell each other that they do not match.
- **Authority.** The plugin owns all state. The editor sends "begin, set, end", and the plugin passes it to the host as automation: directly in CLAP, and in VST3 through the thread of the user interface, as the standard demands.
- **Threads.** Each instance has one thread for the connection. The audio thread exchanges parameters through atomics, and knows nothing of the editor.
- **Echoes.** What the plugin reports about a parameter within 0.7 seconds of the user's own change waits, so that a slider never jumps back while it is moved. Undo treats all steps until the user rests for 0.4 seconds as one change.
- **Quiet automation.** While the host moves parameters, the control with the focus follows only when the movement rests, so that a screen reader does not read every step.

### Libraries from Accessware

QuietList for the bands, Doorbell for the single running copy, wx-utils for forms, window size and dialogs, and Prismer for announcements. Prismer speaks only if a real screen reader is running, never through another voice.

Two findings worth keeping:

- A QuietList must be created while its window is not visible, or AccessKit ends the program. Our tabs are created hidden.
- On Windows, a pipe that does not wait reports "empty" and "closed" alike to a reader. A sign of life every 0.2 seconds tells them apart.

### How it is tested

`tools/editor-check` runs the real editor with simulated plugins on a desktop of its own, and looks at it through UI Automation, as a screen reader does: names, roles, values, tabs, an exact frequency, undo, a second copy, and plugins that disappear. What it cannot judge is how all this sounds and feels.

## Workspace

| Crate | Contents | State |
|---|---|---|
| `crates/design` | Specification, prototypes, digital design, responses | Phase 1, done |
| `crates/dsp` | Filters, bands, routing; later dynamics and correction | Phase 2, working |
| `crates/protocol` | Parameter list, state, and the connection between plugin and editor | Phase 2, working |
| `crates/plugin` | CLAP and VST3 shell, launch button, link to the editor | Phase 2, working |
| `crates/editor` | wxDragon application | Phase 2, working |
| `crates/curve` | Reads the curves of Tone Trace and finds bands for them | Phase 2, done |
| `crates/analysis` | Spectrum, loudness | Phase 5 |
| `tools/reference-harness` | Runs the upstream code | Phase 1, done |
| `tools/null-test` | Subtracts whole plugins from each other | Phase 2, done |

Crates are created when they have something in them. Parameter identifiers will be fixed numbers, `band · 64 + field`, written out in the source and covered by a test, so that no refactoring can move them.

## How correctness is established

1. **Against the reference.** 1,116 filters from unmodified upstream code, at the corners of the range and at random points. Worst coefficient difference: 1.6e-15 relative. The same noise through both, at rest and in motion, nulls to -272 dB or better.
2. **As whole plugins.** `tools/null-test` loads the built plugin of both and subtracts them, over hundreds of setups. See [what matches ZL Equalizer 2](zl-parity.md).
3. **Against the definition.** Gains, slopes, nulls, all-pass flatness and stability over the whole parameter range at seven sample rates, 8 to 768 kHz.
4. **Against misuse.** Clicks, block sizes, random automation, an hour of noise, levels over full scale, infinities, values that are not numbers, denormals.
5. **In hosts**, from Phase 2: validators, DAWs, and NVDA and VoiceOver by hand.

A tolerance is set from a measurement and says which. Where we differ from upstream on purpose, the test measures our behaviour and this document records both.

## Performance

Nanoseconds per stereo frame on a Ryzen 9 3900XT; lower is better. Upstream was built with clang through Zig, `-O3 -march=native`, not with its own release settings.

| Workload | Reference | Tonal Alloy |
|---|---|---|
| 1 bell, direct form | 4.0 | 3.0 |
| 24 bells, direct form | 90.5 | 68.8 |
| 24 bells, state variable | 85.3 | 92.0 |
| 96 dB high pass, direct form | 19.5 | 22.3 |
| 96 dB high pass, state variable | 45.6 | 30.7 |
| 24 bells, Q moving for 1 ms per block, direct form | 1474 | 318 |

At rest the two are comparable, and each wins some cases. The last row is not faster arithmetic: we stop redesigning when the value arrives, while the reference continues to the end of the block. With our default 20 ms Q path we redesign for longer than this row shows.

24 bells at rest use 0.3 % of one core at 48 kHz. SIMD is not urgent for static bands.

### Moving gain

When frequency and Q have settled, a dynamic bell or shelf can reuse the frequency mapping and damping of each section. The gain-dependent factors and coefficients still follow the same arithmetic on every redesign. Frequency and Q glides use the full design until their last sample. Each side of a crossfade has its own cache. First-order shelves, bells with a missing edge, flat gain and flat tilt keep the full design.

Release build on Windows, 48 kHz stereo, 512 frames per block. Run `cargo run --release --locked -p tonal-alloy-dsp --example bench -- dynamic`. Times are the best of five runs, in nanoseconds per stereo frame.

| 24 dynamic bells | Before | With cache |
|---|---:|---:|
| 12 dB/oct, moving | 3401 | 1894 |
| 12 dB/oct, moving, relative | 3985 | 2482 |
| 12 dB/oct, detector below threshold | 726 | 726 |
| 48 dB/oct, moving | 11355 | 4219 |

The separate 24-band Q ramp benchmark took 345–358 ns/frame with the cache and 337–339 without it in paired runs. It uses the full design while Q moves.

Compared with commit `a92d059`, the output was bit for bit identical over 31,030,272 DSP samples in both structures and 4,718,592 whole VST3 samples at 44.1, 48, 96 and 192 kHz. On a 100 Hz sine the peak above 6 kHz stayed at −126 dBFS when switching to a 96 dB/oct bell and −121 dBFS when switching to a 48 dB/oct high shelf. The tests compare moving gain with fresh designs and check both transitions for clicks.

## Risks

| Risk | Consequence | Response |
|---|---|---|
| Our own VST3 shell | More work, host quirks | Trial before commitment; Truce if its licence allows |
| AGPL origin | No closed or differently licensed version, ever | Accepted; stated in the README |
| AGPL version | Upstream grants version 3 only | We use `AGPL-3.0-only` |
| Upstream moves | Pinned behaviour becomes outdated | The harness makes a new comparison one command |
| QuietList draws itself on Windows | The brief excludes owner-drawn controls without accessibility | It is exposed through AccessKit; test with NVDA early, native list as fallback |
| Upstream's unreleased accessibility work | May narrow one difference between the products | See "Accessibility of the reference" |
| Young dependencies | Breaking changes | Exact versions in the lock file |

## Sources

- Yuriy Ivantsov, [On the ideal bilinear and biquadratic digital filter](https://ivantsovy.com/research/paper1.pdf), 2025, revised 2026. Read for the first- and second-order derivations.
- Yuriy Ivantsov, [On the state space of a linear digital filter](https://ivantsovy.com/research/paper2.pdf), 2025, revised 2026. Read in part.
- Tomás Oliveira e Silva, [Rational orthonormal functions](https://sweet.ua.pt/tos/bib/8.2.pdf), 1999. Concerns the pass scale filter; abstract only.
- Darabundit and Abel, Conformal maps for the discretization of analog filters near the Nyquist limit, DAFx 2021. **Not read**: the server did not respond.

## Status

Phase 1 is done: the audit, the workspace, coefficient generation for all 11 types and 7 slopes, direct form and state variable processing, click-free bands, the verification suite, the benchmarks.

Phase 2 so far:

- The plugin shell for CLAP and VST3, with a native button on Windows.
- 24 bands with stereo, left, right, mid and side channels, output gain, gain scale, polarity and bypass. The channel groups run in the reference's order: stereo, left, right, mid, side. On a mono track every band works on the whole signal, also as in the reference.
- Solo of one band: the part of the input it works on, filtered as in the reference. Ours fades, goes through silence to another band, and ends with the connection to the editor.
- 803 host parameters with fixed identifiers, grouped by band, and versioned state.

All bands run in direct form, the reference's default. The reference has one list of six structures. Here the parallel form is a switch of its own, and the phase will be another setting, because adding choices to a list later would move the automation of existing projects. State variable has the same response as the direct form and is not offered.

- The editor: a tab per instance, the list of bands, ExactSlider for all continuous values, undo and redo, and the band operations of the brief.

- Presets as files in a [documented format](preset-format.md), and import of presets of ZL Equalizer 2 with a report of what has no equivalent.

- Import of the [curves of Tone Trace](tone-trace.md) as bands.

- Finding bands by frequency: a list of what each band does at a frequency, instead of a curve to look at.

- Factory presets, in `crates/preset/factory`. Hosts list them without the editor: a CLAP offers them itself, and for VST3 `crates/plugin/examples/vst3_presets.rs` writes files into the folder that the VST3 standard names. REAPER 7.86 lists and loads all of them in both formats. Each was played with a test sound through the built plugin. The music under a voice goes down by 6 dB, whether the voice is on one side or in the middle.

Still missing from Phase 2: the editor's button on macOS, and use in practice over some time.

Phase 3 so far:

- Dynamic gain for every type that has one, with the detector, curve, follower, RMS, relative and automatic thresholds of the reference. [What matches ZL Equalizer 2](zl-parity.md) has the measurements.
- A detector filter per band, linked to the band or of its own, and a sidechain input in both formats.
- Frequency, Q and both gains keep moving smoothly while dynamics are on. Switching them on, off or to bypass fades.

The cost, in nanoseconds per stereo frame on the machine named under Performance, where a frame at 48 kHz lasts 20,800:

| Workload | Tonal Alloy |
|---|---|
| 24 dynamic bells, all moving | 1,900 |
| The same with relative thresholds | 2,500 |
| 24 dynamic bells that rest | 720 |
| 24 dynamic bells at 48 dB per octave, all moving | 4,200 |
| 24 dynamic bells in parallel form, moving or not | 830 |

The gain of a moving band is designed anew for every sample. The part of the design that only depends on frequency and Q is kept, as described under [Moving gain](#moving-gain). In parallel form the gain comes after the filter, so there is nothing to design.

- Eight kinds of solo: the range of a band, its detector, and the deltas of a band or of the whole equalizer, each with, without or only of the dynamics. For the last two a copy of the bands runs along, held at their own gain. The reference has the first two.
- The editor shows how far the dynamics move the gain, and says it on request.

- Three ways to combine the channels of a detector: the sum of their powers as in the reference, the average movement, and the louder one.

- The parallel form of the reference. A band that goes from one form to the other fades out, moves and fades in again, as it does when it changes channels.

- A lookahead of up to 20 ms, as in the reference. It delays the sound but not the detectors. 0 ms is the default and has no latency.

The latency is reported in both formats, and only changes once the slider has rested for 0.3 seconds. CLAP lets it change only when the host restarts the plugin, so the plugin asks for that. A VST3 changes its delay with a crossfade and tells the host, because REAPER 7.86 does not restart it.

- Low and high passes at part of their strength, the pass scale of the reference.

The curve is a row of poles and zeros, two octaves apart, with bells for the resonance at the corner. The reference runs it in a lattice form of its own. Here it runs in the same direct form as everything else, in up to 37 sections. The responses agree to 7 digits, and the plugins null, see [What matches ZL Equalizer 2](zl-parity.md). The first version merged the poles in pairs, as biquads. That matched the reference as well, but the lowest two poles of a pass at 10 Hz were so close to DC that 64 bits could not tell them from an endless drift, which our own test of stability found. They are now sections of first order.

- Output of only left, right, mid or side, after everything else but the bypass.

Phase 4 so far:

- Linear phase for bands without dynamics, in four resolutions. Minimum phase, without latency, is the default.
- The same for bands with dynamics, with a switch of its own, which is off at first.

It does not correct the minimum phase filters as the reference does, but filters with symmetric kernels made from the curves of the bands. The output is put together from segments that overlap by half and fade into each other: 512 samples at 48 kHz at Low and Medium, 1024 at High and 2048 at Very High. Each is filtered with enough sound around it that nothing wraps around. So a band that rests is one exact filter, and one that changes fades by itself. The target is the curve of our own minimum phase filters and not the analog one, so that switching changes the phase and nothing else. Left, right, mid and side bands are one matrix and need no second pass.

The work for each segment is spread over fixed samples. 24 bands take 200 ns per frame at Low, 520 at Medium and 540 at Very High, which is 1 to 2.6 % of one core at 48 kHz, and 780, 1,850 and 1,950 while one steep band of them moves. 24 dynamic bells that all move take 1,270, 2,120 and 2,180 in linear phase, against 1,900 in minimum phase. The longest block of 64 frames takes 0.47 ms of its 1.33 at Very High. Nothing is allocated or freed on the audio thread. A VST3 gets a new phase from the thread of the interface and gives the old one back.

Kernels that are level for half of their length and then fade were the most accurate of five shapes tried, among those without a sharp end.

### False tones of fast gains

A gain that moves makes sound at the sum and the difference of its frequency and that of the sound. What lies beyond half of the sample rate comes back as a tone that nobody has played. There were two reasons for such gains. The first is a fast attack and release, which follows each wave. The second also exists at slow ones: a tone near a quarter of the sample rate is sampled at its peaks for a while, and then beside them, so its level seems to go up and down.

Now the detectors also calculate the point halfway between two samples, below a sample rate of 80 kHz, and the position goes through four poles at 4 kHz. The figures are the loudest false tone in dB below a pure tone of 7 to 19 kHz, at 48 kHz, far below that tone, where the ear hears it best:

| Attack and release | Before | Now |
|---|---|---|
| 0 and 0 ms | 10 | 56 |
| 0 and 2 ms | 25 | 48 |
| 0.5 and 5 ms | 31 | 55 |
| 1 and 20 ms | 43 | 66 |
| 5 and 50 ms | 63 | 79 |

Right beside the tone, where it covers them, they are still 29 to 52 dB below it. Four points instead of two would make that 36 to 52, but nearly nothing else better, and they cost more than twice as much. With two, 24 dynamic bells that all move take 2,450 ns per frame, which is 12 % of one core at 48 kHz, instead of 1,460. A filter needs no oversampling, since it makes no new tones.

The price is time: at an attack of 0, the gain is at half of its way after 0.21 ms and at 90 % after 0.33. A lookahead makes up for it.

### Dynamic bands

The detectors work as always, for every sample. Each segment of the output gets one gain in dB: the average of what the detector wanted during that time, weighted with the window of the segment, but half a segment late.

The first version had two flaws, which showed in a comparison with the dynamic equalizer of a widely used mastering suite, whose bands can be in linear phase, too:

- Its gain was not late, but blurred to both sides, so it began to move before the hit that moved it.
- It chose the filter by when the sound goes in. A hit took its new filter along, with all that this rings before the hit. Now the filter is chosen by when the sound comes out, so what rings before a hit still comes from the curve before it. This costs nothing.

The comparison was made with limits that were set before the first measurement. Both equalizers ran in REAPER 7.86, at about the same latency: 2,816 samples for ours at Low, 2,558 for the other. The attack times were chosen so that both move alike in minimum phase. The gain of a 6 kHz bell was measured at eight jumps of a tone by 30 dB. For the sound before a hit, both turned down bells at 60 to 200 Hz on a kick and a snare, and the worst of eight places of the hit counts.

| What | Limit | Ours at Low and Medium |
|---|---|---|
| The gain has moved 10 % | at most 2 ms earlier than the other | from 0.7 ms earlier to 3.5 ms later |
| The gain has moved 90 % | at most 2 ms later | from 2.2 ms earlier to the same time |
| The loudest sound before a hit | at most 3 dB louder | at least 36 dB quieter |
| The curve on steady sound, against our own static band | 0.1 dB | 0.002 dB |

At High and Very High the gain takes longer, as the README says, and would miss the second limit. `cargo run --release -p tonal-alloy-dsp --example linear_dynamics` repeats our part of the measurement. All deltas stay exact, also those of one band's dynamics.

### Spectral dynamics

One more ability of a band, and not an effect that decides for itself where to work: that would be something else than an equalizer. `crates/dsp/src/spots.rs` has it.

The band has two curves, at its own gain and at its target. For each segment of the output, the power in a spot is compared with that of the octave on either side, per octave and without the slopes of the spot. What is beyond the threshold is how many dB the curve goes from the first to the second. So nothing can leave the range of the band or pass its target, and a band whose sound never stands out is an ordinary one at its own gain. The sound that is looked at ends with the segment, so the gain does not run ahead of it.

- Pink noise changes by 0.2 dB at most at a threshold of 4 dB, and by 0.01 at 8.
- A tone that stands out by more than the band can move goes to the target within 0.01 dB, and one outside a bell changes by what the bell does there.
- Two looks, of 171 and 43 ms, replaced a single short one, with which 0.9 dB instead of 3.9 were gone at 60 Hz.
- The other bands stay in minimum phase if that is chosen, the same to 12 digits, only later.
- All deltas stay exact, no change clicks, and the block size does not show.

At Medium, one spectral band that moves everywhere takes 1,120 ns per frame with the filter for linear phase, which is 5 % of one core at 48 kHz, and each further one about 400, or 2 %. 24 of them take half a core, and their longest block of 64 frames takes 1.16 ms of its 1.33. That is too close for such small blocks next to other plugins; with the few bands that one needs, it is far away.

The latency depends on the switch and not on whether the band is heard or dynamic, so that those can be automated.

Phase 5 so far:

- Loudness compensation from the curves of the bands, matching by measurement, and two settings to compare.

The estimate takes 64 frequencies from 20 Hz to 20 kHz, the same power in every octave, the weighting of BS.1770, and 90 % of the power in the middle. For bands on left, right, mid or side it needs that last assumption, and the other bands do not depend on it. It combines the bands as the equalizer does, also in parallel form. Against a measurement with noise of that kind it is at most 0.24 dB off in 27 setups. Real music differs more, depending on where its power is. That is what the measurement is for.

The compensation is only calculated when something changes. While one of 24 bands moves with every block of 64 frames it adds 64 ns per frame, and a measurement adds 14. In REAPER 7.86, both formats measured a band of 6 and one of -9 dB to three decimals.

The editor switches between the settings. The plugin only keeps the one that is not heard, and saves it in the same state under identifiers of its own, which older versions skip. A preset contains the one that is heard.

Version 1.0 will come without an analyzer, as decided on 19 December 2026. What was proposed before it is done. It is for Windows only at first, and version numbers follow [semantic versioning](https://semver.org) from then on. Matched phase is left out unless somebody needs it.
