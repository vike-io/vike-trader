//! Margin-call model — LEAN `DefaultMarginCallModel` semantics over gathered position rows.
//! Rust-native (no Python twin). Twin, verified from source:
//! `Common/Securities/DefaultMarginCallModel.cs` — warning at margin-remaining ≤ 5% of
//! equity; liquidation ONLY when remaining ≤ 0 AND margin used > equity·(1+buffer);
//! biggest LOSERS liquidated first; liquidate only the excess and stop as soon as healthy.
//!
//! PURE: computes intents; the caller (vike-core watchdog, opt-in via `CoreConfig`)
//! mints order client ids and submits through the normal gate path (`OrderDenied` on veto — a margin
//! call can never bypass the RiskGate). Unmarked positions contribute no margin and are
//! never liquidated (LEAN skips groups it cannot price).
//!
//! The rule is [`check_margin_call`]; `vike_execution::check_margin_call_priced` is its gather (it prices the
//! `Account`'s positions into [`MarginPosition`] rows and folds `margin_used`) and documents the pools and the
//! price basis. The simulator's default margin call gathers the same rows at a bar's adverse marks. Cold code
//! behind the codegen fence (decision 0322): every `fn` here is `#[inline(never)]` and non-generic, and the row is
//! plain pub fields.
//!
//! # The backtest's two own modes
//!
//! A backtest may replace the rule with one of two modes the live watchdog never runs. The functions below hold
//! their decisions; the simulator keeps the gather (its folds, the marks) and the execution (a taker fill at the
//! judged mark):
//!
//! - **venue-style** (`venue_style_liquidation`, the pre-law backtest model): the bare trigger
//!   `equity ≤ maint_rate · notional`, no LEAN buffer and no excess plan. [`venue_style_closes_account`] (bar path)
//!   and [`venue_style_closes_symbol`] (tick path) answer only WHETHER it fires, a `bool`; what then closes, in full,
//!   is in the name, and the simulator's loop closes it: every held position, or the triggering symbol alone.
//! - **shortfall cover** (a profile's `[risk.margin_call]`): each position judged in turn against side-weighted
//!   margin rates. [`shortfall_cover_skips`] says which position is never cut (asked before the account is valued),
//!   [`shortfall_cover_short`] whether the account is short of margin, and [`shortfall_cover_cut`] how much it
//!   closes: a multiple of the just-enough size.

use crate::liquidation::{
    LiquidationCandidate, cross_liquidation_plan, partition_pools, pool_breached,
};
use vike_model::events::PositionSide;
use vike_model::{MarginCallConfig, MarginMode};

/// A position-reducing market order the caller should submit (gate-checked, reduce_only).
#[derive(Debug, Clone, PartialEq)]
pub struct LiquidationIntent {
    pub venue: vike_model::Venue,
    pub symbol: vike_marketdata::Symbol,
    pub position_side: PositionSide,
    /// closing side: opposite the position sign
    pub side: i32,
    pub qty: f64,
    /// the index of the [`MarginPosition`] row it closes: the caller's own key when a symbol is not one (two backtest
    /// slots of one symbol)
    pub row: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MarginCall {
    Healthy,
    /// remaining ≤ equity · warn_fraction but not liquidatable yet
    Warning {
        margin_used: f64,
        margin_remaining: f64,
    },
    /// remaining ≤ 0 and used > equity · (1+buffer): reduce these, losers first
    Liquidate(Vec<LiquidationIntent>),
}

/// One position as the rule sees it, one row per position of the `Account` in its insertion order, a flat one
/// (`size == 0.0`) included: the pool partition indexes these rows exactly as it indexed the positions. Every arm
/// skips a flat row, so the gather prices none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarginPosition {
    pub venue: vike_model::Venue,
    pub symbol: vike_marketdata::Symbol,
    pub position_side: PositionSide,
    pub margin_mode: MarginMode,
    /// signed position size
    pub size: f64,
    /// the venue-reported isolated wallet (`None`: not reported — an isolated row is then not judged)
    pub isolated_margin: Option<f64>,
    /// the valuation price (`None`: unpriceable — the LEAN skip)
    pub price: Option<f64>,
    /// unrealized PnL at `price`; `0.0` when unpriced (the silent zero an unmarked position gives)
    pub unrealized_pnl: f64,
    /// an Isolated row's maintenance requirement at `price` and the configured rate; `0.0` otherwise
    pub maintenance: f64,
    /// a Cross row's one-unit gross notional at `price` (`LiquidationCandidate::unit`); `0.0` otherwise
    pub unit: f64,
}

/// THE margin-call rule over gathered rows: the scope-parameterized liquidation law
/// ([`crate::liquidation`] — ONE law, the pool is the parameter), cross pool with the LEAN buffer and
/// losers-first excess-only plan, each isolated position its own zero-buffer pool closed in full, cash never.
/// `margin_used` is the CROSS pool's maintenance, folded by the caller's authority so its bits match that fold.
/// Intents come out cross plan first, then the isolated closes.
#[inline(never)]
pub fn check_margin_call(
    positions: &[MarginPosition],
    equity: f64,
    margin_used: f64,
    config: &MarginCallConfig,
) -> MarginCall {
    // THE pool partition (position insertion order preserved).
    let pools = partition_pools(positions.iter().map(|p| p.margin_mode));

    // Isolated arms: judge each walled-off pool, and remove its equity (wallet + own uPnL)
    // from the cross pool. With no isolated positions this loop is empty and
    // `cross_equity == equity` bit-identically.
    //
    // KNOWN VENUE ASYMMETRY (mode-without-wallet): a venue can report a position Isolated with
    // NO per-position wallet — bybit's `crates/bridges/bybit/src/reconcile/mod.rs`'s
    // `parse_positions` pins `isolated_margin: None` and records the live-probe evidence there
    // (on UTA payloads `parse_trade_mode` never yields Isolated, so only classic-account payloads
    // reach this). Such a position subtracts only its uPnL and skips its local judgment (LEAN skip
    // — never a spurious close), while the UNKNOWN wallet stays inside the account `balance`: the
    // cross pool's equity is OVERSTATED by it and a genuine cross breach is judged LATE. The venue
    // still liquidates the isolated position itself. The fix is parsing a real wallet field once
    // its semantics are verifiable, never a guess.
    //
    // INVARIANT (the other side of the same subtraction): the venue balance folded into the
    // account — `ReconcileSnapshot.balance` — MUST be the TOTAL wallet including isolated
    // allocations (Binance's `balance` and Bybit's `walletBalance` both are); a cross-only
    // balance would make this arm silently DOUBLE-SUBTRACT every reported isolated wallet.
    let mut cross_equity = equity;
    let mut iso_intents: Vec<LiquidationIntent> = Vec::new();
    for &i in &pools.isolated {
        let p = &positions[i];
        if p.size == 0.0 {
            continue;
        }
        cross_equity -= p.isolated_margin.unwrap_or(0.0) + p.unrealized_pnl;
        let (Some(wallet), Some(_)) = (p.isolated_margin, p.price) else {
            continue; // no wallet reported / unpriceable → cannot judge (LEAN skip)
        };
        if pool_breached(wallet + p.unrealized_pnl, p.maintenance, 0.0) {
            iso_intents.push(LiquidationIntent {
                venue: p.venue,
                symbol: p.symbol,
                position_side: p.position_side,
                side: vike_model::closing_side(p.size),
                qty: p.size.abs(), // full close — the loss is capped at the isolated wallet
                row: i,
            });
        }
    }

    // Cross arm: the ONE law with the LEAN buffer, then the losers-first excess-only plan.
    let mut intents: Vec<LiquidationIntent> = Vec::new();
    if pool_breached(cross_equity, margin_used, config.buffer) {
        // candidates in position insertion order (the plan's stable sort keeps ties there); a
        // candidate's id is its row's index
        let mut candidates: Vec<LiquidationCandidate> = Vec::new();
        for &i in &pools.cross {
            let p = &positions[i];
            if p.size == 0.0 || p.price.is_none() {
                continue; // flat, or cannot price → cannot liquidate (LEAN skip)
            }
            candidates.push(LiquidationCandidate {
                id: i,
                size: p.size,
                unit: p.unit,
                unrealized_pnl: p.unrealized_pnl,
            });
        }
        let excess = margin_used - cross_equity;
        for (id, qty) in
            cross_liquidation_plan(candidates, excess, config.maintenance_margin_requirement)
        {
            let p = &positions[id];
            intents.push(LiquidationIntent {
                venue: p.venue,
                symbol: p.symbol,
                position_side: p.position_side,
                side: vike_model::closing_side(p.size),
                qty,
                row: id,
            });
        }
    }
    // Cross plan first, then isolated closes — one deterministic release order for the
    // watchdog's journal-then-submit loop.
    intents.extend(iso_intents);
    if !intents.is_empty() {
        return MarginCall::Liquidate(intents);
    }
    // Warning arm (cross pool only — an isolated pool either breaches or it doesn't).
    if margin_used > 0.0 {
        let remaining = cross_equity - margin_used;
        if remaining <= cross_equity * config.warn_fraction {
            return MarginCall::Warning { margin_used, margin_remaining: remaining };
        }
    }
    MarginCall::Healthy
}

/// The venue-style mode on the bar path: whether the WHOLE account closes, every held position in full. The bare
/// trigger: the pool's `equity` at or under `maint_rate` times its gross `notional`, with no buffer, so a pool with
/// no notional and no equity closes too (the pre-law model, kept bit for bit).
#[inline(never)]
pub fn venue_style_closes_account(equity: f64, notional: f64, maint_rate: f64) -> bool {
    equity <= maint_rate * notional
}

/// The venue-style mode on the tick path: whether the TRIGGERING symbol closes in full, the other positions left
/// standing. The same bare trigger, over a pool with a positive `notional` only.
#[inline(never)]
pub fn venue_style_closes_symbol(equity: f64, notional: f64, maint_rate: f64) -> bool {
    notional > 0.0 && equity <= maint_rate * notional
}

/// The shortfall-cover mode's first question, asked before the account is valued: whether a position of signed
/// `size`, margined at `rate` (its side's), is never cut — a flat position, or a rate not above zero.
#[inline(never)]
pub fn shortfall_cover_skips(size: f64, rate: f64) -> bool {
    size == 0.0 || rate <= 0.0
}

/// The shortfall-cover mode's second question: the account's available margin `equity − margin` (the margin every
/// held position requires at the same mark) when it is short of zero; `None` when the margin is covered.
#[inline(never)]
pub fn shortfall_cover_short(equity: f64, margin: f64) -> Option<f64> {
    let available = equity - margin;
    if available >= 0.0 { None } else { Some(available) }
}

/// The shortfall-cover mode's cut: how much a call closes of a position of signed `size`, margined at `rate`, that
/// [`shortfall_cover_skips`] keeps, the account short by `available` ([`shortfall_cover_short`]) and `unit` one
/// unit's gross notional at the judged mark.
///
/// The just-enough size `|available| / rate / unit`, floored to `step` (`vike_model::floor_to_step`, the floor of a
/// size worked out from money; `0`: no floor), times `cover`; a shortfall
/// below one step closes one whole unit instead (`1`, or the step when that is larger). Never more than the position
/// holds.
#[inline(never)]
pub fn shortfall_cover_cut(
    size: f64,
    rate: f64,
    available: f64,
    unit: f64,
    cover: f64,
    step: f64,
) -> f64 {
    let just_enough = -available / rate / unit;
    let qty = if step > 0.0 {
        let floored = vike_model::floor_to_step(just_enough, step);
        // Below one step its reference closes one whole unit.
        if floored == 0.0 { step.max(1.0) } else { cover * floored }
    } else {
        cover * just_enough
    };
    qty.min(size.abs())
}
