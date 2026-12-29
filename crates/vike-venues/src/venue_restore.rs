//! `RestoreRow` — the per-venue declaration of whether, after a restart, the orders a PREVIOUS
//! session left resting on the venue may be put BACK into the engine registry at the first
//! successful reconcile pass.
//!
//! # What the feature does, and why it is a table
//!
//! A restart loses the engine registry. Orders the old session left resting are still on the venue
//! and nothing in the new process knows them. The restore adopts the ones the venue still reports
//! and delivers a synthetic cancel for the ones the venue no longer reports. That is a WRITE into
//! live order state (the root `CLAUDE.md`'s rollout rule: a position-shaped write is only for a
//! venue whose report is live-proven complete), so it is enabled PER VENUE from this table and a
//! venue that is not NAMED here as [`RestoreState::Enabled`] never restores. The same shape as
//! `crate::venue_time_in_force` and `crate::venue_modify`: declare today's reality first,
//! flip one row per change behind a demo smoke (the playbook in `crates/vike-venues/CLAUDE.md`).
//!
//! # The two conditions a row needs before it may say `Enabled`
//!
//! 1. **The pass names a reported order by OUR order client id.** Adoption maps a reported order back
//!    to the engine's own record by order client id; a report that cannot be mapped is not adopted, and
//!    an order adopted under a wrong key is worse than one left alone. The rule is the echo:
//!    `crate::venue_order_client_id_budget::OrderClientIdCarriage::echoes_order_client_id`, and the cross-pin
//!    `an_enabled_venue_echoes_the_order_client_id` EXECUTES it against this table so the two cannot drift.
//!    Three named exceptions, one list each, every list pinned by a test; each is another way back to our id:
//!    - [`WIRE_ID_RESTORE_VENUES`]: the report carries a wire id that is a pure function of the order client
//!      id (Hyperliquid's `keccak` cloid) and the client answers `ExecutionClient::wire_id_for`; the core
//!      translates the reports back before planning (decision 0121);
//!    - [`VENUE_ID_RESTORE_VENUES`]: the row carries no id of ours, and the core names it by the venue order
//!      id the ownership line learned at the acknowledgement (`vike_execution::recon::name_by_venue_order_id`);
//!    - [`LABEL_RESTORE_VENUES`]: the bridge's report decodes our id from the label the bridge wrote.
//!
//!    [`PROTECTION_HOLD_RESTORE_VENUES`] is no way back: on those venues a reduce-only restored order (a
//!    protection, a price on a filled order) is never in the report after a restart, so the planner never
//!    calls it gone by silence (`vike_execution::recon::RestoreScope::holds_protections`).
//! 2. **A demo smoke proved the round trip** (place, restart, adopt, cancel). Nothing in the tree
//!    proves that for a venue until its row moves; a planned row therefore starts in
//!    [`RestoreState::AwaitingSmoke`], and flipping one is one row plus this file's pins (`git grep
//!    awaiting_smoke` lists them).
//!
//! Neither condition is sufficient alone, and a venue can pass the first and still stay off: aster
//! echoes the order client id but its passes are authenticated MAINNET reads, so its row says
//! [`RestoreState::Never`].
//!
//! # An echo is necessary, never sufficient
//!
//! `crate::venue_order_client_id_budget::order_client_id_budget_for` said `NotOnTheWire` for ctrader and alpaca while
//! both recon clients' ORDER parsers read an order client id; since order client id v2 their rows say what the venues
//! document (the id is echoed), and that alone opened neither: alpaca opened with its sandbox smoke, ctrader with
//! its demo smoke, and aster stays `never` for its own reason.
//! `an_echoing_venue_stays_off_for_its_own_reason` pins that, and with it `crates/vike-core/src/runtime/refusals.rs`'s
//! `row_symbol_is_taught`, which needs both terms and so still answers `false` for aster.
//!
//! An unrecognised venue string is never restored (fail-CLOSED). Every ROSTER venue is a NAMED arm
//! — `every_roster_venue_has_a_restore_row` enforces it.
//!
//! # The window that holds a restored stop, and the bound it puts on the first pass
//!
//! The table says WHICH venues restore; two constants after it say how long a restored core-held
//! stop waits for its account's first reconcile pass. [`RESTORED_STOP_HOLD_MS`] is the core's hold
//! and [`MAX_RECONCILE_STARTUP_DELAY_MS`] is the longest first-pass delay the settings loader
//! accepts. They live here, beside the table that decides whether a restored order exists at all,
//! because `vike-config` (the loader that enforces the bound) and `vike-core` (the fold that
//! applies the hold) must agree on them, and both already depend on this crate.

use vike_model::Venue;

/// Where a venue stands on restoring a previous session's resting orders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreState {
    /// The restore runs on this venue's first successful reconcile pass.
    Enabled,
    /// Planned for the first set, but its demo smoke has not proven the round trip yet. Behaves as
    /// off; the row is flipped to [`RestoreState::Enabled`] by the change that carries the smoke.
    AwaitingSmoke,
    /// Not enabled and not planned: the reason on the row says why (a report that cannot be mapped
    /// back to our order client id, no order query, or a venue the rollout rule keeps off).
    Never,
}

/// One venue's declaration: the state and the adapter code it was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreRow {
    /// Whether the restore may run.
    pub state: RestoreState,
    /// Why, citing the adapter code (a `path`'s `symbol`, never a line number).
    pub reason: &'static str,
}

impl RestoreRow {
    /// A venue whose restore runs. Only a row whose smoke has landed may use this.
    #[must_use]
    pub const fn enabled(reason: &'static str) -> Self {
        Self { state: RestoreState::Enabled, reason }
    }

    /// A planned venue still waiting for its demo smoke. `git grep awaiting_smoke` finds the rows
    /// to flip.
    #[must_use]
    pub const fn awaiting_smoke(reason: &'static str) -> Self {
        Self { state: RestoreState::AwaitingSmoke, reason }
    }

    /// A venue that is not enabled and is not planned.
    #[must_use]
    pub const fn never(reason: &'static str) -> Self {
        Self { state: RestoreState::Never, reason }
    }

    /// True only for [`RestoreState::Enabled`].
    #[must_use]
    pub const fn restores(&self) -> bool {
        matches!(self.state, RestoreState::Enabled)
    }
}

/// The venues whose open-orders report does NOT echo our order client id (`order_client_id_budget_for(v).echoes_order_client_id()`
/// is false) and which may still be planned or enabled, because their wire id is a pure function of
/// the order client id and their client names it through `ExecutionClient::wire_id_for`: the restore rewrites
/// the pass's reports from that id back to the order client id before planning (decision 0121,
/// `crates/vike-core/src/runtime/cold/restore.rs`'s module doc). A venue joins this list only with that
/// override in its bridge AND a smoke that proves the round trip; the echo cross-pins below skip
/// exactly these names and pin the list.
pub const WIRE_ID_RESTORE_VENUES: &[Venue] = &[Venue::Hyperliquid];

/// The venues whose open-orders rows carry NO id of ours after a restart of both daemons (`order_client_id_budget_for(v)`
/// is `NotOnTheWire`) and which may still be planned or enabled, because the core names such a row by the venue order
/// id the ownership line learned at the acknowledgement (`crates/vike-execution/src/recon/restore.rs`'s
/// `name_by_venue_order_id`, same symbol, one ref per id) and the bridge re-learns its cancel from that id in
/// `ExecutionClient::adopt_restored`. An order whose acknowledgement never landed has no such id and stays unproven.
/// The echo cross-pins below skip exactly these names and pin the list.
pub const VENUE_ID_RESTORE_VENUES: &[Venue] = &[Venue::Ig, Venue::Fxcm];

/// The venues whose open-orders report names our order by the LABEL the bridge wrote (`order_client_id_budget_for(v)` is
/// `NotOnTheWire`: the label is not the id verbatim) and decodes our order client id from it, so a restarted client names
/// a plain order the previous session placed. The echo cross-pins below skip exactly these names and pin the list.
pub const LABEL_RESTORE_VENUES: &[Venue] = &[Venue::Dukascopy];

/// The venues where a reduce-only restored order is a PROTECTION (a stop-loss or take-profit price on a filled order)
/// that the open-orders report names only from the exec client's memory, which a gatewayhub restart empties: absent from
/// every report after a restart while the venue keeps it. The core sets `vike_execution::recon::RestoreScope::holds_protections`
/// for such a venue's pass, so the planner HOLDS such an entry like a trigger kind and never calls it gone by silence
/// (dukascopy: `crates/bridges/dukascopy/src/reconcile/mod.rs`'s `ReconcileSource::protections`).
pub const PROTECTION_HOLD_RESTORE_VENUES: &[Venue] = &[Venue::Dukascopy];

/// The per-venue registry. An unknown venue is [`RestoreState::Never`] — fail-CLOSED, because the
/// restore is a write and nobody has measured that venue's report. Every ROSTER venue is a NAMED
/// arm, even where its value equals the fallback.
#[must_use]
pub fn restore_row_for(venue: Venue) -> RestoreRow {
    match venue {
        // `fetch_order_status_reports` reads `openOrders` for the mount's symbol and
        // `crates/bridges/binance/src/family/recon.rs`'s `parse_perp_open_orders` /
        // `parse_spot_open_orders` map `clientOrderId` straight to `order_client_id` (an empty
        // string becomes `None`, an externally placed order). The order client id is echoed.
        Venue::Binance => RestoreRow::enabled(concat!(
            "demo smoke green 2026-10-10 (crates/bridges/binance/tests/binance_smokes/binance_restore_smoke.rs's ",
            "binance_restore_adopts_a_resting_order_and_the_engine_cancels_it, spot lane: placed -> ",
            "adopted -> re-registered -> engine cancel -> gone at venue -> folded Canceled; and ",
            "the perp lane, crates/bridges/binance/tests/binance_smokes/binance_perp_restore_smoke.rs, green the ",
            "same day, broker-prefixed order client id stripped on the report); ",
            "openOrders echoes clientOrderId ",
            "(crates/bridges/binance/src/family/recon.rs's parse_perp_open_orders)"
        )),
        // `/v5/order/realtime` rows carry `orderLinkId`
        // (`crates/bridges/bybit/src/reconcile/mod.rs`'s `parse_orders`). ⚠ That endpoint reports
        // open AND recently closed orders (its `fetch_order_status_reports` doc says so), so the
        // restore must filter on status before adopting.
        Venue::Bybit => RestoreRow::enabled(concat!(
            "demo smoke green 2026-10-24, twice (crates/bridges/bybit/tests/bybit_smokes/bybit_restore_smoke.rs's ",
            "bybit_restore_adopts_a_resting_order_and_the_engine_cancels_it on bybit#DEMO: placed -> ",
            "adopted -> re-registered -> engine cancel -> closed row not adopted -> folded Canceled); ",
            "order/realtime echoes orderLinkId (crates/bridges/bybit/src/reconcile/mod.rs's ",
            "parse_orders) and also lists recently closed orders, which the planner never adopts"
        )),
        // `orders-pending` rows carry `clOrdId`
        // (`crates/bridges/okx/src/reconcile/mod.rs`'s `parse_orders_pending`, `order_client_id`).
        Venue::Okx => RestoreRow::enabled(concat!(
            "demo smoke green 2026-10-10 (crates/bridges/okx/tests/okx_smokes/okx_restore_smoke.rs's ",
            "okx_restore_adopts_a_resting_order_and_the_engine_cancels_it: placed -> adopted -> ",
            "re-registered -> engine cancel -> gone at venue -> folded Canceled); orders-pending ",
            "echoes clOrdId (crates/bridges/okx/src/reconcile/mod.rs's parse_orders_pending)"
        )),
        // `get_open_orders_by_instrument` rows carry `label`, which IS our order client id; an empty label is
        // `order_client_id: None` rather than a dropped row
        // (`crates/bridges/deribit/src/reconcile/mod.rs`'s `parse_open_orders`).
        Venue::Deribit => RestoreRow::enabled(concat!(
            "testnet smoke green 2026-10-10 (crates/bridges/deribit/tests/deribit_smokes/deribit_restore_smoke.rs's ",
            "deribit_restore_adopts_a_resting_order_and_the_engine_cancels_it: placed -> adopted -> ",
            "re-registered -> engine cancel -> gone at venue -> folded Canceled, the cancel finding ",
            "the order by label, crates/bridges/deribit/src/execution/rest.rs's cancel_order); open orders ",
            "echo label as the order client id (crates/bridges/deribit/src/reconcile/mod.rs's parse_open_orders)"
        )),
        // The report carries the order client id (`clientExtensions.id`), venue id, canonical symbol and units, one
        // read per instrument the client was told; a cancel goes to `@{order_client_id}`, so no id map has to survive
        // the restart; `adopt_restored` teaches the fill's symbol.
        Venue::Oanda => RestoreRow::enabled(concat!(
            "practice smoke green 2026-11-06 (crates/bridges/oanda/tests/oanda_smokes/oanda_restore_smoke.rs's ",
            "oanda_restore_adopts_a_resting_order_and_the_engine_cancels_it: placed -> adopted -> ",
            "re-registered -> engine cancel -> gone at venue -> folded Canceled); orders echo ",
            "clientExtensions.id (crates/bridges/oanda/src/reconcile/mod.rs's parse_order_reports) and ",
            "a cancel goes by it (crates/bridges/oanda/src/execution/mod.rs's run_on)"
        )),
        // IG mints its own `dealReference`; its working orders report `order_client_id: None` after a
        // restart. Our order-client-id-derived reference is not on the row (measured: `GET /workingorders` Version 2
        // rows carry none, `crates/bridges/ig/CLAUDE.md`), and a cancel needs the `dealId` a restart
        // empties (a gatewayhub restart alone is re-taught it: `crates/bridges/ig/src/execution/mod.rs`'s
        // `teach_deal_ids`). The core's pass joins a row with no order client id to its restored order by the
        // `dealId` the ownership line learned (`crates/vike-execution/src/recon/restore.rs`'s
        // `name_by_venue_order_id`) and teaches the bridge that id (`VENUE_ID_RESTORE_VENUES`). An order whose
        // `/confirms` never answered has no `dealId` on its line and stays unproven. A fill that landed while the
        // node was down is NOT proven to join its order: the activity row names no id of ours and its venue id is the
        // `dealReference`, not the `dealId` (the exec conformance harness keeps ig's `FillJoin` row `Deferred`).
        Venue::Ig => RestoreRow::enabled(concat!(
            "demo smoke green 2026-12-27 23:15 UTC (crates/bridges/ig/tests/ig_smokes/ig_restore_smoke.rs's ",
            "ig_restore_adopts_a_resting_order_and_the_engine_cancels_it: placed -> listed with no id of ours -> ",
            "named by dealId -> adopted -> re-registered -> engine cancel -> gone at venue -> folded Canceled); ",
            "working orders carry no order client id (crates/bridges/ig/src/reconcile/mod.rs's parse_working_orders), ",
            "so the pass names one by the dealId the ownership line learned (VENUE_ID_RESTORE_VENUES) and ",
            "teach_deal_ids re-teaches its cancel"
        )),
        // The Orders table reports `order_client_id: None`, the shim stamps a constant `CustomID`
        // (`crates/bridges/fxcm/src/shim/fcshim.cpp`'s `RustShimEntry`), and a cancel needs the order,
        // account and offer ids, which the Orders table does not carry. A gatewayhub restart alone is re-taught
        // by the venue order id the tradehub's core holds (`crates/bridges/fxcm/src/execution/restore.rs`'s `bind_restored`),
        // which rebinds the listing and the fill routes, and the bridge rebuilds the cancel's ids from the
        // venue (`crates/bridges/fxcm/src/execution/restore.rs`'s `adopt_taught`: an exit's from the exits listing, an
        // entry's from the account and the Offers row of its symbol); a restart of both daemons is joined
        // by the same id (`crates/vike-execution/src/recon/restore.rs`'s `name_by_venue_order_id`,
        // `VENUE_ID_RESTORE_VENUES`). The report states no terms, so an adopted order keeps the price and the WHOLE
        // quantity its line remembered; an exit spanning several trades is joined by its first leg only. A fill that
        // landed while the node was down is NOT proven to join its order: the fill row is one per OPEN trade and
        // names no id of ours (the exec conformance harness keeps fxcm's `FillJoin` row `Deferred`).
        Venue::Fxcm => RestoreRow::enabled(concat!(
            "demo smoke green 2026-12-27 23:29 UTC, both cases (crates/bridges/fxcm/tests/fxcm_smokes/fxcm_restore_smoke.rs's ",
            "fxcm_restore_adopts_a_resting_order_and_the_engine_cancels_it and ",
            "fxcm_restore_adopts_a_resting_exit_and_the_engine_cancels_it: placed by another process -> listed with no ",
            "order client id -> named by OrderID -> adopted -> re-registered -> engine cancel rebuilt from the venue -> ",
            "gone at venue -> folded Canceled); the Orders table carries no order client id ",
            "(crates/bridges/fxcm/src/reconcile/mod.rs's parse_orders), so the pass names one by the venue order id the ",
            "ownership line learned (VENUE_ID_RESTORE_VENUES) and adopt_restored rebuilds its cancel"
        )),
        // The sidecar's `recon` answer DOES name a resting order by the order client id in its label and a new
        // sidecar takes it up (decisions 0235 and 0212), so a plain limit can come back (`LABEL_RESTORE_VENUES`).
        // A node's take-profit is a `limit` the venue stores as a price with no order client id, and a restarted
        // gatewayhub's client has forgotten it (`ReconcileSource::protections`), so it is absent from every report:
        // `PROTECTION_HOLD_RESTORE_VENUES` makes the planner HOLD a reduce-only entry here, never gone by silence.
        // The smoke also measured the listing the silence rule leans on: ONE resting order, on every read of a fresh
        // sidecar for the whole quiet span. That is not the position report's proof: `hybrid` and `synthesize` stay
        // refused for this venue (the root `CLAUDE.md`'s rollout rule).
        Venue::Dukascopy => RestoreRow::enabled(concat!(
            "demo smoke green 2026-12-27 23:30 to 23:41 UTC, three cases ",
            "(crates/bridges/dukascopy/tests/dukascopy_live_smoke/dukascopy_restore_smoke.rs's ",
            "dukascopy_restore_adopts_a_resting_order_and_the_engine_cancels_it: placed -> named by its label after a ",
            "sidecar restart -> adopted -> re-registered -> engine cancel -> gone at venue -> folded Canceled; ",
            "dukascopy_restore_lists_a_resting_order_on_every_read_for_the_quiet_span: listed on all 121 reads over ",
            "600 s, never absent; dukascopy_restore_holds_a_take_profit_the_fresh_report_cannot_list: absent after the ",
            "restart and HELD by the planner); the report decodes our order client id from the label ",
            "(LABEL_RESTORE_VENUES; crates/bridges/dukascopy/src/reconcile/mod.rs's order_reports), and a restored ",
            "reduce-only order absent from it is held, never gone by silence (PROTECTION_HOLD_RESTORE_VENUES)"
        )),
        // A post-restart report maps an order to an order client id only through the in-process registry
        // lookup, which a restart empties, so it reports `order_client_id: None`.
        Venue::Polymarket => RestoreRow::never(concat!(
            "a post-restart report cannot be mapped back to our order client id ",
            "(crates/bridges/polymarket/src/reconcile/mod.rs's parse_order_reports)"
        )),
        // The socket report carries `orderRef`, the order id, the symbol the read pins and the filled
        // quantity; the exec connection learns its own open orders by the same `orderRef`, so a cancel
        // finds the id; what the host taught outlives the daily rebuild
        // (`crates/bridges/vike-ibkr/src/execution/taught.rs`'s `KEPT_TAUGHT`).
        Venue::Ibkr => RestoreRow::enabled(concat!(
            "paper smoke green 2026-11-06 (crates/bridges/vike-ibkr/tests/ibkr_smokes/ibkr_restore_smoke.rs's ",
            "ibkr_restore_adopts_a_resting_order_and_the_engine_cancels_it: placed -> adopted -> ",
            "re-registered -> rebuilt -> engine cancel -> gone at venue -> folded Canceled); orders ",
            "echo orderRef (crates/bridges/vike-ibkr/src/reconcile/socket.rs's parse_socket_order_reports)"
        )),
        // The ORDER parser reads the order client id (`clientOrderId`, falling back to `tradeData.label`), which
        // `order_client_id_budget_for("ctrader")` records as echoed, and the connect seed teaches a cancel its
        // `orderId`, so a plain limit comes back.
        // A reduce-only exit that spans hedged positions rests as legs `<order client id>L<n>`; after a restart the
        // report folds them under `<order client id>` again (`exit_of_leg`'s v2 fallback) and the connect rebuilds
        // their table (`crates/bridges/ctrader/src/transport/connection/reconcile.rs`'s `adopt_bound_exits`), so the
        // engine's cancel of the exit reaches every leg that rests.
        Venue::Ctrader => RestoreRow::enabled(concat!(
            "demo smoke green 2026-12-27 23:14 UTC, both cases (crates/bridges/ctrader/tests/ctrader_restore_smoke.rs's ",
            "ctrader_restore_adopts_a_resting_order_and_the_engine_cancels_it: placed -> adopted -> re-registered -> ",
            "engine cancel -> gone at venue -> folded Canceled; and ",
            "ctrader_restore_adopts_a_split_exit_and_the_engine_cancels_both_legs on the hedged account: two legs ",
            "placed -> regrouped at connect -> ONE row adopted -> engine cancel -> both legs gone at venue -> folded ",
            "Canceled); orders echo clientOrderId (crates/bridges/ctrader/src/reconcile/mod.rs's parse_orders)"
        )),
        // `parse_orders` reads Alpaca's `client_order_id`, which `order_client_id_budget_for("alpaca")` records as
        // echoed; the order read is `status=all`, so a terminal row is the proof of gone; the cancel looks the venue
        // id up by our id, and `adopt_restored` teaches the fill's symbol (`submitted_symbols`).
        Venue::Alpaca => RestoreRow::enabled(concat!(
            "sandbox smoke green 2026-12-27 (crates/bridges/alpaca/tests/alpaca_restore_smoke.rs's ",
            "alpaca_restore_adopts_a_resting_order_and_the_engine_cancels_it: placed -> adopted -> ",
            "re-registered -> engine cancel -> gone at venue (terminal row) -> folded Canceled); orders echo ",
            "client_order_id (crates/bridges/alpaca/src/reconcile/mod.rs's parse_orders)"
        )),
        // Aster is a Binance fork whose report echoes the order client id, but every aster pass is an
        // authenticated MAINNET read (`crates/bridges/aster/CLAUDE.md`), so it never joins a
        // demo-proven set.
        Venue::Aster => RestoreRow::never(concat!(
            "its reconcile passes are authenticated MAINNET reads ",
            "(crates/bridges/aster/src/reconcile.rs's ReconcileClientAster)"
        )),
        // The report echoes the cloid HASH, not our id
        // (`crates/bridges/hyperliquid/src/reconcile/mod.rs`'s `parse_orders`), but the hash is a
        // pure function of the order client id: the core asks the client for it
        // (`ExecutionClient::wire_id_for`, decision 0121) and rewrites the pass's reports before
        // planning. The one NAMED exception to the echo rule: `WIRE_ID_RESTORE_VENUES`.
        Venue::Hyperliquid => RestoreRow::enabled(concat!(
            "testnet smoke green 2026-10-10 (crates/bridges/hyperliquid/tests/",
            "hyperliquid_restore_smoke.rs: placed -> 0x cloid reported -> translated -> adopted -> ",
            "re-registered -> engine cancel -> gone at venue -> folded Canceled); the report echoes ",
            "the keccak cloid, not our order client id (crates/bridges/hyperliquid/src/reconcile/mod.rs's ",
            "parse_orders), which the restore translates through ExecutionClient::wire_id_for ",
            "(crates/bridges/hyperliquid/src/execution/client.rs's with_venue_hooks)"
        )),
        // vike:new-venue:row // TODO(new-venue: {venue}): a NAMED row; Enabled only with a demo smoke and an order client id echo
        // vike:new-venue:row Venue::{Venue} => RestoreRow::never("scaffolded: nothing declared yet"),
        Venue::User | Venue::Sim => {
            RestoreRow::never("not a roster venue: nothing declares its open-orders report")
        }
    }
}

/// Does the restore run for `venue`? `false` for every venue not NAMED
/// [`RestoreState::Enabled`] and for any unknown string.
#[must_use]
pub fn restores_orders(venue: Venue) -> bool {
    restore_row_for(venue).restores()
}

/// How long, in event-clock milliseconds counted from the first sweep that sees it (or its first held
/// crossing on a core with no sweep), the core HOLDS a restored core-held stop for its account's first
/// reconcile pass before the hold LAPSES and the stop fires against the book as it stands
/// (`crates/vike-core/src/runtime/cold/core_held.rs`'s `hold_restored_stop`).
///
/// The hold covers the stretch between a restart and the first reconcile pass, in which the stop's
/// position may have closed while the node was down; the pass releases it. This window is only the
/// backstop for a pass that never comes (reconcile off, a fetch that keeps failing), so that an
/// account is not left without its stop for ever.
///
/// ⚠ **It is also a deadline the first pass has to beat.** A pass that arrives after the window
/// finds the stop already released. The first pass runs after `config.reconcile_startup_delay_ms`,
/// so that row is bounded by [`MAX_RECONCILE_STARTUP_DELAY_MS`], half of this window, and refused
/// above it at the write and at the load. The other half is the room the pass itself needs (its
/// venues are fetched one after another).
pub const RESTORED_STOP_HOLD_MS: i64 = 120_000;

/// The longest `config.reconcile_startup_delay_ms` the settings loader accepts, in milliseconds:
/// HALF of [`RESTORED_STOP_HOLD_MS`], so the first reconcile pass starts well inside the window in
/// which a restored core-held stop is held for it
/// (`crates/vike-config/src/config/apply.rs`'s `Config::apply` enforces it through `check_at_most`).
///
/// A literal, not an expression over the window, because the docs gate reads it as text
/// (`crates/vike-ops/tests/docs/docs_constants_gate/claim_table.rs`'s `CLAIMS` row for the knob);
/// `the_startup_delay_bound_is_half_the_stop_hold` pins the two together.
pub const MAX_RECONCILE_STARTUP_DELAY_MS: u32 = 60_000;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::venue_order_client_id_budget::{OrderClientIdCarriage, order_client_id_budget_for};

    /// The venues still waiting on a green demo smoke (the row says `awaiting_smoke`): none since RISK-3's five opened.
    const PLANNED: &[Venue] = &[];

    /// The venues whose restore smoke is green: the row says `enabled` and the restore runs.
    const ENABLED: &[Venue] = &[
        Venue::Binance,
        Venue::Bybit,
        Venue::Okx,
        Venue::Deribit,
        Venue::Hyperliquid,
        Venue::Oanda,
        Venue::Ibkr,
        Venue::Alpaca,
        Venue::Ctrader,
        Venue::Ig,
        Venue::Fxcm,
        Venue::Dukascopy,
    ];

    /// The venues that stay off, with the reason class on their row.
    #[rustfmt::skip]
    const NEVER: &[Venue] = &[
        Venue::Polymarket, Venue::Aster,
        // vike:new-venue:row Venue::{Venue}, // TODO(new-venue: {venue}): off until a demo smoke proves the round trip
    ];

    /// A named way back to our order client id other than the echo: one of the three exception lists.
    fn named_back(v: Venue) -> bool {
        [WIRE_ID_RESTORE_VENUES, VENUE_ID_RESTORE_VENUES, LABEL_RESTORE_VENUES]
            .iter()
            .any(|list| list.contains(&v))
    }

    /// Completeness vs [`VENUES`]: every roster venue is in exactly one of the two lists and its
    /// row exists and says why; the lists name no extra venue.
    #[test]
    fn every_roster_venue_has_a_restore_row() {
        assert_eq!(
            PLANNED.len() + ENABLED.len() + NEVER.len(),
            Venue::BRIDGES.len(),
            "every roster venue classified exactly once, no extras"
        );
        for &v in Venue::BRIDGES {
            let lists = [PLANNED, ENABLED, NEVER].iter().filter(|l| l.contains(&v)).count();
            assert_eq!(lists, 1, "{v} must be classified exactly once");
            assert!(!restore_row_for(v).reason.is_empty(), "{v}: a row without a reason");
        }
        for &v in PLANNED.iter().chain(ENABLED).chain(NEVER) {
            assert!(v.has_bridge(), "{v} is not a roster venue");
        }
        let nope = restore_row_for(Venue::User);
        assert_eq!(nope.state, RestoreState::Never);
        assert!(!restores_orders(Venue::User), "a venue with no bridge must fail CLOSED");
    }

    /// The whole table, verbatim: venue, state, and whether the restore runs. A venue is `Enabled`
    /// only once its restore smoke is green.
    #[test]
    fn the_restore_matrix_is_pinned_verbatim() {
        use RestoreState::{Enabled, Never};
        #[rustfmt::skip]
        const MATRIX: &[(Venue, RestoreState, bool)] = &[
            (Venue::Binance,     Enabled,       true),
            (Venue::Bybit,       Enabled,       true),
            (Venue::Okx,         Enabled,       true),
            (Venue::Deribit,     Enabled,       true),
            (Venue::Oanda,       Enabled,       true),
            (Venue::Ig,          Enabled,       true),
            (Venue::Fxcm,        Enabled,       true),
            (Venue::Dukascopy,   Enabled,       true),
            (Venue::Polymarket,  Never,         false),
            (Venue::Ibkr,        Enabled,       true),
            (Venue::Ctrader,     Enabled,       true),
            (Venue::Alpaca,      Enabled,       true),
            (Venue::Aster,       Never,         false),
            (Venue::Hyperliquid, Enabled,       true),
            // vike:new-venue:row (Venue::{Venue}, Never, false), // TODO(new-venue: {venue}): move with the row above
        ];
        assert_eq!(MATRIX.len(), Venue::BRIDGES.len(), "the pin names every roster venue once");
        for &(v, state, runs) in MATRIX {
            assert_eq!(restore_row_for(v).state, state, "{v}");
            assert_eq!(restores_orders(v), runs, "{v}");
        }
    }

    /// The planned venues are exactly the `AwaitingSmoke` rows, the enabled ones are exactly the
    /// `Enabled` rows, and the never-set carries neither state, so a flip cannot be made for the
    /// wrong venue by accident.
    #[test]
    fn only_the_planned_venues_await_a_smoke() {
        for &v in Venue::BRIDGES {
            let awaiting = restore_row_for(v).state == RestoreState::AwaitingSmoke;
            assert_eq!(awaiting, PLANNED.contains(&v), "{v}");
        }
        for &v in ENABLED {
            assert_eq!(restore_row_for(v).state, RestoreState::Enabled, "{v}");
            assert!(restores_orders(v), "{v} is in the enabled set");
        }
        for &v in NEVER {
            assert_eq!(restore_row_for(v).state, RestoreState::Never, "{v}");
            assert!(!restores_orders(v), "{v} is in the never-set");
        }
    }

    /// The venues a restore table would break the order client id rule for, given any `enabled` predicate: a
    /// venue that restores must have an order client id row that ECHOES the id back, unless it is a named
    /// exception ([`WIRE_ID_RESTORE_VENUES`], [`VENUE_ID_RESTORE_VENUES`], [`LABEL_RESTORE_VENUES`]). Takes the
    /// predicate so the check can be run against the real table AND against a table with everything switched on.
    fn echo_rule_violations(enabled: impl Fn(Venue) -> bool) -> Vec<Venue> {
        Venue::BRIDGES
            .iter()
            .copied()
            .filter(|&v| {
                enabled(v)
                    && !order_client_id_budget_for(v).echoes_order_client_id()
                    && !named_back(v)
            })
            .collect()
    }

    /// THE cross-pin: every venue that restores echoes the order client id per `order_client_id_budget_for`, which is
    /// real code. A venue enabled here without the echo goes red here, not on a live order.
    #[test]
    fn an_enabled_venue_echoes_the_order_client_id() {
        // Not vacuous: the enabled set is non-empty, so the loop below EXECUTES the echo rule.
        assert!(
            Venue::BRIDGES.iter().any(|&v| restores_orders(v)),
            "no venue restores: the pin is vacuous"
        );
        assert_eq!(echo_rule_violations(restores_orders), Vec::<Venue>::new());
        for &v in Venue::BRIDGES {
            if restores_orders(v) && !named_back(v) {
                assert!(
                    order_client_id_budget_for(v).echoes_order_client_id(),
                    "{v} restores but its order client id is not echoed"
                );
            }
        }
    }

    /// The exception list is PINNED, not open: exactly the venues whose client answers
    /// `ExecutionClient::wire_id_for`, each really a venue the echo rule would otherwise refuse (an
    /// exception for an echoing venue is vacuous and hides a future change of its order client id row) and each
    /// a roster venue that is planned or enabled. Growing it is a decision, and the bridge's own
    /// test (`crates/bridges/hyperliquid/src/execution/execution_tests.rs`'s
    /// `wire_id_for_is_the_cloid_a_submit_puts_on_the_wire`) is where the override is proven.
    #[test]
    fn the_wire_id_exception_list_is_pinned() {
        assert_eq!(WIRE_ID_RESTORE_VENUES, &[Venue::Hyperliquid]);
        exception_list_holds(WIRE_ID_RESTORE_VENUES);
    }

    /// The venue-id exception list is PINNED like the wire-id one: ig and fxcm, whose rows carry no id of ours after a
    /// restart of both daemons and which the pass names by the venue order id the ownership line learned
    /// (`vike_execution::recon::name_by_venue_order_id`; `crates/vike-core/src/runtime/tests/restore/verdicts.rs`'s
    /// `an_order_client_id_less_row_of_the_acknowledged_venue_id_is_adopted_and_taught_and_a_strangers_stays_foreign`
    /// is where the core proves the join). Growing it is a decision.
    #[test]
    fn the_venue_id_exception_list_is_pinned() {
        assert_eq!(VENUE_ID_RESTORE_VENUES, &[Venue::Ig, Venue::Fxcm]);
        exception_list_holds(VENUE_ID_RESTORE_VENUES);
    }

    /// The label exception list is PINNED like the wire-id one: dukascopy, whose report decodes our order client id
    /// from the label its sidecar wrote. Growing it is a decision.
    #[test]
    fn the_label_exception_list_is_pinned() {
        assert_eq!(LABEL_RESTORE_VENUES, &[Venue::Dukascopy]);
        exception_list_holds(LABEL_RESTORE_VENUES);
    }

    /// Each member of an exception `list` is a roster venue the echo rule would otherwise refuse (an exception for an
    /// echoing venue is vacuous and hides a future change of its order client id row), planned or enabled, and in no
    /// other exception list (one way back per venue).
    fn exception_list_holds(list: &[Venue]) {
        for &v in list {
            assert!(v.has_bridge(), "{v} is not a roster venue");
            assert!(
                !order_client_id_budget_for(v).echoes_order_client_id(),
                "{v} echoes the order client id, so it needs no exception"
            );
            assert!(
                PLANNED.contains(&v) || ENABLED.contains(&v),
                "{v} is excepted from the echo rule but is neither planned nor enabled"
            );
            let lists = [WIRE_ID_RESTORE_VENUES, VENUE_ID_RESTORE_VENUES, LABEL_RESTORE_VENUES];
            assert_eq!(lists.iter().filter(|l| l.contains(&v)).count(), 1, "{v}: one way back");
        }
    }

    /// The protection-hold list is PINNED: dukascopy alone, a roster venue that is planned or enabled (a venue whose
    /// restore is off holds nothing to protect). Growing it is a decision.
    #[test]
    fn the_protection_hold_list_is_pinned() {
        assert_eq!(PROTECTION_HOLD_RESTORE_VENUES, &[Venue::Dukascopy]);
        for &v in PROTECTION_HOLD_RESTORE_VENUES {
            assert!(v.has_bridge(), "{v} is not a roster venue");
            assert!(
                PLANNED.contains(&v) || ENABLED.contains(&v),
                "{v}: neither planned nor enabled"
            );
        }
    }

    /// The pin above checks only the rows as shipped, so prove the check can fail: with EVERY
    /// venue switched on, the violations are exactly the venues whose order client id row is not echoed and
    /// that are not a named exception.
    #[test]
    fn the_echo_check_bites_when_a_venue_without_an_echo_is_switched_on() {
        let mut expected: Vec<Venue> = Venue::BRIDGES
            .iter()
            .copied()
            .filter(|&v| !order_client_id_budget_for(v).echoes_order_client_id() && !named_back(v))
            .collect();
        let mut got = echo_rule_violations(|_| true);
        expected.sort_unstable_by_key(|v| v.word());
        got.sort_unstable_by_key(|v| v.word());
        assert_eq!(got, expected);
        assert!(!got.is_empty(), "the roster has venues that do not echo the order client id");
        assert!(
            got.contains(&Venue::Polymarket),
            "polymarket reports no order client id and has no wire id"
        );
        assert!(
            !got.contains(&Venue::Hyperliquid),
            "HL echoes a hash, but its wire id is derivable: a named exception"
        );
        for v in [Venue::Ig, Venue::Fxcm, Venue::Dukascopy] {
            assert!(!got.contains(&v), "{v} is named back by its venue id or its label");
        }
    }

    /// The planned and enabled venues are only restorable because their order client id rows echo (or, for a
    /// named exception, because the pass names the row another way); if one of those rows moves, the plan
    /// is stale and this says so before the flip does.
    #[test]
    fn the_planned_venues_all_echo_the_order_client_id() {
        for &v in PLANNED.iter().chain(ENABLED) {
            assert!(
                order_client_id_budget_for(v).echoes_order_client_id() || named_back(v),
                "{v} is planned for the restore but its order client id is not echoed"
            );
        }
    }

    /// The echo does not open a row: aster echoes the order client id and stays `never` for its own reason (its
    /// passes are mainnet reads); alpaca and ctrader echo it too and each opened only with its own smoke.
    /// So `row_symbol_is_taught` (restore open AND echoed) still answers `false` for aster.
    #[test]
    fn an_echoing_venue_stays_off_for_its_own_reason() {
        let echoes = |v: Venue| order_client_id_budget_for(v).echoes_order_client_id();
        let echoing_never: Vec<Venue> = Venue::BRIDGES
            .iter()
            .copied()
            .filter(|&v| echoes(v) && restore_row_for(v).state == RestoreState::Never)
            .collect();
        assert_eq!(echoing_never, [Venue::Aster]);
        let echoing_but_off: Vec<Venue> =
            Venue::BRIDGES.iter().copied().filter(|&v| echoes(v) && !restores_orders(v)).collect();
        assert_eq!(echoing_but_off, [Venue::Aster]);
    }

    /// A venue whose order client id row is `NotOnTheWire` is never allowed, whatever its row says, unless a named
    /// exception names its rows another way: the restore maps by order client id and such a venue's reports cannot
    /// carry ours.
    #[test]
    fn a_venue_whose_order_client_id_row_is_not_on_the_wire_is_never_enabled() {
        for &v in Venue::BRIDGES {
            if order_client_id_budget_for(v) == OrderClientIdCarriage::NotOnTheWire
                && !named_back(v)
            {
                assert!(
                    !restores_orders(v),
                    "{v}: NotOnTheWire cannot be restored by order client id"
                );
                assert!(
                    !PLANNED.contains(&v) && !ENABLED.contains(&v),
                    "{v}: NotOnTheWire cannot be a planned or enabled venue"
                );
            }
        }
    }

    /// The loader's upper bound on the first pass's delay is HALF the window in which a restored
    /// core-held stop is held for that pass. The two are written as separate literals (the docs gate
    /// reads the bound as text), so this is what keeps them one fact: widening the window without the
    /// bound, or the bound without the window, goes red here instead of reopening a hole in which the
    /// hold lapses before the first pass and the stop fires on a position the venue may have closed.
    #[test]
    fn the_startup_delay_bound_is_half_the_stop_hold() {
        assert_eq!(
            i64::from(MAX_RECONCILE_STARTUP_DELAY_MS) * 2,
            RESTORED_STOP_HOLD_MS,
            "the startup-delay bound must stay half of the stop hold"
        );
    }
}
