//! The trade lane's REST warm-up runs on a bounded agent.

use super::*;
use vike_bridge_core::websocket_session::spec;

/// **The startup REST warmup is bounded, and bounded to fit the dial.**
///
/// A lane's warm-up ([`fetch_agg_trades_latest`]) once ran on the shared `vike_transport::http::blocking_agent`
/// — a **30 s** global timeout sized for a backfill pager — between a bounded 10 s dial and its first read.
///
/// Three assertions, each of which fails on a different way of reopening it: the warmup agent
/// really carries [`WARMUP_TIMEOUT`] (revert to `blocking_agent()` and this goes red), that
/// window is genuinely SHORTER than the shared default (so the test cannot be satisfied by the
/// two converging on 30 s), and it fits inside the dial window the recorder's budget is derived
/// from (so a future widening has to move the budget deliberately rather than silently).
#[test]
fn the_startup_warmup_runs_on_a_bounded_agent_not_the_pagers() {
    let warmup = warmup_agent().config().timeouts().global;
    assert_eq!(
        warmup,
        Some(WARMUP_TIMEOUT),
        "the startup warmup must run on its own bounded agent — it sits inside the connect \
             closure a live recorder's teardown waits on"
    );

    let shared = vike_transport::http::blocking_agent()
        .config()
        .timeouts()
        .global
        .expect("the shared agent has always carried a global timeout");
    assert!(
        WARMUP_TIMEOUT < shared,
        "the warmup bound ({WARMUP_TIMEOUT:?}) must be shorter than the shared pager agent's \
             ({shared:?}), or this test is satisfied by the defect"
    );

    let dial = spec::row("binance")
        .connect_timeout
        .expect("binance's row bounds its dial — see every_on_driver_row_bounds_its_dial");
    assert!(
        WARMUP_TIMEOUT <= dial,
        "the warmup ({WARMUP_TIMEOUT:?}) is now the LARGEST window a feed thread can be caught \
             in, bigger than the dial ({dial:?}) the recorder's FEED_STOP_BUDGET_SECS is derived \
             from. Shorten it, or re-derive that budget deliberately."
    );
}
