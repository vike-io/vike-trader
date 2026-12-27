//! `vike-trader` binary — a one-line shim over the [`vike_trader`] library dispatcher. All command logic
//! lives in the library (`src/lib.rs` + `cmd/`); keeping the bin thin gives the package a lib target
//! (so `cargo test --doc -p vike-trader` works) and lets the subcommand modules be unit-tested as a lib.
//!
//! One word is read before the dispatcher: `vike_client::attach::cloud_tunnel::CLOUD_TUNNEL_MODE`, the hidden
//! mode a cloud connect launches this program in, which is `vike_cloud_tunnel::run` and nothing else.

use std::process::ExitCode;

use vike_client::attach::cloud_tunnel::cloud_tunnel_mode_args;

fn main() -> ExitCode {
    if let Some(words) = cloud_tunnel_mode_args(std::env::args_os()) {
        return vike_cloud_tunnel::run(
            &vike_buildinfo::version_line(env!("CARGO_PKG_NAME")),
            words,
        );
    }
    // argv[0] is the binary; the rest is `<command> [args…]`, read by the library (decision 0155:
    // the verb word is routed there, and every verb's tail is a `clap` struct).
    let mut argv = std::env::args();
    let _program = argv.next();
    let code = vike_trader::run(argv);
    // This binary's log has no console layer (and no file without a project), and as a daemon's `ExecStartPre=` it is the
    // reader most likely to replay a killed writer's journal: stderr is the unit's journal, the one place that recovery is sure to reach.
    if let Some(recovered) = vike_secrets::take_store_recovery() {
        eprintln!("vike-trader: {recovered}");
    }
    code
}
