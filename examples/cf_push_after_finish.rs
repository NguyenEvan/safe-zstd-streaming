//! COMPILE-FAIL (expect E0382)
//!
//! Finishing consumes the encoder, so the caller cannot push more bytes into
//! a frame that has already ended.

use zstd_streaming::Encoder;

fn main() {
    let mut output = Vec::new();
    let mut encoder = Encoder::new().expect("context allocation failed");
    encoder.push(b"first chunk", &mut output).unwrap();
    encoder.finish(&mut output).unwrap();
    encoder.push(b"a later chunk", &mut output).unwrap();
}
