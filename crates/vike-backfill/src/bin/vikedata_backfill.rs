//! `vikedata_backfill` — the standalone root of the `data.vike.io` Hyperliquid collector: the graded positioning
//! panel (`kind=cohort`), the hourly asset panel (`kind=perp_metrics`, `--panel`), the bars of the main series and the
//! settled funding rates, into the DataFusion hist store. The body, its run shapes and its credential are
//! `crates/vike-backfill/src/vikedata_backfill_cli.rs`'s; a box runs the SAME body as `vike-backend vikedata` (the
//! multicall row the deploy ships), so this program is for a checkout and its tests.
//!
//! ⚠ This file is the ROOT and nothing else: it sweeps the environment ONCE, reads the working directory and the
//! clock, and hands all of it to `vike_backfill::vikedata_backfill_cli::run`.

use std::collections::HashMap;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect(); // run() takes the TAIL — the multicall passes one too
    let vars: HashMap<String, String> = std::env::vars().collect();
    let cwd = std::env::current_dir().ok();
    let now_secs = vike_model::time::clock::now_unix_secs();
    vike_backfill::vikedata_backfill_cli::run(&vars, cwd.as_deref(), &args, now_secs)
}
