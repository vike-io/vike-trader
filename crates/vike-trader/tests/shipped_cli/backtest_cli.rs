//! End-to-end tests for the `vike-trader backtest` command (headless two-layer plan, PR-1).
//!
//! Hermetic and loopback-only: spawn the REAL [`vike_backtesthub::backtesthub_server::serve`] over an in-memory
//! `HistoryStoreMemory` on an ephemeral `127.0.0.1:0` port (the exact spawn pattern of
//! `crates/vike-datahub/tests/default_build/roundtrip.rs`), then run the SHIPPED bin via `CARGO_BIN_EXE_vike-trader`
//! as `vike-trader backtest …` against that address. No prod store, no external network.
//!
//! These assert the PLUMBING — a valid profile prints a well-formed JSON report carrying the
//! profile's `name`, and a malformed profile exits non-zero with a message on stderr. A run that must
//! answer a report is served ONE bar of its series ([`spawn_server_with_a_bar`]: a series holding no bar in
//! the window is refused); we assert the request -> engine -> report -> response -> print path, NOT results.

use std::io::Write;

// ⚠ The backtesthub, not `vike_datahub::serve`. Ruling 7 of
// `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md` moved the `Run*` verbs to
// `vike-backend backtesthub --addr`, so pointing this harness at the data daemon would now prove a
// wrong-plane refusal while claiming to prove the command works.
use vike_backtesthub::test_support::{spawn_server, spawn_server_holding};

/// A minimal, valid bar-mode profile carrying a distinctive `name`. Over [`spawn_server_with_a_bar`]'s store it
/// runs one bar, which is enough to exercise the whole path; the `name` is what we
/// assert survives into the report JSON. Mirrors the TOML shape in the vike-datahub roundtrip test.
const PROFILE_NAME: &str = "vike_trader_backtest_smoke";
const MINIMAL_BAR_PROFILE: &str = r#"
name = "vike_trader_backtest_smoke"

[data]
venue = "binance"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "1d"
from = "0"
to = "100000"

[account]
initial_capital = 1000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = { order_units = 1.0 }
symbol = "BTCUSDT"
"#;

/// A loopback backtesthub holding `bars` of `venue`'s `symbol` at `interval` (the store's words).
fn spawn_holding(
    venue: vike_model::Venue,
    symbol: &str,
    interval: &str,
    bars: &[vike_marketdata::Bar],
) -> std::net::SocketAddr {
    let interval =
        vike_marketdata::interval::BarInterval::from_word(interval).expect("an interval");
    let venue = vike_model::SeriesOrigin::venue(venue);
    spawn_server_holding(venue, symbol, interval, bars, vike_strategy_lab::stand_in)
}

/// A loopback backtesthub holding one `1d` bar of [`MINIMAL_BAR_PROFILE`]'s series inside its window.
fn spawn_server_with_a_bar() -> std::net::SocketAddr {
    let bar = vike_marketdata::Bar::ohlcv(0, 100.0, 100.0, 100.0, 100.0, 1.0);
    spawn_holding(vike_model::Venue::Binance, "BTCUSDT", "1d", &[bar])
}

/// Write `contents` to a uniquely-named temp file that DELETES ITSELF when the returned handle drops
/// — on a passing test and on a failing assertion's unwind alike.
///
/// ⚠ This said "the OS reclaims the temp dir, so no explicit cleanup", which is false wherever
/// `TMPDIR` points at a directory nothing sweeps (the CI runners and the verification lanes):
/// 7,665 `vike_trader_bt_*.toml` were found in one on 2026-10-03, seven per run.
fn write_temp_profile(contents: &str, tag: &str) -> tempfile::TempPath {
    let mut f = tempfile::Builder::new()
        .prefix(&format!("vike_trader_bt_{tag}_"))
        .suffix(".toml")
        .tempfile()
        .expect("create temp profile");
    f.write_all(contents.as_bytes()).expect("write temp profile");
    f.into_temp_path()
}

#[path = "backtest_cli/local.rs"]
mod local;
#[path = "backtest_cli/remote.rs"]
mod remote;
