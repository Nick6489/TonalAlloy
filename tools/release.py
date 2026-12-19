# SPDX-License-Identifier: AGPL-3.0-only
"""Builds everything that an installer needs, checks it, and puts it into target/dist.

Usage, on Windows, from anywhere: python tools/release.py
It needs what the editor needs: Rust, and the C++ tools of Visual Studio with CMake.
"""

import ctypes
import glob
import json
import os
import shutil
import struct
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUILT = ROOT / "target" / "release"
DIST = ROOT / "target" / "dist"
NAME = "Tonal Alloy"
TARGET = "x86_64-pc-windows-msvc"

# C++ libraries inside the editor. Prism lists its own parts.
WX = {
    "wxWidgets": "docs/licence.txt",
    "GNU Library General Public License, for wxWidgets": "docs/lgpl.txt",
    "Expat": "src/expat/expat/COPYING",
    "libpng": "src/png/LICENSE",
    "zlib": "src/zlib/LICENSE",
    "NanoSVG": "3rdparty/nanosvg/LICENSE.txt",
}
PRISM = ["concurrentqueue", "dr_wav", "fmt", "highway", "moderncom", "nvdaController", "nvgt", "simdutf"]
# Crates that were published without the text of their license
MIT = """MIT License

Copyright (c) {}

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and \
associated documentation files (the "Software"), to deal in the Software without restriction, \
including without limitation the rights to use, copy, modify, merge, publish, distribute, \
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is \
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or \
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT \
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND \
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, \
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT \
OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
"""


def need(is_so, problem):
    if not is_so:
        sys.exit(f"STOPPED: {problem}")


def cargo(*arguments):
    subprocess.run(["cargo", *arguments], cwd=ROOT, check=True)


def find_cmake():
    """Visual Studio has CMake, but does not put it on the path."""
    if not shutil.which("cmake"):
        tail = r"\Microsoft Visual Studio\*\*\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin"
        for base in ("ProgramFiles", "ProgramFiles(x86)"):
            for folder in glob.glob(os.environ.get(base, "") + tail):
                os.environ["PATH"] += os.pathsep + folder


def imports(path):
    """The libraries that a program file needs, from its import table."""
    data = path.read_bytes()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    count, size = struct.unpack_from("<H", data, pe + 6)[0], struct.unpack_from("<H", data, pe + 20)[0]
    sections = [struct.unpack_from("<8sIIII", data, pe + 24 + size + 40 * i) for i in range(count)]

    def at(address):
        for _, length, start, raw, offset in sections:
            if start <= address < start + max(length, raw):
                return address - start + offset
        sys.exit(f"STOPPED: {path.name} has an address outside its sections")

    found = set()
    # the table of imports, and that of imports that load later
    for entry, step, name in ((1, 20, 12), (13, 32, 4)):
        address = struct.unpack_from("<I", data, pe + 24 + 112 + 8 * entry)[0]
        place = at(address) if address else None
        while place and struct.unpack_from("<I", data, place + name)[0]:
            text = at(struct.unpack_from("<I", data, place + name)[0])
            found.add(data[text : data.index(b"\0", text)].decode().lower())
            place += step
    return found


def version_of(path, key):
    """One of the texts that Windows shows as the details of a file."""
    api = ctypes.WinDLL("version")
    size = api.GetFileVersionInfoSizeW(str(path), None)
    need(size, f"{path.name} has no version information")
    block = ctypes.create_string_buffer(size)
    api.GetFileVersionInfoW(str(path), 0, size, block)
    text, length = ctypes.c_wchar_p(), ctypes.c_uint()
    api.VerQueryValueW(block, rf"\StringFileInfo\040904B0\{key}", ctypes.byref(text), ctypes.byref(length))
    return text.value


def crates():
    """All crates that end up in the plugin or the editor, without those that only help to build."""
    out = subprocess.run(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET],
        cwd=ROOT, check=True, capture_output=True,
    ).stdout
    data = json.loads(out)
    packages = {p["id"]: p for p in data["packages"]}
    nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
    ours = ("tonal-alloy-plugin", "tonal-alloy-editor")
    todo = [i for i, p in packages.items() if p["name"] in ours]
    seen = set(todo)
    while todo:
        for dep in nodes[todo.pop()]["deps"]:
            package = packages[dep["pkg"]]
            is_used = any(k["kind"] is None for k in dep["dep_kinds"])
            is_macro = any("proc-macro" in t["kind"] for t in package["targets"])
            if is_used and not is_macro and dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                todo.append(dep["pkg"])
    found = [packages[i] for i in seen if not packages[i]["name"].startswith("tonal-alloy")]
    return sorted(found, key=lambda p: (p["name"], p["version"]))


def read(path):
    """A text. Some old licenses are not in Unicode."""
    data = path.read_bytes()
    try:
        return data.decode("utf-8-sig").replace("\r\n", "\n")
    except UnicodeDecodeError:
        return data.decode("cp1252").replace("\r\n", "\n")


def license_texts(package):
    folder = Path(package["manifest_path"]).parent
    names = ("licen", "copying", "unlicense", "notice")
    files = sorted(f for f in folder.iterdir() if f.is_file() and f.name.lower().startswith(names))
    # where there is a choice, MIT
    chosen = [f for f in files if "mit" in f.name.lower()] or files
    if chosen:
        return [read(f) for f in chosen]
    need("MIT" in (package["license"] or ""), f"{package['name']} has no license text")
    holders = [a.split(" <")[0] for a in package["authors"]]
    return [MIT.format(", ".join(holders) or f"the authors of {package['repository']}")]


def notices():
    parts = []
    packages = crates()
    for package in packages:
        head = f"{package['name']} {package['version']}\nLicense: {package['license']}\n{package['repository'] or ''}"
        parts.append((head.strip(), "\n\n".join(license_texts(package))))
    for name, file in WX.items():
        path = BUILT / "wxWidgets" / file
        need(path.is_file(), f"the license of {name} is not at {path}")
        parts.append((f"{name}\nhttps://github.com/wxWidgets/wxWidgets", read(path)))
    prism = next(Path(p["manifest_path"]).parent / "prism" for p in packages if p["name"] == "prism-sys")
    source = next(p for p in packages if p["name"] == "prism-sys")
    head = (
        "Prism\nLicense: MPL-2.0. The source code of exactly this version is at\n"
        f"https://crates.io/crates/prism-sys/{source['version']}"
    )
    parts.append((head, read(prism / "LICENSE")))
    for name in PRISM:
        files = [f for f in sorted((prism / "LICENSES" / name).rglob("*")) if f.is_file()]
        need(files, f"Prism has no license for {name}")
        parts.append((f"{name}, in Prism", "\n\n".join(read(f) for f in files)))
    rust = "the Rust Project contributors"
    parts.append(("The standard library of Rust\nLicense: MIT OR Apache-2.0\nhttps://github.com/rust-lang/rust", MIT.format(rust)))
    line = "=" * 78
    text = (
        f"{NAME} contains the following software of others. {NAME} itself is under the license in\n"
        "LICENSE.txt, and ATTRIBUTION.md says which of its parts are derived from ZL Equalizer 2.\n"
    )
    for head, body in parts:
        text += f"\n{line}\n{head}\n{line}\n\n{body.strip()}\n"
    return text, len(parts)


def main():
    find_cmake()
    cargo("build", "--release", "--locked", "-p", "tonal-alloy-plugin", "-p", "tonal-alloy-editor")
    # on its own, or it would build the plugin once more in another way
    cargo("build", "--release", "--locked", "-p", "tonal-alloy-plugin", "--example", "vst3_presets")

    shutil.rmtree(DIST, ignore_errors=True)
    bundle = DIST / "VST3" / f"{NAME}.vst3" / "Contents" / "x86_64-win"
    for folder in (bundle, DIST / "CLAP", DIST / "JAWS"):
        folder.mkdir(parents=True)
    library, editor = BUILT / "tonal_alloy_plugin.dll", DIST / f"{NAME} Editor.exe"
    shutil.copy(library, bundle / f"{NAME}.vst3")
    shutil.copy(library, DIST / "CLAP" / f"{NAME}.clap")
    shutil.copy(BUILT / "tonal-alloy-editor.exe", editor)
    shutil.copy(ROOT / "jaws" / f"{NAME} Editor.jss", DIST / "JAWS")
    shutil.copy(ROOT / "LICENSE.md", DIST / "LICENSE.txt")
    shutil.copy(ROOT / "ATTRIBUTION.md", DIST)
    shutil.copy(ROOT / "installer" / "product.toml", DIST)
    presets = BUILT / "examples" / "vst3_presets.exe"
    subprocess.run([presets, DIST / "VST3 Presets"], check=True, stdout=subprocess.DEVNULL)
    text, count = notices()
    (DIST / "THIRD-PARTY-NOTICES.txt").write_text(text, "utf-8")

    version = tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8"))["workspace"]["package"]["version"]
    product = tomllib.loads((DIST / "product.toml").read_text("utf-8"))
    for path in (bundle / f"{NAME}.vst3", DIST / "CLAP" / f"{NAME}.clap", editor):
        found = version_of(path, "ProductVersion")
        need(found == version, f"{path.name} is version {found} and not {version}")
        need(version_of(path, "CompanyName") == product["product"]["publisher"], f"{path.name} has another publisher")
        # a clean Windows has the universal runtime, but not these
        runtime = [d for d in imports(path) if d.startswith(("vcruntime", "msvcp", "concrt", "vcomp"))]
        need(not runtime, f"{path.name} needs the Visual C++ runtime: {', '.join(runtime)}")
    patterns = [f for part in (product["editor"], product["documents"], product["presets"], *product["plugins"]) for f in part["files"]]
    for pattern in [*patterns, product["jaws"]["script"]]:
        need(glob.glob(str(DIST / pattern)), f"nothing is called {pattern}")
    print(f"{NAME} {version} is in {DIST}, with the notices of {count} parts of others")


main()
