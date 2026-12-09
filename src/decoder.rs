use super::dictionary::check_setup_result;
use super::{ContextAllocationError, DecompressionContext, DictionaryError};
use crate::ffi;
use std::{error::Error, fmt, mem, ptr};

const OUTPUT_BUFFER_SIZE: usize = 4096;

/// Decodes one Zstd frame from compressed chunks.
///
/// Call [`Self::finish`] at EOF to check that the entire frame was received.
/// Each method appends decoded bytes to the caller's output vector.
pub struct Decoder {
    state: DecoderState,
}

enum DecoderState {
    // Owns a live context ready for more compressed input.
    Reading(DecompressionContext),
    // The frame is complete and the decoder holds no context.
    Complete,
    // Temporary during a push and terminal after an error.
    Unavailable,
}

impl Decoder {
    /// Creates a decoder with a fresh decompression context.
    ///
    /// # Errors
    /// Returns [`ContextAllocationError`] if the native allocation fails.
    pub fn new() -> Result<Self, ContextAllocationError> {
        Ok(Self {
            state: DecoderState::Reading(DecompressionContext::new()?),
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
        let context = DecompressionContext::new().map_err(DictionaryError::ContextAllocation)?;
        let source = if bytes.is_empty() {
            ptr::null()
        } else {
            bytes.as_ptr().cast()
        };
        // SAFETY: The context is fresh and the slice is readable for this call.
        // Zstd copies the bytes and accepts a null pointer for a zero-size dict.
        let result = unsafe {
            ffi::ZSTD_DCtx_loadDictionary(context.context_ptr.as_ptr(), source, bytes.len())
        };
        check_setup_result(result)?;
        Ok(Self {
            state: DecoderState::Reading(context),
        })
    }

    /// Feeds a compressed chunk and appends the decoded bytes available so far.
    /// An empty chunk leaves the decoding state as it was.
    ///
    /// # Errors
    /// Returns an error for trailing bytes, a native decoding failure, or an
    /// unavailable decoder. After an error, use a fresh decoder to start again.
    /// Bytes decoded before the error remain in `output`.
    pub fn push(&mut self, input: &[u8], output: &mut Vec<u8>) -> Result<(), DecodeError> {
        if input.is_empty() {
            return match self.state {
                DecoderState::Unavailable => Err(DecodeError::ContextUnavailable),
                _ => Ok(()),
            };
        }

        // Keep the context local until every fallible step in this call succeeds.
        let mut context = match mem::replace(&mut self.state, DecoderState::Unavailable) {
            DecoderState::Reading(context) => context,
            DecoderState::Complete => return Err(DecodeError::TrailingData),
            DecoderState::Unavailable => return Err(DecodeError::ContextUnavailable),
        };

        self.state = match decode_available(&mut context, input, output)? {
            FrameProgress::NeedsInput => DecoderState::Reading(context),
            FrameProgress::Complete => DecoderState::Complete,
        };
        Ok(())
    }

    /// Declares EOF, drains available output, and checks for a complete frame.
    /// This consumes the decoder.
    ///
    /// # Errors
    /// Returns [`DecodeError::TruncatedFrame`] if the frame still needs input
    /// after draining. An unavailable decoder or native error also returns an error.
    pub fn finish(self, output: &mut Vec<u8>) -> Result<(), DecodeError> {
        match self.state {
            DecoderState::Reading(mut context) => {
                match decode_available(&mut context, &[], output)? {
                    FrameProgress::NeedsInput => Err(DecodeError::TruncatedFrame),
                    FrameProgress::Complete => Ok(()),
                }
            }
            DecoderState::Complete => Ok(()),
            DecoderState::Unavailable => Err(DecodeError::ContextUnavailable),
        }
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
) -> Result<FrameProgress, DecodeError> {
    let mut scratch = [0; OUTPUT_BUFFER_SIZE];
    loop {
        let progress = decompress_step(context, input, &mut scratch)?;
        output.extend_from_slice(&scratch[..progress.written]);
        input = &input[progress.consumed..];

        if progress.complete {
            return if input.is_empty() {
                Ok(FrameProgress::Complete)
            } else {
                Err(DecodeError::TrailingData)
            };
        }
        // With room left in scratch, Zstd delivered all output available so far.
        if input.is_empty() && progress.written < scratch.len() {
            return Ok(FrameProgress::NeedsInput);
        }
        if progress.consumed == 0 && progress.written == 0 {
            return Err(DecodeError::InvalidProgress);
        }
    }
}

struct Progress {
    consumed: usize,
    written: usize,
    complete: bool,
}

fn decompress_step(
    context: &mut DecompressionContext,
    input: &[u8],
    output: &mut [u8; OUTPUT_BUFFER_SIZE],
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
        return Err(DecodeError::Zstd(result));
    }
    if source.pos > input.len() || destination.pos > output.len() {
        return Err(DecodeError::InvalidProgress);
    }
    Ok(Progress {
        consumed: source.pos,
        written: destination.pos,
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
            Self::TruncatedFrame => f.write_str("input ended before the Zstd frame was complete"),
            Self::TrailingData => f.write_str("input contains bytes after the Zstd frame"),
            Self::InvalidProgress => f.write_str("Zstd reported invalid streaming progress"),
        }
    }
}

impl Error for DecodeError {}

#[cfg(test)]
#[path = "decoder_unit_tests.rs"]
mod tests;
