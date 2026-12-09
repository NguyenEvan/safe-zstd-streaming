use crate::ffi;

// Checks that the linked Zstd version matches the version in bindgen's header.
#[test]
fn linked_zstd_matches_header() {
    // SAFETY: build.rs generated this declaration from the same Zstd checkout
    // it compiled. The C function takes no arguments and returns its version.
    let linked_version = unsafe { ffi::ZSTD_versionNumber() };
    assert_eq!(linked_version, ffi::ZSTD_VERSION_NUMBER);
}
