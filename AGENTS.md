# Instructions for coding agents

Tonal Alloy is a parametric and dynamic equalizer plugin (VST3 and CLAP) in Rust, with a native editor that is fully usable with a screen reader. Its filter design and dynamics are based on ZL Equalizer 2. [README.md](README.md) says what it does, and [docs/development-plan.md](docs/development-plan.md) why it is built this way, what was measured and what comes next. Read the part of the plan that your task touches before you change anything.

## Commit and push

- **With write access to this repository:** commit every finished change on its own and push it to `main` at once. You do not need to ask. Check with `gh repo view --json viewerPermission`: `ADMIN`, `MAINTAIN` or `WRITE` is write access.
- **Without it:** commit every finished change locally, on a branch of your fork. Batch related commits into one pull request, and say in it what you tested and what you did not.
- A change is finished when the checks below pass. Never push something that you know is broken.
- Pull first if others may have pushed. Never force-push `main`, and never commit changes in the working tree that are not yours.
- The first line of a commit message says in plain words what changes for the user or developer, such as "Let the editor take back the bypass of the CLAP in REAPER". The body says why. Credit yourself in a `Co-Authored-By` line.
- After a push, look at the result of the CI. If it fails, fix it.
- Ask first before you tag, release, publish a crate, change repository settings, or push or post to anyone else's repository.

This repository is public. Never commit anybody's projects, recordings, personal presets, local paths, addresses or keys.

## Accessibility comes first

The maintainer and many users work with a screen reader, such as NVDA. A feature that cannot be used that way is not finished.

- Use native controls through wxDragon. No drawn controls, and no information that is only visible.
- Every control has a name and can be reached with the keyboard. Commands are in the menus, too, with their shortcuts. A new shortcut must not collide with an existing one.
- Lists are QuietList, and sliders are ExactSlider. Speech goes through Prism, with the crate `prismer`.
- Speak only what the user asked for or just did. Never announce values that change by themselves, such as meters, automation or the gain of a dynamic band. The user asks for those with a key, like F7.
- The focus stays where it is when something changes. Refreshing must not make the screen reader repeat itself.
- Show only settings that do something at the moment.
- Messages and documentation use short, plain sentences, and do not rely on color, position or pictures.

## Sound and DSP

- Everything is 64-bit inside. Never add a clipper, limiter or hidden gain.
- No RBJ cookbook filters and no ready-made DSP libraries. The filter design is ported from the reference, see `crates/design`.
- On the audio thread: no allocation, lock, file access, logging or waiting.
- Parameter changes must not click. Changes of type, slope and bypass count, too.
- Every tolerance in a test comes from a measurement, and a comment says which. Do not widen one to make a test pass: find out why it fails.
- The golden files pin down the current sound. Regenerate them only for an intended change, and say so in the commit message.
- Prove claims about matching another plugin with a null test of the whole plugins, not from reading the source. [docs/zl-parity.md](docs/zl-parity.md) says what matches and what differs on purpose. Keep it true.
- If something is not connected or not possible, do not quietly do something else instead. A detector without its sidechain hears silence, not the track.

## Compatibility

- From 1.0 on, version numbers follow semantic versioning, and [README.md](README.md) promises what stays the same in all versions that begin with 1. A change that breaks it needs version 2, so ask the maintainer first.
- Never change, reuse or reorder a parameter identifier. New ones get new identifiers (`crates/protocol/src/params.rs`).
- Saved states and presets are versioned. Old ones must keep loading, and unknown content must not crash anything. Update [docs/preset-format.md](docs/preset-format.md) together with the code.
- Raise `PROTOCOL` in `crates/protocol/src/message.rs` when messages between plugin and editor change. Then install both together.
- VST3 and CLAP should behave alike. Test both.

## License and origin

- The project is AGPL-3.0-only. Every source file starts with the SPDX line.
- [ATTRIBUTION.md](ATTRIBUTION.md) says what is derived and what is original. Update it when you port anything.
- Do not use the name, logo or look of ZL as ours.
- Do not copy from or model the code on Tone Trace. Reading its files is fine. There is no match EQ here: users are sent to Tone Trace, whose curves can be imported.

## Where things are

| Path | What it is |
|---|---|
| `crates/design` | Filter design: coefficients and responses |
| `crates/dsp` | The equalizer itself: bands, dynamics, smoothing, solos |
| `crates/protocol` | Parameters, saved state, and the messages between plugin and editor |
| `crates/plugin` | The plugin in both formats (`clap.rs`, `vst.rs`), and its link to the editor |
| `crates/editor` | The editor, a program of its own with a tab for each instance |
| `crates/preset` | Preset files, and the import from ZL Equalizer 2 |
| `crates/curve` | Turns curves of Tone Trace into bands |
| `tools/null-test` | A small host that compares whole plugins, or renders a file through one |
| `tools/editor-check` | Operates the editor's window through UI Automation, on a hidden desktop |
| `tools/reference-harness` | Runs the original C++ code for comparison |
| `installer/product.toml` | What an installer needs to know. `tools/release.py` builds the files for it |
| `target` | Not in Git. Put temporary scripts and results here |

## Checks

These always have to pass. On Linux, add `--exclude tonal-alloy-editor` to the last two.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

The editor includes wxWidgets, so its first build takes several minutes and needs CMake and a C++ compiler.

Also, depending on the change:

- **Editor:** the window check, as in [.github/workflows/ci.yml](.github/workflows/ci.yml). Extend it when you add something to the window.
- **Plugin:** pluginval at strictness 10 for VST3, and clap-validator for CLAP.
- **DSP:** the null test. The start of `tools/null-test/src/main.rs` and `docs/zl-parity.md` say how to run it.
- **Anything that depends on the host:** try it in a real host. Validators and our own host missed both a CLAP sidechain that REAPER ignored and a bypass that it would not take back.

Reproduce a bug before you fix it, and test the same steps afterwards. Add a test that would have caught it if one is possible. Run checks side by side where they do not disturb each other, but run benchmarks alone. Build first, then start anything that uses the built files.

Report what you found, including what failed or was not tested. A number that looks good does not outweigh a user who hears a problem.

### Do not disturb the user's programs

Somebody may be working in a host with Tonal Alloy open while you test.

- Set `TONAL_ALLOY_CHANNEL` to a name of your own, so that your plugins and editors do not connect to theirs. Set `TONAL_ALLOY_SILENT=1` to keep the editor from speaking.
- Run a host for tests as a separate instance with a configuration of its own. REAPER takes `-newinst -cfgfile <file>`.
- Stop only processes that you started, by their process identifier.
- Treat their projects as read-only, and work on copies.
- Do not replace installed plugins while a host or the editor is running. `tools/install-plugin.sh <folder>` builds and installs plugin and editor. Ask where they want them if you do not know.

## Things that took long to find

- REAPER 7.86 ignores the sidechain port of a CLAP if its flags about 64-bit support differ from those of the main port.
- REAPER 7.86 turns the whole effect off with a CLAP parameter marked as bypass, and refuses to turn it on again when the plugin reports it. Ours is therefore not marked.
- REAPER 7.86 does not restart a VST3 that reports a new latency. It only asks for the number, so the delay has to change while the plugin runs. A CLAP is restarted.
- What belongs to wxWidgets has to be freed before the last window is gone, and not by a thread-local variable at the end of the thread. A crash there shows nowhere but in the exit code and the event log.
- REAPER 7.86 lists the presets of a CLAP only if their provider has the identifier of the plugin itself. Otherwise it reads the name of the provider and stops, without a word.
- clap-validator 0.4.1 hangs in its tests `preset-discovery-crawl` and `preset-discovery-load` as soon as one location has two presets. It waits for itself, not for us. Leave those two out.
- ZL Equalizer 2 has to be built from the pinned commit for comparisons. Released versions before 1.5 sound different and have other threshold settings.
- A detector that listens to one channel reads 3 dB less than one that hears the same sound in both.

Add to this list when something costs you hours that the code does not explain.

## Style

- Keep it simple. Write no code for needs that nobody has yet, and add no dependency without a good reason.
- `unsafe` is forbidden in the whole workspace except `crates/plugin` and `tools/null-test`, which talk to plugin interfaces. In the plugin, each block has a comment that says why it is sound.
- Comments say why, not what. Follow the naming and tone of the code around them.
- Keep README and docs in step with the code, in the same commit.
