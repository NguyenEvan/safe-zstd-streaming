use super::{EncodeError, Encoder};
use crate::{CompressionDictionary, ffi};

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
