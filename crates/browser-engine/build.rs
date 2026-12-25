//! How the programs find and load CEF.

/// Loaded only when first called. The same DLL is loaded into Chromium's page processes before
/// their sandbox closes, and one that brings in `user32` there doesn't start.
const LOADED_LATE: [&str; 25] = [
    "libcef", "advapi32", "comctl32", "crypt32", "d3d11", "dwmapi", "dxgi", "gdi32", "hid", "iphlpapi", "ole32",
    "oleaut32", "powrprof", "propsys", "rpcrt4", "secur32", "setupapi", "shell32", "shlwapi", "user32", "userenv",
    "winhttp", "winmm", "wintrust", "ws2_32",
];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=MOLLY_TEAM_ID");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        // libcef.so is beside the programs.
        Ok("linux") => println!("cargo::rustc-link-arg-bins=-Wl,-rpath,$ORIGIN"),
        Ok("windows") => {
            for library in LOADED_LATE {
                println!("cargo::rustc-link-arg-cdylib=/DELAYLOAD:{library}.dll");
            }
            println!("cargo::rustc-link-arg-cdylib=delayimp.lib");
            // Not every one of them ends up used, which isn't worth a warning.
            println!("cargo::rustc-link-arg-cdylib=/IGNORE:4199");
        }
        _ => {}
    }
}
