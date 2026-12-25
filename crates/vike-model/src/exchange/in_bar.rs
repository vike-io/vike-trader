//! The IN-BAR fill rules (decision 0269, item 5), each a field of [`InBarRules`] and every one OFF by
//! default, so a run that sets none is byte-identical. They are SIMULATION rules: when one bar's walk meets the
//! resting book, and in what order. Plain data: the simulator reads them (`StrategyEngineConfig::in_bar`, its
//! `engine/sim_broker/in_bar.rs` is each rule's machinery) and so does the paper book for the rules it applies
//! (`vike_paper::ExecutionClientPaper::with_in_bar`). The fill law does not change: each rule decides where on the
//! bar's path, and in which order, an order meets a price, and `crate::order_fill_price` still decides whether and
//! where it fills.
//!
//! [`InBarOrderFacts`] is the other half: what the CORE knows of an order and no `OrderResting` carries
//! (the exit a reduce-only leg belongs to, the fill whose hook placed it), told before that order's submit
//! to a book that asks (`vike_execution::ExecutionClient::wants_in_bar_facts`), so the paper book can apply
//! the rules that read them.

use serde::Deserialize;

use crate::OrderStrategyId;

/// The exit an order is a leg of (`OrderBroker::place_exit_leg`): the mount that placed it and the id of
/// the exit's FIRST leg, which every later leg of that exit names (`joins`), so the legs of one exit share
/// one value and the legs of two exits never do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InBarExit {
    /// The mount's slot in the core that placed the leg.
    pub mount: u32,
    /// The exit's first leg (the leg itself when it is the first).
    pub first: OrderStrategyId,
}

/// The facts the core tells a book about ONE order before its submit, each `None` when it does not apply:
/// the in-bar rules (`InBarRules::queue_order`, `InBarRules::trail_from_fill`, the exit's legs) read them.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct InBarOrderFacts {
    /// The exit the order is a leg of.
    pub exit: Option<InBarExit>,
    /// The price of the fill in whose hook (`on_fill`, `on_order_event(Filled)`) the order was placed.
    pub delivered_at: Option<f64>,
}

/// The in-bar fill rules a run switches on, each OFF by default (`Default`): this module's doc has
/// what they share.
///
/// It IS a backtest profile's `[exchange.in_bar]` table, field for field (`vike-backtest` reads the TOML
/// straight into it; an absent key is `false`), and the daemon run part's (`vike_config::ProfileRun`'s
/// `exchange`), which accepts the rules the paper book applies ([`crate::PAPER_EXCHANGE_KEYS`]). Each field's first paragraph is the sentence the
/// profile's published schema shows for that key; the rest is the rule's law.
///
/// ```toml
/// [exchange.in_bar]
/// path_walk = true      # walk every bar open → nearer extreme → farther extreme → close
/// price_order = true    # fill the levels in the order the price reaches them
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct InBarRules {
    /// Walk every bar along its path: the open, the nearer extreme, the farther extreme, the close
    /// (each bar of `data.detail_interval` so, in turn, when the profile states one), every fill
    /// stamped with the bar.
    ///
    /// Each bar is walked along its PATH, `[O]`, `[O→near]`, `[near→far]`, `[far→C]`
    /// (`vike_marketdata::Bar::path_points`: the nearer extreme first, a tie low first), every
    /// stretch stamped with the bar's own time, so the bar's resting orders fill in the order the
    /// path reaches them and a fill carries its bar. With a detail series
    /// (`StrategyEngineConfig::granular_by_symbol`) each detail bar inside the bar is walked so in turn,
    /// stamped with the bar. Each stretch carries the volume of the bar it is cut from.
    #[serde(default)]
    pub path_walk: bool,
    /// A market order placed on a bar fills at that bar's close instead of the next open, and every
    /// order resting then meets that close too.
    ///
    /// A market order placed on a bar fills at THAT bar's close, ahead of the next bar's walk, stamped at
    /// that bar's END (`vike_marketdata::interval::bar_close` over the run's `Inputs::bar_ms`; the bar's
    /// open when the run states none) and of mode `vike_model::FillMode::Close`, its price, gates and grid
    /// still the bar's; every order resting then meets that close too, so a stop the close is
    /// already through fills there. Without it a market order fills at the next open, and only an
    /// order placed by `OrderBroker::place_at_close` meets the close. The shared-cash lane keeps it too:
    /// its admission phase meets that close at the head of the next step
    /// (`StrategyEngine::fill_step_gated_at_close`).
    #[serde(default)]
    pub fill_at_close: bool,
    /// Resting orders fill in the order the price reaches their levels: each stretch of a bar's walk
    /// is cut at every level, and a gap past several fills market orders, then entries, then exits,
    /// each from the lowest level. Pair it with `path_walk` (without a walk a bar has one stretch).
    ///
    /// The walk meets the resting orders in the order the price reaches them: after the strategy
    /// has run on a bar, each stretch of the next bar's walk is cut at every level resting then, so
    /// one stretch never fills two levels at once, and the book is ordered for the points that fill
    /// several orders at once (an open gapped past them): market orders first as they came, then
    /// entries (orders that are not reduce-only), then exits (reduce-only), each by its level from
    /// the lowest, the legs of one exit together at their lowest level with its stop first, then its
    /// limit, then the rest. An order placed during the walk adds no cut.
    #[serde(default)]
    pub price_order: bool,
    /// Under `price_order`, each leg of an exit ranks by its own level, so the legs of several
    /// exits on one level fill in the order they were placed.
    ///
    /// Under [`InBarRules::price_order`] a leg of an exit ranks by its OWN level, not its exit's
    /// lowest, and legs on one level keep the order they rest in, which is the order they were
    /// placed: the stops of three exits sharing one level fill first placed first, whatever their
    /// targets. Without it an exit's legs rank together at their lowest level, so on a short's
    /// shared stop the exit with the farthest target fills first. Nothing without `price_order`.
    #[serde(default)]
    pub ties_in_placement_order: bool,
    /// The order of the book: market orders first, a new buy ahead of the first resting sell, then
    /// the order they were placed in; without it every new order goes last.
    ///
    /// The order of the book: a new market order goes after the market orders resting and ahead of
    /// everything else, a new buy ahead of the first resting sell, anything else last; a modify keeps
    /// an order where it rests. An if-touched leg of an exit (`OrderBroker::place_exit_leg`) goes
    /// ahead of that exit's limit, and a reduce-only stop or limit placed while a fill is delivered,
    /// which that fill's price is already past, goes ahead of the whole book. Without it every new
    /// order goes last.
    #[serde(default)]
    pub queue_order: bool,
    /// A lone protective stop that the next open gaps through fills even after an entry at that open
    /// reversed the position, opening its size the other way.
    ///
    /// A lone stop of an exit that the next open gaps through is COMMITTED to that open: it stops
    /// being reduce-only, so it fills even after an entry reversed the position, and opens its size
    /// the other way. Not with a market order in the book, and not when another leg of its exit gaps
    /// at the same open. Judged after the strategy has run on a bar, against the next bar's open.
    #[serde(default)]
    pub committed_stops: bool,
    /// A trailing order placed in reaction to a fill starts watching its activation from that point
    /// of the bar, not from the previous bar's close.
    ///
    /// A trailing order placed while a fill is delivered to the strategy waits for its activation
    /// from the next point of the walk, not from the last close the engine marked (which, inside a
    /// bar, is the bar before's).
    #[serde(default)]
    pub trail_from_fill: bool,
    /// A reduce-only order may be placed while nothing is held to reduce; it is checked when it
    /// fills instead.
    ///
    /// A reduce-only order is judged when it FILLS, not when it is placed: it may rest while nothing
    /// is held on its side (a guard placed with the entry it protects), and its fill is capped to the
    /// position then, or dropped. An order list's legs are still judged when the list is placed (its
    /// whole-or-nothing law). BACKTEST-ONLY, for the reference match (the owner's ruling of
    /// 2026-11-10): no live broker rests such an order, so live the order language sends an exit
    /// issued with its entry as that entry's OTO child instead (`vike_tactics`), and this rule is
    /// what `vike_model::OrderBroker::rests_reduce_only_while_flat` answers here.
    #[serde(default)]
    pub reduce_only_at_fill: bool,
}

impl InBarRules {
    /// Every rule that is ON, as its dotted path under `[exchange]` (`in_bar.path_walk`): what
    /// [`crate::ProfileExchange::stated_keys`] reports of this table. A rule written `false` states nothing (it
    /// asks for what an absent key gives). Exhaustive, so a rule added is a compile error here until it is listed.
    #[must_use]
    pub fn stated_keys(&self) -> Vec<&'static str> {
        let InBarRules {
            path_walk,
            fill_at_close,
            price_order,
            ties_in_placement_order,
            queue_order,
            committed_stops,
            trail_from_fill,
            reduce_only_at_fill,
        } = *self;
        [
            ("in_bar.path_walk", path_walk),
            ("in_bar.fill_at_close", fill_at_close),
            ("in_bar.price_order", price_order),
            ("in_bar.ties_in_placement_order", ties_in_placement_order),
            ("in_bar.queue_order", queue_order),
            ("in_bar.committed_stops", committed_stops),
            ("in_bar.trail_from_fill", trail_from_fill),
            ("in_bar.reduce_only_at_fill", reduce_only_at_fill),
        ]
        .into_iter()
        .filter_map(|(key, on)| on.then_some(key))
        .collect()
    }
}
