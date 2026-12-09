//! COMPILE-FAIL (expect E0382)
//!
//! Moving the encoder transfers ownership of the C allocation. If the old binding
//! could free that allocation, the new owner would be left with a dangling pointer
//! and would try to free the same allocation when dropped.

use zstd_streaming::Encoder;

fn main() {
    let original = Encoder::new().unwrap();
    let _moved = original;
    drop(original); // This binding no longer owns the C context.
}
