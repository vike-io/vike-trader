//! End-to-end CONTROL-server tests (headless two-layer plan, Layer 2, PR-12) — loopback only, no
//! creds, no external network, no `polymarket` feature.
//!
//! A real PAPER node ([`vike_tradehub_core::test_support::paper_maker`]) + the real [`vike_tradehub::server`] +
//! [`vike_tradehub::publish`] fan-out are bound on an ephemeral `127.0.0.1:0` port, with a CONTROL key
//! in the [`HubKeys`] and the core's `CommandSink` threaded into `serve`. A `Scope::Write` peer
//! submits/cancels orders over a SEPARATE, NEVER-subscribed request/response connection (a subscribed
//! connection is a one-way push pipe); a separate observe connection verifies the order reaches the
//! pushed snapshot. The paper mount has no feed, so the maker never quotes — the ONLY orders in the
//! book are the operator's, which makes the snapshot assertions deterministic.
//!
//! What is proven:
//! - a `Submit` under `Control` acks (echoing the pre-minted order client id) and appears in a pushed snapshot;
//! - a `Command` is refused (`Error`) when the node has a control key but NO `CommandSink`;
//! - a `Control` auth is denied when the node has no control key (control disabled);
//! - an `Observe`-authenticated peer's `Command` is denied (read-only);
//! - a `Submit` with an EMPTY `order_client_id` is rejected (the idempotency policy) and books nothing;
//! - a duplicate order client id submits exactly ONE order (the second is refused in words once the first is published);
//! - the high-level [`vike_tradehub_client::TradehubControlHandle`] drives a submit end-to-end;
//! - a `Preview` (v3 dry-run) under `Control` returns the gate verdict WITHOUT executing (no order
//!   is booked), is refused for an `Observe` peer, and drives via
//!   [`vike_tradehub_client::preview_command`];
//! - a `Command` carrying an operator/agent RATIONALE (v4) is accepted and that rationale reaches
//!   the AUDIT record — SANITIZED (see [`audit_capture`] below for how the record is observed);
//! - ⚠ each command's outcome is reported for THAT command: a refused command followed by an
//!   accepted one on the SAME handle resolves to a refusal and an acceptance respectively, while
//!   the separate LATCHED `last_error` status view keeps the refusal until it is explicitly
//!   dismissed (`a_refusal_is_not_reported_again_for_the_next_accepted_command`);
//! - an order id read off the NUMBERED observe stream and sent back after a hub restart names that order or none,
//!   never another: the command carries its text (decision 0323);
//! - the operator's RECONCILE verb: `CommandWire::ReconcileConfirm` adopts a held venue position and
//!   drops a phantom local one, Acks, is audited as `"recon_confirm"`, and a preview decides
//!   nothing (`control_roundtrip/reconcile_verbs.rs`);
//! - the STRATEGY verbs (split-plane B4): a wire `UpdateParams` re-tunes a REAL mounted
//!   `SpreadMaker` through the one acceptance path and is audited as `"update_params"`; an
//!   undecodable params payload is refused at the lowering edge; `StrategyStatus` on an
//!   identity-less node is an honest error (the mounted-truth answer lives in
//!   `observe_roundtrip.rs`, whose node publishes an identity block).

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};
use vike_model::Venue;

use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_tradehub::{publish, server};
use vike_tradehub_client::auth;
use vike_tradehub_client::proto::{NODE_PROTO_VERSION, Request, Response};
use vike_tradehub_client::wire::CommandWire;
use vike_tradehub_client::{
    CommandOutcome, TradehubControlHandle, TradehubCoreHandle, preview_command,
};
use vike_tradehub_core::StrategyCorePaper;

use audit_capture::{
    audit_entry_for, audit_entry_for_reconcile_id, audit_entry_with_kind, test_init,
};
use vike_log::poll::wait_until;

const TOKEN: &str = "CONTROL_ROUNDTRIP_TOKEN";
/// Far-future resolution so the A-S horizon is positive (mirrors the vike-tradehub-core offline mount test).
const RESOLUTION_TIMESTAMP: i64 = 3_000_000_000;
const OBSERVE_KEY: &[u8] = b"observe-secret-key-for-control-tests";
const CONTROL_KEY: &[u8] = b"control-secret-key-for-control-tests";
/// Deadline for `TradehubControlHandle::await_outcome` — generous, because it is a deadline and not a
/// sleep (the wait returns the instant that command's reply lands over loopback).
const OUTCOME_WAIT: Duration = Duration::from_secs(5);

/// Observing the AUDIT trail from an integration test.
///
/// `audit::record` emits ONE `tracing::info!` event, and it is emitted on the SERVER's connection
/// thread — so a THREAD-LOCAL capture can never see it. The capture is the process-global one,
/// `vike_log::capture::global`, enabled ONLY for the `vike_tradehub::audit` target; each record is read
/// back as an [`AuditEntry`].
///
/// Every test in this file calls [`test_init`] (in place of `vike_log::test_init`) so the install can
/// never lose the one-global-subscriber race to another test's initializer. The trade is deliberate:
/// this binary's console logging is off, and the audit record — the thing under test — is asserted
/// on directly instead of eyeballed.
mod audit_capture {
    use vike_log::capture::{CapturedEvent, global};

    /// The tracing target `vike_tradehub::audit`'s events carry (the module path).
    const AUDIT_TARGET: &str = "vike_tradehub::audit";

    /// One captured audit record: the command verb, the order-client-id, and the RECORDED rationale
    /// (`None` when the event carried no `reason` field at all).
    #[derive(Debug, Clone, PartialEq)]
    pub struct AuditEntry {
        pub kind: String,
        pub order_client_id: String,
        pub reason: Option<String>,
        /// A `recon_confirm` record's subject (`audit::record_reconcile_confirm`); `None` on every
        /// other verb's record, which carries none of these fields.
        pub reconcile_id: Option<u64>,
        pub reconcile_held: Option<bool>,
        pub reconcile_account: Option<String>,
        pub reconcile_kind: Option<String>,
        pub reconcile_detail: Option<String>,
        /// A `resume_venue` record's subject (`audit::record_resume_venue`): the venue whose
        /// link-dead-man halt was released, and whether the operator forced past a down link.
        pub venue: Option<String>,
        pub force: Option<bool>,
    }

    /// The fields off one audit event. An `Option<&str>` field (`reason`, `reconcile_detail`) is absent
    /// when `None`, so an absent field means the record genuinely carried none.
    fn entry(e: &CapturedEvent) -> AuditEntry {
        let text = |name: &str| e.field(name).map(str::to_string);
        AuditEntry {
            kind: text("kind").unwrap_or_default(),
            order_client_id: text("order_client_id").unwrap_or_default(),
            reason: text("reason"),
            reconcile_id: e.field("reconcile_id").map(|v| v.parse().expect("a recon id is a u64")),
            reconcile_held: e.field("reconcile_held").map(|v| v == "true"),
            reconcile_account: text("reconcile_account"),
            reconcile_kind: text("reconcile_kind"),
            reconcile_detail: text("reconcile_detail"),
            venue: text("venue"),
            force: e.field("force").map(|v| v == "true"),
        }
    }

    /// Install the capture exactly once for this test binary (best-effort by design: a failed
    /// install makes the capture EMPTY, which the audit test then fails on loudly).
    pub fn test_init() {
        global(AUDIT_TARGET);
    }

    /// The first audit entry `matches`, waited on briefly. (`audit::record` runs BEFORE the server
    /// writes its `Ack`, so it is already present by the time a caller has read one — the wait is
    /// belt-and-braces, not a race the assertion depends on.)
    fn first(matches: impl Fn(&AuditEntry) -> bool) -> Option<AuditEntry> {
        for _ in 0..200 {
            if let Some(e) = global(AUDIT_TARGET).iter().map(entry).find(|e| matches(e)) {
                return Some(e);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        None
    }

    /// The audit entry recorded for `order_client_id`.
    pub fn audit_entry_for(order_client_id: &str) -> Option<AuditEntry> {
        first(|e| e.order_client_id == order_client_id)
    }

    /// The audit entry recorded with `kind` — for the ACCOUNT-WIDE verbs, whose order client id is empty by
    /// convention (several tests share the empty order client id, so the verb is the discriminating key for them).
    pub fn audit_entry_with_kind(kind: &str) -> Option<AuditEntry> {
        first(|e| e.kind == kind)
    }

    /// The `recon_confirm` record naming alert `id`: confirms of different ids share the verb, so the
    /// id is the discriminating key.
    pub fn audit_entry_for_reconcile_id(id: u64) -> Option<AuditEntry> {
        first(|e| e.reconcile_id == Some(id))
    }
}

/// A v4 [`Request::Command`] with NO rationale — the shape every pre-v4 caller sent, and what all
/// but the audit test below use.
fn command(cmd: CommandWire) -> Request {
    Request::Command { command: cmd, reason: None }
}

/// Build a PAPER node and start the server over it ([`serve_core`], with `keys` and `with_sink`).
/// Returns the live mount (its `CoreHandle` keeps the core running) and the assigned address.
fn spawn_hub(keys: HubKeys, with_sink: bool) -> (StrategyCorePaper, SocketAddr) {
    // The paper core resolves the PROCESS-WIDE HALT path, so this process's one project is declared
    // first: in a whole-binary run another test's core would otherwise resolve it before the mount test
    // could declare it (`strategy_verbs::declared_strategies`).
    strategy_verbs::declared_strategies();
    let mount = vike_tradehub_core::test_support::paper_maker::paper_maker_core(
        vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
        Venue::Polymarket,
        TOKEN,
        Some(RESOLUTION_TIMESTAMP),
    );
    let addr = serve_core(&mount.handle, keys, with_sink);
    (mount, addr)
}

/// Start the REAL server — the same `serve()` the daemon runs — over `handle`'s published snapshot
/// on an ephemeral loopback port with the given `keys`, and return the assigned address. When
/// `with_sink`, the core's `CommandSink` is threaded into `serve` (control ENABLED); otherwise `None`
/// (control refused per-command).
fn serve_core(handle: &vike_core::CoreHandle, keys: HubKeys, with_sink: bool) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let publisher = publish::spawn(handle.snapshot_cell(), None);
    let commands = if with_sink { Some(handle.command_sink()) } else { None };
    thread::spawn(move || {
        // Default edge limits (no size cap, default 20/s rate) — the caller-owned config seam
        // (audit F13), matching what the daemon resolves with both env knobs unset.
        // No settings source: these suites are about the CONTROL path; the SettingsShow arm
        // answers its honest no-source error (pinned in tests/daemon/settings_show.rs).
        let _ = server::serve(
            listener,
            publisher,
            keys,
            commands,
            server::control::ControlLimitsConfig::default(),
            None,
            // No `AccountAdminSource`: the account capability is an ABSENCE on every box that
            // has not DECLARED a barrier, which is every fixture here and every shipped box today.
            None,
            None,
        );
    });
    addr
}

/// A resting limit far from any market — it stays WORKING (never fills without a feed), so the
/// snapshot deterministically carries exactly the orders we submit.
fn resting_submit(order_client_id: &str) -> CommandWire {
    vike_tradehub_client::test_support::commands::resting_submit(order_client_id, TOKEN)
}

/// Send [`resting_submit`]`(order client id)` as a `Command` on the authed control stream `control` and require
/// the node's `Ack` to echo the pre-minted order client id.
fn submit_acked(control: &mut TcpStream, order_client_id: &str) {
    write_frame(control, &command(resting_submit(order_client_id))).expect("command");
    match read_frame::<_, Response>(control).expect("ack") {
        Response::Ack { order_client_id: acked, .. } => {
            assert_eq!(acked, order_client_id, "the pre-minted order client id is echoed")
        }
        other => panic!("expected Ack{{{order_client_id}}}, got {other:?}"),
    }
}

/// Open a SEPARATE observe connection to `addr` and wait (up to 5 s) until its pushed snapshot
/// holds the order `order_client_id`, failing with `never` otherwise; the observer is returned for the
/// caller's own asserts.
fn observe_order(addr: SocketAddr, order_client_id: &str, never: &str) -> TradehubCoreHandle {
    let observer = TradehubCoreHandle::connect(addr, OBSERVE_KEY).expect("observe connect");
    assert!(
        wait_until(Duration::from_secs(5), || observer
            .snapshot()
            .orders
            .iter()
            .any(|o| Some(o.order_client_id) == named_order(order_client_id))),
        "{never}"
    );
    observer
}

/// **An id the test typed, as the observer's key** (the observe typed-wire spec's §5 O-3): looked up in the reader's
/// one table, never inserted, so an id no frame named names no row (`None`).
fn named_order(text: &str) -> Option<vike_model::orders::client_id::OrderIdKey> {
    vike_tradehub_client::observe_decode::reader_sessions().lookup(text)
}

/// `Hello` -> read the `Welcome` challenge nonce.
fn hello_welcome(stream: &mut TcpStream) -> [u8; 32] {
    write_frame(stream, &HandshakeFrame::Hello { proto_version: NODE_PROTO_VERSION })
        .expect("hello");
    match read_frame::<_, HandshakeReply>(stream).expect("welcome") {
        HandshakeReply::Welcome { nonce: Some(nonce), .. } => nonce,
        other => panic!("expected Welcome, got {other:?}"),
    }
}

/// `Auth` under `scope` signed with `key`, after [`hello_welcome`]; the handshake's answer.
fn auth_reply(
    stream: &mut TcpStream,
    nonce: &[u8; 32],
    key: &[u8],
    scope: Scope,
) -> HandshakeReply {
    let mac = auth::sign(key, nonce, NODE_PROTO_VERSION, scope);
    write_frame(stream, &HandshakeFrame::Auth { scope, mac }).expect("auth");
    read_frame::<_, HandshakeReply>(stream).expect("auth reply")
}

/// Complete the handshake as `Control` and return the authed stream (NOT subscribed — control stays
/// in the request/response loop).
fn control_stream(addr: SocketAddr, key: &[u8]) -> TcpStream {
    let mut stream = TcpStream::connect(addr).expect("connect");
    let nonce = hello_welcome(&mut stream);
    match auth_reply(&mut stream, &nonce, key, Scope::Write) {
        HandshakeReply::AuthOk { scope: Scope::Write, .. } => {}
        other => panic!("expected AuthOk(Control), got {other:?}"),
    }
    stream
}

/// Complete the handshake as `Observe` and return the authed stream (NOT subscribed).
fn observe_stream(addr: SocketAddr, key: &[u8]) -> TcpStream {
    let mut stream = TcpStream::connect(addr).expect("connect");
    let nonce = hello_welcome(&mut stream);
    match auth_reply(&mut stream, &nonce, key, Scope::Read) {
        HandshakeReply::AuthOk { scope: Scope::Read, .. } => {}
        other => panic!("expected AuthOk(Observe), got {other:?}"),
    }
    stream
}

#[test]
fn control_submit_acks_and_appears_in_snapshot() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);

    let mut control = control_stream(addr, CONTROL_KEY);
    submit_acked(&mut control, "c-1");

    // A SEPARATE observe connection: the control-submitted order reaches the pushed snapshot.
    let observer =
        observe_order(addr, "c-1", "the control-submitted order never reached the pushed snapshot");
    let snap = observer.snapshot();
    let ov = snap
        .orders
        .iter()
        .find(|o| Some(o.order_client_id) == named_order("c-1"))
        .expect("order present");
    assert_eq!(ov.symbol, TOKEN, "routed to the mount symbol");
    assert_eq!(ov.side, 1, "side survived the lower + wire round-trip");
}

#[test]
fn control_denied_when_sink_is_none() {
    test_init();
    // Control KEY present (so the Control handshake succeeds) but NO CommandSink threaded in.
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), false);

    let mut control = control_stream(addr, CONTROL_KEY);
    write_frame(&mut control, &command(resting_submit("c-none"))).expect("command");
    match read_frame::<_, Response>(&mut control).expect("response") {
        // The sink-gate short-circuits BEFORE lowering, so nothing reaches the core (no order).
        Response::Error(msg) => assert!(msg.contains("not enabled"), "reason: {msg}"),
        other => panic!("a command with no sink must be Error, got {other:?}"),
    }
}

#[test]
fn control_auth_denied_when_control_key_absent() {
    test_init();
    // Control KEY absent — even with a sink present, the Control handshake is refused FIRST.
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), Vec::new()), true);

    let mut stream = TcpStream::connect(addr).expect("connect");
    let nonce = hello_welcome(&mut stream);
    match auth_reply(&mut stream, &nonce, CONTROL_KEY, Scope::Write) {
        HandshakeReply::AuthDenied { reason } => {
            assert!(reason.contains("control disabled"), "reason: {reason}")
        }
        other => panic!("Control auth with no control key must be AuthDenied, got {other:?}"),
    }
}

#[test]
fn observe_scope_command_is_denied() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);

    // Authenticated as Observe, a Command is refused (read-only) even though control IS enabled.
    let mut stream = observe_stream(addr, OBSERVE_KEY);
    write_frame(&mut stream, &command(CommandWire::Cancel("x".into()))).expect("command");
    match read_frame::<_, Response>(&mut stream).expect("response") {
        Response::AuthDenied { reason } => {
            assert!(reason.contains("read-only"), "reason: {reason}")
        }
        other => panic!("a Command under Observe must be AuthDenied, got {other:?}"),
    }
}

#[test]
fn submit_with_empty_order_client_id_is_rejected() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);

    let mut control = control_stream(addr, CONTROL_KEY);
    // Empty order client id → rejected by the server BEFORE it reaches the core (the idempotency policy).
    write_frame(&mut control, &command(resting_submit(""))).expect("command");
    match read_frame::<_, Response>(&mut control).expect("response") {
        Response::Error(msg) => assert!(msg.contains("order_client_id"), "reason: {msg}"),
        other => panic!("an empty-order-client-id submit must be Error, got {other:?}"),
    }

    // A valid sentinel proves the pipeline still works AND lets us assert exactly-one order (the
    // paper maker never quotes without a feed, so the ONLY orders are the ones we submit).
    submit_acked(&mut control, "sentinel");
    let observer = observe_order(addr, "sentinel", "the sentinel never reached the snapshot");
    assert_eq!(
        observer.snapshot().orders.len(),
        1,
        "the empty-order-client-id submit created NO order — only the sentinel exists"
    );
}

#[test]
fn a_duplicate_order_client_id_is_refused_in_words_once_the_first_order_is_known() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);

    let mut control = control_stream(addr, CONTROL_KEY);
    submit_acked(&mut control, "dup-1");
    // The door judges an order client id against the PUBLISHED orders, so the second send waits until the
    // first order is in the snapshot (the swallow the refusal replaces was a repeat Acked at once).
    let observer = observe_order(addr, "dup-1", "the first order never reached the snapshot");

    write_frame(&mut control, &command(resting_submit("dup-1"))).expect("command");
    match read_frame::<_, Response>(&mut control).expect("answer") {
        Response::Error(msg) => assert!(
            msg.contains("order client id dup-1 is already used by an order"),
            "the refusal names the order client id and why: {msg}"
        ),
        other => panic!("a repeated order client id must be refused in words, got {other:?}"),
    }

    // Settle, then assert the refusal registered nothing: exactly one order for that order client id.
    thread::sleep(Duration::from_millis(200));
    let snap = observer.snapshot();
    assert_eq!(
        snap.orders.iter().filter(|o| Some(o.order_client_id) == named_order("dup-1")).count(),
        1,
        "the refused duplicate did not register a second order"
    );
    assert_eq!(snap.orders.len(), 1, "no other order exists");
}

#[test]
fn remote_control_handle_submits_and_is_observed() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);

    // The high-level client: connects under Control (no subscribe), sends over its worker thread.
    let control =
        TradehubControlHandle::connect(addr, CONTROL_KEY).expect("control connect + auth");
    assert!(control.is_connected(), "the worker thread is live right after connect");
    control.try_command(resting_submit("rc-1")).expect("enqueue submit");

    let _observer = observe_order(
        addr,
        "rc-1",
        "the TradehubControlHandle-submitted order never reached the pushed snapshot",
    );
    assert!(control.is_connected(), "still connected after a successful command");
    assert!(control.last_error().is_none(), "a successful submit records no error");
    // Dropping `control` here joins its worker — exercising the Drop wake path (idle `recv` + socket).
}

/// ⚠ **The stale-refusal defect.** A command's outcome must be reported for THAT command and no
/// other.
///
/// The handle's `last_error` LATCHES: it is written when the node replies `Response::Error` and
/// never cleared. While that was the only outcome surface, `vike-trader trade`'s `run_write` and
/// `vike-mcp`'s `Server::execute` polled it after every write — so once ONE command was
/// refused, every later command in the session reported the same refusal, INCLUDING commands the
/// node accepted and executed.
///
/// It points the dangerous way. An operator fat-fingers an oversized order, gets a correct
/// refusal, then types `close-all` — the panic button. The REPL says it was rejected. It ran.
/// They now believe they still hold a position they have closed, or they close it twice.
///
/// The fix gives each command an identity: a send returns a `CommandTicket`, and `await_outcome`
/// resolves THAT ticket. The latch stays exactly as it was for the `vike-app` status strip, which
/// wants a persistent "most recent error" and now has `clear_last_error` as its explicit dismiss —
/// both halves are asserted below, because the point is that they are DIFFERENT questions.
///
/// RED before the fix (`cabb2f17`, the CI box): `left: Some("remote submit requires a pre-minted
/// order_client_id"), right: None` — the accepted command reported the refused one's error.
#[test]
fn a_refusal_is_not_reported_again_for_the_next_accepted_command() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);
    let control =
        TradehubControlHandle::connect(addr, CONTROL_KEY).expect("control connect + auth");

    // 1. A command the node REFUSES — a submit with no pre-minted order client id (the idempotency policy).
    //    It is refused at the server's edge, so it books nothing.
    let refused = control.try_command(resting_submit("")).expect("enqueue the refused submit");
    match control.await_outcome(refused, OUTCOME_WAIT).expect("the node answered the first command")
    {
        CommandOutcome::Refused(refusal) => {
            let msg = refusal.to_string();
            assert!(msg.contains("pre-minted order_client_id"), "the node's own reason: {msg}");
        }
        other => panic!("a submit with no order client id must be refused, got {other:?}"),
    }

    // 2. A command the node ACCEPTS, on the SAME handle, immediately after.
    let accepted = control.try_command(resting_submit("stale-2")).expect("enqueue the good submit");
    let reported_for_the_second = control
        .await_outcome(accepted, OUTCOME_WAIT)
        .expect("the node answered the second command");
    assert_eq!(
        reported_for_the_second,
        CommandOutcome::Accepted { order_client_id: "stale-2".to_string(), notes: Vec::new() },
        "the SECOND command was ACCEPTED and EXECUTED by the node — reporting the FIRST command's \
         refusal for it is the stale-refusal defect"
    );

    // …and it really did execute: the order reaches the core and a pushed snapshot, while the
    // refused one booked nothing. Without this the assertion above could pass on a node that
    // acked and dropped.
    let observer =
        observe_order(addr, "stale-2", "the accepted submit must actually reach the core");
    assert_eq!(observer.snapshot().orders.len(), 1, "the refused submit booked nothing");

    // 3. The GUI's LATCHED view is deliberately UNCHANGED — it still carries the refusal after the
    //    accepted command, because a status strip must not lose an error between repaints. That is
    //    exactly why it could never be the per-command answer, and why the fix added a ticket
    //    rather than making this accessor consuming.
    assert_eq!(
        control.last_error().as_deref(),
        Some(
            "error [tradehub.command.submit.order_client_id_missing]: remote submit requires a \
             pre-minted order_client_id"
        ),
        "the status-strip latch keeps the most recent refusal, under its id"
    );
    control.clear_last_error();
    assert_eq!(
        control.last_error(),
        None,
        "…and the explicit dismiss is the only thing clearing it"
    );
}

#[test]
fn preview_returns_verdict_without_executing() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);

    // On ONE control connection (FIFO into the core), Preview a command, then submit a real
    // sentinel. Since Preview never touches the core, only the sentinel is ever booked — proving the
    // dry-run executed nothing.
    let mut control = control_stream(addr, CONTROL_KEY);
    write_frame(&mut control, &Request::Preview(resting_submit("pv-1"))).expect("preview");
    match read_frame::<_, Response>(&mut control).expect("preview reply") {
        Response::Preview { accepted, reason, .. } => {
            assert!(accepted, "a valid, within-limits submit previews as accepted");
            assert_eq!(reason, None, "an accepted verdict carries no reason");
        }
        other => panic!("expected Preview, got {other:?}"),
    }
    submit_acked(&mut control, "sentinel");

    let observer = observe_order(addr, "sentinel", "the sentinel never reached the snapshot");
    let snap = observer.snapshot();
    assert!(
        !snap.orders.iter().any(|o| Some(o.order_client_id) == named_order("pv-1")),
        "the previewed command must NOT have been booked"
    );
    assert_eq!(snap.orders.len(), 1, "only the sentinel exists — the preview executed nothing");
}

#[test]
fn preview_under_observe_is_denied() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);

    // An Observe peer may not Preview a command (same scope gate as `Command`).
    let mut stream = observe_stream(addr, OBSERVE_KEY);
    write_frame(&mut stream, &Request::Preview(CommandWire::Cancel("x".into()))).expect("preview");
    match read_frame::<_, Response>(&mut stream).expect("response") {
        Response::AuthDenied { reason } => {
            assert!(reason.contains("read-only"), "reason: {reason}")
        }
        other => panic!("a Preview under Observe must be AuthDenied, got {other:?}"),
    }
}

#[test]
fn preview_command_helper_returns_accepted_and_books_nothing() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);

    // The high-level standalone helper: a fresh short-lived Control connection, one Preview, verdict.
    let (accepted, reason, _) =
        preview_command(addr, CONTROL_KEY, &resting_submit("helper-pv")).expect("preview_command");
    assert!(accepted, "a valid submit previews as accepted");
    assert_eq!(reason, None);

    // Nothing was executed: a fresh observer sees an empty order book (the paper maker never quotes).
    let observer = TradehubCoreHandle::connect(addr, OBSERVE_KEY).expect("observe connect");
    // Give any (erroneous) fold a chance to land, then assert the book stayed empty.
    thread::sleep(Duration::from_millis(200));
    assert!(observer.snapshot().orders.is_empty(), "preview_command must not book any order");

    // A wrong control key makes the helper's handshake fail with AccessDenied.
    let err = preview_command(addr, b"wrong-key", &resting_submit("nope"))
        .expect_err("wrong key must deny");
    assert!(matches!(err, vike_hub_protocol::call::HubCallError::AccessDenied(_)), "{err:?}");
}

/// The v4 acceptance test: a rationale supplied with a command REACHES the audit record, SANITIZED —
/// and one supplied with nothing records no rationale at all. The dirty input is the log-injection
/// shape the sanitizer exists to defeat (a newline plus an audit-shaped forged JSON object, a tab and
/// a NUL): what lands in the trail must be one flat line with the payload text intact but every
/// control character gone.
#[test]
fn a_command_rationale_reaches_the_audit_record_sanitized() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);
    let mut control = control_stream(addr, CONTROL_KEY);

    let dirty = "flat before CPI\n{\"kind\":\"forged\",\"order_client_id\":\"evil\"}\ttail\u{0}end";
    write_frame(
        &mut control,
        &Request::Command { command: resting_submit("why-1"), reason: Some(dirty.to_string()) },
    )
    .expect("command");
    match read_frame::<_, Response>(&mut control).expect("ack") {
        Response::Ack { order_client_id, .. } => {
            assert_eq!(order_client_id, "why-1", "a rationale does not change the order client id")
        }
        other => panic!("expected Ack{{why-1}}, got {other:?}"),
    }

    let entry = audit_entry_for("why-1").expect("the accepted command produced an audit record");
    assert_eq!(entry.kind, "submit", "the verb is still recorded");
    let recorded = entry.reason.expect("the audit record carries the rationale");
    assert_eq!(
        recorded, "flat before CPI{\"kind\":\"forged\",\"order_client_id\":\"evil\"}tailend",
        "the payload text survives; every control character is stripped"
    );
    assert!(
        !recorded.contains('\n') && !recorded.contains('\r') && !recorded.contains('\t'),
        "no control character reaches the structured audit line: {recorded:?}"
    );

    // …and a command with NO rationale records none (byte-identical to the pre-v4 audit line).
    submit_acked(&mut control, "why-none");
    let entry = audit_entry_for("why-none").expect("audit record for the reason-less command");
    assert_eq!(entry.reason, None, "an absent rationale logs no `reason` field at all");

    // A whitespace-only rationale is NO rationale — never an empty `reason` field.
    write_frame(
        &mut control,
        &Request::Command {
            command: resting_submit("why-blank"),
            reason: Some("  \n\t ".to_string()),
        },
    )
    .expect("command");
    match read_frame::<_, Response>(&mut control).expect("ack") {
        Response::Ack { order_client_id, .. } => assert_eq!(order_client_id, "why-blank"),
        other => panic!("expected Ack{{why-blank}}, got {other:?}"),
    }
    assert_eq!(
        audit_entry_for("why-blank").expect("audit record").reason,
        None,
        "a blank rationale sanitizes to None, not Some(\"\")"
    );

    // The rationale is AUDIT-ONLY: all three orders booked normally and nothing about them changed.
    let observer = TradehubCoreHandle::connect(addr, OBSERVE_KEY).expect("observe connect");
    assert!(
        wait_until(Duration::from_secs(5), || observer.snapshot().orders.len() == 3),
        "all three rationale-carrying submits must book exactly like a bare one"
    );
}

/// The client-side twin: [`TradehubControlHandle::try_command_with_reason`] carries the rationale over
/// its worker thread into the same audit record, while the unchanged [`TradehubControlHandle::try_command`]
/// signature keeps sending `reason: None` (the GUI observer path, which needed no change at v4).
#[test]
fn remote_control_handle_carries_a_reason_and_the_bare_call_carries_none() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);

    let control =
        TradehubControlHandle::connect(addr, CONTROL_KEY).expect("control connect + auth");
    control
        .try_command_with_reason(resting_submit("rc-why"), Some("agent: mean-revert entry".into()))
        .expect("enqueue submit with a reason");
    control.try_command(resting_submit("rc-bare")).expect("enqueue submit with no reason");

    assert_eq!(
        audit_entry_for("rc-why").expect("audit record").reason.as_deref(),
        Some("agent: mean-revert entry")
    );
    assert_eq!(audit_entry_for("rc-bare").expect("audit record").reason, None);
    assert!(control.last_error().is_none(), "both submits were accepted");
}

#[cfg(test)]
/// The operator's PER-VENUE RESUME over the real wire (decision 0180): a venue the node runs is Acked
/// (the core's verdict is its own WARN, a paper node holds no link dead-man to release), the audit
/// line names the VENUE, the override and the rationale, and a venue the node does not run is refused
/// at the edge before the `Ack` with nothing audited for it.
#[test]
fn a_per_venue_resume_is_acked_audited_with_its_venue_and_refused_for_an_unknown_one() {
    test_init();
    let (_mount, addr) = spawn_hub(HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()), true);
    let mut control = control_stream(addr, CONTROL_KEY);
    // The edge's venue gate reads the PUBLISHED roster, and an empty one is "unknown", not a
    // refusal. An idle paper core publishes nothing, so book one order and wait for the snapshot
    // that carries it (and the roster) so the unknown-venue half below is not a race.
    submit_acked(&mut control, "roster-1");
    let observer = observe_order(addr, "roster-1", "the roster never reached the snapshot");
    assert!(!observer.snapshot().venues.is_empty(), "the snapshot carries the engine roster");

    write_frame(
        &mut control,
        &Request::Command {
            command: CommandWire::ResumeVenue { venue: "polymarket".into(), force: true },
            reason: Some("the link is back, per the dashboard".into()),
        },
    )
    .expect("resume");
    match read_frame::<_, Response>(&mut control).expect("ack") {
        Response::Ack { order_client_id, .. } => {
            assert_eq!(order_client_id, "", "account-wide-verb convention")
        }
        other => panic!("a resume of a venue the node runs must be Acked, got {other:?}"),
    }
    let entry = audit_entry_with_kind("resume_venue").expect("the accepted resume was audited");
    assert_eq!(entry.venue.as_deref(), Some("polymarket"), "the line names the venue");
    assert_eq!(entry.force, Some(true), "...and the override");
    assert_eq!(entry.reason.as_deref(), Some("the link is back, per the dashboard"));

    write_frame(
        &mut control,
        &command(CommandWire::ResumeVenue { venue: "nosuchvenue".into(), force: false }),
    )
    .expect("resume of an unknown venue");
    match read_frame::<_, Response>(&mut control).expect("refusal") {
        Response::Error(msg) => assert!(msg.contains("nosuchvenue"), "names the venue: {msg}"),
        other => panic!("a resume of a venue the node does not run must be refused, got {other:?}"),
    }
}

/// **An id read off a NUMBERED frame reaches the same order after a hub restart, or none, never another** (decision
/// 0323; the observe typed-wire spec's §2.8). A numbered observer reads hub A's order `rs-1`: its key crossed as A's
/// numbers and was translated into the reader's one table. Hub A stops; a fresh hub B books `rs-2`. The command the
/// reader sends renders its key back to TEXT (`rs-1`): B refuses it at its door (an id its table never held), or its
/// core finds no order of it, and `rs-2` still rests either way. In this test binary both hubs' cores share the
/// process's test order table, so B's door may know the text and leave the refusal to its core; in production B's
/// table is a new process's and its door refuses it before any Ack.
#[test]
fn an_id_read_off_a_numbered_frame_reaches_the_same_order_after_a_hub_restart_or_none() {
    test_init();
    let keys = || HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec());
    let (hub_a, addr_a) = spawn_hub(keys(), true);
    let mut control = control_stream(addr_a, CONTROL_KEY);
    submit_acked(&mut control, "rs-1");
    let observer = observe_order(addr_a, "rs-1", "rs-1 never reached the numbered frame");
    let read = observer
        .snapshot()
        .orders
        .iter()
        .find(|o| Some(o.order_client_id) == named_order("rs-1"))
        .expect("rs-1 is on the frame")
        .order_client_id;
    // What a command sends: the reader's key rendered through the reader's table, the very text the hub declared.
    let id = vike_tradehub_client::observe_decode::reader_sessions().render(read).to_string();
    assert_eq!(id, "rs-1");
    drop((observer, control, hub_a));

    let (_hub_b, addr_b) = spawn_hub(keys(), true);
    let mut control = control_stream(addr_b, CONTROL_KEY);
    submit_acked(&mut control, "rs-2");
    let observer = observe_order(addr_b, "rs-2", "rs-2 never reached hub B's numbered frame");
    write_frame(&mut control, &command(CommandWire::Cancel(id))).expect("cancel");
    match read_frame::<_, Response>(&mut control).expect("the answer") {
        Response::Error(msg) => {
            assert!(msg.contains("`rs-1` is not in this node's order registry"), "{msg}")
        }
        // The door knew the text (the shared test table): the core's own search finds no order of it.
        Response::Ack { .. } => {}
        other => panic!(
            "a cancel of an id hub B never placed must be refused or found absent, got {other:?}"
        ),
    }
    thread::sleep(Duration::from_millis(300));
    let snap = observer.snapshot();
    assert!(
        snap.orders.iter().all(|o| Some(o.order_client_id) != named_order("rs-1")),
        "hub B holds no rs-1"
    );
    let rs_2 = snap
        .orders
        .iter()
        .find(|o| Some(o.order_client_id) == named_order("rs-2"))
        .expect("rs-2 is on hub B's frame");
    assert!(
        rs_2.status.get().is_some_and(|status| !status.is_terminal()),
        "rs-2 still rests: {}",
        rs_2.status
    );
}

#[path = "control_roundtrip/reconcile_verbs.rs"]
mod reconcile_verbs;
#[path = "control_roundtrip/strategy_verbs.rs"]
mod strategy_verbs;
// The strategy FILES `strategy_verbs` mounts (no strategy is compiled into the daemon).
#[allow(dead_code, clippy::allow_attributes)]
#[path = "../src/test_strategy_files.rs"]
mod strategy_files;
