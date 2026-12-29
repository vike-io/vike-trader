use std::net::{Ipv4Addr, TcpListener, TcpStream};

use vike_hub_protocol::access::FEATURE_PERSON_AUTH;
use vike_hub_protocol::auth::FEATURE_AUTH;
use vike_hub_protocol::frame::{read_frame, read_frame_raw, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};

use super::*;

/// The three hubs as a tunnel's connect names them, on ports no hub binds (`hub_port_dial_gate`): only formatted here.
const AT: [&str; 3] = ["localhost:17879", "localhost:17878", "localhost:17880"];

fn admitted() -> HubAnswer {
    HubAnswer::Admitted(None)
}

fn down() -> HubAnswer {
    HubAnswer::NotRunning("Connection refused (os error 111)".into())
}

fn refused() -> HubAnswer {
    HubAnswer::KeyRefused("error [hub.access.denied]: access denied".into())
}

/// **The judge**: the datahub and the backtesthub answering is a connect, with the tradehub's line saying it is not
/// running; no hub answering is not; a hub that refused this device's key is an error whatever the others said; and a
/// hub that answered but not as asked (an older one) still answered.
#[test]
fn one_hub_that_answers_is_a_connect_and_a_refused_key_is_an_error() {
    let node = HubAnswer::Admitted(Some("node a — demo — build b, 1 mount(s)".into()));
    assert_eq!(connect_verdict(&[node.clone(), admitted(), admitted()]), ConnectVerdict::Connected);
    assert_eq!(connect_verdict(&[down(), admitted(), admitted()]), ConnectVerdict::Connected);
    assert_eq!(connect_verdict(&[down(), down(), admitted()]), ConnectVerdict::Connected);
    assert_eq!(connect_verdict(&[down(), down(), down()]), ConnectVerdict::NoHubAnswered);
    assert_eq!(connect_verdict(&[refused(), admitted(), admitted()]), ConnectVerdict::KeyRefused);
    assert_eq!(connect_verdict(&[down(), refused(), down()]), ConnectVerdict::KeyRefused);
    let older = HubAnswer::Answered("an older hub".into());
    assert_eq!(connect_verdict(&[older, down(), down()]), ConnectVerdict::Connected);
}

/// "Not running" and "refused my key" are two answers: a door's refusal is the key's, a dial nobody took or a node still
/// starting is not running, and any other refusal is a hub that answered.
#[test]
fn a_refused_key_and_a_hub_that_is_not_running_are_two_answers() {
    let not_sent =
        HubCallError::NotSent(std::io::Error::from(std::io::ErrorKind::ConnectionRefused));
    assert!(matches!(HubAnswer::of_error(&not_sent), HubAnswer::NotRunning(_)));
    let starting = HubCallError::NotNow { id: None, text: "starting".into(), error: None };
    assert!(matches!(HubAnswer::of_error(&starting), HubAnswer::NotRunning(_)));
    let denied = HubCallError::AccessDenied("tradehub auth denied (Read): access denied".into());
    assert!(matches!(HubAnswer::of_error(&denied), HubAnswer::KeyRefused(_)));
    let no = HubCallError::Refused { id: None, text: "no identity".into(), error: None };
    assert_eq!(HubAnswer::of_error(&no), HubAnswer::Answered("no identity".into()));
}

/// The four cases' lines, word for word: every hub reached; the tradehub not running beside a working backtest hub
/// (trading unavailable, backtests work, and no error); none running; a key refused.
#[test]
fn each_hub_says_one_line() {
    let node = HubAnswer::Admitted(Some("node a — demo — build b, 1 mount(s)".into()));
    assert_eq!(
        hubs_lines(AT, &[node, admitted(), admitted()]),
        [
            "tradehub: node a — demo — build b, 1 mount(s), reached at localhost:17879",
            "datahub: reached at localhost:17878",
            "backtesthub: reached at localhost:17880",
        ]
    );
    assert_eq!(
        hubs_lines(AT, &[down(), admitted(), admitted()])[0],
        "tradehub: not running at localhost:17879 — trading unavailable, backtests work"
    );
    assert_eq!(
        hubs_lines(AT, &[down(), down(), down()]),
        [
            "tradehub: not running at localhost:17879 — trading unavailable",
            "datahub: not running at localhost:17878 — `data` reads wait for one",
            "backtesthub: not running at localhost:17880 — backtests unavailable",
        ]
    );
    assert_eq!(
        hubs_lines(AT, &[refused(), admitted(), admitted()])[0],
        "tradehub: ⚠ refused this device's key at localhost:17879: error [hub.access.denied]: access denied"
    );
}

/// The node's line says what runs, from the frame when there is one and off the mount rows when not; never from
/// `flags.tradehub_live`.
#[test]
fn the_node_line_says_what_runs_and_not_the_switch() {
    use vike_tradehub_client::wire::{HubIdentityWire, MountViewWire, VenueBlockWire};
    let identity = HubIdentityWire {
        name: "node-a".to_string(),
        strategy: "".into(),
        params: String::new(),
        live: false,
        build: "vike-tradehub 0.1.0".into(),
        advertise_addr: String::new(),
        priced_venues: None,
    };
    let mount: MountViewWire = serde_json::from_value(serde_json::json!({
        "strategy": "s", "params": "", "live": true, "tier": "demo",
    }))
    .expect("a mount row");
    let status =
        StrategyStatusWire { identity, effective_params: String::new(), mounts: vec![mount] };
    assert_eq!(
        node_line(&status, None),
        "node node-a — demo — build vike-tradehub 0.1.0, 1 mount(s)"
    );
    let block: VenueBlockWire = serde_json::from_value(serde_json::json!({
        "venue": "bybit", "balance": 0.0, "realized_pnl": 0.0, "commissions_paid": 0.0,
        "funding_paid": 0.0, "equity": 0.0, "unrealized": 0.0, "missing_prices": 0,
        "margin_used": 0.0, "free_buying_power": 0.0, "positions": [], "trading_state": "Active",
        "route_key": "bybit", "tier": "live",
    }))
    .expect("a venue block");
    let mut frame = CoreSnapshotWire::empty();
    frame.sequence = 1;
    frame.venues = vec![block];
    assert_eq!(
        node_line(&status, Some(&frame)),
        "node node-a — LIVE — build vike-tradehub 0.1.0, 1 mount(s)",
        "the frame's engines outrank the mount rows"
    );
}

/// A hub stand-in on its own port: it reads the `Hello`, answers `welcome`, then, when `deny` is set, reads the
/// device's `PersonAuth` and refuses it, else holds the connection until the client goes.
fn hub(welcome: fn(u32) -> HandshakeReply, deny: bool) -> String {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
    let at = listener.local_addr().expect("its address").to_string();
    std::thread::spawn(move || {
        let (mut sock, _): (TcpStream, _) = listener.accept().expect("the dial");
        let Ok(HandshakeFrame::Hello { proto_version }) =
            read_frame::<_, HandshakeFrame>(&mut sock)
        else {
            panic!("the client opens with Hello");
        };
        write_frame(&mut sock, &welcome(proto_version)).expect("the Welcome");
        if deny {
            read_frame_raw(&mut sock).expect("the device's PersonAuth");
            let denied = HandshakeReply::AuthDenied { reason: "access denied".into() };
            write_frame(&mut sock, &denied).expect("the refusal");
        }
        while read_frame_raw(&mut sock).is_ok() {}
    });
    at
}

/// A key-less hub's greeting: it admits whoever dials.
fn keyless(proto_version: u32) -> HandshakeReply {
    HandshakeReply::Welcome { proto_version, features: Vec::new(), nonce: None, catalog: None }
}

/// A keyed hub's greeting, asking a device to sign.
fn keyed(proto_version: u32) -> HandshakeReply {
    let features = vec![FEATURE_AUTH.to_string(), FEATURE_PERSON_AUTH.to_string()];
    HandshakeReply::Welcome { proto_version, features, nonce: Some([7; 32]), catalog: None }
}

/// **Through real sockets**: with nothing on the tradehub's port and the two others answering, the proof stands and
/// its line says trading is unavailable and backtests work; with nothing anywhere it is the CONNECT rung; a hub that
/// refuses this device's key is the FAILED rung though another answered.
#[test]
fn the_proof_stands_on_any_hub_and_falls_on_a_refused_key() {
    let (key, _) = DeviceKey::generate().expect("a device key");
    let said = std::cell::RefCell::new(Vec::new());
    let keep = |line: &str| said.borrow_mut().push(line.to_string());
    let words = Words { say: &keep, warn: &keep, inherit: false };
    let dead = "127.0.0.1:1";

    let (datahub, backtesthub) = (hub(keyless, false), hub(keyless, false));
    hubs_verify([dead, &datahub, &backtesthub], None, &key, &words).expect("two hubs answered");
    let lines = said.take();
    let want = format!("tradehub: not running at {dead} — trading unavailable, backtests work");
    assert!(lines.contains(&want), "{lines:?}");
    assert!(lines.contains(&format!("backtesthub: reached at {backtesthub}")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains(&key.key_id())), "the key id is said: {lines:?}");

    let none = hubs_verify([dead, dead, dead], None, &key, &words).expect_err("no hub answered");
    assert_eq!(none.rung, crate::attach::Rung::Connect, "{}", none.message);
    let none_answered =
        "error [connect.hubs.none_answered]: no hub answered (the tradehub at 127.0.0.1:1: ";
    assert!(none.message.starts_with(none_answered), "{}", none.message);
    said.take();

    let (datahub, backtesthub) = (hub(keyed, true), hub(keyless, false));
    let denied = hubs_verify([dead, &datahub, &backtesthub], None, &key, &words)
        .expect_err("a refused key is an error");
    assert_eq!(denied.rung, crate::attach::Rung::Failed, "{}", denied.message);
    let refused = format!(
        "error [connect.hubs.key_refused]: the server refused this device's key {}",
        key.key_id()
    );
    assert!(denied.message.starts_with(&refused), "{}", denied.message);
    let lines = said.take();
    assert!(
        lines.iter().any(|l| l.starts_with("datahub: ⚠ refused this device's key")),
        "{lines:?}"
    );
}
