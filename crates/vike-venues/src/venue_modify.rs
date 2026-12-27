//! `ModifySemantics` — the per-venue declaration of **what a modify's quantity MEANS**, and the one
//! venue fact the pre-trade gate needs in order to stop charging a partially filled order's
//! executed lots twice.
//!
//! # The question this table answers
//!
//! A modify names a quantity. THREE conventions exist, and they disagree about how much MORE the
//! order can still execute:
//!
//! * **in-place, TOTAL** — the venue keeps the order (same venue order id, same executions
//!   attached) and the number is its new TOTAL size. The order can still execute
//!   `new_qty − filled_qty`.
//! * **cancel-replace** — the venue kills the order and rests a FRESH one. A replacement carries no
//!   execution history, so it can execute `new_qty`, on top of whatever the dead order already did.
//! * **in-place, REMAINING** — the order survives, but the number REPLACES its outstanding size, so
//!   the whole `new_qty` is still coming. Arithmetically that is the cancel-replace answer; it is a
//!   separate row because the order IDENTITY differs and because its one implementation in this
//!   workspace is not a venue at all — see "the paper exchange" below.
//!
//! `vike_risk::RiskGate` projects the post-order world as `position + side × qty`, and after a
//! partial fill the account position ALREADY holds that order's own executed lots. Under the
//! in-place convention the executed part is therefore on BOTH sides of that sum — the double count
//! this table exists to remove. Under cancel-replace the same expression is exactly RIGHT, because
//! the replacement really can add `new_qty` on top of the position.
//!
//! ONE expression cannot be right for both, which is why the correction was declared and pinned
//! before it was applied (`crates/vike-execution/tests/engine/partial_fill_modify_accounting.rs`, and the
//! analysis in `docs/superpowers/specs/2026-08-07-partial-fill-amend-accounting.md`). This module is
//! step 2 of the per-venue-capability playbook the root `CLAUDE.md` states: declare the reality,
//! then flip behaviour one row at a time.
//!
//! # ⚠ The risk runs ONE WAY, and the table is shaped around that
//!
//! Today's arithmetic errs CONSERVATIVE: it over-states projected exposure by the executed qty, so
//! it can wrongly DENY a modify and can never wrongly admit one. Subtracting the executed qty on a
//! venue that is really cancel-replace would ADMIT an order the gate should refuse — live money, in
//! the direction that costs.
//!
//! So the arithmetic is asymmetric by construction: [`ModifySemantics::already_in_position`] returns
//! a non-zero value for **exactly one** variant, [`ModifySemantics::InPlaceTotal`], and `0.0` — i.e.
//! today's behaviour, byte-identical — for every other variant AND for any venue string this table
//! does not know. A misclassification among the four conservative arms cannot change a verdict at
//! all; only an `InPlaceTotal` row can, and only an `InPlaceTotal` row needs evidence. That is why
//! [`ModifySemantics::Unknown`] is a first-class NAMED value rather than something to avoid: a venue
//! whose convention has not been established is declared as such and keeps the safe arithmetic.
//!
//! # ⚠ The paper exchange is NOT an unrecognised venue string
//!
//! It is tempting to think a paper or backtest mount runs under a made-up id ("sim", "paper") and so
//! falls into the conservative fallback arm for free. **It does not.** `vike_tradehub_core::make_engine`
//! builds `Engine::new(…, venue, symbol)` with the REAL venue string even when the mount
//! fell back to `vike_paper::ExecutionClientPaper` (a `paper` ceiling, a bridge's
//! `VenueAdapterExecutionOutcome::NotRunning`, or a venue this build does not compile), and
//! `vike_tradehub_core::build_paper_strategy_core_with` does the same with its profile's `venue` — so a paper mount on
//! binance would look this table up and get `InPlaceTotal`.
//!
//! That matters because the paper book implements the THIRD convention:
//! `crates/vike-paper/src/client/modify.rs`'s `modify_resting` assigns `resting.size = q`, i.e. the modify's quantity
//! becomes the size that can still fill. Netting `filled_qty` out of it would let the gate assume
//! `q − filled` while the book executes `q`.
//!
//! So the netting is keyed on the CLIENT FIRST and this table second:
//! `vike_execution::ExecutionClient::modify_semantics` returns `None` for every venue adapter (defer to
//! the venue string, unchanged) and `Some(`[`ModifySemantics::InPlaceRemaining`]`)` for the paper
//! exchange, which travels WITH the client so no mount can forget to declare it.
//!
//! # Evidence classes, per row
//!
//! Rows are read from two places, and each row's doc says which:
//!
//! * **in-tree** — the adapter's own code. Hyperliquid is the strongest row on the table for this
//!   reason: `crates/bridges/hyperliquid/src/execution/state.rs`'s `modify` builds a WHOLE replacement order,
//!   sends it as one `ModifyWire`, and then re-keys the order to the NEW oid the venue returned
//!   (`parse_first_resting_oid`). An adapter that must swap the venue order id after a modify is
//!   cancel-replace, and no vendor doc is needed to see it.
//! * **vendor doc, on the exact case** — the venue's own published statement about modifying a
//!   PARTIALLY FILLED order. This is the evidence class `crate::venue_margin_support` already
//!   accepts and labels, and it is the strongest available without placing a real partially-filled
//!   demo order (see "what would upgrade a row" below).
//!
//! A wire FIELD NAME is NOT evidence and no row rests on one — `quantity`, `newSz`, `qty` and
//! `volume` all read the same under every convention.
//!
//! # The KEY is the bare venue string, and one row is narrower than its key
//!
//! [`modify_semantics`] is keyed on the venue id the engine was mounted with, which has no
//! backend/product axis — while an adapter may route internally. `BINANCE`'s evidence is
//! PERP-specific and its row's doc says so. `venue_modify_tests::modify_semantics_agrees_with_venue_capabilities_supports_modify`
//! pins the two tables against each other (and [`CAPABILITIES_DISAGREEMENTS`] holds a declared exception, none today)
//! rather than letting them drift apart unwatched.
//!
//! # What would upgrade a row
//!
//! Modifying a genuinely partially-filled order on a demo account and reading the venue's reply: an
//! in-place venue reports the SAME order id with the cumulative executed qty preserved, a
//! cancel-replace venue reports a new one. Every roster venue with credentials already has an
//! `#[ignore]`d demo smoke to hang that on. Until then the three `Unknown` rows stay `Unknown`, and
//! that costs nothing but the over-conservative refusal they have always had.

use vike_model::Venue;

/// What a venue's modify does to a resting order's identity and its accumulated executions — the
/// axis that decides how much MORE a modified order can still execute.
///
/// Only [`ModifySemantics::InPlaceTotal`] changes any pre-trade verdict (see the module doc); the
/// other four are four different REASONS for the same conservative arithmetic, kept distinct
/// because "we know it replaces the order", "the number is the REMAINING size", "it cannot be
/// modified at all" and "nobody has established this" are different states of knowledge and age
/// differently.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
pub enum ModifySemantics {
    /// The venue modifies the order IN PLACE: same venue order id, executions stay attached, and the
    /// modify's quantity is the order's new TOTAL — so the still-executable part is
    /// `new_qty − filled_qty`.
    InPlaceTotal,
    /// The venue cancel-replaces: the resting order dies and a FRESH order of the modify's quantity
    /// takes its place, carrying no execution history — so the still-executable part is the whole
    /// `new_qty`, on top of whatever the dead order already executed.
    CancelReplace,
    /// The order survives, but the modify's quantity REPLACES its outstanding size rather than its
    /// total — so the still-executable part is the whole `new_qty`, exactly as under
    /// [`ModifySemantics::CancelReplace`], and netting the executed lots out would let the gate
    /// assume less is coming than the book will actually execute.
    ///
    /// No roster venue declares this. It exists because the R7 PAPER EXCHANGE implements it —
    /// `crates/vike-paper/src/client/modify.rs`'s `modify_resting` assigns `resting.size = q` — and a paper mount
    /// carries the REAL venue string (module doc), so without a row of its own a paper mount on
    /// binance would silently be judged under `InPlaceTotal`. Declared by the CLIENT
    /// (`vike_execution::ExecutionClient::modify_semantics`), never by [`modify_semantics`].
    InPlaceRemaining,
    /// The venue has no native modify at all — the adapter takes `ExecutionClient`'s default no-op
    /// `modify`, so no modify ever reaches a venue and there is no convention to declare.
    Unsupported,
    /// Not established. The conservative default, and the value an unrecognised venue string
    /// resolves to.
    #[default]
    Unknown,
}

impl ModifySemantics {
    /// How much of a modify's requested TOTAL quantity is ALREADY executed and therefore already
    /// reflected in the account position the gate projects against.
    ///
    /// `filled_qty` is the modified order's accumulated execution (`vike_model::OrderRecord`'s
    /// `filled_qty`). **Non-zero for [`ModifySemantics::InPlaceTotal`] and for nothing else** — that
    /// asymmetry is the whole safety argument (module doc), so it is pinned by
    /// `venue_modify_tests::only_in_place_total_subtracts_anything`.
    ///
    /// A non-finite or negative `filled_qty` yields `0.0` rather than propagating: this value is
    /// subtracted from an order quantity inside a risk gate, and a NaN there would make every
    /// `projected > cap` comparison false — silently vacating the ceiling instead of tightening it.
    #[must_use]
    #[inline]
    pub fn already_in_position(self, filled_qty: f64) -> f64 {
        match self {
            ModifySemantics::InPlaceTotal if filled_qty.is_finite() && filled_qty > 0.0 => {
                filled_qty
            }
            _ => 0.0,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The per-venue rows. Each cites what it was read from, and names its evidence class.
// ---------------------------------------------------------------------------------------------

/// Binance USDⓈ-M futures — `crates/bridges/binance/src/execution/rest/perp.rs`'s `modify_order` sends
/// `PUT /fapi/v1/order` addressed by `origClientOrderId`, carrying `quantity`.
///
/// VENDOR DOC, on the exact case: the Modify Order endpoint documents the modify of a partially
/// filled order as failing "when the order is in partially filled status and the new `quantity` <=
/// `executedQty`" — a rule that only means anything if `quantity` is the order's TOTAL, executed
/// part included. The response carries the SAME `orderId`. Corroborated in-tree: an OPEN binance
/// order is reported WITH its accumulated execution (`crates/bridges/binance/src/family/recon.rs`
/// reads `executedQty` into `filled_qty`), i.e. executions stay attached to a still-resting order.
///
/// ⚠ **THE EVIDENCE IS PERP-ONLY, AND THE KEY IS NOT.** binance's exec half routes spot vs
/// perp internally (`crates/bridges/binance/src/execution/mod.rs`'s `split_symbol`, on the `.P` suffix) while
/// this table is keyed on the bare string `"binance"`. The row is sound today because binance SPOT
/// modifies only by `POST /api/v3/order/cancelReplace` (`crates/bridges/binance/src/execution/rest/spot.rs`'s
/// `VenueRestBinanceSpot::modify_order`), which is [`ModifySemantics::CancelReplace`] — the ANTI-conservative
/// direction for this row — but it is sent with `cancelRestrictions=ONLY_NEW`, so the venue refuses
/// it for an order that has executed and the gate never nets a `filled_qty` out of a spot modify.
/// **Modifying a partly filled spot order means splitting this row per product before that lands, not
/// after.**
/// `crates/bridges/binance/tests/offline/modify_semantics_scope.rs`'s
/// `spot_modifies_only_untouched_orders_so_the_binance_modify_row_stays_sound` is the tripwire that fires
/// the moment that restriction goes.
pub const BINANCE: ModifySemantics = ModifySemantics::InPlaceTotal;

/// OKX SWAP — `crates/bridges/okx/src/execution/rest/mod.rs`'s `modify_order` sends
/// `POST /api/v5/trade/amend-order` addressed by `clOrdId`, carrying `newSz` (in contracts).
///
/// VENDOR DOC, on the exact case: modifying a partially-filled order with a `newSz` less than or
/// equal to the already-filled quantity moves the order to FILLED — again a rule that presumes
/// `newSz` is the total. The reply carries the same `ordId`. Corroborated in-tree:
/// `crates/bridges/okx/src/reconcile/mod.rs` reads `accumulated_fill_size` off an OPEN order.
pub const OKX: ModifySemantics = ModifySemantics::InPlaceTotal;

/// Bybit V5 linear perp — `crates/bridges/bybit/src/execution/rest/mod.rs`'s `modify_order` sends
/// `POST /v5/order/amend` addressed by `orderLinkId`, carrying `qty`.
///
/// VENDOR DOC: `qty` is documented as "Order quantity after modification", a partially filled order
/// is explicitly modifiable, and the ack returns the ORIGINAL `orderId`/`orderLinkId`. Corroborated
/// in-tree: `crates/bridges/bybit/src/reconcile/mod.rs` reads `cumExecQty` off an OPEN order, so
/// executions demonstrably survive on a resting bybit order.
pub const BYBIT: ModifySemantics = ModifySemantics::InPlaceTotal;

/// Hyperliquid — the one row that needs no vendor doc. `crates/bridges/hyperliquid/src/execution/state.rs`'s
/// `modify` builds a whole replacement order out of the modified terms, submits it as a single
/// `ModifyWire`, then reads the NEW oid out of the reply (`parse_first_resting_oid`), swaps it in
/// under the same cloid and retires the old one. A replacement order carries no execution history,
/// so `position + new_qty` — the arithmetic every other arm keeps — is the CORRECT projection here.
pub const HYPERLIQUID: ModifySemantics = ModifySemantics::CancelReplace;

/// Aster perp — HELD CONSERVATIVELY. `crates/bridges/aster/src/execution/rest/perp.rs`'s `modify_order` is a
/// binance-fapi clone by shape (`PUT /fapi/v3/order`, `origClientOrderId` + `quantity`), and its own
/// doc says so — but a FORK's shape is an analogy, not this venue's statement about its own
/// partially-filled modify, and the same reasoning already holds
/// `crate::venue_margin_support`'s `ASTER` row conservative. Aster additionally runs against
/// MAINNET in practice (no testnet credentials are configured, see the root `CLAUDE.md`), so a
/// wrong `InPlaceTotal` here would be anti-conservative on a REAL account. Upgrade it with a demo
/// modify, not with the binance row.
pub const ASTER: ModifySemantics = ModifySemantics::Unknown;

/// cTrader — HELD CONSERVATIVELY. `crates/bridges/ctrader/src/execution/mod.rs`'s `modify` enqueues a
/// `ProtoOaAmendOrderReq` carrying `volume` against an existing `order_id`, and the venue answers
/// with `ORDER_REPLACED`, which reads in-place — but the protobuf field name is not evidence and
/// nothing in tree establishes what a modify does to a partially filled cTrader pending order.
pub const CTRADER: ModifySemantics = ModifySemantics::Unknown;

/// Interactive Brokers — HELD CONSERVATIVELY. `crates/bridges/vike-ibkr/src/execution/commands.rs`'s `modify`
/// calls the transport's `modify_order`, which re-places under the SAME order id (the
/// TWS convention), so this is very likely in place — but "very likely" is the wrong standard for
/// the one arm that can admit an order the gate should refuse.
pub const IBKR: ModifySemantics = ModifySemantics::Unknown;

/// Deribit — `private/edit`: `crates/bridges/deribit/src/execution/rest.rs`'s `VenueRestDeribit::edit_order` edits
/// the resting LIMIT order IN PLACE (same venue order id, same label) and carries the new TOTAL size
/// in `amount` (a price-only modify sends the resting size, because the method requires one). The
/// quantity very likely is a total, not a remainder (the vendor doc calls `amount` "the requested order
/// size"), but "very likely" is the wrong standard for the one arm that can admit an order the gate
/// should refuse, and no partly filled edit has been measured on the testnet: so the row is held
/// [`ModifySemantics::Unknown`], like IG's. Promote it to `InPlaceTotal` (and add the venue to
/// `the_in_place_set_is_exactly_the_evidence_backed_three`) with that measurement.
pub const DERIBIT: ModifySemantics = ModifySemantics::Unknown;

/// OANDA — order REPLACE: `crates/bridges/oanda/src/execution/mod.rs`'s `build_replace_body` sends
/// `PUT /v3/accounts/{id}/orders/@{order_client_id}` with the WHOLE replacing order. The venue cancels the
/// resting order and creates a NEW one under a new venue order id (`replacesOrderID` /
/// `replacedByOrderID`), which is [`ModifySemantics::CancelReplace`] by the vendor's own words: a
/// fresh order carries no execution history, so `position + new_qty` is the right projection.
/// The client id is carried onto the replacement, so the platform sees one order.
///
/// VENDOR DOC + adapter shape, not yet a LIVE proof (a demo replace is the evidence class that
/// upgrades the other rows); the row is the conservative arithmetic either way (module doc).
pub const OANDA: ModifySemantics = ModifySemantics::CancelReplace;

/// IG — HELD CONSERVATIVELY. `crates/bridges/ig/src/execution/mod.rs`'s `ExecutionClientActorCommand::Modify` arm sends
/// `PUT /workingorders/otc/{dealId}` v2 (level, type, timeInForce, goodTillDate): the order keeps its
/// `dealId`, so this reads in place — but the endpoint has NO size field, a modify naming a different
/// size is refused by the adapter (`OrderModifyRejected`), and nothing in tree establishes what a
/// modify does to a partially-filled working order. `InPlaceTotal` is the one arm that can admit an
/// order the gate should refuse, so it is not claimed; upgrade it with a demo modify of a
/// partially-filled order, not by analogy.
pub const IG: ModifySemantics = ModifySemantics::Unknown;

/// FXCM — HELD CONSERVATIVELY. `crates/bridges/fxcm/src/execution/mod.rs`'s `ExecutionClientActorCommand::Modify` arm sends
/// ForexConnect `EditOrder` (`fcshim.cpp`'s `forex_connect_edit_order`): the order keeps its venue order id, so
/// this reads in place — but the wire carries the RATE only (an entry's size change is refused by the
/// adapter; a bound exit's size moves only in whole trades, by venue orders the bridge adds or deletes,
/// MEASURED 2026-11-09) and nothing in tree establishes what an edit does to a partially filled entry order.
/// `InPlaceTotal` is the one arm that can admit an order the gate should refuse, so it is not
/// claimed; upgrade it with a demo modify of a partially filled order, not by analogy.
pub const FXCM: ModifySemantics = ModifySemantics::Unknown;

/// Dukascopy — HELD CONSERVATIVELY. The sidecar's `modify` command (`StrategyBridge.java`'s `handleModify`)
/// calls `IOrder.setOpenPrice` / `setRequestedAmount` on the resting order, so the order and its id survive
/// and this reads in place; the JForex javadoc allows `setRequestedAmount` only on an `OPENED` order (it
/// throws for a partly filled one) and `setOpenPrice` for the pending part of a partly filled one, which is
/// not the same thing as "the quantity is the new total". A stop-loss or take-profit is a price on the
/// whole order: its size is refused in words (`handleStopModify`, MEASURED 2026-11-09). `InPlaceTotal` is the one arm that can admit an
/// order the gate should refuse, so it is not claimed; upgrade it with a demo modify of a partially-filled
/// order, not by analogy.
pub const DUKASCOPY: ModifySemantics = ModifySemantics::Unknown;

/// Polymarket CLOB — no `modify` override; a re-quote is cancel-then-submit at the caller, which
/// produces a NEW order with its own order client id and never reaches this axis.
pub const POLYMARKET: ModifySemantics = ModifySemantics::Unsupported;

/// Alpaca — no `modify` override in the adapter; the default no-op applies.
pub const ALPACA: ModifySemantics = ModifySemantics::Unsupported;

// vike:new-venue:row /// TODO(new-venue: {venue}): `Unsupported` is the scaffolded value because a fresh bridge wires no
// vike:new-venue:row /// `modify` override, and `modify_semantics_agrees_with_venue_capabilities_supports_modify` requires
// vike:new-venue:row /// exactly that while `venue_caps` says `supports_modify: false`. Move BOTH together.
// vike:new-venue:row pub const {VENUE}: ModifySemantics = ModifySemantics::Unsupported;
// vike:new-venue:row
/// The registry: the declared [`ModifySemantics`] for a canonical venue string — one arm per
/// [`vike_model::VENUES`] entry, mirroring `crate::venue_margin_support`'s
/// `venue_margin_support`. An unrecognised venue returns [`ModifySemantics::Unknown`], the
/// conservative arithmetic.
///
/// ⚠ **A PAPER MOUNT DOES NOT LAND IN THAT FALLBACK ARM** — it carries the real venue string, so it
/// is the CLIENT's `vike_execution::ExecutionClient::modify_semantics` that keeps it conservative, not
/// this function. The module doc's "the paper exchange" section is the authority.
///
/// [`ModifySemantics::InPlaceRemaining`] is deliberately unreachable here: no venue declares it, and
/// `the_registry_never_serves_the_client_only_row` pins that.
#[must_use]
pub fn modify_semantics(venue: Venue) -> ModifySemantics {
    match venue {
        Venue::Binance => BINANCE,
        Venue::Bybit => BYBIT,
        Venue::Okx => OKX,
        Venue::Deribit => DERIBIT,
        Venue::Oanda => OANDA,
        Venue::Ig => IG,
        Venue::Fxcm => FXCM,
        Venue::Dukascopy => DUKASCOPY,
        Venue::Polymarket => POLYMARKET,
        Venue::Ibkr => IBKR,
        Venue::Ctrader => CTRADER,
        Venue::Alpaca => ALPACA,
        Venue::Aster => ASTER,
        Venue::Hyperliquid => HYPERLIQUID,
        // vike:new-venue:row Venue::{Venue} => {VENUE}, // TODO(new-venue: {venue}): a NAMED row, never the Unknown fallback
        Venue::User | Venue::Sim => ModifySemantics::Unknown,
    }
}

/// Does `venue`'s modify send the order's LIFETIME to the venue again, read off the resting request? Then an
/// order whose lifetime nobody knows (`vike_model::OrderRecord`'s `lifetime_unknown`: rebuilt from a venue
/// report) cannot be modified without changing it in silence, and the engine refuses the modify by name
/// (`vike_execution::Engine::modify_order`). A venue that keeps the order's lifetime itself takes the modify
/// as it always did. An unrecognised venue string is `true`: nobody has read its modify, and a refusal is safe.
/// Read from each adapter's modify, one NAMED row per roster venue.
#[must_use]
pub fn modify_sends_lifetime(venue: Venue) -> bool {
    match venue {
        // Spot only: `crates/bridges/binance/src/execution/rest/spot.rs`'s `modify_order` cancel-replaces with the order's
        // `timeInForce`; the perp's `PUT` sends none. The key has no product axis, so the row is the spot's.
        Venue::Binance => true,
        // `crates/bridges/deribit/src/execution/rest.rs`'s `edit_params_on` states `post_only` on every edit.
        Venue::Deribit => true,
        // `crates/bridges/oanda/src/execution/mod.rs`'s `build_replace_body_on`: the WHOLE replacing order.
        Venue::Oanda => true,
        // `crates/bridges/vike-ibkr/src/execution/commands.rs`'s `modify` re-places the whole order (`map_order_request`).
        Venue::Ibkr => true,
        // `crates/bridges/hyperliquid/src/execution/state.rs`'s `modify` builds a WHOLE replacement order.
        Venue::Hyperliquid => true,
        // `crates/bridges/bybit/src/execution/rest/mod.rs`'s `modify_order`: symbol, id, qty and price only.
        Venue::Bybit => false,
        // `crates/bridges/okx/src/execution/rest/mod.rs`'s `modify_order`: instrument, id, size and price only.
        Venue::Okx => false,
        // `crates/bridges/aster/src/execution/rest/perp.rs`'s `modify_order`, the family's `PUT`: quantity and price only.
        Venue::Aster => false,
        // `crates/bridges/ig/src/execution/lifecycle.rs`'s `build_modify_body` states the one lifetime every
        // working order here rests under, whatever the request says.
        Venue::Ig => false,
        // A price and a volume on the venue's own order id (`crates/bridges/ctrader/src/execution/mod.rs`'s `modify`).
        Venue::Ctrader => false,
        // `crates/bridges/fxcm/src/transport/sys.rs`'s `edit_order_rate` moves the rate only.
        Venue::Fxcm => false,
        // `setOpenPrice` and `setRequestedAmount` on the pending JForex order.
        Venue::Dukascopy => false,
        // No modify leaves the process ([`ModifySemantics::Unsupported`]).
        Venue::Polymarket | Venue::Alpaca => false,
        // vike:new-venue:row Venue::{Venue} => true, // TODO(new-venue: {venue}): does its modify send the order's lifetime again?
        Venue::User | Venue::Sim => true,
    }
}

/// Is the `qty` of `venue`'s reconcile open-order row (`vike_model::OrderStatusReport::qty`) the order's
/// TOTAL size, in the unit the bridge places `OrderRequest::qty` in? Then a reconcile pass may compare it with
/// the book's order (`vike_execution::recon::diff_order_terms`: a lost size modify), and its confirm adopts it as a
/// modify's answer does (`OrderModified::new_qty` is a TOTAL). `false` where the row's size is the REMAINING
/// one, or not proven to be the total, and for an unrecognised venue string: the size is then not compared.
/// Read from each bridge's reconcile parser, one NAMED row per roster venue; a combo's size is never
/// compared whatever its row says (the core skips it).
#[must_use]
pub fn report_quantity_is_total(venue: Venue) -> bool {
    match venue {
        // `crates/bridges/binance/src/family/recon.rs`'s `parse_order_row` reads `origQty` (contracts on
        // COIN-M, as its exec places them); `crates/bridges/binance/src/execution/rest/algo.rs`'s
        // `parse_perp_open_algo_orders` reads an untriggered algo order's `quantity`.
        Venue::Binance => true,
        // The binance family's `parse_order_row` (`crates/bridges/aster/src/reconcile.rs`).
        Venue::Aster => true,
        // `crates/bridges/bybit/src/reconcile/mod.rs`'s `parse_orders` reads `qty`, the order size
        // (`leavesQty` is the remainder, by the vendor doc).
        Venue::Bybit => true,
        // `crates/bridges/okx/src/reconcile/mod.rs`'s `parse_orders_pending` and `parse_algo_pending` read
        // `sz` (contracts, times `ctVal`, as its exec divides them).
        Venue::Okx => true,
        // `crates/bridges/deribit/src/reconcile/mod.rs`'s `parse_order_row` reads `amount` (USD on an inverse
        // book, as its exec sends it). A combo's amount is per combo unit and is skipped by the core.
        Venue::Deribit => true,
        // `crates/bridges/hyperliquid/src/reconcile/mod.rs`'s `parse_orders` reads `origSz` (`sz` is
        // the remainder, only a fallback).
        Venue::Hyperliquid => true,
        // `crates/bridges/vike-ibkr/src/reconcile/cpapi.rs`'s `parse_order_reports` (filled + remaining) and
        // `crates/bridges/vike-ibkr/src/reconcile/socket.rs`'s `parse_socket_order_reports` (`totalQuantity`).
        Venue::Ibkr => true,
        // `crates/bridges/polymarket/src/reconcile/mod.rs`'s `parse_order_reports` reads
        // `original_size` (`size_matched` is the filled part).
        Venue::Polymarket => true,
        // `crates/bridges/oanda/src/reconcile/mod.rs`'s `parse_order_reports` reads the pending order's `units`.
        Venue::Oanda => true,
        // `crates/bridges/ig/src/reconcile/mod.rs`'s `parse_all_working_orders` reads `orderSize`: a working
        // order fills whole into a position.
        Venue::Ig => true,
        // `crates/bridges/dukascopy/src/reconcile/mod.rs`'s `order_reports` reads the sidecar's `requested`
        // (the units asked for); its protection rows copy the local order's size, so they compare equal.
        Venue::Dukascopy => true,
        // `crates/bridges/alpaca/src/reconcile/mod.rs`'s `parse_orders` reads `qty` (`filled_qty` beside it).
        Venue::Alpaca => true,
        // `crates/bridges/ctrader/src/reconcile/mod.rs`'s `order_report` sums only the legs of a split exit that
        // still rest (its `merge_leg`), so a row can be the REMAINING size: not compared.
        Venue::Ctrader => false,
        // `crates/bridges/fxcm/src/reconcile/mod.rs`'s `parse_orders_with` reads the shim's `getAmount()`, the
        // CURRENT amount (a bound exit's is cut on a partial close), not proven the original: not compared.
        Venue::Fxcm => false,
        // vike:new-venue:row Venue::{Venue} => false, // TODO(new-venue: {venue}): is its reconcile row's qty the order's TOTAL size?
        Venue::User | Venue::Sim => false,
    }
}

/// The venues where [`modify_semantics`] and `crate::venue_caps`'s `supports_modify` legitimately
/// DISAGREE, each paired with the reason — the declared-exception list for
/// `modify_semantics_agrees_with_venue_capabilities_supports_modify`.
///
/// ⚠ **A row here is a promise that the disagreement was REASONED, not that it is harmless.** Read
/// the reason before adding one, and prefer moving a value to adding a row.
///
/// ⚠ **This is a PUBLIC table rather than a test-local const, and the reason is the defect that put
/// it here.** The two tables it reconciles are flattened into one record per venue by
/// `vike_docs`'s `venue_record`, which the released `venues.json` carries and the product
/// pages render. A page reading `supports_modify: false` beside `modify_semantics: "unknown"` has
/// every reason to conclude the export contradicts itself — the pair reads as a bug, and a
/// generated page that led with `modify_semantics` told a reader modifying was SUPPORTED on a venue
/// whose exported caps row says it is not. The reason lives here, next to the values it reconciles,
/// so the renderer can carry it rather than restate it: one authority, consulted through
/// [`modify_capabilities_note`], and no second copy to rot.
///
/// **EMPTY since the socket backend learned to modify** (2026-10-16): the one row this list ever held was
/// `ibkr`, whose `capabilities_for("ibkr")` was the SOCKET row (no modify) while the Client Portal backend's row
/// (`IBKR_CPAPI`) modified. `crates/bridges/vike-ibkr/src/transport/socket/seam.rs`'s `modify_order` re-places
/// the order under its own id, both backends modify now, `IBKR_CPAPI` is gone and the two tables agree.
/// The list stays because the two tables are still keyed differently (a future backend split would need
/// a row again), and `an_incoherent_modify_pair_is_explained_and_a_coherent_one_is_not` still holds the
/// rendered export to it.
pub const CAPABILITIES_DISAGREEMENTS: &[(&str, &str)] = &[];

/// The declared reason [`modify_semantics`] and `supports_modify` disagree for `venue`, or `None`
/// when the two tables agree — [`CAPABILITIES_DISAGREEMENTS`] as a lookup.
///
/// Consumers that flatten both facts into one view (the docs-data export, and the product pages
/// downstream of it) render this beside the pair so a reader is told WHY it looks contradictory,
/// instead of being left to guess which of the two is the bug.
#[must_use]
pub fn modify_capabilities_note(venue: &str) -> Option<&'static str> {
    CAPABILITIES_DISAGREEMENTS.iter().find(|(v, _)| *v == venue).map(|(_, why)| *why)
}

#[path = "venue_modify_tests.rs"]
#[cfg(test)]
mod venue_modify_tests;
