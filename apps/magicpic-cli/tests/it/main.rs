//! The crate's integration tests, linked into one test binary.

mod cli;
mod gpu;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod malloc_tuning;

mod man_and_completions;
mod orientation;
mod powershell;
mod psd_write_oracle;
mod setup;
mod update;

/// Nextest archives relocate binaries; plain Cargo keeps the compile-time path valid.
fn binary() -> std::ffi::OsString {
    std::env::var_os("NEXTEST_BIN_EXE_magicpic_cli").unwrap_or_else(|| env!("CARGO_BIN_EXE_magicpic-cli").into())
}
