#!/usr/bin/env bash
# Builds the plugin and the editor on Windows and puts them into a folder.
# Usage: tools/install-plugin.sh <folder>     for example: tools/install-plugin.sh /c/vst
set -euo pipefail
mkdir -p "${1:?folder}"
folder="$(cd "$1" && pwd)"
root="$(cd "$(dirname "$0")/.." && pwd)"
# Cargo takes the settings in .cargo from the folder it runs in
cd "$root"
name="Tonal Alloy"
# wxWidgets and Prism need CMake, which Visual Studio has but does not put on the path
if ! command -v cmake >/dev/null; then
  for cmake in "/c/Program Files"*/"Microsoft Visual Studio"/*/*/Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin; do
    PATH="$PATH:$cmake"
  done
fi
cargo build --release --locked --manifest-path "$root/Cargo.toml" -p tonal-alloy-plugin -p tonal-alloy-editor
# on its own, or it would build the plugin once more in another way
cargo build --release --locked --manifest-path "$root/Cargo.toml" -p tonal-alloy-plugin --example vst3_presets
built="$root/target/release"
bundle="$folder/$name.vst3/Contents/x86_64-win"
mkdir -p "$bundle"
cp "$built/tonal_alloy_plugin.dll" "$bundle/$name.vst3"
cp "$built/tonal_alloy_plugin.dll" "$folder/$name.clap"
cp "$built/tonal-alloy-editor.exe" "$folder/$name Editor.exe"
# where VST3 hosts look for them. In the CLAP they are inside
documents="$(powershell.exe -NoProfile -Command "[Environment]::GetFolderPath('MyDocuments')" | tr -d '\r')"
"$built/examples/vst3_presets.exe" "$documents\\VST3 Presets" >/dev/null
echo "Installed $name (VST3, CLAP, the editor and the presets) in $folder"
