//! **The ONE Lightstreamer link of an IG account's market data**: one REST login and one WebSocket session carry every
//! stream of the account's one market-data engine ([`crate::feed::DataClientSpecIg`], decision 0333), where each
//! subscription used to log in and dial for itself (a mount's quote lane, each bar interval and every extra epic the
//! control door admitted were each a `POST /session` and a Lightstreamer socket of the SAME API key).
//!
//! # Why
//!
//! IG's FAQ asks a client not to create multiple concurrent connections, since that may get the API key
//! suspended, and its streaming guide calls connecting more than once to get past the 40 subscriptions of a
//! connection a breach of its terms that may revoke API permissions (`docs/ops/known-limitations-2026-10.md`
//! carries the row). After this module the market data of an account is one login and one socket however many epics
//! it streams (decision 0202); the exec trade stream (an HTTP streaming session, `crate::execution::user_data`) and the
//! REST sessions of the exec, reconcile and facts lanes are other things of the same key and are not folded in.
//!
//! # The shape: the engine owns the connection, the link owns the login and the session's words
//!
//! The engine gives IG ONE connection for every class (the venue's `ONE_CONNECTION`, the row's `max_connections` 1)
//! and dials it through [`open`]: the kept login (or one), the WebSocket and the `create_session` handshake. What it
//! reads is a [`LightstreamerSession`], which speaks TLCP for the engine:
//!
//! * the engine's `add` and `delete` of a stream go out as `control LS_op=add` / `LS_op=delete` under a subscription
//!   id of the session's own (a new socket numbers from `1`; a stream that comes back gets a NEW id, so a late line of
//!   its old subscription finds no stream);
//! * every line goes to the engine as a frame of its own, named by the stream it belongs to ([`route_line`]):
//!   `U` / `SUBOK` / `EOS` / `CONF` / `UNSUB` of subscription `g` are `g`'s stream's, a `REQERR` the stream whose `add`
//!   it answers (the request id of an `add` IS its subscription id; a `delete` rides ids above
//!   [`DELETE_REQUEST_BASE`], whose answers are nobody's); everything else (`PROBE` above all) is the session's own;
//! * a `CONERR`, `END`, `LOOP` or a transport error ends the session: counted into the connection's run of failures
//!   (the engine's dial waits on it, [`LightstreamerLink::hold`]), and the engine reopens it with every stream it holds.
//!
//! # The login
//!
//! The pair is kept across reconnects until a `CONERR` proves it dead, by [`ReloginGuard`]: the first `CONERR` of a
//! run drops it, a later one only once the pair has outlived the guard; a session that delivers gives the drop back.
//!
//! # What is NOT here
//!
//! * The per-subscription ladders and watches are the venue half's (`crate::feed`'s `Refusals` and `Silence`), and the
//!   engine holds each stream's health and its re-subscribes.
//! * One link per account, not per session: the gatewayhub keeps one engine per account, so two data sessions of it
//!   share the one socket.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_bridge_core::data_client::bus::engine::{DataClientBusDialError, DataClientBusEnd};
use vike_bridge_core::websocket_session::market::{
    WebsocketSessionMarketOptions, WebsocketSessionMarketStream,
    WebsocketSessionMarketStreamTungstenite,
};
use vike_bridge_core::websocket_session::spec;
use vike_bridge_core::websocket_session::user::WebsocketSessionUserError;
use vike_utility::mutex::lock;

use super::{
    HandshakeErr, IgShared, LightstreamerAuthentication, QUOTE_PREFIX, Refusals, Timing,
    ls_websocket_url, open_ls_session, refused_says, say_failure, say_recovered,
};
use crate::config::IgConfig;
use crate::feed::decode::lightstreamer::{
    LightstreamerFrame, parse_frame, subscribe_request, unsubscribe_request,
};
use crate::feed::decode::{CANDLE_ADAPTER, CANDLE_SCHEMA, QUOTE_ADAPTER, QUOTE_SCHEMA, price_item};
use crate::instrument::login_refused_for_good;
use crate::transport::IgSession;

const VENUE: vike_model::Venue = vike_model::Venue::Ig;

/// Request ids of a `delete` start here; an `add` uses its subscription id as its request id, so a `REQERR` below
/// this names the stream that asked.
pub(crate) const DELETE_REQUEST_BASE: u32 = 1 << 30;

/// May a `CONERR` drop the cached login? Once per RUN of failures: the first is most likely a token that expired,
/// a second after a fresh login is not expiry and costs a WebSocket handshake, not a `POST /session`. But a run
/// only ends on a delivered update, so a link refused or silent for longer than a token lives would keep an
/// expired pair for ever: a login older than the guard may be dropped again, once per login (the replacement is
/// young).
#[derive(Debug, Default)]
pub(crate) struct ReloginGuard {
    spent: bool,
}

impl ReloginGuard {
    /// A `CONERR` arrived for a login `age` old: may it be dropped (`after` is the guard,
    /// [`crate::feed`]'s `RELOGIN_AFTER` in production)?
    pub(crate) fn allow(&mut self, age: Duration, after: Duration) -> bool {
        if age >= after {
            self.spent = true;
            return true;
        }
        !std::mem::replace(&mut self.spent, true)
    }

    /// A session delivered data: the run is over and the one free drop is back.
    pub(crate) fn delivered(&mut self) {
        self.spent = false;
    }
}

/// The kept login and its guard.
#[derive(Default)]
pub(crate) struct LightstreamerLinkState {
    /// The Lightstreamer credentials of the last login, reused across reconnects until a `CONERR` proves them dead.
    pub(crate) auth: Option<LightstreamerAuthentication>,
    pub(crate) guard: ReloginGuard,
}

/// The connection's run of failed sessions and the wait its next dial owes.
struct ConnectionRun {
    refusals: Refusals,
    /// Until when the next dial waits (set at the first ask after a failure: the wait rides on top of the pump's
    /// fixed backoff, as it always did).
    hold_until: Option<Instant>,
}

/// The account's one login and the run of its one connection. See the module doc.
pub(crate) struct LightstreamerLink {
    /// The login the link makes, and the FX login gate's clock its dials wait on (`IgConfig::fx_held_pause`).
    config: IgConfig,
    /// [`crate::feed`]'s `RELOGIN_AFTER` (a test shortens it through `DataClientSpecIg::with_test_watch_timing`).
    relogin_after: Duration,
    state: Mutex<LightstreamerLinkState>,
    run: Mutex<ConnectionRun>,
    /// The live session has delivered an update (a `CONERR` that ends it is then a transport end).
    delivered: AtomicBool,
}

impl LightstreamerLink {
    pub(crate) fn new(config: IgConfig, timing: Timing) -> Self {
        LightstreamerLink {
            config,
            relogin_after: timing.relogin_after,
            state: Mutex::default(),
            run: Mutex::new(ConnectionRun {
                refusals: Refusals::new(timing.refused_first_wait, timing.credentials_wait),
                hold_until: None,
            }),
            delivered: AtomicBool::new(false),
        }
    }

    /// **The wait the next dial takes first** (the engine's `dial_hold`, asked again each time a wait has run): the
    /// wait a failed session owes, once, counted from the first ask after it (so it rides on top of the pump's fixed
    /// backoff), and no dial while the FX market is closed on the client's clock: one wait to the open (owner ruling
    /// 2026-11-13). `None`: dial now.
    pub(crate) fn hold(&self) -> Option<Duration> {
        let now = Instant::now();
        let left = {
            let mut run = lock(&self.run);
            let owed = run.refusals.due();
            if !owed.is_zero() {
                run.hold_until = Some(now + owed);
            }
            run.hold_until.map_or(Duration::ZERO, |until| until.saturating_duration_since(now))
        };
        let wait = self.config.fx_held_pause(left);
        (!wait.is_zero()).then_some(wait)
    }

    /// A session (or a dial) failed in `words`: counted into the run (by the kind seen of it, a drop otherwise), said by
    /// the run's discipline. The word the gaps it opens say.
    fn ended(&self, words: &str) -> DataClientBusEnd {
        let run = lock(&self.run);
        let counted = run.refusals.ended(words);
        say_failure(&run.refusals, &counted, run.refusals.wait(), None);
        refused_says(counted.kind)
    }

    /// The session (or the handshake) saw a `CONERR`: the kept login is dropped if the guard allows, and the run knows
    /// its kind.
    fn saw_conerr(&self, code: &str, message: &str) {
        on_conerr(&self.state, self.relogin_after);
        lock(&self.run).refusals.saw_conerr(code, message);
    }

    /// The live session delivered its first update: the run ends (said once), and the login's free drop is back.
    fn delivered(&self) {
        self.delivered.store(true, Ordering::Relaxed);
        lock(&self.state).guard.delivered();
        let run = lock(&self.run);
        run.refusals.live();
        if let Some(recovery) = run.refusals.recovered(Instant::now) {
            say_recovered(recovery, None);
        }
    }

    /// Whether the live session has delivered an update.
    pub(crate) fn delivered_now(&self) -> bool {
        self.delivered.load(Ordering::Relaxed)
    }

    /// The kept login, or one `POST /session` for the Lightstreamer credentials, kept for every later dial until a
    /// `CONERR` drops them. `Err`: the failure's words and whether IG answered it with a credentials error.
    fn auth(&self) -> Result<LightstreamerAuthentication, (String, bool)> {
        if let Some(auth) = lock(&self.state).auth.clone() {
            return Ok(auth);
        }
        // IG ANSWERED with a credentials error (400, 401, a 403 whose code refuses the key): the same credentials
        // get the same answer, and a documented lockout (`error.security.too-many-failed-attempts`) waits at the end
        // of repeated tries, so the next dial waits the longest wait. A login that never reached IG, a 429, a 5xx or
        // a 403 that names an allowance or a code this bridge does not know is an ordinary drop. The text carries
        // IG's status and `errorCode`, never a credential.
        let session = IgSession::login(&self.config)
            .map_err(|e| (e.to_string(), login_refused_for_good(e.status, &e.message)))?;
        if session.lightstreamer_endpoint.is_empty() {
            return Err((NO_ENDPOINT.to_string(), false));
        }
        let auth = LightstreamerAuthentication {
            websocket_url: ls_websocket_url(&session.lightstreamer_endpoint),
            user: session.account_id.clone(),
            password: session.ls_password(),
            logged_in: Instant::now(),
        };
        lock(&self.state).auth = Some(auth.clone());
        // The operator's count of IG logins and sockets (the journal is its surface): one line per login here, one
        // per session in `open`, one per ending in the session's drop.
        tracing::info!(target: "vike_ig::feed::link", "IG market-data link: logged in (one login for every market-data subscription of this account)");
        Ok(auth)
    }
}

/// What a login with no Lightstreamer endpoint is said in.
const NO_ENDPOINT: &str = "login returned no lightstreamerEndpoint";

/// A `CONERR` arrived: drop the cached login if [`ReloginGuard`] allows, so the next dial logs in afresh.
fn on_conerr(state: &Mutex<LightstreamerLinkState>, relogin_after: Duration) {
    let mut state = lock(state);
    let age = state.auth.as_ref().map_or(Duration::ZERO, |a| a.logged_in.elapsed());
    if state.guard.allow(age, relogin_after) {
        state.auth = None;
    }
}

/// **The engine's dial of the account's one connection**: the kept login (or one), the WebSocket and the
/// `create_session` handshake. A failure is counted into the connection's run and said in its word: a login refused
/// for its credentials and a `CONERR` that is a verdict are IG's answer (`Stale`), anything else a transport end.
///
/// # Errors
/// The dial failed, in its words.
pub(crate) fn open(
    shared: &Arc<IgShared>,
    opts: &WebsocketSessionMarketOptions<'_>,
) -> Result<Box<dyn WebsocketSessionMarketStream + Send>, DataClientBusDialError> {
    let link = &shared.link;
    link.delivered.store(false, Ordering::Relaxed);
    let auth = match link.auth() {
        Ok(auth) => auth,
        Err((text, for_good)) => {
            if for_good {
                lock(&link.run).refusals.saw_login(&text);
            }
            let why = format!("login failed: {text}");
            let end = link.ended(&why);
            return Err(DataClientBusDialError { why, end });
        }
    };
    // The handshake is bounded by its own budget; the engine's stop is seen once it returns.
    let never = AtomicBool::new(false);
    match open_ls_session(&auth, opts.read_timeout, opts.connect_timeout, &never) {
        Ok(socket) => {
            tracing::info!(target: "vike_ig::feed::link", "IG market-data link: Lightstreamer session up (one socket for every market-data subscription of this account)");
            Ok(Box::new(LightstreamerSession::new(socket, Arc::clone(shared), auth.user)))
        }
        Err(HandshakeErr::Refused { code, message }) => {
            link.saw_conerr(&code, &message);
            let why = format!("CONERR,{code},{message}");
            let end = link.ended(&why);
            Err(DataClientBusDialError { why, end })
        }
        Err(HandshakeErr::Transport(why)) => {
            let end = link.ended(&why);
            Err(DataClientBusDialError { why, end })
        }
    }
}

/// The engine's message of `op` (`add` or `delete`) for `names`, which the session writes as TLCP `control`s.
pub(crate) fn op(op: &str, names: &[&str]) -> String {
    let mut message = op.to_string();
    for name in names {
        message.push('\n');
        message.push_str(name);
    }
    message
}

/// The `(data adapter, LS_group, schema)` of the stream `name` on the session of `account`: a quote stream's item is
/// named after the logged-in ACCOUNT (`PRICE:{account}:{epic}`, the `Pricing` adapter), a candle stream's is its name
/// (`CHART:{epic}:{scale}`, the `DEFAULT` adapter).
fn item(name: &str, account: &str) -> Option<(&'static str, String, String)> {
    if let Some(epic) = name.strip_prefix(QUOTE_PREFIX) {
        Some((QUOTE_ADAPTER, price_item(account, epic), QUOTE_SCHEMA.join(" ")))
    } else if name.starts_with("CHART:") {
        Some((CANDLE_ADAPTER, name.to_string(), CANDLE_SCHEMA.join(" ")))
    } else {
        None
    }
}

/// The session as the engine reads it (the module doc): its subscriptions numbered, every line a frame named by its
/// stream, the engine's `add`s and `delete`s written as `control`s.
pub(crate) struct LightstreamerSession<
    S: WebsocketSessionMarketStream = WebsocketSessionMarketStreamTungstenite,
> {
    socket: S,
    shared: Arc<IgShared>,
    /// The Lightstreamer user (the account id): `PRICE:{account}:{epic}` is named after it.
    account: String,
    /// Subscription id → the stream's wire name, and back.
    subs: HashMap<u32, String>,
    by_name: HashMap<String, u32>,
    /// The next subscription id of THIS session (ids are a session's own: a new one numbers from `1`).
    next_sub: u32,
    /// The rest of a WebSocket message, a frame a line.
    lines: VecDeque<String>,
    /// The session has delivered an update.
    delivered: bool,
    /// The session's end was counted into the connection's run.
    counted: bool,
}

impl<S: WebsocketSessionMarketStream> LightstreamerSession<S> {
    pub(crate) fn new(socket: S, shared: Arc<IgShared>, account: String) -> Self {
        Self {
            socket,
            shared,
            account,
            subs: HashMap::new(),
            by_name: HashMap::new(),
            next_sub: 1,
            lines: VecDeque::new(),
            delivered: false,
            counted: false,
        }
    }

    /// Count the session's end into the connection's run, once.
    fn count(&mut self, words: &str) {
        if !std::mem::replace(&mut self.counted, true) {
            let _ = self.shared.link.ended(words);
        }
    }

    /// The `control` that adds the stream `name` under a new subscription id, `None` for a name no item answers.
    fn add(&mut self, name: &str) -> Option<String> {
        let (adapter, group, schema) = item(name, &self.account)?;
        let sub = self.next_sub;
        self.next_sub += 1;
        self.subs.insert(sub, name.to_string());
        self.by_name.insert(name.to_string(), sub);
        Some(subscribe_request(sub, sub, adapter, "MERGE", &group, &schema, true))
    }

    /// The `control` that deletes the stream `name`'s subscription (and nothing else), `None` when it holds none.
    fn delete(&mut self, name: &str) -> Option<String> {
        let sub = self.by_name.remove(name)?;
        self.subs.remove(&sub);
        Some(unsubscribe_request(DELETE_REQUEST_BASE + sub, sub))
    }

    /// The wire name of subscription `id` (text), `""` for none this session holds.
    fn stream_of(&self, id: &str) -> &str {
        id.parse::<u32>().ok().and_then(|sub| self.subs.get(&sub)).map_or("", String::as_str)
    }

    /// **One TLCP line as the engine's frame**: `{name}\n{line}`, `name` the stream the line belongs to, empty for the
    /// session's own. A session that delivers ends the connection's run of failures (a SUBOK alone does not); a
    /// `CONERR`, `END` or `LOOP` is the session's end, counted.
    fn route_line(&mut self, line: &str) -> String {
        let (tag, rest) = line.split_once(',').unwrap_or((line, ""));
        let id = rest.split(',').next().unwrap_or("");
        let name = match tag {
            "U" | "SUBOK" | "EOS" | "CONF" | "CS" | "OV" | "UNSUB" => {
                if tag == "U" && !std::mem::replace(&mut self.delivered, true) {
                    self.shared.link.delivered();
                }
                self.stream_of(id).to_string()
            }
            "REQERR" if id.parse::<u32>().is_ok_and(|request| request < DELETE_REQUEST_BASE) => {
                self.stream_of(id).to_string()
            }
            "CONERR" => {
                if let Some(LightstreamerFrame::Conerr { code, message }) = parse_frame(line) {
                    self.shared.link.saw_conerr(&code, &message);
                    self.count(&format!("CONERR,{code},{message}"));
                }
                String::new()
            }
            "END" | "LOOP" => {
                self.count(line);
                String::new()
            }
            _ => String::new(),
        };
        format!("{name}\n{line}")
    }
}

impl<S: WebsocketSessionMarketStream> WebsocketSessionMarketStream for LightstreamerSession<S> {
    /// One line a frame; a socket that ended is the session's end, counted.
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        loop {
            if let Some(frame) = self.lines.pop_front() {
                return Ok(frame);
            }
            let text = match self.socket.read_frame() {
                Ok(text) => text,
                Err(WebsocketSessionUserError::Closed(why)) => {
                    self.count(&why);
                    return Err(WebsocketSessionUserError::Closed(why));
                }
                Err(timeout) => return Err(timeout),
            };
            // One WS message may bundle several CR-LF-terminated TLCP lines.
            for line in text.lines().map(str::trim_end).filter(|line| !line.is_empty()) {
                let frame = self.route_line(line);
                self.lines.push_back(frame);
            }
        }
    }

    /// The engine's `add` or `delete` of a stream, written as its `control`.
    fn send_text(&mut self, s: &str) -> Result<(), WebsocketSessionUserError> {
        let Some((op, names)) = s.split_once('\n') else { return self.socket.send_text(s) };
        for name in names.lines() {
            let control = match op {
                "add" => self.add(name),
                "delete" => self.delete(name),
                _ => None,
            };
            if let Some(control) = control {
                self.socket.send_text(&control)?;
            }
        }
        Ok(())
    }

    fn since_last_frame(&self) -> Duration {
        self.socket.since_last_frame()
    }
}

impl<S: WebsocketSessionMarketStream> Drop for LightstreamerSession<S> {
    /// The session is over. An end the engine's driver judged and this stream never saw (its ack or idle watchdog: a
    /// session silent past the row's subscribe-ack window) counts into the run like any other; a stop (the last stream
    /// let go) ends a session that was speaking, which is no failure. Nothing it saw is judged against the next one.
    fn drop(&mut self) {
        if !self.counted && self.socket.since_last_frame() >= silent_end() {
            self.count("no frame within the session's watchdog");
        }
        tracing::info!(target: "vike_ig::feed::link", subscriptions = self.subs.len(), "IG market-data link: Lightstreamer session ended");
        self.shared.session_over();
    }
}

/// How long a session must have been silent for its end (the driver's, unseen here) to count as a failure.
fn silent_end() -> Duration {
    spec::row(VENUE.word()).ack_timeout.unwrap_or(Duration::from_secs(10))
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
