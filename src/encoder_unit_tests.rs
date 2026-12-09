use super::{EncodeError, Encoder};
use crate::{CompressionDictionary, ffi};

// Checks native output backpressure during both push and finish with short scratch buffers.
#[test]
fn compression_round_trips_with_small_scratch_buffers() {
    let mut state = 0x1234_5678u32;
    let input: Vec<u8> = (0..136 * 1024)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect();

    for (chunk_size, scratch_size) in [(1, 1), (17, 64), (4096, 4096)] {
        let mut encoder = Encoder::new().expect("allocate encoder");
        let mut scratch = vec![0; scratch_size];
        let mut frame = Vec::new();
        for chunk in input.chunks(chunk_size) {
            encoder
                .push_with_scratch(chunk, &mut frame, &mut scratch)
                .expect("compress with limited scratch space");
        }
        let bytes_before_finish = frame.len();
        encoder
            .finish_with_scratch(&mut frame, &mut scratch)
            .expect("finish with limited scratch space");
        assert!(bytes_before_finish > scratch_size);
        assert!(frame.len() - bytes_before_finish > scratch_size);

        let mut decoder = crate::Decoder::new().expect("allocate decoder");
        let mut restored = Vec::new();
        decoder.push(&frame, &mut restored).expect("decode frame");
        decoder.finish(&mut restored).expect("finish frame");
        assert_eq!(
            restored, input,
            "chunk {chunk_size}, scratch {scratch_size}"
        );
    }
}

// Checks that an error after a successful chunk retires only the failing encoder sharing a dictionary.
#[test]
fn a_native_error_retires_only_the_failed_context() {
    let dictionary =
        CompressionDictionary::new(b"INFO request_id= status=200").expect("prepare dictionary");
    let mut failed = Encoder::with_dictionary(&dictionary).expect("allocate first encoder");
    let mut healthy = Encoder::with_dictionary(&dictionary).expect("allocate second encoder");
    let context = failed.context.as_mut().expect("fresh native context");
    // SAFETY: The test exclusively borrows a fresh context before streaming.
    // A mismatched input size is a documented Zstd error.
    let result = unsafe { ffi::ZSTD_CCtx_setPledgedSrcSize(context.context_ptr.as_ptr(), 1) };
    assert_eq!(result, 0, "setting the pledged input size failed");

    let mut output = Vec::new();
    failed
        .push(b"a", &mut output)
        .expect("accept the first chunk within the pledged size");

    // A later chunk exceeds the pledge and is large enough for Zstd to reject it during push.
    let input = vec![0; 256 * 1024];
    assert!(matches!(
        failed.push(&input, &mut output),
        Err(EncodeError::Zstd(_))
    ));

    // Check the slot before retrying so a regression stops at the assertion.
    assert!(failed.context.is_none(), "failed context remained callable");
    assert!(matches!(
        failed.push(b"retry", &mut output),
        Err(EncodeError::ContextUnavailable)
    ));

    let mut healthy_output = Vec::new();
    healthy
        .push(b"valid input", &mut healthy_output)
        .expect("push into second encoder");
    healthy
        .finish(&mut healthy_output)
        .expect("finish second encoder");
}
