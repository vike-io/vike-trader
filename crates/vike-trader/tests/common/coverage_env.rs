//! The one variable a child started from `env_clear()` gets back: a coverage run's profile path.
//!
//! cargo-llvm-cov hands the test process an ABSOLUTE `LLVM_PROFILE_FILE` under `target/`. A cleared child
//! loses it, and the instrumented binary then writes `default_*.profraw` into its working directory, or
//! prints "LLVM Profile Error: Failed to write file" on stderr where it cannot (`coverage.yml`). Unset
//! outside a coverage run, where this adds nothing. Included by `#[path]` into both test binaries.

/// `cmd.env_clear().envs(coverage_env::profile())`.
pub fn profile() -> Option<(&'static str, std::ffi::OsString)> {
    std::env::var_os("LLVM_PROFILE_FILE").map(|path| ("LLVM_PROFILE_FILE", path))
}
