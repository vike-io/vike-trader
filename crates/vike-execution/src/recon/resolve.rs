//! Pure resolution: `ReconcileDivergence`s × policy → `ReconcilePassOutcome` (events to fold + snapshot seed + alerts).
//! Synthetic orders use a reserved order client id namespace (`external_order_client_id`) so re-runs map to the same
//! order — the structural half of idempotency (the fold's trade_id dedup is the other half).
//! Unexplained residual position legs are older than the lookback window, so they anchor before
//! the earliest recovered fill and fold first (`position_events`).
//!
//! **What folds.** Under `hybrid` exactly two kinds fold anything: `MissingFill` and
//! `PositionDrift` (`mode_applies` is the per-kind authority). `MissingTerminal` auto-applies but
//! `events_for` has no arm for it, so it folds an EMPTY list and raises no alert.
//! `JournalDivergence` becomes an investigative alert before the mode is consulted. Neither orphan
//! kind folds under any policy (sections below), and a divergence naming another instance is held
//! under every policy (`mode_applies_divergence`). `OrderTermsDrift` resolves to ONE
//! `OrderModified` to the venue's terms, held everywhere but `synthesize` (its row is
//! `ReconcilePolicy::order_terms`, kept beside the map). A TERMINAL `UnknownOrder` raises nothing at
//! all unless the adoption below folds it: a confirm could not act on it, so its row only ever came back.
//!
//! ## `generate_missing_orders`: UnknownOrder adoption is NARROW
//!
//! `resolve`'s `adopt` parameter (`Option<ReconcileAdoptContext>`; `None` ⇔ `generate_missing_orders` off)
//! is threaded in from `vike-core`'s `ReconcileConfig::generate_missing_orders` /
//! `VIKE_RECONCILE_GENERATE_MISSING` — this crate cannot name that config (down-only layering).
//! With `None`, `UnknownOrder` falls into `events_for`'s catch-all (empty events), so under
//! `hybrid` it quarantines with nothing to one-click adopt. `Some` enables [`adoption_case`]:
//!
//! - **Live (non-terminal) or unexecuted unknown orders synthesize NOTHING that folds.** A live
//!   order's executions arrive as `MissingFill` divergences with REAL venue trade-ids while it is
//!   inside the lookback; a cumulative fill here as well would double-book the same activity under
//!   two trade-ids in one pass.
//! - **A terminal unknown order whose executions are visible in THIS pass's fill reports**
//!   ([`ReconcileAdoptContext::pass_fill_order_ids`]) likewise defers entirely to the fill lane.
//! - **Only a terminal unknown order with executed qty and NO fill report in-pass** (its fills fell
//!   outside the lookback, so the fill lane can never book them) synthesizes the adoption: an
//!   external-order-client-id `OrderAccepted` (order-client-id-less reports only, `MissingFill` parity) plus ONE `Fill`
//!   for the report's cumulative `filled_qty` at `average_price`, deterministic
//!   `trade_id = EXT-ORD-{venue}-{venue_order_id}`. Terminal ⇒ `filled_qty` is final, so the
//!   cumulative print is safe.
//! - **Recurring passes are a true no-op.** Once the adoption fill has folded, its trade_id is in
//!   the engine's seen set ([`ReconcileAdoptContext::seen_trade_ids`]) and the divergence resolves to
//!   nothing: no re-folded events, no anomaly-counter inflation (`events_dropped_order_unknown` moves once
//!   per adoption, at first fold, like `MissingFill`'s own synthesized accept), and no new alert
//!   rows (held UnknownOrder alerts carry a [`ReconAlert::dedup_key`] the runtime refreshes in
//!   place). Pinned by `already_adopted_unknown_order_is_a_true_no_op` here and the
//!   `reconcile_idempotency` / `reconcile_quarantine` integration tests.
//!
//! ⚠ Accepted residual: the adoption arm cannot see fills that folded with their REAL trade-ids in
//! an EARLIER pass and have since aged out of the lookback — a terminal order re-entering the
//! report window that way would re-book its qty once. Whether one can re-enter is a property of the
//! venue's `fetch_order_status_reports`. Every wired `ReconcileClient` EXCEPT Alpaca's fetches OPEN
//! orders only, so a terminal order never reappears and the residual is unreachable there (not
//! caught later). `crates/bridges/alpaca/src/reconcile/mod.rs`'s `fetch_order_status_reports`
//! requests `status=all` with a no-op `since`, so the residual is reachable on Alpaca whenever this
//! arm is on. What remains is `PositionDrift` (Alpaca's position fetch always returns a row, a
//! synthesized flat one when the symbol is absent), which only `hybrid` auto-applies; under the
//! default `quarantine` it is held for an operator. A client that fetches order HISTORY on a venue
//! whose `fetch_position_status_reports` returns no rows (spot) would have nothing to re-converge
//! qty against at all.
//!
//! ## `OrphanLocalPosition`: quarantined under `hybrid`, folds NOTHING under any policy
//!
//! `diff`'s step-5 local-side sweep raises it when local holds a net position this pass's venue
//! report never mentions. It is deliberately classified **no-local-origin** (quarantined under
//! `hybrid`), for two independent reasons, either sufficient on its own:
//!
//! - **Nothing is safe to fold.** Flattening means synthesizing a closing `Fill`, and a `Fill`
//!   needs a PRICE. `ReconcileLocalView::positions` carries the signed net qty and nothing else — no basis,
//!   no venue mark — and there is no venue report to read one from. Any price picked would book
//!   fabricated realized PnL, so the kind resolves to ZERO events under EVERY policy; the only
//!   decision left is fold-vs-SURFACE.
//! - **The evidence is an absence, and absences lie.** Most wired `ReconcileClient`s scope the position
//!   fetch to the mounted symbol, so "no row" routinely means "not asked about", not "flat".
//!   Auto-applying would turn an incomplete fetch into a destructive flatten — the exact outcome
//!   the root `CLAUDE.md`'s *Reconciliation engine* rollout rule exists to prevent.
//!
//! Per policy: `synthesize` folds its (empty) event list — a true no-op, nothing folds AND nothing
//! alerts, the shape [`AdoptionCase::SurfaceOnly`] takes under an auto-apply mode. A NAMED
//! residual, not an oversight: an operator who wants this blind spot surfaced runs `hybrid` or
//! `quarantine`, which each raise one operator alert and fold nothing; the per-kind preset in
//! [`super::types::ReconcilePolicy::hybrid`] and the bare-`ReconcileMode::Hybrid` fallback in
//! [`is_local_origin`] agree (both omit it from the local-origin set).
//!
//! The alert carries `dedup_key = "position:{symbol}:{side}"`. Nothing about this divergence
//! self-heals (no events fold, so the venue keeps not reporting the row and every pass re-raises
//! it), so the runtime REFRESHES the one held row per (venue, symbol, side) in place whatever its
//! detail says — the shape [`ReconAlert::dedup_key`] exists for.
//!
//! **What an OPERATOR CONFIRM does with it** (`ReconAlert::orphan_position`; the fold half is
//! `crates/vike-core/src/runtime/cold/reconcile.rs`'s `confirm_reconcile`). `resolve` still folds nothing, but
//! the confirm drops the local row the venue never reported, by booking ONE closing `Fill` at the
//! position's OWN `average_price` with no commission: realized PnL is exactly zero, cash is untouched, and
//! no price is invented, which is the first reason above answered. The second reason (the absence
//! may lie) is the operator's call, made against the venue, and it is why this is a confirm and
//! never a policy: no policy folds this kind. Without it a phantom position (the venue closed it
//! externally) stays in the book forever and counts against `max_account_exposure`.
//!
//! **A position row with an UNUSABLE price is held under EVERY policy** (`unpriced_position_hold`:
//! a `PositionDrift` or `PositionOnlyExternal` whose resolution would price a leg at an `average_price`
//! that is not a finite positive number). `synth_position_legs` uses the row's `average_price` verbatim, so
//! the legs would book a fake realized loss at `0.0` (a reduce, or the close of a sign flip), open
//! the flip's other side at `0`, or adopt an external position at cost basis `0`; `resolve` has no
//! price of its own to use instead. Such a divergence is therefore HELD like `quarantine` holds it,
//! whatever the policy says (`hybrid` and `synthesize` included; it is the one per-divergence
//! refinement of `mode_applies_divergence` that is not about origin), and proposes NO event. What
//! the confirm does depends on the row:
//!
//! - **FLAT row** (|qty| within `LOCAL_VIEW_QUANTITY_TOLERANCE`, so dust counts) with a local remainder: the
//!   alert carries the same `orphan_position`, and the confirm closes at the LOCAL average price
//!   (and refuses if the qty moved).
//! - **A SPOT wallet holding less than the book** (a `Cash` row, which the one spot constructor never
//!   prices; `diff` raises nothing for a wallet holding MORE, the user's coins): the alert carries an
//!   `orphan_position` whose `venue_qty` is the wallet's figure, and the confirm SHRINKS the local
//!   position to it at the LOCAL average price (zero PnL; the spot rule, owner 2026-11-11).
//! - **Netted** against this pass's `MissingFill` window: no event, no drop; its legs are anchored on
//!   the recovered fills but still priced at the row's `0.0`, and a drop would end at the wrong
//!   size, so its confirm is an acknowledgement and the pass after the missed fill folds re-raises
//!   what is left. It names its book (`ReconAlert::resize_from`) for the passes that judge it, but folds
//!   nothing, so its confirm acknowledges it even once the fill's own confirm moved that book.
//! - **Any other row** (local `5`, venue `3` at `average_price` `0`; a sign flip; an external position):
//!   there is no safe price, so the alert carries `ReconAlert::confirm_refused`, the confirm books
//!   NOTHING and says to read the venue and fix it there, and the pass re-raises the row while the
//!   venue keeps it unpriced.
//!
//! A row with a real price resolves exactly as before, under every policy.
//!
//! ## `OrphanLocalOrder`: ONE aggregated dedup-keyed alert under held policies; folds NOTHING
//!
//! `diff`'s step-3 local-side order sweep raises it for every live LOCAL order whose order client id this
//! pass's venue order report never mentions. It resolves the way its position twin above does,
//! with one deliberate difference in the alert's GRANULARITY.
//!
//! **Nothing folds under any policy, and nothing an operator confirm could fold either.** The only
//! action the divergence suggests is cancelling the local order, and `resolve` must never
//! synthesize one. Two independent reasons, either sufficient:
//!
//! - **A synthesized cancel would be a LIE about the venue.** Everything this module emits is a
//!   LOCAL fold — `crates/vike-core/src/runtime/cold/reconcile.rs`'s `reconcile_reports` publishes the
//!   events into the engine and calls no venue. An `Event::OrderCanceled` here would terminalize an
//!   order that may still be RESTING at the venue, and once it is out of the registry there is no
//!   managed order left to cancel: the position grows behind our back. (`reconcile_reports` never
//!   calls `Engine::apply_snapshot` for the same hazard: its reap would terminalize every
//!   live order on the venue.)
//! - **The evidence is an absence, and this absence lies more than most.** An order client id missing from an
//!   order report is equally consistent with a genuine terminal we missed, an order still IN FLIGHT
//!   to the venue (submitted, not yet in its open-order snapshot), a venue whose report does not
//!   echo `order_client_id` at all, an orders-only-empty fetch, and a broker-prefix mismatch that
//!   orphans EVERY live order at once — `crates/bridges/binance/src/family/recon.rs`'s
//!   `parse_order_row` strips that prefix precisely because the un-stripped form does exactly that.
//!
//! So `proposed_events` stays EMPTY and a `ConfirmReconcile` on this alert is a pure ACKNOWLEDGEMENT:
//! `crates/vike-core/src/runtime/cold/reconcile.rs`'s `confirm_reconcile` folds `proposed_events` and
//! re-registers `recover_orders`, both empty by construction, so the confirm cannot cancel,
//! re-register or fold anything. `no_policy_ever_synthesizes_a_cancel_for_an_orphan_local_order`
//! (`crates/vike-execution/tests/recon/reconcile_policy_pin.rs`) pins that half.
//!
//! Per policy: `synthesize` folds its (empty) event list — a true no-op, nothing folds AND nothing
//! alerts; the same NAMED residual `OrphanLocalPosition` carries (an operator who chose "fold
//! everything, no operator in front of it" opted out of alerts). `hybrid` and `quarantine` hold it,
//! hence alert. The kind is no-local-origin in both places that classify
//! ([`super::types::ReconcilePolicy::hybrid`]'s preset and [`is_local_origin`], which must stay in
//! agreement) for the same reason as its position twin: what is local-origin here is the ORDER,
//! while the DIVERGENCE is the venue's SILENCE about it, and silence is not our own activity
//! confirmed by the venue. The classification changes visibility only, never an event.
//!
//! ### Why ONE aggregated alert and not one per order client id
//!
//! The KEY SPACE decides it. `crates/vike-core/src/runtime/cold/reconcile.rs`'s `confirm_reconcile` is the
//! ONLY thing that removes a held alert row (a divergence that heals on its own leaves its row
//! behind forever), and `crates/vike-core/src/runtime/cold/publish.rs`'s `reconcile_block` CLONES every held
//! row into every published `CoreSnapshot`. A position key space is (symbols × sides) — tiny — and
//! that divergence genuinely never heals, which makes a permanent row per key honest. An order client id key
//! space is one entry per order ever placed, and this divergence heals ROUTINELY (every in-flight
//! case above resolves by the next pass), so a per-order-client-id key would accrue a stale held row per order
//! on a churning account and grow the per-publish clone with it.
//!
//! The pass therefore emits ONE alert carrying the COUNT plus a bounded, SORTED sample of order client ids
//! (`ORPHAN_SAMPLE`), dedup-keyed on the constant [`ORPHAN_LOCAL_ORDER_KEY`] so the runtime holds
//! exactly one row per (venue, kind) and refreshes it in place. Sorting is load-bearing for that
//! refresh: a STEADY orphan set renders a byte-identical detail, which the runtime's change check
//! turns into a pure no-op (no ring note, no row churn). Being aggregated, the alert is appended
//! AFTER every per-divergence alert of the pass rather than in divergence order.
//!
//! ⚠ Two residuals, named rather than hidden. **A healed orphan leaves a stale row** — the alert
//! API has no retraction, so the row keeps its count until an operator acknowledges it; bounded at
//! one row per venue with a side-effect-free confirm, which is what makes it acceptable. **The
//! alert names a COUNT and a sample, not every order client id** — its job is to say THAT the venue's open
//! orders and the local registry disagree, and by how much; the full list is a read of both.

use std::collections::{HashMap, HashSet};

use vike_model::events::{
    Event, FillEvent, LiquiditySide, OrderAccepted, OrderModified, PositionSide,
};
use vike_model::orders::client_id::{OrderIdKey, OrderSessions};
use vike_model::{
    OrderClientId, OrderStatusReport, OrderVenueId, PositionStatusReport, ReconcileDivergenceKind,
    ReconcileDivergenceOrigin, Venue,
};

use crate::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;

use super::types::{
    ReconAlert, ReconcileDivergence, ReconcileMode, ReconcileOrphanPosition, ReconcilePassOutcome,
    ReconcilePolicy,
};

pub type PitFn<'a> = &'a dyn Fn(&str, &str, i64) -> Option<vike_model::SymbolProperties>;

/// Reserved, collision-proof order client id for a venue-observed order we never sent. Deterministic in the
/// venue_order_id so a second reconcile pass maps to the same synthetic order (idempotency).
pub fn external_order_client_id(venue: &str, venue_order_id: &OrderVenueId) -> OrderClientId {
    OrderClientId::from(format!("EXT-{venue}-{venue_order_id}"))
}

/// [`external_order_client_id`] as a KEY of `sessions` (decision 0317): a FOREIGN key (no id of our generator has the
/// `EXT-` shape), numbered once by its text, so one venue order is one key on every pass under one table: what the
/// synthesized events of an order we never sent carry. A pass asking which order a row names looks the text up instead
/// (`vike_core`'s `clear_folded_missing_fills`), adding nothing.
pub fn external_order_key(
    sessions: &OrderSessions,
    venue: &str,
    venue_order_id: &OrderVenueId,
) -> OrderIdKey {
    sessions.parse(external_order_client_id(venue, venue_order_id).as_str())
}

/// The [`ReconAlert::dedup_key`] of the ONE aggregated `OrphanLocalOrder` alert a pass raises — a
/// CONSTANT, not a per-order key, so the runtime holds one row per (venue, kind) and refreshes it
/// in place (the module doc argues why the order client id is the wrong key). `pub` so the pin test asserts
/// it by symbol rather than re-spelling the literal.
pub const ORPHAN_LOCAL_ORDER_KEY: &str = "orders:orphan-local";

/// How many orphaned order client ids the aggregated alert's detail names before it truncates to `(+N more)`;
/// the COUNT is always exact. A cap because the detail is cloned into every published
/// `CoreSnapshot` (`crates/vike-core/src/runtime/cold/publish.rs`'s `reconcile_block`), and a market maker's
/// whole resting book can orphan at once when a venue's report does not echo our client ids.
const ORPHAN_SAMPLE: usize = 8;

/// The held alert of a LOCAL position the venue holds nothing for (`OrphanLocalPosition`), whatever
/// the evidence: a venue report that omits the row (`resolve`, above), or the venue's own refusal of a
/// reduce-only close (`vike_core`'s `hold_nothing_to_reduce`, the unreconciled venue's only witness).
/// ONE builder, so the two raise the same row: the same `position:{symbol}:{side}` dedup key (a later
/// pass REFRESHES a claim's row, or prunes it when it covered positions and does not raise it) and the
/// same confirm payload (`orphan_position`: the operator's confirm drops the local row at its own
/// average price, zero PnL, and refuses when the quantity moved). `detail` is the operator's sentence
/// and must carry no number the venue recomputes (the row's identity is the key, not the detail).
/// It proposes no event under any policy: a closing fill needs a price this evidence cannot supply.
pub fn orphan_local_position_alert(
    symbol: &str,
    position_side: PositionSide,
    local_quantity: f64,
    detail: &super::NoteExecutionRecon,
) -> ReconAlert {
    ReconAlert {
        kind: ReconcileDivergenceKind::OrphanLocalPosition,
        detail: detail.to_string(),
        detail_says: detail.kept(),
        // Deliberately empty, and a confirm still flattens nothing at a GUESSED price:
        // `confirm_reconcile` drops the local row through `orphan_position` below, at the
        // position's OWN average price, which books zero PnL (module doc).
        proposed_events: Vec::new(),
        recover_orders: Vec::new(),
        dedup_key: Some(format!("position:{symbol}:{position_side}")),
        identity_detail: None,
        orphan_position: Some(ReconcileOrphanPosition {
            symbol: symbol.to_string(),
            position_side,
            local_quantity,
            venue_qty: 0.0,
        }),
        confirm_refused: false,
        reported_order: None,
        resize_from: None,
        read_symbol: Some(vike_marketdata::Symbol::new(symbol)),
    }
}

/// Per-pass context for `generate_missing_orders` UnknownOrder adoption (module doc). `Some` ⇔ the
/// flag is on; both call sites (`run_pass`, `vike-core`'s `reconcile_reports`) already hold the two
/// sets, so `resolve` stays pure — no I/O, no engine reach-through.
#[derive(Clone, Copy)]
pub struct ReconcileAdoptContext<'a> {
    /// `venue_order_id` of EVERY fill report fetched this pass (whether or not the fill diffed to
    /// a divergence — an already-seen fill still proves the fill lane covers this order).
    pub pass_fill_order_ids: &'a HashSet<&'a OrderVenueId>,
    /// The engine's folded trade-ids (the same set `diff`'s MissingFill check consults) — detects
    /// an adoption fill (`EXT-ORD-*`) that already folded in a prior pass.
    pub seen_trade_ids: &'a HashSet<String>,
}

/// The deterministic trade_id of an UnknownOrder adoption fill — keyed on `venue_order_id` alone
/// (never `filled_qty`/`ts`), so every pass over the same venue order maps to the same id: the
/// engine's `seen_trade_ids` guard is the fold-side dedup, [`ReconcileAdoptContext::seen_trade_ids`] the
/// resolve-side skip.
fn adoption_trade_id(o: &OrderStatusReport) -> vike_model::events::TradeId {
    // `prefixed` rather than `TradeId::new(..).unwrap()`: the `EXT-ORD-` prefix is a static literal,
    // so the result is non-empty BY CONSTRUCTION even for a report whose venue/order id are both
    // blank — there is no error arm to invent a policy for.
    vike_model::events::TradeId::prefixed(
        "EXT-ORD-",
        format_args!("{}-{}", o.venue, o.venue_order_id),
    )
}

/// How one `UnknownOrder` divergence resolves under an active [`ReconcileAdoptContext`] (module doc has
/// the full rationale per arm).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdoptionCase {
    /// Terminal, executed, invisible to this pass's fill lane, not yet adopted → synthesize
    /// accept + cumulative fill (the one case the adoption arm exists for).
    Adopt,
    /// Everything else (live order; terminal covered by the fill lane; nothing executed) → nothing
    /// folds; held modes surface a display alert for a LIVE one (a terminal one raises nothing).
    SurfaceOnly,
    /// The adoption fill already folded in a prior pass → the divergence is economically resolved;
    /// emit nothing at all (the recurring-pass no-op).
    AlreadyAdopted,
}

fn adoption_case(o: &OrderStatusReport, ctx: &ReconcileAdoptContext) -> AdoptionCase {
    // Same terminal test as `diff`'s MissingTerminal check. A venue word its parser could not
    // map arrives as `Accepted` (each bridge's normalizer warns), so it is never terminal here:
    // never synthesize a cumulative fill on a guess.
    if !o.status.is_terminal()
        || o.filled_qty == 0.0
        || ctx.pass_fill_order_ids.contains(&o.venue_order_id)
    {
        return AdoptionCase::SurfaceOnly;
    }
    if ctx.seen_trade_ids.contains(adoption_trade_id(o).text().as_str()) {
        return AdoptionCase::AlreadyAdopted;
    }
    AdoptionCase::Adopt
}

/// Does `policy` auto-apply this kind's events this pass (vs holding them in an alert)? The ONE
/// per-KIND definition the phase-2 fold decision and the phase-1 `fill_window` accumulation share,
/// so the window can never count qty that did not fold (mode consistency). Phase 2 consults it
/// through [`mode_applies_divergence`], which for every policy that does not opt in
/// (`ReconcilePolicy::hold_external_instances` false) is definitionally this function.
///
/// **`pub` deliberately**: callers that need to STATE what a policy will do (operator warnings,
/// docs, tests) must consult this rather than re-derive it from `mode_for`, which is only half the
/// rule — a bare `ReconcileMode::Hybrid` still has to go through `is_local_origin`.
///
/// ⚠ Auto-apply is NOT the same as "does something". `MissingTerminal` auto-applies under `hybrid`
/// and resolves to an EMPTY event list — see `events_for`'s catch-all and
/// `crates/vike-execution/tests/recon/reconcile_policy_pin.rs`.
pub fn mode_applies(policy: &ReconcilePolicy, kind: ReconcileDivergenceKind) -> bool {
    match policy.mode_for(kind) {
        ReconcileMode::Synthesize => true,
        ReconcileMode::Quarantine => false,
        // Hybrid is expressed via per_kind in ReconcilePolicy::hybrid(); a bare Hybrid default
        // means "apply local-origin, hold the rest".
        ReconcileMode::Hybrid => is_local_origin(kind),
    }
}

/// The per-DIVERGENCE refinement of [`mode_applies`]: the fold-vs-hold answer for one CONCRETE
/// divergence rather than its kind.
///
/// For every policy that does not opt in (`ReconcilePolicy::hold_external_instances` `false` — the
/// three flat policies, the `hybrid()` preset, and any hand-built bare `ReconcileMode::Hybrid`) this
/// is DEFINITIONALLY `mode_applies(policy, d.kind())`: the refinement term short-circuits, so
/// their byte-identity is by construction, not by test alone. With the opt-in
/// ([`ReconcilePolicy::external_quarantine`] is the only constructor that sets it), an instance whose
/// OWN evidence reads [`ReconcileDivergenceOrigin::External`] ([`ReconcileDivergence::origin`]) is HELD even where
/// its kind auto-applies — today exactly one sub-case: the order-client-id-less `MissingFill` (a foreign
/// order's fill inside the lookback; an order-client-id-LINKED `MissingFill` is our own order's fill and
/// keeps folding). The generic held arm computes `events` BEFORE consulting the mode, so the held
/// alert proposes exactly what `hybrid` would have auto-folded and `confirm_reconcile` folds it
/// verbatim — pinned by
/// `external_quarantine_holds_an_order_client_id_less_missing_fill_and_a_claim_folds_exactly_hybrids_events`
/// (`crates/vike-execution/tests/recon/reconcile_policy_pin.rs`).
///
/// [`mode_applies`] stays the per-KIND authority callers use to STATE a policy's fold set;
/// `vike_tradehub::reconcile_config`'s `auto_applied_kinds` computes from it and renders the
/// per-divergence qualifier by ASKING this function with an order-client-id-less probe.
///
/// ⚠ Phase-1 `fill_window` accumulation deliberately does NOT consult this — a held order-client-id-less
/// `MissingFill` still counts, as every held `MissingFill` does under plain `quarantine`. Every
/// CONSTRUCTIBLE policy that holds a fill also holds `PositionDrift` (`external_quarantine` computes
/// that row from the same origin tag), and a HELD drift nets no missed fill: its confirm resizes the
/// book it was compared with to the venue's figure, alone. A hand-built policy setting
/// `hold_external_instances` while leaving `PositionDrift` auto-applied would re-open that
/// netting hazard — a latent trap of the same family as the bare-Hybrid `PositionDrift`
/// disagreement, unreachable from `VIKE_RECONCILE_POLICY`.
///
/// ⚠ **One refinement is NOT behind the opt-in, and cannot be**: a divergence whose evidence
/// carries ANOTHER INSTANCE'S origin claim ([`ReconcileDivergence::is_foreign_instance`]) is held under
/// EVERY policy. That is the cross-machine half of the duplicate-instance interlock
/// (`crates/vike-journal/src/lock.rs` holds the same-machine half and cannot reach past one
/// filesystem): two deployments sharing a venue API key each take their own journal lock and each
/// believe they are alone, and under `hybrid` an order-client-id-LINKED `MissingFill` folds — so a sibling's
/// fill would be booked into THIS instance's position and realized PnL, silently, at the sibling's
/// price. Gating it behind `external-quarantine` would leave the default policy holding the bag.
///
/// It is also the ONE exception to the phase-1 paragraph above: it holds under `hybrid`, which
/// still auto-applies `PositionDrift`, so the pairing that rule rests on does not hold, and
/// counting a sibling's qty would net it out of a correction that WILL fold. A foreign-instance
/// divergence is therefore SKIPPED by the phase-1 accumulator outright, not merely held.
///
/// It is inert for everyone who has not configured an origin, BY CONSTRUCTION:
/// [`ReconcilePolicy::local_instance_origin`] is `None` in every constructor, and `order_client_id_is_foreign`
/// (`crates/vike-model/src/orders/client_id/origin.rs`) answers `false` for a `None` local origin AND for
/// any id carrying no claim. It is one-way too: it can only turn a fold into a HOLD, never the
/// reverse, so the worst a mis-read does is put a divergence in front of an operator.
pub fn mode_applies_divergence(
    policy: &ReconcilePolicy,
    d: &ReconcileDivergence,
    sessions: &OrderSessions,
) -> bool {
    if d.is_foreign_instance(policy.local_instance_origin.as_ref(), sessions) {
        return false;
    }
    mode_applies(policy, d.kind())
        && !(policy.hold_external_instances && d.origin() == ReconcileDivergenceOrigin::External)
}

/// Per-(venue, symbol) summary of THIS pass's MissingFill synthesis (and of its pending missed fills,
/// [`resolve_scoped`]): the net signed qty those fills contribute, plus the earliest fill ts (the
/// observable head of the venue's lookback window). Keyed by the raw venue/symbol strings: netting
/// happens before PIT rounding.
type FillWindowMap = HashMap<(Venue, vike_marketdata::Symbol), (f64, i64)>;

/// [`resolve_scoped`] with no pending divergence and no size step known (a leg is dropped only when it
/// is exactly zero): the offline one-shot pass and every caller that judges one pass alone.
pub fn resolve(
    divergences: Vec<ReconcileDivergence>,
    sessions: &OrderSessions,
    policy: &ReconcilePolicy,
    pit: Option<PitFn>,
    adopt: Option<ReconcileAdoptContext>,
) -> ReconcilePassOutcome {
    resolve_scoped(divergences, &[], sessions, policy, pit, adopt, &|_| None)
}

/// Resolve the CONFIRMED `divergences` of a live pass (`vike_core`'s `reconcile_compute`), told two more
/// things that pass knows (decision 0043 as amended 2026-11-22):
///
/// - `pending`: what the pass raised and [`super::persist`] withheld (seen once, not confirmed). Only a
///   `MissingFill` among them counts, and only in the fill window, as a HELD one does: the venue's position
///   row already holds that fill, so a `PositionDrift` the policy folds beside it does not correct it, and
///   the fill folds once, when its own second pass confirms it (a drift the policy HOLDS nets none). Without
///   it a position report that showed a fill one pass before the history listed it got the drift applied
///   under `hybrid`, and the fill folded on top of it the pass after.
/// - `sessions`: the table the reports' keys were parsed into (the core's), the one the synthesized events name their
///   orders in.
/// - `lot_of`: a symbol's OWN size step (`vike_model::RiskLimits::own_lot_size`, the grid the order path
///   rounds on). A synthesized position leg that step rounds to nothing is float residue of the netting,
///   not a position, and is dropped (`synth_position_legs`); `None` drops only an exact zero.
pub fn resolve_scoped(
    divergences: Vec<ReconcileDivergence>,
    pending: &[ReconcileDivergence],
    sessions: &OrderSessions,
    policy: &ReconcilePolicy,
    pit: Option<PitFn>,
    adopt: Option<ReconcileAdoptContext>,
    lot_of: &dyn Fn(&str) -> Option<f64>,
) -> ReconcilePassOutcome {
    // Phase 1: accumulate the net position movement (and window head) already covered by same-pass
    // MissingFill synthesis, BEFORE resolving anything. `events_for`'s MissingFill arm always
    // synthesizes `position_side: Both`, so this nets cleanly only against a position report that
    // is ALSO one-way (`position_events`). An adopted `UnknownOrder`'s cumulative fill feeds the
    // SAME window — but ONLY when it will fold THIS pass (`AdoptionCase::Adopt` AND
    // `mode_applies`): a held adoption folds nothing now, so counting its qty would net a
    // co-occurring PositionDrift heal against events that never happened (mode consistency).
    let unknown_applies = mode_applies(policy, ReconcileDivergenceKind::UnknownOrder);
    let local_origin = policy.local_instance_origin.as_ref();
    let mut fill_window: FillWindowMap = HashMap::new();
    let pending_fills = pending.iter().filter(|d| matches!(d, ReconcileDivergence::MissingFill(_)));
    for d in divergences.iter().chain(pending_fills) {
        // ⚠ A divergence naming ANOTHER INSTANCE'S order is excluded from the window entirely, not
        // merely held (`mode_applies_divergence`'s doc): the sibling's fill is not ours to book,
        // and the drift is judged on the raw venue-vs-local difference.
        if d.is_foreign_instance(local_origin, sessions) {
            continue;
        }
        match d {
            ReconcileDivergence::MissingFill(f) => {
                // Deliberately UNCONDITIONAL: a HELD MissingFill still counts. A position row the
                // policy folds nets it (see `mode_applies_divergence`'s doc for the hand-built-policy
                // trap this leaves); a held one nets nothing (phase 2) and reads the window only to
                // class an unpriced row as `UnpricedHold::Netted`.
                let e = fill_window.entry((f.venue, f.symbol)).or_insert((0.0, f.timestamp));
                e.0 += f.side as f64 * f.last_qty;
                e.1 = e.1.min(f.timestamp);
            }
            ReconcileDivergence::UnknownOrder(o) => {
                if let Some(ctx) = &adopt
                    && unknown_applies
                    && adoption_case(o, ctx) == AdoptionCase::Adopt
                {
                    let e = fill_window.entry((o.venue, o.symbol)).or_insert((0.0, o.timestamp));
                    e.0 += o.side as f64 * o.filled_qty;
                    e.1 = e.1.min(o.timestamp);
                }
            }
            _ => {}
        }
    }

    // Phase 2: resolve every divergence, netting fill_window into position-drift/external legs so
    // the SAME missed fill isn't counted twice in one pass (once via MissingFill, once via the
    // venue's positionRisk net that already reflects it). Legs flagged `pre` by `position_events`
    // collect separately and are spliced in FRONT at the end, so the fold books them first.
    let mut recon = ReconcilePassOutcome::default();
    let mut pre_events: Vec<Event> = Vec::new();
    // Held `OrphanLocalOrder`s of this pass, aggregated into ONE alert after the loop (module doc).
    let mut orphan_orders: Vec<OrderClientId> = Vec::new();
    let no_window = FillWindowMap::new();
    for d in divergences {
        // A JournalDivergence (the journal has something live local state lost — a persistence /
        // restore bug) is NEVER auto-applied: it ALWAYS surfaces as an investigative `ReconAlert`,
        // whatever the policy. The FILL-loss case carries nothing to fold (the fill already exists
        // at the venue). The ORDER-loss case (`recover_order` is `Some`) carries the venue order to
        // RE-REGISTER, held in `recover_orders` for an operator `ConfirmReconcile` to apply via the
        // insert-only registry seed (NOT `proposed_events`, which the event fold would drop for an
        // unknown order client id).
        if let ReconcileDivergence::JournalDivergence { recover_order, .. } = &d {
            let note = super::NoteExecutionRecon::Held { what: d.says(sessions) };
            recon.alerts.push(ReconAlert {
                kind: ReconcileDivergenceKind::JournalDivergence,
                detail: note.to_string(),
                detail_says: note.kept(),
                proposed_events: Vec::new(),
                recover_orders: recover_order.iter().map(|o| (**o).clone()).collect(),
                dedup_key: None,
                // UN-KEYED, and the detail is built elsewhere — its churn is not ours to judge
                // here, so `None` (the identity is the detail).
                identity_detail: None,
                orphan_position: None,
                confirm_refused: false,
                reported_order: None,
                resize_from: None,
                read_symbol: None,
            });
            continue;
        }
        // BalanceDrift synthesizes ONE correcting `Event::AccountState` — the fold path a live
        // venue AccountState takes (`apply_account_state`). Under a held policy it does NOT fold:
        // it rides the alert's `proposed_events` for `confirm_reconcile` to apply on operator approval,
        // so a SURPRISE cash move (withdrawal/liquidation/deposit) is never auto-absorbed. A
        // `balance:{asset}` dedup_key refreshes one row per (venue, asset) as the amounts move.
        if let ReconcileDivergence::BalanceDrift {
            venue,
            asset,
            local: expected,
            venue_balance,
            timestamp: ts,
        } = &d
        {
            // a report keeps its venue and asset as text: a word no venue of this build holds names no engine here
            // (its fold would drop the event as a foreign venue's), and one no asset holds names no balance, so
            // nothing is synthesized for either
            let Some(typed) = Venue::from_word(venue) else { continue };
            let Some(balance_asset) = vike_model::Asset::from_word(asset) else { continue };
            let account_state = Event::AccountState(vike_model::events::AccountState {
                venue: typed,
                balances: vec![(balance_asset, *venue_balance)],
                timestamp: *ts,
                // No key: the recon lane never routes through `vike_core`'s `route_event`.
                // `CoreThread::reconcile_reports` resolves the engine from
                // `ReconcileReports::route` and `confirm_reconcile` from the held alert's own stored
                // key, then publishes DIRECTLY to that index; a key here would be a second, weaker
                // copy of a routing decision already made.
                route_key: None,
            });
            if mode_applies(policy, ReconcileDivergenceKind::BalanceDrift) {
                recon.events.push(account_state);
            } else {
                let note = super::NoteExecutionRecon::BalanceDrift {
                    venue: venue.clone(),
                    asset: asset.clone(),
                    venue_balance: *venue_balance,
                    expected: *expected,
                    unexplained: venue_balance - expected,
                };
                recon.alerts.push(ReconAlert {
                    kind: ReconcileDivergenceKind::BalanceDrift,
                    detail: note.to_string(),
                    detail_says: note.kept(),
                    proposed_events: vec![account_state],
                    recover_orders: Vec::new(),
                    dedup_key: Some(format!("balance:{asset}")),
                    identity_detail: None,
                    orphan_position: None,
                    confirm_refused: false,
                    reported_order: None,
                    resize_from: None,
                    read_symbol: None,
                });
            }
            continue;
        }
        // OrphanLocalPosition is resolved wholly here: it can never fold ANYTHING (no price to
        // close at — module doc), so `mode_applies` only chooses no-op-vs-surface, and its alert
        // needs a real detail plus a dedup_key (nothing heals it). Held modes (quarantine, and
        // hybrid, which classifies it no-local-origin) surface one alert per (venue, symbol, side).
        if let ReconcileDivergence::OrphanLocalPosition {
            venue,
            symbol,
            position_side,
            local_quantity,
        } = &d
        {
            if !mode_applies(policy, ReconcileDivergenceKind::OrphanLocalPosition) {
                recon.alerts.push(orphan_local_position_alert(
                    symbol,
                    *position_side,
                    *local_quantity,
                    &super::NoteExecutionRecon::OrphanPosition {
                        venue: venue.clone(),
                        symbol: symbol.clone(),
                        side: *position_side,
                        local: *local_quantity,
                    },
                ));
            }
            continue;
        }
        // OrphanLocalOrder is COLLECTED here and resolved after the loop: it can never fold
        // anything (a synthesized cancel would terminalize an order that may still be resting at
        // the venue — module doc), so `mode_applies` only chooses no-op-vs-surface, and held modes
        // contribute to ONE dedup-keyed row per venue rather than one per order client id.
        if let ReconcileDivergence::OrphanLocalOrder { order_client_id } = &d {
            if !mode_applies(policy, ReconcileDivergenceKind::OrphanLocalOrder) {
                orphan_orders.push(order_client_id.clone());
            }
            continue;
        }
        // A TERMINAL venue order the registry does not hold raises nothing unless it is adopted: nothing is
        // left to cancel and nothing folds, so a confirm could only acknowledge it and the next pass raised
        // it again for as long as the venue lists it (alpaca's order HISTORY read, 2026-11-10). Its fills
        // ride `MissingFill` and its size the position rows. Another instance's order keeps its row.
        if let ReconcileDivergence::UnknownOrder(o) = &d
            && o.status.is_terminal()
            && !d.is_foreign_instance(local_origin, sessions)
            && adopt.is_none_or(|ctx| adoption_case(o, &ctx) != AdoptionCase::Adopt)
        {
            continue;
        }
        // UnknownOrder under an active ReconcileAdoptContext is resolved wholly here: its three cases need
        // distinct fold-vs-display shapes and a dedup-keyed alert. With `adopt` None it falls
        // through to the generic path, where `events_for`'s catch-all yields empty events.
        if let (ReconcileDivergence::UnknownOrder(o), Some(ctx)) = (&d, &adopt) {
            match adoption_case(o, ctx) {
                AdoptionCase::AlreadyAdopted => {} // resolved in a prior pass: no events, no alert
                AdoptionCase::Adopt => {
                    let events = adoption_events(o, sessions, pit);
                    if unknown_applies {
                        recon.events.extend(events);
                    } else {
                        recon.alerts.push(unknown_order_alert(o, events));
                    }
                }
                AdoptionCase::SurfaceOnly => {
                    // Nothing safe to fold (the fill lane owns any executions). Synthesize never
                    // alerts; held modes surface an alert whose proposed events carry at most the
                    // decorative accept — never a fill that could double-book at confirm time.
                    if !unknown_applies {
                        recon
                            .alerts
                            .push(unknown_order_alert(o, adoption_accept(o, sessions).collect()));
                    }
                }
            }
            continue;
        }
        // A position row the POLICY holds is confirmed on its own, so its legs resize the book `diff` compared to
        // the venue's figure and net no missed fill: a held fill may never be confirmed, and netted against one the
        // confirm moved the book to `venue - fills` (bybit#DEMO, 2026-12-13: the venue SHORT 0.005 beside 117 held
        // missed fills netting -0.010, and the confirm BOUGHT 0.005). A row the policy folds nets them as before.
        let held = !mode_applies_divergence(policy, &d, sessions);
        let window = if held { &no_window } else { &fill_window };
        let (events, pre) = events_for(&d, sessions, pit, window, lot_of);
        // A position row with no USABLE price is held under EVERY policy: its legs would be booked
        // at the row's `0.0` (module doc), and a held alert is the only place that can carry the
        // local drop.
        let unpriced = unpriced_position_hold(&d, &events, &fill_window);
        if unpriced.is_none() && !held {
            if pre {
                pre_events.extend(events);
            } else {
                recon.events.extend(events);
            }
        } else {
            // A held divergence keeps its events whole in the alert; the operator applies them at
            // confirm time, after everything auto-folded.
            //
            // This is also the CLAIM path for an EXTERNAL-origin divergence held by
            // `ReconcilePolicy::external_quarantine`, and for the per-divergence hold
            // (`mode_applies_divergence`): `events` was computed BEFORE the mode was consulted, so
            // a `Command::ConfirmReconcile` (`crates/vike-core/src/runtime/cold/reconcile.rs`'s
            // `confirm_reconcile`) folds `proposed_events` verbatim — byte-identical to `hybrid`'s
            // blind fold of the divergence alone (a held position row nets no missed fill, above),
            // with an operator in front of it. Pinned in
            // `crates/vike-execution/tests/recon/reconcile_policy_pin.rs` by
            // `external_quarantine_holds_position_drift_and_a_claim_folds_exactly_hybrids_events`
            // and its order-client-id-less sibling
            // `external_quarantine_holds_an_order_client_id_less_missing_fill_and_a_claim_folds_exactly_hybrids_events`.
            // An unpriced position row proposes no event (see `unpriced_position_hold`): the venue's
            // `0.0` is not a price. Flat and unnetted, its confirm closes the LOCAL remainder at the
            // local average price; netted, it acknowledges; otherwise it REFUSES. A priced one names the
            // book it resizes from, which its confirm checks (`ReconAlert::resize_from`); a refused or netted one names
            // it too, so a pass that finds the venue holding none of it drops the row and one that did not read its
            // symbol does not judge it.
            let resize_from = match (&unpriced, position_row(&d)) {
                (
                    None | Some(UnpricedHold::Refuse | UnpricedHold::Netted),
                    Some((report, local_quantity)),
                ) => Some(ReconcileOrphanPosition {
                    symbol: report.symbol.to_string(),
                    position_side: report.position_side,
                    local_quantity,
                    venue_qty: report.qty,
                }),
                _ => None,
            };
            use super::{NoteExecutionRecon as N, NoteExecutionReconHold as H};
            let (events, orphan_position, hold, confirm_refused) = match unpriced {
                Some(UnpricedHold::Drop(o)) => (Vec::new(), Some(o), Some(H::Flat), false),
                Some(UnpricedHold::Shrink(o)) => (Vec::new(), Some(o), Some(H::SpotShrink), false),
                Some(UnpricedHold::Netted) => (Vec::new(), None, Some(H::Netted), false),
                Some(UnpricedHold::Refuse) => (Vec::new(), None, Some(H::Unpriced), true),
                None => (events, None, None, false),
            };
            let what = d.says(sessions);
            let note = match (d.foreign_instance_note(local_origin, sessions), hold) {
                (None, None) => N::Held { what },
                (Some(foreign), None) => N::HeldForeign { what, foreign },
                (None, Some(hold)) => N::HeldNoted { what, hold },
                (Some(foreign), Some(hold)) => N::HeldForeignNoted { what, foreign, hold },
            };
            recon.alerts.push(ReconAlert {
                kind: d.kind(),
                // A foreign-instance divergence says so IN THE DETAIL ("UnknownOrder" and "another
                // deployment of yours is on this account" call for different operator actions).
                // `identity_detail` is deliberately NOT annotated: it is the dedup IDENTITY
                // (`vike_core`'s `ReconcileHeldId::new`), and a note must not make a divergence a new row.
                detail: note.to_string(),
                detail_says: note.kept(),
                identity_detail: Some(d.identity_detail(sessions)),
                proposed_events: events,
                recover_orders: Vec::new(),
                dedup_key: None,
                orphan_position,
                confirm_refused,
                reported_order: match &d {
                    ReconcileDivergence::UnknownOrder(report) => {
                        crate::RestoredOrder::of_report(report)
                            .filter(|order| !order.order_client_id.is_empty())
                    }
                    _ => None,
                },
                resize_from,
                read_symbol: super::persist::read_symbol(&d),
            });
        }
    }
    // The aggregated orphan-order alert lands LAST (module doc): it summarizes the pass.
    if !orphan_orders.is_empty() {
        recon.alerts.push(orphan_local_order_alert(orphan_orders));
    }
    if !pre_events.is_empty() {
        pre_events.extend(std::mem::take(&mut recon.events));
        recon.events = pre_events;
    }
    recon
}

/// How a position row with no usable `average_price` resolves (`unpriced_position_hold`).
enum UnpricedHold {
    /// FLAT venue row: the confirm drops the LOCAL remainder at its own average price.
    Drop(ReconcileOrphanPosition),
    /// A SPOT wallet (a `Cash` row) holding less than the book: the confirm shrinks the LOCAL position to the
    /// wallet's figure at its own average price.
    Shrink(ReconcileOrphanPosition),
    /// Netted against this pass's `MissingFill` window: held, event-free, nothing to drop; the
    /// confirm acknowledges.
    Netted,
    /// Not flat: no safe confirm exists, so it is held and the confirm REFUSES
    /// (`ReconAlert::confirm_refused`).
    Refuse,
}

/// The venue row of a position divergence and the local quantity `diff` compared it with (`0.0` for an
/// external position, which local holds no row of).
fn position_row(d: &ReconcileDivergence) -> Option<(&PositionStatusReport, f64)> {
    match d {
        ReconcileDivergence::PositionDrift { report, local_quantity } => {
            Some((report, *local_quantity))
        }
        ReconcileDivergence::PositionOnlyExternal(report) => Some((report, 0.0)),
        _ => None,
    }
}

/// Would resolving this `PositionDrift` / `PositionOnlyExternal` price a leg at an UNUSABLE
/// `average_price` (not a finite positive number)? `synth_position_legs` uses the row's `average_price` verbatim
/// for every leg, so a `0.0` books `size x px` of fake realized loss (a reduce or a flip's close) or
/// adopts the position at cost basis `0` (an open), under EVERY policy; `resolve` holds it instead.
/// Keyed on the LEGS (`events`, what `events_for` made of the row), not on flatness: a row whose
/// resolution prices nothing, and a PRICED row, are `None` and resolve byte-identically as before.
///
/// What the confirm does is the only part flatness decides: `Drop` for a FLAT row (|qty| within
/// `LOCAL_VIEW_QUANTITY_TOLERANCE`, the `diff` tolerance, so dust is flat) with a local remainder to close at
/// ITS OWN average price; `Netted` when the pass's `MissingFill` window nets into the row (a drop
/// would leave the wrong size once the missed fill folds); `Shrink` for a SPOT wallet (a `Cash` row,
/// never priced) holding less than the book, which the confirm brings the book down to at its own average
/// price (the spot rule); `Refuse` for the rest.
fn unpriced_position_hold(
    d: &ReconcileDivergence,
    events: &[Event],
    fill_window: &FillWindowMap,
) -> Option<UnpricedHold> {
    let (report, local_quantity) = position_row(d)?;
    if events.is_empty() || (report.average_price.is_finite() && report.average_price > 0.0) {
        return None;
    }
    let netted = report.position_side == PositionSide::Both
        && fill_window.contains_key(&(report.venue, report.symbol));
    Some(if netted {
        UnpricedHold::Netted
    } else if report.qty.abs() <= LOCAL_VIEW_QUANTITY_TOLERANCE && local_quantity != 0.0 {
        UnpricedHold::Drop(ReconcileOrphanPosition {
            symbol: report.symbol.to_string(),
            position_side: report.position_side,
            local_quantity,
            venue_qty: 0.0,
        })
    } else if report.margin_mode == vike_model::MarginMode::Cash
        && report.qty > 0.0
        && report.qty < local_quantity
    {
        UnpricedHold::Shrink(ReconcileOrphanPosition {
            symbol: report.symbol.to_string(),
            position_side: report.position_side,
            local_quantity,
            venue_qty: report.qty,
        })
    } else {
        UnpricedHold::Refuse
    })
}

/// The ONE aggregated `OrphanLocalOrder` alert of a pass: event-free by construction, keyed on the
/// constant [`ORPHAN_LOCAL_ORDER_KEY`], and SORTED so a steady orphan set renders a byte-identical
/// detail, which the runtime's held-alert refresh turns into a pure no-op (module doc).
fn orphan_local_order_alert(mut order_client_ids: Vec<OrderClientId>) -> ReconAlert {
    let n = order_client_ids.len();
    order_client_ids.sort();
    let shown = n.min(ORPHAN_SAMPLE);
    let sample =
        vike_errors::List::texts(order_client_ids[..shown].iter().map(OrderClientId::as_str));
    let note = if n > shown {
        super::NoteExecutionRecon::OrphanOrdersMore { count: n, sample, more: n - shown }
    } else {
        super::NoteExecutionRecon::OrphanOrders { count: n, sample }
    };
    ReconAlert {
        kind: ReconcileDivergenceKind::OrphanLocalOrder,
        detail: note.to_string(),
        detail_says: note.kept(),
        // Deliberately empty: an operator confirm must not be able to fold a cancel either.
        // Investigate-only, like `OrphanLocalPosition`'s and the fill-loss `JournalDivergence`'s.
        proposed_events: Vec::new(),
        recover_orders: Vec::new(),
        dedup_key: Some(ORPHAN_LOCAL_ORDER_KEY.to_string()),
        identity_detail: None,
        orphan_position: None,
        confirm_refused: false,
        reported_order: None,
        resize_from: None,
        read_symbol: None,
    }
}

/// The bare-`ReconcileMode::Hybrid` fallback classification (`ReconcilePolicy::hybrid()`'s per-kind preset
/// is the other half; the two MUST agree).
///
/// ⚠ NEITHER orphan kind is in this set: the ORDER is local-origin, the DIVERGENCE is the venue's
/// silence about it, and an absence is not our activity confirmed by the venue (module doc).
/// Neither folds any event under any policy, so this decides visibility only.
fn is_local_origin(kind: ReconcileDivergenceKind) -> bool {
    matches!(kind, ReconcileDivergenceKind::MissingFill | ReconcileDivergenceKind::MissingTerminal)
}

/// The events a single divergence resolves to (before policy decides fold-vs-hold), plus a `pre`
/// flag: `true` marks pre-window residual legs that must fold BEFORE everything else in the pass
/// (see `position_events`).
fn events_for(
    d: &ReconcileDivergence,
    sessions: &OrderSessions,
    pit: Option<PitFn>,
    fill_window: &FillWindowMap,
    lot_of: &dyn Fn(&str) -> Option<f64>,
) -> (Vec<Event>, bool) {
    match d {
        ReconcileDivergence::MissingFill(f) => {
            let order_client_id = f
                .order_client_id
                .unwrap_or_else(|| external_order_key(sessions, f.venue.word(), &f.venue_order_id));
            let mut out = Vec::new();
            // If the fill's order is external (no client id), synthesize its acceptance first so the
            // FSM has an order to advance.
            if f.order_client_id.is_none() {
                out.push(Event::OrderAccepted(OrderAccepted {
                    order_client_id,
                    venue_order_id: Some(f.venue_order_id.clone()),
                    timestamp: f.timestamp,
                }));
            }
            let (px, qty) =
                snap_pit(pit, f.venue.word(), &f.symbol, f.timestamp, f.last_price, f.last_qty);
            out.push(Event::Fill(FillEvent {
                trade_id: f.trade_id.clone(),
                order_client_id,
                venue: f.venue,
                symbol: f.symbol,
                side: f.side,
                last_qty: qty,
                last_price: px,
                commission: f.commission,
                commission_asset: f.commission_asset,
                liquidity_side: f.liquidity_side,
                timestamp: f.timestamp,
                mark_price: None,
                position_side: PositionSide::Both,
            }));
            (out, false)
        }
        ReconcileDivergence::PositionDrift { report, local_quantity } => position_events(
            report,
            *local_quantity,
            pit,
            fill_window,
            lot_of(&report.symbol),
            sessions,
        ),
        ReconcileDivergence::PositionOnlyExternal(report) => {
            position_events(report, 0.0, pit, fill_window, lot_of(&report.symbol), sessions)
        }
        // The venue's terms, through the event a modify's ack folds, so the book, the GUI and the
        // journal read them as a modify. Only the drifted terms: an agreeing one stays where it is.
        // The venue order id is not rewritten (a stop's row may name the venue's algo id).
        ReconcileDivergence::OrderTermsDrift {
            order_client_id,
            price,
            trigger_price,
            qty,
            timestamp: ts,
            ..
        } => (
            vec![Event::OrderModified(OrderModified {
                order_client_id: sessions.parse(order_client_id.as_str()),
                venue_order_id: None,
                // `OrderModified::new_qty` is a TOTAL, as the compared row is (`diff_order_terms`).
                new_qty: qty.map(|(_, venue)| venue),
                new_price: price.map(|(_, venue)| venue),
                new_trigger_price: trigger_price.map(|(_, venue)| venue),
                timestamp: *ts,
            })],
            false,
        ),
        // UnknownOrder lands here only with `adopt` None (with `Some`, `resolve` handles it
        // first). `MissingTerminal` lands here too and resolves to nothing under every policy — a
        // known gap whose cure is a terminal fold, not an alert (its evidence is a POSITIVE venue
        // report).
        _ => (Vec::new(), false),
    }
}

/// The decorative adoption `OrderAccepted` — minted ONLY for an order-client-id-less (externally-placed)
/// report, mirroring the `MissingFill` arm's `order_client_id.is_none()` gate (an order WITH a
/// client id is presumed to have gone through its own accept). Decorative because
/// `Engine::on_event` drops any lifecycle event whose order client id is not in the registry (its
/// `events_dropped_order_unknown` counter moves once, at first fold): not a registry adoption, just
/// parity so the operator sees an accept in `recent_events`/the journal.
fn adoption_accept(o: &OrderStatusReport, sessions: &OrderSessions) -> impl Iterator<Item = Event> {
    o.order_client_id
        .is_none()
        .then(|| {
            Event::OrderAccepted(OrderAccepted {
                order_client_id: external_order_key(sessions, o.venue.word(), &o.venue_order_id),
                venue_order_id: Some(o.venue_order_id.clone()),
                timestamp: o.timestamp,
            })
        })
        .into_iter()
}

/// The [`AdoptionCase::Adopt`] synthesis: the decorative accept (order-client-id-less reports only) plus ONE
/// `Fill` for the report's CUMULATIVE `filled_qty` at `average_price` (`snap_pit`-rounded like
/// `synth_position_legs`). Safe because `adoption_case` guaranteed the order is terminal (the qty
/// is final), invisible to this pass's fill lane, and not yet adopted. The [`adoption_trade_id`]
/// is deterministic, so even a racing refold dedupes on the engine's `seen_trade_ids` guard.
fn adoption_events(
    o: &OrderStatusReport,
    sessions: &OrderSessions,
    pit: Option<PitFn>,
) -> Vec<Event> {
    let order_client_id = o
        .order_client_id
        .unwrap_or_else(|| external_order_key(sessions, o.venue.word(), &o.venue_order_id));
    let mut out: Vec<Event> = adoption_accept(o, sessions).collect();
    let (px, qty) =
        snap_pit(pit, o.venue.word(), &o.symbol, o.timestamp, o.average_price, o.filled_qty);
    out.push(Event::Fill(FillEvent {
        trade_id: adoption_trade_id(o),
        order_client_id,
        venue: o.venue,
        symbol: o.symbol,
        side: o.side,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: LiquiditySide::Unknown,
        timestamp: o.timestamp,
        mark_price: None,
        position_side: PositionSide::Both,
    }));
    out
}

/// A held UnknownOrder alert: operator-readable detail (which order, venue status, executed qty)
/// and a `dedup_key` so the runtime REFRESHES the held row across passes — an UnknownOrder recurs
/// by design (the registry never adopts it) while its status and filled qty move, and an un-keyed
/// identity would read each move as a new divergence.
fn unknown_order_alert(o: &OrderStatusReport, proposed_events: Vec<Event>) -> ReconAlert {
    let note = super::NoteExecutionRecon::UnknownOrder {
        venue_order_id: o.venue_order_id.to_string(),
        venue: o.venue,
        symbol: o.symbol,
        status: o.status.as_str(),
        filled: o.filled_qty,
        qty: o.qty,
    };
    ReconAlert {
        kind: ReconcileDivergenceKind::UnknownOrder,
        detail: note.to_string(),
        detail_says: note.kept(),
        proposed_events,
        recover_orders: Vec::new(),
        dedup_key: Some(o.venue_order_id.to_string()),
        identity_detail: None,
        orphan_position: None,
        confirm_refused: false,
        reported_order: None,
        resize_from: None,
        read_symbol: Some(o.symbol),
    }
}

/// Position-report resolution, in two regimes.
///
/// **With same-pass recovered fills** (the report is one-way `Both` AND this (venue, symbol) has
/// MissingFill synthesis in this pass): the unexplained residual is activity the lookback could
/// NOT see — necessarily OLDER than every recovered fill. Its legs move
/// `local_quantity → report.qty − fill_delta` (the position the recovered fills then build on), anchor
/// one tick BEFORE the earliest recovered fill, and return `pre = true` so `resolve` folds them
/// FIRST: a pre-window close realizes PnL at its true flat point and the recovered fills open a
/// fresh basis, instead of blending into a stale position at snapshot time. This also nets the
/// within-pass double-count (`local + delta → venue` and `local → venue − delta` are the same
/// residual qty).
///
/// **Without** (no same-pass recovered fills, or a hedge-mode `Long`/`Short` report): legs move
/// `local_quantity → report.qty` at the report's own ts, folded in place. Synthesized MissingFill legs
/// always carry `position_side: Both` (one order-history fill has no hedge-mode bucket), so they
/// net cleanly only against a one-way report; a hedge-mode report's two server-side buckets cannot
/// be mapped onto without venue context, so netting is skipped — an accepted limitation (hedge mode
/// is rarer): the residual leg can still double-count against an unrelated same-symbol `Both` fill
/// history in a mixed-mode setup.
fn position_events(
    report: &PositionStatusReport,
    local_quantity: f64,
    pit: Option<PitFn>,
    fill_window: &FillWindowMap,
    lot: Option<f64>,
    sessions: &OrderSessions,
) -> (Vec<Event>, bool) {
    let window = if report.position_side == PositionSide::Both {
        fill_window.get(&(report.venue, report.symbol)).copied()
    } else {
        None
    };
    let (venue_qty, ts, pre) = match window {
        Some((delta, earliest_timestamp)) => (report.qty - delta, earliest_timestamp - 1, true),
        None => (report.qty, report.timestamp, false),
    };
    (synth_position_legs(report, local_quantity, venue_qty, ts, pit, lot, sessions), pre)
}

/// Synthesize the minimal EXTERNAL fill legs that move local net → venue net (`venue_qty`, at the
/// `report`'s venue, symbol and average price). A sign change across zero is TWO legs (close then open)
/// so `Account.compute_fill` books realized PnL on the close leg; one leg would misbook PnL. Same-sign
/// or from-flat is one leg.
///
/// A leg the instrument's size step rounds to nothing is dropped: the PIT row's `step_size` when one is
/// given, else `lot` (the symbol's own lot, the order path's grid). Under one step a leg is no position,
/// only the float residue of netting a missed fill (`0.249 − 0.001 − 0.2480000000000002`, about −1.9e-16),
/// and a venue moves a position in whole steps. With neither known only an exact zero is dropped.
fn synth_position_legs(
    report: &PositionStatusReport,
    local_quantity: f64,
    venue_qty: f64,
    ts: i64,
    pit: Option<PitFn>,
    lot: Option<f64>,
    sessions: &OrderSessions,
) -> Vec<Event> {
    let (venue, symbol) = (report.venue.word(), report.symbol.as_str());
    let mut out = Vec::new();
    let crosses_zero =
        local_quantity != 0.0 && venue_qty.signum() != local_quantity.signum() && venue_qty != 0.0;
    let legs: Vec<f64> = if crosses_zero {
        vec![-local_quantity, venue_qty] // close local to flat, then open venue
    } else {
        vec![venue_qty - local_quantity]
    };
    for (i, delta) in legs.into_iter().enumerate() {
        let (spx, sqty) = snap_pit(pit, venue, symbol, ts, report.average_price, delta.abs());
        if vike_model::round_to(sqty, lot) == 0.0 {
            continue;
        }
        let side = if delta > 0.0 { 1 } else { -1 };
        out.push(Event::Fill(FillEvent {
            // ⚠ KNOWN and deliberately UNCHANGED: `ts` makes this id unstable across a replay of
            // the same drift, which a synthesized dedup key must not be (contrast
            // `adoption_trade_id`, a pure function of venue+order id). The SAME `ts` is in this
            // leg's paired `order_client_id` on the next line, so correcting it changes a live
            // journal key and its order client id together — a behaviour change owing its own PR and demo
            // validation.
            trade_id: vike_model::events::TradeId::prefixed(
                "EXT-POS-",
                format_args!("{venue}-{symbol}-{ts}-{i}"),
            ),
            order_client_id: external_order_key(
                sessions,
                venue,
                &format!("POS-{symbol}-{ts}-{i}").into(),
            ),
            venue: report.venue,
            symbol: report.symbol,
            side,
            last_qty: sqty,
            last_price: spx,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: LiquiditySide::Unknown,
            timestamp: ts,
            mark_price: None,
            position_side: PositionSide::Both,
        }));
    }
    out
}

/// Snapshot px/qty to the PIT instrument grid in effect at `ts`, when a PIT source is provided, with
/// the rounding backtest fills snap to: `SymbolProperties::round_price` (half-to-even onto the tick
/// in force at `px`, the scalar `tick_size` when the row has no tiers) and the pinned primitive
/// `vike_model::round_to` onto `step_size`. A `0.0` tick/step is a no-op.
fn snap_pit(
    pit: Option<PitFn>,
    venue: &str,
    symbol: &str,
    ts: i64,
    px: f64,
    qty: f64,
) -> (f64, f64) {
    match pit.and_then(|f| f(venue, symbol, ts)) {
        Some(properties) => {
            (properties.round_price(px), vike_model::round_to(qty, Some(properties.step_size)))
        }
        None => (px, qty),
    }
}

#[path = "resolve_tests.rs"]
#[cfg(test)]
pub(super) mod resolve_tests;
