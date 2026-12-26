//! The quote stream over a SCRIPTED LIGHTSTREAMER DOUBLE (`ws://127.0.0.1`, never IG), end to end through the
//! real client (the one market-data engine over `DataClientSpecIg`, its client the engine's `DataClientBusClient`):
//! the REST login is `fake_ig`, the TLCP server is a plain `TcpListener` + `tungstenite::accept`
//! answering `create_session` with a `CONOK` and every `control` `add` with a script.
//!
//! What it pins, all measured live on the demo gateway on 2026-10-19: IG no longer serves `MARKET:{epic}`
//! (every ask is `REQERR,1,21,Invalid group`), and serves `PRICE:{accountId}:{epic}` from the `Pricing` data
//! adapter. The bytes below are the production subscribe frame, so a regression to the dead item, or to the
//! wrong adapter (which IG ACKs and then leaves silent), fails here. The refusal half pins that a REQERR is
//! not retried at the shared pump's fixed 3 s for ever, and that the operator is TOLD (a `Stale` on the
//! feed's stream-status channel, once: IG answered, so never a gap the node's connection dead-man counts). A test
//! that waits the pump's redial out runs it short (`DataClientSpecIg::with_test_redial`, [`REDIAL`]) and measures its
//! quiet window against that.
//!
//! The last half pins the one-login, one-socket design (`crates/bridges/ig/src/feed/link.rs`): every stream of a
//! client rides ONE Lightstreamer session, so a refused or stalled subscription is a `delete` and a new `add`
//! on that session (the double counts `add`s, not only sessions), a connection that ends is dialed once for all
//! its streams, and the login is kept. The scripts spell subscription `1`; the double rewrites a reply for the id
//! of the `add` it answers, as the real server would have addressed it.

use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_model::Venue;

use serde_json::json;
use tungstenite::Message;
use tungstenite::handshake::server::{Request, Response};
use tungstenite::http::HeaderValue;
use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_data::market_data_limits::{MarketDataLimits, MarketDataSeed};
use vike_data::{DataClient, DataClientError, DataClientSink};
use vike_ig::feed::DataClientSpecIg;
use vike_ig::feed::decode::lightstreamer::LS_WEBSOCKET_SUBPROTOCOL;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, Symbol, TickQuote};
use vike_model::feed_status::{DataClientConnectionState, DataClientStatus};
use vike_model::{SeriesKey, StreamLabel, StreamStatus, StreamWord};

use crate::fake_ig::{self, FakeIg, Route};
use vike_log::poll::wait_until;
use vike_model::InstrumentKey;

/// The USER name every lane subscribes to (decision 0290); IG is asked for the epic of its kept row
/// (`crate::kept_rows`: `CS.D.EURGBP.MINI.IP`), and every sink call is keyed by the user name.
const SYMBOL: &str = "EURGBP";

/// The one-minute bars every candle lane here asks for.
fn one_minute() -> BarInterval {
    BarInterval::from_word("1m").expect("an interval")
}
const TICK: Duration = Duration::from_millis(50);
/// The shared pump's redial in the tests that wait it out (production: the fixed 3 s of the `ig` row of
/// `vike_bridge_core::websocket_session::spec`, which `DataClientSpecIg::with_test_redial` replaces for that client alone).
const REDIAL: Duration = Duration::from_millis(300);

/// The status the client writes on its session's first confirmed frame, in the engine's words.
fn live_line() -> DataClientStatus {
    DataClientStatus::new(DataClientConnectionState::Connected, "LIVE · IG")
}

/// The gatewayhub's `IG_ROW` shape: quotes and candles on the one connection, each on its own number (40 together, IG's
/// per connection), no seed.
fn row() -> MarketDataLimits {
    MarketDataLimits {
        streams_per_connection: [None, Some(16), None, Some(24)],
        max_connections: Some(1),
        seed: MarketDataSeed::Snapshot,
        seed_budget_percent: 0,
        ..vike_bridge_core::data_client::bus::engine::row_for_tests("ig", 16)
    }
}

/// The client the gatewayhub builds: the engine's client on the account's engine over `spec` (its test timings set),
/// writing to `sink`.
fn on_engine(
    spec: DataClientSpecIg,
    sink: Arc<dyn DataClientSink>,
) -> DataClientBusClient<DataClientSpecIg> {
    let engine = spec.engine(row()).expect("the engine serves the ig row");
    DataClientBusClient::new(Arc::new(engine), sink, || {})
}

/// The production subscribe frame for `SYMBOL` (its kept row's epic) on the account `ACC1` that
/// `fake_ig::login_route` names.
const PRICE_CONTROL: &str = "control\r\nLS_reqId=1&LS_op=add&LS_subId=1&LS_data_adapter=Pricing\
    &LS_group=PRICE%3AACC1%3ACS.D.EURGBP.MINI.IP\
    &LS_schema=BIDPRICE1%20ASKPRICE1%20TIMESTAMP%20DLG_FLAG&LS_mode=MERGE&LS_snapshot=true";

/// A TLCP server that accepts WS sessions and answers every `control` `add` with its session's reply.
struct FakeLs {
    port: u16,
    sessions: Arc<AtomicUsize>,
    /// The sessions connected right now, and the most there ever were at once.
    open: Arc<AtomicUsize>,
    most_open: Arc<AtomicUsize>,
    /// Every `control` any session received, in order (the `add`s and the `delete`s).
    controls: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    /// Bumped by [`FakeLs::end_all`]: every session born before the bump ends with an `END`.
    kill: Arc<AtomicUsize>,
}

impl FakeLs {
    fn controls(&self) -> Vec<String> {
        self.controls.lock().unwrap().clone()
    }

    /// The `control`s that asked for a subscription: a lane asking IG for its item.
    fn adds(&self) -> Vec<String> {
        self.controls().into_iter().filter(|c| c.contains("LS_op=add")).collect()
    }

    /// The `control`s that ended a subscription.
    fn deletes(&self) -> Vec<String> {
        self.controls().into_iter().filter(|c| c.contains("LS_op=delete")).collect()
    }

    /// End every open session the way IG ends one (`END`); sessions accepted afterwards live.
    fn end_all(&self) {
        self.kill.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for FakeLs {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn serve_ls(reply: &'static [&'static str]) -> FakeLs {
    serve_script(vec![reply])
}

/// [`serve_ls`] with one reply per accepted session: the Nth connection gets `script[N]`, and the last
/// reply repeats for every connection after it. A reply may hold SEVERAL answers, split by a `"--"` line: the
/// Nth `add` of a session gets the Nth answer, and the last answer repeats (a lane IG refused asks again on
/// the same session, where it used to dial a new one).
fn serve_script(script: Vec<&'static [&'static str]>) -> FakeLs {
    serve_script_tail(script, None)
}

/// A line the double repeats on every session after its reply, until the client leaves: the server's
/// keepalive `PROBE`, which IG sends while it has no data (CONOK announced 5000 ms; the tests send it far
/// faster than the pump's 2 s read poll, so no read ever times out and the pump's `on_tick` never runs).
type Tail = Option<(&'static str, Duration)>;

/// [`serve_script`] whose every session keeps sending `tail` after its reply.
fn serve_script_tail(script: Vec<&'static [&'static str]>, tail: Tail) -> FakeLs {
    serve_plans(script.into_iter().map(|reply| Plan { tail, ..Plan::replying(reply) }).collect())
}

/// Items by group, and an update for every live subscription each `ticks`: the double for several lanes on one
/// session. An `add` whose group holds a key of `items` is answered with that item's reply.
fn serve_items(items: Items, ticks: Duration) -> FakeLs {
    serve_plans(vec![Plan {
        items,
        ticks: Some(ticks),
        ..Plan::replying(&["REQOK,1", "SUBOK,1,1,4"])
    }])
}

/// Replies by item: `(a part of the `LS_group`, the reply lines)`; the first key the group holds answers.
type Items = &'static [(&'static str, &'static [&'static str])];

/// What one accepted session does.
#[derive(Clone, Copy)]
struct Plan {
    /// The answers to its `add`s (split by `"--"`, the last repeating); a first line that is a `CONERR` refuses
    /// the SESSION instead, in answer to `create_session`.
    reply: &'static [&'static str],
    /// Repeated after the first `add`, until the client leaves.
    tail: Tail,
    /// An `add` whose group holds one of these keys is answered by that entry instead of `reply`.
    items: Items,
    /// A `U,<sub>,1,||<ts>|` (an unchanged quote) for every subscription whose `add` was answered with a
    /// snapshot, at this cadence.
    ticks: Option<Duration>,
}

impl Plan {
    fn replying(reply: &'static [&'static str]) -> Self {
        Plan { reply, tail: None, items: &[], ticks: None }
    }
}

fn serve_plans(plans: Vec<Plan>) -> FakeLs {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    listener.set_nonblocking(true).expect("nonblocking accept");
    let port = listener.local_addr().expect("local addr").port();
    let sessions = Arc::new(AtomicUsize::new(0));
    let (open, most_open) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let controls = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let kill = Arc::new(AtomicUsize::new(0));
    let (count, seen, halt, ended) =
        (sessions.clone(), controls.clone(), stop.clone(), kill.clone());
    let (connected, most) = (open.clone(), most_open.clone());
    std::thread::spawn(move || {
        while !halt.load(Ordering::Relaxed) {
            let Ok((stream, _)) = listener.accept() else {
                std::thread::sleep(TICK);
                continue;
            };
            let nth = count.fetch_add(1, Ordering::Relaxed);
            let plan = plans[nth.min(plans.len() - 1)];
            let (seen, halt, ended) = (seen.clone(), halt.clone(), ended.clone());
            let born = ended.load(Ordering::Relaxed);
            most.fetch_max(connected.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
            let connected = connected.clone();
            std::thread::spawn(move || {
                session(stream, plan, &seen, &halt, (&*ended, born));
                connected.fetch_sub(1, Ordering::Relaxed);
            });
        }
    });
    FakeLs { port, sessions, open, most_open, controls, stop, kill }
}

/// The value of `key` in a `control` request's form body.
fn field<'a>(control: &'a str, key: &str) -> Option<&'a str> {
    control.split(['&', '\n']).find_map(|kv| kv.trim_end().strip_prefix(key)?.strip_prefix('='))
}

/// A scripted reply line as the lane that asked reads it: the scripts spell subscription `1` (`SUBOK,1,..`,
/// `U,1,..`), and a connection numbers its subscriptions 1, 2, 3 ..., so the line is rewritten for the `sub`
/// of the `add` it answers (which is also that `add`'s request id).
fn addressed(line: &str, sub: u32) -> String {
    let mut parts = line.splitn(3, ',');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(tag @ ("U" | "SUBOK" | "REQOK" | "REQERR" | "EOS")), Some("1"), Some(rest)) => {
            format!("{tag},{sub},{rest}")
        }
        (Some(tag @ ("REQOK" | "EOS")), Some("1"), None) => format!("{tag},{sub}"),
        _ => line.to_string(),
    }
}

/// One accepted connection: `CONOK` for the `create_session`, then the plan's answer to every `add` (and
/// `REQOK` + `UNSUB` for a `delete`), the tail and the ticks, until the client leaves or is ended.
fn session(
    stream: TcpStream,
    plan: Plan,
    controls: &Mutex<Vec<String>>,
    stop: &AtomicBool,
    kill: (&AtomicUsize, usize),
) {
    stream.set_nonblocking(false).expect("blocking accepted stream");
    // The client asks for the TLCP subprotocol, and the real server confirms it.
    let accept = |_: &Request, mut response: Response| {
        response
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", HeaderValue::from_static(LS_WEBSOCKET_SUBPROTOCOL));
        Ok(response)
    };
    let Ok(mut ws) = tungstenite::accept_hdr(stream, accept) else { return };
    let _ = ws.get_ref().set_read_timeout(Some(TICK));
    let answers: Vec<&[&str]> = plan.reply.split(|line| *line == "--").collect();
    let mut step = 0;
    let (mut last_tail, mut last_tick) = (Instant::now(), Instant::now());
    let (mut adds, mut live) = (0_usize, Vec::<u32>::new());
    while !stop.load(Ordering::Relaxed) {
        if kill.0.load(Ordering::Relaxed) != kill.1 {
            let _ = ws.send(Message::Text("END,41,killed".into()));
            return;
        }
        if let Some((line, every)) = plan.tail
            && step >= 2
            && last_tail.elapsed() >= every
        {
            last_tail = Instant::now();
            if ws.send(Message::Text(line.into())).is_err() {
                return; // the client hung up
            }
        }
        if let Some(every) = plan.ticks
            && last_tick.elapsed() >= every
        {
            last_tick = Instant::now();
            for sub in &live {
                if ws.send(Message::Text(format!("U,{sub},1,||1792433960000|").into())).is_err() {
                    return; // the client hung up
                }
            }
        }
        let text = match ws.read() {
            Ok(Message::Text(t)) => t.to_string(),
            Ok(_) => continue,
            Err(tungstenite::Error::Io(ref e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(_) => return, // the client hung up
        };
        step += 1;
        if step == 1 {
            // A reply that opens with a `CONERR` refuses the SESSION itself, in answer to `create_session`.
            if let Some(conerr) = plan.reply.first().filter(|l| l.starts_with("CONERR")) {
                let _ = ws.send(Message::Text((*conerr).into()));
                return;
            }
            let _ = ws.send(Message::Text("CONOK,S1,50000,5000,*\r\nSERVNAME,fake".into()));
            continue;
        }
        controls.lock().unwrap().push(text.clone());
        let sub: u32 = field(&text, "LS_subId").and_then(|s| s.parse().ok()).unwrap_or(1);
        match field(&text, "LS_op") {
            Some("add") => {
                let group = field(&text, "LS_group").unwrap_or_default();
                let by_item = plan.items.iter().find(|(key, _)| group.contains(*key));
                let lines =
                    by_item.map_or(answers[adds.min(answers.len() - 1)], |(_, lines)| *lines);
                adds += 1;
                for line in lines {
                    let _ = ws.send(Message::Text(addressed(line, sub).into()));
                }
                // Only an item that delivered a snapshot goes on ticking (a refused or a mute one does not).
                if lines.iter().any(|line| line.starts_with("U,")) {
                    live.push(sub);
                }
            }
            Some("delete") => {
                live.retain(|s| *s != sub);
                let request = field(&text, "LS_reqId").unwrap_or("0");
                let _ = ws.send(Message::Text(format!("REQOK,{request}").into()));
                let _ = ws.send(Message::Text(format!("UNSUB,{sub}").into()));
            }
            _ => {}
        }
    }
}

/// A `fake_ig` whose login hands out the double's Lightstreamer endpoint, with the binary's ig kept list held (the
/// lanes are asked for USER names, decision 0290).
fn gateway(ls: &FakeLs) -> FakeIg {
    crate::kept_rows::hold();
    fake_ig::serve(vec![Route {
        key: "POST /session",
        status: 200,
        body: json!({
            "currentAccountId": "ACC1",
            "lightstreamerEndpoint": format!("http://127.0.0.1:{}", ls.port),
        })
        .to_string(),
        headers: &[("CST", "cst-1"), ("X-SECURITY-TOKEN", "xst-1")],
        delay: Duration::ZERO,
        after: 0,
    }])
}

#[derive(Default)]
struct Sink {
    quotes: Mutex<Vec<(f64, f64)>>,
    statuses: Mutex<Vec<(String, StreamStatus)>>,
}

impl Sink {
    fn quotes(&self) -> Vec<(f64, f64)> {
        self.quotes.lock().unwrap().clone()
    }
    /// Every status but the quote tape's hole, which the engine says beside each status of a quote stream
    /// ([`Sink::holes`]).
    fn statuses(&self) -> Vec<(String, StreamStatus)> {
        let all = self.statuses.lock().unwrap();
        all.iter()
            .filter(|(stream, _)| *stream != StreamWord::TapeHole.to_string())
            .cloned()
            .collect()
    }

    /// The quote tape's hole statuses alone.
    fn holes(&self) -> Vec<StreamStatus> {
        let all = self.statuses.lock().unwrap();
        let hole = StreamWord::TapeHole.to_string();
        all.iter().filter(|(stream, _)| *stream == hole).map(|(_, status)| *status).collect()
    }
}

impl DataClientSink for Sink {
    fn seed_bars(&self, _k: SeriesKey, _bars: Vec<Bar>) {}
    fn close_bar(&self, _k: SeriesKey, _b: Bar) {}
    fn forming_bar(&self, _k: SeriesKey, _b: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _p: f64, _t: i64) {}
    fn quote(&self, key: InstrumentKey, q: TickQuote) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        assert_eq!(
            (venue, symbol),
            ("ig", SYMBOL),
            "a quote is filed under the venue and the user name"
        );
        self.quotes.lock().unwrap().push((q.bid, q.ask));
    }
    fn trade(&self, _: InstrumentKey, _t: vike_marketdata::TickTrade) {}
    fn book(&self, _: InstrumentKey, _b: Arc<vike_marketdata::L2Book>) {}
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        assert_eq!((venue, symbol), ("ig", SYMBOL));
        self.statuses.lock().unwrap().push((stream.to_string(), status));
    }
}

/// IG answers the quote subscription `REQERR,1,21,Invalid group` (what `MARKET:{epic}` has answered since the
/// decommissioning). Retrying the same bytes cannot cure that, so the lane must (1) ask for the item IG
/// serves, (2) not re-dial at the pump's fixed 3 s, and (3) say so once.
#[test]
fn a_refused_quote_subscription_is_disclosed_once_and_not_redialed_every_three_seconds() {
    let ls = serve_ls(&["REQERR,1,21,Invalid group"]);
    let ig = gateway(&ls);
    let sink = Arc::new(Sink::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config()).with_test_redial(REDIAL),
        sink.clone() as Arc<dyn DataClientSink>,
    );
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");

    // Every property is checked and reported together, so one run names everything that is broken.
    let mut broken = Vec::new();
    assert!(wait_until(Duration::from_secs(10), || !ls.controls().is_empty()), "no subscribe sent");
    if ls.controls()[0] != PRICE_CONTROL {
        broken.push(format!("not the production subscribe frame: {:?}", ls.controls()[0]));
    }

    // The operator is told, on the channel the other feeds use, even though the lane was never live.
    if !wait_until(Duration::from_secs(3), || !sink.statuses().is_empty()) {
        broken.push(
            "a refused lane discloses nothing: the node cannot tell it from no market".into(),
        );
    }
    // The session itself is up (IG answered it): a refusal of one item is no session failure.
    let status = feeds.status();
    if status != live_line() {
        broken.push(format!("a refused item took the session's status: {status:?}"));
    }

    // The shared pump waits one REDIAL between dials, so four of them of quiet means the second dial is not
    // ours to make yet: the refusal's own wait is the production 6 s (before the policy the second ask came
    // one redial in, the third two).
    std::thread::sleep(REDIAL * 4);
    let (sessions, adds) = (ls.sessions.load(Ordering::Relaxed), ls.adds().len());
    let (statuses, holes) = (sink.statuses(), sink.holes());
    if !matches!(holes.as_slice(), [StreamStatus::Stale { .. }]) {
        broken.push(format!("the quote tape's hole does not say the refusal: {holes:?}"));
    }
    feeds.unsubscribe(id);
    feeds.shutdown();

    // One session however often the lane asks: a refused item is a new `add` on the shared session, not a dial.
    if (sessions, adds) != (1, 1) {
        broken.push(format!(
            "a refused item was re-asked at the pump's redial: {sessions} sessions and {adds} adds in \
             ~4 redials"
        ));
    }
    if !sink.quotes().is_empty() {
        broken.push("a refused lane emitted quotes".into());
    }
    // IG answered: no link outage, so `Stale` and never a gap (decision 0336: a refused epic must not trip the
    // node's connection dead-man).
    let one_stale =
        matches!(statuses.as_slice(), [(s, StreamStatus::Stale { .. })] if s == "quotes");
    if !one_stale {
        broken.push(format!("expected ONE quotes Stale, one per state change: {statuses:?}"));
    }
    assert!(broken.is_empty(), "{broken:#?}");
}

/// A served `PRICE` item: the same `sink.quote` (bid, ask) a `MARKET` item produced, the venue-padded
/// `DLG_FLAG` (`"DEAL         "`) read trimmed, and the session going live, with no gap to say (the engine says a
/// `Live` only to close one).
#[test]
fn a_served_price_item_streams_quotes_and_goes_live() {
    let ls = serve_ls(&[
        "REQOK,1",
        "SUBOK,1,1,4",
        "U,1,1,0.84279|0.84288|1792433954526|DEAL         ",
        "U,1,1,||1792433956074|",
        "U,1,1,0.84280|0.84289|1792433958247|",
    ]);
    let ig = gateway(&ls);
    let sink = Arc::new(Sink::default());
    let mut feeds =
        on_engine(DataClientSpecIg::new(ig.config()), sink.clone() as Arc<dyn DataClientSink>);
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");

    assert!(
        wait_until(Duration::from_secs(10), || sink.quotes().len() == 3),
        "{:?}",
        sink.quotes()
    );
    assert_eq!(ls.controls()[0], PRICE_CONTROL);
    assert_eq!(sink.quotes(), vec![(0.84279, 0.84288), (0.84279, 0.84288), (0.84280, 0.84289)]);
    assert_eq!(feeds.status(), live_line());
    let statuses = sink.statuses();
    feeds.unsubscribe(id);
    feeds.shutdown();
    assert!(statuses.is_empty(), "a served stream has no gap to close: {statuses:?}");
}

/// A SUBOK is not data: IG ACKs `PRICE` on the wrong adapter and then sends nothing but `PROBE`, which the
/// shared pump takes for a healthy lane (its ack watchdog is satisfied by the SUBOK, its idle watchdog by
/// the `PROBE`s). A served item sends its snapshot behind the SUBOK, so a stream with no update at all after
/// the bound is DISCLOSED: one `Stale` (IG acknowledged it: the link is up, so no gap; the engine's freshness, armed at
/// the ack), while the session stays live.
#[test]
fn a_lane_that_is_acknowledged_and_then_silent_is_disclosed_once() {
    let ls = serve_ls(&["REQOK,1", "SUBOK,1,1,4", "PROBE"]);
    let ig = gateway(&ls);
    let sink = Arc::new(Sink::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config()).with_test_timing(
            Duration::from_millis(400),
            Duration::from_millis(50),
            Duration::from_secs(600),
        ),
        sink.clone() as Arc<dyn DataClientSink>,
    );
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");

    let mut broken = Vec::new();
    if !wait_until(Duration::from_secs(10), || !sink.statuses().is_empty()) {
        broken
            .push("an acknowledged lane that never sends an update discloses nothing".to_string());
    }
    // a second of further silence must not repeat the disclosure
    std::thread::sleep(Duration::from_secs(1));
    let status = feeds.status();
    let statuses = sink.statuses();
    feeds.unsubscribe(id);
    feeds.shutdown();

    if status != live_line() {
        broken.push(format!("a silent item took the session's status: {status:?}"));
    }
    let one_stale =
        matches!(statuses.as_slice(), [(s, StreamStatus::Stale { .. })] if s == "quotes");
    if !one_stale {
        broken.push(format!("expected ONE quotes Stale: {statuses:?}"));
    }
    assert!(broken.is_empty(), "{broken:#?}");
}

/// Refuse -> accept: IG refuses the subscribe once, then serves it. The refusal was disclosed as `Stale` (no gap:
/// IG answered) and the first quote closes it (`Live` echoing its stamp), the status line goes live, and the lane asked
/// exactly twice, on ONE session (a refused subscription is a `delete` and a new `add`, no new socket).
/// (The pump's own redial is made short here: [`REDIAL`].)
#[test]
fn a_refused_lane_that_is_then_served_closes_its_gap_and_goes_live() {
    let ls = serve_ls(&[
        "REQERR,1,21,Invalid group",
        "--",
        "REQOK,1",
        "SUBOK,1,1,4",
        "U,1,1,0.84279|0.84288|1792433954526|DEAL         ",
    ]);
    let ig = gateway(&ls);
    let sink = Arc::new(Sink::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config())
            .with_test_timing(
                Duration::from_secs(60),
                Duration::from_millis(50),
                Duration::from_secs(600),
            )
            .with_test_redial(REDIAL),
        sink.clone() as Arc<dyn DataClientSink>,
    );
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");

    // the `Live` status follows the status line's write, so waiting for it reads a settled line
    assert!(wait_until(Duration::from_secs(15), || sink.statuses().len() == 2), "never recovered");
    let status = feeds.status();
    let (statuses, sessions, adds) =
        (sink.statuses(), ls.sessions.load(Ordering::Relaxed), ls.adds().len());
    feeds.unsubscribe(id);
    feeds.shutdown();

    assert_eq!((sessions, adds), (1, 2), "one refusal, one served add, on one session");
    assert_eq!(status, live_line());
    let refused_at = match statuses.as_slice() {
        [
            (_, StreamStatus::Stale { now_ms: at_ts_ms, .. }),
            (_, StreamStatus::Live { gap_started_timestamp_ms: gap_started_ts_ms }),
        ] => {
            assert_eq!(
                *gap_started_ts_ms,
                Some(*at_ts_ms),
                "the recovery closes the episode the refusal opened"
            );
            *at_ts_ms
        }
        other => panic!("expected Stale then Live: {other:?}"),
    };
    assert!(refused_at > 0);
}

/// IG refuses the Lightstreamer SESSION (`CONERR`), every time. The shared pump redials at a fixed 3 s and the
/// lane used to throw its cached login away on every one, so a stuck lane spent a `POST /session` AND a session
/// every ~3 s for ever. Now the first CONERR is a free try (the common cause is a token that expired) and drops
/// the login once; the second asks for the stretched wait, and keeps the login it has: a stuck lane costs a
/// WebSocket handshake, not a login, and not every 3 s. (The pump's redial is made short here, [`REDIAL`]:
/// the quiet window below is measured against it.)
#[test]
fn a_lane_stuck_on_conerr_is_redialed_with_a_stretched_wait_and_logs_in_only_once_more() {
    let ls = serve_ls(&["CONERR,1,Wrong credentials"]);
    let ig = gateway(&ls);
    let sink = Arc::new(Sink::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config())
            .with_test_timing(
                Duration::from_secs(60),
                Duration::from_millis(2500),
                Duration::from_secs(600),
            )
            .with_test_redial(REDIAL),
        sink.clone() as Arc<dyn DataClientSink>,
    );
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");

    // the first CONERR is a free try: one REDIAL later, the second dial
    assert!(wait_until(Duration::from_secs(10), || ls.sessions.load(Ordering::Relaxed) >= 2));
    // The pump alone would dial again one REDIAL after that one (the lane used to); the stretched wait (2.5 s
    // on top of the pump's REDIAL) says not yet.
    std::thread::sleep(Duration::from_secs(1));
    let (sessions, logins) = (ls.sessions.load(Ordering::Relaxed), ig.count("POST /session"));
    let (status, statuses) = (feeds.status(), sink.statuses());
    feeds.unsubscribe(id);
    feeds.shutdown();

    let mut broken = Vec::new();
    if sessions != 2 {
        broken.push(format!("a CONERR was redialed at the pump's redial: {sessions} sessions"));
    }
    if status.state != DataClientConnectionState::Error {
        broken.push(format!("a lane refused its session is not in error: {status:?}"));
    }
    if logins != 2 {
        broken.push(format!(
            "expected the first login and ONE fresh one, got {logins} POST /session"
        ));
    }
    if !status.text.contains("CONERR") {
        broken.push(format!("the status line does not say what IG said: {status:?}"));
    }
    let one_stale =
        matches!(statuses.as_slice(), [(s, StreamStatus::Stale { .. })] if s == "quotes");
    if !one_stale {
        broken.push(format!(
            "expected ONE quotes Stale for a lane that never was live: {statuses:?}"
        ));
    }
    assert!(broken.is_empty(), "{broken:#?}");
}

/// IG answers the LOGIN with a credentials error (`401 error.security.invalid-details`: a bad or rotated
/// password; the documented lockout is `too-many-failed-attempts`). The same credentials get the same
/// answer, so the lane used to redial a failing `POST /session` every 3 s for ever, into the lockout. It
/// waits the longest wait before it tries again, and says so.
#[test]
fn a_login_refused_for_its_credentials_backs_off_instead_of_retrying_every_three_seconds() {
    // The lane is asked a USER name (decision 0290): with no kept row it is refused before it logs in.
    crate::kept_rows::hold();
    let ig = fake_ig::serve(vec![Route::status(
        "POST /session",
        401,
        json!({ "errorCode": "error.security.invalid-details" }),
    )]);
    let sink = Arc::new(Sink::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config())
            .with_test_timing(
                Duration::from_secs(60),
                Duration::from_millis(50),
                Duration::from_secs(4),
            )
            .with_test_redial(REDIAL),
        sink.clone() as Arc<dyn DataClientSink>,
    );
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");

    assert!(wait_until(Duration::from_secs(10), || ig.count("POST /session") >= 1));
    // The pump alone would log in again one REDIAL after the first; the wait (4 s on top of the pump's
    // REDIAL) says not yet.
    std::thread::sleep(Duration::from_secs(1));
    let logins = ig.count("POST /session");
    let (status, statuses) = (feeds.status(), sink.statuses());
    feeds.unsubscribe(id);
    feeds.shutdown();

    let mut broken = Vec::new();
    if status.state != DataClientConnectionState::Error {
        broken.push(format!("a lane refused its login is not in error: {status:?}"));
    }
    if logins != 1 {
        broken.push(format!(
            "a refused login was retried at the pump's redial: {logins} POST /session in ~1 s"
        ));
    }
    if !(status.text.contains("login failed")
        && status.text.contains("error.security.invalid-details"))
    {
        broken.push(format!(
            "the status line does not say the login was refused, and why: {status:?}"
        ));
    }
    let one_stale =
        matches!(statuses.as_slice(), [(s, StreamStatus::Stale { .. })] if s == "quotes");
    if !one_stale {
        broken.push(format!("expected ONE quotes Stale: {statuses:?}"));
    }
    assert!(broken.is_empty(), "{broken:#?}");
}

/// CONERR, then success: the lane that was refused once is served on its next dial (the first CONERR is a free
/// try, so the pump's redial, [`REDIAL`] here, is all it waits), spends exactly one fresh login on it, closes
/// the `Stale` its refusal opened and goes live.
#[test]
fn a_lane_that_conerrs_once_and_is_then_served_closes_its_gap_and_goes_live() {
    let ls = serve_script(vec![
        &["CONERR,1,Wrong credentials"][..],
        &["REQOK,1", "SUBOK,1,1,4", "U,1,1,0.84279|0.84288|1792433954526|DEAL         "][..],
    ]);
    let ig = gateway(&ls);
    let sink = Arc::new(Sink::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config())
            .with_test_timing(
                Duration::from_secs(60),
                Duration::from_millis(50),
                Duration::from_secs(600),
            )
            .with_test_redial(REDIAL),
        sink.clone() as Arc<dyn DataClientSink>,
    );
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");

    assert!(wait_until(Duration::from_secs(15), || sink.statuses().len() == 2), "never recovered");
    let status = feeds.status();
    let (statuses, sessions, logins) =
        (sink.statuses(), ls.sessions.load(Ordering::Relaxed), ig.count("POST /session"));
    feeds.unsubscribe(id);
    feeds.shutdown();

    assert_eq!(
        (sessions, logins),
        (2, 2),
        "one refused session, one served; the first login and one fresh"
    );
    assert_eq!(status, live_line());
    match statuses.as_slice() {
        [
            (_, StreamStatus::Stale { now_ms: at_ts_ms, .. }),
            (_, StreamStatus::Live { gap_started_timestamp_ms: gap_started_ts_ms }),
        ] => {
            assert_eq!(
                *gap_started_ts_ms,
                Some(*at_ts_ms),
                "the recovery closes the episode the refusal opened"
            );
        }
        other => panic!("expected Stale then Live: {other:?}"),
    }
}

/// The snapshot a (re)subscribe delivers behind the SUBOK, and a live update after it.
const SNAPSHOT: &str = "U,1,1,0.84279|0.84288|1792433954526|DEAL         ";
const LIVE_UPDATE: &str = "U,1,1,0.84280|0.84289|1792433955526|";

/// IG keeps sending `PROBE` (its keepalive, which satisfies the shared pump's 60 s idle watchdog) and stops
/// sending updates. The stream used to stay `LIVE · IG` with no quotes, no resubscribe and no disclosure; the
/// price tap aged the price out, and nothing told the operator. Now a quote stream whose updates have been
/// flowing and then stop, while its `DLG_FLAG` says the market is open, is called stalled, DISCLOSED (a
/// `GapStart`, and the venue's `warn`) and subscribed again in place for a fresh snapshot, which closes the gap.
///
/// ⚠ The `PROBE`s here come every 100 ms, far faster than any read poll: no read ever times out, so a watch that
/// rode a dataless tick would never run. The engine's watch runs on the frame path too.
#[test]
fn a_lane_whose_updates_stop_while_probes_keep_coming_is_disclosed_and_redialed() {
    let ls = serve_script_tail(
        vec![&["REQOK,1", "SUBOK,1,1,4", SNAPSHOT, LIVE_UPDATE][..]],
        Some(("PROBE", Duration::from_millis(100))),
    );
    let ig = gateway(&ls);
    let sink = Arc::new(Sink::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config())
            .with_test_watch_timing(Duration::from_millis(600), Duration::from_secs(1800)),
        sink.clone() as Arc<dyn DataClientSink>,
    );
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");

    // (about 0.7 s after the last update) the stall is disclosed on the dropped-stream channel ...
    assert!(
        wait_until(Duration::from_secs(10), || !sink.statuses().is_empty()),
        "a stream that goes quiet behind its PROBEs discloses nothing: {:?}",
        sink.statuses()
    );
    // ... then the resubscribe's snapshot closes the gap, and its second update follows
    let recovered = wait_until(Duration::from_secs(10), || {
        sink.statuses().len() >= 2 && sink.quotes().len() >= 4
    });
    let (statuses, sessions, adds, quotes) = (
        sink.statuses(),
        ls.sessions.load(Ordering::Relaxed),
        ls.adds().len(),
        sink.quotes().len(),
    );
    feeds.unsubscribe(id);
    feeds.shutdown();

    let mut broken = Vec::new();
    if !recovered {
        broken.push(format!("the resubscribe never closed the gap: {statuses:?}"));
    }
    if adds < 2 {
        broken.push(format!("a stalled lane was not resubscribed: {adds} add(s)"));
    }
    // A stalled epic costs a `delete` and a new `add` on the shared session: not a socket (the whole point of
    // the one-socket link is that one epic's stall does not tear down the others).
    if sessions != 1 {
        broken.push(format!("a stalled lane redialed the socket: {sessions} sessions"));
    }
    if quotes < 4 {
        broken.push(format!(
            "expected the snapshot and one update from each of two sessions: {quotes}"
        ));
    }
    match statuses.as_slice() {
        [
            (_, StreamStatus::GapStart { at_timestamp_ms: at_ts_ms }),
            (_, StreamStatus::Live { gap_started_timestamp_ms: gap_started_ts_ms }),
            ..,
        ] => {
            if *gap_started_ts_ms != Some(*at_ts_ms) {
                broken.push(format!("the recovery does not close the gap it opened: {statuses:?}"));
            }
        }
        other => broken.push(format!("expected GapStart, Live: {other:?}")),
    }
    assert!(broken.is_empty(), "{broken:#?}");
}

/// A market the flag says is CLOSED legitimately sends nothing for hours (the shared pump's own row says
/// so): nothing but `PROBE` behind a `CLOSED` snapshot is not a stall, and the lane is neither redialed nor
/// disclosed. (The guard on the other side of the test above: a watch that fires here would redial a closed
/// market every bound for ever.)
#[test]
fn a_closed_market_that_sends_only_probes_is_not_redialed() {
    let ls = serve_script_tail(
        vec![&["REQOK,1", "SUBOK,1,1,4", "U,1,1,0.84279|0.84288|1792433954526|CLOSED       "][..]],
        Some(("PROBE", Duration::from_millis(100))),
    );
    let ig = gateway(&ls);
    let sink = Arc::new(Sink::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config())
            .with_test_watch_timing(Duration::from_millis(300), Duration::from_secs(1800))
            .with_test_redial(REDIAL),
        sink.clone() as Arc<dyn DataClientSink>,
    );
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");

    assert!(wait_until(Duration::from_secs(10), || !ls.controls().is_empty()), "no subscribe sent");
    // five bounds of PROBEs behind the CLOSED snapshot, and five of the pump's redials
    std::thread::sleep(REDIAL * 5);
    let (sessions, statuses, quotes) =
        (ls.sessions.load(Ordering::Relaxed), sink.statuses(), sink.quotes());
    feeds.unsubscribe(id);
    feeds.shutdown();

    assert_eq!(sessions, 1, "a closed market was redialed");
    assert!(statuses.is_empty(), "a closed market was disclosed as a gap: {statuses:?}");
    assert!(quotes.is_empty(), "a CLOSED flag emits no quote");
}

/// A run only ends on a delivered update, so a lane refused for longer than a token lives used to keep an
/// EXPIRED pair after its one drop: every later dial answered `CONERR 1` until the process restarted. A login
/// older than the guard (30 minutes in production, 1.4 s here) is dropped again by a later `CONERR` of the
/// same run, once, and the replacement is young: `POST /session` stays bounded to one per guard, not one per
/// dial.
#[test]
fn a_lane_stuck_on_conerr_replaces_a_login_that_outlived_the_guard_once() {
    // The pump's redial (3 s in production) and the guard just under it: a login is a moment old at the CONERR
    // of the dial that made it and at least one redial old at the next one, so the guard splits the two by
    // construction (a slow box only ages a login MORE between dials).
    let (redial, guard) = (Duration::from_millis(1500), Duration::from_millis(1400));
    let ls = serve_ls(&["CONERR,1,Wrong credentials"]);
    let ig = gateway(&ls);
    let sink = Arc::new(Sink::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config())
            .with_test_timing(
                Duration::from_secs(60),
                Duration::from_millis(50),
                Duration::from_secs(600),
            )
            .with_test_watch_timing(Duration::from_secs(60), guard)
            .with_test_redial(redial),
        sink.clone() as Arc<dyn DataClientSink>,
    );
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");

    // Dial 1 (t=0): login 1, CONERR, the run's one drop. Dial 2 (~1.5 s, the pump's redial): login 2, CONERR on
    // a login a moment old: kept. Dial 3 (~3 s): that login is now ~1.5 s old, past the 1.4 s guard: its CONERR
    // drops it. Dial 4 (~4.7 s): login 3. Dial 5 would be ~6.3 s: its CONERR keeps login 3.
    let dialed_four =
        wait_until(Duration::from_secs(14), || ls.sessions.load(Ordering::Relaxed) >= 4);
    // login 3 was made before dial 4 was accepted; half a second is time enough for a second login to show,
    // and leaves ~1.2 s before dial 5 (a redial and a 200 ms wait after dial 4) for a descheduled test thread
    std::thread::sleep(Duration::from_millis(500));
    let (sessions, logins) = (ls.sessions.load(Ordering::Relaxed), ig.count("POST /session"));
    feeds.unsubscribe(id);
    feeds.shutdown();

    assert!(dialed_four, "the lane stopped dialing: {sessions} sessions");
    assert_eq!(
        (sessions, logins),
        (4, 3),
        "four dials: the first login, the run's one drop, and ONE more once the second login outlived the guard"
    );
}

/// A session that ends for any reason BUT a stall (here an `END`, as the 60 s idle watchdog, a reset or a
/// `LOOP` would) leaves the lane's last update behind, and the redial comes more than the quiet bound later
/// (always: the pump waits 1 s here, 3 s in production, and the bound here is 0.6 s). The new session's first
/// frames (`REQOK`, before its
/// `SUBOK`) used to be judged against that old update: "the quote stream went quiet" on a perfectly good
/// session, one wasted redial and a misleading status after every outage. The second session must be SERVED:
/// it closes the gap the `END` opened, and the lane has dialed exactly twice.
///
/// Every session after the `END` streams an update every 100 ms, so none of them is ever really quiet.
#[test]
fn a_redial_after_an_end_is_not_called_quiet_on_its_first_frames() {
    let ls = serve_script_tail(
        vec![
            &["REQOK,1", "SUBOK,1,1,4", SNAPSHOT, LIVE_UPDATE, "END,31,closed"][..],
            &["REQOK,1", "SUBOK,1,1,4", SNAPSHOT, LIVE_UPDATE][..],
        ],
        Some(("U,1,1,||1792433960000|", Duration::from_millis(100))),
    );
    let ig = gateway(&ls);
    let sink = Arc::new(Sink::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config())
            .with_test_timing(
                Duration::from_secs(60),
                Duration::from_millis(50),
                Duration::from_secs(600),
            )
            .with_test_watch_timing(Duration::from_millis(600), Duration::from_secs(1800))
            .with_test_redial(Duration::from_secs(1)),
        sink.clone() as Arc<dyn DataClientSink>,
    );
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("subscribe_quotes");

    // The END's GapStart, and the redial's first quote closing it
    let recovered = wait_until(Duration::from_secs(10), || sink.statuses().len() >= 2);
    let (statuses, sessions) = (sink.statuses(), ls.sessions.load(Ordering::Relaxed));
    let status = feeds.status();
    feeds.unsubscribe(id);
    feeds.shutdown();

    assert!(recovered, "the redial never closed the gap: {statuses:?}");
    assert_eq!(
        sessions, 2,
        "the second session was killed as quiet before it was served: {statuses:?}"
    );
    assert_eq!(status.state, DataClientConnectionState::Connected, "{status:?}");
    assert!(
        matches!(
            statuses.as_slice(),
            [
                (_, StreamStatus::GapStart { .. }),
                (_, StreamStatus::Live { gap_started_timestamp_ms: Some(_) }),
                ..
            ]
        ),
        "{statuses:?}"
    );
}

// ---- One login and one socket for every lane of a client (`crates/bridges/ig/src/feed/link.rs`) ----

/// A second USER name (its kept row's epic `CS.D.GBPUSD.MINI.IP`).
const SYMBOL2: &str = "GBPUSD";

/// What each item of the shared-session double answers: a snapshot with a price of its own, so a quote that
/// reached the wrong lane is seen. `CHART` comes first: a bar group names the same epic as a quote group.
const ITEMS: Items = &[
    ("CHART", &["REQOK,1", "SUBOK,1,1,7"]),
    ("EURGBP", &["REQOK,1", "SUBOK,1,1,4", "U,1,1,1.1111|1.1113|1792433954526|DEAL         "]),
    ("GBPUSD", &["REQOK,1", "SUBOK,1,1,4", "U,1,1,2.2221|2.2223|1792433954526|DEAL         "]),
];

/// [`ITEMS`] whose candle item delivers too (a whole 11-field snapshot, then the double's ticks), so a bar lane
/// that was disturbed is seen.
const ITEMS_WITH_CANDLES: Items = &[
    (
        "CHART",
        &["REQOK,1", "SUBOK,1,1,11", "U,1,1,1792433940000|1.1|1.2|1.0|1.1|1.1|1.2|1.0|1.1|5|0"],
    ),
    ("EURGBP", &["REQOK,1", "SUBOK,1,1,4", "U,1,1,1.1111|1.1113|1792433954526|DEAL         "]),
];

/// [`ITEMS`] with the first epic refused (`REQERR 21`) and the second served.
const ONE_REFUSED: Items = &[
    ("EURGBP", &["REQERR,1,21,Invalid group"]),
    ("GBPUSD", &["REQOK,1", "SUBOK,1,1,4", "U,1,1,2.2221|2.2223|1792433954526|DEAL         "]),
];

/// A sink that files every quote and status under the symbol it came for (a client's lanes name several).
#[derive(Default)]
struct Tape {
    quotes: Mutex<Vec<(String, f64)>>,
    /// The symbol of every forming bar, in order.
    bars: Mutex<Vec<String>>,
    statuses: Mutex<Vec<(String, StreamStatus)>>,
}

impl Tape {
    fn bids(&self, symbol: &str) -> Vec<f64> {
        let quotes = self.quotes.lock().unwrap();
        quotes.iter().filter(|(s, _)| s == symbol).map(|(_, bid)| *bid).collect()
    }

    fn bars(&self, symbol: &str) -> usize {
        self.bars.lock().unwrap().iter().filter(|s| *s == symbol).count()
    }

    fn statuses(&self, symbol: &str) -> Vec<StreamStatus> {
        let all = self.statuses.lock().unwrap();
        all.iter().filter(|(s, _)| s == symbol).map(|(_, status)| *status).collect()
    }
}

impl DataClientSink for Tape {
    fn seed_bars(&self, _k: SeriesKey, _bars: Vec<Bar>) {}
    fn close_bar(&self, _k: SeriesKey, _b: Bar) {}
    fn forming_bar(&self, key: SeriesKey, _b: Bar) {
        self.bars.lock().unwrap().push(key.instrument.symbol.to_string());
    }
    fn mark_tick(&self, _: InstrumentKey, _p: f64, _t: i64) {}
    fn quote(&self, key: InstrumentKey, q: TickQuote) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        assert_eq!(venue, "ig");
        self.quotes.lock().unwrap().push((symbol.to_string(), q.bid));
    }
    fn trade(&self, _: InstrumentKey, _t: vike_marketdata::TickTrade) {}
    fn book(&self, _: InstrumentKey, _b: Arc<vike_marketdata::L2Book>) {}
    /// The quote tape's hole, which the engine says beside every status of a quote stream, is not filed twice.
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        assert_eq!(venue, "ig");
        if stream != StreamWord::TapeHole {
            self.statuses.lock().unwrap().push((symbol.to_string(), status));
        }
    }
}

/// Three subscriptions of one client (the quotes of two epics and the 1-minute bars of the first) used to be
/// three `POST /session` and three Lightstreamer sockets of the same API key, which IG's FAQ warns may get the
/// key suspended. They share ONE login and ONE session, each under an id of its own, and each reads only its
/// own item's lines.
#[test]
fn the_lanes_of_a_client_share_one_login_and_one_socket() {
    let ls = serve_items(ITEMS, Duration::from_millis(100));
    let ig = gateway(&ls);
    let tape = Arc::new(Tape::default());
    let mut feeds =
        on_engine(DataClientSpecIg::new(ig.config()), tape.clone() as Arc<dyn DataClientSink>);
    let ids = [
        feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("first epic"),
        feeds.subscribe_quotes(Symbol::new(SYMBOL2)).expect("second epic"),
        feeds.subscribe_bars(Symbol::new(SYMBOL), one_minute()).expect("bars of the first epic"),
    ];

    let streaming = wait_until(Duration::from_secs(10), || {
        tape.bids(SYMBOL).len() >= 3 && tape.bids(SYMBOL2).len() >= 3 && ls.adds().len() == 3
    });
    let (logins, sessions) = (ig.count("POST /session"), ls.sessions.load(Ordering::Relaxed));
    let (adds, first, second) = (ls.adds(), tape.bids(SYMBOL), tape.bids(SYMBOL2));
    for id in ids {
        feeds.unsubscribe(id);
    }
    feeds.shutdown();

    assert!(streaming, "the three lanes never streamed: {first:?} {second:?} {adds:?}");
    assert_eq!((logins, sessions), (1, 1), "three lanes, one login and one socket");
    let mut subs: Vec<_> = adds.iter().filter_map(|add| field(add, "LS_subId")).collect();
    subs.sort_unstable();
    assert_eq!(subs, ["1", "2", "3"], "each lane has an id of its own on the shared session");
    assert!(
        first.iter().all(|bid| *bid == 1.1111),
        "the first epic read another lane's quote: {first:?}"
    );
    assert!(
        second.iter().all(|bid| *bid == 2.2221),
        "the second epic read another lane's quote: {second:?}"
    );
}

/// One lane ending (an `unsubscribe`) is a `delete` of ITS subscription on the shared session: the socket and
/// the other lane stay.
#[test]
fn ending_one_subscription_deletes_it_and_the_others_keep_streaming_on_the_same_socket() {
    let ls = serve_items(ITEMS, Duration::from_millis(100));
    let ig = gateway(&ls);
    let tape = Arc::new(Tape::default());
    let mut feeds =
        on_engine(DataClientSpecIg::new(ig.config()), tape.clone() as Arc<dyn DataClientSink>);
    let first = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("first epic");
    let second = feeds.subscribe_quotes(Symbol::new(SYMBOL2)).expect("second epic");
    assert!(
        wait_until(Duration::from_secs(10), || tape.bids(SYMBOL).len() >= 2
            && tape.bids(SYMBOL2).len() >= 2),
        "never streaming"
    );

    feeds.unsubscribe(first);
    let deleted = wait_until(Duration::from_secs(5), || ls.deletes().len() == 1);
    let before = tape.bids(SYMBOL2).len();
    let still_streaming =
        wait_until(Duration::from_secs(5), || tape.bids(SYMBOL2).len() >= before + 3);
    let (logins, sessions) = (ig.count("POST /session"), ls.sessions.load(Ordering::Relaxed));
    let (adds, deletes) = (ls.adds(), ls.deletes());
    feeds.unsubscribe(second);
    feeds.shutdown();

    assert!(deleted, "the lane's subscription was never ended on the shared session: {deletes:?}");
    assert!(still_streaming, "the other lane stopped streaming when its neighbour left");
    assert_eq!((logins, sessions), (1, 1), "and the socket and the login stayed");
    let first_sub =
        adds.iter().find(|add| add.contains("EURGBP")).and_then(|add| field(add, "LS_subId"));
    let deleted_sub = deletes.first().and_then(|delete| field(delete, "LS_subId"));
    assert!(first_sub.is_some() && first_sub == deleted_sub, "{first_sub:?} vs {deleted_sub:?}");
}

/// **The reading of the client's `unsubscribe` that `crates/vike-datahub/src/feeds/venues.rs`'s `EXPLICIT_SHARING` row for ig
/// rests on** (decisions 0092 and 0193 verdict 3): releasing one key is a `delete` of that key's subscription. A
/// quote key and a candle key of ONE epic are two subscriptions on one socket, so releasing either leaves the other
/// streaming, and neither the release nor taking the key up again costs a login or a socket.
#[test]
fn releasing_one_key_of_an_epic_deletes_only_that_subscription_and_opens_nothing() {
    let ls = serve_items(ITEMS_WITH_CANDLES, Duration::from_millis(100));
    let ig = gateway(&ls);
    let tape = Arc::new(Tape::default());
    let mut feeds =
        on_engine(DataClientSpecIg::new(ig.config()), tape.clone() as Arc<dyn DataClientSink>);
    let quotes = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("quotes");
    let bars =
        feeds.subscribe_bars(Symbol::new(SYMBOL), one_minute()).expect("bars of the same epic");
    assert!(
        wait_until(Duration::from_secs(10), || tape.bids(SYMBOL).len() >= 2
            && tape.bars(SYMBOL) >= 2),
        "the two lanes of the epic never streamed"
    );
    let sub_of = |item: &str| {
        let adds = ls.adds();
        let add = adds.iter().rev().find(|add| add.contains(item)).expect("an add of the item");
        field(add, "LS_subId").expect("a subscription id").to_string()
    };
    let deleted = |nth: usize| {
        let deletes = ls.deletes();
        field(&deletes[nth], "LS_subId").expect("a subscription id").to_string()
    };

    // The quote key goes: the candle key of the same epic keeps streaming.
    let quote_sub = sub_of("PRICE");
    feeds.unsubscribe(quotes);
    let quote_deleted = wait_until(Duration::from_secs(5), || ls.deletes().len() == 1);
    let (bids, candles) = (tape.bids(SYMBOL).len(), tape.bars(SYMBOL));
    let candles_flow = wait_until(Duration::from_secs(5), || tape.bars(SYMBOL) >= candles + 3);
    let bids_after = tape.bids(SYMBOL).len();

    // The quote key comes back and the candle key goes: the quote lane keeps streaming.
    let quotes = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("quotes again");
    assert!(
        wait_until(Duration::from_secs(10), || tape.bids(SYMBOL).len() > bids_after),
        "the quote key did not come back"
    );
    let candle_sub = sub_of("CHART");
    feeds.unsubscribe(bars);
    let candle_deleted = wait_until(Duration::from_secs(5), || ls.deletes().len() == 2);
    let bids_now = tape.bids(SYMBOL).len();
    let quotes_flow =
        wait_until(Duration::from_secs(5), || tape.bids(SYMBOL).len() >= bids_now + 3);

    let (logins, sessions, most) = (
        ig.count("POST /session"),
        ls.sessions.load(Ordering::Relaxed),
        ls.most_open.load(Ordering::Relaxed),
    );
    let (adds, deletes) = (ls.adds().len(), ls.deletes().len());
    assert!(quote_deleted && candle_deleted, "a release sent no delete: {deletes}");
    assert_eq!((deleted(0), deleted(1)), (quote_sub, candle_sub), "each delete names its own key");
    assert!(candles_flow, "releasing the quote key disturbed the candle key of the same epic");
    assert_eq!(bids, bids_after, "a released key delivers nothing more");
    assert!(quotes_flow, "releasing the candle key disturbed the quote key of the same epic");
    assert_eq!((logins, sessions, most), (1, 1, 1), "one login and one socket throughout");
    assert_eq!((adds, deletes), (3, 2), "the released keys cost a delete each, the return an add");
    feeds.unsubscribe(quotes);
    feeds.shutdown();
}

/// **What the gatewayhub's session guard does to a replaced session, on the real client** (decision 0193 verdict 4,
/// `crates/vike-gatewayhub/src/data/session_guard.rs`'s `wind_down`): `begin_shutdown` closes the socket without a
/// join: every stream it held is let go, and the engine's connection closes within its poll, so a newer session's
/// socket is not a second one. When the replacement has ended the older session may subscribe again: one new socket
/// for all its new streams, never two connected at once, and the account's login kept (the engine and its link are the
/// account's, not the session's).
#[test]
fn a_client_wound_down_closes_its_socket_and_asked_again_dials_one_new_link() {
    let ls = serve_items(ITEMS, Duration::from_millis(100));
    let ig = gateway(&ls);
    let tape = Arc::new(Tape::default());
    let mut feeds =
        on_engine(DataClientSpecIg::new(ig.config()), tape.clone() as Arc<dyn DataClientSink>);
    let first = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("first");
    assert!(
        wait_until(Duration::from_secs(10), || tape.bids(SYMBOL).len() >= 2),
        "the first lane never streamed"
    );

    feeds.begin_shutdown();
    let closed = wait_until(Duration::from_secs(5), || ls.open.load(Ordering::Relaxed) == 0);
    feeds.unsubscribe(first);
    let streaming_before = tape.bids(SYMBOL).len();

    let ids = [
        feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("the same epic again"),
        feeds.subscribe_quotes(Symbol::new(SYMBOL2)).expect("another epic"),
    ];
    let streaming = wait_until(Duration::from_secs(10), || {
        tape.bids(SYMBOL).len() >= streaming_before + 2 && tape.bids(SYMBOL2).len() >= 2
    });
    let (logins, sessions, most) = (
        ig.count("POST /session"),
        ls.sessions.load(Ordering::Relaxed),
        ls.most_open.load(Ordering::Relaxed),
    );
    for id in ids {
        feeds.unsubscribe(id);
    }
    feeds.shutdown();

    assert!(closed, "a client told to stop kept its socket");
    assert!(streaming, "a client asked again never streamed");
    assert_eq!(
        (logins, sessions, most),
        (1, 2, 1),
        "one new socket, never two at once, on the account's kept login"
    );
}

/// The shared session ends (IG sends `END`): every lane reads it, takes its free first try, and the FIRST to ask
/// dials the new session; the others find it. One new socket however many lanes, and no new login (the kept
/// pair is only dropped by a `CONERR`).
#[test]
fn a_connection_that_ends_is_dialed_once_for_all_its_lanes_and_the_login_is_kept() {
    let ls = serve_items(ITEMS, Duration::from_millis(100));
    let ig = gateway(&ls);
    let tape = Arc::new(Tape::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config()).with_test_redial(REDIAL),
        tape.clone() as Arc<dyn DataClientSink>,
    );
    let ids = [
        feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("first epic"),
        feeds.subscribe_quotes(Symbol::new(SYMBOL2)).expect("second epic"),
        feeds.subscribe_bars(Symbol::new(SYMBOL), one_minute()).expect("bars of the first epic"),
    ];
    assert!(
        wait_until(Duration::from_secs(10), || {
            tape.bids(SYMBOL).len() >= 2 && tape.bids(SYMBOL2).len() >= 2 && ls.adds().len() == 3
        }),
        "never streaming"
    );

    ls.end_all();
    // the pump's redial, made short here: this costs about that
    let redialed = wait_until(Duration::from_secs(15), || {
        ls.sessions.load(Ordering::Relaxed) >= 2 && ls.adds().len() >= 6
    });
    let (first, second) = (tape.bids(SYMBOL).len(), tape.bids(SYMBOL2).len());
    let streaming_again = wait_until(Duration::from_secs(5), || {
        tape.bids(SYMBOL).len() >= first + 3 && tape.bids(SYMBOL2).len() >= second + 3
    });
    let (logins, sessions, adds) =
        (ig.count("POST /session"), ls.sessions.load(Ordering::Relaxed), ls.adds().len());
    for id in ids {
        feeds.unsubscribe(id);
    }
    feeds.shutdown();

    assert!(redialed, "the lanes never came back: {sessions} sessions, {adds} adds");
    assert!(streaming_again, "the lanes came back but do not stream");
    assert_eq!(
        (logins, sessions, adds),
        (1, 2, 6),
        "one new socket for three lanes, the login kept"
    );
}

/// IG refuses ONE item (`REQERR 21`). That lane is disclosed and waits out its own ladder, and neither the
/// socket nor the healthy lane beside it is touched: before the link, a refusal cost the lane a whole session
/// per try.
#[test]
fn a_refused_subscription_neither_costs_a_socket_nor_interrupts_the_healthy_lane() {
    let ls = serve_items(ONE_REFUSED, Duration::from_millis(100));
    let ig = gateway(&ls);
    let tape = Arc::new(Tape::default());
    let mut feeds = on_engine(
        DataClientSpecIg::new(ig.config()).with_test_redial(REDIAL),
        tape.clone() as Arc<dyn DataClientSink>,
    );
    let refused = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("refused epic");
    let healthy = feeds.subscribe_quotes(Symbol::new(SYMBOL2)).expect("healthy epic");
    assert!(
        wait_until(Duration::from_secs(10), || {
            tape.bids(SYMBOL2).len() >= 3 && !tape.statuses(SYMBOL).is_empty()
        }),
        "the healthy lane never streamed, or the refusal was not disclosed"
    );

    // Past the pump's redial (REDIAL here): the refused lane's own wait (the production 6 s on top) says not
    // yet. 2.5 s is ~25 of the double's 100 ms ticks, so the healthy lane's 10 below have room on a slow box.
    let before = tape.bids(SYMBOL2).len();
    std::thread::sleep(Duration::from_millis(2500));
    let (logins, sessions, adds) =
        (ig.count("POST /session"), ls.sessions.load(Ordering::Relaxed), ls.adds().len());
    let (after, quotes_of_refused) = (tape.bids(SYMBOL2).len(), tape.bids(SYMBOL));
    let (refused_says, healthy_says) = (tape.statuses(SYMBOL), tape.statuses(SYMBOL2));
    feeds.unsubscribe(refused);
    feeds.unsubscribe(healthy);
    feeds.shutdown();

    assert_eq!((logins, sessions, adds), (1, 1, 2), "one login, one socket, one add each");
    assert!(after >= before + 10, "the healthy lane was interrupted: {before} -> {after} quotes");
    assert!(quotes_of_refused.is_empty(), "a refused lane emitted quotes: {quotes_of_refused:?}");
    assert!(
        matches!(refused_says.as_slice(), [StreamStatus::Stale { .. }]),
        "the refusal is disclosed once, as Stale (no gap: IG answered): {refused_says:?}"
    );
    assert!(healthy_says.is_empty(), "the healthy stream saw a gap: {healthy_says:?}");
}

// ---- Every sink call of a client, byte for byte (the A/B pin of the move onto the shared data engine) ----

/// The client every test below builds: the production client over `config`, the pump's redial made short.
fn client(
    sink: Arc<dyn DataClientSink>,
    config: vike_ig::IgConfig,
) -> DataClientBusClient<DataClientSpecIg> {
    on_engine(DataClientSpecIg::new(config).with_test_redial(REDIAL), sink)
}

/// The double for the pin: a quote item that delivers its snapshot and two updates (one that moves only
/// `TIMESTAMP`), a candle item whose five updates walk every close signal of `vike_ig::feed::decode::CandleFold`
/// (a forming candle, its update, a `CONS_END` close, the next candle, a `UTM` rollover close) and a refused
/// item. Every price is exact in binary, so a mid prints as written.
const PINNED_ITEMS: Items = &[
    (
        "CHART",
        &[
            "REQOK,1",
            "SUBOK,1,1,11",
            "U,1,1,1700000000000|1.0|1.5|0.5|1.25|1.5|2.0|1.0|1.75|10|0",
            "U,1,1,||||1.5||||2.0|12|",
            "U,1,1,||||||||||1",
            "U,1,1,1700000060000|1.5|1.5|1.5|1.5|2.0|2.0|2.0|2.0|1|0",
            "U,1,1,1700000120000|||||||||2|",
        ],
    ),
    (
        "EURGBP",
        &[
            "REQOK,1",
            "SUBOK,1,1,4",
            "U,1,1,0.84279|0.84288|1792433954526|DEAL         ",
            "U,1,1,||1792433956074|",
            "U,1,1,0.84280|0.84289|1792433958247|",
        ],
    ),
    ("GBPUSD", &["REQERR,1,21,Invalid group"]),
];

/// A sink that writes down EVERY call, of every kind, as one line, filed under its subscription (`{symbol}
/// quotes` or `{symbol} bars`: one lane thread each, so a lane's lines are in its order). The wall clock is
/// folded out: a stamp taken at or after `t0` (the test's start) reads `now`, a quote's `local_ts` reads `ts`
/// when it is the same reading, and a `Live` reads `gap` when it echoes its stream's last `GapStart`. It also
/// notes the name of every thread that called it.
struct Recorder {
    t0: i64,
    lines: Mutex<Vec<(String, String)>>,
    gaps: Mutex<std::collections::HashMap<String, i64>>,
    threads: Mutex<std::collections::BTreeSet<String>>,
}

impl Recorder {
    fn new() -> Self {
        Recorder {
            t0: vike_model::now_ms(),
            lines: Mutex::default(),
            gaps: Mutex::default(),
            threads: Mutex::default(),
        }
    }

    fn when(&self, ts: i64) -> String {
        if ts >= self.t0 { "now".to_string() } else { ts.to_string() }
    }

    fn note(&self, symbol: &str, lane: &str, line: String) {
        let name = std::thread::current().name().unwrap_or("(unnamed)").to_string();
        self.threads.lock().unwrap().insert(name);
        self.lines.lock().unwrap().push((format!("{symbol} {lane}"), line));
    }

    /// A bar verb's line: the series in the words every other line here writes.
    fn bar_line(&self, verb: &str, key: SeriesKey, what: String) {
        let (venue, symbol, interval) = (key.instrument.venue, key.instrument.symbol, key.interval);
        self.note(symbol.as_str(), "bars", format!("{verb} {venue} {symbol} {interval} {what}"));
    }

    /// The lines of one subscription, in order.
    fn lane(&self, key: &str) -> Vec<String> {
        let lines = self.lines.lock().unwrap();
        lines.iter().filter(|(k, _)| k == key).map(|(_, line)| line.clone()).collect()
    }

    /// Every subscription that was written to.
    fn keys(&self) -> std::collections::BTreeSet<String> {
        self.lines.lock().unwrap().iter().map(|(k, _)| k.clone()).collect()
    }
}

impl DataClientSink for Recorder {
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.bar_line("seed_bars", key, format!("{bars:?}"));
    }
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        self.bar_line("close_bar", key, format!("{bar:?}"));
    }
    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        self.bar_line("forming_bar", key, format!("{bar:?}"));
    }
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        self.note(symbol, "bars", format!("mark_tick {venue} {symbol} {px} {}", self.when(ts)));
    }
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        self.note(
            symbol,
            "bars",
            format!("bar_close_tick {venue} {symbol} {px} {}", self.when(ts)),
        );
    }
    fn l2_snapshot(
        &self,
        venue: &str,
        symbol: &str,
        tick_size: f64,
        bids: Vec<vike_marketdata::L2BookLevel>,
        asks: Vec<vike_marketdata::L2BookLevel>,
        ts: i64,
    ) {
        let line = format!("l2_snapshot {venue} {symbol} {tick_size} {bids:?} {asks:?} {ts}");
        self.note(symbol, "quotes", line);
    }
    fn quote(&self, key: InstrumentKey, q: TickQuote) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        let local = if q.local_timestamp == q.timestamp {
            "ts".to_string()
        } else {
            self.when(q.local_timestamp)
        };
        let line = format!(
            "quote {venue} {symbol} bid={} ask={} bid_size={} ask_size={} symbol={} ts={} local_ts={local}",
            q.bid,
            q.ask,
            q.bid_size,
            q.ask_size,
            q.symbol,
            self.when(q.timestamp),
        );
        self.note(symbol, "quotes", line);
    }
    fn trade(&self, key: InstrumentKey, t: vike_marketdata::TickTrade) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        self.note(symbol, "quotes", format!("trade {venue} {symbol} {t:?}"));
    }
    fn book(&self, key: InstrumentKey, b: Arc<vike_marketdata::L2Book>) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        self.note(symbol, "quotes", format!("book {venue} {symbol} {b:?}"));
    }
    fn book_update(&self, key: InstrumentKey, u: vike_marketdata::L2BookUpdate) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        self.note(symbol, "quotes", format!("book_update {venue} {symbol} {u:?}"));
    }
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        let key = format!("{symbol} {stream}");
        let said = match status {
            StreamStatus::GapStart { at_timestamp_ms: at_ts_ms } => {
                self.gaps.lock().unwrap().insert(key.clone(), at_ts_ms);
                format!("GapStart({})", self.when(at_ts_ms))
            }
            StreamStatus::Live { gap_started_timestamp_ms: Some(at) }
                if self.gaps.lock().unwrap().get(&key) == Some(&at) =>
            {
                "Live(gap)".to_string()
            }
            StreamStatus::Stale { now_ms, .. } => format!("Stale({})", self.when(now_ms)),
            other => format!("{other:?}"),
        };
        // The quote tape's hole is the quote stream's, beside its every status.
        let quotes =
            stream == StreamWord::Lane(StreamLabel::Quotes) || stream == StreamWord::TapeHole;
        let lane = if quotes { "quotes" } else { "bars" };
        self.note(symbol, lane, format!("stream_status {venue} {symbol} {stream} {said}"));
    }
    fn data_delay(
        &self,
        venue: &str,
        symbol: &str,
        stream: StreamWord,
        delay: vike_model::StreamDelay,
    ) {
        self.note(
            symbol,
            &stream.to_string(),
            format!("data_delay {venue} {symbol} {stream} {delay:?}"),
        );
    }
    fn funding(&self, key: InstrumentKey, funding: vike_marketdata::FundingRate) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        self.note(symbol, "bars", format!("funding {venue} {symbol} {funding:?}"));
    }
}

/// One quote of the pin's `EURGBP` lane, as the recorder writes it.
fn pinned_quote(bid: &str, ask: &str) -> String {
    format!(
        "quote ig {SYMBOL} bid={bid} ask={ask} bid_size=0 ask_size=0 symbol={SYMBOL} ts=now local_ts=ts"
    )
}

/// One candle of the pin's bar lane (a MID bar), as the recorder writes it.
fn pinned_bar(verb: &str, ts: i64, ohlc: [f64; 4], volume: f64) -> String {
    let [open, high, low, close] = ohlc;
    let bar = Bar { timestamp: ts, open, high, low, close, volume, symbol: None };
    format!("{verb} ig {SYMBOL} 1m {bar:?}")
}

/// **Every sink call of a client, byte for byte**: a quote stream, a candle stream and a refused stream of ONE
/// client, over one session that IG then ends and a second one. It was the A/B of the move onto the shared data engine
/// (DC-3) and is the record of the move onto the one market-data engine (decision 0333), whose one emission and health
/// voice differ in three things, each pinned here: every candle ticks the bar-close cache (a forming one too), a quote
/// stream's statuses are said as the quote tape's hole too, and a `Live` closes a gap only (no first `Live`). The
/// venue, the symbol, the stream word, every price and size, the bar's every field, the quote's receipt stamp, the
/// `Live` that echoes its gap, and that nothing else is called, are as they were.
#[test]
fn every_sink_call_of_a_quote_a_candle_and_a_refused_lane_is_pinned() {
    let ls = serve_plans(vec![Plan { items: PINNED_ITEMS, ..Plan::replying(&["REQOK,1"]) }]);
    let ig = gateway(&ls);
    let rec = Arc::new(Recorder::new());
    let mut feeds = client(rec.clone() as Arc<dyn DataClientSink>, ig.config());
    let quotes_key = format!("{SYMBOL} quotes");
    let bars_key = format!("{SYMBOL} bars");
    let refused_key = format!("{SYMBOL2} quotes");
    let ids = [
        feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("quotes"),
        feeds.subscribe_bars(Symbol::new(SYMBOL), one_minute()).expect("bars"),
        feeds.subscribe_quotes(Symbol::new(SYMBOL2)).expect("the refused lane"),
    ];
    let first_session = wait_until(Duration::from_secs(10), || {
        rec.lane(&quotes_key).len() == 3
            && rec.lane(&bars_key).len() == 12
            && rec.lane(&refused_key).len() == 2
    });
    ls.end_all();
    let second_session = wait_until(Duration::from_secs(15), || {
        rec.lane(&quotes_key).len() == 10 && rec.lane(&bars_key).len() == 28
    });
    for id in ids {
        feeds.unsubscribe(id);
    }
    feeds.shutdown();
    assert!(first_session && second_session, "{:#?}", rec.lines.lock().unwrap());

    // A quote stream's gap is said on `quotes` and as the quote tape's hole, and its `Live` closes a gap only (the
    // engine's health voice): no `Live` opens a stream that never had one.
    let (a, b) = (pinned_quote("0.84279", "0.84288"), pinned_quote("0.8428", "0.84289"));
    assert_eq!(
        rec.lane(&quotes_key),
        [
            a.clone(),
            a.clone(),
            b.clone(),
            format!("stream_status ig {SYMBOL} quotes GapStart(now)"),
            format!("stream_status ig {SYMBOL} tape-hole GapStart(now)"),
            format!("stream_status ig {SYMBOL} quotes Live(gap)"),
            format!("stream_status ig {SYMBOL} tape-hole Live(gap)"),
            a.clone(),
            a,
            b,
        ]
    );
    // Every candle's close ticks the bar-close cache ahead of it, a forming one's too (the engine's one emission);
    // a candle stream's gap is said on its interval, and its `Live` after the frame's candles.
    let (t0, t1, t2) = (1_700_000_000_000, 1_700_000_060_000, 1_700_000_120_000);
    let first = [1.25, 1.75, 0.75, 1.5];
    let first_updated = [1.25, 1.75, 0.75, 1.75];
    let flat = [1.75, 1.75, 1.75, 1.75];
    let tick = |close: f64, ts: i64| format!("bar_close_tick ig {SYMBOL} {close} {ts}");
    let candle_session = [
        tick(1.75, t0),
        pinned_bar("forming_bar", t0, first_updated, 12.0),
        tick(1.75, t0),
        pinned_bar("close_bar", t0, first_updated, 12.0),
        tick(1.75, t1),
        pinned_bar("forming_bar", t1, flat, 1.0),
        tick(1.75, t1),
        pinned_bar("close_bar", t1, flat, 1.0),
        tick(1.75, t2),
        pinned_bar("forming_bar", t2, flat, 2.0),
    ];
    let mut bars = vec![tick(1.5, t0), pinned_bar("forming_bar", t0, first, 10.0)];
    bars.extend(candle_session.iter().cloned());
    bars.extend([
        format!("stream_status ig {SYMBOL} 1m GapStart(now)"),
        // The second session's first candle is older than the last one: the rollover closes that one first.
        tick(1.75, t2),
        pinned_bar("close_bar", t2, flat, 2.0),
        tick(1.5, t0),
        pinned_bar("forming_bar", t0, first, 10.0),
        format!("stream_status ig {SYMBOL} 1m Live(gap)"),
    ]);
    bars.extend(candle_session.iter().cloned());
    assert_eq!(rec.lane(&bars_key), bars);
    assert_eq!(
        rec.lane(&refused_key),
        // ⚠ A refused stream beside a live one that drops: the refusal is `Stale` (it never arms the node's
        // connection dead-man, decision 0336), the live stream's real drop is the `GapStart` above, and the refused
        // one opens no gap when the connection drops.
        [
            format!("stream_status ig {SYMBOL2} quotes Stale(now)"),
            format!("stream_status ig {SYMBOL2} tape-hole Stale(now)"),
        ]
    );
    assert_eq!(
        rec.keys(),
        [quotes_key, bars_key, refused_key].into_iter().collect(),
        "nothing else was called"
    );
}

/// Every lane thread takes the thread rule's name (`{hub}-{role}`: the gatewayhub's data client, at most 15
/// bytes, which is all Linux keeps), and its venue, epic and lane are fields of the span its body runs in, never
/// part of its name (the owner's thread rule, which replaced B-20's `feed-{venue}-{symbol}@{lane}`).
#[test]
fn a_lane_thread_takes_the_thread_rules_name() {
    let ls =
        serve_ls(&["REQOK,1", "SUBOK,1,1,4", "U,1,1,0.84279|0.84288|1792433954526|DEAL         "]);
    let ig = gateway(&ls);
    let rec = Arc::new(Recorder::new());
    let mut feeds = client(rec.clone() as Arc<dyn DataClientSink>, ig.config());
    let id = feeds.subscribe_quotes(Symbol::new(SYMBOL)).expect("quotes");
    let quoted =
        wait_until(Duration::from_secs(10), || !rec.lane(&format!("{SYMBOL} quotes")).is_empty());
    feeds.unsubscribe(id);
    feeds.shutdown();
    assert!(quoted, "the lane never quoted");
    let threads = rec.threads.lock().unwrap().clone();
    assert_eq!(
        threads,
        [vike_bridge_core::data_client::bus::engine::DATA_CLIENT_BUS_THREAD.to_string()]
            .into_iter()
            .collect()
    );
}

/// IG publishes no ladder: `subscribe_depth` is the shared capability table's refusal, in its words, as every
/// other lane IG does not serve is (owner ruling B-21), and it opens nothing.
#[test]
fn depth_is_the_capability_tables_refusal() {
    let ls = serve_ls(&["REQOK,1"]);
    let ig = gateway(&ls);
    let mut feeds = client(Arc::new(Recorder::new()) as Arc<dyn DataClientSink>, ig.config());
    let refused = format!(
        "{:?}",
        feeds.subscribe_depth(Symbol::new(SYMBOL)).expect_err("ig serves no depth")
    );
    feeds.shutdown();
    let depth = vike_model::DataLane::Tick(vike_model::StreamLabel::Depth);
    let table = vike_data::require_live_verb(Venue::Ig, depth);
    assert_eq!(refused, format!("{:?}", table.expect_err("ig's row serves no depth")));
    assert_eq!(ig.count("POST /session"), 0, "a refusal logs in to nothing");
}

/// Decision 0290: a stream on a name no kept row names (`AUDNZD`) is refused in the translator's words on the caller's
/// thread (the subscribe's own error), and dials nothing: no login, no socket, no `add`.
#[test]
fn a_lane_on_a_name_no_kept_row_names_is_refused_in_words_and_dials_nothing() {
    let ls = serve_ls(&["REQOK,1"]);
    let ig = gateway(&ls);
    let mut feeds = client(Arc::new(Recorder::new()) as Arc<dyn DataClientSink>, ig.config());
    let refused = feeds.subscribe_quotes(Symbol::new("AUDNZD"));
    let held = feeds.held();
    feeds.shutdown();
    assert!(
        matches!(&refused, Err(DataClientError::Subscribe(why)) if why.text().contains("no user name")),
        "{refused:?}"
    );
    assert_eq!(held, 0, "nothing is held");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        (ig.count("POST /session"), ls.sessions.load(Ordering::Relaxed), ls.adds().len()),
        (0, 0, 0)
    );
}

/// A bar interval IG streams no candle for is refused on the caller's thread, in the words the client has always
/// used (the spec's `refuse_bars`), and opens nothing.
#[test]
fn a_bar_interval_ig_does_not_stream_is_refused_in_its_words_and_opens_nothing() {
    let ls = serve_ls(&["REQOK,1"]);
    let ig = gateway(&ls);
    let mut feeds = client(Arc::new(Recorder::new()) as Arc<dyn DataClientSink>, ig.config());
    let fifteen = BarInterval::from_word("15m").expect("an interval");
    let refused = feeds.subscribe_bars(Symbol::new(SYMBOL), fifteen);
    let lanes = feeds.held();
    feeds.shutdown();
    let words = "ig streams no 15m candles (Lightstreamer scales: 1s/1m/5m/1h; other resolutions are \
                 REST-history only)";
    assert!(
        matches!(&refused, Err(DataClientError::Subscribe(why)) if why.text() == words),
        "{refused:?}"
    );
    assert_eq!(
        (lanes, ig.count("POST /session")),
        (0, 0),
        "a refusal spawns and logs in to nothing"
    );
}
