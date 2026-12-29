//! **IBKR's reconnect after the gateway's daily logoff** (decision 0164 verdict 7(b), wave 2 W14 and W14b),
//! against a FAKE GATEWAY SOCKET: a loopback listener the test closes and reopens (a flag: the socket stays
//! bound, so no neighbour can take its port), probed by the real `VenueLinkWatch` over the real `IbkrGateway` (a gateway the test closed
//! reads as down without asking the port: `FakeGatewayWatch`), supervised by the real session over a
//! `TradeLaneScript` lane.
//!
//! What it pins: a closed gateway takes the adapter down, ENDS THE LEASE AT THE LOSS (so the platform is
//! told the venue is gone, not 85 s later) and refuses a client's redial with words until the session is
//! back; every command queued at the loss is answered, never dispatched to the dying adapter; the port
//! coming back rebuilds the adapter in a NEW epoch and owes a reconcile; the account rows are re-read on
//! EVERY pass (an `active = 0` flip, a changed tier or the venue-scoped two-tier conflict of decision 0140
//! stops the reconnect and says why, but a rows READ that failed only waits); a SCRIPTED bridge's report that
//! its link is gone is acted on at once (the IBKR bridge sends it at its stream's death; the probes are the fallback);
//! a rebuild over orders the daemon never saw finish HOLDS the session (the rebuilt bridge is blind to
//! them: W14c); what a rebuilt adapter pushes at connect reaches the first lease; a stop does not wait for
//! a venue login; a LIVE rebuild asks the rows again right before the start; a refused restore backs off;
//! a retired session is never revived.
#![cfg(feature = "trade")]

use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, table};

use vike_execution::EventSender;
use vike_execution::recon::ReconcileClient;
use vike_gatewayhub::budget::ledger::Budget;
use vike_gatewayhub::session::reconnect::VenueLinkReconnectSchedule;
use vike_gatewayhub::testkit::trade::{
    ExecutionCall, ScriptedStart, SocketlessHub, TradeCall, TradeLaneScript,
};
use vike_gatewayhub::trade::adapters::link_watch::{TierNow, VenueLinkWatch};
use vike_gatewayhub::trade::lane::{
    AdapterRefusal, StartedAdapter, TradeLane, VenueLinkWatchSource,
};
use vike_gatewayhub::trade::lease::{TradeLeaseHold, TradeLeaseHoldFlow, TradeLeaseHoldNext};
use vike_gatewayhub::trade::session::{
    AccountSessions, TradeLeaseOpenAcceptance, TradeLeaseOpenRefusal, TradeLeaseOpenRequest,
};
use vike_gatewayhub_client::proto::{
    AdapterReply, AdapterStart, ArmingTableWire, DetachPhase, PreflightAnswer, PreflightStep,
    TradeBye, TradeDown, TradeUp,
};
use vike_gatewayhub_client::refusals::RefusalGatewayhubTradeId;
use vike_ibkr::gateway_watch::{GATEWAY_NOT_LOGGED_IN, IbkrGateway};
use vike_model::ArmingBlock;
use vike_model::EventRingCursor;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::{CancelCause, Event, OrderAccepted, OrderCanceled};
use vike_model::{AccountTier, OrderRequest};
use vike_venues::IbkrBackend;

use vike_gatewayhub::testkit::trade_rig;

use trade_rig::{hub_config, start_args};
use vike_gatewayhub::testkit::fixtures::partial_fill;
use vike_log::poll::wait_until;

const WAIT: Duration = Duration::from_secs(8);

/// The wait for a REBUILT adapter in the shared setups (`rebuilt`, `rebuilt_at`): a loss, a probe, the restore and
/// the start behind it, on a box running at many times its core count (CI's runners: load ~160). Condition-based,
/// so a quiet box never waits it out.
const REBUILD_WAIT: Duration = Duration::from_secs(30);

/// A probe every 20 ms, the first failed restore waits 40 ms, growing to 160 ms.
const FAST: VenueLinkReconnectSchedule = VenueLinkReconnectSchedule {
    probe_every: Duration::from_millis(20),
    first_wait: Duration::from_millis(40),
    max_wait: Duration::from_millis(160),
    probation: Duration::ZERO,
};

/// A probe every 30 s: a loss that is acted on inside the test's wait was NOT found by the probe.
const SLOW: VenueLinkReconnectSchedule = VenueLinkReconnectSchedule {
    probe_every: Duration::from_secs(30),
    first_wait: Duration::from_millis(40),
    max_wait: Duration::from_millis(160),
    probation: Duration::ZERO,
};

// ---- the fake gateway ----------------------------------------------------------------------------------

/// A loopback listener standing in for IB Gateway's API port. Closing it is the daily logoff.
///
/// The listener stays BOUND for the fake's whole life and `open` is the gateway's state, which
/// [`FakeGatewayWatch`] reads in place of the port's answer. It used to be dropped at the logoff and
/// re-bound at the return, and a loaded box takes the freed number: another test's listener or an
/// ephemeral client port (`127.0.0.1:0` is every neighbour's bind) holds it, and `reopen` waited on a
/// stranger for as long as the stranger lived. MEASURED 2026-10-18 on a the latency box lane, 30 parallel runs of
/// this file: 1 re-bind in 780 found its port taken, for 2.9 s, which is the test's whole 8 s `WAIT` on
/// a longer-lived neighbour. Nothing reads the closed gateway through the socket, so nothing is lost.
///
/// A gateway that is up ACCEPTS ([`Self::accept_pending`]). A listener nobody accepts from keeps every probe's
/// connection in its accept queue, which holds 129 (the std backlog of 128, plus one), and the kernel then drops
/// the next SYN: every later connect hangs to the probe's 1 s timeout and reads as a gateway that is gone. The
/// re-bind at each logoff had hidden that (a fresh listener, an empty queue); a listener kept for the fake's life
/// meets it, because `FAST`'s probe every 20 ms fills the queue in 2.6 s, which a rig that reaches its loss
/// after 3 s outlasts. MEASURED 2026-10-18 on a the latency box lane: the real-client rigs of `real_bridge` answered 129
/// probes and then every connect timed out, so the gateway that came back was never found.
struct FakeGateway {
    port: u16,
    listener: TcpListener,
    open: AtomicBool,
}

impl FakeGateway {
    fn start() -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
        listener.set_nonblocking(true).expect("a non-blocking listener");
        let port = listener.local_addr().expect("the port").port();
        Arc::new(Self { port, listener, open: AtomicBool::new(true) })
    }

    /// Accept, and drop at once, every connection waiting: what a gateway that is up does with a probe.
    fn accept_pending(&self) {
        while self.listener.accept().is_ok() {}
    }

    fn close(&self) {
        self.open.store(false, Ordering::SeqCst);
    }

    fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst)
    }

    fn reopen(&self) {
        self.open.store(true, Ordering::SeqCst);
    }

    fn gateway(&self) -> IbkrGateway {
        IbkrGateway { backend: IbkrBackend::Socket, host: "127.0.0.1".into(), port: self.port }
    }
}

// ---- the account rows ----------------------------------------------------------------------------------

type RowsAnswer = Result<AccountTier, ArmingBlock>;
/// A scripted answer: given the read's index.
type RowsScript = Box<dyn Fn(usize) -> RowsAnswer + Send>;

/// What the account table says RIGHT NOW, and how often it was read.
struct Rows {
    now: Mutex<RowsAnswer>,
    /// When set, answers instead of `now` (it is given the read's index).
    script: Mutex<Option<RowsScript>>,
    reads: AtomicUsize,
}

impl Rows {
    fn new(now: RowsAnswer) -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(now),
            script: Mutex::new(None),
            reads: AtomicUsize::new(0),
        })
    }

    fn set(&self, now: RowsAnswer) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = now;
    }

    fn scripted(&self, answer: impl Fn(usize) -> RowsAnswer + Send + 'static) {
        *self.script.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(answer));
    }

    /// Back to `now`: the script is dropped.
    fn unscript(&self) {
        *self.script.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// From the NEXT read on the table says `answer`, and the gateway comes BACK inside that very read.
    ///
    /// The loss, the rows and the gateway's return are then ordered by the supervisor's own reads and not
    /// by the test's clock: the pass that learns the rows now say no is the one that finds the gateway
    /// reachable, so a supervisor that ignored the verdict would restore (a test that set the rows and
    /// reopened the gateway from its own thread left a window between the pass's read of the rows and its
    /// probe of the port, which a loaded box stretched until the old answer and the new gateway met).
    fn answer_with_the_gateway_back(&self, gw: &Arc<FakeGateway>, answer: RowsAnswer) {
        let gw = Arc::clone(gw);
        let back = AtomicBool::new(false);
        self.scripted(move |_| {
            if !back.swap(true, Ordering::SeqCst) {
                gw.reopen();
            }
            answer
        });
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn tier_now(self: &Arc<Self>) -> TierNow {
        let rows = Arc::clone(self);
        Box::new(move || {
            let n = rows.reads.fetch_add(1, Ordering::SeqCst);
            if let Some(script) =
                rows.script.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
            {
                return script(n);
            }
            *rows.now.lock().unwrap_or_else(PoisonError::into_inner)
        })
    }
}

/// The REAL [`VenueLinkWatch`] over the real [`IbkrGateway`], except that a gateway the test has CLOSED is unreachable whatever the port says.
///
/// A closed [`FakeGateway`] keeps its listener (see there), so its port still answers a connect: the verdict is
/// the fake's own state, taken before the probe (a closed gateway is not probed) and again after it (a gateway
/// closed meanwhile is down). An open gateway is still probed over a real socket, and accepts the probe.
struct FakeGatewayWatch {
    gw: Arc<FakeGateway>,
    real: VenueLinkWatch,
}

impl VenueLinkWatchSource for FakeGatewayWatch {
    fn reachable(&self) -> Result<(), String> {
        let closed = || Err("the fake gateway is closed".to_string());
        if !self.gw.is_open() {
            return closed();
        }
        let probe = self.real.reachable();
        self.gw.accept_pending();
        if self.gw.is_open() { probe } else { closed() }
    }

    fn tier_now(&self) -> Result<AccountTier, ArmingBlock> {
        self.real.tier_now()
    }

    fn schedule(&self) -> VenueLinkReconnectSchedule {
        self.real.schedule()
    }

    fn not_ready_words(&self) -> String {
        self.real.not_ready_words()
    }
}

fn watch_on(
    gw: &Arc<FakeGateway>,
    rows: &Arc<Rows>,
    schedule: VenueLinkReconnectSchedule,
) -> Arc<dyn VenueLinkWatchSource> {
    // The words are the probe's own (`IbkrGateway`'s `not_ready_words`), as the production watch's are.
    let real = VenueLinkWatch::new(Box::new(gw.gateway()), rows.tier_now()).with_schedule(schedule);
    Arc::new(FakeGatewayWatch { gw: Arc::clone(gw), real })
}

fn watch(gw: &Arc<FakeGateway>, rows: &Arc<Rows>) -> Arc<dyn VenueLinkWatchSource> {
    watch_on(gw, rows, FAST)
}

// ---- the hub -------------------------------------------------------------------------------------------

fn hub_over(lane: impl TradeLane + 'static) -> SocketlessHub {
    SocketlessHub(AccountSessions::new(Arc::new(lane), hub_config(), Arc::new(Budget::new())))
}

fn request_at(
    client_id: &str,
    tier: AccountTier,
    resume: Option<EventRingCursor>,
) -> TradeLeaseOpenRequest {
    TradeLeaseOpenRequest {
        client_id: client_id.to_string(),
        account: vike_execution::testing::account_key("ibkr"),
        tier,
        resume,
        takeover: false,
        key_id: Some("nk-test".to_string()),
        closer: Arc::new(|| {}),
    }
}

fn request(client_id: &str, resume: Option<EventRingCursor>) -> TradeLeaseOpenRequest {
    request_at(client_id, AccountTier::Demo, resume)
}

fn open(
    hub: &AccountSessions,
    client_id: &str,
    resume: Option<EventRingCursor>,
) -> TradeLeaseOpenAcceptance {
    hub.open(request(client_id, resume)).expect("the open is accepted")
}

/// The words of an open the daemon refused, or a failure naming what happened instead.
fn refusal_text(answer: Result<TradeLeaseOpenAcceptance, TradeLeaseOpenRefusal>) -> String {
    match answer {
        Err(TradeLeaseOpenRefusal::Error(text)) => text,
        Err(other) => panic!("expected a plain refusal with words, got {other:?}"),
        Ok(_) => panic!("the open was accepted"),
    }
}

fn order(order_client_id: &str) -> OrderRequest {
    OrderRequest { venue: vike_model::Venue::Ibkr, ..trade_rig::order(order_client_id) }
}

fn expect_frame(lease: &TradeLeaseHold) -> TradeDown {
    match lease.next(Duration::from_secs(2)) {
        TradeLeaseHoldNext::Frame(frame) => frame,
        other => panic!("expected a frame, got {other:?}"),
    }
}

/// Start the adapter the way a client does and read the answer.
fn start(lease: &Arc<TradeLeaseHold>, rid: u64) -> AdapterReply {
    let (got, reply) = crate::adapter_start(lease, "ibkr", rid, false, Duration::from_secs(2));
    assert_eq!(got, rid);
    reply
}

/// Plays the connection thread of a lease: writes (collects) every frame, ends at the `Bye`, and calls
/// `finish`, the way the server's connection does.
struct Conn {
    frames: Arc<Mutex<Vec<TradeDown>>>,
    thread: JoinHandle<Option<TradeBye>>,
}

impl Conn {
    /// Wait until a reject or advisory whose words ([`reasons`]) contain `needle` was written.
    fn wait_reason(&self, needle: &str) -> bool {
        wait_until(WAIT, || {
            let frames = self.frames.lock().unwrap_or_else(PoisonError::into_inner).clone();
            reasons(&frames).iter().any(|r| r.contains(needle))
        })
    }

    /// Whether the connection has ended (the lease was told `Bye`).
    fn ended(&self) -> bool {
        self.thread.is_finished()
    }

    /// The frames written and the closing `Bye`, once the connection has ended.
    fn join(self) -> std::thread::Result<(Vec<TradeDown>, Option<TradeBye>)> {
        let bye = self.thread.join()?;
        let frames = self.frames.lock().unwrap_or_else(PoisonError::into_inner).clone();
        Ok((frames, bye))
    }
}

fn connection(lease: Arc<TradeLeaseHold>) -> Conn {
    connection_paced(lease, Duration::ZERO)
}

/// [`connection`] whose writer takes `pace` to write each frame (a slow socket).
fn connection_paced(lease: Arc<TradeLeaseHold>, pace: Duration) -> Conn {
    let frames = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&frames);
    let thread = std::thread::spawn(move || {
        loop {
            match lease.next(Duration::from_millis(50)) {
                TradeLeaseHoldNext::Frame(f) => {
                    sink.lock().unwrap_or_else(PoisonError::into_inner).push(f);
                    std::thread::sleep(pace);
                }
                TradeLeaseHoldNext::Bye(b) => {
                    lease.finish();
                    return Some(b);
                }
                TradeLeaseHoldNext::Idle => {}
                TradeLeaseHoldNext::Closed => {
                    lease.finish();
                    return None;
                }
            }
        }
    });
    Conn { frames, thread }
}

fn adapter_up(hub: &AccountSessions) -> bool {
    hub.session_status(vike_execution::testing::account_key("ibkr")).is_some_and(|s| s.adapter_up)
}

/// The words of every terminal reject and advisory in `frames`, read as a screen reads them: the `error` in words
/// (SPEC_NO_TEXT §5: a refusal carries no words of its own), empty for a refusal with no error.
fn reasons(frames: &[TradeDown]) -> Vec<String> {
    let said = |error: &Option<vike_errors::NestedError>| {
        error
            .map(vike_errors::NestedError::written)
            .as_ref()
            .map(|code| vike_errors_table::words_of(vike_errors::HubKey::LOCAL, code))
            .unwrap_or_default()
    };
    frames
        .iter()
        .filter_map(|f| match f {
            TradeDown::Event { event: Event::OrderRejected(r), .. } => Some(said(&r.error)),
            TradeDown::Event { event: Event::OrderCancelRejected(r), .. } => Some(said(&r.error)),
            TradeDown::Event { event: Event::OrderModifyRejected(r), .. } => Some(said(&r.error)),
            _ => None,
        })
        .collect()
}

/// The order client ids of every terminal reject in `frames`.
fn rejected(frames: &[TradeDown]) -> Vec<String> {
    frames
        .iter()
        .filter_map(|f| match f {
            TradeDown::Event { event: Event::OrderRejected(r), .. } => {
                Some(table().render(r.order_client_id).to_string())
            }
            _ => None,
        })
        .collect()
}

/// A running supervised session at `demo`: the gateway up, the lease open and the adapter started.
struct Up {
    gw: Arc<FakeGateway>,
    rows: Arc<Rows>,
    lane: TradeLaneScript,
    hub: SocketlessHub,
    first: TradeLeaseOpenAcceptance,
}

fn up_on(schedule: VenueLinkReconnectSchedule) -> Up {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let lane =
        TradeLaneScript::new(&["ibkr"]).with_link_watch("ibkr", watch_on(&gw, &rows, schedule));
    let hub = hub_over(lane.clone());
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    assert!(adapter_up(&hub));
    Up { gw, rows, lane, hub, first }
}

fn up() -> Up {
    up_on(FAST)
}

#[test]
fn a_closed_gateway_ends_the_lease_at_the_loss_and_the_returning_one_rebuilds_it_in_a_new_epoch() {
    let Up { gw, lane, hub, first, .. } = up();
    let epoch = first.reply.gateway_epoch;
    let a1 = lane.adapter("ibkr", None).expect("the first adapter");
    let conn = connection(Arc::clone(&first.lease));

    // The daily logoff: the port closes.
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)), "the loss is seen");
    assert!(wait_until(WAIT, || a1.is_detached()), "the dead adapter is torn down at once");

    // The platform is told AT THE LOSS (the lease ends, so the client discloses ExecLink down and the
    // strategies' `Disconnected` now), not when the venue is back ~85 s later.
    assert!(
        wait_until(WAIT, || conn.ended()),
        "the lease is ended at the loss, not at the restore"
    );
    assert_eq!(lane.starts(), 1, "nothing was started while the port is closed");

    // A client that redials meanwhile is refused with words (an error it retries on its own schedule,
    // which keeps its link reporting down), and the refusal does not retire the session.
    let text = refusal_text(hub.open(request("tradehub-1", None)));
    assert!(text.contains("re-establishing"), "{text}");
    assert_eq!(hub.sessions(), 1, "a refused open must not retire the session being rebuilt");
    let (_, bye) = conn.join().expect("the connection thread");
    assert_eq!(bye, Some(TradeBye::ServerStopping));

    // The port answers again.
    gw.reopen();
    assert!(wait_until(WAIT, || lane.starts() == 2), "the adapter is rebuilt");
    assert!(wait_until(WAIT, || adapter_up(&hub)));

    // The client redials with the cursor of the old epoch: it is a NEW epoch, answered as no cursor,
    // and a reconcile is owed.
    let second = open(
        &hub,
        "tradehub-1",
        Some(EventRingCursor { gateway_epoch: epoch, sequence: 1, timestamp_ms: 0 }),
    );
    assert_ne!(second.reply.gateway_epoch, epoch, "the rebuilt adapter's events are a new ring");
    let mut saw_gap = false;
    let mut saw_reconcile = false;
    for _ in 0..2 {
        match expect_frame(&second.lease) {
            TradeDown::ReplayUnavailable { .. } => saw_gap = true,
            TradeDown::ReconcileNow { .. } => saw_reconcile = true,
            other => panic!("unexpected first frame {other:?}"),
        }
    }
    assert!(saw_gap && saw_reconcile, "ReplayUnavailable and ReconcileNow lead the new lease");

    // The client's own start finds the rebuilt adapter running: no third start.
    assert!(matches!(start(&second.lease, 8), AdapterReply::Running { .. }));
    assert_eq!(lane.starts(), 2);
    assert_eq!(
        second.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-up") }),
        TradeLeaseHoldFlow::Continue
    );
    let a2 = lane.adapter("ibkr", None).expect("the second adapter");
    assert!(wait_until(WAIT, || a2.submitted().iter().any(|o| o.order_client_id == key("c-up"))));
}

/// After the reconnect gave up, the client redials into the stopped session (the open is accepted: the
/// account's own state is judged by `account_tier`, and a client must be able to start it afresh once the
/// operator re-activates it) and every command it sends is answered with the stop's words.
///
/// No clock orders the steps: the rows turn to `answer` and the gateway returns inside the supervisor's own
/// read of them ([`Rows::answer_with_the_gateway_back`]), and the redial is retried until the daemon accepts
/// it, which it does only once the session has GIVEN UP (it is refused while the session is being brought
/// back). A supervisor that restored instead would have started the adapter again by then.
///
/// ⚠ **The stopped session is on a clock this test does not own: the orphan reaper.** From the moment the
/// supervisor has given up, the session has no adapter, no supervisor and (the lease ended at the loss) no
/// lease, which is what the reaper retires at its next tick (500 ms). A redial that lands after that opens a
/// FRESH session (link up, no adapter), which answers a command "no venue adapter is running" and not with
/// the stop's words: the daemon's right answer for a session that no longer exists, and not the thing under
/// test. MEASURED 2026-10-18 on a the latency box lane at 48 copies of this file at once on two cores: 19 of 145 runs
/// failed in these three tests, every one sampled with that reject (and in a second pass 6 of 48, each one
/// a redial that found a fresh session: the epochs differed). So the redial is made the moment the daemon
/// accepts it (before the first connection is joined), the session it reached is told by its epoch (a fresh
/// session mints its own), and a redial that found a fresh one runs the scenario again.
fn gave_up_then_reopened(answer: RowsAnswer, words: &[&str], reject_needle: &str) {
    const ATTEMPTS: usize = 5;
    for attempt in 1..=ATTEMPTS {
        let Up { gw, rows, lane, hub, first } = up();
        let conn = connection(Arc::clone(&first.lease));
        gw.close();
        assert!(wait_until(WAIT, || !adapter_up(&hub)));
        rows.answer_with_the_gateway_back(&gw, answer);
        let second = redial_until_accepted(&hub, "tradehub-1");
        assert!(wait_until(WAIT, || conn.ended()), "the lease was ended at the loss");
        conn.join().expect("the connection thread");
        if second.reply.gateway_epoch != first.reply.gateway_epoch {
            // The reaper retired the stopped session before the redial: not the session under test.
            assert!(
                attempt < ATTEMPTS,
                "the reaper took the stopped session {ATTEMPTS} times running"
            );
            continue;
        }

        assert_eq!(
            lane.starts(),
            1,
            "no attempt is made once the rows say the account does not run"
        );
        assert!(!adapter_up(&hub));
        let connection2 = connection(Arc::clone(&second.lease));
        assert_eq!(
            second.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-stopped") }),
            TradeLeaseHoldFlow::Continue
        );
        let heard = connection2.wait_reason(reject_needle);
        assert!(
            heard,
            "the stopped session answered the command with the stop's words; frames {:?}, status {:?}, starts {}",
            connection2.frames.lock().unwrap_or_else(PoisonError::into_inner),
            hub.session_status(vike_execution::testing::account_key("ibkr")),
            lane.starts()
        );
        second.lease.close();
        let (frames, _) = connection2.join().expect("the connection thread");
        let said = reasons(&frames);
        assert!(
            said.iter().any(|r| words.iter().all(|w| r.contains(w))),
            "the reject says the reconnect stopped and why: {said:?}"
        );
        return;
    }
}

/// Ask for a lease until the daemon accepts it: a session that is down and still being brought back refuses
/// the open with words, one that has given up (or is up) accepts it.
fn redial_until_accepted(hub: &AccountSessions, client_id: &str) -> TradeLeaseOpenAcceptance {
    let mut opened = None;
    assert!(
        wait_until(WAIT, || {
            opened = hub.open(request(client_id, None)).ok();
            opened.is_some()
        }),
        "the daemon never accepted the redial"
    );
    opened.expect("accepted above")
}

/// A lane that refuses the `refuse`-th starts and delegates the rest, recording when each start was asked.
struct Flaky {
    inner: TradeLaneScript,
    starts: Mutex<Vec<Instant>>,
    refuse: std::ops::RangeInclusive<usize>,
    /// How long every start after the first takes (a login that is slow to answer).
    slow: Duration,
    /// An event the adapter pushes the moment it connects, on every start after the first (a bridge that
    /// replays what it finds at the venue).
    push: Option<Event>,
    /// Whether that adapter also announces `ExecLink{up:true}` the moment it connects (a bridge that learned
    /// the venue at once), before the daemon has installed it.
    announce_learned: bool,
}

impl TradeLane for Flaky {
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
        let n = {
            let mut starts = self.starts.lock().unwrap_or_else(PoisonError::into_inner);
            starts.push(Instant::now());
            starts.len()
        };
        if self.refuse.contains(&n) {
            return Err(AdapterRefusal {
                block: ArmingBlock::AdapterFailed,
                refusal_text: "the gateway is up and not logged in yet".into(),
            });
        }
        if n > 1 {
            std::thread::sleep(self.slow);
            if let Some(event) = &self.push {
                events.blocking_send(event.clone()).expect("the daemon's side is up");
            }
            if self.announce_learned {
                let update: vike_execution::TradeLinkUpdate =
                    serde_json::from_value(serde_json::json!({
                        "route_key": "ibkr", "venue": "ibkr", "up": true, "at_timestamp_ms": 0
                    }))
                    .expect("an TradeLinkUpdate is these four fields");
                events.execution_link(update).expect("the daemon's side is up");
                // Let the forwarder take it BEFORE this start returns and the daemon installs the adapter:
                // the test is about an announcement that beats the install.
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        self.inner.start_adapter(account, tier, start, events, trigger)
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
    fn reconcile_degraded(&self, venue: Venue) -> Option<String> {
        self.inner.reconcile_degraded(venue)
    }
}

#[test]
fn a_restore_the_venue_refuses_is_retried_with_a_growing_wait() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let scripted = TradeLaneScript::new(&["ibkr"]).with_link_watch("ibkr", watch(&gw, &rows));
    // Start 1 is the client's; starts 2 to 4 (the first three restores) are refused; the fifth works.
    let lane = Arc::new(Flaky {
        inner: scripted,
        starts: Mutex::new(Vec::new()),
        refuse: 2..=4,
        slow: Duration::ZERO,
        push: None,
        announce_learned: false,
    });
    let hub = SocketlessHub(AccountSessions::new(
        Arc::clone(&lane) as Arc<dyn TradeLane>,
        hub_config(),
        Arc::new(Budget::new()),
    ));
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let conn = connection(Arc::clone(&first.lease));
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    gw.reopen();
    assert!(wait_until(WAIT, || adapter_up(&hub)), "the fourth restore comes up");
    conn.join().expect("the connection thread");
    let starts = lane.starts.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(starts.len(), 5, "one client start and four restores");
    let gaps: Vec<Duration> = starts.windows(2).skip(1).map(|w| w[1] - w[0]).collect();
    // Waits owed after a refused restore: 40 ms, 80 ms, 160 ms; a pass is 20 ms, so allow its slack.
    assert!(gaps[0] >= Duration::from_millis(35), "{gaps:?}");
    assert!(gaps[1] >= Duration::from_millis(75), "{gaps:?}");
    assert!(gaps[2] >= Duration::from_millis(150), "{gaps:?}");
}

// ---- review of W14: the bridge's own report, the window of the loss, a refused start, a live rebuild ----

/// W14 doubt 1 / review finding 2: a bridge that DISCLOSES its death says its link is gone (`ExecLink{up:false}` on
/// its event lane). The scripted adapter plays it (the real bridge loop sends the same
/// `ExecLink`, `crates/bridges/vike-ibkr/tests/ibkr_lifecycle.rs`). The probe period here is 30 s, so a session
/// that is rebuilt inside the test's wait was found by the REPORT, not by a probe, and the gateway's port never even closed.
#[test]
fn the_bridge_reporting_its_link_down_takes_the_session_down_at_once() {
    vike_log::test_init();
    let Up { lane, hub, first, gw: _gateway, .. } = up_on(SLOW);
    let a1 = lane.adapter("ibkr", None).expect("the first adapter");
    let conn = connection(Arc::clone(&first.lease));
    assert!(a1.emit_execution_link(false), "the bridge discloses its death");
    assert!(wait_until(WAIT, || a1.is_detached()), "the dead adapter is torn down at the report");
    assert!(wait_until(WAIT, || conn.ended()), "and the platform is told: the lease is ended");
    assert!(
        wait_until(WAIT, || lane.starts() == 2 && adapter_up(&hub)),
        "the session is rebuilt, not left for a probe 30 s away"
    );
}

/// A venue event that finishes `order_client_id` (the venue cancelled it).
fn cancelled(order_client_id: &str) -> Event {
    Event::OrderCanceled(OrderCanceled {
        order_client_id: key(order_client_id),
        timestamp: 0,
        error: None,
        cause: CancelCause::Venue,
        filled_qty: None,
    })
}

/// Submit `order_client_id` repeatedly (a fresh order client id per try) until the rebuilt adapter RECEIVES one: the moment the
/// session stopped holding. Returns whether it did within the wait.
fn released(
    lease: &Arc<TradeLeaseHold>,
    adapter: &vike_gatewayhub::testkit::trade::ScriptedAdapter,
) -> bool {
    let mut n = 0u64;
    wait_until(WAIT, || {
        n += 1;
        let _ = lease.handle(TradeUp::Submit {
            command_sequence: 100 + n,
            order: order(&format!("c-try-{n}")),
        });
        std::thread::sleep(Duration::from_millis(40));
        !adapter.submitted().is_empty()
    })
}

/// An `OrderAccepted` that names the venue's order, the shape a bridge states for an order it holds.
fn named_accepted(order_client_id: &str) -> Event {
    Event::OrderAccepted(OrderAccepted {
        order_client_id: key(order_client_id),
        venue_order_id: Some(format!("v-{order_client_id}").into()),
        timestamp: 5,
    })
}

/// **The REAL bridge's exec loop** (over its no-gateway transport double) under the gatewayhub's session.
#[cfg(feature = "ibkr")]
#[path = "ibkr_reconnect/real_bridge.rs"]
mod real_bridge;

// The tests above stay in this file: `crates/vike-bridge-core/tests/link_conformance/sessions.rs`'s
// `IB_SUPERVISED` proofs look for them here. The rest of the suite, by subject:
#[path = "ibkr_reconnect/accounted_ledger.rs"]
mod accounted_ledger;
#[path = "ibkr_reconnect/parked.rs"]
mod parked;
#[path = "ibkr_reconnect/rebuild_hold.rs"]
mod rebuild_hold;
#[path = "ibkr_reconnect/rows_and_restore.rs"]
mod rows_and_restore;
#[path = "ibkr_reconnect/supervision.rs"]
mod supervision;
#[path = "ibkr_reconnect/w14_review.rs"]
mod w14_review;
