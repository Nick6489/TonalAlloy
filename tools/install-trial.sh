#!/usr/bin/env bash
# Builds the plugin on Windows and puts both formats into a folder.
# Usage: tools/install-trial.sh <folder>     for example: tools/install-trial.sh /c/vst
set -euo pipefail
folder="${1:?folder}"
root="$(cd "$(dirname "$0")/.." && pwd)"
name="Tonal Alloy Shell Trial"
cargo build --release --locked --manifest-path "$root/Cargo.toml" -p tonal-alloy-plugin
library="$root/target/release/tonal_alloy_plugin.dll"
bundle="$folder/$name.vst3/Contents/x86_64-win"
mkdir -p "$bundle"
cp "$library" "$bundle/$name.vst3"
cp "$library" "$folder/$name.clap"
echo "Installed $name (VST3 and CLAP) in $folder"
