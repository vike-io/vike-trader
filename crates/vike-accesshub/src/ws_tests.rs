//! `/v1/ws` over loopback: the origin judged before the upgrade, the pass as the first message (in time, once), a
//! command closed to `backtester` refused with no hub dialled, a request that does not decode answered under its id,
//! the bound on requests waiting, and a progress-framed answer carried frame by frame under its id from a keyed hub
//! that sees the door acting for the pass's user. Row 10.3's real pass check on this route is `e2e_tests.rs`'s.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use serde_json::json;
use tungstenite::client::IntoClientRequest;
use tungstenite::handshake::HandshakeError;
use vike_hub_protocol::access::DeviceKey;
use vike_hub_protocol::frame::{read_frame_raw, write_frame};
use vike_hub_protocol::handshake::HandshakeReply;
use vike_hub_protocol::pass::{Issuer, Pass};
use vike_hub_protocol::plane::{BACKTEST_PLANE_SENTINEL, DATA_PLANE_SENTINEL};
use vike_hub_protocol::slots::DialSlots;

use super::*;
use crate::door::serve;
use crate::pass::PassCheck;

/// The one origin the test door takes.
const ORIGIN: &str = "https://site.example";

/// A pass check whose `/v1/ws` pass is `<user>/<jti>`; anything else is refused as a bad signature.
struct NamePass;

impl PassCheck for NamePass {
    fn has_keys(&self) -> bool {
        true
    }

    fn caller(&self, _: Option<&str>, _: &str) -> Option<Caller> {
        None
    }

    fn ws_pass(&self, pass: &str) -> Result<Pass, RefusalPass> {
        let (sub, jti) = pass.split_once('/').ok_or(RefusalPass::Signature)?;
        let caller = Caller { sub: sub.to_string(), tariff: Some("basic".to_string()) };
        let exp_s = crate::pass::now_s() + 60;
        Ok(Pass { caller, jti: jti.to_string(), exp_s, issuer: Issuer::Site, device: None })
    }
}

/// The door with [`NamePass`] on a loopback port, its `/v1/ws` dialling `backtest` and `datahub` as the door's device.
fn door(backtest: SocketAddr, datahub: SocketAddr, pass_wait: Duration) -> SocketAddr {
    door_with(backtest, datahub, |door| door.with_pass_wait(pass_wait))
}

/// [`door`], the door built by `tweak` before it serves.
fn door_with(
    backtest: SocketAddr,
    datahub: SocketAddr,
    tweak: impl FnOnce(Door) -> Door,
) -> SocketAddr {
    let (device, _) = DeviceKey::generate().expect("the door's device key");
    let slots = Arc::new(DialSlots::new(8));
    let hubs = crate::accesshub_cli::ws_hubs(
        backtest.to_string(),
        datahub.to_string(),
        HubKeys::of_device(device),
        slots,
    );
    let open_server = Box::new(|_: &Caller| -> vike_mcp::Server { unreachable!("no /mcp here") });
    let door =
        tweak(Door::new(Box::new(NamePass), open_server, Some(ORIGIN), None, None).with_ws(hubs));
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("its address");
    let door = Arc::new(door);
    std::thread::spawn(move || serve(&listener, &door, None));
    address
}

/// A port nothing listens on: a test whose request must reach no hub.
fn nowhere() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0").expect("a port").local_addr().expect("its address")
}

/// A page's WebSocket to `door`, its upgrade carrying `origin`: the socket, or the status the door answered.
fn page(door: SocketAddr, origin: Option<&str>) -> Result<WebSocket<TcpStream>, u16> {
    let mut request = format!("ws://{door}{WS_PATH}").into_client_request().expect("a request");
    if let Some(origin) = origin {
        request.headers_mut().insert("Origin", origin.parse().expect("a header"));
    }
    let tcp = TcpStream::connect(door).expect("the door");
    tcp.set_read_timeout(Some(Duration::from_secs(20))).expect("a read timeout");
    match tungstenite::client(request, tcp) {
        Ok((ws, _)) => Ok(ws),
        Err(HandshakeError::Failure(tungstenite::Error::Http(answer))) => {
            Err(answer.status().as_u16())
        }
        Err(e) => panic!("the upgrade failed otherwise: {e}"),
    }
}

/// A page signed in as `alice` under the pass `alice/<jti>`.
fn signed_in(door: SocketAddr, jti: &str) -> WebSocket<TcpStream> {
    let mut ws = page(door, Some(ORIGIN)).expect("upgraded");
    send(&mut ws, &json!({ "pass": format!("alice/{jti}") }));
    ws
}

fn send(ws: &mut WebSocket<TcpStream>, message: &Value) {
    ws.send(Message::text(message.to_string())).expect("sent");
}

/// The next text message, as JSON.
fn next(ws: &mut WebSocket<TcpStream>) -> Value {
    loop {
        match ws.read().expect("a message") {
            Message::Text(text) => {
                return serde_json::from_str(text.as_str()).expect("JSON");
            }
            Message::Close(frame) => panic!("closed: {frame:?}"),
            _ => {}
        }
    }
}

/// The close the door sent: its code and reason.
fn closed(ws: &mut WebSocket<TcpStream>) -> (CloseCode, String) {
    loop {
        match ws.read() {
            Ok(Message::Close(Some(frame))) => return (frame.code, frame.reason.to_string()),
            Ok(Message::Close(None)) => panic!("closed without a reason"),
            Ok(_) => {}
            Err(e) => panic!("no close frame: {e}"),
        }
    }
}

/// A KEYED hub of one plane on loopback, as far as a door needs one: it admits any answer to its nonce, and answers
/// every request with `frames` in turn (none: it never answers).
struct FakeHub {
    addr: SocketAddr,
    /// Each connection's user (the `PersonAuth`'s `user`) and request tag, as it arrives.
    seen: Receiver<(Option<String>, Option<String>)>,
}

fn fake_hub(plane_word: &'static str, proto_version: u32, frames: Vec<Value>) -> FakeHub {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let addr = listener.local_addr().expect("its address");
    let (tx, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let (tx, frames) = (tx.clone(), frames.clone());
            std::thread::spawn(move || {
                let _hello = read_frame_raw(&mut stream).expect("the Hello");
                let features =
                    vec![plane_word.to_string(), "auth".to_string(), "person-auth".to_string()];
                let welcome = HandshakeReply::Welcome {
                    proto_version,
                    features,
                    nonce: Some([7; 32]),
                    catalog: None,
                };
                write_frame(&mut stream, &welcome).expect("the Welcome");
                let auth: Value =
                    serde_json::from_slice(&read_frame_raw(&mut stream).expect("the answer"))
                        .expect("JSON");
                let user = auth["PersonAuth"]["user"].as_str().map(str::to_string);
                let ok = HandshakeReply::AuthOk { scope: Scope::Write, admitted: None };
                write_frame(&mut stream, &ok).expect("AuthOk");
                let request = read_frame_raw(&mut stream).expect("the request");
                let _ = tx.send((user, frame_tag(&request)));
                if frames.is_empty() {
                    let _ = read_frame_raw(&mut stream); // hold the request unanswered until the door leaves
                }
                for frame in frames {
                    write_frame(&mut stream, &frame).expect("a frame");
                }
            });
        }
    });
    FakeHub { addr, seen }
}

/// **The origin is judged before the upgrade**: none, or one the door does not take, is 403 and no WebSocket; the
/// allowed one is upgraded.
#[test]
fn the_upgrade_needs_an_origin_the_door_takes() {
    let door = door(nowhere(), nowhere(), PASS_WAIT);
    assert_eq!(page(door, None).err(), Some(403), "no Origin");
    assert_eq!(page(door, Some("https://evil.example")).err(), Some(403), "another site");
    assert!(page(door, Some(ORIGIN)).is_ok(), "the site's page");
}

/// **No pass in time closes the connection**, under the refusal's id; so does a first message that is no pass.
#[test]
fn a_connection_without_its_pass_in_time_is_closed() {
    let door = door(nowhere(), nowhere(), Duration::from_millis(200));
    let mut silent = page(door, Some(ORIGIN)).expect("upgraded");
    assert_eq!(closed(&mut silent), (CloseCode::Policy, "accesshub.pass.missing".to_string()));
    let mut chatty = page(door, Some(ORIGIN)).expect("upgraded");
    send(&mut chatty, &json!({ "id": 1, "hub": "datahub", "request": "Ping" }));
    assert_eq!(closed(&mut chatty), (CloseCode::Policy, "accesshub.pass.missing".to_string()));
    let mut forged = page(door, Some(ORIGIN)).expect("upgraded");
    send(&mut forged, &json!({ "pass": "no-slash" }));
    assert_eq!(closed(&mut forged), (CloseCode::Policy, "accesshub.pass.signature".to_string()));
}

/// **A pass is taken once**: the connection it opened is served, and a second connection with the same pass (its
/// `jti`) is closed `accesshub.pass.replayed`.
#[test]
fn a_pass_is_taken_once() {
    let door = door(nowhere(), nowhere(), PASS_WAIT);
    let mut first = signed_in(door, "j-once");
    send(&mut first, &json!({ "id": 1, "hub": "datahub", "request": "ListBackfills" }));
    assert_eq!(next(&mut first)["id"], 1, "the first connection is served");
    let mut again = signed_in(door, "j-once");
    assert_eq!(closed(&mut again), (CloseCode::Policy, "accesshub.pass.replayed".to_string()));
}

/// **A command closed to `backtester` is refused at the door and no hub is dialled**; a request that does not decode
/// is answered under its id; the connection goes on after both; a message with no id closes it.
#[test]
fn a_closed_command_is_refused_with_no_hub_dialled() {
    let datahub = fake_hub(DATA_PLANE_SENTINEL, data::PROTO_VERSION, vec![json!("Pong")]);
    let door = door(nowhere(), datahub.addr, PASS_WAIT);
    let mut ws = signed_in(door, "j-closed");

    let subscribe = json!({ "MarketDataSubscribe": { "specs": [] } });
    send(&mut ws, &json!({ "id": 7, "hub": "datahub", "request": subscribe }));
    let answer = next(&mut ws);
    assert_eq!(answer["id"], 7, "{answer}");
    let refused = &answer["end"]["Refused"];
    assert_eq!(refused["id"], "hub.command.above_role", "{answer}");
    assert!(
        refused["text"].as_str().is_some_and(|t| t.contains("MarketDataSubscribe")),
        "{answer}"
    );

    send(&mut ws, &json!({ "id": 8, "hub": "datahub", "request": { "NoSuchVerb": {} } }));
    let answer = next(&mut ws);
    assert_eq!(
        (&answer["id"], &answer["end"]["Refused"]["id"]),
        (&json!(8), &json!("hub.request.undecodable"))
    );
    send(&mut ws, &json!({ "id": 9, "hub": "tradehub", "request": "Ping" }));
    assert_eq!(next(&mut ws)["end"]["Refused"]["id"], "hub.request.undecodable", "no such hub");
    assert!(datahub.seen.try_recv().is_err(), "no refused request reached a hub");

    send(&mut ws, &json!({ "id": 10, "hub": "datahub", "request": "Ping" }));
    assert_eq!(next(&mut ws), json!({ "id": 10, "end": "Pong" }), "an open one is answered");
    let (user, tag) = datahub.seen.recv().expect("the hub saw it");
    assert_eq!((user.as_deref(), tag.as_deref()), (Some("alice"), Some("Ping")));

    send(&mut ws, &json!({ "hub": "datahub", "request": "Ping" }));
    assert_eq!(closed(&mut ws), (CloseCode::Policy, "accesshub.ws.not_an_envelope".to_string()));
}

/// **A progress-framed answer comes frame by frame under its id**: each progress frame as `reply`, the last frame as
/// `end`; the hub saw the door acting for the pass's user.
#[test]
fn a_progress_framed_answer_comes_frame_by_frame_under_its_id() {
    let progress = |elapsed_ms: u64| json!({ "Progress": { "state": "Running", "elapsed_ms": elapsed_ms, "next_in_ms": 5000 } });
    let answer = json!({ "Quota": { "user": "alice" } });
    let frames = vec![progress(0), progress(5000), answer.clone()];
    let backtest = fake_hub(BACKTEST_PLANE_SENTINEL, backtest::PROTO_VERSION, frames);
    let door = door(backtest.addr, nowhere(), PASS_WAIT);
    let mut ws = signed_in(door, "j-progress");

    let request = json!({ "JobResult": { "job": "j1" } });
    send(&mut ws, &json!({ "id": 42, "hub": "backtesthub", "request": request }));
    assert_eq!(next(&mut ws), json!({ "id": 42, "reply": progress(0) }));
    assert_eq!(next(&mut ws), json!({ "id": 42, "reply": progress(5000) }));
    assert_eq!(next(&mut ws), json!({ "id": 42, "end": answer }));
    let (user, tag) = backtest.seen.recv().expect("the hub saw it");
    assert_eq!((user.as_deref(), tag.as_deref()), (Some("alice"), Some("JobResult")));
}

/// **`ListRuns` with a filter and a sort is taken** (backtest protocol 12, decision 0331: the web Studio's runs list):
/// the door judges it as any open command, it decodes with its kind a number and its sort a name, and the hub's page
/// comes back under its id.
#[test]
fn the_runs_list_with_a_filter_is_taken() {
    let page = json!({ "Runs": { "root": "/srv/runs.db", "total": 0, "page": 0, "page_size": 50, "runs": [] } });
    let backtest = fake_hub(BACKTEST_PLANE_SENTINEL, backtest::PROTO_VERSION, vec![page.clone()]);
    let door = door(backtest.addr, nowhere(), PASS_WAIT);
    let mut ws = signed_in(door, "j-runs");

    let filter = json!({ "strategy_file": "trend/sma.rs", "kind": 2, "tag": "ci" });
    let request =
        json!({ "ListRuns": { "page": 0, "page_size": 50, "filter": filter, "sort": "Return" } });
    send(&mut ws, &json!({ "id": 5, "hub": "backtesthub", "request": request }));
    assert_eq!(next(&mut ws), json!({ "id": 5, "end": page }));
    let (user, tag) = backtest.seen.recv().expect("the hub saw it");
    assert_eq!((user.as_deref(), tag.as_deref()), (Some("alice"), Some("ListRuns")));
}

/// **At most [`IN_FLIGHT`] requests of a connection wait on an answer**: one more is refused `accesshub.ws.busy`
/// under its id, not sent.
#[test]
fn one_request_past_the_bound_is_refused_busy() {
    let backtest = fake_hub(BACKTEST_PLANE_SENTINEL, backtest::PROTO_VERSION, Vec::new());
    let door = door(backtest.addr, nowhere(), PASS_WAIT);
    let mut ws = signed_in(door, "j-busy");
    for id in 1..=IN_FLIGHT {
        send(&mut ws, &json!({ "id": id, "hub": "backtesthub", "request": "Ping" }));
        backtest.seen.recv_timeout(Duration::from_secs(10)).expect("sent to the hub");
    }
    send(&mut ws, &json!({ "id": 99, "hub": "backtesthub", "request": "Ping" }));
    let answer = next(&mut ws);
    assert_eq!(
        (&answer["id"], &answer["end"]["Refused"]["id"]),
        (&json!(99), &json!("accesshub.ws.busy"))
    );
    assert!(
        backtest.seen.recv_timeout(Duration::from_millis(300)).is_err(),
        "the fifth was not sent"
    );
}

/// **A user holds at most [`PER_USER`] live connections**: one more is closed 1013 `accesshub.ws.per_user` once its
/// pass names the user, before anything is dialled, while another user still connects and is served.
#[test]
fn a_user_past_its_live_connections_is_closed_and_another_user_is_served() {
    let door = door(nowhere(), nowhere(), PASS_WAIT);
    let subscribe = json!({ "MarketDataSubscribe": { "specs": [] } });
    let mut live = Vec::new();
    for n in 0..PER_USER {
        let mut ws = signed_in(door, &format!("j-live-{n}"));
        // Answered by the door alone (a closed command), so the connection's place is taken by now.
        send(&mut ws, &json!({ "id": n, "hub": "datahub", "request": subscribe.clone() }));
        assert_eq!(next(&mut ws)["id"], n, "connection {n} is served");
        live.push(ws);
    }
    let mut one_more = signed_in(door, "j-live-more");
    assert_eq!(closed(&mut one_more), (CloseCode::Again, "accesshub.ws.per_user".to_string()));

    let mut bob = page(door, Some(ORIGIN)).expect("upgraded");
    send(&mut bob, &json!({ "pass": "bob/j-bob" }));
    send(&mut bob, &json!({ "id": 99, "hub": "datahub", "request": subscribe }));
    assert_eq!(next(&mut bob)["id"], 99, "another user is served");
}

/// **An idle page is pinged and stays open past the interval; a page that answers no ping is closed** (Cloudflare cuts
/// a WebSocket silent for 100 s, so the door beats every `vike_cloud_tunnel::pump::KEEP_ALIVE`; here every 200 ms, a page
/// gone 300 ms after an unanswered ping). The reading page (tungstenite answers each ping as it reads) sees several
/// pings in 1.5 s, no close, and its next request answered; a page that reads nothing for a second is closed
/// `accesshub.ws.no_pong`.
#[test]
fn an_idle_page_is_pinged_and_stays_open_and_a_silent_one_is_closed() {
    let (every, wait) = (Duration::from_millis(200), Duration::from_millis(300));
    let door = door_with(nowhere(), nowhere(), |door| door.with_heartbeat(every, wait));
    let mut ws = signed_in(door, "j-beat");
    ws.get_ref().set_read_timeout(Some(Duration::from_millis(50))).expect("a read timeout");
    let until = std::time::Instant::now() + Duration::from_millis(1500);
    let mut pings = 0;
    while std::time::Instant::now() < until {
        match ws.read() {
            Ok(Message::Ping(_)) => pings += 1,
            Ok(Message::Close(frame)) => panic!("an idle page was closed: {frame:?}"),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(e) => panic!("the page's connection failed: {e}"),
        }
    }
    assert!(pings >= 3, "{pings} pings in 1.5 s at a 200 ms beat");
    ws.get_ref().set_read_timeout(Some(Duration::from_secs(20))).expect("a read timeout");
    let subscribe = json!({ "MarketDataSubscribe": { "specs": [] } });
    send(&mut ws, &json!({ "id": 1, "hub": "datahub", "request": subscribe }));
    assert_eq!(next(&mut ws)["id"], 1, "the page is still served after the interval");

    // Read raw, so nothing answers a ping on its way: the pings, then the close and its reason, then the end.
    let mut silent = signed_in(door, "j-silent");
    std::thread::sleep(Duration::from_secs(1));
    let mut bytes = Vec::new();
    let _ = std::io::Read::read_to_end(silent.get_mut(), &mut bytes);
    let seen = String::from_utf8_lossy(&bytes);
    assert!(seen.contains("accesshub.ws.no_pong"), "no close for the silent page: {seen:?}");
}
