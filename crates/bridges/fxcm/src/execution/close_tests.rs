//! The pure half of closing a trade by its id: the routing table, the open-trades parse, the planner, the
//! orchestration over two scripted closures, the fill tracker, and the proof that the closing fill's id survives the
//! core's dedup where the opening fill's would not. Nothing here has a session; the wire is `tests/fxcm_shim/fxcm_shim_close.rs`
//! (the shim's shape) and the demo smoke (`tests/fxcm_smokes/fxcm_close_smoke.rs`).

use super::*;
use std::sync::LazyLock;

const EURUSD: &str = "EUR/USD";

fn trade(id: &str, instrument: &str, buy: bool, units: i64, open_time: f64) -> OpenTrade {
    OpenTrade { trade_id: id.into(), instrument: instrument.into(), buy, units, open_time }
}

fn placed(order_id: &str) -> PlacedOrder {
    PlacedOrder {
        order_id: order_id.into(),
        offer_id: "1".into(),
        account_id: "A".into(),
        rate: 0.0,
    }
}

/// The shim's close gap ([`crate::transport::sys::FxcmSession::close_gap`]'s shape).
static GAP: LazyLock<RefusalFxcmOrder> = LazyLock::new(|| RefusalFxcmOrder::CloseGap {
    shim: "the shim".into(),
    missing: "forex_connect_close_trade".into(),
});
/// The shim's exit gap ([`crate::transport::sys::FxcmSession::exit_gap`]'s shape).
static EXIT_GAP: LazyLock<RefusalFxcmOrder> = LazyLock::new(|| RefusalFxcmOrder::ExitGap {
    shim: "the shim".into(),
    missing: "forex_connect_place_exit".into(),
});
/// A close of EUR/USD of unknown outcome ([`CloseHolds::refusal`]'s shape).
static HOLD: LazyLock<RefusalFxcmOrder> = LazyLock::new(|| RefusalFxcmOrder::CloseHeld {
    instrument: EURUSD.into(),
    age_s: 1,
    left_s: 59,
    hold_s: 60,
});
const MARKET: Shape = Shape::Market;
const PRICED: Shape = Shape::Limit { priced: true };
const UNPRICED: Shape = Shape::Limit { priced: false };

#[path = "close_tests/fired_stops.rs"]
#[cfg(test)]
mod fired_stops;
#[path = "close_tests/orchestration.rs"]
#[cfg(test)]
mod orchestration;
#[path = "close_tests/planner.rs"]
#[cfg(test)]
mod planner;
#[path = "close_tests/routing.rs"]
#[cfg(test)]
mod routing;
#[path = "close_tests/tracker.rs"]
#[cfg(test)]
mod tracker;
