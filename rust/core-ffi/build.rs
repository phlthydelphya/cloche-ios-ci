//! Regenerates the C# P/Invoke file from the extern "C" exports.
//! CI fails if the committed file drifts from this output.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");

    // `calls`: this build runs the room's call (cloche-rtc is linked). Mirrors the target and
    // feature gates on cloche-rtc in Cargo.toml.
    // CLOCHE_ROOMS_ONLY=1 builds rooms without the call, for tests against a meet-signal that has
    // no video bridge (scripts/e2e-signal.sh); the shipped DLL never sets it.
    println!("cargo::rustc-check-cfg=cfg(calls)");
    println!("cargo:rerun-if-env-changed=CLOCHE_ROOMS_ONLY");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let rooms_only = std::env::var_os("CLOCHE_ROOMS_ONLY").is_some_and(|v| v == "1");
    if std::env::var_os("CARGO_FEATURE_STANDARD").is_some()
        && (os == "windows" || os == "linux")
        && !rooms_only
    {
        println!("cargo:rustc-cfg=calls");
    }

    let out: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "..",
        "..",
        "src",
        "RustWinUI.Interop",
        "Native",
        "NativeMethods.g.cs",
    ]
    .iter()
    .collect();

    csbindgen::Builder::default()
        .input_extern_file("src/lib.rs")
        .csharp_dll_name("rustwinui_core")
        .csharp_namespace("RustWinUI.Interop.Native")
        .csharp_class_name("NativeMethods")
        .csharp_class_accessibility("internal")
        .generate_csharp_file(&out)
        .expect("csbindgen failed to write NativeMethods.g.cs");
}
