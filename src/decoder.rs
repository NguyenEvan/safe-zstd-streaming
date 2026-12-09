use super::dictionary::check_setup_result;
use super::{ContextAllocationError, DecompressionContext, DictionaryError};
use crate::buffers::BufferRanges;
use crate::context_slot::run_chunk;
use crate::ffi;
use std::{error::Error, fmt, mem, ptr};

const OUTPUT_BUFFER_SIZE: usize = 4096;
const FRAME_MAGIC_SIZE: usize = 4;

/// Decodes one Zstd frame from compressed chunks.
///
/// Call [`Self::finish`] at EOF to check that the entire frame was received.
/// Each method appends decoded bytes to the caller's output vector.
pub struct Decoder {
    // None means that a chunk is in progress or an error retired the decoder.
    state: Option<DecoderState>,
    split_first_input: bool,
    output_budget: OutputBudget,
}

enum DecoderState {
    Reading(DecompressionContext),
    Complete,
}

impl Decoder {
    /// Creates a decoder with a fresh decompression context.
    ///
    /// # Errors
    /// Returns [`ContextAllocationError`] if the native allocation fails.
    pub fn new() -> Result<Self, ContextAllocationError> {
        Ok(Self {
            state: Some(DecoderState::Reading(DecompressionContext::new()?)),
            split_first_input: false,
            output_budget: OutputBudget::new(),
        })
    }

    /// Creates a decoder with a copy of the supplied dictionary bytes.
    /// Supply the same bytes used to encode the frame. Zstd checks an advertised
    /// dictionary ID when present, and the caller selects the matching dictionary.
    ///
    /// # Errors
    /// Returns [`DictionaryError`] if allocating the context or loading the
    /// dictionary fails.
    pub fn with_dictionary(bytes: &[u8]) -> Result<Self, DictionaryError> {
        let mut context =
            DecompressionContext::new().map_err(DictionaryError::ContextAllocation)?;
        context.load_dictionary(bytes)?;
        Ok(Self {
            state: Some(DecoderState::Reading(context)),
            split_first_input: false,
            output_budget: OutputBudget::new(),
        })
    }

    /// Creates a decoder that rejects standard frames with a history window
    /// larger than `2^window_log_max` bytes. Zero uses Zstd's default maximum.
    /// If supplied, the dictionary bytes are copied during setup.
    ///
    /// # Errors
    /// Returns [`WindowLimitError`] if allocating the context, setting the
    /// window limit, or loading the supplied dictionary fails.
    pub fn with_window_log_max(
        window_log_max: i32,
        dictionary: Option<&[u8]>,
    ) -> Result<Self, WindowLimitError> {
        let mut context =
            DecompressionContext::new().map_err(WindowLimitError::ContextAllocation)?;
        // SAFETY: The context is fresh and exclusively owned. Zstd validates
        // the parameter value before using it.
        let result = unsafe {
            ffi::ZSTD_DCtx_setParameter(
                context.context_ptr.as_ptr(),
                ffi::ZSTD_dParameter_ZSTD_d_windowLogMax,
                window_log_max,
            )
        };
        // SAFETY: ZSTD_isError accepts the result of ZSTD_DCtx_setParameter.
        if unsafe { ffi::ZSTD_isError(result) } != 0 {
            return Err(WindowLimitError::InvalidWindowLog(window_log_max));
        }
        if let Some(bytes) = dictionary {
            context
                .load_dictionary(bytes)
                .map_err(WindowLimitError::Dictionary)?;
        }
        Ok(Self {
            state: Some(DecoderState::Reading(context)),
            split_first_input: true,
            output_budget: OutputBudget::new(),
        })
    }

    /// Sets a cap on the total decoded bytes appended for this frame.
    ///
    /// Bytes appended before setting the cap count toward it. A cap of zero
    /// permits a frame that decodes to zero bytes.
    ///
    /// # Errors
    /// Returns [`DecodeError::OutputLimitExceeded`] if the decoder has already
    /// appended more than `max_bytes`, or [`DecodeError::ContextUnavailable`]
    /// after an earlier decoding error. An error consumes the decoder.
    pub fn with_output_limit(mut self, max_bytes: u64) -> Result<Self, DecodeError> {
        if self.state.is_none() {
            return Err(DecodeError::ContextUnavailable);
        }
        OutputBudget::check_limit(self.output_budget.written, Some(max_bytes))?;
        self.output_budget.limit = Some(max_bytes);
        Ok(self)
    }

    /// Feeds a compressed chunk and appends the decoded bytes available so far.
    /// An empty chunk leaves the decoding state as it was.
    ///
    /// # Errors
    /// Returns an error for exceeding a limit, trailing bytes, a native decoding
    /// failure, or an unavailable decoder. Start again with a fresh decoder
    /// after an error.
    /// Bytes decoded before the error remain in `output`.
    pub fn push(&mut self, input: &[u8], output: &mut Vec<u8>) -> Result<(), DecodeError> {
        self.push_with_scratch(input, output, &mut [0; OUTPUT_BUFFER_SIZE])
    }

    fn push_with_scratch(
        &mut self,
        mut input: &[u8],
        output: &mut Vec<u8>,
        scratch: &mut [u8],
    ) -> Result<(), DecodeError> {
        if input.is_empty() {
            return self
                .state
                .as_ref()
                .map(|_| ())
                .ok_or(DecodeError::ContextUnavailable);
        }

        run_chunk(&mut self.state, DecodeError::ContextUnavailable, |state| {
            let DecoderState::Reading(mut context) = state else {
                return Err(DecodeError::TrailingData);
            };

            if mem::take(&mut self.split_first_input) && input.len() > FRAME_MAGIC_SIZE {
                // Completing the header in a later native call forces the buffered
                // path, where Zstd checks its configured window limit.
                let (prefix, rest) = input.split_at(FRAME_MAGIC_SIZE);
                if let FrameProgress::Complete = decode_available(
                    &mut context,
                    prefix,
                    output,
                    &mut self.output_budget,
                    scratch,
                )? {
                    return Err(DecodeError::TrailingData);
                }
                input = rest;
            }

            match decode_available(
                &mut context,
                input,
                output,
                &mut self.output_budget,
                scratch,
            )? {
                FrameProgress::NeedsInput => Ok(DecoderState::Reading(context)),
                FrameProgress::Complete => Ok(DecoderState::Complete),
            }
        })
    }

    /// Declares EOF, drains available output, and checks for a complete frame.
    /// This consumes the decoder.
    ///
    /// # Errors
    /// Returns [`DecodeError::TruncatedFrame`] if the frame still needs input
    /// after draining. It also returns an error if the output cap is exceeded,
    /// Zstd reports an error, or the decoder is unavailable.
    pub fn finish(self, output: &mut Vec<u8>) -> Result<(), DecodeError> {
        self.finish_with_scratch(output, &mut [0; OUTPUT_BUFFER_SIZE])
    }

    fn finish_with_scratch(
        mut self,
        output: &mut Vec<u8>,
        scratch: &mut [u8],
    ) -> Result<(), DecodeError> {
        match self.state {
            Some(DecoderState::Reading(mut context)) => {
                match decode_available(&mut context, &[], output, &mut self.output_budget, scratch)?
                {
                    FrameProgress::NeedsInput => Err(DecodeError::TruncatedFrame),
                    FrameProgress::Complete => Ok(()),
                }
            }
            Some(DecoderState::Complete) => Ok(()),
            None => Err(DecodeError::ContextUnavailable),
        }
    }
}

struct OutputBudget {
    // An unlimited decoder can write more than a u64 can count across batches.
    written: Option<u64>,
    limit: Option<u64>,
}

impl OutputBudget {
    fn new() -> Self {
        Self {
            written: Some(0),
            limit: None,
        }
    }

    fn check_limit(written: Option<u64>, limit: Option<u64>) -> Result<(), DecodeError> {
        if let Some(limit) = limit
            && written.is_none_or(|written| written > limit)
        {
            return Err(DecodeError::OutputLimitExceeded { limit });
        }
        Ok(())
    }

    fn append(&mut self, batch: &[u8], output: &mut Vec<u8>) -> Result<(), DecodeError> {
        let new_total = self
            .written
            .and_then(|written| written.checked_add(batch.len() as u64));
        Self::check_limit(new_total, self.limit)?;
        output.extend_from_slice(batch);
        self.written = new_total;
        Ok(())
    }
}

impl DecompressionContext {
    fn load_dictionary(&mut self, bytes: &[u8]) -> Result<(), DictionaryError> {
        let source = if bytes.is_empty() {
            ptr::null()
        } else {
            bytes.as_ptr().cast()
        };
        // SAFETY: Both constructors call this on a fresh, exclusively owned
        // context. Zstd copies the readable bytes and accepts null for size zero.
        let result = unsafe {
            ffi::ZSTD_DCtx_loadDictionary(self.context_ptr.as_ptr(), source, bytes.len())
        };
        check_setup_result(result)
    }
}

enum FrameProgress {
    NeedsInput,
    Complete,
}

fn decode_available(
    context: &mut DecompressionContext,
    mut input: &[u8],
    output: &mut Vec<u8>,
    output_budget: &mut OutputBudget,
    scratch: &mut [u8],
) -> Result<FrameProgress, DecodeError> {
    assert!(!scratch.is_empty(), "decompression scratch buffer is empty");
    loop {
        let progress = decompress_step(context, input, scratch)?;
        let consumed = progress.buffers.remaining_input.start;
        let written = &scratch[progress.buffers.written_output];
        output_budget.append(written, output)?;
        input = &input[progress.buffers.remaining_input];

        if progress.complete {
            return if input.is_empty() {
                Ok(FrameProgress::Complete)
            } else {
                Err(DecodeError::TrailingData)
            };
        }
        // With room left in scratch, Zstd delivered all output available so far.
        if input.is_empty() && written.len() < scratch.len() {
            return Ok(FrameProgress::NeedsInput);
        }
        if consumed == 0 && written.is_empty() {
            return Err(DecodeError::InvalidProgress);
        }
    }
}

struct Progress {
    buffers: BufferRanges,
    complete: bool,
}

fn decompress_step(
    context: &mut DecompressionContext,
    input: &[u8],
    output: &mut [u8],
) -> Result<Progress, DecodeError> {
    // For a zero-byte call, give C a real address for its pointer differences.
    let empty_input = 0u8;
    let mut source = ffi::ZSTD_inBuffer {
        src: if input.is_empty() {
            ptr::from_ref(&empty_input).cast()
        } else {
            input.as_ptr().cast()
        },
        size: input.len(),
        pos: 0,
    };
    let mut destination = ffi::ZSTD_outBuffer {
        dst: output.as_mut_ptr().cast(),
        size: output.len(),
        pos: 0,
    };

    // SAFETY: The context is live, exclusively borrowed, and has had no streaming
    // error or completed frame. Both descriptors start at zero and describe valid,
    // disjoint memory for the call. The default buffered mode uses native storage
    // for history, so caller buffers only need to live through this call.
    let result = unsafe {
        ffi::ZSTD_decompressStream(context.context_ptr.as_ptr(), &mut destination, &mut source)
    };
    // SAFETY: ZSTD_isError accepts the size_t returned by ZSTD_decompressStream.
    if unsafe { ffi::ZSTD_isError(result) } != 0 {
        // SAFETY: ZSTD_getErrorCode accepts the checked native result.
        let error = unsafe { ffi::ZSTD_getErrorCode(result) };
        if error == ffi::ZSTD_ErrorCode_ZSTD_error_frameParameter_windowTooLarge {
            return Err(DecodeError::WindowTooLarge);
        }
        return Err(DecodeError::Zstd(result));
    }
    let buffers = BufferRanges::checked(input.len(), source.pos, output.len(), destination.pos)
        .ok_or(DecodeError::InvalidProgress)?;
    Ok(Progress {
        buffers,
        complete: result == 0,
    })
}

/// An error while reading a Zstd frame.
#[derive(Debug)]
pub enum DecodeError {
    /// An earlier operation retired this decoder's context.
    ContextUnavailable,
    /// Zstd returned an error code from a streaming call.
    Zstd(usize),
    /// Zstd rejected the frame's history window as too large.
    WindowTooLarge,
    /// The frame would exceed its total decoded output limit.
    OutputLimitExceeded { limit: u64 },
    /// Input ended before a complete frame was decoded.
    TruncatedFrame,
    /// Bytes followed the decoder's single frame.
    TrailingData,
    /// Zstd reported invalid buffer positions or failed to make forward progress.
    InvalidProgress,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ContextUnavailable => f.write_str("the decoder context is unavailable"),
            Self::Zstd(code) => write!(f, "Zstd streaming decompression failed (code {code})"),
            Self::WindowTooLarge => f.write_str("the Zstd frame's history window is too large"),
            Self::OutputLimitExceeded { limit } => {
                write!(f, "decoded output exceeds the {limit}-byte limit")
            }
            Self::TruncatedFrame => f.write_str("input ended before the Zstd frame was complete"),
            Self::TrailingData => f.write_str("input contains bytes after the Zstd frame"),
            Self::InvalidProgress => f.write_str("Zstd reported invalid streaming progress"),
        }
    }
}

impl Error for DecodeError {}

/// An error constructing a decoder with a history window limit.
#[derive(Debug)]
pub enum WindowLimitError {
    /// Zstd could not allocate a decompression context.
    ContextAllocation(ContextAllocationError),
    /// Zstd rejected the requested window size exponent.
    InvalidWindowLog(i32),
    /// Zstd could not load the optional dictionary.
    Dictionary(DictionaryError),
}

impl fmt::Display for WindowLimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ContextAllocation(error) => error.fmt(f),
            Self::InvalidWindowLog(log) => write!(f, "Zstd rejected window log {log}"),
            Self::Dictionary(error) => error.fmt(f),
        }
    }
}

impl Error for WindowLimitError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::ContextAllocation(error) => Some(error),
            Self::InvalidWindowLog(_) => None,
            Self::Dictionary(error) => Some(error),
        }
    }
}

#[cfg(test)]
#[path = "decoder_unit_tests.rs"]
mod tests;
