//! **FXCM's rebuild after `SessionLost`** (decision 0164 verdict 7(b), amended 2026-11-21, the owner's "q1-q6 agree" to
//! PLAN.md Q4): the second user of the daemon's one session supervisor, chosen by its BRIDGE's declaration
//! (`VenueAdapter::link_probe`) and never by a venue name. The probe is the REAL `vike_fxcm::account::venue_link`'s
//! `FxcmSessionProbe` over a cell this test writes exactly as the exec thread does (`from_status` of the SDK's status), behind
//! the REAL `VenueLinkWatch` on an injected FX clock, supervised by the real session over a scripted lane whose start does
//! what fxcm's does to the cell (it claims it for its exec thread) and announces what its exec thread announces once its
//! session opens.
//!
//! What it pins: only a FINAL SDK state (`SessionLost`, `Disconnected`) takes the adapter down, and the SDK's own
//! `Reconnecting` never does; on a weekday the dead adapter is torn down, the lease ended at the loss and the session
//! rebuilt in a new epoch with a reconcile owed; a server that drops each login before it is up gets a GROWING wait; a
//! late word of the old exec thread takes the rebuilt adapter down never; a drop INSIDE the closed FX window (the CI box's,
//! Saturday 2026-12-19 00:19:59 UTC) retires the session at once, so the client's redial is accepted and its start
//! answered `fx_market_closed` with no login and PARKED; at Sunday's open the supervisor logs it in once, then on its
//! backoff, never giving up, and a failed login says its own error, not the closed market; a drop while the market is
//! open applies no block, and the redial is refused with words until the rebuild; a bridge that announces it learned the
//! venue is not held, and one that never does is HELD.
//! Live proof is the FXCM demo at the FX open (Sunday 21:00 UTC); no SDK is linked here.
#![cfg(feature = "trade")]

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use vike_order_sessions::OrderSessions;

use vike_bridge_core::venue_link::VenueLink;
use vike_execution::EventSender;
use vike_execution::recon::ReconcileClient;
use vike_fxcm::account::venue_link::{FxcmSessionProbe, from_status};
use vike_gatewayhub::budget::ledger::Budget;
use vike_gatewayhub::session::reconnect::VenueLinkReconnectSchedule;
use vike_gatewayhub::testkit::trade::{SocketlessHub, TradeLaneScript};
use vike_gatewayhub::testkit::trade_rig::{self, hub_config};
use vike_gatewayhub::trade::adapters::link_watch::{TierNow, VenueLinkWatch};
use vike_gatewayhub::trade::lane::{
    AdapterRefusal, StartedAdapter, TradeLane, VenueLinkWatchSource,
};
use vike_gatewayhub::trade::lease::{TradeLeaseHold, TradeLeaseHoldFlow, TradeLeaseHoldNext};
use vike_gatewayhub::trade::session::{
    AccountSessions, TradeLeaseOpenAcceptance, TradeLeaseOpenRefusal, TradeLeaseOpenRequest,
};
use vike_gatewayhub_client::proto::{
    AdapterReply, AdapterStart, ArmingTableWire, PreflightAnswer, PreflightStep, TradeDown, TradeUp,
};
use vike_log::poll::wait_until;
use vike_model::Venue;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::{Event, OrderCancelRejected};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    AccountTier, ArmingBlock, Clock, EventRingCursor, OrderCancelIntent, OrderRequest,
};

const WAIT: Duration = Duration::from_secs(8);

/// A probe every 20 ms, the first failed restore waits 40 ms, growing to 160 ms, and one `Connected` sighting is healthy
/// (production's 30 s span is pinned in passes by `reconnect_tests.rs`'s `a_session_up_for_less_than_the_probation_climbs_the_backoff`).
const FAST: VenueLinkReconnectSchedule = VenueLinkReconnectSchedule {
    probe_every: Duration::from_millis(20),
    first_wait: Duration::from_millis(40),
    max_wait: Duration::from_millis(160),
    probation: Duration::ZERO,
};

/// How long a started bridge has to announce that it learned the venue before its session is held.
const LEARN_BUDGET: Duration = Duration::from_millis(200);

/// The words the FX week says from Friday 2026-12-18's close to Sunday 2026-12-20's open (the CI box's, 2026-12-19).
const CLOSED: &str = "FX market closed: login at 2026-12-20T21:00:00Z";

fn at(stamp: &str) -> i64 {
    vike_model::time::parse_utc_timestamp_ms(stamp).expect("an instant")
}

fn wednesday() -> i64 {
    at("2026-11-18T12:00:00Z")
}

// ---- the lane: fxcm's start, as it touches the cell and announces its learning -------------------------------

/// A lane over the scripted one whose start does what fxcm's does: it CLAIMS the account's cell for its exec thread (a
/// new exec thread's word is not known yet, and an earlier one's lands nowhere) and, when `learns`, its exec thread
/// announces `ExecLink{up:true}` once its session opens. The starts listed in `refuse` (1-based) do not come up, as a
/// start whose login never reached FXCM; while `drops`, a start's session is dropped by the server before it is up.
/// While the FX week is closed on `now` a start is refused `fx_market_closed` before any login, as the real lane's
/// (`TradeLaneBridge::start`, pinned by `tests/trade_roster/fx_login_gate.rs`), and is no attempt.
struct FxcmLane {
    inner: TradeLaneScript,
    now: Arc<AtomicI64>,
    cell: VenueLink,
    learns: AtomicBool,
    drops: AtomicBool,
    refuse: Vec<usize>,
    starts: Mutex<Vec<Instant>>,
    /// Each started exec thread's claim on the cell, in start order.
    writers: Mutex<Vec<VenueLink>>,
}

impl FxcmLane {
    fn attempts(&self) -> usize {
        self.starts.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    fn attempted_at(&self) -> Vec<Instant> {
        self.starts.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The claim of the `n`th exec thread that started (0-based; a refused start has none).
    fn writer(&self, n: usize) -> VenueLink {
        self.writers.lock().unwrap_or_else(PoisonError::into_inner)[n].clone()
    }
}

impl TradeLane for FxcmLane {
    fn venues(&self) -> Vec<Venue> {
        self.inner.venues()
    }
    fn order_sessions(&self) -> Arc<OrderSessions> {
        self.inner.order_sessions()
    }
    fn account_tier(&self, account: AccountRef) -> Result<AccountTier, ArmingBlock> {
        self.inner.account_tier(account)
    }
    fn arming_table(&self) -> ArmingTableWire {
        self.inner.arming_table()
    }
    fn preflight(&self, venues: &[Venue], step: PreflightStep) -> PreflightAnswer {
        self.inner.preflight(venues, step)
    }
    fn start_adapter(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
        events: EventSender,
        trigger: Option<Sender<()>>,
    ) -> Result<StartedAdapter, AdapterRefusal> {
        let now_ms = self.now.load(Ordering::SeqCst);
        if let Some(open) = vike_venues::session::fx_login_closed_until(Venue::Fxcm, now_ms) {
            return Err(AdapterRefusal {
                block: ArmingBlock::FxMarketClosed,
                refusal_text: vike_venues::session::fx_login_closed_words(open),
            });
        }
        let n = {
            let mut starts = self.starts.lock().unwrap_or_else(PoisonError::into_inner);
            starts.push(Instant::now());
            starts.len()
        };
        if self.refuse.contains(&n) {
            return Err(AdapterRefusal {
                block: ArmingBlock::AdapterFailed,
                refusal_text: "fxcm reconcile: the ForexConnect session did not open".into(),
            });
        }
        // `spawn_execution_client_reporting`: what an earlier client of the account said is history.
        let writer = self.cell.claim();
        self.writers.lock().unwrap_or_else(PoisonError::into_inner).push(writer.clone());
        let started = self.inner.start_adapter(account, tier, start, events, trigger)?;
        if self.learns.load(Ordering::SeqCst) {
            let adapter = self.inner.adapter("fxcm", None).expect("the adapter just started");
            assert!(adapter.emit_execution_link(true), "the session hears the announcement");
        }
        if self.drops.load(Ordering::SeqCst) {
            writer.set(from_status(Some(6)), None);
        }
        Ok(started)
    }
    fn record_identity(
        &self,
        account: AccountRef,
        tier: AccountTier,
        bound_tier: AccountTier,
        recon: Option<&dyn ReconcileClient>,
    ) -> Result<(), String> {
        self.inner.record_identity(account, tier, bound_tier, recon)
    }
    fn resolves_by_order_client_id(&self, venue: Venue) -> bool {
        self.inner.resolves_by_order_client_id(venue)
    }
    fn link_watch(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<Arc<dyn VenueLinkWatchSource>> {
        self.inner.link_watch(account, tier, start)
    }
}

// ---- the rig ---------------------------------------------------------------------------------------------------

/// A running supervised fxcm session at `demo` on the FX clock `now`: the lease open and the adapter started.
struct Up {
    lane: Arc<FxcmLane>,
    hub: SocketlessHub,
    now: Arc<AtomicI64>,
    first: TradeLeaseOpenAcceptance,
}

impl Up {
    /// The latest exec thread's word on the account's cell, the SDK's `status`.
    fn sdk(&self, status: i32) {
        let writers = self.lane.writers.lock().unwrap_or_else(PoisonError::into_inner);
        writers.last().expect("a started exec thread").set(from_status(Some(status)), None);
    }

    fn set_clock(&self, stamp: &str) {
        self.now.store(at(stamp), Ordering::SeqCst);
    }

    fn adapter_up(&self) -> bool {
        self.hub
            .session_status(vike_execution::testing::account_key("fxcm"))
            .is_some_and(|s| s.adapter_up)
    }
}

fn up_with(now: i64, learns: bool, refuse: &[usize]) -> Up {
    let cell = VenueLink::default();
    let now = Arc::new(AtomicI64::new(now));
    let tier_now: TierNow = Box::new(|| Ok(AccountTier::Demo));
    let clock: Arc<dyn Clock + Send + Sync> = {
        let now = Arc::clone(&now);
        Arc::new(move || now.load(Ordering::SeqCst))
    };
    // The REAL watch over the REAL fxcm probe, with the lane's calendar; only the cadence is the test's.
    let watch = VenueLinkWatch::new(Box::new(FxcmSessionProbe::new(cell.clone())), tier_now)
        .with_schedule(FAST)
        .with_calendar("fxcm", Some(clock));
    let lane = Arc::new(FxcmLane {
        inner: TradeLaneScript::new(&["fxcm"]).with_link_watch("fxcm", Arc::new(watch)),
        now: Arc::clone(&now),
        cell,
        learns: AtomicBool::new(learns),
        drops: AtomicBool::new(false),
        refuse: refuse.to_vec(),
        starts: Mutex::new(Vec::new()),
        writers: Mutex::new(Vec::new()),
    });
    let hub = SocketlessHub(AccountSessions::new(
        Arc::clone(&lane) as Arc<dyn TradeLane>,
        hub_config(),
        Arc::new(Budget::new()),
    ));
    // Read by each start's learning watch: a bridge that never announces is held after this.
    hub.set_learning_budget(LEARN_BUDGET);
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let up = Up { lane, hub, now, first };
    up.sdk(3);
    assert!(up.adapter_up());
    up
}

fn up_at(now: i64) -> Up {
    up_with(now, true, &[])
}

fn request(client_id: &str, resume: Option<EventRingCursor>) -> TradeLeaseOpenRequest {
    TradeLeaseOpenRequest {
        client_id: client_id.to_string(),
        account: vike_execution::testing::account_key("fxcm"),
        tier: AccountTier::Demo,
        resume,
        takeover: false,
        key_id: Some("nk-test".to_string()),
        closer: Arc::new(|| {}),
    }
}

fn open(
    hub: &AccountSessions,
    client_id: &str,
    resume: Option<EventRingCursor>,
) -> TradeLeaseOpenAcceptance {
    hub.open(request(client_id, resume)).expect("the open is accepted")
}

fn refusal_text(answer: Result<TradeLeaseOpenAcceptance, TradeLeaseOpenRefusal>) -> String {
    match answer {
        Err(TradeLeaseOpenRefusal::Error(text)) => text,
        Err(other) => panic!("expected a plain refusal with words, got {other:?}"),
        Ok(_) => panic!("the open was accepted"),
    }
}

fn start(lease: &Arc<TradeLeaseHold>, rid: u64) -> AdapterReply {
    let (got, reply) = crate::adapter_start(lease, "fxcm", rid, false, Duration::from_secs(2));
    assert_eq!(got, rid);
    reply
}

fn order(order_client_id: &str) -> OrderRequest {
    OrderRequest { venue: vike_model::Venue::Fxcm, ..trade_rig::order(order_client_id) }
}

/// Reads a lease's frames on its own thread (the server's connection does) until its `Bye`.
fn drain(lease: Arc<TradeLeaseHold>) -> (Arc<Mutex<Vec<TradeDown>>>, std::thread::JoinHandle<()>) {
    let frames = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&frames);
    let thread = std::thread::spawn(move || {
        loop {
            match lease.next(Duration::from_millis(50)) {
                TradeLeaseHoldNext::Frame(f) => {
                    sink.lock().unwrap_or_else(PoisonError::into_inner).push(f)
                }
                TradeLeaseHoldNext::Bye(_) | TradeLeaseHoldNext::Closed => {
                    lease.finish();
                    return;
                }
                TradeLeaseHoldNext::Idle => {}
            }
        }
    });
    (frames, thread)
}

/// Whether `error` is the refusal of a session HELD because its bridge never said it learned the venue
/// (`gatewayhub.trade.session_unlearned`), compared by id: its figures (the seconds) are the run's.
fn unlearned_hold(error: Option<&vike_errors::ErrorCode>) -> bool {
    let held = vike_gatewayhub_client::refusals::RefusalGatewayhubTrade::SessionUnlearned {
        venue: vike_model::Venue::Fxcm,
        secs: 0,
        lane: String::new(),
    };
    error.is_some_and(|e| held.checked_error().is_some_and(|h| h.id == e.id))
}

/// Whether `frames` holds an `OrderRejected` of an order `named` names that a held session refused
/// ([`unlearned_hold`]).
fn rejected_held(frames: &Mutex<Vec<TradeDown>>, named: impl Fn(OrderIdKey) -> bool) -> bool {
    frames.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|f| {
        matches!(f, TradeDown::Event { event: Event::OrderRejected(r), .. }
            if unlearned_hold(r.error.map(vike_errors::NestedError::written).as_ref()) && named(r.order_client_id))
    })
}

/// [`rejected_held`] for an `OrderCancelRejected`.
fn cancel_rejected_held(
    frames: &Mutex<Vec<TradeDown>>,
    named: impl Fn(OrderIdKey) -> bool,
) -> bool {
    frames.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|f| {
        matches!(f, TradeDown::Event { event: Event::OrderCancelRejected(r), .. }
            if unlearned_hold(r.error.map(vike_errors::NestedError::written).as_ref()) && named(r.order_client_id))
    })
}

/// Whether `frames` holds an `OrderCancelRejected` of an order `named` names that states no error (the marker a
/// test emits through the bridge's lane).
fn cancel_rejected_without_error(
    frames: &Mutex<Vec<TradeDown>>,
    named: impl Fn(OrderIdKey) -> bool,
) -> bool {
    frames.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|f| {
        matches!(f, TradeDown::Event { event: Event::OrderCancelRejected(r), .. }
            if r.error.is_none() && named(r.order_client_id))
    })
}

// ---- the weekday rebuild ---------------------------------------------------------------------------------------

/// **Only a FINAL state is a loss**: up, `Connecting` and the SDK's own `Reconnecting` leave the adapter alone (the
/// SDK's reconnect is never raced); `SessionLost` on a weekday tears it down at once, ends the lease AT THE LOSS,
/// refuses a redial with words while it is down, and rebuilds the adapter in a NEW epoch with a reconcile owed.
#[test]
fn a_session_lost_on_a_weekday_is_rebuilt_in_a_new_epoch_and_reconnecting_never_is() {
    let up = up_at(wednesday());
    let epoch = up.first.reply.gateway_epoch;
    let a1 = up.lane.inner.adapter("fxcm", None).expect("the first adapter");
    let (_frames, conn) = drain(Arc::clone(&up.first.lease));

    for status in [1, 4, 7, 3] {
        up.sdk(status);
        std::thread::sleep(FAST.probe_every * 10);
        assert!(!a1.is_detached() && up.adapter_up(), "status {status} takes no adapter down");
    }
    assert_eq!(up.lane.attempts(), 1);

    up.sdk(6);
    assert!(wait_until(WAIT, || a1.is_detached()), "the dead adapter is torn down at the loss");
    assert!(wait_until(WAIT, || conn.is_finished()), "the lease is ended at the loss");
    assert!(wait_until(WAIT, || up.lane.attempts() == 2 && up.adapter_up()), "rebuilt at once");

    let second = open(
        &up.hub,
        "tradehub-1",
        Some(EventRingCursor { gateway_epoch: epoch, sequence: 1, timestamp_ms: 0 }),
    );
    assert_ne!(second.reply.gateway_epoch, epoch, "the rebuilt adapter's events are a new ring");
    let mut saw_reconcile = false;
    for _ in 0..2 {
        if let TradeLeaseHoldNext::Frame(TradeDown::ReconcileNow { .. }) =
            second.lease.next(Duration::from_secs(2))
        {
            saw_reconcile = true;
        }
    }
    assert!(saw_reconcile, "a reconcile is owed to the rebuilt session");
    assert!(matches!(start(&second.lease, 8), AdapterReply::Running { .. }));
    assert_eq!(up.lane.attempts(), 2, "the client's start found the rebuilt adapter running");
}

/// **A server that accepts each login and drops it before the session is up gets a GROWING wait** (fxcm's start returns
/// before its login, so each restore used to start the backoff over: a rebuild every 2-4 s, for ever, each a login that
/// may count towards a lockout). The first loss is rebuilt at once; each later one waits one probe plus the supervisor's
/// backoff, 40, 80, then 160 ms (lower bounds: a loaded box only waits longer). The exact sequence, in passes, is
/// `reconnect_tests.rs`'s `a_session_that_drops_before_it_says_up_climbs_the_backoff`.
#[test]
fn a_server_that_accepts_and_drops_each_login_gets_a_growing_wait() {
    let up = up_at(wednesday());
    let (_frames, _conn) = drain(Arc::clone(&up.first.lease));
    up.lane.drops.store(true, Ordering::SeqCst);
    up.sdk(6);
    assert!(wait_until(WAIT, || up.lane.attempts() >= 5), "the supervisor keeps rebuilding");
    let starts = up.lane.attempted_at();
    let gaps: Vec<Duration> = starts.windows(2).map(|w| w[1] - w[0]).collect();
    let waits = [FAST.first_wait, FAST.first_wait * 2, FAST.max_wait];
    for (gap, wait) in gaps[1..4].iter().zip(waits) {
        assert!(*gap >= FAST.probe_every + wait, "each rebuild waits longer: {gaps:?}");
    }
}

/// **A late word of the OLD exec thread does not tear the rebuilt adapter down** (a thread that outlived the teardown's
/// bounded join wrote its last `SessionLost` after the rebuilt start reset the cell, and the supervisor tore the healthy
/// new adapter down once): each start CLAIMS the cell, and an earlier claim writes nothing.
#[test]
fn a_late_session_lost_from_the_old_exec_thread_does_not_tear_the_new_adapter_down() {
    let up = up_at(wednesday());
    let (_frames, _conn) = drain(Arc::clone(&up.first.lease));
    let old = up.lane.writer(0);
    up.sdk(6);
    assert!(wait_until(WAIT, || up.lane.attempts() == 2 && up.adapter_up()), "rebuilt");
    let rebuilt = up.lane.inner.adapter("fxcm", None).expect("the rebuilt adapter");
    up.sdk(3);
    old.set(from_status(Some(6)), None);
    std::thread::sleep(FAST.probe_every * 10);
    assert!(!rebuilt.is_detached() && up.adapter_up(), "the old thread's word took nothing down");
    assert_eq!(up.lane.attempts(), 2, "nothing was rebuilt for it");
}

// ---- the FX weekend --------------------------------------------------------------------------------------------

/// A session up on Friday 2026-12-18 before the FX close whose ForexConnect session is `Disconnected` at
/// 2026-12-19T00:19:59Z, a Saturday (the CI box's drop): the dead adapter is torn down and the lease ended at the loss. The
/// lane's starts listed in `refuse` (1-based, the first is the Friday one) do not come up.
fn dropped_on_saturday(refuse: &[usize]) -> Up {
    let up = up_with(at("2026-12-18T21:00:00Z"), true, refuse);
    let a1 = up.lane.inner.adapter("fxcm", None).expect("the first adapter");
    let (_frames, conn) = drain(Arc::clone(&up.first.lease));
    up.set_clock("2026-12-19T00:19:59Z");
    up.sdk(0);
    assert!(wait_until(WAIT, || a1.is_detached()), "the dead adapter is torn down");
    assert!(wait_until(WAIT, || conn.is_finished()), "the lease is ended at the loss");
    up
}

/// The client's redial once the closed market's hold retired the session: ACCEPTED, by a fresh session.
fn redial_accepted(up: &Up) -> TradeLeaseOpenAcceptance {
    let mut accepted = None;
    assert!(
        wait_until(WAIT, || {
            accepted = up.hub.open(request("tradehub-1", None)).ok();
            accepted.is_some()
        }),
        "the redial is accepted, not refused with words"
    );
    accepted.expect("accepted")
}

/// **A drop inside the closed window applies the market-close block AT ONCE** (the CI box, 2026-12-19: the held session
/// refused the tradehub's redial with words every 5 s until the orphan reaper retired it 30 minutes later, and only the
/// fresh session's start said `fx_market_closed`). The hold retires the session, so the client's redial is accepted in a
/// NEW epoch (its client sends its start again) and that start is answered `fx_market_closed` in the calendar's words,
/// with no login; it is parked until the open, and nothing ends the lease meanwhile, so the link has nothing to redial for.
#[test]
fn a_drop_inside_the_closed_window_applies_the_market_close_block_at_once_and_the_link_stays_up() {
    let up = dropped_on_saturday(&[]);
    let second = redial_accepted(&up);
    assert_ne!(second.reply.gateway_epoch, up.first.reply.gateway_epoch, "a fresh session");
    let AdapterReply::NotRunning { block_word, refusal_text } = start(&second.lease, 8) else {
        panic!("no adapter starts while the FX market is closed");
    };
    assert_eq!(block_word.block(), ArmingBlock::FxMarketClosed, "{refusal_text}");
    assert_eq!(refusal_text, CLOSED);
    let (_frames, conn) = drain(Arc::clone(&second.lease));
    std::thread::sleep(FAST.probe_every * 25);
    assert!(!conn.is_finished(), "nothing ended the lease: the link stays up and does not redial");
    assert_eq!(up.hub.sessions(), 1);
    assert_eq!(up.lane.attempts(), 1, "no login while the FX market is closed");
}

/// **A drop while the market is open applies NO block** (Friday 2026-12-18, before the close): the session is kept and
/// its supervisor rebuilds it, the client's redial is refused with words while the rebuild fails (a plain error the link
/// redials on, as before), and once the session is back the redial is accepted in the rebuilt epoch.
#[test]
fn a_drop_while_the_market_is_open_applies_no_block_and_the_link_redials_until_the_rebuild() {
    let up = up_with(at("2026-12-18T12:00:00Z"), true, &[2, 3, 4, 5, 6]);
    let a1 = up.lane.inner.adapter("fxcm", None).expect("the first adapter");
    let (_frames, _conn) = drain(Arc::clone(&up.first.lease));
    up.sdk(0);
    assert!(wait_until(WAIT, || a1.is_detached()), "the dead adapter is torn down");
    let text = refusal_text(up.hub.open(request("tradehub-1", None)));
    assert!(text.contains("venue_session_down") && !text.contains("FX market closed"), "{text}");
    assert_eq!(up.hub.sessions(), 1, "the session is kept for its supervisor");
    assert!(wait_until(WAIT, || up.lane.attempts() == 7 && up.adapter_up()), "rebuilt");
    let second = open(&up.hub, "tradehub-1", None);
    assert_ne!(second.reply.gateway_epoch, up.first.reply.gateway_epoch, "the rebuilt epoch");
}

/// **The block lifts at the open as today** (Sunday 2026-12-20, 21:00 UTC): the supervisor logs the parked start in,
/// once, ending the parked lease for the new epoch; the client's redial is accepted in it with a reconcile owed, its start
/// is answered from the running adapter, and a loss after the open is rebuilt.
#[test]
fn the_market_close_block_lifts_at_the_open() {
    let up = dropped_on_saturday(&[]);
    let second = redial_accepted(&up);
    assert!(matches!(start(&second.lease, 8), AdapterReply::NotRunning { .. }));
    let (_frames, conn) = drain(Arc::clone(&second.lease));
    up.set_clock("2026-12-20T21:00:00Z");
    assert!(
        wait_until(WAIT, || up.lane.attempts() == 2 && up.adapter_up()),
        "the open logs the parked start in"
    );
    assert!(wait_until(WAIT, || conn.is_finished()), "the parked lease is ended for the new epoch");
    let third = open(&up.hub, "tradehub-1", None);
    assert_ne!(third.reply.gateway_epoch, second.reply.gateway_epoch, "the logged-in epoch");
    assert!(
        matches!(
            third.lease.next(Duration::from_secs(2)),
            TradeLeaseHoldNext::Frame(TradeDown::ReconcileNow { .. })
        ),
        "a reconcile is owed to the session the open logged in"
    );
    assert!(matches!(start(&third.lease, 9), AdapterReply::Running { .. }));
    assert_eq!(up.lane.attempts(), 2, "ONE login at the open: the client's start found it up");
    up.sdk(3);
    let a2 = up.lane.inner.adapter("fxcm", None).expect("the adapter started at the open");
    let (_frames, _conn) = drain(Arc::clone(&third.lease));
    up.sdk(6);
    assert!(wait_until(WAIT, || a2.is_detached()), "a loss after the open is seen");
    assert!(wait_until(WAIT, || up.lane.attempts() == 3 && up.adapter_up()), "and rebuilt");
}

/// **At the open there is one login, then the normal backoff, and the account is never given up on** (S4, the link
/// conformance cell): a parked start refused at the open is tried again after the supervisor's first wait, then twice
/// that (each a lower bound: a loaded box only waits longer), until it comes up.
#[test]
fn a_refused_start_after_the_open_backs_off_from_the_first_wait() {
    let up = dropped_on_saturday(&[2, 3]);
    let second = redial_accepted(&up);
    assert!(matches!(start(&second.lease, 8), AdapterReply::NotRunning { .. }));
    let (_frames, _conn) = drain(Arc::clone(&second.lease));
    std::thread::sleep(FAST.probe_every * 10);
    assert_eq!(up.lane.attempts(), 1, "held over the weekend");
    up.set_clock("2026-12-20T21:00:00Z");
    assert!(
        wait_until(WAIT, || up.lane.attempts() == 4 && up.adapter_up()),
        "up after two refusals"
    );
    let starts = up.lane.attempted_at();
    assert!(starts[2] - starts[1] >= FAST.first_wait, "{:?}", starts[2] - starts[1]);
    assert!(starts[3] - starts[2] >= FAST.first_wait * 2, "{:?}", starts[3] - starts[2]);
}

/// **A failed restore after the open says ITS error, not "market closed"**: the parked start waits in the calendar's
/// words, and a client's start after the open is answered `venue unreachable` with the restore's error, so nothing says
/// the market is closed while it is open and the login is failing. The clock reaches the open a moment after the start
/// is parked, so this holds whether or not the supervisor saw the hold first.
#[test]
fn a_failed_first_restore_after_the_open_shows_the_restore_error_not_market_closed() {
    let refused: Vec<usize> = (2..=400).collect();
    let up = dropped_on_saturday(&refused);
    let second = redial_accepted(&up);
    assert!(matches!(start(&second.lease, 8), AdapterReply::NotRunning { .. }));
    let (_frames, _conn) = drain(Arc::clone(&second.lease));
    up.set_clock("2026-12-20T21:00:00Z");
    assert!(wait_until(WAIT, || up.lane.attempts() >= 4), "the supervisor keeps trying");
    let third = open(&up.hub, "tradehub-1", None);
    let AdapterReply::NotRunning { block_word, refusal_text } = start(&third.lease, 9) else {
        panic!("the login is still refused");
    };
    assert_eq!(block_word.block(), ArmingBlock::VenueUnreachable, "{refusal_text}");
    assert!(refusal_text.contains("the ForexConnect session did not open"), "{refusal_text}");
}

// ---- the learning ----------------------------------------------------------------------------------------------

/// **fxcm announces that it learned the venue on every start, and is never held for it**; a bridge that never
/// announces is HELD past the learning budget, with words, and its orders are sent nowhere.
///
/// The announcement is heard on the session's forwarder thread and the hold is decided on its learning watch's, so
/// the order is sent once the side being pinned is SEEN, never after a fixed sleep a loaded box outruns.
#[test]
fn a_bridge_that_announces_its_learning_is_not_held_and_one_that_never_does_is() {
    for learns in [true, false] {
        let up = up_with(wednesday(), learns, &[]);
        let (frames, _conn) = drain(Arc::clone(&up.first.lease));
        let adapter = up.lane.inner.adapter("fxcm", None).expect("the adapter");
        let mut command_sequence = 0;
        if learns {
            // The marker rides the bridge's one lane BEHIND the announcement: once it reaches the lease the
            // announcement was heard, so the watch can never hold the session, however late it looks.
            let marker_key = vike_order_sessions::test_support::key("c-marker");
            let marker =
                OrderCancelRejected { order_client_id: marker_key, timestamp: 0, error: None };
            assert!(adapter.emit(Event::OrderCancelRejected(marker)));
            assert!(
                wait_until(WAIT, || cancel_rejected_without_error(&frames, |k| k == marker_key)),
                "the announcement was heard"
            );
            std::thread::sleep(LEARN_BUDGET * 2);
        } else {
            // A hold is read as the tradehub reads it, an order verb answered with the hold's refusal: a cancel of
            // an order nothing holds, which changes nothing while the session is not held yet.
            assert!(
                wait_until(WAIT, || {
                    command_sequence += 1;
                    let probe = TradeUp::Cancel {
                        command_sequence,
                        order_client_id: vike_order_sessions::test_support::key(&format!(
                            "c-probe-{command_sequence}"
                        )),
                        intent: OrderCancelIntent::Unspecified,
                    };
                    let _ = up.first.lease.handle(probe);
                    cancel_rejected_held(&frames, |_| true)
                }),
                "the learning watch held the session past its budget"
            );
        }
        assert_eq!(
            up.first.lease.handle(TradeUp::Submit {
                command_sequence: command_sequence + 1,
                order: order("c-learn"),
            }),
            TradeLeaseHoldFlow::Continue
        );
        if learns {
            assert!(
                wait_until(WAIT, || adapter.submitted().iter().any(
                    |o| o.order_client_id == vike_order_sessions::test_support::key("c-learn")
                )),
                "a bridge that learned takes the order"
            );
        } else {
            assert!(
                wait_until(WAIT, || {
                    rejected_held(&frames, |k| {
                        k == vike_order_sessions::test_support::key("c-learn")
                    })
                }),
                "a bridge that never learned holds the session"
            );
            assert!(adapter.submitted().is_empty(), "nothing was sent");
        }
    }
}
