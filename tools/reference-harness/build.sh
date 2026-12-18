#!/usr/bin/env bash
# Builds the harness against the pinned ZL Equalizer 2 sources.
# Usage: build.sh <work-dir>     needs git and zig (used as a bundled clang)
set -euo pipefail
ZLEQ_COMMIT=abc6de9d722a5cdd0a52ddba35e26138d321ac52
here="$(cd "$(dirname "$0")" && pwd)"
work="${1:?work dir}"
mkdir -p "$work"
src="$work/zleq"
if [ ! -d "$src/.git" ]; then
  git init -q "$src"
  git -C "$src" remote add origin https://github.com/ZL-Audio/ZLEqualizer
fi
if [ "$(git -C "$src" rev-parse -q --verify HEAD || true)" != "$ZLEQ_COMMIT" ]; then
  git -C "$src" fetch -q --depth 1 origin "$ZLEQ_COMMIT"
  git -C "$src" checkout -q --detach "$ZLEQ_COMMIT"
fi
git -C "$src" submodule update -q --init --depth 1 highway zldsp_fft
inc=(-I "$src/source" -I "$src/highway" -I "$src/zldsp_fft/src")
ideal="$src/source/dsp/filter/ideal_filter/coeff/ideal_coeff.cpp"
# Golden vectors: no fused contraction, so the arithmetic matches the Rust build step for step.
zig c++ -std=c++23 -O2 -ffp-contract=off "${inc[@]}" "$here/harness.cpp" "$ideal" -o "$work/harness.exe" &
golden=$!
# Benchmarks: the compiler's own choices, for this machine.
zig c++ -std=c++23 -O3 -DNDEBUG -march=native "${inc[@]}" "$here/harness.cpp" "$ideal" -o "$work/harness-bench.exe" &
bench=$!
wait "$golden"
wait "$bench"
