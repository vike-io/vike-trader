//! Section 9: each class of connection counts in its own cap (the cloud plan's row 10.5; `vike_datahub::server`'s
//! `ACCEPT_CAP`). After its handshake a `Scope::Trade` connection (the strategy lane's) counts in the lane's reserve
//! BESIDE the shared `MAX_CONNECTIONS`, every other one in the shared cap and is closed past it, and a connection of the
//! research cloud's door (`vike_hub_protocol::access::acts_for_users`) also in the door's share
//! (`config.accesshub_datahub_slots`), past which its first request is answered `hub.session.share_full`. Before any
//! handshake the accept loop holds `ACCEPT_CAP` raw sockets and drops the next unanswered. A request frame of the door's
//! is held to a named user's cap, one of the box's own `local` user is not.

use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use vike_config::config::DEFAULT_ACCESSHUB_DATAHUB_SLOTS;
use vike_datahub::server::{ACCEPT_CAP, MAX_CONNECTIONS};
use vike_datahub::strat::limits::STRATEGY_LANE_MAX_STREAM_CONNECTIONS;
use vike_datahub::test_support::{eventually, hello};
use vike_hub_protocol::access::{AccessEntry, AccessList, DeviceKey};
use vike_hub_protocol::features::FEATURE_REFUSAL_FRAME;
use vike_hub_protocol::frame::write_frame_raw;
use vike_hub_protocol::limits::NAMED_USER_REQUEST_MAX_LEN;
use vike_hub_protocol::plane::Plane;
use vike_hub_protocol::refusal::RefusalHubLoopId;
use vike_hub_protocol::slots::DialSlots;

/// The strategy lane's key on these servers (no lane is mounted: a `Trade` connection is only counted here).
const TRADE_KEY: &[u8] = b"datahub-class-trade-key";
/// How long a test waits for one answer; under the handshake deadline, so a timeout is never read as a close.
const WAIT: Duration = Duration::from_secs(5);

/// `stream` if the server answers its `Ping` with `Pong` (so it holds its place), `None` if it was closed.
fn pong(mut stream: TcpStream) -> Option<TcpStream> {
    stream.set_read_timeout(Some(WAIT)).ok()?;
    write_frame(&mut stream, &Request::Ping).ok()?;
    matches!(read_frame::<_, Response>(&mut stream), Ok(Response::Pong)).then_some(stream)
}

/// `stream` if the server answers its `Ping` at all (a `Trade` connection is refused a `Read` verb, by a frame).
fn answered(mut stream: TcpStream) -> Option<TcpStream> {
    stream.set_read_timeout(Some(WAIT)).ok()?;
    write_frame(&mut stream, &Request::Ping).ok()?;
    read_frame::<_, Response>(&mut stream).ok().map(|_| stream)
}

/// `authed_stream`, but `None` where the server dropped the socket (the accept cap) or refused it, never a panic.
fn try_authed(addr: SocketAddr, keys: &HubKeys, scope: Scope) -> Option<TcpStream> {
    let mut s = TcpStream::connect(addr).ok()?;
    s.set_read_timeout(Some(WAIT)).ok()?;
    write_frame(&mut s, &HandshakeFrame::Hello { proto_version: PROTO_VERSION }).ok()?;
    let HandshakeReply::Welcome { nonce: Some(nonce), .. } = read_frame(&mut s).ok()? else {
        return None;
    };
    let mac = auth::sign(DATAHUB_DOMAIN, keys.key_for(scope), &nonce, PROTO_VERSION, scope);
    write_frame(&mut s, &HandshakeFrame::Auth { scope, mac }).ok()?;
    matches!(read_frame(&mut s).ok()?, HandshakeReply::AuthOk { .. }).then_some(s)
}

/// The door's row on this server's access list: `server/accesshub` at `backtester`, as `vike-trader backend mint-missing`
/// writes it.
fn door_list(door: &DeviceKey) -> AccessList {
    let row = AccessEntry {
        person: "server".into(),
        device: "accesshub".into(),
        role: "backtester".into(),
        public_key: door.public_key().to_vec(),
        revoked: false,
    };
    let key_id = door.key_id();
    AccessList::new(move |asked| (asked == key_id).then(|| row.clone()))
}

/// A door connection working for `user`, authenticated (its class is judged after the `AuthOk`).
fn door_dial(addr: SocketAddr, door: &DeviceKey, user: &str) -> TcpStream {
    let mut s = TcpStream::connect(addr).expect("connect");
    let nonce = hello(&mut s);
    let frame = HandshakeFrame::PersonAuth {
        key_id: door.key_id(),
        scope: Scope::Read,
        sig: door.sign(DATAHUB_DOMAIN, &nonce, PROTO_VERSION, Scope::Read),
        user: Some(user.to_string()),
        tariff: None,
    };
    write_frame(&mut s, &frame).expect("person auth");
    match read_frame::<_, HandshakeReply>(&mut s).expect("auth answer") {
        HandshakeReply::AuthOk { .. } => s,
        other => panic!("the door working for {user} is admitted: {other:?}"),
    }
}

/// **64 ordinary connections fill the shared cap, and the strategy lane still enters**: the 65th ordinary one is
/// authenticated and then closed without a frame, while all 40 of the lane's are served beside them. A shared place
/// given back is a place again.
#[test]
fn the_strategy_lane_keeps_its_reserve_when_the_shared_cap_is_full() {
    let trade = keys().with_trade(TRADE_KEY.to_vec());
    let addr = spawn(Some(trade.clone()));
    let mut shared: Vec<TcpStream> = (0..MAX_CONNECTIONS)
        .map(|n| {
            pong(authed_stream(addr, &keys(), Scope::Read))
                .unwrap_or_else(|| panic!("ordinary connection {n} was closed"))
        })
        .collect();
    assert!(
        pong(authed_stream(addr, &keys(), Scope::Read)).is_none(),
        "the 65th ordinary connection is closed after its handshake"
    );
    let lane: Vec<TcpStream> = (0..STRATEGY_LANE_MAX_STREAM_CONNECTIONS)
        .map(|n| {
            answered(authed_stream(addr, &trade, Scope::Trade)).unwrap_or_else(|| {
                panic!("lane connection {n} was closed beside a full shared cap")
            })
        })
        .collect();

    // Until the server reads the close, the dropped socket still counts at the accept too (64 + 40 held), so a dial
    // there may be dropped unanswered: the probe takes that as "not yet".
    drop(shared.pop());
    eventually(WAIT, "the shared place comes back", || {
        try_authed(addr, &keys(), Scope::Read).and_then(pong).is_some()
    });
    drop((shared, lane));
}

/// **The door holds its share and no more**: eight door connections are served, the ninth is authenticated and its
/// first request answered `hub.session.share_full` by id, then closed. The share is the door's alone (an ordinary
/// connection still enters), and a door place given back is a place again.
#[test]
fn a_door_connection_past_its_share_is_told_share_full_and_closed() {
    let (door, _) = DeviceKey::generate().expect("a device key");
    let addr = spawn(Some(keys().with_access(door_list(&door))));
    let share = DEFAULT_ACCESSHUB_DATAHUB_SLOTS as usize;
    let mut held: Vec<TcpStream> = (0..share)
        .map(|n| {
            pong(door_dial(addr, &door, &format!("u{n}")))
                .unwrap_or_else(|| panic!("door connection {n} was refused inside its share"))
        })
        .collect();

    let mut past = door_dial(addr, &door, "u99");
    write_frame(
        &mut past,
        &HandshakeFrame::Reads { features: vec![FEATURE_REFUSAL_FRAME.to_string()] },
    )
    .expect("reads");
    past.set_read_timeout(Some(WAIT)).expect("timeout");
    match exchange(&mut past, &Request::Ping) {
        Response::Refused(refusal) => {
            assert_eq!(RefusalHubLoopId::from_word(&refusal.id), Some(RefusalHubLoopId::ShareFull));
            assert!(refusal.text.contains(&format!("its {share} connections")), "{}", refusal.text);
        }
        other => panic!("the door's connection past its share: {other:?}"),
    }
    assert!(read_frame::<_, Response>(&mut past).is_err(), "closed after the refusal");

    assert!(
        pong(authed_stream(addr, &keys(), Scope::Read)).is_some(),
        "the share is the door's: an ordinary connection still enters"
    );
    drop(held.pop());
    eventually(WAIT, "the door's place comes back", || {
        pong(door_dial(addr, &door, "u100")).is_some()
    });
}

/// **The accept loop holds `ACCEPT_CAP` raw sockets, 64 + 40, and drops the next unanswered**: before a handshake
/// says what a socket is, the lane's reserve and the shared cap are one count.
#[test]
fn the_accept_loop_holds_its_cap_of_raw_sockets_and_drops_the_next() {
    assert_eq!(ACCEPT_CAP, MAX_CONNECTIONS + STRATEGY_LANE_MAX_STREAM_CONNECTIONS);
    assert_eq!(ACCEPT_CAP, 104);
    let addr = spawn(Some(keys()));
    let mut raw: Vec<TcpStream> =
        (0..ACCEPT_CAP).map(|_| TcpStream::connect(addr).expect("connect")).collect();
    // The last is held (a `Hello` is answered), and the loop accepts in order, so every one before it is held too.
    let last = raw.last_mut().expect("a socket");
    last.set_read_timeout(Some(WAIT)).expect("timeout");
    hello(last);

    let mut next = TcpStream::connect(addr).expect("the kernel accepts the 105th");
    next.set_read_timeout(Some(WAIT)).expect("timeout");
    let started = Instant::now();
    let _ = write_frame(&mut next, &HandshakeFrame::Hello { proto_version: PROTO_VERSION });
    match next.read(&mut [0u8; 1]) {
        Ok(0) => {}
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
            ) => {}
        other => panic!("the 105th socket is dropped unanswered: {other:?}"),
    }
    assert!(
        started.elapsed() < SERVER_HANDSHAKE_DEADLINE,
        "dropped at the accept, not by the handshake deadline"
    );
    drop(raw);
}

/// A `Ping` padded with JSON whitespace to `len` bytes: a request frame of any length that still decodes.
fn padded_ping(len: usize) -> Vec<u8> {
    let mut body = serde_json::to_vec(&Request::Ping).expect("json");
    body.resize(len, b' ');
    body
}

/// **A request frame is held to its connection's cap** (`vike_hub_protocol::limits::request_frame_cap`): the door working
/// for a research-cloud user is answered a frame at `NAMED_USER_REQUEST_MAX_LEN`, and one byte past it closes the
/// connection unanswered (refused before its body is read); a connection of the box's own `local` user is still
/// answered a 3 MiB frame.
///
/// MUTATION PROOF: read the loop's frames under `MAX_FRAME_LEN` for every user; the door's frame past its cap is then
/// answered `Pong`.
#[test]
fn a_named_users_request_past_its_cap_closes_the_connection_and_local_is_not_capped() {
    let (door, _) = DeviceKey::generate().expect("a device key");
    let addr = spawn(Some(keys().with_access(door_list(&door))));
    let cap = NAMED_USER_REQUEST_MAX_LEN as usize;

    let mut s = door_dial(addr, &door, "u1");
    s.set_read_timeout(Some(WAIT)).expect("timeout");
    s.set_write_timeout(Some(WAIT)).expect("timeout");
    write_frame_raw(&mut s, &padded_ping(cap)).expect("a frame at the cap");
    let at_cap = read_frame::<_, Response>(&mut s);
    assert!(matches!(at_cap, Ok(Response::Pong)), "a frame at the cap is answered: {at_cap:?}");
    // The server may close before the whole body is sent, so the write's own result is not asked.
    let _ = write_frame_raw(&mut s, &padded_ping(cap + 1));
    let past = read_frame::<_, Response>(&mut s);
    assert!(past.is_err(), "closed without an answer: {past:?}");

    let mut local = authed_stream(addr, &keys(), Scope::Read);
    local.set_read_timeout(Some(WAIT)).expect("timeout");
    write_frame_raw(&mut local, &padded_ping(3 * 1024 * 1024)).expect("a big frame");
    let big = read_frame::<_, Response>(&mut local);
    assert!(matches!(big, Ok(Response::Pong)), "the box's own user is not capped: {big:?}");
}

/// **Fifty door sessions through the door's eight dial slots are all served, and the datahub never sees a ninth**:
/// each session dials as its own user under one `DialSlots`, the client side of the share, and the server's side of it
/// refuses none of them.
#[test]
fn fifty_door_sessions_through_eight_dial_slots_are_all_served() {
    let (door, _) = DeviceKey::generate().expect("a device key");
    let addr = spawn(Some(keys().with_access(door_list(&door))));
    let share = DEFAULT_ACCESSHUB_DATAHUB_SLOTS as usize;
    let slots = Arc::new(DialSlots::new(share));
    let most = Arc::new(AtomicUsize::new(0));
    let sessions: Vec<_> = (0..50)
        .map(|n| {
            let keys = HubKeys::of_device(door.clone())
                .acting_for(format!("u{n}"), None)
                .with_dial_slots(Arc::clone(&slots));
            let (slots, most) = (Arc::clone(&slots), Arc::clone(&most));
            thread::spawn(move || {
                let mut client = DatahubClient::connect_authed(addr, &keys, Scope::Read)
                    .unwrap_or_else(|e| panic!("session {n} dials within its wait: {e}"));
                most.fetch_max(slots.held(Plane::Data), Ordering::SeqCst);
                client
                    .ping()
                    .unwrap_or_else(|e| panic!("session {n} is served inside the share: {e}"));
                thread::sleep(Duration::from_millis(20));
            })
        })
        .collect();
    for session in sessions {
        session.join().expect("a session");
    }
    assert!(most.load(Ordering::SeqCst) <= share, "the slots held {}", most.load(Ordering::SeqCst));
    assert_eq!(slots.held(Plane::Data), 0, "every slot came back");
}
