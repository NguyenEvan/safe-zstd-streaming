//! A safe Rust interface to selected streaming operations in the Zstd C library.

mod buffers;
mod context;
mod context_slot;
pub use context::{
    CompressionDictionary, ContextAllocationError, DecodeError, Decoder, DictionaryError,
    EncodeError, Encoder, WindowLimitError,
};

#[allow(non_camel_case_types, non_upper_case_globals)] // Bindgen preserves C names.
#[allow(dead_code)] // Includes test-only declarations and the full set of C enum values.
mod ffi {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

#[cfg(test)]
mod tests;
