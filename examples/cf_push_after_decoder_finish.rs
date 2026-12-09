//! COMPILE-FAIL (expect E0382)
//!
//! Declaring EOF through finish consumes the decoder. The same decoder cannot
//! accept more compressed input afterward.

use zstd_streaming::Decoder;

fn main() {
    let mut output = Vec::new();
    let mut decoder = Decoder::new().expect("context allocation failed");
    let _result = decoder.finish(&mut output);
    let _result = decoder.push(b"later input", &mut output);
}
