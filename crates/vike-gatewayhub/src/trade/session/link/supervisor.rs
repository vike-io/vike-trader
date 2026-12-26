//! The supervision: the session verbs a down, parked or restored link takes, and the loop's `VenueLinkSupervisor`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use vike_config::ArmingAccount;
use vike_gatewayhub_client::proto::{AdapterReply, AdapterStart, TradeBye};
use vike_gatewayhub_client::refusals::RefusalGatewayhubTrade;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{AccountTier, ArmingBlock};

use super::{
    BRIDGE_REPORT_GRACE, FORCED_CLOSE_WAIT, PAUSE_SLICE, VenueLinkSupervisorState, parked_text,
};
use crate::session::reconnect::{
    self, VenueLinkReconnectLink, VenueLinkReconnectPause, VenueLinkReconnectVerdict,
};
use crate::trade::lane::VenueLinkWatchSource;
use crate::trade::lease::TradeLeaseHold;
use crate::trade::session::{
    AccountSession, EventRing, TradeLeaseOpenRefusal, lock, mint_epoch, positional_error,
};

impl AccountSession {
    /// A client's `AdapterStart` while the daemon is bringing the link back: refused with words, and not
    /// acted on (the supervisor holds the adapter lock for the whole of an attempt). A `GaveUp` session
    /// clears its state here and lets the start through. `None` = go on.
    ///
    /// (Defence in depth since W14b: a client holds no lease while the link is down, because
    /// [`Self::link_refuses_open`] refuses it, so the start can only come from a lease that attached before
    /// the loss and is already being ended.)
    pub(crate) fn link_refuses_start(&self) -> Option<AdapterReply> {
        let mut inner = lock(&self.inner);
        match &inner.link {
            VenueLinkSupervisorState::Up => None,
            VenueLinkSupervisorState::Down { .. } => {
                let text = inner
                    .link
                    .refusal(self.account.venue)
                    .map(|r| r.to_string())
                    .unwrap_or_default();
                Some(AdapterReply::NotRunning {
                    block_word: ArmingBlock::AdapterFailed.into(),
                    refusal_text: text,
                })
            }
            VenueLinkSupervisorState::GaveUp { .. } => {
                inner.link = VenueLinkSupervisorState::Up;
                inner.parked = None;
                None
            }
            // The supervisor starts the parked one: this start is answered as the first was.
            VenueLinkSupervisorState::Parked { why, block } => Some(AdapterReply::NotRunning {
                block_word: (*block).into(),
                refusal_text: parked_text(self.account.venue, why, *block),
            }),
        }
    }

    /// **Park `start`, which the lane refused `block` (`venue unreachable`, or `fx_market_closed` while the venue's
    /// calendar is closed), behind `watch`** (module doc, "Parked"): the supervisor starts it the moment the link
    /// answers and the calendar is open. Answers the refusal the client reads meanwhile.
    pub(crate) fn park(
        self: &Arc<Self>,
        tier: AccountTier,
        start: AdapterStart,
        watch: Arc<dyn VenueLinkWatchSource>,
        block: ArmingBlock,
        venue_said: &str,
    ) -> AdapterReply {
        // The calendar's refusal waits in its own words; a venue that does not answer, in the lane's.
        let why = if block == ArmingBlock::FxMarketClosed {
            venue_said.to_string()
        } else {
            watch.not_ready_words()
        };
        {
            let mut inner = lock(&self.inner);
            inner.parked = Some(start);
            inner.link = VenueLinkSupervisorState::Parked { why: why.clone(), block };
        }
        self.supervise(tier, watch);
        let refusal_text = {
            let mut inner = lock(&self.inner);
            if inner.supervised.is_none() {
                // No supervisor to start it (`supervise` said why): nothing is parked, the lane's refusal stands.
                inner.link = VenueLinkSupervisorState::Up;
                inner.parked = None;
                venue_said.to_string()
            } else {
                parked_text(self.account.venue, &why, block)
            }
        };
        tracing::warn!(venue = %self.account.venue, venue_said, "TRADE-LINK: {refusal_text}");
        AdapterReply::NotRunning { block_word: block.into(), refusal_text }
    }

    /// The words of a PARKED start that has no adapter yet (the supervisor's first pass goes straight to its
    /// restore with them), else `None`.
    fn parked_why(&self) -> Option<String> {
        let inner = lock(&self.inner);
        match &inner.link {
            VenueLinkSupervisorState::Parked { why, .. } if inner.adapter.is_none() => {
                Some(why.clone())
            }
            _ => None,
        }
    }

    /// A `TradeOpen` while the daemon is bringing the link back: refused with words, so the client's own
    /// link stays down until the venue session is back. A plain error, NOT a `TradeRefused` (the client
    /// closes its lease for good after three refusals, and this one is momentary by design). `GaveUp` lets
    /// the open through: the account's own state is judged by the lane's `account_tier` (an inactive account
    /// is refused there) and a client must be able to start the account afresh once it runs again.
    pub(crate) fn link_refuses_open(&self) -> Option<TradeLeaseOpenRefusal> {
        match &lock(&self.inner).link {
            VenueLinkSupervisorState::Down { why } => {
                Some(positional_error(&RefusalGatewayhubTrade::VenueSessionDown {
                    venue: self.account.venue,
                    why: why.clone(),
                }))
            }
            // A PARKED start's client opens and is answered at its start (`link_refuses_start`), so it reads the
            // block word it waits on rather than an error.
            VenueLinkSupervisorState::Up
            | VenueLinkSupervisorState::GaveUp { .. }
            | VenueLinkSupervisorState::Parked { .. } => None,
        }
    }

    /// What the running adapter's bridge said about its own venue link, if it said it is gone. `None` while
    /// the session is down (there is no adapter) or the bridge has said nothing.
    pub(super) fn reported_down(&self) -> Option<String> {
        let inner = lock(&self.inner);
        if !inner.link.is_up() {
            return None;
        }
        let adapter = inner.adapter.as_ref()?;
        lock(&adapter.reported).clone()
    }

    /// Run the supervisor over `watch` (the lane's link to watch, asked for once per start) beside the adapter
    /// that just came up. Replaces the supervisor of an earlier start.
    pub(crate) fn supervise(
        self: &Arc<Self>,
        tier: AccountTier,
        watch: Arc<dyn VenueLinkWatchSource>,
    ) {
        self.stop_supervisor();
        let schedule = watch.schedule();
        if !schedule.is_sane() {
            tracing::error!(
                venue = %self.account.venue,
                "TRADE-LINK: the venue link's schedule is not usable; it is not supervised"
            );
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        lock(&self.inner).supervised = Some(Arc::clone(&stop));
        let link = VenueLinkSupervisor {
            session: Arc::clone(self),
            watch,
            tier,
            stop: Arc::clone(&stop),
            grace: schedule.probe_every.saturating_mul(5).min(BRIDGE_REPORT_GRACE),
        };
        let pause = LinkPause { stop: Arc::clone(&stop), session: Arc::clone(self) };
        let spawned = std::thread::Builder::new().name("gw-trade-link".into()).spawn(move || {
            reconnect::supervise(&link, &schedule, &pause);
            link.session.supervisor_ended(&link.stop);
        });
        match spawned {
            Ok(_) => tracing::info!(
                venue = %self.account.venue,
                probe_s = schedule.probe_every.as_secs_f64(),
                "TRADE-LINK: the venue link is supervised (a loss is reconnected while the account rows say it runs)"
            ),
            Err(e) => {
                self.supervisor_ended(&stop);
                tracing::error!(
                    venue = %self.account.venue,
                    error = %e,
                    "TRADE-LINK: could not start the link supervisor; the venue link is not supervised"
                );
            }
        }
    }

    /// Ask the running supervisor, if any, to end. It is not joined: it ends at its next pause, and one
    /// that is inside an attempt finds the stop flag raised before it touches the session again.
    pub(crate) fn stop_supervisor(&self) {
        if let Some(stop) = lock(&self.inner).supervised.take() {
            stop.store(true, Ordering::SeqCst);
        }
    }

    fn supervisor_ended(&self, stop: &Arc<AtomicBool>) {
        let mut inner = lock(&self.inner);
        if inner.supervised.as_ref().is_some_and(|s| Arc::ptr_eq(s, stop)) {
            inner.supervised = None;
        }
    }

    fn link_stopped(&self, stop: &AtomicBool) -> bool {
        stop.load(Ordering::SeqCst) || self.retired.load(Ordering::SeqCst) || self.hub_stopping()
    }

    /// The adapter is lost (the bridge said so, or two probes failed): mark the link down, answer what is
    /// queued, let the bridge name its orders, tear the dead adapter down and end the lease. See the module
    /// doc for the order, which matters.
    fn link_lost(&self, stop: &AtomicBool, why: &str, grace: Duration) {
        // The documented order: open, then adapter. Taking the open lock keeps an open that is mid-attach from
        // slipping a lease in between the state change and the lease's end; one that comes after finds the
        // session down and is refused.
        let _open = lock(&self.open_lock);
        let _adapter = lock(&self.adapter_lock);
        if self.link_stopped(stop) {
            return;
        }
        let reported = {
            let mut inner = lock(&self.inner);
            let Some(adapter) = inner.adapter.as_ref() else { return };
            let parked = adapter.start.clone();
            // From here the dispatch thread answers every command it reads (`dispatch::run`); the one in the
            // bridge's hands, if any, is the bridge's to name.
            adapter.dead.store(true, Ordering::SeqCst);
            let reported = lock(&adapter.reported).is_some();
            inner.parked = Some(parked);
            inner.link = VenueLinkSupervisorState::Down { why: why.to_string() };
            reported
        };
        tracing::warn!(
            venue = %self.account.venue,
            why,
            "TRADE-LINK: the venue session was lost: queued commands are answered, the adapter is torn down, \
             the client's lease is ended and the daemon re-establishes the session while the account rows say it runs"
        );
        if !reported {
            self.await_bridge_report(stop, grace);
        }
        self.stop_adapter_locked();
        self.end_lease();
    }

    /// Give the bridge a bounded moment to say its link is gone itself (a probe found the loss first): its
    /// stream-death log names the orders it had in flight, which the teardown would otherwise pre-empt.
    fn await_bridge_report(&self, stop: &AtomicBool, grace: Duration) {
        let deadline = Instant::now() + grace;
        loop {
            let said = {
                let inner = lock(&self.inner);
                inner.adapter.as_ref().is_some_and(|a| lock(&a.reported).is_some())
            };
            if said || stop.load(Ordering::SeqCst) || Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// End the attached lease, if any: what the ring holds (the rejects of the commands that were queued at
    /// the loss included) is written to it first, then `Bye(ServerStopping)`, then the connection is read to
    /// its end. The client discloses its own link down and redials; the redial is refused while the session
    /// is down.
    pub(crate) fn end_lease(&self) {
        let lease = lock(&self.inner).lease.clone();
        let Some(old) = lease else { return };
        if !old.is_ended() {
            self.drain_ring_to(&old);
            old.bye(TradeBye::ServerStopping);
            old.fence();
        }
        if !old.wait_finished(self.shared.config.fence_drain) {
            old.force_close();
            old.wait_finished(FORCED_CLOSE_WAIT);
        }
    }

    /// Wait (bounded by the fence drain) until `lease` has taken every event the ring holds now. A `Bye`
    /// raised before that is written BEFORE the events behind it, which the client would never see.
    fn drain_ring_to(&self, lease: &TradeLeaseHold) {
        let last = lock(&self.inner).ring.last_sequence();
        let deadline = Instant::now() + self.shared.config.fence_drain;
        while lease.next_sequence() <= last && !lease.is_ended() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// One attempt to bring the adapter back. See the module doc for the order of the steps: the adapter is
    /// started FIRST, so a refused attempt (the gateway is up and not logged in yet) touches nothing and a
    /// client is not bounced once per attempt; only a start that came up changes the epoch.
    fn link_restore(self: &Arc<Self>, stop: &AtomicBool) -> Result<(), String> {
        if self.link_stopped(stop) {
            return Err("the session is stopping".to_string());
        }
        let Some(start) = lock(&self.inner).parked.clone() else {
            return Err("no adapter start is parked for this session".to_string());
        };
        // A NEW EPOCH, minted BEFORE the adapter exists: the rebuilt adapter knows none of the orders the lost
        // one did, and everything it pushes (a bridge may replay events the moment it connects) must belong
        // to the new ring. Swapping after the start dropped exactly those first events with the old ring.
        // No lease can be attached (an open is refused while the link is down), but one that raced the loss
        // is ended the same way.
        {
            let _open = lock(&self.open_lock);
            if self.link_stopped(stop) {
                return Err("the session is stopping".to_string());
            }
            self.end_lease();
            let mut inner = lock(&self.inner);
            inner.ring = EventRing::new(mint_epoch(), self.shared.config.ring_events);
            inner.once.clear();
            inner.watermarks.clear();
        }
        // The venue's login can take long and holds NO lock (`start_adapter_locked` takes the adapter lock
        // itself, to install): the open lock is what an open, the reaper and the daemon's stop wait on, and
        // the adapter lock is what the stop's teardown waits on. The link stays DOWN through the start: a
        // command that arrives meanwhile is still answered with the reason, never handed to an adapter whose
        // epoch the client does not know yet.
        if let AdapterReply::NotRunning { block_word, refusal_text } =
            self.start_adapter_locked(start, true)
        {
            // A restore runs only while the calendar is open, so a start the closed market parked says this error from
            // now on, even one parked a moment before the open whose hold the loop never saw (`refused` covers a seen one).
            let parked_by_the_close = matches!(
                lock(&self.inner).link,
                VenueLinkSupervisorState::Parked { block: ArmingBlock::FxMarketClosed, .. }
            );
            if parked_by_the_close {
                self.link_words(
                    &format!("{block_word}: {refusal_text}"),
                    ArmingBlock::VenueUnreachable,
                );
            }
            return Err(format!("{block_word}: {refusal_text}"));
        }
        let _open = lock(&self.open_lock);
        if self.link_stopped(stop) {
            // A retire or the daemon's stop tears the adapter just started down itself.
            return Err("the session is stopping".to_string());
        }
        let parked = {
            let mut inner = lock(&self.inner);
            let parked = matches!(inner.link, VenueLinkSupervisorState::Parked { .. });
            inner.link = VenueLinkSupervisorState::Up;
            inner.parked = None;
            inner.carry = true;
            parked
        };
        if parked {
            tracing::info!(
                venue = %self.account.venue,
                "TRADE-LINK: the venue session answers: the parked start is up, with no restart; the client's next \
                 start is answered from it"
            );
            self.reconcile_now("the venue session came up under a parked start");
        } else {
            tracing::info!(
                venue = %self.account.venue,
                "TRADE-LINK: the venue session was re-established: a new epoch, a fresh adapter and a reconcile owed"
            );
            self.reconcile_now("the venue session was re-established after a loss");
        }
        Ok(())
    }

    /// The venue's calendar holds the rebuild (the FX week is closed): NOT a failure. A session no lease holds is RETIRED
    /// here (the owner's fix of 2026-12-19): the client's redial opens a fresh session, whose start the lane refuses
    /// `fx_market_closed` (`TradeLaneBridge::start`), which parks it behind a supervisor of its own and answers the block
    /// the tradehub waits out to the open. Kept `Down`, the session refused every redial with words until the orphan
    /// reaper retired it 30 minutes later. A session a lease holds (a parked start's) is kept: its state says the hold (a
    /// command's reject, a refused open, a start and `trade health` read "FX market closed: login at <open>"), in ONE line
    /// for the whole hold, and the first attempt is at the open, then the backoff.
    fn link_held(&self, why: &str) {
        self.link_words(why, ArmingBlock::FxMarketClosed);
        let retired = self.retire_if(
            &format!(
                "the venue session was lost while the market is closed ({why}): its next start is refused until the open"
            ),
            |inner| inner.adapter.is_none(),
        );
        if retired {
            return;
        }
        tracing::info!(
            venue = %self.account.venue,
            why,
            "TRADE-LINK: the venue session is not re-established while the market is closed: no login is attempted \
             before the open, and the account rows are still read"
        );
    }

    /// The words of a `Down` or `Parked` state become `why` (what a reject, a refused open and `trade health` read): the
    /// calendar's at a hold, the restore's error at a failure after it; a parked start is answered `block` from then on
    /// (`fx_market_closed` at a hold, `venue unreachable` after it). Any other state is left alone.
    fn link_words(&self, why: &str, block: ArmingBlock) {
        let mut inner = lock(&self.inner);
        match &mut inner.link {
            VenueLinkSupervisorState::Down { why: was } => *was = why.to_string(),
            VenueLinkSupervisorState::Parked { why: was, block: answered } => {
                *was = why.to_string();
                *answered = block;
            }
            VenueLinkSupervisorState::Up | VenueLinkSupervisorState::GaveUp { .. } => {}
        }
    }

    fn link_gave_up(&self, why: &str) {
        {
            let mut inner = lock(&self.inner);
            inner.link = VenueLinkSupervisorState::GaveUp { why: why.to_string() };
            inner.parked = None;
        }
        tracing::warn!(
            venue = %self.account.venue,
            why,
            "TRADE-LINK: the venue session is NOT being re-established: the account rows no longer say it runs"
        );
    }
}

/// What the loop drives for one session.
struct VenueLinkSupervisor {
    session: Arc<AccountSession>,
    watch: Arc<dyn VenueLinkWatchSource>,
    /// The tier the adapter ran at; the rows must still state exactly it.
    tier: AccountTier,
    stop: Arc<AtomicBool>,
    /// How long a loss found by a probe waits for the bridge to say so itself.
    grace: Duration,
}

impl VenueLinkReconnectLink for VenueLinkSupervisor {
    fn verdict(&self) -> VenueLinkReconnectVerdict {
        // The label names no row any more: the operator renamed the account while it ran. The row its adapter signs
        // with is the account, judged under the label it carries now (`AccountSession::follow_row`), and the rebuild
        // that follows starts on that row's keys. Never renamed: the label's answer, exactly as before.
        let now = match self.watch.tier_now() {
            Err(ArmingBlock::NoAccountRow) => {
                self.session.follow_row().unwrap_or(Err(ArmingBlock::NoAccountRow))
            }
            now => {
                // The watch's label answered (it may be the label a renamed row carried at the start that made the
                // watch); a renamed session re-reads its row so the rebuild goes by the label it carries NOW.
                if now.is_ok() {
                    self.session.refresh_renamed();
                }
                now
            }
        };
        match now {
            Ok(tier) if tier == self.tier => VenueLinkReconnectVerdict::Go,
            Ok(tier) => VenueLinkReconnectVerdict::Stop(format!(
                "the account rows now state tier {} and the session ran at {}",
                tier.as_str(),
                self.tier.as_str()
            )),
            // `account_tier` answers this for ONE thing: the account table could not be READ (a locked or
            // unopenable store). That is neither "deactivated" nor "not there": it waits.
            Err(block @ ArmingBlock::AccountNotInStore) => VenueLinkReconnectVerdict::Retry(
                block_words(self.session.account, self.tier, block),
            ),
            Err(block) => {
                VenueLinkReconnectVerdict::Stop(block_words(self.session.account, self.tier, block))
            }
        }
    }

    fn reachable(&self) -> Result<(), String> {
        self.watch.reachable()
    }

    fn reported_lost(&self) -> Option<String> {
        // A parked start has no adapter to lose: its supervisor goes to the restore at its first pass. The probe's own
        // word (an SDK's final state) is the current adapter's: its bridge's start claimed the cell the probe reads, so an
        // older exec thread's late word lands nowhere (`vike_bridge_core::venue_link::VenueLink::claim`).
        self.session
            .reported_down()
            .or_else(|| self.session.parked_why())
            .or_else(|| self.watch.lost())
    }

    fn closed(&self) -> Option<String> {
        self.watch.login_closed()
    }

    fn held(&self, why: &str) {
        self.session.link_held(why);
    }

    fn refused(&self, why: &str) {
        // The market is open now: the held words no longer stand, the restore's error does (the loop logs it).
        self.session.link_words(why, ArmingBlock::VenueUnreachable);
    }

    fn up(&self) -> Option<bool> {
        self.watch.up()
    }

    fn lost(&self, why: &str) {
        self.session.link_lost(&self.stop, why, self.grace);
    }

    fn restore(&self) -> Result<(), String> {
        if self.tier == AccountTier::Live {
            // A LIVE session is rebuilt unattended, so the rows are asked once more right before the
            // start (the pass asked them at its top, and a login is slow): the account must still be active
            // at live, and the rebuild is said at warn so it is never a silent event in the journal.
            match self.verdict() {
                VenueLinkReconnectVerdict::Go => {}
                VenueLinkReconnectVerdict::Stop(why) => {
                    return Err(format!("LIVE rebuild not started: {why}"));
                }
                VenueLinkReconnectVerdict::Retry(why) => {
                    return Err(format!(
                        "LIVE rebuild not started: the rows cannot be read ({why})"
                    ));
                }
            }
            tracing::warn!(
                venue = %self.session.account.venue,
                account = self.session.account.label.text().unwrap_or("default"),
                "TRADE-LINK: LIVE rebuild: the live venue session is being rebuilt unattended, the account \
                 is still active at live"
            );
        }
        self.session.link_restore(&self.stop)
    }

    fn gave_up(&self, why: &str) {
        self.session.link_gave_up(why);
    }
}

/// The operator's sentence for a block (`ArmingAccount::why`, the one `vike-backend venues` prints), or the
/// block's word for a venue outside the roster.
fn block_words(account: AccountRef, tier: AccountTier, block: ArmingBlock) -> String {
    Some(account.venue).filter(|v| v.has_bridge()).map_or_else(
        || block.as_str().to_string(),
        |venue| {
            ArmingAccount {
                venue,
                label: account.label,
                tier: Some(tier),
                effective: None,
                block,
                account_ids: Vec::new(),
            }
            .why()
        },
    )
}

/// Sleeps in slices and gives up as soon as the stop flag is up. Wakes EARLY (`true`, the wait is over)
/// when the running adapter's bridge has reported its link gone, so a loss is acted on at once instead of
/// at the next probe.
struct LinkPause {
    stop: Arc<AtomicBool>,
    session: Arc<AccountSession>,
}

impl VenueLinkReconnectPause for LinkPause {
    fn pause(&self, for_: Duration) -> bool {
        let until = Instant::now() + for_;
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return false;
            }
            if self.session.reported_down().is_some() {
                return true;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            std::thread::sleep(left.min(PAUSE_SLICE));
        }
    }
}
