#[path = "../src/buffers.rs"]
mod buffers;
#[cfg(test)]
#[path = "../src/context_slot.rs"]
mod context_slot;

use buffers::BufferRanges;
#[cfg(test)]
use context_slot::run_chunk;

// Checks the unread input and written output in partial, full, and empty cases.
#[test]
fn native_positions_select_the_expected_slices() {
    let input = b"abcdef";
    let output = b"xyz---";
    for consumed in 0..=input.len() {
        for written in 0..=output.len() {
            let ranges = BufferRanges::checked(input.len(), consumed, output.len(), written)
                .expect("in-bounds positions");
            assert_eq!(&input[ranges.remaining_input], &input[consumed..]);
            assert_eq!(&output[ranges.written_output], &output[..written]);
        }
    }
    let empty = BufferRanges::checked(0, 0, 0, 0).expect("empty buffers");
    assert!(empty.remaining_input.is_empty() && empty.written_output.is_empty());
}

// Checks that oversized positions fail even at the machine-sized integer boundary.
#[test]
fn out_of_bounds_positions_are_rejected() {
    assert!(BufferRanges::checked(6, 7, 6, 0).is_none());
    assert!(BufferRanges::checked(6, 0, 6, usize::MAX).is_none());
    let all = BufferRanges::checked(usize::MAX, 0, usize::MAX, usize::MAX).unwrap();
    assert_eq!(all.remaining_input.len(), usize::MAX);
    assert_eq!(all.written_output.len(), usize::MAX);
}

// Checks that success restores the context and failure prevents another invocation.
#[test]
fn a_successful_chunk_can_restore_its_context() {
    let mut slot = Some(7);
    assert_eq!(
        run_chunk(&mut slot, "unavailable", |context| Ok(context + 1)),
        Ok(())
    );
    assert_eq!(slot, Some(8));
    assert_eq!(
        run_chunk(&mut slot, "unavailable", |_| Err("stream failed")),
        Err("stream failed")
    );
    assert!(slot.is_none());
    assert_eq!(
        run_chunk(&mut slot, "unavailable", |_| panic!("called after failure")),
        Err("unavailable")
    );
}

// Checks that an owner held locally during a panic drops once and stays unavailable.
#[test]
fn an_unwind_cannot_restore_the_context() {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    struct Owner<'a>(&'a Cell<usize>);

    impl Drop for Owner<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    let drops = Cell::new(0);
    let mut slot = Some(Owner(&drops));
    let result = catch_unwind(AssertUnwindSafe(|| {
        run_chunk(&mut slot, "unavailable", |_context| {
            panic!("injected unwind")
        })
    }));
    assert!(result.is_err());
    assert_eq!(drops.get(), 1);
    assert_eq!(
        run_chunk(&mut slot, "unavailable", |_| panic!("called after unwind")),
        Err("unavailable")
    );
    drop(slot);
    assert_eq!(drops.get(), 1);
}

// Proves the production range check for arbitrary machine-sized capacities and positions.
#[cfg(kani)]
#[kani::proof]
fn native_positions_produce_in_bounds_ranges() {
    let input_len: usize = kani::any();
    let consumed: usize = kani::any();
    let output_len: usize = kani::any();
    let written: usize = kani::any();

    match BufferRanges::checked(input_len, consumed, output_len, written) {
        Some(ranges) => {
            assert_eq!(ranges.remaining_input.start, consumed);
            assert_eq!(ranges.remaining_input.end, input_len);
            assert!(ranges.remaining_input.start <= ranges.remaining_input.end);
            assert_eq!(ranges.written_output.start, 0);
            assert_eq!(ranges.written_output.end, written);
            assert!(ranges.written_output.end <= output_len);
            assert_eq!(
                input_len.checked_sub(consumed),
                Some(ranges.remaining_input.len())
            );
            assert_eq!(ranges.written_output.len(), written);
        }
        None => {
            assert!(consumed > input_len || written > output_len);
        }
    }
}
