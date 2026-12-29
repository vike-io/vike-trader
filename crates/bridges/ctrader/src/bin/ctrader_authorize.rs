//! The SOURCE-BUILD door to the cTrader one-time OAuth sign-in: `cargo run -p vike-ctrader
//! --features authorize --bin ctrader_authorize -- …`. The whole tool is
//! `crates/bridges/ctrader/src/authorize.rs`'s `run`, which a release ships as `vike-backend
//! ctrader-authorize`; this root only owns the process's command line and its ONE
//! process-environment sweep, and hands both down as values.

use std::collections::HashMap;
use std::process::ExitCode;

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    // The sweep, handed down as a MAP: the tool reads the settings-directory override and the
    // credential scope out of it and nothing reads the environment again.
    let process_env: HashMap<String, String> = std::env::vars().collect();
    vike_ctrader::authorize::run("ctrader_authorize", &process_env, &argv)
}
