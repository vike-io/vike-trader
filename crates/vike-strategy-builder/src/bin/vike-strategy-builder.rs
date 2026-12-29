//! `vike-strategy-builder` — the ONLY process in this workspace that compiles a user-supplied
//! Rust strategy. Task 6 (Track B); see
//! `docs/superpowers/specs/2026-09-21-runtime-loaded-rust-strategies-design.md` ("The builder
//! service") for the design this binary implements.
//!
//! ⚠ This crate (library + this binary) moved out of `vike-rust-strategy` by a controller
//! ruling — see `crates/vike-strategy-builder/src/builder.rs`'s module doc for why. Nothing about
//! what this binary itself does changed.
//!
//! ⚠ This file is deliberately THIN — every testable decision (the auth domain, the scope
//! ceiling, the wire handshake, retention) lives in `vike_strategy_builder::builder`, because a
//! `tests/*.rs` integration test can only link this crate's LIBRARY target, never a `src/bin/*.rs`
//! binary. See that module's doc for the full argument.
//!
//! ⚠ **This binary used to also own every `VIKE_STRATEGY_BUILDER_*` refusal and default, and that
//! stopped being true when `vike-backend strategy-builder` became this service's SECOND
//! composition root.** `builder::run` now carries the whole sequence — see its own doc for why a
//! second copy of every refusal message was the alternative. This file does exactly what a second
//! composition root cannot share: read the real process environment, the working directory and argv
//! ONCE and hand them to [`vike_strategy_builder::builder::run`].
//!
//! **It boots through `vike-boot`'s shared startup sequence** (`builder::boot`, called by `builder::run`
//! before the device read and before the jail): the retired-variable refusal, the ONE `<project>/settings`
//! resolution and the store come from there. It loads no settings row and builds no `vike-log`
//! subscriber — its four plain settings come from its command line (`builder::read_args`, decision 0111's
//! verdict 6) and every line goes to stderr; it holds no key: the daemons it admits are the access list's
//! public device rows it reads before its jail (`builder::devices_in`, row 7.1).

use std::collections::HashMap;
use std::process::ExitCode;

fn main() -> ExitCode {
    // A catalog id crosses our wires as its number (`vike_hub_protocol::catalog_id`): this process words it, and
    // answers the catalog verb from its own table.
    vike_errors_table::teach_catalog();
    // The ONE `std::env::vars()` sweep this binary performs — `builder::run` and everything below
    // it is a map lookup over this, never a second direct `std::env::var` call, so this stays the
    // single place that reads the real process environment.
    let vars: HashMap<String, String> = std::env::vars().collect();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Where the boot walks from when `VIKE_SETTINGS_DIR` names no directory.
    let cwd = std::env::current_dir().ok();
    // The daemons it admits are read by `builder::run` from the settings database its boot locates
    // (`builder::devices_in`): no key file and no key variable is read by anything.
    // Nothing re-enters this service on this binary's command line but its own arguments (the jail
    // probe re-runs this program with `--jail-probe`).
    vike_strategy_builder::builder::run(&vars, cwd.as_deref(), &args, &[])
}
