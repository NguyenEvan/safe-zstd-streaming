use super::{DecodeError, Decoder, DecoderState, OutputBudget};
use crate::Encoder;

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
    assert!(matches!(failed.state, DecoderState::Unavailable));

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
