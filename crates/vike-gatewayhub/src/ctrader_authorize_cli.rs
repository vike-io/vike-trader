//! `vike-backend ctrader-authorize` — **the cTrader one-time OAuth sign-in a RELEASE ships.**
//!
//! ```text
//! vike-backend ctrader-authorize (--account-id ID | --tier TIER [--label LABEL]) [--paste]
//!                                [--redirect-uri URI] [--scope SCOPE]
//! ```
//!
//! The tool is the ctrader bridge's own, `crates/bridges/ctrader/src/authorize.rs`'s `run`, and
//! this module is only its door in the shipped binary: the bridge links `clap` for it behind its
//! `authorize` feature, which a release never built until this crate's `ctrader-authorize`
//! feature forwarded it (the multicall is built from `vike-backend --features full` alone, so a
//! cargo-only `[[bin]]` never reached a box). It lives here because the gatewayhub is the one root
//! that links the venue bridges (decision 0164); it is an operator tool BESIDE the daemon, not a lane
//! of it — it boots nothing, opens no hub socket, and runs in its own process like every multicall
//! tool.
//!
//! The dispatcher hands the ONE process-environment sweep it owns; the tool reads the
//! settings-directory override and the credential scope out of it, and nothing here reads the
//! environment again.

use std::collections::HashMap;
use std::process::ExitCode;

/// The name the tool's messages and usage line print: the command a release user types.
const BIN: &str = "vike-backend ctrader-authorize";

/// Run the sign-in over the dispatcher's sweep; `args` WITHOUT the program name.
pub fn run(vars: &HashMap<String, String>, args: &[String]) -> ExitCode {
    vike_ctrader::authorize::run(BIN, vars, args)
}
