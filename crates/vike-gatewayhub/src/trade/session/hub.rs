//! The hub's verbs: `AccountSessions`' open, status, preflight, credential and stop paths.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use vike_gatewayhub_client::proto::{
    ArmingTableWire, PreflightAnswer, PreflightStep, TradeStatusReport,
};
use vike_gatewayhub_client::refusals::RefusalGatewayhubTrade;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::orders::client_id::OrderSessions;
use vike_model::{AccountTier, ArmingBlock, Venue};
use vike_utility::mutex::lock;

use super::{
    AccountSession, AccountSessions, AccountSessionsShared, Attach, JOIN_WAIT,
    RESTART_FOR_NEW_CREDENTIALS, RowNow, TradeLeaseOpenAcceptance, TradeLeaseOpenRefusal,
    TradeLeaseOpenRequest, join_bounded, link, positional_error, reaper, refused, row_now, subject,
    words_of,
};
use crate::budget::ledger::Budget;
use crate::trade::TradeConfig;
use crate::trade::lane::TradeLane;
use crate::trade::lease;
use crate::trade::once::OnceMemoryRepeats;
use crate::trade::state_dir::StateDir;

impl AccountSessions {
    /// The lane's grid detector table (`TradeLane::grid_cells`), which the `grid_changes` class serves.
    #[must_use]
    pub fn grid_cells(&self) -> Option<Arc<crate::trade::adapters::grid_cells::GridCells>> {
        self.shared.lane.grid_cells()
    }

    /// A hub over `lane`. Starts the reaper thread (`gw-trade-reaper`).
    pub fn new(lane: Arc<dyn TradeLane>, config: TradeConfig, budget: Arc<Budget>) -> Arc<Self> {
        let state = config.state_dir.clone().map(StateDir::new);
        let shared = Arc::new(AccountSessionsShared {
            config,
            budget,
            state,
            token: OnceLock::new(),
            next_lease: AtomicU64::new(1),
            leases: AtomicUsize::new(0),
            facts_inflight: AtomicUsize::new(0),
            venue_reads: Arc::default(),
            stopping: AtomicBool::new(false),
            learn_budget_ms: AtomicU64::new(
                u64::try_from(link::LEARN_BUDGET.as_millis()).unwrap_or(u64::MAX),
            ),
            sessions: Mutex::new(HashMap::new()),
            // the lane's, the one its bridges are handed (`AdapterInputs::order_sessions`)
            order_sessions: lane.order_sessions(),
            lane,
        });
        let hub = Arc::new(Self { shared: Arc::clone(&shared), reaper: Mutex::new(None) });
        let (stop, stopped) = mpsc::channel::<()>();
        let spawned = std::thread::Builder::new()
            .name("gw-trade-reaper".into())
            .spawn(move || reaper(&shared, &stopped));
        match spawned {
            Ok(handle) => *lock(&hub.reaper) = Some((stop, handle)),
            Err(e) => tracing::error!(
                error = %e,
                "TRADE-LINK: could not start the orphan reaper; an unattached session is kept until the daemon stops"
            ),
        }
        hub
    }

    /// How long a supervised venue's bridge (IBKR's socket) has, after its adapter is installed, to announce that
    /// it learned the venue's open orders before the session is HELD with words (`link` module, "Held"); the
    /// default is [`link::LEARN_BUDGET`], past the bridge's own attempts. A test shortens it.
    pub fn set_learning_budget(&self, budget: Duration) {
        self.shared
            .learn_budget_ms
            .store(u64::try_from(budget.as_millis()).unwrap_or(u64::MAX), Ordering::SeqCst);
    }

    /// The daemon's order session table (decision 0317's N5″ amendment): the one every lease translates its peer's
    /// order keys into and declares its own from.
    pub fn order_sessions(&self) -> &Arc<OrderSessions> {
        &self.shared.order_sessions
    }

    /// The venues this build carries an adapter for (`trade_venue=` in `Welcome.features`).
    pub fn venues(&self) -> Vec<Venue> {
        self.shared.lane.venues()
    }

    /// How many leases are attached now.
    pub fn leases(&self) -> usize {
        self.shared.leases.load(Ordering::SeqCst)
    }

    /// How many sessions exist (attached or orphaned).
    pub fn sessions(&self) -> usize {
        lock(&self.shared.sessions).len()
    }

    /// The daemon's account of one session (its adapter, its ring, its command count, the order table's foreign ids),
    /// if there is one.
    pub fn session_status(&self, account: AccountRef) -> Option<TradeStatusReport> {
        lock(&self.shared.sessions).get(&account).map(|s| s.status())
    }

    /// How many repeated `OrderAccepted` / terminal / fill events the account's first-wins memory has dropped since
    /// the session was built (`OnceMemory`): what the retire log line reports as `repeats_accepted`,
    /// `repeats_terminal` and `repeats_fill`.
    pub fn session_repeats(&self, account: AccountRef) -> Option<OnceMemoryRepeats> {
        lock(&self.shared.sessions).get(&account).map(|s| s.repeats())
    }

    /// The `ArmingQuery` answer.
    pub fn arming_table(&self) -> ArmingTableWire {
        self.shared.lane.arming_table()
    }

    /// **The `CredentialsChanged` answer** (decision 0287): every session of account row `account` is reconnected on
    /// the credentials the store holds now (`AccountSession::reconnect_on_new_credentials`), one at a time, and the
    /// route keys of those that had something to reconnect come back, sorted. No other session is touched.
    pub fn credentials_changed(&self, account: i64) -> Vec<String> {
        let sessions: Vec<Arc<AccountSession>> =
            lock(&self.shared.sessions).values().cloned().collect();
        let mut reconnected: Vec<String> = sessions
            .iter()
            .filter(|session| {
                session.is_row(account)
                    && session.reconnect_on_new_credentials(RESTART_FOR_NEW_CREDENTIALS)
            })
            .map(|session| lock(&session.inner).route_key.word())
            .collect();
        reconnected.sort();
        reconnected
    }

    /// The `PreflightQuery` answer. `Err` is a refusal in the daemon's words. A venue word this build cannot read
    /// never gets here: the request's decode refuses it, and nothing is probed.
    pub fn preflight(
        &self,
        venues: &[Venue],
        step: PreflightStep,
    ) -> Result<PreflightAnswer, String> {
        const MAX_VENUES: usize = 64;
        if venues.len() > MAX_VENUES {
            return Err(format!(
                "gatewayhub: a preflight of {} venues (at most {MAX_VENUES})",
                venues.len()
            ));
        }
        let served = self.venues();
        if let Some(bad) = venues.iter().find(|v| !served.contains(v)) {
            return Err(format!(
                "gatewayhub: `{bad}` has no trade adapter in this build (served: [{}]); nothing was probed",
                words_of(&served)
            ));
        }
        Ok(self.shared.lane.preflight(venues, step))
    }

    /// Answer a `TradeOpen` from an older client, which names no `account` row: [`Self::open_at_row`] with none, so
    /// the open is judged by the label alone (or by the row a running session of it recorded).
    pub fn open(
        &self,
        req: TradeLeaseOpenRequest,
    ) -> Result<TradeLeaseOpenAcceptance, TradeLeaseOpenRefusal> {
        self.open_at_row(req, None)
    }

    /// Answer a `TradeOpen`. See the module doc for the refusals, in order. `row` is the `account` row the caller's
    /// engine started on (`TradeOpen.row`): an open whose label names no row any more is judged by it, and the
    /// session's adapter starts on its keys (the operator renamed the account while it ran).
    pub fn open_at_row(
        &self,
        req: TradeLeaseOpenRequest,
        row: Option<i64>,
    ) -> Result<TradeLeaseOpenAcceptance, TradeLeaseOpenRefusal> {
        // The one line of a refused open (log once, where the decision is made): `open_inner` only returns why.
        let subject = subject(req.account);
        let out = self.open_inner(req, row);
        match &out {
            Ok(opened) => tracing::info!(
                lease = opened.lease.id,
                client = %opened.lease.client_id,
                key_id = %opened.lease.key_id,
                epoch = opened.reply.gateway_epoch,
                through_cseq = opened.reply.received_through_command_sequence,
                ring_floor = opened.reply.event_ring_floor,
                "TRADE-OPEN: lease granted"
            ),
            Err(refusal) => tracing::warn!(%subject, refusal = ?refusal, "TRADE-OPEN: refused"),
        }
        out
    }

    fn open_inner(
        &self,
        req: TradeLeaseOpenRequest,
        row: Option<i64>,
    ) -> Result<TradeLeaseOpenAcceptance, TradeLeaseOpenRefusal> {
        let sh = &self.shared;
        if sh.stopping.load(Ordering::SeqCst) {
            return Err(positional_error(&RefusalGatewayhubTrade::Stopping));
        }
        if req.client_id.is_empty() || req.client_id.len() > lease::MAX_NAME_BYTES * 2 {
            return Err(TradeLeaseOpenRefusal::Error(format!(
                "gatewayhub: a client id of {} bytes (1 to {})",
                req.client_id.len(),
                lease::MAX_NAME_BYTES * 2
            )));
        }
        // The open's venue and label became the account's key at the request's decode (a venue word this build's
        // roster does not have, or a label the grammar refuses, is a request it cannot read); its venue must be one
        // this build carries an adapter for.
        let account = req.account;
        let served = self.venues();
        if !served.contains(&account.venue) {
            return Err(refused(
                ArmingBlock::FeatureAbsent,
                &RefusalGatewayhubTrade::NoAdapter {
                    venue: account.venue,
                    served: words_of(&served),
                },
            ));
        }
        if req.tier == AccountTier::Paper {
            return Err(refused(ArmingBlock::PaperTier, &RefusalGatewayhubTrade::PaperTier));
        }
        // A supervised venue session that is down takes no lease: the client's link must stay DOWN (its
        // `ExecLink`, the strategies' `Disconnected`) until the venue is back, and a lease attached now would
        // announce `Live` for a venue that is not there. Asked before the account table is read: it needs
        // neither the store nor the session's locks.
        let known = lock(&self.shared.sessions).get(&account).cloned();
        if let Some(refusal) = known.as_ref().and_then(|s| s.link_refuses_open()) {
            return Err(refusal);
        }
        // The tier is re-derived from the account table, never taken from the client. A label that names no row any
        // more is the account of the row the caller names (`TradeOpen.row`), else of the row a session of it
        // recorded: the operator renamed it while it ran, and that row's answer under its new label is this open's.
        let mut follows: Option<RowNow> = None;
        let answer = match sh.lane.account_tier(account) {
            Err(ArmingBlock::NoAccountRow) => {
                let row = row.or_else(|| known.as_ref().and_then(|s| s.recorded_row()));
                match row.and_then(|row| row_now(&*sh.lane, account.venue, row)) {
                    Some(now) => {
                        let answer = now.answer;
                        follows = Some(now);
                        answer
                    }
                    None => Err(ArmingBlock::NoAccountRow),
                }
            }
            answer => answer,
        };
        match answer {
            // `account_tier` answers `AccountNotInStore` for ONE thing: the account table could not be READ
            // (a locked or unopenable store), which says nothing about the account. A plain error, NOT a
            // `TradeRefused`, for the reason `link_refuses_open` gives: the client counts refusals and closes
            // its lease for good after three of them, stranding a running adapter with no tradehub; an error
            // is retried on the dial schedule. The definitive answers below stay refusals.
            Err(ArmingBlock::AccountNotInStore) => {
                return Err(positional_error(&RefusalGatewayhubTrade::AccountTableUnread {
                    subject: subject(account),
                }));
            }
            Err(block) => {
                return Err(refused(
                    block,
                    &RefusalGatewayhubTrade::DoesNotRun {
                        subject: subject(account),
                        block: block.as_str(),
                    },
                ));
            }
            Ok(tier) if tier != req.tier => {
                return Err(refused(
                    ArmingBlock::AdapterFailed,
                    &RefusalGatewayhubTrade::TierMismatch {
                        subject: subject(account),
                        tier,
                        opened: req.tier,
                    },
                ));
            }
            Ok(_) => {}
        }
        loop {
            let session = self.session_for(&req, account);
            // Before the attach answers, so the adapter start that follows the open reads the account by its row.
            session.note_row(row, follows.as_ref());
            match session.attach(&req) {
                Err(Attach::Retired) => continue,
                // Down: the session is being rebuilt. NOT retired by this refusal (it has no adapter, and
                // the supervisor is what brings it back).
                Err(Attach::Down(r)) => return Err(r),
                Err(Attach::Refused(r)) => {
                    session.retire_if("the open was refused", |i| i.adapter.is_none());
                    return Err(r);
                }
                Ok(opened) => return Ok(opened),
            }
        }
    }

    pub(super) fn session_for(
        &self,
        req: &TradeLeaseOpenRequest,
        account: AccountRef,
    ) -> Arc<AccountSession> {
        let mut table = lock(&self.shared.sessions);
        if let Some(existing) = table.get(&account) {
            return Arc::clone(existing);
        }
        let session = AccountSession::new(Arc::clone(&self.shared), req.tier, account);
        table.insert(account, Arc::clone(&session));
        session
    }

    /// Stop everything: end every lease with `Bye(ServerStopping)`, tear every adapter down (a resting
    /// order is not cancelled: that is the client's own sweep), stop the reaper. Idempotent.
    pub fn shutdown(&self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        if let Some((stop, handle)) = lock(&self.reaper).take() {
            drop(stop);
            join_bounded(handle, JOIN_WAIT, "gw-trade-reaper");
        }
        let sessions: Vec<Arc<AccountSession>> =
            lock(&self.shared.sessions).values().cloned().collect();
        for session in &sessions {
            if let Some(lease) = lock(&session.inner).lease.clone() {
                lease.stop();
            }
        }
        for session in sessions {
            // Wait for the connection to say goodbye before the adapter goes: the lease's own thread
            // calls `finish`, which clears the hold.
            let lease = lock(&session.inner).lease.clone();
            if let Some(lease) = lease {
                lease.wait_finished(Duration::from_secs(3));
            }
            session.retire_force("the daemon is stopping");
        }
    }

    /// **Test support: what a suite with no socket owes before its hub stops.** Such a suite plays every
    /// lease's connection itself (`TradeLeaseHold::handle`, `TradeLeaseHold::next`), so no `server::trade` guard will finish a
    /// lease it leaves attached and [`Self::shutdown`] would wait its whole bound for that goodbye. This ends
    /// each attached lease as that guard does when a reader leaves (close, then finish).
    #[cfg(any(test, feature = "test-support"))]
    pub fn end_attached_leases(&self) {
        let sessions: Vec<Arc<AccountSession>> =
            lock(&self.shared.sessions).values().cloned().collect();
        for session in sessions {
            let lease = lock(&session.inner).lease.clone();
            if let Some(lease) = lease {
                lease.close();
                lease.finish();
            }
        }
    }
}
