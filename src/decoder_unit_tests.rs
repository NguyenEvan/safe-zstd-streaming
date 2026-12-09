use super::{DecodeError, Decoder, OutputBudget};
use crate::Encoder;
use std::panic::{AssertUnwindSafe, catch_unwind};

// Made by piping 16,384 copies of the sample line into Zstd CLI 1.5.6 with --check -c.
const CHECKSUMMED_FRAME: &[u8] = include_bytes!("../tests/data/log-with-checksum.zst");
const LOG_LINE: &[u8] = b"repeated log line\n";

// Checks that a one-byte scratch buffer drains the full frame across repeated native calls.
#[test]
fn decompression_round_trips_with_small_scratch_buffers() {
    let expected = LOG_LINE.repeat(16_384);
    for (chunk_size, scratch_size) in [(1, 1), (17, 64), (4096, 4096)] {
        let mut decoder = Decoder::new()
            .expect("allocate decoder")
            .with_output_limit(expected.len() as u64)
            .expect("set an exact output limit");
        let mut scratch = vec![0; scratch_size];
        let mut output = Vec::new();
        for chunk in CHECKSUMMED_FRAME.chunks(chunk_size) {
            decoder
                .push_with_scratch(chunk, &mut output, &mut scratch)
                .expect("decode with limited scratch space");
        }
        decoder
            .finish_with_scratch(&mut output, &mut scratch)
            .expect("finish with limited scratch space");
        assert_eq!(
            output, expected,
            "chunk {chunk_size}, scratch {scratch_size}"
        );
    }
}

// Checks that a corrupt final checksum preserves earlier output and retires the context.
#[test]
fn checksum_failure_preserves_earlier_output_and_blocks_retry() {
    let expected = LOG_LINE.repeat(16_384);
    let (body, trailer) = CHECKSUMMED_FRAME.split_at(CHECKSUMMED_FRAME.len() - 4);
    let mut damaged_checksum: [u8; 4] = trailer.try_into().expect("four-byte checksum");
    damaged_checksum[0] ^= 1;

    let mut decoder = Decoder::new().expect("allocate decoder");
    let mut output = Vec::new();
    decoder
        .push(body, &mut output)
        .expect("decode before checksum");
    assert!(!output.is_empty() && expected.starts_with(&output));
    let delivered = output.len();
    assert!(matches!(
        decoder.push(&damaged_checksum, &mut output),
        Err(DecodeError::Zstd(_))
    ));
    assert_eq!(output, expected[..delivered]);
    assert!(decoder.state.is_none());
    assert!(matches!(
        decoder.push(CHECKSUMMED_FRAME, &mut output),
        Err(DecodeError::ContextUnavailable)
    ));
}

// Forces a panic after the decoder takes the context and checks that retry stays blocked.
#[test]
fn unwind_during_push_retires_the_decoder() {
    let mut decoder = Decoder::new().expect("allocate decoder");
    let mut output = Vec::new();
    let result = catch_unwind(AssertUnwindSafe(|| {
        decoder.push_with_scratch(CHECKSUMMED_FRAME, &mut output, &mut [])
    }));
    assert!(result.is_err());
    assert!(output.is_empty());
    assert!(decoder.state.is_none());
    assert!(matches!(
        decoder.push(CHECKSUMMED_FRAME, &mut output),
        Err(DecodeError::ContextUnavailable)
    ));
}

// Checks that a native error blocks retries and leaves a separate decoder usable.
#[test]
fn a_native_error_retires_only_the_failed_decoder() {
    let mut failed = Decoder::new().expect("allocate first decoder");
    let mut healthy = Decoder::new().expect("allocate second decoder");

    let mut output = Vec::new();
    assert!(matches!(
        failed.push(&[0; 8], &mut output),
        Err(DecodeError::Zstd(_))
    ));
    // Stop at the assertion if the failed native context remained reachable.
    assert!(failed.state.is_none());

    let input = b"valid input";
    let mut frame = Vec::new();
    let mut encoder = Encoder::new().expect("allocate encoder");
    encoder.push(input, &mut frame).expect("encode input");
    encoder.finish(&mut frame).expect("finish encoding");
    assert!(matches!(
        failed.push(&frame, &mut output),
        Err(DecodeError::ContextUnavailable)
    ));

    let mut recovered = Vec::new();
    healthy
        .push(&frame, &mut recovered)
        .expect("decode with separate context");
    healthy.finish(&mut recovered).expect("finish decoding");
    assert_eq!(recovered, input);
}

// Checks that overflowing a capped byte count rejects the batch without writing it.
#[test]
fn output_count_overflow_cannot_bypass_the_limit() {
    let mut budget = OutputBudget {
        written: Some(u64::MAX),
        limit: Some(u64::MAX),
    };
    let mut output = Vec::new();
    assert!(matches!(
        budget.append(b"a", &mut output),
        Err(DecodeError::OutputLimitExceeded { limit: u64::MAX })
    ));
    assert!(output.is_empty());
    assert_eq!(budget.written, Some(u64::MAX));
}
