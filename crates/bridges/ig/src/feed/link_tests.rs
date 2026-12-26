//! The session's TLCP for the engine over a scripted socket (its subscription numbers, the `control`s it writes, every
//! line a frame named by its stream, the ends it counts) and the link's login guard: no socket and no login. The
//! socket half (one login and one session for several epics, a connection that ends, a refused subscription beside a
//! healthy one) is driven end to end by `crates/bridges/ig/tests/offline/quote_feed.rs`.

use super::*;

fn config() -> IgConfig {
    use vike_model::secret::Secret;
    IgConfig {
        api_key: Secret::new("key".to_string()),
        identifier: Secret::new("ident".to_string()),
        password: Secret::new("pw".to_string()),
        rest_base: "http://127.0.0.1:9".to_string(),
        account_pin: None,
        fx_clock: None,
    }
}

fn fresh_auth() -> LightstreamerAuthentication {
    LightstreamerAuthentication {
        websocket_url: "ws://127.0.0.1:9/lightstreamer".to_string(),
        user: "ACC1".to_string(),
        password: "CST-abc|XST-def".to_string(),
        logged_in: Instant::now(),
    }
}

/// A scripted socket: what it reads next, and what it was sent.
#[derive(Default)]
struct Script {
    reads: VecDeque<Result<String, WebsocketSessionUserError>>,
    sent: Arc<Mutex<Vec<String>>>,
}

impl WebsocketSessionMarketStream for Script {
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        self.reads.pop_front().unwrap_or(Err(WebsocketSessionUserError::Timeout))
    }

    fn send_text(&mut self, s: &str) -> Result<(), WebsocketSessionUserError> {
        lock(&self.sent).push(s.to_string());
        Ok(())
    }
}

/// The account's shared state and a session over a socket that reads `reads`, and what it is sent.
fn session(
    reads: &[&str],
) -> (Arc<IgShared>, LightstreamerSession<Script>, Arc<Mutex<Vec<String>>>) {
    let shared = Arc::clone(&crate::feed::DataClientSpecIg::new(config()).shared);
    let script = Script {
        reads: reads.iter().map(|text| Ok((*text).to_string())).collect(),
        sent: Arc::default(),
    };
    let sent = Arc::clone(&script.sent);
    (Arc::clone(&shared), LightstreamerSession::new(script, shared, "ACC1".to_string()), sent)
}

/// The frames the session hands the engine until its socket has nothing more.
fn frames(session: &mut LightstreamerSession<Script>) -> Vec<String> {
    let mut frames = Vec::new();
    while let Ok(frame) = session.read_frame() {
        frames.push(frame);
    }
    frames
}

/// **The engine's `add`s are the production `control`s under the session's own ids, and a `delete` names its own**:
/// a quote stream's item is named after the account (`PRICE:ACC1:{epic}`, the `Pricing` adapter), a candle stream's
/// is its `CHART` item (the `DEFAULT` adapter); a new session numbers from `1`; a `delete` ends that subscription alone,
/// under a request id above [`DELETE_REQUEST_BASE`], and a name the session holds none of writes nothing.
#[test]
fn the_engines_adds_and_deletes_are_the_sessions_controls() {
    let (_shared, mut session, sent) = session(&[]);
    session.send_text(&op("add", &["PRICE:CS.D.EURGBP.MINI.IP"])).expect("add");
    session.send_text(&op("add", &["CHART:CS.D.EURGBP.MINI.IP:1MINUTE"])).expect("add");
    session.send_text(&op("delete", &["PRICE:CS.D.EURGBP.MINI.IP"])).expect("delete");
    session.send_text(&op("delete", &["PRICE:CS.D.GBPUSD.MINI.IP"])).expect("nothing to delete");
    assert_eq!(
        *lock(&sent),
        [
            "control\r\nLS_reqId=1&LS_op=add&LS_subId=1&LS_data_adapter=Pricing\
             &LS_group=PRICE%3AACC1%3ACS.D.EURGBP.MINI.IP\
             &LS_schema=BIDPRICE1%20ASKPRICE1%20TIMESTAMP%20DLG_FLAG&LS_mode=MERGE&LS_snapshot=true"
                .to_string(),
            subscribe_request(
                2,
                2,
                "DEFAULT",
                "MERGE",
                "CHART:CS.D.EURGBP.MINI.IP:1MINUTE",
                &CANDLE_SCHEMA.join(" "),
                true
            ),
            unsubscribe_request(DELETE_REQUEST_BASE + 1, 1),
        ]
    );
}

/// **Every line is a frame of its own, named by the stream it belongs to**: one WebSocket message bundling several
/// lines is several frames; `U` and `SUBOK` of a subscription are its stream's; a `REQERR` answering an `add` is that
/// stream's; a `REQERR` of a `delete`, a `REQOK`, a `PROBE` and a line of a subscription the session holds none of are
/// the session's own.
#[test]
fn every_line_is_a_frame_named_by_its_stream() {
    let (_shared, mut session, _sent) = session(&[
        "SUBOK,1,1,4\r\nU,1,1,0.84|0.85|1|DEAL\r\nREQERR,2,21,Invalid group",
        "PROBE",
        "U,9,1,1|2|3|DEAL\r\nREQOK,1",
    ]);
    session.send_text(&op("add", &["PRICE:CS.D.EURGBP.MINI.IP"])).expect("add");
    session.send_text(&op("add", &["PRICE:CS.D.GBPUSD.MINI.IP"])).expect("add");
    let refused_delete = format!("REQERR,{},19,Unknown subscription", DELETE_REQUEST_BASE + 2);
    let routed = session.route_line(&refused_delete);
    session.lines.push_back(routed);
    assert_eq!(
        frames(&mut session),
        [
            format!("\n{refused_delete}"),
            "PRICE:CS.D.EURGBP.MINI.IP\nSUBOK,1,1,4".to_string(),
            "PRICE:CS.D.EURGBP.MINI.IP\nU,1,1,0.84|0.85|1|DEAL".to_string(),
            "PRICE:CS.D.GBPUSD.MINI.IP\nREQERR,2,21,Invalid group".to_string(),
            "\nPROBE".to_string(),
            "\nU,9,1,1|2|3|DEAL".to_string(),
            "\nREQOK,1".to_string(),
        ]
    );
}

/// **The first update of a session ends the connection's run of failures, and a SUBOK does not**: it gives the kept
/// login's free drop back and tells the venue half the session delivered (a `CONERR` that ends it is then a transport
/// end).
#[test]
fn the_first_update_of_a_session_ends_the_run_and_a_subok_does_not() {
    let (shared, mut session, _sent) = session(&["SUBOK,1,1,4", "U,1,1,0.84|0.85|1|DEAL"]);
    session.send_text(&op("add", &["PRICE:CS.D.EURGBP.MINI.IP"])).expect("add");
    lock(&shared.link.state).guard.spent = true;
    assert_eq!(session.read_frame().expect("the SUBOK"), "PRICE:CS.D.EURGBP.MINI.IP\nSUBOK,1,1,4");
    assert!(lock(&shared.link.state).guard.spent, "an acknowledgement proves nothing");
    assert!(!shared.link.delivered_now());
    let _update = session.read_frame().expect("the update");
    assert!(!lock(&shared.link.state).guard.spent, "an update gives the free drop back");
    assert!(shared.link.delivered_now());
}

/// **The lines that end a session are the session's own, and its end is counted into the connection's run once**:
/// an `END`, a `LOOP` and a `CONERR` each count one failure (a second end line of the same session counts nothing),
/// and a socket that ends counts one too.
#[test]
fn the_lines_that_end_a_session_are_counted_once() {
    for line in ["END,31,closed by the server", "LOOP,0", "CONERR,41,session gone"] {
        let (shared, mut session, _sent) = session(&[line, "END,31,again"]);
        assert_eq!(session.read_frame().expect("the end"), format!("\n{line}"));
        let _again = session.read_frame();
        assert_eq!(lock(&shared.link.run).refusals.streak.get(), 1, "{line}");
    }
    let (shared, mut session, _sent) = session(&[]);
    session.socket.reads.push_back(Err(WebsocketSessionUserError::Closed("reset".into())));
    assert!(matches!(session.read_frame(), Err(WebsocketSessionUserError::Closed(_))));
    assert_eq!(lock(&shared.link.run).refusals.streak.get(), 1, "a socket that ended");
}

/// **The connection's dial waits what its failures owe, once, and never while the FX market is closed**: a failure
/// past the free first try owes its stretched wait to the next dial, counted from the first ask after it (so it rides
/// on top of the pump's backoff); asked again once it has run, nothing more is owed.
#[test]
fn the_dial_waits_what_a_failure_owes_once() {
    let link = LightstreamerLink::new(config(), crate::feed::PRODUCTION_TIMING);
    assert_eq!(link.hold(), None, "nothing failed: dial now");
    let _ = link.ended("closed: reset");
    assert_eq!(link.hold(), None, "the first drop of a run is a free try");
    let _ = link.ended("closed: reset");
    let owed = link.hold().expect("the second owes its wait");
    assert!(owed > Duration::ZERO && owed <= crate::feed::REFUSED_FIRST_WAIT, "{owed:?}");
    lock(&link.run).hold_until = Some(Instant::now());
    assert_eq!(link.hold(), None, "a wait that has run is owed no more");
}

/// The cached login is dropped by the FIRST `CONERR` of a run only: a second after a fresh login is not
/// expiry, and re-logging-in on every attempt is a `POST /session` every few seconds. A delivered update gives
/// the free drop back.
#[test]
fn a_cached_login_is_dropped_by_the_first_conerr_of_a_run_only() {
    let mut guard = ReloginGuard::default();
    let guard_after = Duration::from_secs(1800);
    assert!(
        guard.allow(Duration::ZERO, guard_after),
        "the first CONERR of a run may drop the login"
    );
    assert!(
        !guard.allow(Duration::ZERO, guard_after) && !guard.allow(Duration::ZERO, guard_after),
        "later ones keep a login this young"
    );
    guard.delivered();
    assert!(guard.allow(Duration::ZERO, guard_after), "a recovered client has its one login back");
}

/// A run only ends on a delivered update, so a client refused for longer than a token lives used to keep an
/// EXPIRED pair for ever after its one drop (`CONERR 1` on every dial until a restart). A login older than the
/// guard is dropped again by a later `CONERR` of the same run, ONCE: the fresh login it is replaced by is young,
/// and a `CONERR` on it spends no `POST /session`.
#[test]
fn a_login_older_than_the_guard_is_dropped_again_once_by_a_later_conerr_of_the_same_run() {
    let mut guard = ReloginGuard::default();
    let after = Duration::from_secs(30 * 60);
    let age = Duration::from_secs;
    // the first CONERR of the run drops the login whatever its age (the common cause is expiry)
    assert!(guard.allow(age(5), after));
    // a later one on a young login keeps it ...
    assert!(!guard.allow(age(60), after));
    assert!(!guard.allow(age(29 * 60 + 59), after), "a second short of the guard");
    // ... and on one that has outlived the guard drops it: hours into a stuck run, the pair is replaced
    assert!(guard.allow(age(30 * 60), after), "the guard is reached");
    assert!(guard.allow(age(7 * 3600), after), "an old pair is always replaceable");
    // the replacement is young again: the next CONERR keeps it, so a stuck client is bounded to one
    // `POST /session` per guard, not one per attempt
    assert!(!guard.allow(Duration::ZERO, after));
    assert!(!guard.allow(age(10 * 60), after));
    // a test (or a future retune) shortens the guard and nothing else changes
    assert!(guard.allow(age(3), Duration::from_secs(2)));
    assert!(!guard.allow(age(1), Duration::from_secs(2)));
}

#[test]
fn a_conerr_drops_the_kept_login_through_the_guard_and_not_otherwise() {
    let state = Mutex::new(LightstreamerLinkState::default());
    let after = Duration::from_secs(1800);
    lock(&state).auth = Some(fresh_auth());
    on_conerr(&state, after);
    assert!(lock(&state).auth.is_none(), "the first CONERR of a run drops it");
    lock(&state).auth = Some(fresh_auth());
    on_conerr(&state, after);
    assert!(lock(&state).auth.is_some(), "the second, on a login made just now, keeps it");
    lock(&state).guard.delivered();
    on_conerr(&state, after);
    assert!(lock(&state).auth.is_none(), "a delivered update gave the drop back");
}
