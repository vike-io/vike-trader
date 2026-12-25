//! A session's venue adapter: its start, stop, reconnect and retirement.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_gatewayhub_client::proto::{AdapterReply, AdapterStart, TradeDown};
use vike_gatewayhub_client::refusals::RefusalGatewayhubTrade;
use vike_model::{AccountCurrency, AccountTier, ArmingBlock};
use vike_utility::mutex::lock;

use super::relays::{spawn_forwarder, spawn_trigger};
use super::{
    AccountSession, AccountSessionsShared, Adapter, Inner, JOIN_WAIT, RESTART_ASKED_BY_THE_LEASE,
    join_bounded, link, mint_epoch, same_start,
};
use crate::trade::adapters::grid_watch::GridWatchWhy;
use crate::trade::dedup::DedupSet;
use crate::trade::dispatch::{
    self, ExecutionClientDispatchCommand, ExecutionClientDispatchContext,
};
use crate::trade::lane::account_currency_wire;
use crate::trade::lease::TradeLeaseHold;
use crate::trade::recon::{self, ReconcileWorkerContext, ReconcileWorkerJob};
use crate::trade::ring::EventRing;

impl AccountSession {
    // ---- the adapter -------------------------------------------------------------------------------

    /// Start (or, for the same request, confirm) the account's venue adapter. Runs on the lease's reader
    /// thread and may take as long as a venue login takes; the writer keeps the heartbeat going.
    pub(crate) fn start_adapter(self: &Arc<Self>, start: AdapterStart) -> AdapterReply {
        // One instrument, one spelling (the C-D4 follow-up): a mount or a leg the control door writes another way
        // is not started, in the grammar's words, rather than signed under a second name.
        // Asked through the order facts, so the mount's and the legs' are worked out before their first order.
        let respelled = {
            let mut facts = lock(&self.order_symbols);
            std::iter::once(&start.symbol)
                .chain(&start.declared_legs)
                .find_map(|symbol| facts.respelled(vike_marketdata::Symbol::new(symbol)))
        };
        if let Some(why) = respelled {
            return AdapterReply::NotRunning {
                block_word: ArmingBlock::AdapterFailed.into(),
                refusal_text: RefusalGatewayhubTrade::SymbolRespelled { why }.rendered(),
            };
        }
        // Before the adapter lock: a supervised session that is down is being brought back by the
        // daemon itself, and the supervisor holds that lock while it does.
        if let Some(refusal) = self.link_refuses_start() {
            return refusal;
        }
        let _adapter = lock(&self.adapter_lock);
        self.start_adapter_locked(start, false)
    }

    /// [`Self::start_adapter`] with `adapter_lock` held by the caller. `restore` = the supervisor's own
    /// restart of a lost adapter (`link` module): it asks the lane for no link to watch (it IS the watch) and
    /// leaves the link state and the parked start alone, because the restore marks the session up itself,
    /// after it has changed the epoch. A restore is called WITHOUT `adapter_lock`: it takes it itself, after
    /// the venue's login, to install the adapter (a login can take long and the daemon's stop must not wait
    /// for it).
    pub(super) fn start_adapter_locked(
        self: &Arc<Self>,
        start: AdapterStart,
        restore: bool,
    ) -> AdapterReply {
        let sh = Arc::clone(&self.shared);
        let tier = lock(&self.inner).tier;
        let running_reply = {
            let inner = lock(&self.inner);
            inner
                .adapter
                .as_ref()
                .filter(|running| {
                    !running.dead.load(Ordering::SeqCst) && same_start(&running.start, &start)
                })
                .map(|running| running.reply.clone())
        };
        if let Some(mut reply) = running_reply {
            tracing::info!(
                venue = %self.account.venue,
                "TRADE-OPEN: the adapter outlived the link; the same start is answered from the running one"
            );
            // The venue's word on the account's leverage is asked afresh (decision 0181), with no lock
            // held: the row may have been set after this adapter came up, and a cached answer would
            // read "no confirmation" and refuse a figure the venue would confirm.
            if let AdapterReply::Running {
                leverage_cap,
                account_currency: account_ccy,
                account_currency_assumed: account_currency_assumed_value,
                native_time_release,
                ..
            } = &mut reply
                && !restore
            {
                *leverage_cap = sh.lane.leverage_cap(self.lane_account(), tier, &start);
                // A restore stored `false` (it asked nothing); the answer is the lane's, no venue call, so ask again.
                *native_time_release =
                    sh.lane.native_time_release(self.lane_account(), tier, &start);
                // ... and so is the account's currency, when the first ask missed: kept for the adapter's life,
                // a miss would leave the node refusing every symbol quoted in another currency until restart.
                // A RESTORE asks the venue for no currency (its reply goes to nobody), so the reply it stored
                // states none, and replaying that to a node that asked for the currency would leave its ledger
                // unanchored after any nightly re-login: the same throttled ask answers both. A venue whose
                // statement is paid for out of a budget (`currency_read_is_budgeted`: ibkr's data lane, ig's
                // allowance) is asked only by a start that asks for it (`read_account_currency`).
                if (account_ccy.is_none() || *account_currency_assumed_value)
                    && (start.read_account_currency
                        || !sh.lane.currency_read_is_budgeted(self.lane_account(), tier))
                    && let Some(told) = self.retry_account_currency(&sh, tier, &start)
                {
                    let (currency, assumed) = account_currency_wire(Some(&told));
                    *account_ccy = currency;
                    *account_currency_assumed_value = assumed;
                }
            }
            return reply;
        }
        let stale = lock(&self.inner).adapter.as_ref().map(|a| a.dead.load(Ordering::SeqCst));
        if let Some(dead) = stale {
            if dead {
                tracing::warn!(
                    venue = %self.account.venue,
                    "TRADE-OPEN: the adapter died (its bridge panicked); it is torn down and a fresh one is started"
                );
            } else {
                tracing::warn!(
                    venue = %self.account.venue,
                    "TRADE-OPEN: a different adapter start arrived for a running adapter; the old one is torn down first"
                );
            }
            self.stop_adapter_locked();
            if !restore {
                // The supervisor watched THAT adapter. If the start that replaces it is refused, no adapter
                // is left for it to restore (and a supervised session is exempt from the orphan reaper), so
                // it ends here; a start that comes up supervises afresh.
                self.stop_supervisor();
            }
        }
        let account = self.lane_account();
        let (tx, mut rx) = vike_execution::event_channel(sh.config.event_channel);
        let events = tx.routed(start.route_key);
        drop(tx);
        let lost_unread = Arc::clone(&events.lost_unread);
        let reported = Arc::new(Mutex::new(None));
        let learning = Arc::new(link::BridgeLearning::default());
        let forwarder = match spawn_forwarder(
            move || rx.blocking_recv(),
            Arc::clone(self),
            Arc::clone(&reported),
            Arc::clone(&learning),
        ) {
            Ok(h) => h,
            Err(e) => {
                return self.start_failed(format!("could not start the event forwarder: {e}"));
            }
        };
        let (trigger_tx, trigger) = if start.takes_trigger {
            let (ttx, trx) = mpsc::channel::<()>();
            match spawn_trigger(trx, Arc::clone(self)) {
                Ok(h) => (Some(ttx), Some(h)),
                Err(e) => {
                    return self.start_failed(format!("could not start the trigger relay: {e}"));
                }
            }
        } else {
            (None, None)
        };
        let started = match sh.lane.start_adapter(account, tier, &start, events, trigger_tx) {
            Ok(started) => started,
            Err(refusal) => {
                // The one line of a refused start (log once, where the decision is made): the lane only returns why.
                tracing::warn!(
                    venue = %self.account.venue,
                    block = %refusal.block.word(),
                    refusal = %refusal.refusal_text,
                    "TRADE-OPEN: the adapter did not start"
                );
                // The forwarder and the trigger relay end by themselves once the lane dropped their
                // senders; nothing here owns them any more.
                // A venue session that does not answer yet, or one the venue's calendar closes (an FX venue's while the
                // FX week is closed), on a venue whose link the daemon supervises, PARKS the start until it does: the
                // supervisor starts it, on its backoff (`link` module, "Parked"; IBKR's gateway not logged in yet).
                if !restore
                    && matches!(
                        refusal.block,
                        ArmingBlock::VenueUnreachable | ArmingBlock::FxMarketClosed
                    )
                    && let Some(watch) = sh.lane.link_watch(account, tier, &start)
                {
                    return self.park(tier, start, watch, refusal.block, &refusal.refusal_text);
                }
                return AdapterReply::NotRunning {
                    block_word: refusal.block.into(),
                    refusal_text: refusal.refusal_text,
                };
            }
        };
        let mut client = started.client;
        // A restore ran the venue's login (slow, and blocking) WITHOUT the adapter lock, so the daemon's stop
        // (`retire_locked` takes it) never waits for a login. It takes the lock now to install, and a session
        // retired meanwhile has nobody to tear this adapter down: it does it itself.
        let _late = restore.then(|| lock(&self.adapter_lock));
        if restore && (self.retired.load(Ordering::SeqCst) || self.hub_stopping()) {
            client.begin_detach();
            client.detach();
            return AdapterReply::NotRunning {
                block_word: ArmingBlock::AdapterFailed.into(),
                refusal_text: format!(
                    "gatewayhub: the {} session was retired while its venue session was being rebuilt",
                    self.account.venue
                ),
            };
        }
        if started.bound_tier != tier {
            // The lane's own interlock holds the bound tier equal to the account's; this is the second
            // look. A client bound at another tier never serves an order.
            client.begin_detach();
            client.detach();
            let text = format!(
                "gatewayhub: the {} client bound tier {:?} and the account runs at {tier:?}; refused (tier interlock)",
                self.account.venue, started.bound_tier
            );
            tracing::error!("TRADE-OPEN: {text}");
            return AdapterReply::NotRunning {
                block_word: ArmingBlock::AdapterFailed.into(),
                refusal_text: text,
            };
        }
        // The HANDOVER (finding 1 of the third IBKR review): the new client is taught, BEFORE its bridge may
        // replay the day's executions, the symbol of every order the ledger holds. A rebuilt bridge is blind to
        // them and stamps a replayed fill with the instrument IB echoes (`AAPL.IBEOS.USD`, `EUR.IDEALPRO.USD`),
        // which never equals the symbol the engine mounted; the engine drops such a fill in silence and the loss
        // is permanent (IB replays only today's executions, and the bridge's `emitted` map blocks a second
        // delivery). The call is made even when there is nothing to teach: a bridge that holds its replay for its
        // host (the IBKR socket bridge) lets it go on this first teaching. Teaches only what THIS daemon sent; the
        // orders only the tradehub knew arrive with its own `adopt_restored`, later, and the bridge drops the
        // replay of an order it was not taught (the reconcile reports the fill).
        // Only for a SUPERVISED venue (the one whose bridge is rebuilt after a loss) or when there is something to
        // teach: every other venue's client is left exactly as it was (a refactor changes no working behaviour).
        let watch = (!restore).then(|| sh.lane.link_watch(account, tier, &start)).flatten();
        let link_report = sh.lane.venue_link(account, tier, &start);
        let taught = lock(&self.inner).resting.symbols(&sh.order_sessions);
        if restore || watch.is_some() || !taught.is_empty() {
            client.adopt_restored(&taught, &sh.order_sessions);
        }
        let has_reconcile = started.reconcile.is_some();
        // The venue's word on the account's stated leverage (decision 0181): a restore's reply goes to
        // nobody, so it asks the venue nothing; a lane with nothing to confirm answers `None`.
        let leverage_cap = if restore { None } else { sh.lane.leverage_cap(account, tier, &start) };
        // The currency the venue says the account's money is in (decision 0183, item 1): the node anchors
        // the engine's ledger to it. A restore's reply goes to nobody, so it asks the venue nothing.
        let told =
            if restore { None } else { sh.lane.account_currency_stated(account, tier, &start) };
        let (account_ccy, account_currency_assumed_value) = account_currency_wire(told.as_ref());
        // Whether the venue holds a time-only release itself (decision 0267's 2.6); a restore's reply goes to nobody.
        let native_time_release =
            if restore { false } else { sh.lane.native_time_release(account, tier, &start) };
        // The length of the broker code the bridge's start just stamped into its ids (decision 0270), asked of the
        // same generation, so a reply replayed to a later link still states the code this adapter runs with.
        let broker_code_len = sh.lane.broker_code_len(account, tier, &start);
        let reply = AdapterReply::Running {
            bound_tier: started.bound_tier,
            grid: started.grid,
            contract_value: started.contract_value,
            margin_mode: started.margin_mode,
            leg_grids: started.leg_grids,
            reconcile: has_reconcile,
            leverage_cap,
            account_currency: account_ccy,
            account_currency_assumed: account_currency_assumed_value,
            native_time_release,
            broker_code_len,
        };
        let (command_tx, command_rx) =
            mpsc::sync_channel::<ExecutionClientDispatchCommand>(sh.config.command_queue.max(1));
        let dead = Arc::new(AtomicBool::new(false));
        // The grid detector watches what this adapter trades (decision 0337), and its dispatch asks it before an order.
        let grids = sh.lane.grid_cells();
        if let Some(grids) = &grids {
            let key = self.account.to_string();
            for symbol in std::iter::once(&start.symbol).chain(&start.declared_legs) {
                grids.watch(self.account.venue, symbol, GridWatchWhy::Mounted, &key, true);
            }
        }
        let ctx = ExecutionClientDispatchContext {
            client,
            session: Arc::clone(self),
            venue: self.account.venue.word().to_string(),
            symbol: vike_marketdata::Symbol::new(&start.symbol),
            budget: Arc::clone(&sh.budget),
            halt_path: sh.config.halt_path.clone(),
            halt_admit: start.halt_admit,
            resolves_by_order_client_id: sh.lane.resolves_by_order_client_id(self.account.venue),
            dedup: DedupSet::new(sh.config.dedup_order_client_ids),
            dead: Arc::clone(&dead),
            grids: grids.clone(),
        };
        let exec = match std::thread::Builder::new()
            .name("gw-trade-exec".into())
            .spawn(move || dispatch::run(command_rx, ctx))
        {
            Ok(h) => h,
            Err(e) => {
                return self.start_failed(format!("could not start the dispatch thread: {e}"));
            }
        };
        let worker = started.reconcile.map(|client| {
            recon::spawn(ReconcileWorkerContext {
                client: Arc::new(Mutex::new(client)),
                lane: Arc::clone(&sh.lane),
                account,
                tier,
                bound_tier: started.bound_tier,
                progress: sh.config.reconcile_progress,
                page_bytes: sh.config.reconcile_page_bytes,
                order_sessions: Arc::clone(&sh.order_sessions),
            })
        });
        let recon = match worker {
            None => None,
            Some(Ok(w)) => Some(w),
            Some(Err(e)) => {
                tracing::error!(
                    "TRADE-OPEN: could not start the reconcile worker: {e}; reconcile answers NOT READY"
                );
                None
            }
        };
        // The row whose keys this adapter signs with, for a client that named none (`account` already addresses a
        // renamed account by its row's label, so this is the same row). Asked before any lock: no lane call under one.
        if let Some(id) = sh.lane.row_of(account, tier) {
            lock(&self.row).id = Some(id);
        }
        let blind = {
            let mut inner = lock(&self.inner);
            inner.route_key = start.route_key;
            if !restore {
                inner.link = link::VenueLinkSupervisorState::Up;
                inner.parked = None;
            }
            inner.adapter = Some(Adapter {
                start,
                reply: reply.clone(),
                // A restore asked the venue nothing, so a later start is due to ask at once.
                account_currency_asked: (!restore).then(Instant::now),
                bound_tier: tier,
                command_tx,
                reconcile: recon,
                exec: Some(exec),
                dead,
                reported,
                learning: Arc::clone(&learning),
                link_report,
                lost_unread,
                forwarder: Some(forwarder),
                trigger,
            });
            // `learning` is read UNDER the inner lock: a bridge that already announced itself learned
            // while this start was still installing is judged now; one that announces afterwards finds
            // the adapter installed and is judged then (`bridge_learned`).
            link::hold_if_blind(
                &mut inner,
                self.account.venue,
                restore,
                &learning,
                &self.shared.order_sessions,
            )
        };
        if let Some(words) = blind {
            tracing::error!(venue = %self.account.venue, "TRADE-LINK: HELD: {words}");
        }
        tracing::info!(venue = %self.account.venue, recon = has_reconcile, "TRADE-OPEN: the venue adapter is up");
        if let Some(watch) = watch {
            self.supervise(tier, watch);
        }
        // A supervised venue's bridge announces when it has learned the venue; one that never does (its learning
        // failed after its attempts, or is stuck) is surfaced by a held session, not by a journal line alone.
        if lock(&self.inner).supervised.is_some() {
            self.watch_learning(learning);
        }
        reply
    }

    /// **Ask the venue the account's currency AGAIN** for the running adapter whose reply carries none (the first
    /// ask missed, or a restore asked nothing): `Some` when it answers, remembered in the adapter's own reply so
    /// the next start is answered from it; `None` when it is not due or the venue still states none (the reply
    /// stays as it was). Bounded: not sooner than `TradeConfig::account_currency_retry_after` after the last
    /// ask, which is marked BEFORE the venue is asked so a slow or failing ask is not repeated by the next
    /// start; and single-flight, because the caller holds the session's adapter lock for the whole start.
    fn retry_account_currency(
        &self,
        sh: &AccountSessionsShared,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<AccountCurrency> {
        let after = sh.config.account_currency_retry_after;
        {
            let mut inner = lock(&self.inner);
            let adapter = inner.adapter.as_mut()?;
            if adapter.account_currency_asked.is_some_and(|asked| asked.elapsed() < after) {
                return None;
            }
            adapter.account_currency_asked = Some(Instant::now());
        }
        // The STATED form: a venue that fills one in under a ruling (fxcm's assumed USD) says so, and the flag is
        // kept beside the currency in the stored reply.
        let told = sh.lane.account_currency_stated(self.lane_account(), tier, start)?;
        let (currency, assumed) = account_currency_wire(Some(&told));
        let currency = currency?;
        if let Some(adapter) = lock(&self.inner).adapter.as_mut()
            && let AdapterReply::Running {
                account_currency: account_ccy,
                account_currency_assumed: account_currency_assumed_value,
                ..
            } = &mut adapter.reply
        {
            // An ASSUMED reply being asked again (the owner's USD default) that is assumed again learned nothing.
            if assumed && *account_currency_assumed_value && *account_ccy == Some(currency) {
                return None;
            }
            *account_ccy = Some(currency);
            *account_currency_assumed_value = assumed;
        }
        tracing::info!(
            venue = %self.account.venue,
            "TRADE-OPEN: the account's currency ({currency}) was read on a later start; the node anchors to it"
        );
        Some(told)
    }

    fn start_failed(&self, why: String) -> AdapterReply {
        tracing::error!("TRADE-OPEN: {why}");
        AdapterReply::NotRunning {
            block_word: ArmingBlock::AdapterFailed.into(),
            refusal_text: format!("gatewayhub: {why}"),
        }
    }

    /// Tear the adapter down: every command queued runs first, then `begin_detach` and `detach`, then the
    /// threads are joined. Caller holds `adapter_lock`.
    pub(super) fn stop_adapter_locked(&self) {
        let Some(mut adapter) = lock(&self.inner).adapter.take() else { return };
        if let Some(grids) = self.shared.lane.grid_cells() {
            let key = self.account.to_string();
            for symbol in std::iter::once(&adapter.start.symbol).chain(&adapter.start.declared_legs)
            {
                grids.watch(self.account.venue, symbol, GridWatchWhy::Mounted, &key, false);
            }
        }
        // Queued behind everything already queued. A full queue is waited on for a bounded time; past it
        // the sender is dropped, which closes the channel and ends the loop after the queue drains.
        let deadline = Instant::now() + JOIN_WAIT;
        let mut stop = ExecutionClientDispatchCommand::Stop;
        loop {
            match adapter.command_tx.try_send(stop) {
                Ok(()) | Err(TrySendError::Disconnected(_)) => break,
                Err(TrySendError::Full(back)) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    stop = back;
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
        if let Some(worker) = adapter.reconcile.take() {
            let _ = worker.tx.send(ReconcileWorkerJob::Stop);
            join_bounded(worker.handle, JOIN_WAIT, "gw-trade-recon");
        }
        if let Some(exec) = adapter.exec.take() {
            join_bounded(exec, JOIN_WAIT, "gw-trade-exec");
        }
        // The pumps are gone with the client: the lane's senders dropped, the channels closed.
        if let Some(h) = adapter.forwarder.take() {
            join_bounded(h, Duration::from_secs(2), "gw-trade-events");
        }
        if let Some(h) = adapter.trigger.take() {
            join_bounded(h, Duration::from_secs(2), "gw-trade-trigger");
        }
    }

    /// Retire the session if `cond` holds and no lease is attached. `true` = retired.
    pub(super) fn retire_if(&self, why: &str, cond: impl FnOnce(&Inner) -> bool) -> bool {
        let _open = lock(&self.open_lock);
        {
            let inner = lock(&self.inner);
            if inner.lease.is_some() || !cond(&inner) {
                return false;
            }
        }
        self.retire_locked(why);
        true
    }

    /// Retire the session unless a lease is attached, or a start is PARKED in it (`link` module, "Parked": its client
    /// detaches after every refused start, and the orphan timeout is what ends a parked session nobody asks for).
    pub(crate) fn retire_if_idle(&self, why: &str) -> bool {
        self.retire_if(why, |i| !matches!(i.link, link::VenueLinkSupervisorState::Parked { .. }))
    }

    /// Whether this session signs with account row `account`'s credentials: the row it recorded (`TradeOpen.row`, or
    /// the start's `TradeLane::row_of`), or the lane says its account signs with that row now (the row itself under its
    /// label, or an account that inherits its keys: a derived lane twin, `TradeLane::signs_with_row`).
    pub(super) fn is_row(&self, row: i64) -> bool {
        self.recorded_row() == Some(row) || self.shared.lane.signs_with_row(self.account, row)
    }

    /// **Reconnect this session on the credentials the store holds NOW** (decision 0287): what a gatewayhub restart
    /// does, for this one account and no other. Under the open lock (no lease attaches meanwhile) and the adapter lock
    /// (no start runs meanwhile): the link supervisor stops, the adapter is torn down (every command already queued
    /// runs first, and nothing is cancelled at the venue: owner ruling D6), the lane forgets the key set it started
    /// with, what the ring holds is written to the attached lease and the lease is ended (`Bye(ServerStopping)`: its
    /// client discloses the drop and redials), and the ring becomes a NEW EPOCH. So the client's reconnect is a restart
    /// to it: it re-teaches the orders it holds, sends its `AdapterStart` again (read on the store's credentials
    /// afresh, `RefreshedTrade`) and reconciles at once. `false` = nothing to reconnect: no adapter and no lease (the
    /// next start reads the store anyway), or the session is retired or the daemon stopping. `why` leads the
    /// `TRADE-LINK:` line ([`RESTART_FOR_NEW_CREDENTIALS`], [`RESTART_ASKED_BY_THE_LEASE`]).
    pub(crate) fn reconnect_on_new_credentials(&self, why: &str) -> bool {
        let _open = lock(&self.open_lock);
        let _adapter = lock(&self.adapter_lock);
        if self.retired.load(Ordering::SeqCst) || self.hub_stopping() {
            return false;
        }
        let (tier, in_use) = {
            let inner = lock(&self.inner);
            (inner.tier, inner.adapter.is_some() || inner.lease.is_some())
        };
        if !in_use {
            return false;
        }
        self.stop_supervisor();
        self.stop_adapter_locked();
        self.shared.lane.credentials_changed(self.lane_account(), tier);
        self.end_lease();
        {
            let mut inner = lock(&self.inner);
            inner.ring = EventRing::new(mint_epoch(), self.shared.config.ring_events);
            inner.once.clear();
            inner.watermarks.clear();
            // A supervisor that was bringing the link back is stopped: the client's start is the restore now.
            inner.link = link::VenueLinkSupervisorState::Up;
            inner.parked = None;
            inner.carry = false;
        }
        tracing::warn!(
            venue = %self.account.venue,
            "TRADE-LINK: {why}: its adapter is torn down (no order cancelled), its lease ended and a new epoch \
             begun; its client starts it again on the credentials the store holds now"
        );
        true
    }

    /// **The lease's holder asked for THIS session to be restarted** (`TradeUp::Reconnect`, decision 0314: the
    /// operator's `trade account restart` of a running account). Answered FIRST, then
    /// [`Self::reconnect_on_new_credentials`] for this one session, on a thread of its own: the restart ends `lease`
    /// and waits for its reader to finish, and the reader is the thread that handed this frame in. A session that is
    /// retired or a daemon that is stopping is answered in words and nothing is done; a thread that cannot start is
    /// answered in words too.
    pub(crate) fn reconnect_asked(self: &Arc<Self>, rid: u64, lease: &Arc<TradeLeaseHold>) {
        if self.retired.load(Ordering::SeqCst) || self.hub_stopping() {
            lease.send(TradeDown::ReconnectReply {
                rid,
                // not-a-refusal: the daemon's own stop, a state no operator can mend from this verb
                answer: Err("gatewayhub: the daemon is stopping; nothing was restarted".to_string()),
            });
            return;
        }
        let (session, to) = (Arc::clone(self), Arc::clone(lease));
        let spawned = std::thread::Builder::new().name("gw-sess-restart".into()).spawn(move || {
            // The answer goes out BEFORE the `Bye`: a lease writes its control frames ahead of the closing one.
            to.send(TradeDown::ReconnectReply { rid, answer: Ok(()) });
            if !session.reconnect_on_new_credentials(RESTART_ASKED_BY_THE_LEASE) {
                tracing::warn!(
                    venue = %session.account.venue,
                    "TRADE-LINK: a session restart was asked and found nothing to restart (the session \
                     retired or the daemon stopped meanwhile)"
                );
            }
        });
        if spawned.is_err() {
            lease.send(TradeDown::ReconnectReply {
                rid,
                // not-a-refusal: the process could not start a thread, an internal fault no person's input causes
                answer: Err(
                    "gatewayhub: a thread for the restart could not start; nothing was restarted"
                        .to_string(),
                ),
            });
        }
    }

    /// Retire the session whatever holds it (the daemon is stopping).
    pub(super) fn retire_force(&self, why: &str) {
        let _open = lock(&self.open_lock);
        self.retire_locked(why);
    }

    fn retire_locked(&self, why: &str) {
        if self.retired.swap(true, Ordering::SeqCst) {
            return;
        }
        self.stop_supervisor();
        {
            let _adapter = lock(&self.adapter_lock);
            self.stop_adapter_locked();
        }
        {
            let mut inner = lock(&self.inner);
            inner.live_lock = None;
            if let Some(lease) = inner.lease.take() {
                self.shared.leases.fetch_sub(1, Ordering::SeqCst);
                drop(inner);
                lease.bye(vike_gatewayhub_client::proto::TradeBye::ServerStopping);
            }
        }
        let mut table = lock(&self.shared.sessions);
        if table.get(&self.account).is_some_and(|s| std::ptr::eq(Arc::as_ptr(s), self)) {
            table.remove(&self.account);
        }
        drop(table);
        let repeats = self.repeats();
        tracing::info!(
            venue = %self.account.venue,
            repeats_accepted = repeats.accepted,
            repeats_terminal = repeats.terminal,
            repeats_fill = repeats.fill,
            "TRADE-LINK: session retired: {why}"
        );
    }
}
