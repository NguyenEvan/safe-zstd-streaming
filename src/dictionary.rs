use super::ContextAllocationError;
use crate::ffi;
use std::{error::Error, fmt, ptr, ptr::NonNull};

/// A prepared compression dictionary using Zstd's default compression level.
pub struct CompressionDictionary {
    dictionary_ptr: NonNull<ffi::ZSTD_CDict>,
}

impl CompressionDictionary {
    /// Copies and prepares raw or formatted Zstd dictionary bytes.
    ///
    /// # Errors
    /// Returns [`DictionaryError::PreparationFailed`] if Zstd cannot create
    /// the prepared dictionary.
    pub fn new(bytes: &[u8]) -> Result<Self, DictionaryError> {
        let source = if bytes.is_empty() {
            ptr::null()
        } else {
            bytes.as_ptr().cast()
        };
        // SAFETY: The slice is readable throughout the call. Zstd accepts empty
        // input and copies any supplied bytes into its own allocation.
        let raw_dictionary = unsafe {
            ffi::ZSTD_createCDict(
                source,
                bytes.len(),
                ffi::ZSTD_CLEVEL_DEFAULT as std::ffi::c_int,
            )
        };
        let dictionary_ptr =
            NonNull::new(raw_dictionary).ok_or(DictionaryError::PreparationFailed)?;
        Ok(Self { dictionary_ptr })
    }

    pub(super) fn as_ptr(&self) -> *const ffi::ZSTD_CDict {
        self.dictionary_ptr.as_ptr()
    }
}

impl Drop for CompressionDictionary {
    fn drop(&mut self) {
        // SAFETY: This value uniquely owns the live allocation from ZSTD_createCDict.
        // Contexts that use it hold a borrow of this owner through cleanup.
        unsafe { ffi::ZSTD_freeCDict(self.dictionary_ptr.as_ptr()) };
    }
}

/// An error preparing a dictionary or configuring a context to use one.
#[derive(Debug)]
pub enum DictionaryError {
    /// Zstd returned a null prepared dictionary pointer.
    PreparationFailed,
    /// Zstd could not allocate the context that will use the dictionary.
    ContextAllocation(ContextAllocationError),
    /// Zstd reported a native error while attaching or loading the dictionary.
    SetupFailed(usize),
}

impl fmt::Display for DictionaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PreparationFailed => {
                f.write_str("Zstd could not prepare the compression dictionary")
            }
            Self::ContextAllocation(error) => error.fmt(f),
            Self::SetupFailed(code) => {
                write!(f, "Zstd could not configure the dictionary (code {code})")
            }
        }
    }
}

impl Error for DictionaryError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::ContextAllocation(error) => Some(error),
            _ => None,
        }
    }
}

pub(super) fn check_setup_result(result: usize) -> Result<(), DictionaryError> {
    // SAFETY: ZSTD_isError accepts the size_t result of either dictionary setup call.
    if unsafe { ffi::ZSTD_isError(result) } != 0 {
        return Err(DictionaryError::SetupFailed(result));
    }
    Ok(())
}
