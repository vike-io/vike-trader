//! **A resource only ONE account of a venue may hold per process** — which account holds it, and
//! the claim. Generic over `VenueAdapterDeclaration::process_exclusive`; dukascopy's JForex sidecar is the
//! one such resource today (`crates/bridges/dukascopy/src/adapter.rs`'s module doc carries the
//! evidence and the measurement that would retire the limit). The claim is RAII: a guard is released
//! when it drops, so a failed start never refuses the next account with an untrue reason, and a
//! running resource's claim rides its client ([`hold_while_running`]) and ends with it. It is
//! keyed on the RESOURCE (`ProcessExclusive::resource`), not the venue: two venues declaring one
//! resource exclude each other.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use vike_model::accounts::account_keys::AccountLabel;
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

use super::registry::VenueAdapterRow;
use crate::trade::adapters::snapshot::TradeLaneSnapshot;

/// Which armed LABELLED account holds the resource. `armed`: every labelled account whose arming
/// stands on its own merits (operator-armed, store-identified, credentialed), in label order:
///
/// * **none** → [`AccountLabel::Default`] (every deployment today; it starts `DUKASCOPY_DEMO1_*`).
/// * **exactly one** → that account, and **the DEFAULT account declines**.
/// * **more than one** → the FIRST in label order; the rest decline.
///
/// # ⚠ Why the DEFAULT account declines, which is the whole point
///
/// The fan-out starts the default account FIRST ([`crate::accounts_to_run`],
/// `vike_config::account_arming::known_accounts`), and both accounts' rows are active at a demo tier on any box
/// trading two dukascopy books, so a first-come claim let the default take the sidecar every time:
/// **no configuration could start the second account** — the feature shipped unreachable. An
/// ACTIVE labelled `account` row (dukascopy's second book: `label` = its book number) means *trade
/// this account*, so the unnamed one yields; refusing BOTH would punish a clearly stated
/// configuration.
///
/// ⚠ **The cost**: on a box arming a labelled dukascopy account, the DEFAULT account does NOT RUN
/// (decision 0156) where it used to trade. Loud (an `error!` naming the holder;
/// `vike_model::ArmingBlock::SidecarHeldElsewhere` via `ArmingAccount::why`), and a strategy mount
/// on it starts halted on the account's placeholder (`crates/vike-tradehub-core/src/node/accounts.rs`'s
/// `unstarted_mount_accounts`, decision 0305's ruling 3). To get the default back, deactivate the labelled row
/// (`vike-trader account deactivate --id N`).
///
/// # More than one is a PICK, and picking is legitimate here
///
/// Elsewhere in dukascopy a guess would pick a LEGAL ENTITY, so it refuses
/// (`crates/bridges/dukascopy/src/account/pick.rs`'s `RefusalDukascopy`); here each account keeps its
/// own key family and only a PROCESS RESOURCE is rationed. The loser does not run, the projection
/// says so, and a strategy naming it starts halted (above).
pub(crate) fn pick_holder(armed: &[AccountLabel]) -> AccountLabel {
    armed.first().cloned().unwrap_or(AccountLabel::Default)
}

/// Which account of `venue` holds this process's exclusive resource, from the `account` table.
///
/// Candidates: LABELLED accounts whose own tier (`vike_config::account_arming`'s `account_tier`) passes
/// `crate::arming`'s `account_arming_raw`, which does NOT ask the exclusive question (that is what
/// makes this terminate). A labelled account that cannot arm — an inactive or paper row, no keys —
/// takes nothing from the default. Cost: one key parse + one `account_arming_raw` per labelled
/// account, per row — arithmetic over maps already held.
pub(crate) fn holder(
    registry: &'static [VenueAdapterRow],
    venue: &str,
    vars: &HashMap<String, String>,
    policy: Option<&TradeLaneSnapshot>,
) -> AccountLabel {
    // No policy = no account table: the DEFAULT account holds it.
    let Some(p) = policy else { return AccountLabel::Default };
    let armed: Vec<AccountLabel> =
        vike_config::account_arming::known_accounts(venue, Some(&p.accounts))
            .into_iter()
            .filter(|l| !l.is_default())
            .filter(|l| {
                // An account the table does not run, or runs at `paper`, holds no session.
                vike_config::account_arming::account_tier(Some(&p.accounts), venue, l).is_ok_and(
                    |tier| {
                        super::arming::account_arming_raw(registry, venue, l, vars, tier, Some(p))
                            .0
                            .is_some_and(|t| t != vike_model::AccountTier::Paper)
                    },
                )
            })
            .collect();
    pick_holder(&armed)
}

/// Whether `label` holds `venue`'s resource.
pub(crate) fn holds(
    registry: &'static [VenueAdapterRow],
    venue: &str,
    label: &AccountLabel,
    vars: &HashMap<String, String>,
    policy: Option<&TradeLaneSnapshot>,
) -> bool {
    *label == holder(registry, venue, vars, policy)
}

/// The resources this process has claimed, by `ProcessExclusive::resource`.
static CLAIMED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A held claim, RELEASED on drop.
///
/// ⚠ **The release is the point (a live defect when missing):** a never-cleared flag let a FAILED
/// start (absent jar, `Command::spawn` error, `Fatal` login envelope, `READY_TIMEOUT`) refuse every
/// later account with *this process already runs one*. RAII, not `release()` on the error arm: a
/// `return` added between claim and start would silently bring the leak back.
///
/// ⚠ **A running resource's claim is HANDED to its client** ([`hold_while_running`]) and lives exactly as
/// long as that client does. The claim used to be committed for "the life of the process", and the
/// process was the tradehub, which a restart killed together with its JForex child; the process is the
/// gatewayhub now, which outlives every tradehub, so a claim kept past the adapter would refuse the next
/// start (`already claimed`) until the gatewayhub itself restarted.
#[derive(Debug)]
pub(crate) struct ExclusiveClaim<'a> {
    claimed: &'a Mutex<Vec<String>>,
    resource: String,
}

impl Drop for ExclusiveClaim<'_> {
    fn drop(&mut self) {
        // A poisoned set is still a plain list of names — see [`claim_in`].
        let mut claimed = self.claimed.lock().unwrap_or_else(PoisonError::into_inner);
        claimed.retain(|r| r != &self.resource);
    }
}

/// **The claim of a RUNNING resource, held by the client that runs it.** A `Live` outcome's client is
/// wrapped in [`ExclusiveClaimClient`], which owns the claim and releases it when the client is dropped (the
/// session's adapter ended: a final detach, the orphan TTL, a restart after a bridge panic, or the
/// daemon stopping); any other outcome drops the claim here, so a start that came up empty frees the
/// resource at once.
pub(crate) fn hold_while_running(
    claim: ExclusiveClaim<'static>,
    outcome: vike_bridge_core::venue_adapter::AdapterOutcome,
) -> vike_bridge_core::venue_adapter::AdapterOutcome {
    use vike_bridge_core::venue_adapter::{AdapterOutcome, VenueAdapterExecutionOutcome};
    let AdapterOutcome { exec, reconcile: recon, identity } = outcome;
    let exec = match exec {
        VenueAdapterExecutionOutcome::Running(mut live) => {
            live.client = Box::new(ExclusiveClaimClient { inner: live.client, _claim: claim });
            VenueAdapterExecutionOutcome::Running(live)
        }
        VenueAdapterExecutionOutcome::NotRunning => VenueAdapterExecutionOutcome::NotRunning,
        VenueAdapterExecutionOutcome::Unreachable => VenueAdapterExecutionOutcome::Unreachable,
    };
    AdapterOutcome { exec, reconcile: recon, identity }
}

/// A bound exec client that owns its process-exclusive claim. Every door delegates, each explicitly (a
/// trait default here would shadow the inner client's override). ⚠ Field order is the release order:
/// the inner client is dropped (its sidecar torn down) BEFORE the claim is released, so the next start
/// never races a resource that is still going away.
pub(crate) struct ExclusiveClaimClient {
    inner: Box<dyn vike_execution::ExecutionClient<Sessions = OrderSessions> + Send>,
    _claim: ExclusiveClaim<'static>,
}

impl vike_execution::ExecutionClient for ExclusiveClaimClient {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &vike_model::OrderRequest,
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.inner.submit(request, sessions)
    }
    fn submit_batch(
        &mut self,
        requests: &[vike_model::OrderRequest],
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.inner.submit_batch(requests, sessions)
    }
    fn modify(
        &mut self,
        order: &vike_model::OrderRequest,
        sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        self.inner.modify(order, sessions, new_qty, new_price)
    }
    fn modify_trigger(
        &mut self,
        order: &vike_model::OrderRequest,
        sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        self.inner.modify_trigger(order, sessions, new_qty, new_price, new_trigger_price)
    }
    fn cancel(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
        intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.inner.cancel(key, sessions, intent)
    }
    fn cancel_batch(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<OrderSessions>,
        intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        self.inner.cancel_batch(keys, sessions, intent)
    }
    fn confirm(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.inner.confirm(key, sessions)
    }
    fn begin_detach(&mut self) {
        self.inner.begin_detach();
    }
    fn detach(&mut self) {
        self.inner.detach();
    }
    fn poll_events(&mut self) -> Option<vike_model::events::Event> {
        self.inner.poll_events()
    }
    fn submit_numbered(
        &mut self,
        request: &vike_model::OrderRequest,
        sessions: &Arc<OrderSessions>,
        order: Option<vike_execution::OrderCoreId>,
        symbol: vike_marketdata::Symbol,
    ) -> Result<(), &'static str> {
        self.inner.submit_numbered(request, sessions, order, symbol)
    }
    fn submit_born(
        &mut self,
        request: &vike_model::OrderRequest,
        sessions: &Arc<OrderSessions>,
        order: vike_execution::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.inner.submit_born(request, sessions, order, symbol)
    }
    fn submit_born_plain(
        &mut self,
        request: vike_model::OrderRequestPlain<&vike_model::OrderRequest>,
        sessions: &Arc<OrderSessions>,
        order: vike_execution::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.inner.submit_born_plain(request, sessions, order, symbol)
    }
    fn submit_born_plain_reduce_only(
        &mut self,
        request: vike_model::OrderRequestPlain<&vike_model::OrderRequest>,
        sessions: &Arc<OrderSessions>,
        order: vike_execution::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.inner.submit_born_plain_reduce_only(request, sessions, order, symbol)
    }
    fn poll_numbered(&mut self) -> Option<vike_execution::Polled> {
        self.inner.poll_numbered()
    }
    fn cancel_numbered(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
        order: Option<vike_execution::OrderCoreId>,
        intent: vike_model::OrderCancelIntent,
        cause: vike_model::events::CancelCause,
    ) -> Result<(), &'static str> {
        self.inner.cancel_numbered(key, sessions, order, intent, cause)
    }
    fn cancel_batch_numbered(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<OrderSessions>,
        orders: &[Option<vike_execution::OrderCoreId>],
        intent: vike_model::OrderCancelIntent,
        cause: vike_model::events::CancelCause,
    ) -> Result<(), &'static str> {
        self.inner.cancel_batch_numbered(keys, sessions, orders, intent, cause)
    }
    fn modify_numbered(
        &mut self,
        order: &vike_model::OrderRequest,
        sessions: &Arc<OrderSessions>,
        number: Option<vike_execution::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        self.inner.modify_numbered(order, sessions, number, new_qty, new_price)
    }
    fn modify_trigger_numbered(
        &mut self,
        order: &vike_model::OrderRequest,
        sessions: &Arc<OrderSessions>,
        number: Option<vike_execution::OrderCoreId>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        self.inner.modify_trigger_numbered(
            order,
            sessions,
            number,
            new_qty,
            new_price,
            new_trigger_price,
        )
    }
    fn has_events(&self) -> bool {
        self.inner.has_events()
    }
    fn mints_unique_trade_ids(&self) -> bool {
        self.inner.mints_unique_trade_ids()
    }
    fn on_bar(&mut self, bar: &vike_marketdata::Bar) {
        self.inner.on_bar(bar);
    }
    fn on_bar_sides(
        &mut self,
        bar: &vike_marketdata::Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        self.inner.on_bar_sides(bar, sides);
    }
    fn book_index(&self, symbol: vike_marketdata::Symbol) -> Option<usize> {
        self.inner.book_index(symbol)
    }
    fn on_bar_sides_at(
        &mut self,
        book: usize,
        bar: &vike_marketdata::Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        self.inner.on_bar_sides_at(book, bar, sides);
    }
    fn on_tick_quote_key(
        &mut self,
        symbol: vike_marketdata::Symbol,
        bid: f64,
        ask: f64,
        timestamp: i64,
    ) {
        self.inner.on_tick_quote_key(symbol, bid, ask, timestamp);
    }
    fn on_tick_trade_key(
        &mut self,
        symbol: vike_marketdata::Symbol,
        price: f64,
        size: f64,
        timestamp: i64,
    ) {
        self.inner.on_tick_trade_key(symbol, price, size, timestamp);
    }
    fn takes_l2_books(&self) -> bool {
        self.inner.takes_l2_books()
    }
    fn on_l2_book(&mut self, symbol: vike_marketdata::Symbol, book: &Arc<vike_marketdata::L2Book>) {
        self.inner.on_l2_book(symbol, book);
    }
    fn wants_in_bar_facts(&self) -> bool {
        self.inner.wants_in_bar_facts()
    }
    fn in_bar_facts(
        &mut self,
        symbol: vike_marketdata::Symbol,
        order: OrderIdKey,
        facts: vike_model::InBarOrderFacts,
    ) {
        self.inner.in_bar_facts(symbol, order, facts);
    }
    fn fill_at_close(&mut self, keys: &[OrderIdKey], bar_width_ms: i64) {
        self.inner.fill_at_close(keys, bar_width_ms);
    }
    fn fill_at_close_numbered(
        &mut self,
        orders: &[vike_execution::OrderCoreId],
        bar_width_ms: i64,
    ) {
        self.inner.fill_at_close_numbered(orders, bar_width_ms);
    }
    fn fill_at_open(&mut self, keys: &[OrderIdKey]) {
        self.inner.fill_at_open(keys);
    }
    fn hold_for_close(&mut self, hold: bool) {
        self.inner.hold_for_close(hold);
    }
    fn bars_closed(&mut self, close_ms: i64) {
        self.inner.bars_closed(close_ms);
    }
    fn moment_close(&mut self, close_ms: i64) {
        self.inner.moment_close(close_ms);
    }
    fn modify_semantics(&self) -> Option<vike_venues::ModifySemantics> {
        self.inner.modify_semantics()
    }
    fn wire_id_for(&self, key: OrderIdKey, sessions: &Arc<OrderSessions>) -> Option<OrderIdKey> {
        self.inner.wire_id_for(key, sessions)
    }
    fn adopt_restored(
        &mut self,
        orders: &[vike_execution::RestoredOrder],
        sessions: &Arc<OrderSessions>,
    ) {
        self.inner.adopt_restored(orders, sessions);
    }
    fn share_order_sessions(&mut self, sessions: &Arc<OrderSessions>) {
        self.inner.share_order_sessions(sessions);
    }
    fn on_contract_value(
        &mut self,
        symbol: vike_marketdata::Symbol,
        value: vike_model::ContractValue,
    ) {
        self.inner.on_contract_value(symbol, value);
    }
    fn on_position(&mut self, symbol: vike_marketdata::Symbol, size: f64) {
        self.inner.on_position(symbol, size);
    }
    fn on_lot(&mut self, symbol: vike_marketdata::Symbol, lot: f64) {
        self.inner.on_lot(symbol, lot);
    }
    fn on_quote_rate(&mut self, symbol: vike_marketdata::Symbol, rate: f64) {
        self.inner.on_quote_rate(symbol, rate);
    }
    fn rest_restored(
        &mut self,
        order: &vike_model::OrderRecord,
        mark: Option<f64>,
        last_fill_n: u64,
    ) -> bool {
        self.inner.rest_restored(order, mark, last_fill_n)
    }
}

/// The process-level backstop: `Some` for the first caller per resource. Never fires on a
/// correctly-resolved start ([`holder`] names one account; the start refuses the rest first); it
/// covers a process starting the venue TWICE, and two venues declaring the same resource.
///
/// ⚠ That second case is excluded HERE ONLY: [`holder`]/[`holds`] work per venue, so the
/// projection shows both holders armed and the second to start does not run
/// (`ArmingBlock::AdapterFailed`). No two declarations share a resource today.
#[must_use]
pub(crate) fn claim(resource: &str) -> Option<ExclusiveClaim<'static>> {
    claim_in(&CLAIMED, resource)
}

/// [`claim`] over a caller-supplied set — the test seam.
///
/// ⚠ A POISONED set is recovered, not read as "held": a plain list of names cannot be left
/// half-written, and `None` would refuse this account with an untrue *already claimed*.
#[must_use]
pub(crate) fn claim_in<'a>(
    claimed: &'a Mutex<Vec<String>>,
    resource: &str,
) -> Option<ExclusiveClaim<'a>> {
    let mut held = claimed.lock().unwrap_or_else(PoisonError::into_inner);
    if held.iter().any(|r| r == resource) {
        return None;
    }
    held.push(resource.to_string());
    Some(ExclusiveClaim { claimed, resource: resource.to_string() })
}

#[path = "exclusive_tests.rs"]
#[cfg(test)]
mod exclusive_tests;

#[path = "exclusive_fold_tests.rs"]
#[cfg(test)]
mod exclusive_fold_tests;
