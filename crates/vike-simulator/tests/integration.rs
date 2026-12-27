//! `integration` — vike-simulator's grouped integration suites as ONE test binary: the golden-fixture /
//! second-oracle suite (`tests/parity/`), the fill-realism knob gates (`tests/fills/`), the
//! backtest-side law gates (`tests/laws/`) and the live-`RiskGate` <-> `OrderBrokerSimulator` reconciliation
//! (`tests/riskgate_simbroker_parity/`). They were four binaries (`parity`, `fills`, `laws`,
//! `riskgate_simbroker_parity`) of one configuration (no feature but the self dev-dependency's
//! `test-support`), so one link where four were.
//!
//! **Test-binary consolidation (CI cost, not behavior).** The workspace ships hundreds of integration
//! test FILES, and cargo links a separate test BINARY per top-level `tests/*.rs`. Each former
//! `tests/<name>.rs` of the three groups is `tests/{parity,fills,laws}/<name>.rs`, included below as a
//! plain module: the tests, their names, their bodies and their fixtures are byte-unchanged, only the
//! binary they link into. Run one by name exactly as before, with this binary in the `--test` slot:
//!
//! ```sh
//! cargo test -p vike-simulator --test integration                          # every suite here
//! cargo test -p vike-simulator --test integration -- broker_sim_bit_parity  # one test by name, as before
//! ```
//!
//! The group members are FLAT modules, so their names did not change; `riskgate_simbroker_parity` keeps
//! its own module (its children share items of its root through `use super::*`), so its tests are named
//! `riskgate_simbroker_parity::<child>::<test>`. Its children stayed where they were, so a proptest
//! failure seed of `riskgate_simbroker_parity/property_tests.rs` would still sit beside it as
//! `riskgate_simbroker_parity/props.proptest-regressions` (proptest derives the file from the source).
//!
//! # The parity members (each keeps its own module doc: read those for what each gate proves)
//!
//! - `r1_parity` / `r3_parity` / `r4_parity` — the R1/R3/R4 golden gates against the FROZEN
//!   fixtures under `fixtures/r{1,3,4}/` (paths are `CARGO_MANIFEST_DIR`-anchored, so the move is
//!   inert). Those bytes were exported from the Python app and every exporter was deleted by
//!   `751de662`, so the committed bytes ARE the oracle: what these three prove is that THIS code
//!   has not changed its arithmetic unnoticed, NOT that anything still agrees with a running
//!   Python — `docs/decisions/0021-python-oracle-retired-vike-is-the-reference.md`. (All three
//!   described themselves as "parity vs the Python oracle" until 2026-08-28; the fixtures'
//!   provenance is unchanged, the ongoing-comparison reading was never true after `751de662`.)
//!   ⚠ Their bit-exactness is portable by CONSTRUCTION, which is NOT the usual reason a pinned
//!   constant survives a platform change.
//!   `docs/decisions/0032-transcendentals-come-from-the-libm-crate-not-the-platform.md` is about a
//!   constant that holds only because two platform libms agreed on the inputs it happened to
//!   sample. That hazard does not reach these three: as of 2026-08-28 every module they drive —
//!   `vike-fills`' cost scalars, `crates/vike-marketdata/src/consolidator.rs`,
//!   `crates/vike-model/src/orders/fill_trigger.rs`, `crates/vike-model/src/money/fill.rs`,
//!   `crates/vike-model/src/scalar.rs`, `crates/vike-simulator/src/engine.rs`'s `StrategyEngine`,
//!   `crates/vike-backtest-vectorized/src/lib.rs`'s `fast_portfolio_backtest`,
//!   `crates/vike-simulator/src/test_support/fixtures.rs`, `strategies/portfolio/rotation_top_k.rs`,
//!   `crates/vike-portfolio/src/sizing.rs` and
//!   `crates/vike-execution/src/account.rs` — reaches no transcendental and no `powi` at any arity,
//!   only `+ - * /`, which IEEE 754 requires to be correctly rounded (the kernel's market-impact path
//!   reaches `libm::pow` through `vike_fills::market_impact`, the libm CRATE, and r3 never arms it). Grep those modules for a
//!   libm-class call before trusting this paragraph; introducing one is what would make these
//!   fixtures platform-sensitive, and nothing else in the suite would say so.
//! - `engine_kernel_parity` — the event engine (`StrategyEngine`) reconciled against the vectorized
//!   kernel (`VectorBacktestEngine`): the workspace's second oracle, as a gate.
//! - `rhai_parity` — the SP1 acceptance gate: a Rhai script and its Rust twin produce a
//!   byte-identical `TradingRecord`.
//! - `modify_refusal_order_parity` — a modify refused for two reasons at once (the engine's price rule and a halted
//!   account's status) is heard with the same one, the price rule's `ModifyRejected`, in the backtest engine and on a
//!   paper mount of the live core: the simulator's refusals meet a modify in the core's order.
//! - `multi_symbol_read_parity` — the READ half of the multi-symbol lane: `position`/`price`/`bars`
//!   answer about the named symbol in BOTH the backtest engine and the live core.
//! - `input_live_parity` — decision 0271's as-of agreement: a strategy's input read at every decision is
//!   the same bar in the backtest engine and the live core, from a stored history and from the bar lane, at its
//!   `on_bar` and at its `on_bar_step` (plain and portfolio lanes) alike.
//! - `bare_symbol_live_parity` — the owner's Q1 of 2026-12-02: a bar carries its bare symbol in a backtest that
//!   states its venue, as on the live core, so a strategy routing on it trades alike and the broker prices its name.
//! - `closed_trades_live_parity` — decision 0271 item 8: a strategy's closed trades read at every decision
//!   are the same rows in the backtest engine and a paper mount of the live core, bar indices included.
//! - `count_bars_live_parity` — decision 0315: a strategy on trade-count (`60t`) bars, a burst of two bars in one
//!   millisecond among them, gets the same fills, `now()`, equity and closed trades in the backtest engine's count run
//!   and on the history stepper's count door of the live core, at the next open and under `fill = "close"`, each fill
//!   booked in the bar of the step it happens in (the owner's Т1, Т2); a rebalance there is refused by name (Т3).
//! - `count_trade_hook_live_parity` — decision 0315 point 7: a live core handed each count bar's close right before its
//!   closing trade (the datahub's delivery order) hears the tick lane's hooks (the closing trade's reads its bar closed).
//! - `now_live_parity` — the owner's ruling of 2026-11-30: `OrderBroker::now` answers the bar's close through
//!   `on_bar` in the backtest engine and a paper mount of the live core alike, and no fill moves.
//! - `equity_live_parity` — the one equity law (`vike_execution::delta_equity`): a book of three holdings, bought,
//!   partly sold and topped up, reads the same equity bits at every bar hook and at the end in the backtest (both
//!   lanes) and on a paper mount of the live core.
//! - `emulated_ends_parity` — an emulated parent's end is the live core's on the simulator too: its owner's cancel
//!   `Canceled` by its user, its law's end `Filled` when done, under the same id.
//! - `emulated_one_law` — decision 0275: one tape of touches, venue fills and owner verbs gives the same child
//!   orders from the live core's emulated orders and the simulator's (it reuses `emulated_orders`' helpers).
//! - `untagged_order_events_parity` — order events by DECLARATION (decision 0313): a strategy that hears order
//!   events hears every order's end (one placed with no label too) under the same ids in the backtest engine and in
//!   the live core, one that declares it hears none hears none on either, and both hear the same fills, on the bar
//!   and the tick lane, by the close a held stop fires, and when a held order is refused at its release.
//! - `rebalance_live_parity` — the rebalance's §6.1/§6.2: `rebalance_scenarios`' scenarios give the same children's
//!   fills, lifecycle (`Accepted`, end), every hook's reads, closed trades and final book in the backtest (both lanes)
//!   and on a paper mount of the live core
//!   (every scenario, S9's refused modify held alike on its own too); and a strategy file's rebalance, through the SDK
//!   on both engines, gives the same orders.
//! - `start_live_parity` — before its first bar closes a strategy reads no bar (`on_start`, the start's status, the
//!   fill of `on_start`'s order), and every later hook the bars closed by it, in the backtest (both lanes) and on the
//!   live core alike.
//! - `status_queue_live_parity` — a halt and its resume between two hooks are both told, in order, with the read
//!   inside each hook agreeing, and the halt's `pause` cancels the resting order, in the backtest and on the live core
//!   alike (the owner's В4).
//! - `tick_bars_live_parity` — a tick backtest reads closed bars as the live core does: a quote hook the bars closed
//!   by its quote, `index()` their count less one, the warm-up counted in them.
//!
//! # The fills members
//!
//! The opt-in FILL-REALISM knob gates and the fill-path gates beside them: `impact_slippage` (bar lane),
//! `impact_lanes` (the TICK and L2 replay lanes), `slippage_amount`, `latency_model`, `queue_model`,
//! `stale_price_wait`, `properties_fills`, `fee_schedule_engine`, `equity_sampling`, `knob_composition`
//! (the knobs COMPOSED, so a pair cannot silently cancel out), `fill_gate_sequence` (ONE gate sequence
//! for the frozen and the queued tick lanes), `funding_source`, `book_replay`, `maker_backtest`
//! (the `SpreadMaker` strategy file through `OrderBrokerSimulator`'s `OrderBroker` impl), `heard_events`
//! (the four hooks a live mount hears beside its market, a traded leg on another venue, a fill heard before its
//! order's end, and order events heard by declaration).
//!
//! # The laws members
//!
//! The backtest-side LAW gates: `liquidation_law`, `session_law`, `trigger_law`, `variation_margin`,
//! `time_in_force_expiry_oms`, `option_expiry_settlement`, `resolution_settlement`, `limit_orders_are_gated`,
//! `bar_lane_gate_causes` (each cap of the shared-cash lane drops under its own refusal),
//! `below_min_reversal_count`, `count_bars_law` (a trade-count run reads
//! each bar's own close, decision 0315; on the tick lane a count bar closes with its last trade),`reduce_only_stop`, `paper_tier_preflight`,
//! `post_only_law`, `stop_limit_law`, `take_profit_law`, `market_to_limit_law`, `auction_law`,
//! `release_law`, `iceberg_law`, `trailing_activation`, `trailing_limit_law`, `on_fill_sub_bar`, `inverse_ledger`,
//! `paper_funding`, `shortfall_cover_law`, `oco_law`, `ouo_law`, `ladder_law`, `spot_cash_law`, `combo_law`,
//! `combo_leg_limit_law`, `exercise_law`, `excursions_law` (a trade's MAE/MFE is the shared law's, after the run), and
//! the attributes wave's `attributes_law`, `trailing_take_profit_law`,
//! `trail_percent_law`, `stop_adjust_law`, `auction_to_limit_law`, and decision 0269's `order_broker_law` (the
//! portable order seam by id) with `seam_lanes_agree` (a label changes no fill: one run with labels and without gives
//! the same fills, ids, events, position and equity for a plain market and limit, on the bar and the tick lane),
//! `in_bar_rules` (the in-bar fill rules, each on against off), decision 0271's `input_as_of` (a strategy's input read
//! as of the event, never the bar in progress), `now_per_hook` (what `OrderBroker::now` answers in every hook of the
//! trait, on every lane), decision 0275's `emulated_orders` (a peg and a visible size worked through one child by the
//! live core's law) and decision
//! 0243's `quote_conversion_law` (a symbol quoted in another currency booked at its rate path) and the portfolio
//! run's `portfolio_mounts` (several strategy files over one broker, one mount == the plain run), the mount leverage
//! cap's `mount_leverage_law` (the live core's resting set and drain order, figure for figure), and the rebalance's
//! `rebalance_law` over the scenarios `rebalance_scenarios` holds as data for both engines (each module doc
//! says what it proves; the laws after
//! `stop_limit_law` reuse its helpers, `ouo_law` reuses `oco_law`'s, and `combo_leg_limit_law` and `exercise_law` reuse
//! `combo_law`'s).
//!
//! # What may join, and what stays out
//!
//! Every member is plain: no `#![cfg]` feature gate, no `#[ignore]`d live/heavy test, and no
//! process-global mutation (no `set_var`, no `set_current_dir`). That matters because a plain
//! `cargo test` runs a binary's tests as THREADS in one process: merging a file that mutates process
//! state would turn independent binaries into a race. Three files stay their own binary on purpose
//! (`crates/vike-simulator/CLAUDE.md`'s "Test-binary consolidation"): `tests/r7_gate.rs` and
//! `tests/controller_harness.rs` poll the live core against a wall-clock deadline, and
//! `tests/libm_platform_probe.rs` is the per-crate probe decision 0074 names by that path.
//!
//! The tick, bar and calendar builders the members share are compiled once in the lib, behind
//! `test-support`; a member reaches one as `vike_simulator::test_support::quote`.

// `#[path]` because this file is a test-target CRATE ROOT: a bare `mod r1_parity;` would resolve
// against `tests/` (the root's own directory), not `tests/parity/`.

// The golden-fixture / second-oracle suite.
#[path = "parity/bare_symbol_live_parity.rs"]
mod bare_symbol_live_parity;
#[path = "parity/closed_trades_live_parity.rs"]
mod closed_trades_live_parity;
#[path = "parity/count_bars_live_parity.rs"]
mod count_bars_live_parity;
#[path = "parity/count_trade_hook_live_parity.rs"]
mod count_trade_hook_live_parity;
#[path = "parity/emulated_ends_parity.rs"]
mod emulated_ends_parity;
#[path = "parity/emulated_one_law.rs"]
mod emulated_one_law;
#[path = "parity/engine_kernel_parity.rs"]
mod engine_kernel_parity;
#[path = "parity/equity_live_parity.rs"]
mod equity_live_parity;
#[path = "parity/input_live_parity.rs"]
mod input_live_parity;
#[path = "parity/modify_refusal_order_parity.rs"]
mod modify_refusal_order_parity;
#[path = "parity/multi_symbol_read_parity.rs"]
mod multi_symbol_read_parity;
#[path = "parity/now_live_parity.rs"]
mod now_live_parity;
#[path = "parity/r1_parity.rs"]
mod r1_parity;
#[path = "parity/r3_parity.rs"]
mod r3_parity;
#[path = "parity/r4_parity.rs"]
mod r4_parity;
#[path = "parity/rebalance_live_parity.rs"]
mod rebalance_live_parity;
#[path = "parity/rhai_parity.rs"]
mod rhai_parity;
#[path = "parity/start_live_parity.rs"]
mod start_live_parity;
#[path = "parity/status_queue_live_parity.rs"]
mod status_queue_live_parity;
#[path = "parity/tick_bars_live_parity.rs"]
mod tick_bars_live_parity;
#[path = "parity/untagged_order_events_parity.rs"]
mod untagged_order_events_parity;

// The fill-realism knob gates and the fill-path gates.
#[path = "fills/book_replay.rs"]
mod book_replay;
#[path = "fills/equity_sampling.rs"]
mod equity_sampling;
#[path = "fills/fee_schedule_engine.rs"]
mod fee_schedule_engine;
#[path = "fills/fill_gate_sequence.rs"]
mod fill_gate_sequence;
#[path = "fills/funding_source.rs"]
mod funding_source;
#[path = "fills/heard_events.rs"]
mod heard_events;
#[path = "fills/impact_lanes.rs"]
mod impact_lanes;
#[path = "fills/impact_slippage.rs"]
mod impact_slippage;
#[path = "fills/knob_composition.rs"]
mod knob_composition;
#[path = "fills/latency_model.rs"]
mod latency_model;
#[path = "fills/main_series.rs"]
mod main_series;
#[path = "fills/maker_backtest.rs"]
mod maker_backtest;
#[path = "fills/properties_fills.rs"]
mod properties_fills;
#[path = "fills/queue_model.rs"]
mod queue_model;
#[path = "fills/slippage_amount.rs"]
mod slippage_amount;
#[path = "fills/stale_price_wait.rs"]
mod stale_price_wait;

// The backtest-side law gates.
#[path = "laws/attributes_law.rs"]
mod attributes_law;
#[path = "laws/auction_law.rs"]
mod auction_law;
#[path = "laws/auction_to_limit_law.rs"]
mod auction_to_limit_law;
#[path = "laws/bar_lane_gate_causes.rs"]
mod bar_lane_gate_causes;
#[path = "laws/bar_step_law.rs"]
mod bar_step_law;
#[path = "laws/below_min_reversal_count.rs"]
mod below_min_reversal_count;
#[path = "laws/closed_trades_law.rs"]
mod closed_trades_law;
#[path = "laws/combo_law.rs"]
mod combo_law;
#[path = "laws/combo_leg_limit_law.rs"]
mod combo_leg_limit_law;
#[path = "laws/count_bars_law.rs"]
mod count_bars_law;
#[path = "laws/emulated_orders.rs"]
mod emulated_orders;
#[path = "laws/equity_rebuild.rs"]
mod equity_rebuild;
#[path = "laws/excursions_law.rs"]
mod excursions_law;
#[path = "laws/exercise_law.rs"]
mod exercise_law;
#[path = "laws/iceberg_law.rs"]
mod iceberg_law;
#[path = "laws/in_bar_rules.rs"]
mod in_bar_rules;
#[path = "laws/input_as_of.rs"]
mod input_as_of;
#[path = "laws/instrument_grid_read.rs"]
mod instrument_grid_read;
#[path = "laws/inverse_ledger.rs"]
mod inverse_ledger;
#[path = "laws/ladder_law.rs"]
mod ladder_law;
#[path = "laws/limit_orders_are_gated.rs"]
mod limit_orders_are_gated;
#[path = "laws/liquidation_law.rs"]
mod liquidation_law;
#[path = "laws/market_to_limit_law.rs"]
mod market_to_limit_law;
#[path = "laws/mount_leverage_law.rs"]
mod mount_leverage_law;
#[path = "laws/now_per_hook.rs"]
mod now_per_hook;
#[path = "laws/oco_law.rs"]
mod oco_law;
#[path = "laws/on_fill_sub_bar.rs"]
mod on_fill_sub_bar;
#[path = "laws/option_expiry_settlement.rs"]
mod option_expiry_settlement;
#[path = "laws/order_broker_law.rs"]
mod order_broker_law;
#[path = "laws/ouo_law.rs"]
mod ouo_law;
#[path = "laws/paper_funding.rs"]
mod paper_funding;
#[path = "laws/paper_tier_preflight.rs"]
mod paper_tier_preflight;
#[path = "laws/portfolio_mounts.rs"]
mod portfolio_mounts;
#[path = "laws/post_only_law.rs"]
mod post_only_law;
#[path = "laws/quote_conversion_law.rs"]
mod quote_conversion_law;
#[path = "laws/quotes_law.rs"]
mod quotes_law;
#[path = "laws/rebalance_law.rs"]
mod rebalance_law;
#[path = "laws/rebalance_scenarios.rs"]
mod rebalance_scenarios;
#[path = "laws/reduce_only_stop.rs"]
mod reduce_only_stop;
#[path = "laws/release_law.rs"]
mod release_law;
#[path = "laws/resolution_settlement.rs"]
mod resolution_settlement;
#[path = "laws/seam_lanes_agree.rs"]
mod seam_lanes_agree;
#[path = "laws/session_law.rs"]
mod session_law;
#[path = "laws/shortfall_cover_law.rs"]
mod shortfall_cover_law;
#[path = "laws/spot_cash_law.rs"]
mod spot_cash_law;
#[path = "laws/stop_adjust_law.rs"]
mod stop_adjust_law;
#[path = "laws/stop_limit_law.rs"]
mod stop_limit_law;
#[path = "laws/take_profit_law.rs"]
mod take_profit_law;
#[path = "laws/time_in_force_expiry_oms.rs"]
mod time_in_force_expiry_oms;
#[path = "laws/trading_status_law.rs"]
mod trading_status_law;
#[path = "laws/trail_percent_law.rs"]
mod trail_percent_law;
#[path = "laws/trailing_activation.rs"]
mod trailing_activation;
#[path = "laws/trailing_limit_law.rs"]
mod trailing_limit_law;
#[path = "laws/trailing_take_profit_law.rs"]
mod trailing_take_profit_law;
#[path = "laws/trigger_grid_law.rs"]
mod trigger_grid_law;
#[path = "laws/trigger_law.rs"]
mod trigger_law;
#[path = "laws/variation_margin.rs"]
mod variation_margin;

// The live `RiskGate` <-> backtest `OrderBrokerSimulator` reconciliation matrix (with its property arms).
#[path = "riskgate_simbroker_parity/mod.rs"]
mod riskgate_simbroker_parity;

/// A dropped order's refusal (`vike_model::OrderDrop::reason`, its catalog id and figures) in the screens' words
/// (`vike_errors_table::words`): what a suite compares with the sentence the row always held, byte for byte.
fn said(reason: &vike_errors::KeptError) -> String {
    vike_errors_table::words(&reason.code())
        .unwrap_or_else(|| panic!("the table renders {reason:?}"))
}

/// A dropped order as a screen says it: [`vike_model::OrderDrop`] with its refusal in words ([`said`]).
#[derive(Debug, Clone, PartialEq)]
struct SaidDrop {
    symbol: String,
    reason: String,
    size: f64,
    weight: f64,
}

/// `drops` as a screen says them ([`SaidDrop`]), in order.
fn said_drops(drops: &[vike_model::OrderDrop]) -> Vec<SaidDrop> {
    let said_drop = |d: &vike_model::OrderDrop| SaidDrop {
        symbol: d.symbol.to_string(),
        reason: said(&d.reason),
        size: d.size,
        weight: d.weight,
    };
    drops.iter().map(said_drop).collect()
}
