# Reference harness

Runs the unmodified DSP code of ZL Equalizer 2 at the pinned commit, so that Tonal Alloy is compared with what that code does and not with what we think it does.

You need `git`, `bash` and [Zig](https://ziglang.org), which serves as a C++ compiler. The golden files were made with Zig 0.17.0 on Windows.

From the repository root:

```sh
bash tools/reference-harness/build.sh target/reference
H=target/reference/harness.exe

$H coeffs > crates/design/tests/golden/coefficients.txt
$H parallel > crates/design/tests/golden/parallel.txt
$H partial > crates/design/tests/golden/partial.txt
$H audio > crates/dsp/tests/golden/audio.txt

mkdir -p target/reference/transitions
$H transitions target/reference/transitions
cargo run --release -p tonal-alloy-dsp --example transitions target/reference/transitions

target/reference/harness-bench.exe bench
```

There are two programs. `harness.exe` is built without fused multiply-add, like the Rust code, and writes the golden files. `harness-bench.exe` is built for speed on the present machine.

To compare with another upstream version, change `ZLEQ_COMMIT` in `build.sh`.
