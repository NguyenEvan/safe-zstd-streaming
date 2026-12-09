use super::dictionary::check_setup_result;
use super::{CompressionContext, CompressionDictionary, ContextAllocationError, DictionaryError};
use crate::buffers::BufferRanges;
use crate::context_slot::run_chunk;
use crate::ffi;
use std::{error::Error, fmt, ptr};

const OUTPUT_BUFFER_SIZE: usize = 4096;

/// Streams input into a single Zstd frame using the default compression settings.
///
/// Call [`Self::finish`] to write the end of the frame. Dropping an active encoder
/// abandons its frame and releases the native context.
pub struct Encoder<D = ()> {
    context: Option<CompressionContext<D>>,
}

impl Encoder {
    /// Creates an encoder with a fresh compression context.
    ///
    /// # Errors
    /// Returns [`ContextAllocationError`] if the native allocation fails.
    pub fn new() -> Result<Self, ContextAllocationError> {
        Ok(Self {
            context: Some(CompressionContext::new(())?),
        })
    }

    /// Creates an encoder that borrows a prepared compression dictionary.
    /// Keep the dictionary alive until the encoder is finished or dropped.
    /// Supply matching dictionary bytes when decoding the resulting frame.
    ///
    /// # Errors
    /// Returns [`DictionaryError`] if allocating the context or attaching the
    /// dictionary fails.
    pub fn with_dictionary(
        dictionary: &CompressionDictionary,
    ) -> Result<Encoder<&CompressionDictionary>, DictionaryError> {
        let context =
            CompressionContext::new(dictionary).map_err(DictionaryError::ContextAllocation)?;
        // SAFETY: The context is fresh and stores a borrow of the exact
        // dictionary whose pointer C will retain. The borrow covers cleanup.
        let result =
            unsafe { ffi::ZSTD_CCtx_refCDict(context.context_ptr.as_ptr(), dictionary.as_ptr()) };
        check_setup_result(result)?;
        Ok(Encoder {
            context: Some(context),
        })
    }
}

impl<D> Encoder<D> {
    /// Consumes the entire input chunk and appends any produced bytes to `output`.
    /// Zstd may buffer data for a later chunk or for [`Self::finish`]. Append all
    /// output from this encoder in order to assemble its frame.
    ///
    /// # Errors
    /// An error retires the context. Bytes already appended may be part of an
    /// incomplete frame.
    pub fn push(&mut self, input: &[u8], output: &mut Vec<u8>) -> Result<(), EncodeError> {
        self.push_with_scratch(input, output, &mut [0; OUTPUT_BUFFER_SIZE])
    }

    fn push_with_scratch(
        &mut self,
        mut input: &[u8],
        output: &mut Vec<u8>,
        scratch: &mut [u8],
    ) -> Result<(), EncodeError> {
        run_chunk(
            &mut self.context,
            EncodeError::ContextUnavailable,
            |mut context| {
                while !input.is_empty() {
                    let progress = compress_step(
                        &mut context,
                        input,
                        scratch,
                        ffi::ZSTD_EndDirective_ZSTD_e_continue,
                    )?;
                    let written = &scratch[progress.buffers.written_output];
                    if progress.buffers.remaining_input.start == 0 && written.is_empty() {
                        return Err(EncodeError::InvalidProgress);
                    }
                    output.extend_from_slice(written);
                    input = &input[progress.buffers.remaining_input];
                }
                Ok(context)
            },
        )
    }

    /// Appends all remaining bytes, completes the frame, and consumes the encoder.
    ///
    /// # Errors
    /// Returns an error if the context is unavailable or Zstd cannot finish the
    /// frame. Bytes already appended may be part of an incomplete frame.
    pub fn finish(self, output: &mut Vec<u8>) -> Result<(), EncodeError> {
        self.finish_with_scratch(output, &mut [0; OUTPUT_BUFFER_SIZE])
    }

    fn finish_with_scratch(
        self,
        output: &mut Vec<u8>,
        scratch: &mut [u8],
    ) -> Result<(), EncodeError> {
        let mut context = self.context.ok_or(EncodeError::ContextUnavailable)?;

        loop {
            let progress = compress_step(
                &mut context,
                &[],
                scratch,
                ffi::ZSTD_EndDirective_ZSTD_e_end,
            )?;
            let written = &scratch[progress.buffers.written_output];
            output.extend_from_slice(written);
            if progress.pending == 0 {
                return Ok(());
            }
            if written.is_empty() {
                return Err(EncodeError::InvalidProgress);
            }
        }
    }
}

struct Progress {
    buffers: BufferRanges,
    pending: usize,
}

fn compress_step<D>(
    context: &mut CompressionContext<D>,
    input: &[u8],
    output: &mut [u8],
    directive: ffi::ZSTD_EndDirective,
) -> Result<Progress, EncodeError> {
    assert!(!output.is_empty(), "compression scratch buffer is empty");
    let mut source = ffi::ZSTD_inBuffer {
        src: if input.is_empty() {
            ptr::null()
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

    // SAFETY: The context is live and exclusively borrowed. Its owner reaches this
    // call only after successful preceding steps. The callers use continue or end,
    // and finish repeats end until completion. The descriptors start at zero and
    // describe disjoint, valid slices for the duration of this blocking call.
    // Any attached dictionary stays alive through the context's stored borrow.
    // Zstd accepts a null source for empty input in its default buffered mode.
    let pending = unsafe {
        ffi::ZSTD_compressStream2(
            context.context_ptr.as_ptr(),
            &mut destination,
            &mut source,
            directive,
        )
    };
    // SAFETY: ZSTD_isError accepts the size_t returned by ZSTD_compressStream2.
    if unsafe { ffi::ZSTD_isError(pending) } != 0 {
        return Err(EncodeError::Zstd(pending));
    }
    let buffers = BufferRanges::checked(input.len(), source.pos, output.len(), destination.pos)
        .ok_or(EncodeError::InvalidProgress)?;
    Ok(Progress { buffers, pending })
}

/// An error while writing a Zstd frame.
#[derive(Debug)]
pub enum EncodeError {
    /// An earlier operation retired this encoder's context.
    ContextUnavailable,
    /// Zstd returned an error code from a streaming call.
    Zstd(usize),
    /// Zstd reported invalid buffer positions or failed to make forward progress.
    InvalidProgress,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ContextUnavailable => f.write_str("the encoder context is unavailable"),
            Self::Zstd(code) => write!(f, "Zstd streaming compression failed (code {code})"),
            Self::InvalidProgress => f.write_str("Zstd reported invalid streaming progress"),
        }
    }
}

impl Error for EncodeError {}

#[cfg(test)]
#[path = "encoder_unit_tests.rs"]
mod tests;
