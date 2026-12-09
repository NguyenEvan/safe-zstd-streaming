use std::{env, path::PathBuf};

fn main() {
    let zstd_source = "../zstd-1.6.0";
    println!("cargo::rerun-if-changed={zstd_source}/lib");
    println!("cargo::rerun-if-changed={zstd_source}/build/cmake");

    let zstd = cmake::Config::new(format!("{zstd_source}/build/cmake"))
        .define("ZSTD_BUILD_SHARED", "OFF")
        .define("ZSTD_BUILD_PROGRAMS", "OFF")
        .define("CMAKE_INSTALL_LIBDIR", "lib")
        .build();

    println!(
        "cargo::rustc-link-search=native={}",
        zstd.join("lib").display()
    );
    println!("cargo::rustc-link-lib=static=zstd_static");

    let bindings = bindgen::Builder::default()
        .header(format!("{zstd_source}/lib/zstd.h"))
        .allowlist_function("ZSTD_versionNumber")
        .allowlist_function("ZSTD_createCCtx")
        .allowlist_function("ZSTD_freeCCtx")
        .allowlist_function("ZSTD_compressStream2")
        .allowlist_function("ZSTD_createDCtx")
        .allowlist_function("ZSTD_freeDCtx")
        .allowlist_function("ZSTD_DCtx_setParameter")
        .allowlist_function("ZSTD_decompressStream")
        .allowlist_function("ZSTD_createCDict")
        .allowlist_function("ZSTD_freeCDict")
        .allowlist_function("ZSTD_CCtx_refCDict")
        .allowlist_function("ZSTD_DCtx_loadDictionary")
        .allowlist_function("ZSTD_isError")
        .allowlist_function("ZSTD_getErrorCode")
        // Used by the native error-recovery test.
        .allowlist_function("ZSTD_CCtx_setPledgedSrcSize")
        .allowlist_var("ZSTD_CLEVEL_DEFAULT")
        .allowlist_var("ZSTD_VERSION_NUMBER")
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()
        .expect("could not generate bindings from zstd.h");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    bindings
        .write_to_file(out_dir.join("bindings.rs"))
        .expect("could not write bindings.rs");
}
