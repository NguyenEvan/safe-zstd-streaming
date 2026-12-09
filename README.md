# Safe Rust Wrapper for Zstd Streaming

## Zstd and the wrapper

Zstd compresses data so it takes up less space and you can still get the original bytes back. With streaming, you can read a log a chunk at a time and start compressing it before you've read the whole thing. The chunks can all go into one frame, which is the complete compressed unit.

I wrapped the streaming encoder and decoder from Zstd 1.6.0. Each `Encoder` and `Decoder` handles one frame. The wrapper owns the C context, which is the state Zstd keeps between calls. I also added dictionary support and limits on how much history the decoder can use and how much output it can produce.

## Quick start

I built and tested this on Windows with MSVC. The build uses CMake to compile Zstd and bindgen to generate private declarations from its header. [Build setup and tool commands](verification/README.md)

```powershell
cargo test --locked -- --include-ignored
py compile_fail.py
```

Here's a small round trip. `push` appends whatever output is ready, and `encoder.finish()` writes the end of the frame.

```rust
use zstd_streaming::{Decoder, Encoder};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut frame = Vec::new();
    let mut encoder = Encoder::new()?;
    encoder.push(b"first line\n", &mut frame)?;
    encoder.push(b"second line\n", &mut frame)?;
    encoder.finish(&mut frame)?;

    let mut decoded = Vec::new();
    let mut decoder = Decoder::new()?;
    for chunk in frame.chunks(8) {
        decoder.push(chunk, &mut decoded)?;
    }
    decoder.finish(&mut decoded)?;
    assert_eq!(decoded, b"first line\nsecond line\n");
    Ok(())
}
```

`frame.chunks(8)` borrows the compressed bytes in slices of up to eight bytes. I picked eight so this tiny example feeds the decoder in several calls. When reading a file, each chunk can be whatever bytes came back from a read.

`decoder.finish()` means I've given it all the compressed bytes I have. If `push()` already reached the end of the frame, `finish()` succeeds right away. Otherwise it gives Zstd empty input to collect any output still buffered. If the frame still needs input, it returns `TruncatedFrame`.

### Decoder limits and dictionaries

`Decoder::with_window_log_max(21, None)` limits the history window to 2 MiB (`2^21` bytes). The window is how far back the frame can ask the decoder to look. `None` is for a decoder without a dictionary. `with_output_limit(1024 * 1024)` limits the total decoded bytes appended for the frame to 1 MiB, including output from earlier calls.

A Zstd dictionary gives the encoder some patterns it can use right away. If a lot of small logs contain `path=/health`, Zstd can refer to those bytes in the dictionary. The decoder needs the same dictionary to fill them back in. `tests/data/sample-logs.dict` is a 1 KiB dictionary trained on synthetic request logs. It has ID `44123`, decoding tables, and bits of those logs such as `status=200` and `path=/health`.

To make your own, put a bunch of small, similar log files in `samples` and run this. Load `my-logs.dict` wherever the example loads `sample-logs.dict`. [Zstd CLI dictionary guide](https://github.com/meta/zstd/blob/v1.6.0/programs/README.md#dictionary-builder-in-command-line-interface)

```powershell
zstd --train -r samples --maxdict=1024 -o my-logs.dict
```

`Decoder::with_dictionary(&bytes)` loads the dictionary with the default window limit. To set a specific limit, pass `Some(&bytes)` to `Decoder::with_window_log_max()` when you create the decoder. In the round trip above, use this setup for a dictionary and both limits.

```rust
use zstd_streaming::CompressionDictionary;

let bytes = std::fs::read("tests/data/sample-logs.dict")?;
let dictionary = CompressionDictionary::new(&bytes)?;
let mut encoder = Encoder::with_dictionary(&dictionary)?;
let mut decoder = Decoder::with_window_log_max(21, Some(&bytes))?
    .with_output_limit(1024 * 1024)?;
```

The encoder borrows the prepared dictionary, so you can use `&dictionary` again for the next frame. The decoder copies the matching bytes during setup.

### How the decoder limits work

`OutputBudget::append()` uses `checked_add()` to add the next batch's size to the total decoded so far. With a cap set, an overflow or a total above the cap returns `OutputLimitExceeded` before copying that batch.

`Decoder::with_window_log_max()` sets Zstd's history limit. If a whole frame arrives in one C call and the decoded bytes fit in scratch, Zstd can take a shortcut that finishes before the streaming window check. With a window cap, if the first chunk is longer than four bytes, I send the first four bytes in a separate C call. Those bytes are just the frame's marker, so Zstd starts with an incomplete header. When the rest of the header arrives, Zstd takes the streaming path and checks the window. Both C calls can happen inside the same Rust `push()`.

## Safety arguments

The raw bindings and pointers are private. I use Zstd's default blocking, buffered mode and rely on the contracts for `ZSTD_compressStream2()` and `ZSTD_decompressStream()` in `zstd.h`.

### Context ownership and recovery

#### Hazard

Two owners could free the same context twice. A Zstd streaming error can also leave a context in an undefined state. Calling `ZSTD_compressStream2()` or `ZSTD_decompressStream()` again on that context can cause undefined behavior even while its memory is still allocated.

#### Invariant

Each live context has one Rust owner. `Encoder.context` is either `None` or holds a live `CompressionContext`. `Decoder.state` holds a live `DecompressionContext` in `Reading`, or has no context in `Complete` or `None`. Every context available for another streaming call has passed setup and has had no streaming error. `Complete` means Zstd returned zero at the end of the frame.

#### Establish

`CompressionContext::new()` and `DecompressionContext::new()` check the fresh C pointer for null and wrap it in a Rust owner. Any error during setup drops that owner before returning.

#### Maintain

`Encoder::push()` and `Decoder::push()` use `run_chunk()` to take the owner out before streaming. They put back a state only on success. An early `?` or panic after the take drops the local owner and leaves the slot empty. A retry returns `ContextUnavailable` before reaching C. A panic before the take leaves the owner in place. The decoder records `Complete` after a successful end and reports `TrailingData` if more bytes arrive.

`Encoder::finish()` repeats `ZSTD_e_end` until Zstd returns zero. `Decoder::finish()` returns `TruncatedFrame` if the frame still needs input after draining at EOF. Both `finish(self)` methods consume the wrapper. The owner frees its context once on success, error, or panic. `mem::forget()` can leak it. The pointer remains private, and the blocking calls finish their work before returning.

### Buffer bounds

#### Hazard

If a pointer and size describe more memory than the buffer has, C can read or write past the end. A returned position outside a slice would also make Rust panic when I try to use it as an index.

#### Invariant

Each C call borrows its context exclusively and gets a readable input buffer and a separate writable scratch buffer. Both stay live for the call. The sizes match the slices, and Rust only slices with positions that satisfy `pos <= size`.

#### Establish

`compress_step()` and `decompress_step()` take each size from its slice, and each nonempty buffer's pointer comes from that same slice. Empty input has size zero. Both positions start at zero, and scratch has room for output.

#### Maintain

`compress_step()` and `decompress_step()` each make one call to Zstd. They use `ZSTD_isError()` to check whether the call failed. On success, `source.pos` tells us how many input bytes C read, and `destination.pos` tells us how many output bytes it wrote. `BufferRanges::checked()` checks both counts against their actual slice lengths.

The loop gives the next C call the unread part of the input. After a successful call, Rust copies just the written part of scratch into the caller's vector. If a later call fails, the bytes already appended stay in the vector.

### Dictionary lifetime

#### Hazard

`ZSTD_CCtx_refCDict()` leaves C with a pointer to a prepared dictionary. If the dictionary gets freed while the encoder still needs it, the next call can read freed memory.

#### Invariant

`CompressionDictionary` owns the `CDict`. Every `CompressionContext` that can use that pointer borrows the exact `CompressionDictionary` that owns it. The borrow lasts through context cleanup. A `DecompressionContext` that loads a dictionary owns the copy Zstd made.

#### Establish

`CompressionDictionary::new()` calls `ZSTD_createCDict()` to prepare a copy of the bytes and checks for null. `Encoder::with_dictionary()` stores the borrow in `CompressionContext` before passing that dictionary's pointer to `ZSTD_CCtx_refCDict()`. `DecompressionContext::load_dictionary()` calls `ZSTD_DCtx_loadDictionary()` to copy the bytes. The constructors check the result before returning.

#### Maintain

The encoder moves the context and its borrow together. Rust rejects dropping the dictionary while it is still needed, and `CompressionContext::drop()` frees the context while the borrow is live. A failed `push()` drops that same context. Another encoder can borrow the same prepared dictionary while owning a separate context. The decoder can use its copy after the original bytes have been dropped.

## H-I-E-M - Verus

### Context recovery

| HIEM | Verus |
|---|---|
| Hazard | `Encoder::push()` or `Decoder::push()` uses a context again after Zstd reports a streaming error. |
| Invariant | A `Some` slot holds a state from successful setup or a successful streaming operation. The slot is `None` while the operation owns the state. |
| Establish | `Encoder` and `Decoder` start with `Some` after setup succeeds. Both use `run_chunk()`, which empties the slot with `slot.take()` before running the operation. |
| Maintain | If `*old(slot)` is `Some(state)`, `run_chunk()` requires `call_requires(operation, (state,))`. It ensures `*final(slot) is None` on `Err`. On `Ok`, `*final(slot)` is `Some(next)` and `call_ensures` connects `next` to the operation's `Ok(next)` from the old state. |
| Sufficient | If `*old(slot) is None`, `run_chunk()` returns `Err(unavailable)` before running the operation. After a streaming error, a retry gets `ContextUnavailable` before reaching Zstd. |

## Evaluation

I took the H-I-E-M and the Miri, Kani, and Verus checks from Lecture 22 (slides 20 and 35). I used them to check the buffer sizes and context state that my unsafe calls depend on.

### Compile-fail checks

I used a `compile_fail.py` script like in HW5. It checks that Rust rejects trying to drop an encoder after moving it, using an encoder or decoder after `finish()`, and dropping a dictionary while an encoder can still use it. All four examples gave the expected compiler errors.

### Miri

Miri runs Rust tests and looks for undefined behavior during the run, like use-after-free or invalid borrows. I ran four Rust-only tests on `BufferRanges::checked()` and `run_chunk()`. One test panics after `run_chunk()` takes a test owner. It checks that the owner drops once and a retry still finds an empty slot. All four passed.

### Kani

Kani checks the assertions in a small test for every input within the test's bounds. I used it on `BufferRanges::checked()` since C reports how many bytes it read and wrote, and my wrapper uses those counts as slice bounds. I gave Kani arbitrary `usize` lengths and positions. It checked that accepted ranges stay in bounds and oversized positions are rejected. Kani reported 0 of 84 checks failed.

### Verus

Verus checks that the Rust function satisfies the conditions I wrote for it. I used it on `run_chunk()` to check that an error leaves the slot empty and only a successful call can put a state back. That is how I prevent a second streaming call on a failed context. Verus reported 1 verified, 0 errors. This proof covers the Rust function's return paths. The native tests exercise the C calls.

### BorrowSanitizer

I included BorrowSanitizer as a stretch goal because it can check borrowing rules as instrumented Rust and C access the same memory. The Linux Docker setup was unavailable, so that run is still pending.

### Native tests and interoperability

31 native tests passed. I tested round trips with input chunks and output buffers as small as one byte. I also tested malformed and truncated frames, a bad checksum after some output came back, a wrong dictionary ID, and both decoder limits. In the error tests I checked that a failed stream rejects a retry.

I tested with the official `zstd` CLI both ways. It decodes a frame from my encoder, and my decoder reads a frame from the CLI. In both cases I checked that the decoded bytes matched the input. I did the same cross-check with the Rust `zstd` crate.

### Performance vs the `zstd` crate

I used the Rust `zstd` 0.13.3 crate and linked both wrappers to the same Zstd 1.6.0 library. I compressed one 3.9 MB synthetic log in 4 KiB chunks at the default level. I used release builds, one thread, and 21 samples per encoder for each run. Both produced 121,297 bytes. My wrapper had the lower median in one of the three runs, and the medians were within 1 ms of each other in every run.

My encoder takes `&mut Vec<u8>` on each call. The `zstd` crate takes a `Write` sink when you create its encoder and gives the sink back from `finish()`. [Commands and full results](verification/README.md#streaming-comparison)
