use std::ops::Range;

pub(crate) struct BufferRanges {
    pub(crate) remaining_input: Range<usize>,
    pub(crate) written_output: Range<usize>,
}

impl BufferRanges {
    pub(crate) fn checked(
        input_len: usize,
        consumed: usize,
        output_len: usize,
        written: usize,
    ) -> Option<Self> {
        if consumed > input_len || written > output_len {
            return None;
        }
        Some(Self {
            remaining_input: consumed..input_len,
            written_output: 0..written,
        })
    }
}
