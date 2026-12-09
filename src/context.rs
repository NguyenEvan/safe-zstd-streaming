use crate::ffi;
use std::{error::Error, fmt, ptr::NonNull};

#[path = "encoder.rs"]
mod encoder;
pub use encoder::{EncodeError, Encoder};

/// Owns one native Zstd compression context (`ZSTD_CCtx`).
struct CompressionContext {
    context_ptr: NonNull<ffi::ZSTD_CCtx>,
}

impl CompressionContext {
    /// Allocates a compression context with Zstd's default settings.
    ///
    /// # Errors
    ///
    /// Returns [`ContextAllocationError`] if Zstd cannot allocate the context.
    fn new() -> Result<Self, ContextAllocationError> {
        // SAFETY: ZSTD_createCCtx takes no arguments and gives the caller a fresh
        // context on success. A null pointer signals allocation failure.
        let raw_context = unsafe { ffi::ZSTD_createCCtx() };
        let context_ptr = NonNull::new(raw_context).ok_or(ContextAllocationError)?;
        Ok(Self { context_ptr })
    }
}

impl Drop for CompressionContext {
    fn drop(&mut self) {
        // SAFETY: This is the live allocation returned by ZSTD_createCCtx. The
        // Rust context is its sole owner, and moving it transfers that ownership.
        unsafe { ffi::ZSTD_freeCCtx(self.context_ptr.as_ptr()) };
    }
}

/// Zstd could not allocate a compression context.
#[derive(Debug)]
pub struct ContextAllocationError;

impl fmt::Display for ContextAllocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Zstd could not allocate a compression context")
    }
}

impl Error for ContextAllocationError {}

#[cfg(test)]
#[path = "context_unit_tests.rs"]
mod tests;
