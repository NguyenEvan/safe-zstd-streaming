//! COMPILE-FAIL (expect E0505)
//!
//! Checks that a caller cannot drop the borrowed dictionary between chunks.

use zstd_streaming::{CompressionDictionary, Encoder};

fn main() {
    let dictionary = CompressionDictionary::new(b"INFO request_id= status=200").unwrap();
    let mut encoder = Encoder::with_dictionary(&dictionary).unwrap();
    let mut output = Vec::new();
    encoder.push(b"first chunk", &mut output).unwrap();
    drop(dictionary);
    encoder.push(b"next chunk", &mut output).unwrap();
}
