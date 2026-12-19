# Attribution

Tonal Alloy is licensed under the GNU Affero General Public License, version 3 only. See `LICENSE.md`.

## Derived from ZL Equalizer 2

[ZL Equalizer 2](https://github.com/ZL-Audio/ZLEqualizer), Copyright (C) 2023-2026 [zsliu98](https://github.com/zsliu98), AGPL-3.0. Pinned at commit `abc6de9d722a5cdd0a52ddba35e26138d321ac52`.

Ported to Rust and modified in December 2026:

| Tonal Alloy | Upstream, under `source/dsp/filter` |
|---|---|
| `crates/design/src/map.rs` | `iir_filter/coeff/ivantsov_common.hpp`, `ivantsov_profiles.hpp`, `ivantsov_design.hpp`, including the fitted constants |
| `crates/design/src/cascade.rs` | `filter_design/filter_design.hpp`, `helpers.hpp`, `ideal_filter/coeff/ideal_coeff.cpp`, and the parallel form from `iir_filter/parallel/parallel.hpp` |
| `crates/design/src/partial.rs` | `scaled_pass/coeff.hpp`, `scaled_pass/design.hpp` |
| `crates/design/src/realize.rs` | `iir_filter/coeff/ivantsov_design.hpp`, `iir_filter/iir/iir_processor.hpp` |
| `crates/dsp/src/filter.rs` | `iir_filter/iir/serial_iir.hpp`, in outline |
| `crates/dsp/src/equalizer.rs` | The order of the channel groups, and the parallel bands before them, from `source/zlp/controller.cpp` |
| `crates/preset/src/lib.rs`, only the import | The preset format and parameter names, from `source/panel/preset_browser/preset_json.cpp` and `source/zlp/zlp_definitions.hpp` |
| `crates/dsp/src/dynamics.rs` | The detector, its curve, the follower, the averages and the learned threshold, from `dynamic_filter/dynamic_side_handler.hpp`, `../compressor/follower/ps_follower.hpp`, `../histogram/histogram.hpp` and `source/zlp/controller.cpp`. Updates for every sample and all transitions are our own. |
| `crates/dsp/src/solo.rs` | What a soloed band lets through, from `source/zlp/controller.cpp` |

The files in `crates/design/tests/golden` and `crates/dsp/tests/golden`, and `crates/preset/tests/presets/zl-equalizer-2.json`, are output of the upstream code. `tools/reference-harness` compiles that code but does not contain it.

No upstream branding, logo or graphics are used. Tonal Alloy is not affiliated with or endorsed by ZL Audio.

## Files of Tone Trace

[Tone Trace](https://github.com/dgl1984/ToneTrace/) is by Lanes Audio, under the Apache License 2.0 with the Commons Clause. Tonal Alloy reads its files and contains none of its code. `crates/curve/tests/files` holds two files it wrote from recordings of our own.

## Original

- One factored design shared by all structures, instead of one design path per structure.
- Parameter movement in `crates/dsp/src/smooth.rs`, and recovery from invalid input.
- Crossfaded type, slope and bypass changes in `crates/dsp/src/band.rs`.
- The JAWS script, in `jaws`, is adapted from that of [ExactSlider](https://github.com/Nick6489/ExactSlider), which is by the same author.
- Linear phase and spectral dynamics, in `crates/dsp/src/linear.rs` and `spots.rs`.
- Reading correction curves and finding bands for them, in `crates/curve`.
- All tests, examples and the harness program.

## Research

- Yuriy Ivantsov, [On the ideal bilinear and biquadratic digital filter](https://ivantsovy.com/research/paper1.pdf), 2025.
- Yuriy Ivantsov, [On the state space of a linear digital filter](https://ivantsovy.com/research/paper2.pdf), 2025.
- Champ C. Darabundit and Jonathan S. Abel, Conformal maps for the discretization of analog filters near the Nyquist limit, DAFx 2021, cited by upstream.
