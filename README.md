# Tonal Alloy

**Precision Dynamic Equalization.**

Tonal Alloy is a parametric and dynamic equalizer plugin for mixing, mastering, restoration and broadcasting, with a native, fully accessible interface. It is written in Rust and based on the filter design of [ZL Equalizer 2](https://github.com/ZL-Audio/ZLEqualizer).

Tonal Alloy runs on Windows, as VST3 and CLAP, with an editor of its own. macOS and Linux are not supported yet.

## Install

Tonal Alloy needs 64-bit Windows 10 or 11, and a host for VST3 or CLAP plugins, such as REAPER. Nothing else has to be installed.

1. Download the `.msi` file from the [releases](https://github.com/Nick6489/TonalAlloy/releases) of this project.
2. Close your host, so that no plugin is in use.
3. Open the file and follow the installer. It puts the plugins where hosts look for them, together with the editor, the factory presets and, if you use it, the [script for JAWS](#jaws).
4. Start your host and let it scan for new plugins.

The script for JAWS and the presets for VST3 are set up for the user who runs the installer. Every other user opens **Tonal Alloy User Setup** in the Start menu once. Open it, too, if you install JAWS later, or to remove the script.

**Windows will warn you about an unknown publisher.** The files are not signed yet, because a certificate costs money every year. SmartScreen may say "Windows protected your PC": choose More info, and then Run anyway. The question whether the installer may make changes names the publisher as unknown, too. With Smart App Control, Windows may refuse to open the file at all. Only go on if the file is from the address above. The notes of each release contain its SHA-256, to compare.

To update, install the newer version over the old one. To remove Tonal Alloy, use Installed apps in the Windows settings. Your projects and your own presets stay.

## What works today

- 24 bands, each on stereo, left, right, mid or side.
- 11 filter types with slopes from 6 to 96 dB per octave.
- A response that follows the analog prototype up to the top of the spectrum.
- Changes of frequency, gain, Q, type, slope and bypass without audible clicks.
- Gentle bells and shelves side by side instead of one after the other, if you want that.
- Dynamic bands: the gain of any bell, shelf, tilt or flat gain follows the level of the sound, or of a sidechain.
- Spectral dynamics: a band that only moves where the sound stands out from its surroundings.
- Linear phase, if you want it, in four resolutions, also for dynamic bands.
- Low and high passes at any part of their strength, for slopes such as 3 dB per octave.
- Fair comparisons: loudness compensation, an output gain matched to what you hear, and two settings, A and B.
- No latency, unless you ask for linear phase, spectral dynamics or a lookahead.
- 64-bit processing that never clips.
- An editor with a tab for every instance, named after its track, and one list of all bands. It is made of native controls and is fully usable with the keyboard and a screen reader.

## Using the editor

Press "Edit in Tonal Alloy" in the plugin's window. The bands are in a list, and the controls after it belong to the selected band. On a slider, the arrow keys and Page Up and Page Down change the value, and Enter lets you type an exact one.

| Key | What it does |
|---|---|
| Ctrl+N, Insert in the list, or the Add band button | Add a band |
| Space in the list, or Ctrl+B | Bypass the band |
| F6 and its variants | Solo, see below |
| F8 | Switch between the settings A and B |
| Shift+F8 | Copy this setting to the other one |
| Ctrl+M | Match the loudness: press it, play the sound, press it again |
| Shift+F7 | Say how much gain the loudness compensation adds |
| F7 | Say how far the dynamics move the gain of the band now, and the farthest in the last 3 seconds |
| Enter in the list | Go to the band's settings |
| Ctrl+L | Back to the list |
| Ctrl+Up, Ctrl+Down | Select another band from anywhere |
| Ctrl+F | Find a band by frequency, see below |
| Ctrl+D | Duplicate |
| Delete in the list, or Ctrl+Delete | Delete the band |
| Ctrl+I | Invert the gain |
| Ctrl+T | Switch the dynamics of the band on or off |
| Ctrl+Z, Ctrl+Y | Undo, redo |
| Ctrl+Shift+C, Ctrl+Shift+V | Copy a band, paste it as a new one, also in another tab |
| Ctrl+S | Export everything as a preset file |
| Ctrl+O | Import a preset file or a curve of Tone Trace |
| Ctrl+Shift+O | Load a factory preset, see below |
| Ctrl+Tab | Next track |

### Finding a band by frequency

Ctrl+F asks for a frequency, such as 250 or 2.4k. Then it lists all bands with what each of them does there, for example "-6.2 dB from 1: High Pass, 80 Hz, Q 0.71". Those that do the most come first. For a dynamic band you get two numbers, with its own gain and with its target. Enter goes to the band. A bypassed band is listed as if it was heard.

### Factory presets

Ctrl+Shift+O lists the presets that come with Tonal Alloy. They are in the preset list of hosts such as REAPER, too, without opening the editor. They are starting points for jobs that take a while to set up. One replaces all bands and the output settings, and one Ctrl+Z takes it back.

| Preset | What it does |
|---|---|
| Duck Music Under a Voice | A wide dip around 2 kHz in the music while the voice on the sidechain is loud. It is as deep for a voice on one side as for one in the middle. |
| De-esser | Turns a bell at 6.5 kHz down when its range is louder than usual for the voice |
| De-esser, Spectral | Takes only what whistles out of an S. It has the latency of linear phase. |
| Boomy Voice | A low shelf that goes down when the voice comes close to the microphone, and a high pass at 70 Hz |
| Ringing Tones, Spectral | Turns down whatever rings or whistles, wherever it is. Not for music with clear notes. It has the latency of linear phase. |
| Mains Hum, 50 Hz and 60 Hz | Notches at the hum and its first seven multiples |
| Mono Bass | A high pass at 120 Hz for the sides only |
| Telephone | Only 300 Hz to 3.4 kHz |
| White Noise to Pink | A fall of 3 dB per octave above 50 Hz |

### Strength of low and high passes

A low or high pass has one more slider, Strength, right after Slope. It multiplies the dB of the curve: at 50 %, a high pass of 24 dB per octave takes away half as many dB everywhere, so its slope is 12 dB per octave and its corner is at -1.5 dB. This gives slopes that no ordinary filter has, such as 3 dB per octave, and a gentler corner than another slope would. At 100 %, where it starts, the filter is the ordinary one.

The resonance that a Q above 0.71 makes at the corner is not part of this. It stays as high as it is, also at 0 %. A filter at part of its strength needs 3 to 7 times as much processing, which is still less than 0.5 % of one core for each.

### Output channels

The Output channels box, after Parallel form, lets only a part of a stereo track through: left, right, mid or side. Left and right are heard on their own side, and the other one is silent. Mid is heard on both sides, and so is side, with opposite polarity. It comes after the bands and the output gain, and applies to a solo or delta, too. The bypass of the equalizer lets everything through. On a mono track it does nothing.

### Solo and delta

F6 lets you hear something else instead of the equalizer. The same key again ends it, and another one switches over.

| Key | What you hear |
|---|---|
| F6 | The range the band works on, before any band changes it. For a shelf, high pass or low pass it is the side that the band changes. |
| Shift+F6 | What the detector of the band hears, after its filter |
| Ctrl+F6 | The delta of the band: only what it adds or takes away |
| Ctrl+Shift+F6 | The delta of its dynamics: only what the moving gain does |
| Ctrl+Alt+F6 | The delta of the band as if its gain did not move |
| Alt+F6 | The delta of the whole equalizer |
| Alt+Shift+F6 | The delta of all dynamics |
| Ctrl+Alt+Shift+F6 | The delta of the whole equalizer as if no gain moved |

Ctrl is for the band, Alt for the whole equalizer, and Shift for the dynamics. The same choices are in the Solo menu and in the Solo box after Bypass band.

A delta is the difference between two signals at the same place. The delta of a band is taken where the band sits among the others, and no delta contains the output gain. The delta of the dynamics and the delta without them add up to the whole one.

One thing at a time can be soloed. A solo is not saved with the project, and ends when you press its key again, delete the band or close the editor.

The arrow keys and Page Up and Page Down move a slider by the same amount at every value. Shift makes the small steps smaller and the large ones larger:

| Slider | Ctrl+Shift+arrow | Shift+arrow | Arrow | Page Up, Page Down | Shift+Page Up, Page Down |
|---|---|---|---|---|---|
| Frequency | 0.1 Hz | 1 Hz | 10 Hz | 100 Hz | 1000 Hz |
| Gain, output gain, thresholds, knee | 0.01 dB | 0.1 dB | 0.5 dB | 3 dB | 10 dB |
| Q | 0.001 | 0.01 | 0.1 | 1 | 5 |
| Gain scale and other percentages | 0.01 % | 0.1 % | 1 % | 10 % | 50 % |
| Attack | 0.01 ms | 0.1 ms | 1 ms | 10 ms | 100 ms |
| Release | 0.1 ms | 1 ms | 10 ms | 100 ms | 1000 ms |
| RMS length | 0.01 ms | 0.1 ms | 1 ms | 5 ms | 10 ms |

Typed frequencies are exact to 0.001 Hz.

A preset file holds all bands and the output settings, and one Ctrl+Z takes an import back. Presets that ZL Equalizer 2 saved can be imported, too. The editor then says what it could not take over, such as another phase mode. The [preset format](docs/preset-format.md) is plain text.

Everything is also in the menus, and the bands have a context menu.

To match the sound of one recording to another, use [Tone Trace](https://github.com/dgl1984/ToneTrace/), a match EQ made for screen readers, too. Tonal Alloy has no match EQ of its own, but Ctrl+O turns a [curve of Tone Trace](docs/tone-trace.md) into bands.

[What matches ZL Equalizer 2](docs/zl-parity.md) lists what was compared and what differs. The [development plan](docs/development-plan.md) explains how it works, what was measured and what comes next.

### JAWS

With JAWS, Up Arrow and Down Arrow on a slider speak the value before the key. Left, Right, Page Up and Page Down speak the right one. JAWS reads its own memory of the slider there before it is up to date, which a program cannot change. NVDA is not affected.

A small script fixes it, for this editor only. The installer offers it when it finds JAWS, and you should leave it on. If you get JAWS later, or for another user, open Tonal Alloy User Setup in the Start menu. A new version of JAWS has to be started once before. To add the script by hand:

1. Copy `Tonal Alloy Editor.jss` from [jaws](jaws) to your JAWS settings: `%APPDATA%\Freedom Scientific\JAWS\<version>\Settings\<language>`, for example `2027\Settings\enu`.
2. Start JAWS and the editor, press Insert+0 to open the script, and Ctrl+S to compile it.
3. Switch to another program and back.

To remove it, delete the files named `Tonal Alloy Editor` from that folder. If JAWS takes a key that the editor needs, press Insert+3 before it.

## Dynamic bands

Ctrl+T, or the Dynamics box after Channels, makes a band dynamic. While the sound is quiet, the band has its own gain. When it gets louder than the threshold, the gain moves to the **target gain**, and it stops there. There is no ratio: a target below the gain turns loud sound down, and a target above it turns it up.

The window only shows settings that do something at the moment.

| Setting | What it does |
|---|---|
| Target gain | The gain of the band when the sound is loud |
| Threshold mode | Automatic learns the usual level all the time. Manual uses the threshold you set. |
| Threshold reference | Relative compares the band with the loudness of the whole signal, so that turning the track up changes nothing |
| Threshold, Relative threshold | Where the change begins, for Manual. At the threshold itself, a quarter of it has happened. |
| Threshold offset, Knee scale | Move the learned threshold and widen or narrow the learned knee, for Automatic |
| Knee | How far around the threshold the change is spread |
| Attack, Release | How long nearly all of the way takes, up and back |
| Smoothness | 0 % follows every peak down at once, 100 % is rounder and holds longer |
| RMS length, RMS mix | Measure an average as well as the peaks. 0 ms is off. |
| Detector source | What the band listens to: the track, or the sidechain input. In REAPER, the sidechain is on the plugin's input channels 3 and 4. If nothing is connected, the detector hears silence, and Shift+F6 lets you check. |
| Detector channels | Which part of that |
| Detector link | What two channels count together. Sum makes no difference where a sound is panned, Average moves the gain less for panned sound, and with Maximum the louder side counts. Centered sound is the same for all three. |
| Detector filter | Like Band listens to what the band works on. Own has a type, frequency and Q of its own. |

### Spectral dynamics

An ordinary dynamic band moves as a whole. With Spectral dynamics on, right after the target gain, it only moves at the frequencies where the sound stands out: a ringing note, a whistle, a harsh spot in a voice, also when it wanders. You still decide where and how much: the band has its type, frequency, Q and slope as always, and the sound only decides when.

| Setting | What it does |
|---|---|
| Target gain | The farthest a spot can go. Below the gain of the band it turns down what stands out, above it up. |
| Spectral threshold | How much louder a spot may be than an octave on either side of it, in dB. What is beyond that is moved by just as many dB. |
| Spectral width | How wide a spot is, in octaves. Narrow ones find single tones, wide ones broader humps. |
| Attack, Release | How long nearly all of the way takes. A longer attack also tells resonances better from chance. |
| Detector source, channels and link | As above |

For example, a spot that is 10 dB louder than its surroundings is turned down by 6 dB at a threshold of 4, if the target allows that. For the whole spectrum, use the type Flat Gain with a gain of 0 and a target below.

Things to know:

- It needs the filter of linear phase, so it has the latency of the chosen linear phase resolution, and its box appears as soon as a band is spectral. That band turns no phase. The other bands stay in the phase you have chosen.
- Between 150 Hz and 6 kHz, 60 to 85 % of what is beyond the threshold was gone in our measurements, and about half at 60 Hz. Tones are harder to tell apart the lower they are. The sound beside a resonance changed by 0.25 dB at most.
- Below 250 Hz it looks at 171 ms of sound, and above 500 Hz at 43 ms. So it is made for what rings or drones, and not for single hits.
- Notes stand out, too. On music with clear tones, raise the threshold or the attack, and listen with Ctrl+Shift+F6 to what is taken away.
- F7 says how far the gain has moved at the frequency where it moved farthest.
- Each spectral band takes about 2 % of one core, and the filter that they share 3 %.

### Lookahead

A band can only react to a loud sound after it has begun. With the Lookahead slider after Gain scale, the detectors of all bands hear the sound up to 20 ms before the bands work on it, so that the gain has already moved when the sound arrives. A lookahead as long as the attack catches the very beginning.

This delays the output by the same time, also when no band is dynamic and when the equalizer is bypassed. The host is told and moves the other tracks to match. At 0 ms, where it starts, there is no latency at all. The latency changes a moment after the slider has come to rest. In the CLAP version, the host restarts the plugin for that, so automatic thresholds learn anew. The lookahead cannot be automated.

The choice Bypassed in the Dynamics box holds the band at its own gain, while its detector keeps listening.

## Comparing

Louder sound seems better, also when it is not. These three help against that, and are in the Compare menu and after the list of bands.

**Loudness compensation** is a check box. While it is on, the output gets one more gain, so that it stays about as loud as the input while you change the bands. The gain is calculated from the curves of the bands, for sound that has the same power in every octave, as most music nearly does. It is never hidden: the window shows it below the box, and Shift+F7 says it. It only changes when you change something, and is at most 20 dB. It does not know your sound, and takes dynamic bands at the gain they have while the sound is quiet.

**Ctrl+M** measures instead. Press it, play a part that is typical, and press it again. The output gain is then set so that the sound is as loud after the equalizer as before, with everything that dynamic bands did. This takes at least two seconds of sound, and silence does not count. If you change a setting while it listens, it starts anew. It switches the loudness compensation off, because the measured gain replaces the estimated one. One Ctrl+Z brings both back.

**A and B** are two settings of the whole equalizer. F8 goes to the other one, and so does the box Setting A or B. The first time, B is a copy of A, so you can go on from there. Each has an undo of its own. Shift+F8 copies the present setting to the other one, where Ctrl+Z takes that back. The bypass of the equalizer belongs to neither. If the two differ in phase, resolution or lookahead, the sound pauses when you switch.

The project saves both. A preset contains the one that you hear.

Loudness is measured as in ITU-R BS.1770, the basis of LUFS.

## Linear phase

An equalizer normally turns the phase of the sound around the frequencies it changes. This is called minimum phase, has no latency, and is what you want most of the time. With Linear in the Phase box after Lookahead, the bands have the same curve and turn no phase. That helps when an equalized track is mixed with another recording of the same sound, or in mastering.

It has a price. The output comes later, and the host is told, so that other tracks move along. Also, what a filter makes ring now rings before a sound as well as after it. Steep or narrow bands at low frequencies can be heard as a soft swell before a drum hit.

The Linear phase resolution box appears with it. A higher one is exact down to lower frequencies, and has more latency:

| Resolution | Latency at 48 kHz | Bell of 6 dB, Q 1, error at most | The same with Q 4 |
|---|---|---|---|
| Low | 2,816 samples, 59 ms | 0.1 dB at 50 Hz | 0.8 dB at 100 Hz, 0.1 dB at 200 Hz |
| Medium | 4,864 samples, 101 ms | 0.05 dB at 30 Hz | 0.7 dB at 50 Hz, 0.1 dB at 100 Hz |
| High | 9,728 samples, 203 ms | exact at 30 Hz | 0.4 dB at 30 Hz, 0.1 dB at 50 Hz |
| Very High | 19,456 samples, 405 ms | exact at 30 Hz | 0.04 dB at 30 Hz |

Things to know:

- Bands with dynamics stay in minimum phase, and come before the others, unless you switch on linear phase for them, see below.
- A notch is not infinitely deep. With Q 1 at 1 kHz it takes away 48 dB at Medium, and 6 dB more with each step up. Remove hum in minimum phase.
- An all pass does nothing, because all it does is turn the phase.
- There is no parallel form in linear phase.
- Switching the phase or the resolution makes the sound pause for as long as the new latency. Neither can be automated.

### Linear phase for dynamic bands

The check box Linear phase for dynamic bands appears after the resolution. It is off at first. With it, dynamic bands turn no phase, either.

The gain can then no longer follow the sound sample by sample. It moves in short pieces that fade into each other, a little later than in minimum phase. This is when a gain has gone 10 % and 90 % of the way, in ms after the sound becomes loud:

| Phase | Attack 1 ms | Attack 10 ms | Attack 50 ms |
|---|---|---|---|
| Minimum | 0 and 0.4 | 0 and 4 | 1 and 18 |
| Linear, Low or Medium | 3 and 9 | 4 and 12 | 5 and 24 |
| Linear, High | 6 and 20 | 6 and 21 | 7 and 31 |
| Linear, Very High | 9 and 39 | 10 and 40 | 11 and 43 |

So use Low or Medium for drums and other fast sounds. To turn down the very beginning of a hit, add about 5 ms of lookahead, which brings the gain back to where it would be in minimum phase.

The gain does not run ahead of the sound, and a dynamic band does not swell up before a hit as a static band in linear phase does: in our measurements it stays at least 25 dB quieter there.

## Parallel form

Normally every band works on what the band before it made. With the Parallel form check box after Gain scale, gentle bells and shelves all work on the input instead, and what each of them adds or takes away is summed. Two bells that overlap then add up to less than both gains in dB. This is the parallel structure of ZL Equalizer 2. It has no latency.

It applies to bells up to 24 dB per octave and to low and high shelves up to 12. All other bands still work one after the other, after the parallel ones. A single band sounds different, too, because its shape is another one. Switching fades the bands out and in again, for about 20 ms.

## What stays the same

Version numbers follow [semantic versioning](https://semver.org). For all versions that begin with 1:

- Projects, automation and presets that were saved with 1.0 or later load in every later version.
- Settings keep their names, ranges and meaning. New versions add to them.
- A saved project keeps its sound, unless a mistake has to be corrected. The release notes then say so.
- The other way works, too, as far as it can: an older version ignores settings that it does not know.

Projects saved with versions before 1.0 load as well, but that was never promised. The plugin and the editor belong together: always install both from the same version.

## Build and test

You need a current stable [Rust](https://rustup.rs) toolchain.

```sh
cargo test --workspace
cargo run --release -p tonal-alloy-design --example accuracy
cargo run --release -p tonal-alloy-dsp --example transitions
cargo run --release -p tonal-alloy-dsp --example bench
cargo run --release -p tonal-alloy-dsp --example linear_dynamics target/listening
```

The last one measures what linear phase does to dynamic bands, and writes three files to listen to. Each has the same sound twice, first with minimum phase and then with linear phase.

To compare with the original C++ code yourself, see [tools/reference-harness](tools/reference-harness/README.md).

To build the plugin and its editor on Windows and put them in a folder your host scans, run `bash tools/install-plugin.sh <folder>`. `python tools/release.py` puts everything that an installer needs into `target/dist`, and checks it. [installer/product.toml](installer/product.toml) says what belongs where. This needs the C++ tools of Visual Studio with CMake. The first build takes several minutes, because it includes wxWidgets.

## License

AGPL-3.0-only. [ATTRIBUTION.md](ATTRIBUTION.md) says which parts come from ZL Equalizer 2 and which are new. Tonal Alloy is not affiliated with ZL Audio.
