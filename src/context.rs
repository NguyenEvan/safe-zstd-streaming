use crate::ffi;
use std::{error::Error, fmt, ptr::NonNull};

#[path = "decoder.rs"]
mod decoder;
#[path = "dictionary.rs"]
mod dictionary;
#[path = "encoder.rs"]
mod encoder;
pub use decoder::{DecodeError, Decoder, WindowLimitError};
pub use dictionary::{CompressionDictionary, DictionaryError};
pub use encoder::{EncodeError, Encoder};

/// Owns one native Zstd compression context (`ZSTD_CCtx`).
struct CompressionContext<D> {
    context_ptr: NonNull<ffi::ZSTD_CCtx>,
    // A dictionary-backed context holds its borrow through native cleanup.
    _dictionary: D,
}

impl<D> CompressionContext<D> {
    /// Allocates a compression context with Zstd's default settings.
    ///
    /// # Errors
    ///
    /// Returns [`ContextAllocationError`] if Zstd cannot allocate the context.
    fn new(dictionary: D) -> Result<Self, ContextAllocationError> {
        // SAFETY: ZSTD_createCCtx takes no arguments and gives the caller a fresh
        // context on success. A null pointer signals allocation failure.
        let raw_context = unsafe { ffi::ZSTD_createCCtx() };
        let context_ptr = NonNull::new(raw_context).ok_or(ContextAllocationError)?;
        Ok(Self {
            context_ptr,
            _dictionary: dictionary,
        })
    }
}

impl<D> Drop for CompressionContext<D> {
    fn drop(&mut self) {
        // SAFETY: This is the live allocation returned by ZSTD_createCCtx. The
        // Rust context is its sole owner. Its dictionary borrow, if any, is live.
        unsafe { ffi::ZSTD_freeCCtx(self.context_ptr.as_ptr()) };
    }
}

/// Owns one native Zstd decompression context (`ZSTD_DCtx`).
struct DecompressionContext {
    context_ptr: NonNull<ffi::ZSTD_DCtx>,
}

impl DecompressionContext {
    fn new() -> Result<Self, ContextAllocationError> {
        // SAFETY: ZSTD_createDCtx takes no arguments and returns either a fresh
        // context initialized for decompression or a null pointer.
        let raw_context = unsafe { ffi::ZSTD_createDCtx() };
        let context_ptr = NonNull::new(raw_context).ok_or(ContextAllocationError)?;
        Ok(Self { context_ptr })
    }
}

impl Drop for DecompressionContext {
    fn drop(&mut self) {
        // SAFETY: This is the live heap allocation returned by ZSTD_createDCtx.
        // This Rust value is its sole owner, even after a streaming error.
        unsafe { ffi::ZSTD_freeDCtx(self.context_ptr.as_ptr()) };
    }
}

/// Zstd could not allocate a context.
#[derive(Debug)]
pub struct ContextAllocationError;

impl fmt::Display for ContextAllocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Zstd could not allocate a context")
    }
}

impl Error for ContextAllocationError {}

#[cfg(test)]
#[path = "context_unit_tests.rs"]
mod tests;
