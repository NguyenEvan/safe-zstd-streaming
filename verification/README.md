# Evaluation

## Native tests

Use the x86-64 Windows MSVC Rust toolchain with CMake and libclang available. The build expects the Zstd v1.6.0 source beside the project at `../zstd-1.6.0`. [Upstream release](https://github.com/meta/zstd/releases/tag/v1.6.0)

From the project root, run this if you need the source checkout.

```powershell
git clone --depth 1 --branch v1.6.0 https://github.com/meta/zstd.git ../zstd-1.6.0
```

Run the tests from the project root with the official `zstd` CLI and Python launcher on `PATH`.

```powershell
cargo test --locked -- --include-ignored
py compile_fail.py
```

The full suite passed 31 tests and four compile-fail checks. The new streaming tests use input chunks of 1, 17, and 4,096 bytes with output buffers of 1, 64, and 4,096 bytes. The encoder and decoder each use their production loop for these tests. The checksum test receives decoded bytes and then feeds in the four-byte checksum with one byte changed. It checks that the earlier output stays intact and the failed decoder rejects a retry. The unwind test forces a panic after the decoder takes ownership of its native context and checks that the decoder stays unavailable.

## Rust verification

```powershell
cargo test --locked --manifest-path verification/Cargo.toml --target-dir target/verification
cargo +nightly miri test --locked --manifest-path verification/Cargo.toml --target x86_64-unknown-linux-gnu --target-dir target/verification
verus --crate-type=lib src/context_slot.rs --no-cheating
```

The four Rust-only tests pass normally and under Miri 0.1.0 on nightly `3839a756d1`. They use the production buffer range check and the same `run_chunk` function as the encoder and decoder. A test owner records exactly one drop when the operation unwinds. An error and an unwind both leave the slot empty and block retries. The harness has no C code.

In Ubuntu WSL, run from the project root. The first line adds the Rustup-installed commands to this shell's `PATH`.

```bash
source ~/.cargo/env
cargo kani --manifest-path verification/Cargo.toml --tests --harness native_positions_produce_in_bounds_ranges --target-dir target/verification-kani --output-format terse
```

Kani 0.68.0 with CBMC 6.11.0 reported 0 of 84 checks failed. The harness supplies arbitrary 64-bit lengths and positions to the production range check and checks both successful and rejected inputs.

Verus `0.2026.10.26.d17fbd0` reported 1 verified and 0 errors on `src/context_slot.rs`. Both wrappers execute this function to take a context state, run the streaming work, and decide whether to restore it. Its contracts establish that an error leaves the slot empty, an initially empty slot returns the unavailable error, and a success installs a state from a successful operation. The proof uses the standard-library specification for `Option::take`. The calls into Zstd sit inside the operation passed to `run_chunk`, so we rely on Zstd's contracts and the native tests for that work.

The allocation failure paths were reviewed by tracing ownership. The wrappers expose no shared atomic protocol for Loom to explore. BorrowSanitizer remains open because the Linux Docker daemon and Ubuntu integration were unavailable on this machine. [BorrowSanitizer setup](https://borrowsanitizer.com/setup.html)

## Streaming comparison

Run from the project root with `pkg-config` on `PATH`.

```powershell
powershell.exe -NoProfile -File verification/run-comparison.ps1
```

The Windows runner points `zstd` 0.13.3 at the same Zstd 1.6.0 static archive used by the project wrapper in the comparison build. Both wrappers decode each other's frames byte for byte. The comparison uses one 3,911,018-byte synthetic log in a single frame, 4 KiB input chunks, the default compression level, one thread, and release builds. Each run alternates the two encoders and reports the median of 21 samples per encoder. The elapsed time includes context construction and frame completion. Each implementation uses its usual internal buffering.

| Run | Project wrapper median | `zstd` 0.13.3 median |
| --- | ---: | ---: |
| 1 | 31.37 ms | 30.51 ms |
| 2 | 25.03 ms | 25.13 ms |
| 3 | 24.70 ms | 24.64 ms |

Both encoders produced 121,297 compressed bytes in each run. Which encoder had the lower median varied across the runs. The numbers describe this workload on this machine.

Both encoders consume themselves at `finish`. Our wrapper takes the caller's `Vec<u8>` on each call. The `zstd` crate owns a `Write` sink while encoding and returns it from `finish`. [Reference encoder API](https://docs.rs/zstd/0.13.3/zstd/stream/write/struct.Encoder.html#method.finish)
