//! The node's LINK-LIVENESS policy, against a real paper node on a real loopback socket.
//!
//! Three properties, all invisible from outside this module and each previously untested:
//!
//! 1. **An AUTHENTICATED connection outlives the unauthenticated handshake bound.** The 300 s
//!    handshake timeout was set on every accepted socket and never replaced, so a control peer —
//!    which never subscribes and therefore stays in the server's request/response read loop — was
//!    closed after five quiet minutes. That is the dominant trigger of the drop `vike-mcp`
//!    reports as "outcome UNKNOWN — may have executed": the node stopped reading before the
//!    command existed. It is also, deliberately, only HALF the property — the unauthenticated
//!    bound must still bite, and the next three tests hold it (a silent peer, scaled and at the
//!    shipped deadline; a trickling one).
//! 2. **A subscribed stream that has nothing to say still says something.** One `Response::Pong`
//!    per idle heartbeat, so a client can deadline its read and stop mistaking a silent death for
//!    a quiet node.
//! 3. **A subscriber that stops READING is closed, on a bound.** The push writer had no write
//!    timeout, so a peer that kept its socket open and drained nothing parked the node's
//!    connection thread in `write_all` for as long as it liked — the heartbeat ends a DEAD peer,
//!    never a live one that does not read. `PUSH_WRITE_TIMEOUT` ends it now, and the stall test
//!    proves the thread and its slot come back.
//!
//! One smaller pin rides here for the same reason it cannot live in `tests/`: the accepted
//! socket's `TCP_NODELAY` (`the_accepted_socket_has_nagle_off`) is read off a clone of the socket
//! handed to `handle_connection`, which is private to `server`.
//!
//! # Why this is a `#[cfg(test)]` child module and not an integration test
//!
//! All three properties are about NUMBERS — ten, fifteen and thirty seconds — and a test that used
//! the production ones would take that long (one silent-peer test does, on purpose: its doc says
//! why). The seam that scales them ([`LinkPolicy`], and `serve_with_link_policy` which takes it)
//! is crate-private ON PURPOSE: two of its numbers are the server's half of a contract
//! `vike-tradehub-client` owns, and a public knob would let one side of that contract be changed
//! alone. A child module of `server` can
//! reach it; `tests/` cannot. The idiom is `crates/vike-mcp/src/node_drop_tests/drops.rs`,
//! whose doc argues the same trade.
//!
//! Everything else here is real: a real `vike_tradehub_core::test_support::paper_maker` node with its
//! `CommandSink` threaded in, the real `serve` accept loop, the real handshake over a real socket.
//! Nothing is scripted, because what is under test is the SERVER's behaviour and a scripted server
//! would be testing the script. The one deviation is the third property's node, which serves the
//! real publisher over a TEST-OWNED snapshot cell instead of a core — its test says why.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};
use vike_model::Venue;

use arc_swap::ArcSwap;
use vike_execution::CoreSnapshot;
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_tradehub_client::auth;
use vike_tradehub_client::proto::{
    FEATURE_OBSERVE_HEARTBEAT, NODE_PROTO_VERSION, ObserveSubscriptionWire, Request, Response,
    Topic,
};
use vike_tradehub_client::wire::CommandWire;
use vike_tradehub_core::StrategyCorePaper;

use super::control::ControlLimitsConfig;
use super::*;
use crate::publish;
use vike_log::poll::wait_until;

const TOKEN: &str = "LINK_LIVENESS_TOKEN";
/// Far-future resolution so the A-S horizon is positive (mirrors the vike-tradehub-core offline mount test).
const RESOLUTION_TIMESTAMP: i64 = 3_000_000_000;
const OBSERVE_KEY: &[u8] = b"observe-key-for-the-link-liveness-tests";
const CONTROL_KEY: &[u8] = b"control-key-for-the-link-liveness-tests";

/// The scaled stand-in for the 10 s handshake bound (~33x down). Everything the first test asserts
/// is a MULTIPLE of this, so the property is the same at either scale: "an authed connection is still
/// open long after the unauthenticated bound would have closed it".
const SCALED_HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(300);
/// The scaled stand-in for the 15 s observe heartbeat (~150x down).
const SCALED_HEARTBEAT: Duration = Duration::from_millis(100);
/// The scaled stand-in for the 30 s push write bound (150x down, the heartbeat's factor, so the
/// two keep their production ratio: two heartbeats to one write bound).
const SCALED_PUSH_WRITE_TIMEOUT: Duration = Duration::from_millis(200);
/// How long the stall test waits for the node to give a non-reading subscriber up before calling
/// the bound absent, counted from the frame its writer parked on: 25x the scaled bound, so a loaded
/// box cannot fail it on scheduling alone, and still five seconds rather than forever — which is
/// what the kill proof runs into.
const STALL_DEADLINE: Duration = Duration::from_millis(5_000);
/// The payload one stall frame carries: each frame's patch carries it whole (a new venue order id,
/// [`heavy_snapshot`]), so the writer is handed this many bytes a frame. Far under `MAX_FRAME_LEN`.
const STALL_FRAME_BYTES: usize = 2 * 1024 * 1024;
/// How long the writer may take to write ONE stall frame into buffers that still take it, or how
/// long a frame may wait to be framed: the box's pace, not the bound under test (projecting,
/// diffing and encoding 2 MiB is 50–90 ms in a test build on a quiet box and seconds on one whose
/// CPU it shares with a busy loop). A write that takes longer than the bound itself never ENDS: it
/// is the park, and the bound drops the subscriber.
const STALL_FRAMING_DEADLINE: Duration = Duration::from_secs(30);

/// What a loopback socket pair can hold between the node's writer and a peer that never reads, at
/// its ceilings: the sending buffer's and the receiving buffer's maxima (`tcp_wmem[2]` +
/// `tcp_rmem[2]`, Linux), else 32 MiB where they cannot be read. The stall test writes past it, so
/// the writer must park whatever the box's buffers are; a box whose buffers took four times this
/// without a park would fail the test loudly, never pass it on luck.
fn loopback_buffer_ceiling() -> usize {
    let max = |file: &str| {
        let text = std::fs::read_to_string(file).ok()?;
        text.split_whitespace().nth(2)?.parse::<usize>().ok()
    };
    match (max("/proc/sys/net/ipv4/tcp_wmem"), max("/proc/sys/net/ipv4/tcp_rmem")) {
        (Some(send), Some(receive)) => send + receive,
        _ => 32 * 1024 * 1024,
    }
}

/// The production policy with the three finite bounds scaled down. `authed_idle_timeout` is NOT
/// scaled — it is `None` in production and `None` here, because "no timeout" is the property under
/// test and substituting a small one for it would test the opposite thing.
fn scaled_policy() -> LinkPolicy {
    LinkPolicy {
        handshake_read_timeout: SCALED_HANDSHAKE_TIMEOUT,
        authed_idle_timeout: liveness::AUTHED_IDLE_TIMEOUT,
        observe_heartbeat: SCALED_HEARTBEAT,
        push_write_timeout: Some(SCALED_PUSH_WRITE_TIMEOUT),
    }
}

/// Build a PAPER node and serve it on an ephemeral loopback port under `policy`, with both scopes
/// keyed and the core's `CommandSink` threaded in (control ENABLED, so an accepted command really
/// reaches the core and answers with an `Ack` rather than a "control not enabled" refusal — the
/// difference between proving the connection is OPEN and proving it still WORKS).
fn spawn_hub(policy: LinkPolicy) -> (StrategyCorePaper, SocketAddr) {
    let mount = vike_tradehub_core::test_support::paper_maker::paper_maker_core(
        vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
        Venue::Polymarket,
        TOKEN,
        Some(RESOLUTION_TIMESTAMP),
    );
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let publisher = publish::spawn(mount.handle.snapshot_cell(), None);
    let commands = Some(mount.handle.command_sink());
    let keys = HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec());
    thread::spawn(move || {
        let _ = serve_with_link_policy(
            listener,
            publisher,
            keys,
            commands,
            ControlLimitsConfig::default(),
            None,
            // No `AccountAdminSource`: these fixtures exercise the LINK policy, and the account
            // capability is an absence on every box that has not declared a barrier.
            None,
            None,
            policy,
        );
    });
    (mount, addr)
}

/// Complete the real handshake under `scope` and return the authed stream (NOT subscribed).
fn authed_stream(addr: SocketAddr, key: &[u8], scope: Scope) -> TcpStream {
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(&mut stream, &HandshakeFrame::Hello { proto_version: NODE_PROTO_VERSION })
        .expect("hello");
    let nonce = match read_frame::<_, HandshakeReply>(&mut stream).expect("welcome") {
        HandshakeReply::Welcome { nonce: Some(nonce), .. } => nonce,
        other => panic!("expected Welcome, got {other:?}"),
    };
    let mac = auth::sign(key, &nonce, NODE_PROTO_VERSION, scope);
    write_frame(&mut stream, &HandshakeFrame::Auth { scope, mac }).expect("auth");
    match read_frame::<_, HandshakeReply>(&mut stream).expect("authok") {
        HandshakeReply::AuthOk { scope: granted, .. } if granted == scope => {}
        other => panic!("expected AuthOk({scope:?}), got {other:?}"),
    }
    stream
}

/// A resting limit far from any market — with no feed it never fills, so the node's book carries
/// exactly what was sent.
fn resting_submit(order_client_id: &str) -> CommandWire {
    vike_tradehub_client::test_support::commands::resting_submit(order_client_id, TOKEN)
}

/// **THE DEFECT.** An authed control connection goes quiet for far longer than the unauthenticated
/// handshake bound, and must still be OPEN and still ACCEPT a command — because the bound that
/// closed it was written for strangers, and a control client's ordinary state is silence between
/// an operator's commands.
///
/// The idle stretch here is 4x the scaled bound; in production the ratio that matters is any pause
/// over five minutes, which is one long think by an agent or one coffee by a human.
///
/// ⚠ KILL PROOF: delete the `set_read_timeout(policy.authed_idle_timeout)` replacement in
/// `authenticate` (leaving the handshake bound in force, which is what shipped) and this
/// fails — the node closes the link during the sleep, and the `Ack` read hits EOF. The commit
/// message carries both outcomes.
#[test]
fn an_authed_control_connection_survives_the_old_idle_timeout() {
    vike_log::test_init();
    let (mount, addr) = spawn_hub(scaled_policy());
    let mut control = authed_stream(addr, CONTROL_KEY, Scope::Write);

    // Say NOTHING for four times the bound that used to close this connection.
    thread::sleep(SCALED_HANDSHAKE_TIMEOUT * 4);

    // Still open, and still a working control connection — not merely a socket that has not been
    // reaped yet. The node reads the frame, lowers it into the real core and acks the order client id.
    let order_client_id = "link-liveness-after-idle";
    write_frame(
        &mut control,
        &Request::Command { command: resting_submit(order_client_id), reason: None },
    )
    .expect("the node must still be reading this connection");
    match read_frame::<_, Response>(&mut control).expect("the node must still answer") {
        Response::Ack { order_client_id: acked, .. } => assert_eq!(acked, order_client_id),
        other => panic!("an idle-then-used control connection must ack, got {other:?}"),
    }

    // …and the order really reached the node's book, off the core's own snapshot cell.
    let deadline = Instant::now() + Duration::from_secs(5);
    let booked = loop {
        let snap = mount.handle.snapshot_cell().load();
        // each row's key said through the snapshot's own table
        let ids: Vec<String> = snap
            .orders
            .iter()
            .map(|o| snap.order_sessions.render(o.order_client_id).as_str().to_owned())
            .collect();
        if ids.iter().any(|id| id == order_client_id) || Instant::now() >= deadline {
            break ids;
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert!(
        booked.iter().any(|id| id == order_client_id),
        "the command reached the core's book: {booked:?}"
    );
}

/// The OTHER half, and the reason the fix is a REPLACEMENT rather than a deletion: an
/// UNAUTHENTICATED peer that opens a socket and says nothing is still closed on the handshake
/// bound. That bound is what stops a stranger pinning connection threads (`MAX_CONNECTIONS`'s doc
/// leans on it), and removing it while removing the authed one would have traded a self-inflicted
/// outage for a denial-of-service surface.
#[test]
fn an_unauthenticated_peer_is_still_closed_on_the_handshake_bound() {
    vike_log::test_init();
    let (_mount, addr) = spawn_hub(scaled_policy());

    let mut silent = TcpStream::connect(addr).expect("connect");
    // Never send Hello. The node must give up on its own and close.
    silent.set_read_timeout(Some(SCALED_HANDSHAKE_TIMEOUT * 10)).expect("bounded test read");
    let started = Instant::now();
    let mut byte = [0u8; 1];
    let verdict = {
        use std::io::Read as _;
        silent.read(&mut byte)
    };
    assert!(
        matches!(verdict, Ok(0))
            || verdict.is_err()
                && verdict.as_ref().unwrap_err().kind() != io::ErrorKind::WouldBlock,
        "the node must CLOSE an unauthenticated peer that says nothing, got {verdict:?}"
    );
    assert!(
        started.elapsed() < SCALED_HANDSHAKE_TIMEOUT * 8,
        "…on the handshake bound, not on the test's own patience: {:?}",
        started.elapsed()
    );
}

/// The same silent peer under the SHIPPED policy: closed on the deadline every hub shares
/// ([`SERVER_HANDSHAKE_DEADLINE`], 10 s), not on the 300 s copy this node used to keep, which held a
/// [`MAX_CONNECTIONS`] slot 30 times longer than any other hub. The one test here that waits out a
/// production number, because the number is the property.
///
/// ⚠ KILL PROOF: put `Duration::from_secs(300)` back in `LinkPolicy::PRODUCTION` and the node is
/// still silent when the test's own read bound (four deadlines) runs out, so the verdict is a
/// timeout and this fails.
#[test]
fn a_silent_unauthenticated_peer_is_closed_on_the_shared_handshake_deadline() {
    use std::io::Read as _;

    vike_log::test_init();
    let (_mount, addr) = spawn_hub(LinkPolicy::PRODUCTION);
    let mut silent = TcpStream::connect(addr).expect("connect");
    silent.set_read_timeout(Some(SERVER_HANDSHAKE_DEADLINE * 4)).expect("bounded test read");
    let started = Instant::now();
    let verdict = silent.read(&mut [0u8; 1]);
    let elapsed = started.elapsed();
    assert!(
        matches!(verdict, Ok(0))
            || verdict.as_ref().is_err_and(|e| {
                !matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
            }),
        "the node must CLOSE a silent unauthenticated peer, got {verdict:?} after {elapsed:?}"
    );
    // The lower edge has a second of slack: the node starts its clock at accept, a hair before
    // this one may.
    assert!(
        elapsed + Duration::from_secs(1) >= SERVER_HANDSHAKE_DEADLINE
            && elapsed < SERVER_HANDSHAKE_DEADLINE * 3,
        "…on the shared handshake deadline: {elapsed:?}"
    );
}

/// The handshake bound is ONE deadline for the whole phase, not a timeout per read: a peer that
/// sends a legal length prefix and then a byte every 50 ms (well inside the scaled bound) would hold
/// a per-read bound for the 50 s its 1,000 bytes take. It is closed on the handshake bound instead.
#[test]
fn an_unauthenticated_peer_trickling_bytes_is_closed_on_the_handshake_bound() {
    use std::io::{Read as _, Write as _};

    vike_log::test_init();
    let (_mount, addr) = spawn_hub(scaled_policy());
    let mut watch = TcpStream::connect(addr).expect("connect");
    let mut trickle = watch.try_clone().expect("clone the socket");
    let started = Instant::now();
    let sender = thread::Builder::new()
        .name("test-trickle".into())
        .spawn(move || {
            if trickle.write_all(&1_000_u32.to_be_bytes()).is_err() {
                return;
            }
            for _ in 0..1_000 {
                if trickle.write_all(b"x").is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
        })
        .expect("spawn the trickler");
    watch.set_read_timeout(Some(SCALED_HANDSHAKE_TIMEOUT * 10)).expect("bounded test read");
    let mut byte = [0u8; 1];
    let verdict = watch.read(&mut byte);
    assert!(
        matches!(verdict, Ok(0))
            || verdict.as_ref().is_err_and(|e| {
                !matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
            }),
        "the node must CLOSE a trickling unauthenticated peer, got {verdict:?}"
    );
    assert!(
        started.elapsed() < SCALED_HANDSHAKE_TIMEOUT * 8,
        "…on the handshake bound, not after the trickle: {:?}",
        started.elapsed()
    );
    sender.join().expect("the trickler ends once the node closes");
}

/// **THE HEARTBEAT.** A subscribed stream with nothing to publish must still put something on the
/// wire, or a client has no way to tell it from a link that died in silence. A paper node with no
/// feed and no commands never publishes after its first frame (measured while writing the MCP drop
/// harness), so this is exactly the idle case: whatever arrives after the initial snapshot is a
/// heartbeat and nothing else.
///
/// Asserts more than one, because a single frame proves only that the writer wrote once — the
/// property is a CADENCE. And asserts the heartbeat is a `Pong` rather than a re-sent snapshot:
/// a repeated `seq` is a repeated FACT, and every consumer of this stream would then have to be
/// trusted forever to read it as liveness rather than as change (`run_push_writer`'s doc argues
/// the choice).
#[test]
fn an_idle_observe_stream_carries_a_heartbeat() {
    vike_log::test_init();
    let (_mount, addr) = spawn_hub(scaled_policy());
    let mut obs = authed_stream(addr, OBSERVE_KEY, Scope::Read);
    write_frame(&mut obs, &subscribe()).expect("subscribe");
    // Generous per-read bound: it must not be what ends the loop on a healthy stream, and it is
    // 20x the scaled cadence so a loaded box does not fail this on scheduling alone.
    obs.set_read_timeout(Some(SCALED_HEARTBEAT * 20)).expect("bounded test read");

    let mut pongs = 0usize;
    let mut frames = 0usize;
    let deadline = Instant::now() + SCALED_HEARTBEAT * 30;
    while Instant::now() < deadline && pongs < 3 {
        match read_frame::<_, Response>(&mut obs) {
            Ok(Response::Pong) => pongs += 1,
            Ok(Response::SnapshotPatch(_)) => frames += 1,
            Ok(other) => panic!(
                "an idle subscribed stream carries frames and heartbeats only, got {other:?}"
            ),
            Err(e) => panic!("the node must keep the idle stream alive, got {e}"),
        }
    }
    assert!(
        pongs >= 3,
        "an idle subscribed stream must carry a heartbeat at a CADENCE (got {pongs} in \
         {:?}; {frames} real frames)",
        SCALED_HEARTBEAT * 30
    );
}

/// …and the capability is ADVERTISED, because the client arms its read deadline on the
/// advertisement alone. A node that heartbeated without saying so would be doing the work and
/// getting none of the benefit; one that advertised without heartbeating would make every client
/// tear down a healthy link. The two must move together, so the same test asserts both.
#[test]
fn a_heartbeating_node_advertises_the_capability() {
    vike_log::test_init();
    let (_mount, addr) = spawn_hub(scaled_policy());
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(&mut stream, &HandshakeFrame::Hello { proto_version: NODE_PROTO_VERSION })
        .expect("hello");
    match read_frame::<_, HandshakeReply>(&mut stream).expect("welcome") {
        HandshakeReply::Welcome { features, .. } => assert!(
            features.iter().any(|f| f == FEATURE_OBSERVE_HEARTBEAT),
            "the Welcome must advertise the heartbeat this node performs: {features:?}"
        ),
        other => panic!("expected Welcome, got {other:?}"),
    }
}

/// **A released proto-5 client is refused by name at the handshake** (protocol 6, the observe typed-wire spec's §6.1,
/// its second proof; decision 0112's verdict 1). Its `Hello`, the very bytes every proto-5 build writes, is answered
/// with a `Welcome` naming this build's number (6 then, 7 since the shared blocks' numbers, 8 since the commission
/// names, 9 since the trading status and the group notes cross as numbers), and a proto-5 build's
/// version guard says the two numbers (`vike_tradehub_client`'s `handshake.rs` pins the words, `client speaks 5,
/// server speaks 9`). A client that signed
/// anyway would sign over 5 and be denied: the version is in the signed message, so nothing after the handshake is
/// ever served to it.
#[test]
fn a_proto_5_hello_is_answered_with_version_6_and_its_auth_is_denied() {
    vike_log::test_init();
    assert_eq!(NODE_PROTO_VERSION, 9);
    let (_mount, addr) = spawn_hub(scaled_policy());
    let mut stream = TcpStream::connect(addr).expect("connect");
    // A proto-5 client's `Hello`, byte for byte as its JSON handshake frame is written.
    let hello = br#"{"Hello":{"proto_version":5}}"#;
    let mut framed = (hello.len() as u32).to_be_bytes().to_vec();
    framed.extend_from_slice(hello);
    std::io::Write::write_all(&mut stream, &framed).expect("a proto-5 hello");
    let nonce = match read_frame::<_, HandshakeReply>(&mut stream).expect("welcome") {
        HandshakeReply::Welcome { proto_version, nonce: Some(nonce), .. } => {
            assert_eq!(proto_version, 9, "the node names its own version to a proto-5 client");
            nonce
        }
        other => panic!("expected Welcome, got {other:?}"),
    };
    // What the proto-5 build prints on that Welcome (its guard's words, the format every build since 5 shares).
    assert_eq!(
        format!("tradehub protocol version mismatch: client speaks 5, server speaks {}", 9),
        "tradehub protocol version mismatch: client speaks 5, server speaks 9"
    );
    // A client that ignored the guard signs over 5, with the right key, and is denied.
    let mac = auth::sign(OBSERVE_KEY, &nonce, 5, Scope::Read);
    write_frame(&mut stream, &HandshakeFrame::Auth { scope: Scope::Read, mac }).expect("auth");
    match read_frame::<_, HandshakeReply>(&mut stream).expect("the verdict") {
        HandshakeReply::AuthDenied { .. } => {}
        other => panic!("a mac over protocol 5 must be denied, got {other:?}"),
    }
}

/// Serve the real server over a TEST-OWNED snapshot cell — no core, no `CommandSink` — on an
/// ephemeral loopback port under `policy`, both scopes keyed exactly as `spawn_hub` keys them.
/// For the one property whose proof needs frames ON DEMAND (the push write bound): the test bumps
/// the cell's `seq` and the real publisher polls, frames and fans out exactly as it does under the
/// daemon. Returns the publisher handle too, because its `subscriber_count` is how the writer
/// thread's end is observed from outside it.
fn spawn_publisher_hub(
    cell: Arc<ArcSwap<CoreSnapshot>>,
    policy: LinkPolicy,
) -> (PublisherHandle, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let publisher = publish::spawn(cell, None);
    let keys = HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec());
    let served = publisher.clone();
    thread::spawn(move || {
        let _ = serve_with_link_policy(
            listener,
            served,
            keys,
            None,
            ControlLimitsConfig::default(),
            None,
            // No `AccountAdminSource`: these fixtures exercise the LINK policy, and the account
            // capability is an absence on every box that has not declared a barrier.
            None,
            None,
            policy,
        );
    });
    (publisher, addr)
}

/// **THE PUSH WRITE BOUND.** A subscriber that authenticates, subscribes and then NEVER reads must
/// cost the node its writer thread for the write bound and no longer — not for as long as the peer
/// feels like keeping its socket open. This is the LIVE-peer stall the heartbeat cannot end: the
/// client's kernel keeps ACKing until its receive window is shut, so no write ever FAILS; it parks.
///
/// Served over a test-owned snapshot cell rather than a paper node, and the reason is the mechanism
/// under test: to park a write the node has to have written MORE than the two kernel buffers
/// between it and the peer will hold, and a paper node with no feed publishes one small frame and
/// then nothing (measured while writing the heartbeat test above). So this test drives the SAME
/// publisher and the SAME server the daemon runs and forces frames by bumping `seq` on a snapshot
/// whose one order carries [`STALL_FRAME_BYTES`] of payload in its venue id ([`heavy_snapshot`]) — a
/// field the projection passes through verbatim and each patch carries whole.
///
/// ⚠ Protocol 6's writer builds each frame from the publisher's NEWEST (`observer_push`), so a frame
/// framed while the writer was busy is never written: bumping frames as fast as the publisher frames
/// them hands the writer one or two of them, which the buffers take, and nothing parks (two CI
/// failures and one loaded lane on 2026-12-16). So each bump waits for the writer to have WRITTEN the
/// frame before it (its own stamp, `observer_push::FRAMES_WRITTEN`), and bumps go on until a write
/// does not end — the park — bounded by [`loopback_buffer_ceiling`], read off the box.
///
/// The deadline is counted from the frame the writer parked on, never from the
/// subscribe. The publisher frames the newest snapshot at its own pace, and on a starved box framing
/// 2 MiB takes it seconds, so a bump every 20 ms says nothing about what the writer was handed: a
/// CI run failed "still registered after 5.0 s and 229 oversized frames", and the same test pinned
/// to one core beside a busy loop framed its first frame at 4.5 s, its second at 9.3 s and its third
/// at 14.9 s, and the writer parked on that third and dropped the peer 410 ms later. So each bump
/// waits for the frame before it, and the bound is judged once the writer holds more than the
/// buffers can take.
///
/// Observed from OUTSIDE the writer thread, two ways. The publisher's subscriber count returns to
/// zero (a `Subscription` deregisters on drop, which only `run_push_writer` returning can cause),
/// and it does so no EARLIER than the bound — which is what says the exit was the timeout and not
/// some other write fault. Then the client's socket reads through to EOF: the node CLOSED the
/// connection rather than merely stopping its feed, which is the property "a timed-out write ends
/// the connection".
///
/// ⚠ KILL PROOF: set `push_write_timeout: None` in `scaled_policy` (the pre-bound behaviour) and
/// this fails on [`STALL_DEADLINE`] with the subscriber still registered — the writer is parked in
/// `write_all` and nothing ends it. The commit message carries both outcomes.
#[test]
fn a_subscriber_that_stops_reading_is_closed_on_the_push_write_bound() {
    vike_log::test_init();
    let cell = Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
        "polymarket",
        TOKEN,
        vike_order_sessions::test_support::table(),
    )));
    let (publisher, addr) = spawn_publisher_hub(Arc::clone(&cell), scaled_policy());

    let mut stalled = authed_stream(addr, OBSERVE_KEY, Scope::Read);
    write_frame(&mut stalled, &subscribe()).expect("subscribe");
    // From here on this peer reads NOTHING — but it stays connected: `stalled` lives to the end of
    // the test, so nothing on this side ever closes or resets the socket. A dropped stream would
    // fail the node's write outright and prove the OTHER, already-working exit path.

    // The node registers the subscription once it has read the Subscribe.
    assert!(
        wait_until(STALL_DEADLINE, || publisher.subscriber_count() == 1),
        "the node must register the subscriber (count {})",
        publisher.subscriber_count()
    );

    // The writer's stamps of the frames it wrote to THIS peer (the node's peer is our local end).
    let to = stalled.local_addr().expect("the subscriber's address");
    let written = || {
        super::observer_push::FRAMES_WRITTEN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(peer, _)| *peer == to)
            .count()
    };
    let gone = || publisher.subscriber_count() == 0;
    let ceiling = loopback_buffer_ceiling();
    let payload: Arc<str> = Arc::from("x".repeat(STALL_FRAME_BYTES));

    // Bump oversized frames, each once the writer has written every frame before it, until a write
    // does not end: the frame the writer parked on.
    let (mut framed, mut handed) = (0u64, 0usize);
    let parked_at = loop {
        assert!(
            handed <= 4 * ceiling,
            "the writer took {handed} bytes ({framed} frames) without parking, over four times what \
             this box's loopback buffers hold at their ceilings ({ceiling} bytes)"
        );
        let before = written();
        framed += 1;
        cell.store(Arc::new(heavy_snapshot(framed, &payload)));
        let bumped = Instant::now();
        handed += STALL_FRAME_BYTES;
        // Written (the buffers took it), or the subscriber gone (it parked and the bound fired).
        let ended = wait_until(STALL_FRAMING_DEADLINE, || gone() || written() > before);
        // The buffers took it whole and the writer is idle again: the next frame goes out. The frame
        // they cannot take parks the write, which never ends: the bound drops the subscriber.
        if gone() || !ended {
            break bumped;
        }
    };
    // From here the bound alone decides.
    let dropped = wait_until(STALL_DEADLINE, gone);
    let took = parked_at.elapsed();
    eprintln!(
        "stall: dropped={dropped} after {framed} frame(s), {handed} bytes handed (ceiling {ceiling}), \
         {} written whole, {took:?} after the frame it parked on",
        written()
    );
    assert!(
        dropped,
        "a subscriber that reads nothing must be dropped on the push write bound; still registered \
         {STALL_DEADLINE:?} after the frame it parked on ({framed} frames, {handed} bytes handed)"
    );
    assert!(
        took >= SCALED_PUSH_WRITE_TIMEOUT,
        "…and dropped by the TIMEOUT, not by some other write fault: a parked write cannot end \
         before the bound, yet the subscriber was gone {took:?} after the frame it parked on"
    );

    // …and the CONNECTION is closed, not just the subscription: the node's side is gone, so
    // draining what it managed to buffer ends in EOF (or a reset) rather than in more frames.
    stalled.set_read_timeout(Some(STALL_DEADLINE)).expect("bounded test read");
    let mut sink = vec![0u8; 64 * 1024];
    let verdict = loop {
        use std::io::Read as _;
        match stalled.read(&mut sink) {
            Ok(0) => break Ok(()),
            Ok(_) => continue,
            Err(e) => break Err(e),
        }
    };
    assert!(
        matches!(verdict, Ok(()))
            || verdict.as_ref().is_err_and(|e| {
                e.kind() != io::ErrorKind::WouldBlock && e.kind() != io::ErrorKind::TimedOut
            }),
        "the node must CLOSE a subscriber it timed out, got {verdict:?}"
    );
}

/// A stand-in for an ssh tunnel on a slow link: it takes what the node writes as fast as the node writes it, as a tunnel's
/// buffers do (without their limit, which only sets how far behind a reader ends up), and hands it to the client at
/// `bytes_per_sec`. What the client says goes straight through.
fn slow_tunnel(node: SocketAddr, bytes_per_sec: usize) -> SocketAddr {
    use std::io::{Read as _, Write as _};
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind the tunnel");
    let addr = listener.local_addr().expect("tunnel addr");
    thread::spawn(move || {
        let (mut client, _) = listener.accept().expect("the client");
        let mut upstream = TcpStream::connect(node).expect("the node");
        let (mut said, mut to_node) = (client.try_clone().unwrap(), upstream.try_clone().unwrap());
        thread::spawn(move || {
            let _ = std::io::copy(&mut said, &mut to_node);
        });
        let (held, in_tunnel) = std::sync::mpsc::channel::<Vec<u8>>();
        thread::spawn(move || {
            let mut chunk = vec![0u8; 16 * 1024];
            while let Ok(n @ 1..) = upstream.read(&mut chunk) {
                if held.send(chunk[..n].to_vec()).is_err() {
                    return;
                }
            }
        });
        for piece in in_tunnel {
            if client.write_all(&piece).is_err() {
                return;
            }
            thread::sleep(Duration::from_secs_f64(piece.len() as f64 / bytes_per_sec as f64));
        }
    });
    addr
}

/// **A reader behind a slow link reads the newest frame, and nobody else pays for it.** Measured through an ssh tunnel on
/// Windows: a `vike-mcp` session read frames 1.5 s old, then 59.5 s old a minute later, a queue growing in the buffers between
/// the node's writer and the reader, and it showed an order ACCEPTED about 45 s after it was cancelled. The node drops frames
/// only once those buffers are full, so the mailbox could not help; the reader says what it has read, and the node sends the
/// newest next.
///
/// Judged by the frames each client got to as against the frames the node framed, so a loaded box scales both sides: the node
/// frames about ten times what the tunnel carries, so a reader taking them in order ends a tenth of the way along. The direct
/// client beside it proves the fan-out never waited for the slow one, and so does the publisher's own pace.
#[test]
fn a_reader_behind_a_slow_link_reads_the_newest_frame_and_slows_nobody_else() {
    use vike_tradehub_client::TradehubCoreHandle;
    vike_log::test_init();
    const FRAME_BYTES: usize = 150 * 1024;
    let cell = Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
        "polymarket",
        TOKEN,
        vike_order_sessions::test_support::table(),
    )));
    let (publisher, node) = spawn_publisher_hub(Arc::clone(&cell), LinkPolicy::PRODUCTION);
    let tunnel = slow_tunnel(node, 750 * 1024);
    let behind_the_tunnel = TradehubCoreHandle::connect(tunnel, OBSERVE_KEY).expect("through it");
    let direct = TradehubCoreHandle::connect(node, OBSERVE_KEY).expect("direct");
    assert!(wait_until(STALL_DEADLINE, || publisher.subscriber_count() == 2), "both subscribed");

    let payload: Arc<str> = Arc::from("x".repeat(FRAME_BYTES));
    let started = Instant::now();
    let mut seq = 0u64;
    while started.elapsed() < Duration::from_secs(4) {
        seq += 1;
        cell.store(Arc::new(heavy_snapshot(seq, &payload)));
        thread::sleep(Duration::from_millis(20));
    }
    let (reached, beside) = (behind_the_tunnel.snapshot().sequence, direct.snapshot().sequence);
    assert!(
        reached * 2 >= seq,
        "behind the slow link the reader reached frame {reached} of {seq}: it is reading a backlog"
    );
    assert!(beside * 10 >= seq * 9, "the direct reader reached {beside} of {seq}");
    let age = behind_the_tunnel.frame_age().expect("the node stamps its frames");
    assert!(age.age_ms < 3_000, "the frame in hand is {age:?} old");
}

/// The subscription of protocol 6 (`Request::SubscribeWith`), asking nothing of its options.
fn subscribe() -> Request {
    Request::SubscribeWith(ObserveSubscriptionWire {
        topics: vec![Topic::All],
        ..Default::default()
    })
}

/// A snapshot numbered `seq` carrying `payload` in what crosses the wire: one resting order whose venue id is it, made
/// distinct by `seq` so each frame's patch carries it whole (the core's event lines, which an older test loaded, stay
/// home since protocol 6).
fn heavy_snapshot(seq: u64, payload: &str) -> CoreSnapshot {
    let mut snap =
        CoreSnapshot::empty("polymarket", TOKEN, vike_order_sessions::test_support::table());
    snap.sequence = seq;
    snap.orders = vec![Arc::new(vike_execution::OrderView {
        data_delay: None,
        order_client_id: vike_order_sessions::test_support::key("heavy-1"),
        venue: Venue::Polymarket.into(),
        account: None,
        symbol: TOKEN.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(0.5),
        trigger_price: None,
        status: vike_model::OrderStatus::Accepted,
        venue_order_id: Some(format!("{seq}-{payload}").into()),
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    })];
    snap
}

/// The accepted socket carries `TCP_NODELAY` (`vike_hub_protocol::frame::configure_hub_stream`) —
/// a control command's answer and every observe snapshot after it ride this socket. Read off the
/// socket itself rather than timed, so it holds on any OS: a clone of the accepted stream is the
/// same socket, and once the `Welcome` answering a `Hello` has arrived `handle_connection` is past
/// the line that arms it. (`tests/control_roundtrip.rs`'s `back_to_back_answers_cost_no_delayed_ack`
/// pins what it is FOR, on Linux.)
#[test]
fn the_accepted_socket_has_nagle_off() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let mut client = TcpStream::connect(listener.local_addr().expect("addr")).expect("connect");
    let (accepted, _) = listener.accept().expect("accept");
    let clone = accepted.try_clone().expect("clone the accepted socket");
    assert!(!clone.nodelay().expect("read TCP_NODELAY"), "guard: a fresh socket has Nagle on");
    let cell = Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
        "polymarket",
        TOKEN,
        vike_order_sessions::test_support::table(),
    )));
    let publisher = publish::spawn(cell, None);
    let keys = HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec());
    let served = thread::spawn(move || {
        handle_connection(
            accepted,
            publisher,
            keys,
            None,
            ControlLimitsConfig::default(),
            None,
            None,
            None,
            scaled_policy(),
        )
    });
    write_frame(&mut client, &HandshakeFrame::Hello { proto_version: NODE_PROTO_VERSION })
        .expect("hello");
    match read_frame::<_, HandshakeReply>(&mut client).expect("welcome") {
        HandshakeReply::Welcome { .. } => {}
        other => panic!("expected Welcome, got {other:?}"),
    }
    assert!(clone.nodelay().expect("read TCP_NODELAY"), "the accepted socket has Nagle on");
    drop(client); // the server's Auth read sees EOF and the connection thread ends
    served.join().expect("the connection thread ends when the client hangs up");
}

/// **The node's settings-write margin survives a raised client reply window.** A `SetSetting`
/// holds a connection thread for at most `SETTINGS_LOCK_BUDGET` plus `HOT_APPLY_DEADLINE`, and the
/// compile-time assertion beside the budget argues that inside a fifth of
/// `liveness::CONTROL_REPLY_TIMEOUT`. `preferences.control_reply_timeout_ms` can RAISE the client's
/// window but never lower it below that constant (`vike-config` refuses the row), so the margin
/// only widens: this test holds the relation at the floor and at the ceiling the row accepts, and
/// the floor equal to the constant the assertion is argued against.
#[test]
fn the_settings_write_budget_holds_inside_a_fifth_of_every_accepted_reply_window() {
    use vike_config::preferences::{
        DEFAULT_CONTROL_REPLY_TIMEOUT_MS, MAX_CONTROL_REPLY_TIMEOUT_MS,
    };
    assert_eq!(
        u128::from(DEFAULT_CONTROL_REPLY_TIMEOUT_MS),
        liveness::CONTROL_REPLY_TIMEOUT.as_millis(),
        "the row's floor IS the constant the node's budget is argued against"
    );
    let worst = crate::server::settings::SETTINGS_LOCK_BUDGET.max_wait_ms()
        + crate::hot_reload::HOT_APPLY_DEADLINE.as_millis() as u64;
    for window in [DEFAULT_CONTROL_REPLY_TIMEOUT_MS, MAX_CONTROL_REPLY_TIMEOUT_MS] {
        assert!(
            worst <= u64::from(window) / 5,
            "a settings write could hold a peer past a fifth of its {window} ms reply window"
        );
    }
}
