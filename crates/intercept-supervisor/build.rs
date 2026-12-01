// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    // `supervise.rs` gates the core-dump step of `die_by` on `has_symbol_prctl`.
    let detected = platform_checks::detect();
    platform_checks::emit_cfg(&detected);
    platform_checks::emit_check_cfg();

    // `src/installation.rs` resolves the runtime install layout from these
    // compile-time names via `env!()` (its tests also read `DRIVER_NAME`).
    // `INTERCEPT_LIBDIR` is validated here and forwarded the same way
    // `tests/integration/build.rs` does for the integration tests.
    let intercept_libdir = std::env::var("INTERCEPT_LIBDIR").unwrap_or_else(|_| "lib".to_string());
    validate_intercept_libdir(&intercept_libdir);

    // cfg!() in a build script describes the host, not the target.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let exe_suffix = if target_os == "windows" { ".exe" } else { "" };
    let preload_name = if target_os == "macos" { "libexec.dylib" } else { "libexec.so" };

    println!("cargo:rustc-env=DRIVER_NAME=bear-driver{}", exe_suffix);
    println!("cargo:rustc-env=WRAPPER_NAME=bear-wrapper{}", exe_suffix);
    println!("cargo:rustc-env=PRELOAD_NAME={}", preload_name);
    println!("cargo:rustc-env=INTERCEPT_LIBDIR={}", intercept_libdir);
    println!("cargo:rerun-if-env-changed=INTERCEPT_LIBDIR");
}

/// Validate the `INTERCEPT_LIBDIR` environment variable.
///
/// Valid values:
/// - A non-empty relative path (e.g. `"lib"`, `"lib64"`, `"lib/x86_64-linux-gnu"`).
/// - The literal string `"$LIB"` to defer directory selection to runtime/platform
///   conventions (commonly interpreted as either `"lib"` or `"lib64"` depending on
///   the system).
fn validate_intercept_libdir(value: &str) {
    let value = value.trim();

    if value.is_empty() {
        panic!("INTERCEPT_LIBDIR must not be empty or whitespace-only");
    }

    if value == "$LIB" {
        return;
    }

    let path = std::path::Path::new(value);
    if path.is_absolute() {
        panic!("INTERCEPT_LIBDIR must be a relative path, got: {}", value);
    }
}
