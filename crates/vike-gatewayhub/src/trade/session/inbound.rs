//! What a session does with what its lease reads: commands, events, the ring, reconcile and the symbol facts.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Sender, TrySendError};
use std::time::{Duration, Instant};

use vike_gatewayhub_client::proto::{
    PROPERTIES_BUSY, PROPERTIES_NOT_STARTED, SYMBOL_FORGOTTEN, SymbolPropertiesRefusal,
    SymbolPropertiesRefusalCode, SymbolPropertiesWire, TradeDown, TradeStatusReport,
};
use vike_gatewayhub_client::refusals::RefusalGatewayhubTrade;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::{Event, OrderCancelRejected, OrderModifyRejected, OrderRejected};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{AccountTier, VenueReadKind};
use vike_order_sessions::OrderSessions;
use vike_utility::mutex::lock;
use vike_venues::BudgetClass;

use super::{
    AccountSession, EventRingPull, MAX_SYMBOL_FACTS_INFLIGHT, MAX_WATERMARKS,
    SymbolPropertiesLookupSlot, event_key, link, mode_refusal, now_ms,
};
use crate::budget::mode::BudgetAdmission;
use crate::budget::reads::{READ_REFUSED_REASON, spend_read};
use crate::trade::adapters::grid_watch::GridWatchWhy;
use crate::trade::dispatch::ExecutionClientDispatchCommand;
use crate::trade::lease::TradeLeaseHold;
use crate::trade::once::OnceMemoryRepeats;
use crate::trade::recon::ReconcileWorkerJob;

impl AccountSession {
    // ---- inbound -----------------------------------------------------------------------------------

    /// The watermark moves when a command frame is READ, before anything else is done with it.
    pub(crate) fn note_command_sequence(&self, client_id: &str, command_sequence: u64) {
        let mut inner = lock(&self.inner);
        inner.commands += 1;
        if inner.watermarks.len() >= MAX_WATERMARKS && !inner.watermarks.contains_key(client_id) {
            inner.watermarks.clear();
        }
        let slot = inner.watermarks.entry(client_id.to_string()).or_insert(0);
        *slot = (*slot).max(command_sequence);
    }

    /// Queue `cmd` for the adapter's dispatch thread, waiting while the queue is full (back-pressure on
    /// the client's writer) as long as `alive` holds. `Err` hands the command back: there is no adapter,
    /// its thread is gone or the wait was abandoned.
    pub(crate) fn enqueue(
        &self,
        cmd: ExecutionClientDispatchCommand,
        alive: impl Fn() -> bool,
    ) -> Result<(), ExecutionClientDispatchCommand> {
        let tx = {
            let mut inner = lock(&self.inner);
            // A supervised venue session that is down takes no command: it is answered (below, by
            // `synthesize`) with its refusal, instead of reaching an adapter the daemon tore down.
            if !inner.link.is_up() {
                return Err(cmd);
            }
            // A session whose rebuilt adapter cannot manage the orders of the one before it takes no order
            // verb either (`link` module, "Held").
            if inner.held.is_some() && link::carries_order(&cmd) {
                return Err(cmd);
            }
            if inner.supervised.is_some() {
                match &cmd {
                    ExecutionClientDispatchCommand::Submit { order } => {
                        inner.resting.sent(order.order_client_id, order.qty, &order.symbol)
                    }
                    ExecutionClientDispatchCommand::SubmitBatch { orders } => {
                        for order in orders {
                            inner.resting.sent(order.order_client_id, order.qty, &order.symbol);
                        }
                    }
                    _ => {}
                }
            }
            inner.adapter.as_ref().map(|a| a.command_tx.clone())
        };
        let Some(tx) = tx else { return Err(cmd) };
        let mut cmd = cmd;
        loop {
            match tx.try_send(cmd) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Disconnected(c)) => return Err(c),
                Err(TrySendError::Full(c)) => {
                    if !alive() {
                        return Err(c);
                    }
                    cmd = c;
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    /// A command that could not reach an adapter: the event the contract owes goes in the ring (in order
    /// with the venue's own). A submit is a TERMINAL reject, so no order silently vanishes.
    pub(crate) fn synthesize(&self, cmd: ExecutionClientDispatchCommand) {
        // The link's state first (down, given up, parked), then a held session's refusal, then the adapter's: each a
        // catalog refusal, the record's `error` alone.
        let error: Option<vike_errors::NestedError> = {
            let inner = lock(&self.inner);
            let held = inner
                .held
                .as_ref()
                .filter(|_| inner.adapter.as_ref().is_some_and(|a| !a.dead.load(Ordering::SeqCst)));
            let refusal =
                inner.link.refusal(self.account.venue).or_else(|| held.cloned()).unwrap_or(
                    if inner.adapter.is_some() {
                        RefusalGatewayhubTrade::AdapterGone
                    } else {
                        RefusalGatewayhubTrade::NoAdapterRunning
                    },
                );
            refusal.checked_error().map(vike_errors::NestedError::new)
        };
        let reject = |order: &vike_model::OrderRequest| {
            Event::OrderRejected(OrderRejected {
                cause: None,
                order_client_id: order.order_client_id,
                timestamp: order.timestamp,
                error,
            })
        };
        let cancel_rejected = |order_client_id: OrderIdKey| {
            Event::OrderCancelRejected(OrderCancelRejected { order_client_id, timestamp: 0, error })
        };
        match cmd {
            ExecutionClientDispatchCommand::Submit { order, .. } => {
                self.emit_event(reject(&order));
            }
            ExecutionClientDispatchCommand::SubmitBatch { orders, .. } => {
                for order in &orders {
                    self.emit_event(reject(order));
                }
            }
            ExecutionClientDispatchCommand::Cancel { key, .. } => {
                self.emit_event(cancel_rejected(key));
            }
            ExecutionClientDispatchCommand::CancelBatch { keys, .. } => {
                for key in keys {
                    self.emit_event(cancel_rejected(key));
                }
            }
            ExecutionClientDispatchCommand::Modify { order, .. } => {
                self.emit_event(Event::OrderModifyRejected(OrderModifyRejected {
                    order_client_id: order.order_client_id,
                    // stamped when made: `vike_bridge_core::rest::modify_answer_time`'s rule
                    timestamp: now_ms(),
                    denial: None,
                    error,
                }));
            }
            // A re-query, a teaching, an answer and a stop carry no order: nothing to owe.
            ExecutionClientDispatchCommand::Confirm(_)
            | ExecutionClientDispatchCommand::Adopt { .. }
            | ExecutionClientDispatchCommand::WireIds { .. }
            | ExecutionClientDispatchCommand::Resolve { .. }
            | ExecutionClientDispatchCommand::Stop => {}
        }
    }

    /// Append an event to the ring and wake the attached lease. The `seq` is stamped here, under the
    /// ring's lock, before any eviction.
    ///
    /// **THE choke point of every order fact of this account**: the bridge's pumps (through the forwarder),
    /// the loop's answers, the history replay, a lookup's answer and the daemon's own synthesized rejects all
    /// pass here and nowhere else, before the ring, the wire, the tradehub's journal and `recent`. A repeat
    /// of a fact the ring already carries (`OnceMemory`: an order's accept and terminal, an execution) is dropped
    /// HERE and takes no `seq`; the returned `seq` is then the newest one, unchanged. The bookkeeping that needs
    /// the first report of an event still gets it: the forwarder's `learning.note` runs BEFORE this door and sees
    /// every report, and `resting.finished` runs here on every ADMITTED event (a dropped repeat of a fill adds
    /// nothing to it: its own ledger counts each exec id once).
    ///
    /// The event names its order by its key in the daemon's session table (`AccountSessions::order_sessions`), and
    /// every store behind this door goes by it (`None`: an event that names no order, or the empty id).
    pub(crate) fn emit_event(&self, event: Event) -> u64 {
        let key = event_key(&event);
        let ts = now_ms();
        // The symbol of an order the venue refused, for the grid detector's instant re-read (decision 0337).
        let mut rejected_on: Option<String> = None;
        let (seq, lease) = {
            let mut inner = lock(&self.inner);
            // An attached lease whose unread events the ring has already evicted will be told to reconcile; what fell
            // out is recovered by the venue's own redelivery, so the memory forgets BEFORE it judges this event, not
            // when the writer next pulls (the restatement may come first), and the bridge's replay is asked to restate
            // (`Inner::forget_unread`). O(1): the lease's control lock nests under `inner`, in the documented order.
            let floor = inner.ring.floor();
            if inner.lease.as_ref().is_some_and(|l| l.next_sequence() < floor) {
                inner.forget_unread();
            }
            if inner.once.admit(&event, key) {
                if let (Event::OrderRejected(_), Some(key)) = (&event, key) {
                    rejected_on = inner.resting.symbol_of(key).map(str::to_string);
                }
                inner.resting.finished(&event, key, &self.shared.order_sessions);
                (inner.ring.push(ts, event), inner.lease.clone())
            } else {
                let newest = inner.ring.last_sequence();
                drop(inner);
                // Logged with the lock released: formatting the event is the logger's work, never the ring's.
                tracing::debug!(
                    venue = %self.account.venue,
                    "TRADE-LINK: a repeat of an order fact the ring already carries was dropped: {event:?}"
                );
                return newest;
            }
        };
        if let Some(lease) = lease {
            lease.wake_events();
        }
        // shortcut: every refused order of a watched symbol asks a re-read (at most once a minute per symbol, none while
        // it is superseded), not only a refusal the venue worded as a wrong grid; read the venue's code once each bridge
        // classifies its grid refusals.
        if let Some(symbol) = rejected_on
            && let Some(grids) = self.shared.lane.grid_cells()
        {
            grids.rejected(self.account.venue, &symbol);
        }
        seq
    }

    /// The dispatch thread admitted a Submit for order `key`: it is a NEW order from here on, so the first-wins memory
    /// forgets any earlier life of its order client id (the Submit dedup set is per adapter, `OnceMemory::forget`).
    pub(crate) fn forget_order_facts(&self, key: OrderIdKey) {
        lock(&self.inner).once.forget(key);
    }

    /// The daemon's session table, the one the lease's keys are read into and the dispatch thread hands the bridge.
    pub(crate) fn order_sessions(&self) -> &Arc<OrderSessions> {
        &self.shared.order_sessions
    }

    /// The repeats the first-wins memory has dropped since the session was built.
    pub(crate) fn repeats(&self) -> OnceMemoryRepeats {
        lock(&self.inner).once.repeats()
    }

    /// The ring entry at `seq`, for a lease's writer.
    pub(crate) fn pull(&self, seq: u64) -> EventRingPull {
        let inner = lock(&self.inner);
        if seq > inner.ring.last_sequence() {
            return EventRingPull::Nothing;
        }
        match inner.ring.get(seq) {
            Some(entry) => EventRingPull::Event {
                entry: entry.clone(),
                account: inner.route_key,
                gateway_epoch: inner.ring.gateway_epoch(),
            },
            None => EventRingPull::Gap { floor: inner.ring.floor() },
        }
    }

    /// Ask the attached client for a reconcile pass now (the bridge's `reconcile_trigger`). With no client
    /// attached the request waits for the next one.
    pub(crate) fn reconcile_now(&self, reason: &str) {
        let lease = {
            let mut inner = lock(&self.inner);
            // A lease whose connection is already going away reads nothing more: the request waits for the
            // next one instead of being sent into it and lost.
            match inner.lease.clone().filter(|l| !l.is_ended()) {
                Some(l) => Some(l),
                None => {
                    inner.pending_reconcile = Some(reason.to_string());
                    None
                }
            }
        };
        if let Some(lease) = lease {
            lease.send(TradeDown::ReconcileNow { reason: reason.to_string() });
        }
    }

    pub(crate) fn reconcile_tx(&self) -> Option<Sender<ReconcileWorkerJob>> {
        lock(&self.inner).adapter.as_ref().and_then(|a| a.reconcile.as_ref().map(|r| r.tx.clone()))
    }

    /// The lane's word on this venue's price feed (R31): `Some(reason)` while it is mid-gap.
    pub(crate) fn reconcile_degraded(&self) -> Option<String> {
        self.shared.lane.reconcile_degraded(self.account.venue)
    }

    /// Charge one reconcile fetch to the venue's REST read meter (`crate::budget::reads`, class `Bulk`, on the market of
    /// the adapter's mounted symbol): `Some(words)` when the budget refused it, which only an enforcing ledger does.
    pub(crate) fn reconcile_read_refused(&self) -> Option<String> {
        let symbol =
            lock(&self.inner).adapter.as_ref().map(|a| a.start.symbol.clone()).unwrap_or_default();
        let admission = spend_read(
            &self.shared.budget,
            self.account.venue.word(),
            &symbol,
            BudgetClass::Bulk,
            1,
            Instant::now(),
        );
        (admission == BudgetAdmission::Refuse).then(|| READ_REFUSED_REASON.to_string())
    }

    pub(crate) fn reconcile_unavailable_reason(&self) -> String {
        if lock(&self.inner).adapter.is_some() {
            "the venue adapter has no reconcile handle".to_string()
        } else {
            "no venue adapter has been started for this account yet".to_string()
        }
    }

    /// `IdentityRecord`: through the reconcile worker when there is one, else with no handle.
    pub(crate) fn identity_record(&self, rid: u64, lease: &Arc<TradeLeaseHold>) {
        let (tx, bound) = {
            let inner = lock(&self.inner);
            match inner.adapter.as_ref() {
                None => (None, None),
                Some(a) => (a.reconcile.as_ref().map(|r| r.tx.clone()), Some(a.bound_tier)),
            }
        };
        let Some(bound) = bound else {
            lease.send(TradeDown::IdentityRecorded {
                rid,
                ok: false,
                note: "no venue adapter has been started for this account yet".to_string(),
            });
            return;
        };
        if let Some(tx) = tx
            && tx.send(ReconcileWorkerJob::Identity { rid, to: Arc::clone(lease) }).is_ok()
        {
            return;
        }
        let inner_tier = lock(&self.inner).tier;
        let outcome =
            self.shared.lane.record_identity(self.lane_account(), inner_tier, bound, None);
        let (ok, note) = match outcome {
            Ok(()) => (true, String::new()),
            Err(why) => (false, why),
        };
        lease.send(TradeDown::IdentityRecorded { rid, ok, note });
    }

    /// `SymbolFacts`: the lane's public venue lookup, on a short-lived thread (it may be a venue HTTP call,
    /// and neither the lease reader nor the exec thread may wait on one). Needs no started adapter.
    ///
    /// A **commit** (`probe` false: the node sent `AdmitSymbol` for the symbol) whose answer is GRANTED also
    /// tells the account's reconcile client to read the symbol from now on (`ReconcileClient::admit_symbol`);
    /// a probe, a refusal, or an account whose adapter is not started tells it nothing.
    ///
    /// A granted commit is also the one request that may ask the VENUE something
    /// ([`Self::with_symbol_leverage`]): for a venue that posts a leverage, the account's figure is made
    /// real for the admitted symbol and the reply carries the figure the venue was SEEN holding. A look
    /// never does (a Preview must change nothing at the venue), and the lookup slot is held until the
    /// reply is built, so the venue calls are bounded by the same four slots.
    ///
    /// A node that CONVERTS a quote currency (`quoted`, decision 0183) is answered through
    /// `TradeLane::symbol_facts_quoted`: a symbol quoted in another currency than the account's comes back
    /// with its rate instead of being refused; every other node is answered by `TradeLane::symbol_facts`,
    /// whose fence refuses it.
    ///
    /// A symbol the venue holds in a margin mode other than cross (`SymbolPropertiesWire::margin_mode`: an
    /// isolated-only perpetual, a spot pair) is answered only to a node that said it books one (`modes`,
    /// decision 0218); to any other it is REFUSED by name ([`mode_refusal`]), because that node would book the
    /// symbol cross.
    pub(crate) fn symbol_facts(
        self: &Arc<Self>,
        rid: u64,
        symbol: String,
        probe: bool,
        quoted: bool,
        modes: bool,
        lease: &Arc<TradeLeaseHold>,
    ) {
        let refuse = |code: SymbolPropertiesRefusalCode, why: &str| {
            let refusal =
                SymbolPropertiesRefusal { code, reason: why.to_string(), refusal_id: None };
            lease.send(TradeDown::SymbolPropertiesReply { rid, properties: Err(refusal) });
        };
        let inflight = &self.shared.facts_inflight;
        if inflight.fetch_add(1, Ordering::SeqCst) >= MAX_SYMBOL_FACTS_INFLIGHT {
            inflight.fetch_sub(1, Ordering::SeqCst);
            return refuse(SymbolPropertiesRefusalCode::Busy, PROPERTIES_BUSY);
        }
        let (account, tier) = (self.lane_account(), lock(&self.inner).tier);
        let (session, to) = (Arc::clone(self), Arc::clone(lease));
        let spawned = std::thread::Builder::new().name("gw-properties".into()).spawn(move || {
            // Released by DROP, so a lane that panics cannot leak the slot (four leaks would end every
            // later lookup with "too many running").
            let slot = SymbolPropertiesLookupSlot(Arc::clone(&session.shared));
            let facts = if quoted {
                session.shared.lane.symbol_facts_quoted(account, tier, &symbol)
            } else {
                session.shared.lane.symbol_facts(account, tier, &symbol)
            };
            // Before the reconcile cue below: a symbol this node cannot book tells the client nothing.
            let facts = facts.and_then(|facts| {
                match mode_refusal(account.venue.word(), &symbol, &facts, modes) {
                    Some(why) => Err(SymbolPropertiesRefusal {
                        code: SymbolPropertiesRefusalCode::Verdict,
                        reason: why,
                        refusal_id: None,
                    }),
                    None => Ok(facts),
                }
            });
            // Queued BEFORE the reply goes out: the worker is one FIFO and the node's next `Recon`
            // request can only follow the reply, so no pass ever runs between an answer and its
            // admission. The worker is read NOW, after the lookup (which can take seconds), not before
            // it: an adapter restarted meanwhile has a new worker, and the cue must reach that one.
            // Best effort: with no worker there is no pass left to widen.
            if !probe
                && facts.is_ok()
                && let Some(tx) = session.reconcile_tx()
            {
                let _ = tx.send(ReconcileWorkerJob::Admit { symbol: symbol.clone() });
            }
            // An admitted symbol's order facts, worked out now rather than at its first order; the grid detector watches it
            // from now on (decision 0337).
            if !probe && facts.is_ok() {
                let _ = session.order_budget(vike_marketdata::Symbol::new(&symbol));
                if let Some(grids) = session.shared.lane.grid_cells() {
                    let key = session.account.to_string();
                    grids.watch(session.account.venue, &symbol, GridWatchWhy::Told, &key, true);
                }
            }
            // AFTER the reconcile cue, so a venue that is slow to answer about leverage delays only
            // this reply, never the symbol's reading.
            let facts = match facts {
                Ok(facts) if !probe => {
                    Ok(session.with_symbol_leverage(account, tier, &symbol, facts))
                }
                other => other,
            };
            drop(slot);
            // The refusal leaves with the code its lookup gave it (decision 0301): nothing reads one back out of the
            // words, as `properties_refusal_code` once did here.
            to.send(TradeDown::SymbolPropertiesReply { rid, properties: facts });
        });
        if spawned.is_err() {
            inflight.fetch_sub(1, Ordering::SeqCst);
            refuse(SymbolPropertiesRefusalCode::NotStarted, PROPERTIES_NOT_STARTED);
        }
    }

    /// `SymbolProperties` with `forget` (decision 0205): the node's engine GAVE `symbol` BACK, so the account's reconcile
    /// client stops reading it and its place in the client's list is free. Queued on the reconcile worker, the same
    /// FIFO the admission cue rides, so a pass queued after this one no longer reads the symbol and one queued
    /// before it still does. Nothing is looked up and nothing is asked of the venue, so it needs no lookup slot and no
    /// thread: the answer is the refusal coded [`SymbolPropertiesRefusalCode::Forgotten`], the one the node reads as
    /// "forgotten".
    ///
    /// An account whose adapter is not started has no reconcile client to tell, and nothing to forget: the answer is
    /// the same (a client built at the next start is told only what the node admits afterwards).
    pub(crate) fn forget_symbol(
        self: &Arc<Self>,
        rid: u64,
        symbol: String,
        lease: &Arc<TradeLeaseHold>,
    ) {
        if let Some(grids) = self.shared.lane.grid_cells() {
            let key = self.account.to_string();
            grids.watch(self.account.venue, &symbol, GridWatchWhy::Told, &key, false);
        }
        if let Some(tx) = self.reconcile_tx() {
            let _ = tx.send(ReconcileWorkerJob::Forget { symbol });
        }
        lease.send(TradeDown::SymbolPropertiesReply {
            rid,
            properties: Err(SymbolPropertiesRefusal {
                code: SymbolPropertiesRefusalCode::Forgotten,
                reason: SYMBOL_FORGOTTEN.to_string(),
                refusal_id: None,
            }),
        });
    }

    /// `VenueRead`: an operator's READ of the account at its venue (its balance, or its open orders), on a
    /// short-lived thread (a venue HTTP call the lease reader must not wait on). It needs no started
    /// adapter, folds nothing into the ring or any book, and writes nothing at the venue.
    ///
    /// Bounded before the lane is reached ([`venue_read::VenueReadGate`]: one read in flight per venue, a gap per
    /// account and kind); a refused request is answered in words and never touches the venue. The answer is
    /// the lane's, with one screen of the daemon's own: a figure that is not a finite number would write
    /// as `null` and end the connection that decoded it, so such an answer is an error in words instead.
    pub(crate) fn venue_read(
        self: &Arc<Self>,
        rid: u64,
        kind: VenueReadKind,
        lease: &Arc<TradeLeaseHold>,
    ) {
        let (account, tier) = (self.lane_account(), lock(&self.inner).tier);
        let slot = match self.shared.venue_reads.admit(account, kind, Instant::now()) {
            Ok(slot) => slot,
            Err(why) => {
                lease.send(TradeDown::venue_read_reply(rid, Err(why.into())));
                return;
            }
        };
        let (session, to) = (Arc::clone(self), Arc::clone(lease));
        let spawned = std::thread::Builder::new().name("gw-trade-read".into()).spawn(move || {
            let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                session.shared.lane.venue_read(account, tier, kind)
            }));
            let answer = match asked {
                Ok(Ok(read)) if read.is_finite() => Ok(read),
                Ok(Ok(_)) => Err(format!(
                    "{}: the venue's answer carried a figure that is not a number",
                    account.venue
                )
                .into()),
                Ok(Err(why)) => Err(why),
                Err(_) => {
                    Err(format!("{}: the read failed inside the daemon", account.venue).into())
                }
            };
            match &answer {
                Ok(_) => tracing::info!(
                    venue = %account.venue, account = account.label.text().unwrap_or("default"),
                    "{}: an operator's {} read was answered", account.venue, kind.word()
                ),
                Err(why) => tracing::warn!(
                    venue = %account.venue, account = account.label.text().unwrap_or("default"),
                    "{}: an operator's {} read was not answered: {why}", account.venue, kind.word()
                ),
            }
            // The slot goes back BEFORE the reply is written, so a client that asks the venue's other read
            // the moment it hears this one is not told the venue is busy.
            drop(slot);
            to.send(TradeDown::venue_read_reply(rid, answer));
        });
        if spawned.is_err() {
            lease.send(TradeDown::venue_read_reply(
                rid,
                Err("the daemon could not start a thread for this read".into()),
            ));
        }
    }

    /// `facts` with the leverage the venue confirmed for `symbol`, when the lane has one
    /// ([`TradeLane::symbol_leverage`]): asked of the lane with the RUNNING adapter's own start (its
    /// `account_leverage` is the figure the node asked). No adapter, or a dead one, asks nothing. A
    /// refusal or failure leaves `facts` as the lookup made them and says why in the daemon's log, so the
    /// node leaves the symbol at the engine's rate: never a half-applied or clamped figure.
    fn with_symbol_leverage(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
        mut facts: SymbolPropertiesWire,
    ) -> SymbolPropertiesWire {
        let start = lock(&self.inner)
            .adapter
            .as_ref()
            .filter(|a| !a.dead.load(Ordering::SeqCst))
            .map(|a| a.start.clone());
        let Some(start) = start else { return facts };
        match self.shared.lane.symbol_leverage(account, tier, &start, symbol) {
            None => {}
            Some(Ok(figure)) => {
                tracing::info!(
                    venue = %account.venue, account = account.label.text().unwrap_or("default"),
                    %symbol,
                    "{}: {symbol} is held at {figure}x on the venue (read back): the node may margin \
                     it at that figure",
                    account.venue
                );
                facts.leverage = Some(figure);
            }
            Some(Err(why)) => tracing::warn!(
                venue = %account.venue, account = account.label.text().unwrap_or("default"),
                %symbol,
                "{}: the account's leverage ({}x) is NOT confirmed for {symbol}: {why}. The symbol is \
                 admitted as before and the engine keeps its own rate for it",
                account.venue,
                start.account_leverage.unwrap_or_default()
            ),
        }
        facts
    }

    /// The daemon's account of this session.
    pub(crate) fn status(&self) -> TradeStatusReport {
        // the table's own lock, read before the session's so the two are never held together
        let foreign_ids = u64::try_from(self.shared.order_sessions.foreign_ids()).ok();
        let inner = lock(&self.inner);
        TradeStatusReport {
            adapter_up: inner.link.is_up()
                && inner.adapter.as_ref().is_some_and(|a| !a.dead.load(Ordering::SeqCst)),
            last_sequence: inner.ring.last_sequence(),
            ring_floor: inner.ring.floor(),
            commands_received: inner.commands,
            // Read under the session lock, which the reader takes for a plain value (it never calls back here).
            venue_link: inner
                .adapter
                .as_ref()
                .and_then(|a| a.link_report.as_ref())
                .and_then(|read| read()),
            foreign_ids,
        }
    }
}
