use super::CompressionContext;

// Checks that two live Rust owners hold distinct native allocations.
#[test]
fn live_contexts_have_distinct_pointers() {
    let first = CompressionContext::new(()).expect("first context allocation failed");
    let second = CompressionContext::new(()).expect("second context allocation failed");

    assert_ne!(
        first.context_ptr, second.context_ptr,
        "two Rust owners would try to free the same C allocation"
    );
}
