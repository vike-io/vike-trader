//! **The door end to end over loopback** (rows 10.1 to 10.5 and 4.6 of the research-cloud plan): the door through
//! rustls with a test certificate, the production pass check (`live_judge` over a real settings store, SITE passes
//! signed by test keys on `config.accesshub_pass_issuers`), the production session builder (`session_server` with the
//! door's own device key and dial slots), and a REAL backtesthub and a REAL datahub on loopback, each authenticated
//! and holding the door's `server/accesshub` row at `backtester` on its access list. Two users through it: each lists
//! the research tools and no trading tool, neither reads the other's run, the datahub admits the door working for a
//! user, a revoked key's next request is 401 while the other user's is 200; and a run is metered under its pass's
//! tariff. A page through `/v1/ws` (row 10.6) asks both hubs as its pass's user and tariff, and its pass is taken once.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::{Value, json};
use vike_backtesthub::backtesthub_server::{StudyDirs, serve_authed};
use vike_backtesthub::studio_run::StrategyFiles;
use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::job::QuotaWire;
use vike_config::config::DEFAULT_ACCESSHUB_DATAHUB_SLOTS;
use vike_config::tariffs::parse_tariff_limits;
use vike_data::HistoryStoreMemory;
use vike_hub_protocol::access::{ACCESSHUB_DEVICE, AccessEntry, AccessList, DeviceKey};
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT;
use vike_hub_protocol::pass::{
    Issuer, PassKey, SITE_MCP_LIFETIME_S, WS_LIFETIME_S, pass_issuers_row,
};
use vike_hub_protocol::slots::DialSlots;
use vike_transport::test_support::TestCert;

use super::TRADING_TOOLS;
use crate::accesshub_cli::{live_judge, session_server, ws_hubs};
use crate::device::Registrations;
use crate::door::{Door, serve};
use crate::tunnel::Tunnels;

/// The door's public URL: `config.accesshub_public_url`, every pass's audience.
const URL: &str = "https://door.example";
/// The site's origin, the one `config.accesshub_allowed_origins` names: its pages open `/v1/ws`.
const ORIGIN: &str = "https://site.example";
/// The site's page a PC's registration sends its person to (`config.accesshub_device_page`).
const PAGE: &str = "https://site.example/device";

/// A TEST site key: its pair from a fixed seed, and the id the door's row names it by.
pub(super) struct SiteKey {
    kid: &'static str,
    pair: Ed25519KeyPair,
}

impl SiteKey {
    pub(super) fn new(kid: &'static str, seed: u8) -> SiteKey {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).expect("a seed is a key");
        SiteKey { kid, pair }
    }

    /// Its entry of `config.accesshub_pass_issuers`, tagged `site`.
    pub(super) fn entry(&self) -> PassKey {
        let mut public_key = [0u8; 32];
        public_key.copy_from_slice(self.pair.public_key().as_ref());
        PassKey { kid: self.kid.to_string(), issuer: Issuer::Site, public_key }
    }

    /// The pass it signs for `sub` under `tariff`, issued now for the longest a site pass lives on `/mcp`.
    pub(super) fn pass(&self, sub: &str, tariff: Option<&str>) -> String {
        self.signed(sub, tariff, SITE_MCP_LIFETIME_S, &format!("{}-{sub}", self.kid))
    }

    /// The single-use pass it signs for a page of `sub` under `tariff` on `/v1/ws`: id `jti`, the longest life there.
    pub(super) fn ws_pass(&self, sub: &str, tariff: Option<&str>, jti: &str) -> String {
        self.signed(sub, tariff, WS_LIFETIME_S, jti)
    }

    /// The single-use pass it signs for a page confirming `user_code` for the device key `dev` (row 11.3).
    pub(super) fn device_pass(
        &self,
        sub: &str,
        tariff: Option<&str>,
        dev: &str,
        user_code: &str,
    ) -> String {
        let extra = json!({ "dev": dev, "user_code": user_code });
        self.signed_with(sub, tariff, WS_LIFETIME_S, &format!("confirm-{user_code}"), &extra)
    }

    /// A pass for `sub` under `tariff`, issued now, living `life_s`, its id `jti`.
    fn signed(&self, sub: &str, tariff: Option<&str>, life_s: i64, jti: &str) -> String {
        self.signed_with(sub, tariff, life_s, jti, &json!({}))
    }

    /// [`SiteKey::signed`] with the claims of `extra` beside.
    fn signed_with(
        &self,
        sub: &str,
        tariff: Option<&str>,
        life_s: i64,
        jti: &str,
        extra: &Value,
    ) -> String {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("a clock").as_secs();
        let now = i64::try_from(now).expect("seconds");
        let header = json!({ "alg": "EdDSA", "kid": self.kid, "typ": "JWT" });
        let mut claims = json!({ "iss": "https://site.example", "aud": URL, "sub": sub, "iat": now,
                                 "exp": now + life_s, "jti": jti });
        if let Some(tariff) = tariff {
            claims["tariff"] = json!(tariff);
        }
        for (claim, value) in extra.as_object().into_iter().flatten() {
            claims[claim] = value.clone();
        }
        let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let unsigned = format!("{}.{}", part(&header), part(&claims));
        let signature = self.pair.sign(unsigned.as_bytes());
        format!("{unsigned}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
    }
}

/// Write the door's rows into the settings store in `settings`: `keys` on `config.accesshub_pass_issuers`, [`URL`] as
/// `config.accesshub_public_url`.
fn plant(settings: &Path, keys: &[PassKey]) {
    let row = |key: &str, value: &str| vike_secrets::SettingRow {
        section: "config".to_string(),
        key: key.to_string(),
        value: format!("\"{value}\""),
    };
    let issuers = pass_issuers_row(keys);
    let rows = vike_secrets::StoredSettings {
        settings: vec![row("accesshub_pass_issuers", &issuers), row("accesshub_public_url", URL)],
        ..Default::default()
    };
    vike_secrets::plant_settings_rows(settings, &rows).expect("the door's rows");
}

/// A hub's keys: a shared pair no client of these tests holds, and the door's row, `server/accesshub` at `backtester`,
/// on its access list.
fn hub_keys(door: &DeviceKey) -> HubKeys {
    let row = AccessEntry {
        person: ACCESSHUB_DEVICE.person.into(),
        device: ACCESSHUB_DEVICE.device.into(),
        role: "backtester".into(),
        public_key: door.public_key().to_vec(),
        revoked: false,
    };
    let key_id = door.key_id();
    let list = AccessList::new(move |asked| (asked == key_id).then(|| row.clone()));
    HubKeys::new(b"e2e-observe".to_vec(), b"e2e-control".to_vec()).with_access(list)
}

/// `run` on a loopback port of its own, on a named thread: the port.
fn on_loopback(name: &str, run: impl FnOnce(TcpListener) + Send + 'static) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let addr = listener.local_addr().expect("its address");
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || run(listener))
        .expect("a thread");
    addr
}

/// One answer of the door: its status, the session it named and its body as JSON (`Null` when empty).
struct Reply {
    status: u16,
    session: Option<String>,
    body: Value,
}

/// An answer off `stream`, read to its `Content-Length` (no request here takes a stream).
fn read_reply(stream: &mut impl Read) -> Reply {
    let mut bytes = Vec::new();
    let mut more = |bytes: &mut Vec<u8>| {
        let mut chunk = [0u8; 8192];
        let n = stream.read(&mut chunk).expect("the door's answer");
        assert!(n > 0, "the door closed mid-answer: {}", String::from_utf8_lossy(bytes));
        bytes.extend_from_slice(&chunk[..n]);
    };
    let head_end = loop {
        if let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        more(&mut bytes);
    };
    let head = String::from_utf8_lossy(&bytes[..head_end]).into_owned();
    let header = |name: &str| {
        let mut fields = head.lines().skip(1).filter_map(|line| line.split_once(':'));
        fields.find(|(n, _)| n.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())
    };
    let length: usize =
        header("content-length").and_then(|v| v.parse().ok()).expect("a Content-Length");
    while bytes.len() < head_end + length {
        more(&mut bytes);
    }
    let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).expect("a status");
    let body = &bytes[head_end..head_end + length];
    let body = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(body)))
    };
    Reply { status, session: header("mcp-session-id"), body }
}

/// One test's cloud: the door on loopback through TLS, over a real backtesthub and a real datahub.
struct Cloud {
    /// The project: the door's settings store under `settings/`, every user's home under `users/`.
    project: tempfile::TempDir,
    cert: TestCert,
    door: SocketAddr,
    backtest: SocketAddr,
    /// The door's own device key, `server/accesshub`.
    door_key: DeviceKey,
    /// The same door in plain HTTP, as a loopback door is reached over an ssh forward: what a PC's cloud tunnel dials
    /// here (the cloud tunnel trusts the webpki roots, not this test's certificate).
    plain: SocketAddr,
}

impl Cloud {
    /// The cloud whose door holds the pass keys `keys` and whose backtesthub holds the tariff table `tariffs`
    /// (`config.tariff_limits`' grammar; empty: none), its strategy files built by the test stand-in.
    fn start(tariffs: &str, keys: &[PassKey]) -> Cloud {
        let project = tempfile::tempdir().expect("a project");
        let settings = project.path().join("settings");
        plant(&settings, keys);
        let (door_key, _) = DeviceKey::generate().expect("the door's device key");

        let study = StudyDirs {
            project_root: Some(project.path().to_path_buf()),
            strategies: StrategyFiles::stand_in(vike_strategy_lab::stand_in),
            tariffs: parse_tariff_limits(tariffs).expect("the tariff table"),
            ..StudyDirs::working_directory()
        };
        let keys = hub_keys(&door_key);
        let backtest = on_loopback("e2e-backtest", move |listener| {
            let store = Arc::new(HistoryStoreMemory::new());
            let _ = serve_authed(listener, store, study, Some(keys), SERVER_IDLE_READ_TIMEOUT);
        });
        let keys = hub_keys(&door_key);
        let datahub = on_loopback("e2e-datahub", move |listener| {
            let store = Arc::new(HistoryStoreMemory::new());
            let _ = vike_datahub::serve_authed(listener, store, None, Some(keys), None, None, None);
        });

        let cert = vike_transport::test_support::self_signed("door");
        let (c, k) = (project.path().join("door.crt"), project.path().join("door.key"));
        std::fs::write(&c, &cert.cert_pem).expect("the certificate");
        std::fs::write(&k, &cert.key_pem).expect("its key");
        let tls = vike_transport::tls::server_config(&c, &k, None).expect("the TLS config");
        let slots = Arc::new(DialSlots::new(DEFAULT_ACCESSHUB_DATAHUB_SLOTS as usize));
        let keys = HubKeys::of_device(door_key.clone());
        let ws =
            ws_hubs(backtest.to_string(), datahub.to_string(), keys.clone(), Arc::clone(&slots));
        // A PC's registrations and tunnels (row 11.3): the door's own file under the project's state root.
        let devices = vike_secrets::cloud_devices::devices_path(&settings.join("state"));
        let tunnels = Tunnels::new(
            backtest.to_string(),
            datahub.to_string(),
            keys.clone(),
            Arc::clone(&slots),
            devices.clone(),
        );
        let registrations = Registrations::new(PAGE.to_string(), devices);
        let open_server = session_server(backtest.to_string(), datahub.to_string(), keys, slots);
        let pass = live_judge(Some(settings));
        let door = Door::new(Box::new(pass), open_server, Some(ORIGIN), Some(URL), None)
            .with_ws(ws)
            .with_tunnels(tunnels)
            .with_registrations(registrations);
        let door = Arc::new(door);
        let plain = {
            let door = Arc::clone(&door);
            on_loopback("e2e-door-plain", move |listener| serve(&listener, &door, None))
        };
        let door = on_loopback("e2e-door", move |listener| serve(&listener, &door, Some(&tls)));
        Cloud { project, cert, door, backtest, door_key, plain }
    }

    /// The door's rows written again, `keys` alone on `config.accesshub_pass_issuers`: the store commits.
    fn plant(&self, keys: &[PassKey]) {
        plant(&self.project.path().join("settings"), keys);
    }

    /// `message` POSTed to `/mcp` under `pass`, in `session` when one is named, on a TLS connection of its own.
    fn post(&self, pass: &str, session: Option<&str>, message: &Value) -> Reply {
        let tcp = TcpStream::connect(self.door).expect("the door");
        tcp.set_read_timeout(Some(Duration::from_secs(60))).expect("a read timeout");
        let mut tls = vike_transport::test_support::client(&self.cert, tcp);
        let body = message.to_string();
        let held = session.map(|id| format!("Mcp-Session-Id: {id}\r\n")).unwrap_or_default();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {pass}\r\n{held}\
             Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        tls.write_all(request.as_bytes()).expect("the request");
        read_reply(&mut tls)
    }

    /// A page's WebSocket to `/v1/ws` through TLS, from the site's origin, its first message `pass`.
    fn page(&self, pass: &str) -> tungstenite::WebSocket<vike_transport::tls::TlsStream> {
        use tungstenite::client::IntoClientRequest as _;
        let tcp = TcpStream::connect(self.door).expect("the door");
        tcp.set_read_timeout(Some(Duration::from_secs(60))).expect("a read timeout");
        let tls = vike_transport::test_support::client(&self.cert, tcp);
        let mut request = "ws://localhost/v1/ws".into_client_request().expect("a request");
        request.headers_mut().insert("Origin", ORIGIN.parse().expect("a header"));
        let (mut ws, _) = tungstenite::client(request, tls).expect("upgraded");
        let first = json!({ "pass": pass }).to_string();
        ws.send(tungstenite::Message::text(first)).expect("the pass");
        ws
    }

    /// A session opened under `pass`: `initialize`, then `notifications/initialized`.
    fn open(&self, pass: String) -> Session<'_> {
        let initialize = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": { "name": "door e2e", "version": "0" } } });
        let opened = self.post(&pass, None, &initialize);
        assert_eq!(opened.status, 200, "{}", opened.body);
        let id = opened.session.expect("the session's id");
        let session = Session { cloud: self, pass, id };
        let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert_eq!(session.ask(&initialized).status, 202);
        session
    }

    /// What the backtesthub says `user`'s tariff leaves (`Request::Quota`), asked as the door asks: its own device key
    /// acting for `user` under `tariff`.
    fn quota_of(&self, user: &str, tariff: Option<&str>) -> QuotaWire {
        let keys =
            HubKeys::of_device(self.door_key.clone()).acting_for(user, tariff.map(str::to_string));
        let mut client = BacktesthubClient::connect_authed(self.backtest, &keys, Scope::Write)
            .expect("admitted");
        client.quota().expect("the quota read")
    }
}

/// One user's session through the door: its pass and the id `initialize` answered.
struct Session<'a> {
    cloud: &'a Cloud,
    pass: String,
    id: String,
}

impl Session<'_> {
    fn ask(&self, message: &Value) -> Reply {
        self.cloud.post(&self.pass, Some(&self.id), message)
    }

    /// The tool names its `tools/list` answers.
    fn tools(&self) -> Vec<String> {
        let listed = self.ask(&tools_list());
        assert_eq!(listed.status, 200, "{}", listed.body);
        let tools = listed.body["result"]["tools"].as_array().expect("a tool list");
        tools.iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect()
    }

    /// `tool` called with `args`: its `structuredContent`, or the words of an `isError` answer.
    fn call(&self, tool: &str, args: Value) -> Result<Value, String> {
        let call = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                           "params": { "name": tool, "arguments": args } });
        tool_answer(tool, &self.ask(&call))
    }

    /// `run_backtest` of [`profile`] over `symbol` in the BACKGROUND: its `run_status` answer, or the refusal.
    fn start_run(&self, symbol: &str) -> Result<Value, String> {
        self.call("run_backtest", json!({ "profile": profile(symbol), "background": true }))
    }
}

/// What `reply` answers a call of `tool`: its `structuredContent`, or the words of an `isError` answer.
fn tool_answer(tool: &str, reply: &Reply) -> Result<Value, String> {
    assert_eq!(reply.status, 200, "{tool}: {}", reply.body);
    let result = &reply.body["result"];
    assert!(result.is_object(), "{tool}: {}", reply.body);
    if result["isError"] == true {
        return Err(result["content"][0]["text"].as_str().unwrap_or_default().to_string());
    }
    Ok(result["structuredContent"].clone())
}

fn tools_list() -> Value {
    json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })
}

/// A bar backtest of the stand-in `trend/buy_hold.rs` over one instrument, `symbol`: one run at the quota's price.
fn profile(symbol: &str) -> String {
    format!(
        r#"
[data]
venue = "user"
symbols = ["{symbol}"]
kind = "bar"
interval = "1h"
from = "0"
to = "36000000"

[account]
initial_capital = 1000000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
symbol = "{symbol}"
"#
    )
}

/// **Two users through the door, end to end**: each lists the research tools and no trading tool; B's `run_status`
/// of the run A started is `backtest.job.unknown` while A reads it; the datahub admits the door working for A
/// (`list_series`); once A's key leaves `config.accesshub_pass_issuers`, A's next request is 401 and B's is 200.
#[test]
fn two_users_reach_only_their_own_runs_through_the_door_and_a_revoked_key_is_refused_next() {
    let (a, b) = (SiteKey::new("site-a", 1), SiteKey::new("site-b", 2));
    let cloud = Cloud::start("", &[a.entry(), b.entry()]);
    let alice = cloud.open(a.pass("u_a", None));
    let bob = cloud.open(b.pass("u_b", None));

    for user in [&alice, &bob] {
        let tools = user.tools();
        assert!(tools.iter().any(|n| n == "run_backtest"), "{tools:?}");
        for trading in TRADING_TOOLS {
            assert!(!tools.iter().any(|n| n == trading), "{trading} is listed: {tools:?}");
        }
    }

    let started = alice.start_run("BTCUSDT").expect("A's run starts");
    let run_id = started["run_id"].as_str().expect("a run id").to_string();
    let status = json!({ "run_id": run_id });
    let theirs = bob.call("run_status", status.clone()).expect_err("B does not read A's run");
    assert!(theirs.contains("backtest.job.unknown"), "{theirs}");
    let own = alice.call("run_status", status).expect("A reads its own run");
    assert_eq!(own["run_id"], run_id.as_str(), "{own}");

    let series = alice.call("list_series", json!({})).expect("the datahub admits the door for A");
    assert!(series["series"].is_array(), "{series}");

    cloud.plant(&[b.entry()]);
    assert_eq!(alice.ask(&tools_list()).status, 401, "A's key left the row");
    assert_eq!(bob.ask(&tools_list()).status, 200, "B's key is still on it");
}

/// **A client that keeps no session confirms what it previewed**: each call is a POST with no `Mcp-Session-Id`, so a
/// session of its own, and A's `save_home_file` confirm still finds the token A's preview minted in the call before
/// (`session_server`'s one store a user). B's confirm of the same path and text under A's token is refused: B's
/// store never issued it.
#[test]
fn a_client_with_no_session_confirms_its_preview_and_another_users_token_is_unknown() {
    let (a, b) = (SiteKey::new("site-a", 1), SiteKey::new("site-b", 2));
    let cloud = Cloud::start("", &[a.entry(), b.entry()]);
    let once = |pass: String, args: Value| {
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                           "params": { "name": "save_home_file", "arguments": args } });
        tool_answer("save_home_file", &cloud.post(&pass, None, &call))
    };
    let file = json!({ "path": "strategies/trend/mine.rhai", "text": "fn on_bar(strategy) {}\n" });
    let confirm = |token: &Value| {
        let mut args = file.clone();
        args["confirm"] = json!(true);
        args["preview_token"] = token.clone();
        args
    };

    let preview = once(a.pass("u_a", None), file.clone()).expect("A's preview");
    let token = &preview["preview_token"];
    assert!(token.is_string(), "{preview}");
    let theirs = once(b.pass("u_b", None), confirm(token)).expect_err("B holds no such token");
    assert!(theirs.contains("mcp.preview.token_unknown"), "{theirs}");
    once(a.pass("u_a", None), confirm(token)).expect("A's confirm, in another session, saves");
    let again = once(a.pass("u_a", None), confirm(token)).expect_err("a token fires once");
    assert!(again.contains("mcp.preview.token_unknown"), "{again}");
}

/// **A door session's run is metered under its pass's tariff** (rows 4.6 and 10.4, in CPU units since decision 0330):
/// A's pass names `pro` on the backtesthub's table, and the backtesthub answers A's quota under `pro`, its every unit
/// left; A's run is refused `backtest.quota.unmetered`, because this test's backtesthub runs strategy files in its own
/// process, where nothing could count or stop a metered job (a metered job never runs uncounted). B's pass names no
/// tariff, and B runs.
#[test]
fn a_door_sessions_run_is_metered_under_its_passs_tariff() {
    let (a, b) = (SiteKey::new("site-a", 1), SiteKey::new("site-b", 2));
    // A month's credit, so no 00:00 UTC lands mid-test.
    let cloud = Cloud::start("pro:5/month:at_once=1:cap=5", &[a.entry(), b.entry()]);
    let alice = cloud.open(a.pass("u_a", Some("pro")));
    let bob = cloud.open(b.pass("u_b", None));

    let refused = alice.start_run("BTCUSDT").expect_err("never run uncounted");
    assert!(refused.contains("backtest.quota.unmetered"), "{refused}");
    let left = cloud.quota_of("u_a", Some("pro")).tariff.expect("A's connection is metered");
    assert_eq!(
        (left.name.as_str(), left.units_left, left.units_in_use, left.cap),
        ("pro", 5, 0, 5),
        "metered under `pro`, nothing charged"
    );

    bob.start_run("BTCUSDT").expect("no tariff, no quota");
    assert!(cloud.quota_of("u_b", None).tariff.is_none(), "B's connection is not metered");
}

/// The next message a page reads: its text as JSON, or the close's reason as `Err`.
fn page_reads(
    ws: &mut tungstenite::WebSocket<vike_transport::tls::TlsStream>,
) -> Result<Value, String> {
    loop {
        match ws.read().expect("a message") {
            tungstenite::Message::Text(text) => {
                return Ok(serde_json::from_str(text.as_str()).expect("JSON"));
            }
            tungstenite::Message::Close(frame) => {
                return Err(frame.map(|f| f.reason.to_string()).unwrap_or_default());
            }
            _ => {}
        }
    }
}

/// **A page asks both research hubs through `/v1/ws` as its pass's user, under its tariff, and its pass is taken
/// once** (row 10.6 over the real pass check, row 10.3): the backtesthub answers its `Quota` for `u_a` under `pro`, the
/// datahub admits the door working for it (`ListSeries`); the same pass on a second connection is closed
/// `accesshub.pass.replayed`, and a pass living as long as a `/mcp` one is closed `accesshub.pass.lifetime`.
#[test]
fn a_page_asks_both_hubs_as_its_passs_user_and_its_pass_is_taken_once() {
    let a = SiteKey::new("site-a", 1);
    let cloud = Cloud::start("pro:3/month:at_once=1:cap=3", &[a.entry()]);
    let pass = a.ws_pass("u_a", Some("pro"), "page-1");
    let mut page = cloud.page(&pass);

    let ask = json!({ "id": 1, "hub": "backtesthub", "request": "Quota" }).to_string();
    page.send(tungstenite::Message::text(ask)).expect("sent");
    let answer = page_reads(&mut page).expect("answered");
    assert_eq!(answer["id"], 1, "{answer}");
    let quota = &answer["end"]["Quota"];
    assert_eq!(
        (&quota["user"], &quota["tariff"]["name"]),
        (&json!("u_a"), &json!("pro")),
        "{answer}"
    );

    let ask = json!({ "id": 2, "hub": "datahub", "request": "ListSeries" }).to_string();
    page.send(tungstenite::Message::text(ask)).expect("sent");
    let answer = page_reads(&mut page).expect("answered");
    assert!(
        answer["end"]["SeriesList"].is_array(),
        "the datahub admits the door for u_a: {answer}"
    );

    let mut again = cloud.page(&pass);
    assert_eq!(page_reads(&mut again), Err("accesshub.pass.replayed".to_string()));
    let mut long = cloud.page(&a.pass("u_a", Some("pro")));
    assert_eq!(page_reads(&mut long), Err("accesshub.pass.lifetime".to_string()));
}

/// One request to the plain door, `origin` named when given: its answer.
fn post_plain(door: SocketAddr, path: &str, origin: Option<&str>, body: &Value) -> Reply {
    let mut tcp = TcpStream::connect(door).expect("the door");
    tcp.set_read_timeout(Some(Duration::from_secs(60))).expect("a read timeout");
    let body = body.to_string();
    let origin = origin.map(|o| format!("Origin: {o}\r\n")).unwrap_or_default();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\n{origin}Content-Type: text/plain\r\nConnection: close\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    tcp.write_all(request.as_bytes()).expect("the request");
    read_reply(&mut tcp)
}

/// A cloud tunnel's SOCKS5 port carrying to `door`, and in front of it a plain loopback port whose every connection is
/// a CONNECT to `hub` through it (a hub client is handed a plain address until it takes a `HubDial`): the plain port.
fn cloud_tunnel_to(door: &str, hub: &'static str) -> SocketAddr {
    use vike_hub_protocol::frame::{HubDial, connect_bounded};

    // The test's own port for `hub`, by which the tunnel carries the CONNECT; off the hubs' 7878-7880.
    const HUB_PORT: u16 = 17880;
    let door = door.to_string();
    let socks = on_loopback("e2e-cloud-tunnel", move |listener| {
        vike_cloud_tunnel::tunnel::serve(&listener, &door, &[(HUB_PORT, hub)])
    });
    on_loopback("e2e-socks-client", move |listener| {
        for local in listener.incoming().flatten() {
            let dial = HubDial { proxy: Some(socks), target: format!("localhost:{HUB_PORT}") };
            let Ok(remote) = connect_bounded(dial) else { continue };
            remote.set_read_timeout(None).expect("no read bound");
            remote.set_write_timeout(None).expect("no write bound");
            let (mut up, mut down) = (local.try_clone().unwrap(), remote.try_clone().unwrap());
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut up, &mut down);
                let _ = down.shutdown(std::net::Shutdown::Write);
            });
            std::thread::spawn(move || {
                let (mut remote, mut local) = (remote, local);
                let _ = std::io::copy(&mut remote, &mut local);
                let _ = local.shutdown(std::net::Shutdown::Write);
            });
        }
    })
}

/// A proxy in front of `to` that keeps every byte its one client sends: the port and those bytes.
fn spied(to: SocketAddr) -> (SocketAddr, Arc<std::sync::Mutex<Vec<u8>>>) {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = Arc::clone(&seen);
    let addr = on_loopback("e2e-spy", move |listener| {
        let (mut client, _) = listener.accept().expect("the client");
        let mut upstream = TcpStream::connect(to).expect("the cloud tunnel");
        let (mut back, mut down) = (upstream.try_clone().unwrap(), client.try_clone().unwrap());
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut back, &mut down);
        });
        let mut chunk = [0u8; 4096];
        while let Ok(n) = client.read(&mut chunk) {
            if n == 0 || upstream.write_all(&chunk[..n]).is_err() {
                break;
            }
            kept.lock().unwrap().extend_from_slice(&chunk[..n]);
        }
    });
    (addr, seen)
}

/// **A PC registers through the browser and tunnels to its own home** (row 11.3, over real hubs): before it is
/// registered its key is `access denied` through the tunnel; the start answers the site's page with the code; the
/// token is pending; a page's plain pass (no `dev`) and a wrong code are refused by their own words, the site's origin
/// reading each answer; the right confirmation records the key for `u_a` under `pro`, and the token then says so. Through
/// the cloud tunnel the PC's own key now reaches the backtesthub as `u_a` under `pro` (the hub's quota names both), its
/// private half never on the wire; a third tunnel of `u_a` while two are open is refused.
#[test]
fn a_pc_registers_through_the_browser_and_tunnels_to_its_own_home() {
    use vike_hub_protocol::access::registration_proof;
    use vike_hub_protocol::device::{Registered, StartAnswer, StartRequest};

    let a = SiteKey::new("site-a", 1);
    let cloud = Cloud::start("pro:3/month:at_once=1:cap=3", &[a.entry()]);
    let door = format!("http://{}", cloud.plain);
    let tunnel = cloud_tunnel_to(&door, "backtesthub");
    let (pc, pkcs8) = DeviceKey::generate().expect("the PC's key");
    let pc_keys = HubKeys::of_device(pc.clone());

    let denied = BacktesthubClient::connect_authed(tunnel, &pc_keys, Scope::Read)
        .expect_err("a key the door never registered");
    assert!(denied.to_string().contains("access denied"), "{denied}");

    let now =
        i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()).unwrap();
    let start = StartRequest {
        public_key: vike_utility::hex::hex_lower(&pc.public_key()),
        device: "laptop".into(),
        issued_at: now,
        proof: vike_utility::hex::hex_lower(&registration_proof(&pc, "laptop", now)),
    };
    let started = post_plain(cloud.plain, "/v1/device/start", None, &json!(start));
    assert_eq!(started.status, 200, "{}", started.body);
    let started: StartAnswer = serde_json::from_value(started.body).expect("a start answer");
    assert!(started.verification_uri_complete.starts_with(&format!("{PAGE}?user_code=")));
    let token = json!({ "device_code": started.device_code });
    let pending = post_plain(cloud.plain, "/v1/device/token", None, &token);
    assert_eq!((pending.status, &pending.body["error"]), (400, &json!("authorization_pending")));

    let plain_pass = a.ws_pass("u_a", Some("pro"), "page-x");
    let refused =
        post_plain(cloud.plain, "/v1/device/confirm", Some(ORIGIN), &json!({ "pass": plain_pass }));
    assert_eq!(
        (refused.status, &refused.body["error"]),
        (401, &json!("invalid_pass")),
        "{}",
        refused.body
    );
    assert!(
        refused.body["error_description"].as_str().unwrap().contains("accesshub.pass.device_claim")
    );
    let wrong = a.device_pass("u_a", Some("pro"), &pc.key_id(), "BCDF-GHJK");
    let refused =
        post_plain(cloud.plain, "/v1/device/confirm", Some(ORIGIN), &json!({ "pass": wrong }));
    assert_eq!(
        (refused.status, &refused.body["error"]),
        (400, &json!("invalid_user_code")),
        "{}",
        refused.body
    );
    let other_site =
        post_plain(cloud.plain, "/v1/device/confirm", Some("https://evil.example"), &json!({}));
    assert_eq!(other_site.status, 403, "another site's page");

    let right = a.device_pass("u_a", Some("pro"), &pc.key_id(), &started.user_code);
    let confirmed =
        post_plain(cloud.plain, "/v1/device/confirm", Some(ORIGIN), &json!({ "pass": right }));
    assert_eq!(confirmed.status, 200, "{}", confirmed.body);
    let given = post_plain(cloud.plain, "/v1/device/token", None, &token);
    assert_eq!(given.status, 200, "{}", given.body);
    let registered: Registered = serde_json::from_value(given.body).expect("registered");
    assert_eq!(
        (registered.sub.as_str(), registered.tariff.as_deref(), registered.key_id.as_str()),
        ("u_a", Some("pro"), pc.key_id().as_str())
    );

    let (spy, seen) = spied(tunnel);
    let mut first =
        BacktesthubClient::connect_authed(spy, &pc_keys, Scope::Read).expect("admitted now");
    let quota = first.quota().expect("the quota through the tunnel");
    assert_eq!(quota.user, "u_a", "the hub works for the registration's user");
    assert_eq!(quota.tariff.map(|t| t.name).as_deref(), Some("pro"));
    let seed = &pkcs8[16..48];
    let traffic = seen.lock().unwrap().clone();
    assert!(!traffic.is_empty(), "the spy saw the PC's handshake");
    assert!(
        !traffic.windows(seed.len()).any(|w| w == seed),
        "the PC's private key crossed the wire"
    );
    assert!(
        String::from_utf8_lossy(&traffic).contains(&pc.key_id()),
        "its key id did, beside its signature"
    );

    let _second =
        BacktesthubClient::connect_authed(tunnel, &pc_keys, Scope::Read).expect("a second tunnel");
    let third =
        BacktesthubClient::connect_authed(tunnel, &pc_keys, Scope::Read).expect_err("a third");
    assert!(third.to_string().contains("accesshub.tunnel.per_user"), "{third}");
}
