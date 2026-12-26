//! The door over loopback: a session opened and its tools listed through rustls with a test certificate, the pass, the
//! origin and the routes' refusals, a message with no session, `DELETE`, a long call kept alive by a stream, and row
//! 10.3's pass check behind the seam: a site pass in the header, never in the address, refused once its key is taken
//! out.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use vike_hub_protocol::access::Role;
use vike_hub_protocol::pass::{Issuer, Judge, LiveJudge, PassKey};

use super::*;
use crate::pass::PassCheck;

/// A pass check whose pass is the user's name: `alice`, `bob`, and `alice-plus` (alice on the `plus` tariff).
struct NamePass;

impl PassCheck for NamePass {
    fn has_keys(&self) -> bool {
        true
    }

    fn caller(&self, authorization: Option<&str>, path: &str) -> Option<Caller> {
        if path != MCP_PATH {
            return None;
        }
        let (sub, tariff) = match authorization?.strip_prefix("Bearer ")? {
            "alice" => ("alice", None),
            "bob" => ("bob", None),
            "alice-plus" => ("alice", Some("plus".to_string())),
            _ => return None,
        };
        Some(Caller { sub: sub.to_string(), tariff })
    }

    fn ws_pass(&self, _pass: &str) -> Result<vike_hub_protocol::pass::Pass, RefusalPass> {
        Err(RefusalPass::Signature) // these tests open no /v1/ws
    }
}

/// A door checking passes with `pass`, its sessions dialing `hub` for both research hubs, served on a loopback port.
fn door_on_loopback(
    pass: Box<dyn PassCheck>,
    hub: &str,
    tls: Option<TlsServer>,
    keep_alive: Duration,
) -> SocketAddr {
    let hub = hub.to_string();
    let open_server = Box::new(move |_: &Caller| {
        vike_mcp::Server::in_process(hub.clone(), hub.clone(), None, None, Some(Role::Backtester))
    });
    let door = Door::new(
        pass,
        open_server,
        Some("https://allowed.example"),
        Some("https://door.example/"),
        Some("https://auth.example"),
    )
    .with_keep_alive(keep_alive);
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("its address");
    let door = Arc::new(door);
    std::thread::spawn(move || serve(&listener, &door, tls.as_ref()));
    address
}

/// The door with [`NamePass`], no hub behind it (no test here dials one) and no TLS.
fn plain_door() -> SocketAddr {
    door_on_loopback(Box::new(NamePass), "127.0.0.1:1", None, KEEP_ALIVE)
}

/// One response: its status, its head's headers (names lower-cased) and its body as sent (chunked framing kept).
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }
}

/// Write one request on `stream` and read its response whole (by `Content-Length`, else to the last chunk).
fn ask(
    stream: &mut (impl Read + Write),
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Reply {
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    stream.write_all(format!("{head}\r\n{body}").as_bytes()).expect("the request");
    read_reply(stream, |_| {})
}

/// A response off `stream`, `seen` called with the body read so far after every read of a chunked one.
fn read_reply(stream: &mut impl Read, mut seen: impl FnMut(&str)) -> Reply {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut more = |bytes: &mut Vec<u8>| {
        let n = stream.read(&mut chunk).expect("the response");
        assert!(n > 0, "the door closed mid-response: {}", String::from_utf8_lossy(bytes));
        bytes.extend_from_slice(&chunk[..n]);
    };
    let head_end = loop {
        if let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        more(&mut bytes);
    };
    let head = String::from_utf8_lossy(&bytes[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|s| s.parse().ok())
        .expect("a status");
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let length = headers
        .iter()
        .find(|(n, _)| n == "content-length")
        .and_then(|(_, v)| v.parse::<usize>().ok());
    match length {
        Some(length) => {
            while bytes.len() < head_end + length {
                more(&mut bytes);
            }
        }
        None => loop {
            let body = String::from_utf8_lossy(&bytes[head_end..]).into_owned();
            seen(&body);
            if body.ends_with("0\r\n\r\n") {
                break;
            }
            more(&mut bytes);
        },
    }
    let body = String::from_utf8_lossy(&bytes[head_end..]).into_owned();
    Reply { status, headers, body }
}

/// A plain connection to `door`.
fn dial(door: SocketAddr) -> TcpStream {
    let tcp = TcpStream::connect(door).expect("the door");
    tcp.set_read_timeout(Some(Duration::from_secs(30))).expect("a read timeout");
    tcp
}

/// One request on a connection of its own.
fn once(door: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
    ask(&mut dial(door), method, path, headers, body)
}

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"door test","version":"0"}}}"#;
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
const TOOLS_LIST: &str = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;

/// A session opened for the pass `who`: its id.
fn initialize(door: SocketAddr, who: &str) -> String {
    let bearer = format!("Bearer {who}");
    let reply = once(door, "POST", "/mcp", &[("Authorization", bearer.as_str())], INITIALIZE);
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.header("mcp-session-id").expect("the session's id").to_string()
}

/// The tool names a `tools/list` answer holds.
fn tool_names(answer: &Value) -> Vec<String> {
    let tools =
        answer["result"]["tools"].as_array().unwrap_or_else(|| panic!("no tools: {answer}"));
    tools.iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect()
}

/// **The round trip through rustls**: `initialize` opens a session and names it, `notifications/initialized` is taken,
/// and the session lists the research tools and no order tool, all on one kept-alive TLS connection.
#[test]
fn a_tls_round_trip_opens_a_session_and_lists_its_tools() {
    let dir = tempfile::tempdir().expect("a folder");
    let cert = vike_transport::test_support::self_signed("door");
    let (c, k) = (dir.path().join("door.crt"), dir.path().join("door.key"));
    std::fs::write(&c, &cert.cert_pem).expect("the certificate");
    std::fs::write(&k, &cert.key_pem).expect("the key");
    let tls = vike_transport::tls::server_config(&c, &k, None).expect("the TLS config");
    let door = door_on_loopback(Box::new(NamePass), "127.0.0.1:1", Some(tls), KEEP_ALIVE);
    let mut stream = vike_transport::test_support::client(&cert, dial(door));
    let pass = ("Authorization", "Bearer alice");

    let opened = ask(&mut stream, "POST", "/mcp", &[pass], INITIALIZE);
    assert_eq!(opened.status, 200, "{}", opened.body);
    assert_eq!(opened.header("content-type"), Some("application/json"));
    let session = opened.header("mcp-session-id").expect("the session's id").to_string();
    assert_eq!(session.len(), 32, "128 bits as hex: {session}");
    assert!(session.bytes().all(|b| b.is_ascii_hexdigit()), "{session}");
    assert_eq!(opened.json()["result"]["protocolVersion"], "2025-11-25", "{}", opened.body);

    let held = [pass, ("Mcp-Session-Id", session.as_str()), ("MCP-Protocol-Version", "2025-11-25")];
    let taken = ask(&mut stream, "POST", "/mcp", &held, INITIALIZED);
    assert_eq!((taken.status, taken.body.as_str()), (202, ""));

    let listed = ask(&mut stream, "POST", "/mcp", &held, TOOLS_LIST);
    assert_eq!(listed.status, 200, "{}", listed.body);
    let answer = listed.json();
    assert_eq!(answer["id"], 2);
    let names = tool_names(&answer);
    assert!(names.iter().any(|n| n == "validate_strategy"), "{names:?}");
    assert!(names.iter().all(|n| n != "submit_order"), "a session trades nothing: {names:?}");
}

/// No pass, a pass the check does not take, and the production check holding no key are each 401, with the challenge
/// naming the resource's metadata.
#[test]
fn a_request_without_a_good_pass_is_401() {
    let door = plain_door();
    for headers in [&[][..], &[("Authorization", "Bearer mallory")][..]] {
        let reply = once(door, "POST", "/mcp", headers, INITIALIZE);
        assert_eq!(reply.status, 401);
        let challenge = reply.header("www-authenticate").expect("a challenge");
        assert_eq!(
            challenge,
            "Bearer resource_metadata=\"https://door.example/.well-known/oauth-protected-resource\""
        );
    }
    let keyless = LiveJudge::new(Box::new(|| false), Box::new(|| Some(Judge::default())));
    let production = door_on_loopback(Box::new(keyless), "127.0.0.1:1", None, KEEP_ALIVE);
    let reply = once(production, "POST", "/mcp", &[("Authorization", "Bearer alice")], INITIALIZE);
    assert_eq!(reply.status, 401);
}

/// Each route's refusal: a foreign origin, a method `/mcp` does not serve, a batch, an unknown or another user's or
/// another tariff's session, a protocol version nobody speaks, an unknown path; and the metadata document.
#[test]
fn the_routes_refuse_what_they_do_not_serve() {
    let door = plain_door();
    let alice = ("Authorization", "Bearer alice");
    let foreign =
        once(door, "POST", "/mcp", &[alice, ("Origin", "https://evil.example")], INITIALIZE);
    assert_eq!(foreign.status, 403);
    let allowed =
        once(door, "POST", "/mcp", &[alice, ("Origin", "https://allowed.example")], INITIALIZE);
    assert_eq!(allowed.status, 200, "{}", allowed.body);

    let get = once(door, "GET", "/mcp", &[alice], "");
    assert_eq!((get.status, get.header("allow")), (405, Some("POST, DELETE")));
    let batch = once(door, "POST", "/mcp", &[alice], &format!("[{TOOLS_LIST}]"));
    assert_eq!(batch.status, 400);
    let unknown = once(door, "POST", "/mcp", &[alice, ("Mcp-Session-Id", "00")], TOOLS_LIST);
    assert_eq!(unknown.status, 404);
    let version =
        once(door, "POST", "/mcp", &[alice, ("MCP-Protocol-Version", "1999-01-01")], TOOLS_LIST);
    assert_eq!(version.status, 400);

    let session = initialize(door, "alice");
    let bob = [("Authorization", "Bearer bob"), ("Mcp-Session-Id", session.as_str())];
    assert_eq!(once(door, "POST", "/mcp", &bob, TOOLS_LIST).status, 403, "another user's session");
    let plus = [("Authorization", "Bearer alice-plus"), ("Mcp-Session-Id", session.as_str())];
    assert_eq!(
        once(door, "POST", "/mcp", &plus, TOOLS_LIST).status,
        404,
        "opened under another tariff"
    );
    let held = [alice, ("Mcp-Session-Id", session.as_str())];
    assert_eq!(once(door, "POST", "/mcp", &held, TOOLS_LIST).status, 404, "and closed by it");

    assert_eq!(once(door, "GET", "/status", &[], "").status, 404);
    assert_eq!(once(door, "GET", "/mcp/a-pass", &[], "").status, 405, "the address form is `/mcp`");
    for (path, resource) in [
        ("/.well-known/oauth-protected-resource", "https://door.example"),
        ("/.well-known/oauth-protected-resource/mcp", "https://door.example/mcp"),
    ] {
        let metadata = once(door, "GET", path, &[], "");
        assert_eq!(metadata.status, 200, "{path}");
        let document = json!({
            "resource": resource,
            "authorization_servers": ["https://auth.example"],
            "bearer_methods_supported": ["header"],
        });
        assert_eq!(metadata.json(), document, "{path}");
    }
}

/// A TEST site key's entry and the pass it signs for `u42` at `https://door.example`, issued now for an hour.
fn site_pass() -> (String, PassKey) {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use ring::signature::{Ed25519KeyPair, KeyPair as _};
    let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).expect("a seed is a key");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("a clock").as_secs();
    let now = i64::try_from(now).expect("seconds");
    let header = json!({ "alg": "EdDSA", "kid": "site-1" });
    let claims = json!({ "iss": "https://site.example", "aud": "https://door.example", "sub": "u42",
                         "iat": now, "exp": now + 3600, "jti": "j-1" });
    let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let unsigned = format!("{}.{}", part(&header), part(&claims));
    let signature = URL_SAFE_NO_PAD.encode(pair.sign(unsigned.as_bytes()).as_ref());
    let mut public_key = [0u8; 32];
    public_key.copy_from_slice(pair.public_key().as_ref());
    (
        format!("{unsigned}.{signature}"),
        PassKey { kid: "site-1".into(), issuer: Issuer::Site, public_key },
    )
}

/// **Row 10.3's check behind the seam**: a site pass is taken in the `Authorization` header and never in the address
/// (only a local pass rode there, and the door takes none since 2026-12-13); once its key leaves the row (the store
/// committed) the next request is 401.
#[test]
fn the_live_pass_check_admits_a_pass_then_refuses_it_once_its_key_is_revoked() {
    let (pass, key) = site_pass();
    let rows: Arc<Mutex<Vec<PassKey>>> = Arc::new(Mutex::new(vec![key]));
    let committed = Arc::new(AtomicBool::new(false));
    let (seen, read) = (Arc::clone(&committed), Arc::clone(&rows));
    let judge = LiveJudge::new(
        Box::new(move || seen.swap(false, Ordering::SeqCst)),
        Box::new(move || {
            let keys = read.lock().expect("the rows").clone();
            Some(Judge::new(keys, Some("https://door.example".to_string())))
        }),
    );
    let door = door_on_loopback(Box::new(judge), "127.0.0.1:1", None, KEEP_ALIVE);
    let bearer = format!("Bearer {pass}");
    let in_address = format!("/mcp/{pass}");
    let header = once(door, "POST", "/mcp", &[("Authorization", bearer.as_str())], TOOLS_LIST);
    assert_eq!(header.status, 200, "{}", header.body);
    assert!(tool_names(&header.json()).iter().any(|n| n == "validate_strategy"));
    let address = once(door, "POST", &in_address, &[], TOOLS_LIST);
    assert_eq!(address.status, 401, "no pass rides in the address");

    rows.lock().expect("the rows").clear();
    committed.store(true, Ordering::SeqCst);
    let revoked = once(door, "POST", "/mcp", &[("Authorization", bearer.as_str())], TOOLS_LIST);
    assert_eq!(revoked.status, 401, "refused from the next request");
}

/// A message with no session (a client that keeps none) is served by a session of its own, which names no id.
#[test]
fn a_message_without_a_session_is_served_by_one_of_its_own() {
    let door = plain_door();
    let reply = once(door, "POST", "/mcp", &[("Authorization", "Bearer bob")], TOOLS_LIST);
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.header("mcp-session-id"), None);
    assert!(tool_names(&reply.json()).iter().any(|n| n == "validate_strategy"));
}

/// **Every live session counts toward its user's bound, a one-message one too**: alice holding
/// [`MAX_SESSIONS_PER_USER`] kept sessions is 429 for a message with no session as for an `initialize`, bob is still
/// served, and once one of hers is deleted (its server's thread ends) she is served again.
#[test]
fn a_user_at_the_session_bound_is_refused_a_one_message_session_too_until_one_ends() {
    let door = plain_door();
    let alice = ("Authorization", "Bearer alice");
    let kept: Vec<String> = (0..MAX_SESSIONS_PER_USER).map(|_| initialize(door, "alice")).collect();
    let one_message = once(door, "POST", "/mcp", &[alice], TOOLS_LIST);
    assert_eq!(one_message.status, 429, "a session of one message past the bound");
    assert_eq!(once(door, "POST", "/mcp", &[alice], INITIALIZE).status, 429, "a kept one");
    let bob = once(door, "POST", "/mcp", &[("Authorization", "Bearer bob")], TOOLS_LIST);
    assert_eq!(bob.status, 200, "another user is served: {}", bob.body);

    let held = [alice, ("Mcp-Session-Id", kept[0].as_str())];
    assert_eq!(once(door, "DELETE", "/mcp", &held, "").status, 200);
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let reply = once(door, "POST", "/mcp", &[alice], TOOLS_LIST);
        if reply.status == 200 {
            break;
        }
        assert_eq!(reply.status, 429, "{}", reply.body);
        assert!(Instant::now() < until, "the deleted session's thread never gave its place back");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// **A user's holds are bounded apart and together, and each is given back when it drops.**
#[test]
fn a_users_holds_are_bounded_and_given_back_on_drop() {
    let users = PerUser::new(2, 3);
    let first = users.enter("a").expect("a's first");
    let _second = users.enter("a").expect("a's second");
    assert!(users.enter("a").is_none(), "a holds its two");
    let _b = users.enter("b").expect("b is counted apart");
    assert!(users.enter("c").is_none(), "three in all");
    drop(first);
    assert!(users.enter("c").is_some(), "a's first is given back");
    assert!(users.enter("a").is_some(), "and a holds one more again");
}

/// `DELETE` closes the session; its id is unknown afterwards.
#[test]
fn delete_closes_the_session() {
    let door = plain_door();
    let session = initialize(door, "alice");
    let held = [("Authorization", "Bearer alice"), ("Mcp-Session-Id", session.as_str())];
    assert_eq!(once(door, "DELETE", "/mcp", &held, "").status, 200);
    assert_eq!(once(door, "POST", "/mcp", &held, TOOLS_LIST).status, 404);
    assert_eq!(once(door, "DELETE", "/mcp", &held, "").status, 404);
}

/// **A long call is kept alive**: a check whose hub never answers turns its response into a stream of `: alive`
/// comments; once the hub lets go, the answer arrives as the stream's one event and the stream ends.
#[test]
fn a_long_call_streams_keep_alives_then_its_answer() {
    let silent = TcpListener::bind("127.0.0.1:0").expect("a silent hub");
    let hub = silent.local_addr().expect("its address").to_string();
    let (let_go, held) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let (sock, _) = silent.accept().expect("the session dials it");
        let _ = held.recv();
        drop(sock); // the check's link ends: its tool answers an error
    });
    let door = door_on_loopback(Box::new(NamePass), &hub, None, Duration::from_millis(100));
    let session = initialize(door, "alice");
    let call = json!({
        "jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": { "name": "validate_strategy", "arguments": { "script": "fn on_bar() {}" } },
    })
    .to_string();
    let mut stream = dial(door);
    let headers = [
        ("Authorization", "Bearer alice"),
        ("Mcp-Session-Id", session.as_str()),
        ("Accept", "application/json, text/event-stream"),
    ];
    let mut head =
        format!("POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n", call.len());
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    stream.write_all(format!("{head}\r\n{call}").as_bytes()).expect("the call");
    let mut released = false;
    let reply = read_reply(&mut stream, |body| {
        if !released && body.contains(": alive") {
            released = true;
            let _ = let_go.send(());
        }
    });
    assert_eq!(reply.status, 200);
    assert_eq!(reply.header("content-type"), Some("text/event-stream"));
    assert!(released, "a keep-alive came before the answer: {}", reply.body);
    let event = reply
        .body
        .split("data: ")
        .nth(1)
        .and_then(|rest| rest.split('\n').next())
        .expect("one event");
    let answer: Value = serde_json::from_str(event).unwrap_or_else(|e| panic!("{e}: {event}"));
    assert_eq!(answer["id"], 7, "{answer}");
}
