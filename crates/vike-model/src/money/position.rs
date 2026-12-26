//! Position / Fill / Trade value objects. Exact port of `core/model.py`.
//! `Position` uses a SIGNED size: > 0 long, < 0 short, 0 flat.

use serde::{Deserialize, Serialize};

/// A net position in one instrument.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Position {
    pub size: f64,
    pub average_price: f64,
}

/// One execution delivered to `Strategy::on_fill` (both engines fire it per applied fill).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fill {
    /// +1 buy / -1 sell
    pub side: i32,
    pub size: f64,
    /// fill price after slippage
    pub price: f64,
    pub commission: f64,
    /// epoch milliseconds (UTC)
    pub timestamp: i64,
    #[serde(default)]
    pub is_maker: bool,
    /// The instrument, interned (serialized as its text, as the `String` it replaced was).
    #[serde(default)]
    pub symbol: vike_marketdata::Symbol,
    /// How the fill was made ([`FillMode`]): a fill at a bar's close and a fill inside the bar after it can
    /// share a stamp (on a 24/7 market a bar's end is the next bar's open), so this, never the stamp, tells
    /// them apart. Before the two ids, which stay the last fields.
    #[serde(default)]
    pub mode: FillMode,
    /// The id of the strategy's order this fill came from (decision 0313: the id its placing verb returned),
    /// stamped by the engine that delivers the fill from the order's own record. `None` for a fill no order of
    /// the strategy made (a margin call's cover, a liquidation, an engine's own inherent verb). Never skipped
    /// when `None`: a sandboxed child's pipe reads a fill by POSITION, so a skipped first id would shift the second.
    #[serde(default)]
    pub order_strategy_id: Option<crate::OrderStrategyId>,
    /// The id of the REBALANCE this fill's order is a child of (`crate::OrderBroker::rebalance` returned it);
    /// `None` for every other order. Last, for the same positional read.
    #[serde(default)]
    pub rebalance_strategy_id: Option<crate::OrderStrategyId>,
}

/// **How a [`Fill`] was made** (the owner's ruling of 2026-11-30, S8): the two bar fills stay distinct user
/// choices (a Friday close against a Monday open), and on a market that never closes they share a timestamp,
/// so every fill states its mode. Closed: a new mode is a change to every engine and to the strategy boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillMode {
    /// On the walk of a bar AFTER the one the order was decided on: at its open, or inside it at a resting
    /// order's own price (a stop, a limit, a protective stop). The engines do not tell those two apart today:
    /// both are stamped with that bar's open.
    NextOpen,
    /// At the close of the bar the order was decided on: a strategy's `fill = "close"`
    /// ([`crate::OrderBroker::place_at_close`], the simulator's `InBarRules::fill_at_close`, the live core's
    /// close pass), stamped at that bar's END.
    Close,
    /// On a quote or a trade tick of this node's own clock: the simulator's tick lane and the paper book's
    /// quote clock (its `on_tick_quote_key`, and an order it meets at the standing quote).
    Tick,
    /// A venue's own fill (live, demo), stamped as the venue stamped it. The default.
    #[default]
    Venue,
}

/// A completed round-trip. `pnl` is gross price PnL; `fees` is the round-trip cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct Trade {
    pub entry_price: f64,
    pub exit_price: f64,
    pub size: f64,
    pub pnl: f64,
    // `fees`: the key a build before the commission rename wrote, which a saved run's trades keep (decision 0324).
    #[serde(default, alias = "fees")]
    pub commissions: f64,
    /// fill timestamp of the opening order (epoch ms)
    #[serde(default)]
    pub entry_timestamp: i64,
    /// fill timestamp of the closing order (epoch ms)
    #[serde(default)]
    pub exit_timestamp: i64,
    /// originating symbol ("" for single-symbol engine)
    #[serde(default)]
    pub symbol: String,
    /// max adverse excursion: how far the trade's bars went against it, a non-negative fraction of entry price (`vike_analytics::excursions::mae_mfe`); 0.0 is a measured zero or not measured at all (an engine that does not measure, or no bar in the window), which the record cannot tell apart
    #[serde(default)]
    pub mae: f64,
    /// max favorable excursion: how far the trade's bars went its way, a non-negative fraction of entry price (`vike_analytics::excursions::mae_mfe`); 0.0 is a measured zero or not measured at all, as `mae`'s
    #[serde(default)]
    pub mfe: f64,
    /// true if the opening side of this trade was a buy
    #[serde(default)]
    pub is_long: bool,
}
