//! **The door's HTTP** (decision 0320): the accept loop, one thread per connection, and the routes.
//!
//! - `POST /mcp`: Streamable HTTP over the session's `vike_mcp::serve`. A request without `Mcp-Session-Id` that is an
//!   `initialize` opens a session and answers its id in that header; any other message without one is served by a
//!   session of its own that closes once answered (a client that keeps no session; its preview tokens outlive it,
//!   `crate::accesshub_cli::session_server`). A request is answered as
//!   `application/json`, or, when its answer is not back within [`KEEP_ALIVE`] and the client takes
//!   `text/event-stream`, as a stream of `: alive` comments every [`KEEP_ALIVE`] and then the answer as its one event: a
//!   proxy in front (Cloudflare waits 100 s for a byte) does not cut a long backtest. A notification or a client's
//!   response is 202. A message the session's pipe has no room for (`crate::session::PIPE_LINES` lines its server has
//!   not read yet) is 429 and queued nowhere. A batch (a JSON array) is 400: MCP has none since 2025-06-18.
//! - `DELETE /mcp`: closes the session; what it started is still answered.
//! - `GET /mcp`: 405, the server sends nothing of its own. `GET /.well-known/oauth-protected-resource` (and `…/mcp`):
//!   the resource's metadata (`vike_hub_protocol::pass::resource_metadata`), from `config.accesshub_public_url` and
//!   `config.accesshub_auth_server`; 404 without either. Anything else: 404.
//! - `GET /v1/ws`: the page's WebSocket to the research hubs (`crate::ws`): its `Origin` must be allowed, its pass
//!   is its first message, single use.
//! - `POST /v1/device/start`, `/v1/device/token` and `/v1/device/confirm`: a PC's device key registered through the
//!   browser (`crate::device`); `OPTIONS /v1/device/confirm` answers a page's CORS preflight, and a confirmation from
//!   an allowed origin is answered with `Access-Control-Allow-Origin` so the page reads why it was refused.
//! - `GET /v1/tunnel/backtesthub` and `/v1/tunnel/datahub`: a PC's hub connection carried over a WebSocket
//!   (`crate::tunnel`), its handshake the hub's own; no page's (a request with an `Origin` is 403).
//! - `/mcp/<pass>` is `/mcp` with its pass in the address, which the check never takes (a 401): only a local pass
//!   rode there, and the door takes none since 2026-12-13. ⚠ No path is logged here; one that ever is goes through
//!   `vike_hub_protocol::pass::redacted_path`.
//!
//! Every `/mcp` request carries a pass ([`crate::pass::PassCheck`]), or it is 401 with row 10.3's challenge
//! (`vike_hub_protocol::pass::challenge`) and reaches no session. A request whose `Origin` is not one of
//! `config.accesshub_allowed_origins` is 403 (the MCP transport's DNS-rebinding rule). A session is its caller's
//! (`vike_hub_protocol::pass::Caller::binds`): another user's is 403, and one opened under another tariff is closed
//! and 404, so the client starts a new one. At most [`MAX_SESSIONS`] sessions live, [`MAX_SESSIONS_PER_USER`] a user,
//! kept, one-message and closed-with-a-run-still-answering alike: each counts until its server's thread ends, and a
//! new one past either bound is 429. One idle for [`SESSION_IDLE`] with nothing waiting is closed.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vike_hub_protocol::device::{
    DEVICE_CONFIRM_PATH, DEVICE_START_PATH, DEVICE_TOKEN_PATH, TUNNEL_PATH_PREFIX,
};
use vike_hub_protocol::limits::ConnSlot;
use vike_hub_protocol::pass::{
    Caller, MCP_PATH, RESOURCE_METADATA_PATH, RefusalPass, ReplayLog, challenge, resource_metadata,
};
use vike_hub_protocol::plane::Plane;
use vike_transport::server::{
    Request, RequestError, RequestReader, ServerStream, write_chunk, write_chunked_head,
    write_last_chunk, write_response,
};
use vike_transport::tls::TlsServer;
use vike_utility::mutex::lock;

use crate::device::{self, Registrations};
use crate::pass::PassCheck;
use crate::session::{Sent, Session, Unsent};
use crate::tunnel::Tunnels;
use crate::ws::{PASS_WAIT, WsHubs};

/// The most connections served at once; one more is dropped without a reply.
pub(crate) const MAX_CONNECTIONS: usize = 256;
/// The most sessions live at once (their server's thread running).
pub(crate) const MAX_SESSIONS: usize = 64;
/// The most sessions one user holds live.
pub(crate) const MAX_SESSIONS_PER_USER: usize = 4;
/// A session that took no message this long, with no request waiting, is closed.
pub(crate) const SESSION_IDLE: Duration = Duration::from_secs(30 * 60);
/// How long a request's answer may take before its response becomes a stream, and the gap between its `: alive`
/// comments: well under the 100 s a proxy in front waits for a byte.
pub(crate) const KEEP_ALIVE: Duration = Duration::from_secs(15);
/// The TLS handshake's deadline.
const TLS_HANDSHAKE: Duration = Duration::from_secs(10);
/// A connection's first request is read whole within this.
const REQUEST_READ: Duration = Duration::from_secs(30);
/// A kept-alive connection waits this long for its next request, read whole.
const CONNECTION_IDLE: Duration = Duration::from_secs(60);
/// A socket write that makes no progress this long fails, and its connection with it.
const SOCKET_WRITE: Duration = Duration::from_secs(30);

/// The session's header (lower-cased, as `Request::header` reads any case).
const SESSION_HEADER: &str = "mcp-session-id";

/// **What each user holds live, bounded**: at most `most` a user and `most_all` in all, each hold given back when its
/// [`UserHold`] drops. The door's sessions, its `/v1/ws` connections and a PC's tunnels are each counted by one.
pub(crate) struct PerUser {
    most: usize,
    most_all: usize,
    live: Arc<Mutex<HashMap<String, usize>>>,
}

/// One of a user's holds, given back on drop.
pub(crate) struct UserHold {
    live: Arc<Mutex<HashMap<String, usize>>>,
    sub: String,
}

impl PerUser {
    /// At most `most` holds a user, `most_all` in all.
    pub(crate) fn new(most: usize, most_all: usize) -> PerUser {
        PerUser { most, most_all, live: Arc::default() }
    }

    /// One more hold for `sub`, or `None` when it holds `most` already or all together hold `most_all`.
    pub(crate) fn enter(&self, sub: &str) -> Option<UserHold> {
        let mut live = lock(&self.live);
        let all: usize = live.values().sum();
        if all >= self.most_all || live.get(sub).copied().unwrap_or(0) >= self.most {
            return None;
        }
        *live.entry(sub.to_string()).or_default() += 1;
        Some(UserHold { live: Arc::clone(&self.live), sub: sub.to_string() })
    }
}

impl Drop for UserHold {
    fn drop(&mut self) {
        let mut live = lock(&self.live);
        if let Some(held) = live.get_mut(&self.sub) {
            *held -= 1;
            if *held == 0 {
                live.remove(&self.sub);
            }
        }
    }
}

/// What the door serves: the pass check, the server each session gets, the rows the routes read, the open sessions,
/// and what `/v1/ws` dials and remembers.
pub(crate) struct Door {
    pub(crate) pass: Box<dyn PassCheck>,
    open_server: Box<dyn Fn(&Caller) -> vike_mcp::Server + Send + Sync>,
    allowed_origins: Vec<String>,
    public_url: Option<String>,
    auth_server: Option<String>,
    keep_alive: Duration,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    /// Every session's server thread, kept or not, counted per user until it ends.
    session_threads: PerUser,
    /// The two research hubs a `/v1/ws` connection dials; `None`: the route is 404.
    pub(crate) ws: Option<WsHubs>,
    /// Every live `/v1/ws` connection whose pass named its user, counted per user.
    pub(crate) ws_sockets: PerUser,
    /// Every `/v1/ws` pass seen, until it expires: each is taken once.
    pub(crate) replay: ReplayLog,
    /// How long a `/v1/ws` connection has to send its pass.
    pub(crate) pass_wait: Duration,
    /// A PC's device registrations (`/v1/device/*`); `None`: no `config.accesshub_device_page`, every one 404.
    pub(crate) registrations: Option<Registrations>,
    /// What a PC's tunnel (`/v1/tunnel/*`) dials and counts; `None`: the route is 404.
    pub(crate) tunnels: Option<Tunnels>,
    /// A `/v1/ws` page's heartbeat: a ping this often, and how long the page has to answer one
    /// (`vike_cloud_tunnel::pump::KEEP_ALIVE` and `PONG_WAIT`, which every tunnel beats by too).
    pub(crate) heartbeat: (Duration, Duration),
}

impl Door {
    /// A door checking passes with `pass`, giving each session `open_server`'s server; `allowed_origins` is
    /// `config.accesshub_allowed_origins` (comma-separated), `public_url` `config.accesshub_public_url` and
    /// `auth_server` `config.accesshub_auth_server`.
    pub(crate) fn new(
        pass: Box<dyn PassCheck>,
        open_server: Box<dyn Fn(&Caller) -> vike_mcp::Server + Send + Sync>,
        allowed_origins: Option<&str>,
        public_url: Option<&str>,
        auth_server: Option<&str>,
    ) -> Door {
        let origin = |o: &str| o.trim().trim_end_matches('/').to_string();
        let allowed_origins = allowed_origins
            .map(|list| list.split(',').map(origin).filter(|o| !o.is_empty()).collect())
            .unwrap_or_default();
        Door {
            pass,
            open_server,
            allowed_origins,
            public_url: public_url.map(origin),
            auth_server: auth_server.map(str::to_string),
            keep_alive: KEEP_ALIVE,
            sessions: Mutex::default(),
            session_threads: PerUser::new(MAX_SESSIONS_PER_USER, MAX_SESSIONS),
            ws: None,
            ws_sockets: PerUser::new(crate::ws::PER_USER, MAX_CONNECTIONS),
            replay: ReplayLog::default(),
            pass_wait: PASS_WAIT,
            registrations: None,
            tunnels: None,
            heartbeat: (vike_cloud_tunnel::pump::KEEP_ALIVE, vike_cloud_tunnel::pump::PONG_WAIT),
        }
    }

    /// The same door beating a page's `/v1/ws` every `every`, a page gone `wait` after an unanswered ping, so a test
    /// sees both in milliseconds.
    #[cfg(test)]
    pub(crate) fn with_heartbeat(mut self, every: Duration, wait: Duration) -> Door {
        self.heartbeat = (every, wait);
        self
    }

    /// The same door registering PCs' device keys (`/v1/device/*`) into `registrations`.
    pub(crate) fn with_registrations(mut self, registrations: Registrations) -> Door {
        self.registrations = Some(registrations);
        self
    }

    /// The same door carrying PCs' tunnels (`/v1/tunnel/*`) over `tunnels`.
    pub(crate) fn with_tunnels(mut self, tunnels: Tunnels) -> Door {
        self.tunnels = Some(tunnels);
        self
    }

    /// The same door serving `/v1/ws` over `hubs`.
    pub(crate) fn with_ws(mut self, hubs: WsHubs) -> Door {
        self.ws = Some(hubs);
        self
    }

    /// The same door giving a `/v1/ws` connection `wait` for its pass, so a test sees the close in milliseconds.
    #[cfg(test)]
    pub(crate) fn with_pass_wait(mut self, wait: Duration) -> Door {
        self.pass_wait = wait;
        self
    }

    /// The same door with `keep_alive` in place of [`KEEP_ALIVE`], so a test sees a stream in milliseconds.
    #[cfg(test)]
    pub(crate) fn with_keep_alive(mut self, keep_alive: Duration) -> Door {
        self.keep_alive = keep_alive;
        self
    }

    /// The open session `id`, if it is `caller`'s; else the status to answer.
    fn session(&self, id: &str, caller: &Caller) -> Result<Arc<Session>, u16> {
        let mut sessions = lock(&self.sessions);
        let Some(session) = sessions.get(id) else { return Err(404) };
        match caller.binds(&session.caller) {
            Ok(()) => Ok(Arc::clone(session)),
            Err(RefusalPass::OtherTariff) => {
                // Opened under another tariff: the client starts a new session under this one.
                if let Some(old) = sessions.remove(id) {
                    old.close();
                }
                Err(404)
            }
            Err(_) => Err(403),
        }
    }

    /// A new session for `caller`: kept under a fresh id when `keep`, else used for one message. Either is 429 past
    /// [`MAX_SESSIONS_PER_USER`] or [`MAX_SESSIONS`] live session threads.
    fn open(&self, caller: &Caller, keep: bool) -> Result<(Arc<Session>, Option<String>), u16> {
        let hold = self.session_threads.enter(&caller.sub).ok_or(429_u16)?;
        let session =
            Session::open(caller.clone(), (self.open_server)(caller), hold).map_err(|e| {
                tracing::warn!(error = %e, "accesshub: no thread for a session");
                503_u16
            })?;
        if !keep {
            return Ok((session, None));
        }
        let Some(id) = session_id() else {
            session.close();
            return Err(503);
        };
        lock(&self.sessions).insert(id.clone(), Arc::clone(&session));
        Ok((session, Some(id)))
    }

    /// Close every session idle past [`SESSION_IDLE`] or whose server ended.
    fn sweep(&self) {
        let now = Instant::now();
        lock(&self.sessions).retain(|_, session| {
            let keep = session.is_open() && !session.idle_past(now, SESSION_IDLE);
            if !keep {
                session.close();
            }
            keep
        });
    }

    /// Whether a request from `origin` is taken.
    pub(crate) fn takes_origin(&self, origin: &str) -> bool {
        let origin = origin.trim().trim_end_matches('/');
        self.allowed_origins.iter().any(|allowed| allowed == origin)
    }
}

/// 128 random bits as hex: a session's id, which no one can guess.
fn session_id() -> Option<String> {
    let mut bytes = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).ok()?;
    Some(vike_utility::hex::hex_lower(&bytes))
}

/// **Serve `listener` until the process ends**: each connection on a thread of its own, at most [`MAX_CONNECTIONS`],
/// through TLS when `tls` is given.
pub(crate) fn serve(listener: &TcpListener, door: &Arc<Door>, tls: Option<&TlsServer>) {
    let live = Arc::new(AtomicUsize::new(0));
    for incoming in listener.incoming() {
        let sock = match incoming {
            Ok(sock) => sock,
            Err(e) => {
                tracing::warn!(error = %e, "accesshub: accept failed, continuing");
                continue;
            }
        };
        // Reserved before the spawn and released by the thread's own slot (the backtesthub's accept loop).
        let taken = live.fetch_add(1, Ordering::AcqRel) + 1;
        let slot = ConnSlot(Arc::clone(&live));
        if taken > MAX_CONNECTIONS {
            tracing::warn!(peer = ?sock.peer_addr().ok(), "accesshub: connection refused, at MAX_CONNECTIONS");
            continue;
        }
        let (door, tls) = (Arc::clone(door), tls.cloned());
        let spawned = std::thread::Builder::new().name("accesshub-conn".into()).spawn(move || {
            let _slot = slot;
            connection(&door, sock, tls.as_ref());
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "accesshub: no thread for a connection, refused it");
        }
    }
}

/// One connection: its TLS handshake when `tls`, then its requests.
fn connection(door: &Door, mut sock: TcpStream, tls: Option<&TlsServer>) {
    // A failed option leaves the OS default; the request deadlines still hold.
    let _ = sock.set_write_timeout(Some(SOCKET_WRITE));
    let _ = sock.set_nodelay(true);
    match tls {
        None => exchange(door, &mut sock),
        Some(tls) => match vike_transport::tls::accept(tls, sock, Instant::now() + TLS_HANDSHAKE) {
            Ok(mut stream) => exchange(door, &mut stream),
            Err(e) => tracing::debug!(error = %e, "accesshub: a TLS handshake failed"),
        },
    }
}

/// The connection's requests in turn, until it closes, a read fails or an answer cannot be written; a `/v1/ws`
/// upgrade takes the connection over.
fn exchange<S: ServerStream + Read>(door: &Door, stream: &mut S) {
    let mut reader = RequestReader::default();
    let mut first = true;
    loop {
        let wait = if first { REQUEST_READ } else { CONNECTION_IDLE };
        let request = match reader.next(stream, Instant::now() + wait) {
            Ok(request) => request,
            // A kept-alive connection the client left idle ends without a word.
            Err(RequestError::TimedOut) if !first => return,
            Err(e) => {
                if let Some(status) = e.status() {
                    let _ = write_response(stream, status, &[("Connection", "close")], b"");
                }
                return;
            }
        };
        first = false;
        let answered = match route(&request) {
            // An upgrade takes the connection over: nothing HTTP follows on it.
            Route::Ws => return crate::ws::upgrade(door, &request, reader.into_leftover(), stream),
            Route::Tunnel(plane) => {
                return crate::tunnel::upgrade(
                    door,
                    plane,
                    &request,
                    reader.into_leftover(),
                    stream,
                );
            }
            route => handle(door, route, &request, stream),
        };
        if answered.is_err() || request.wants_close() {
            return;
        }
    }
}

/// **The door's routes, the ONE table**: what a request's method and path ask for. A new route is an arm of
/// [`route`] and of [`handle`] (or of `exchange`, for one that takes the connection over, as `/v1/ws` does).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route<'a> {
    /// `POST /mcp` (or `/mcp/<pass>`, its path kept for the pass check): one JSON-RPC message.
    McpPost(&'a str),
    /// `DELETE /mcp` (or `/mcp/<pass>`): the session closes.
    McpDelete(&'a str),
    /// Any other method on `/mcp`: 405.
    McpOther,
    /// `GET /.well-known/oauth-protected-resource` (suffix `""`) and its `/mcp` form (suffix `/mcp`).
    Metadata(&'static str),
    /// `/v1/ws`: the page's WebSocket (`crate::ws`), which takes the connection over.
    Ws,
    /// `POST /v1/device/start` (`crate::device`).
    DeviceStart,
    /// `POST /v1/device/token`.
    DeviceToken,
    /// `POST /v1/device/confirm`.
    DeviceConfirm,
    /// `OPTIONS /v1/device/confirm`: a page's CORS preflight.
    DevicePreflight,
    /// `/v1/tunnel/<hub>`: a PC's hub connection (`crate::tunnel`), which takes the connection over.
    Tunnel(Plane),
    /// Anything else: 404.
    NotFound,
}

/// The route `request` asks for.
fn route(request: &Request) -> Route<'_> {
    let path = request.path.split('?').next().unwrap_or_default();
    // `/mcp/<pass>`: the endpoint with its pass in the address (the module doc).
    let mcp =
        path == MCP_PATH || path.strip_prefix(MCP_PATH).is_some_and(|rest| rest.starts_with('/'));
    match request.method.as_str() {
        _ if path == crate::ws::WS_PATH => Route::Ws,
        _ if path.starts_with(TUNNEL_PATH_PREFIX) => {
            crate::tunnel::plane_of(path).map_or(Route::NotFound, Route::Tunnel)
        }
        "POST" if path == DEVICE_START_PATH => Route::DeviceStart,
        "POST" if path == DEVICE_TOKEN_PATH => Route::DeviceToken,
        "POST" if path == DEVICE_CONFIRM_PATH => Route::DeviceConfirm,
        "OPTIONS" if path == DEVICE_CONFIRM_PATH => Route::DevicePreflight,
        "POST" if mcp => Route::McpPost(path),
        "DELETE" if mcp => Route::McpDelete(path),
        _ if mcp => Route::McpOther,
        "GET" if path == RESOURCE_METADATA_PATH => Route::Metadata(""),
        "GET" if path.strip_prefix(RESOURCE_METADATA_PATH) == Some(MCP_PATH) => {
            Route::Metadata(MCP_PATH)
        }
        _ => Route::NotFound,
    }
}

/// One HTTP request's answer on `route`, written to `out`.
fn handle(
    door: &Door,
    route: Route<'_>,
    request: &Request,
    out: &mut impl Write,
) -> io::Result<()> {
    if let Some(origin) = request.header("origin")
        && !door.takes_origin(origin)
    {
        return write_response(out, 403, &[], b"");
    }
    match route {
        Route::McpPost(path) => post(door, request, path, out),
        Route::McpDelete(path) => delete(door, request, path, out),
        Route::McpOther => write_response(out, 405, &[("Allow", "POST, DELETE")], b""),
        Route::Metadata(suffix) => metadata(door, suffix, out),
        Route::DeviceStart => {
            let now_s = crate::pass::now_s();
            device_answer(
                out,
                &[],
                &device::start(door.registrations.as_ref(), &request.body, now_s),
            )
        }
        Route::DeviceToken => {
            device_answer(out, &[], &device::token(door.registrations.as_ref(), &request.body))
        }
        Route::DeviceConfirm => {
            let regs = door.registrations.as_ref();
            let now_s = crate::pass::now_s();
            let answer =
                device::confirm(regs, door.pass.as_ref(), &door.replay, &request.body, now_s);
            device_answer(out, &cors(request), &answer)
        }
        Route::DevicePreflight => {
            let mut headers = cors(request);
            headers.extend([
                ("Access-Control-Allow-Methods", "POST"),
                ("Access-Control-Allow-Headers", "content-type"),
                ("Access-Control-Max-Age", "600"),
            ]);
            write_response(out, 204, &headers, b"")
        }
        // `exchange` hands an upgrade to its module before this table is asked.
        Route::Ws | Route::Tunnel(_) | Route::NotFound => write_response(out, 404, &[], b""),
    }
}

/// The CORS headers a page's answer carries: its own origin, which `handle` already took (a request with another is
/// 403), so the page reads the answer; none for a request with no `Origin` (no page's).
fn cors(request: &Request) -> Vec<(&'static str, &str)> {
    request
        .header("origin")
        .map(|origin| vec![("Access-Control-Allow-Origin", origin.trim()), ("Vary", "Origin")])
        .unwrap_or_default()
}

/// A device route's `answer`, as JSON, under `headers`.
fn device_answer(
    out: &mut impl Write,
    headers: &[(&str, &str)],
    answer: &device::Answer,
) -> io::Result<()> {
    let mut all = headers.to_vec();
    all.extend([("Content-Type", "application/json"), ("Cache-Control", "no-store")]);
    write_response(out, answer.status, &all, answer.body.as_bytes())
}

/// The caller the request's pass names (its `Authorization` header, or `path`'s), or `None`.
fn caller_of(door: &Door, request: &Request, path: &str) -> Option<Caller> {
    door.pass.caller(request.header("authorization"), path)
}

/// The 401 a request without a good pass gets.
fn unauthorized(door: &Door, out: &mut impl Write) -> io::Result<()> {
    let challenge = challenge(door.public_url.as_deref());
    write_response(out, 401, &[("WWW-Authenticate", challenge.as_str())], b"")
}

/// `POST /mcp`: one JSON-RPC message.
fn post(door: &Door, request: &Request, path: &str, out: &mut impl Write) -> io::Result<()> {
    let Some(caller) = caller_of(door, request, path) else {
        return unauthorized(door, out);
    };
    if let Some(version) = request.header("mcp-protocol-version")
        && !vike_mcp::speaks_protocol_version(version.trim())
    {
        return write_response(
            out,
            400,
            &[],
            b"an MCP-Protocol-Version this server does not speak",
        );
    }
    let message = match serde_json::from_slice::<Value>(&request.body) {
        Ok(message @ Value::Object(_)) => message,
        Ok(Value::Array(_)) => {
            return write_response(out, 400, &[], b"a JSON-RPC batch is not taken");
        }
        _ => return write_response(out, 400, &[], b"the body is not one JSON-RPC message"),
    };
    // One line, whatever the client's layout: the session's server reads a message per line.
    let mut line = serde_json::to_vec(&message).map_err(io::Error::other)?;
    line.push(b'\n');
    let method = message.get("method").and_then(Value::as_str);
    door.sweep();
    let held = request.header(SESSION_HEADER).map(str::trim);
    let opened = match held {
        Some(id) => door.session(id, &caller).map(|session| (session, None)),
        None => door.open(&caller, method == Some("initialize")),
    };
    let (session, new_id) = match opened {
        Ok(opened) => opened,
        Err(status) => return write_response(out, status, &[], b""),
    };
    let answered = deliver(door, &session, &message, line, new_id.as_deref(), request, out);
    if held.is_none() && new_id.is_none() {
        session.close(); // served one message: a session of its own, gone with its answer
    }
    answered
}

/// Hand `message` (`line`) to `session` and write what comes back.
fn deliver(
    door: &Door,
    session: &Session,
    message: &Value,
    line: Vec<u8>,
    new_id: Option<&str>,
    request: &Request,
    out: &mut impl Write,
) -> io::Result<()> {
    let id = message.get("id").filter(|id| !id.is_null());
    let (Some(_), Some(id)) = (message.get("method"), id) else {
        // A notification or a client's response: nothing answers it. A cancel lets its request go.
        if message.get("method").and_then(Value::as_str) == Some("notifications/cancelled")
            && let Some(cancelled) = message.pointer("/params/requestId")
        {
            session.forget(&cancelled.to_string());
        }
        return match session.send(line) {
            Ok(()) => write_response(out, 202, &[], b""),
            Err(Unsent::Full) => pipe_full(out),
            Err(Unsent::Gone) => write_response(out, 404, &[], b""),
        };
    };
    let waiting = match session.request(&id.to_string(), line) {
        Sent::Waiting(waiting) => waiting,
        Sent::Duplicate => {
            return write_response(out, 400, &[], b"a request with this id is already waiting");
        }
        Sent::Full => return pipe_full(out),
        Sent::Gone => return write_response(out, 404, &[], b""),
    };
    let headers: Vec<(&str, &str)> = new_id.map(|id| ("Mcp-Session-Id", id)).into_iter().collect();
    let streams =
        request.header("accept").is_some_and(|accept| accept.contains("text/event-stream"));
    answer(out, &waiting, id, door.keep_alive, streams, &headers)
}

/// The 429 a message gets when its session's pipe is full: nothing was queued.
fn pipe_full(out: &mut impl Write) -> io::Result<()> {
    let why = b"too many messages of this session wait to be read: ask again shortly";
    write_response(out, 429, &[("Retry-After", "1")], why)
}

/// The answer `waiting` brings, as JSON; or, when it takes longer than `keep_alive` and the client `streams`, as a
/// stream of `: alive` comments and then the answer as one event. A session that ended first answers an error.
fn answer(
    out: &mut impl Write,
    waiting: &Receiver<Vec<u8>>,
    id: &Value,
    keep_alive: Duration,
    streams: bool,
    headers: &[(&str, &str)],
) -> io::Result<()> {
    let first = if streams {
        waiting.recv_timeout(keep_alive)
    } else {
        waiting.recv().map_err(|_| RecvTimeoutError::Disconnected)
    };
    let mut all = headers.to_vec();
    match first {
        Ok(line) => {
            all.push(("Content-Type", "application/json"));
            return write_response(out, 200, &all, &line);
        }
        Err(RecvTimeoutError::Disconnected) => {
            all.push(("Content-Type", "application/json"));
            return write_response(out, 200, &all, &ended(id));
        }
        Err(RecvTimeoutError::Timeout) => {}
    }
    all.extend([("Content-Type", "text/event-stream"), ("Cache-Control", "no-cache")]);
    write_chunked_head(out, 200, &all)?;
    let line = loop {
        write_chunk(out, b": alive\n\n")?;
        match waiting.recv_timeout(keep_alive) {
            Ok(line) => break line,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break ended(id),
        }
    };
    let mut event = b"event: message\ndata: ".to_vec();
    event.extend_from_slice(&line);
    event.extend_from_slice(b"\n\n");
    write_chunk(out, &event)?;
    write_last_chunk(out)
}

/// The JSON-RPC error a request gets when its session ended (or it was cancelled) before its answer.
fn ended(id: &Value) -> Vec<u8> {
    let message = "the session ended before this request was answered";
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": message}})
        .to_string()
        .into_bytes()
}

/// `DELETE /mcp`: the session closes; what it started is still answered.
fn delete(door: &Door, request: &Request, path: &str, out: &mut impl Write) -> io::Result<()> {
    let Some(caller) = caller_of(door, request, path) else {
        return unauthorized(door, out);
    };
    let Some(id) = request.header(SESSION_HEADER).map(str::trim) else {
        return write_response(out, 400, &[], b"no Mcp-Session-Id");
    };
    match door.session(id, &caller) {
        Ok(session) => {
            lock(&door.sessions).remove(id);
            session.close();
            write_response(out, 200, &[], b"")
        }
        Err(status) => write_response(out, status, &[], b""),
    }
}

/// RFC 9728's document of the resource `public_url` + `suffix` (`""` at the bare path, `/mcp` at its `/mcp` form).
fn metadata(door: &Door, suffix: &str, out: &mut impl Write) -> io::Result<()> {
    match resource_metadata(door.public_url.as_deref(), door.auth_server.as_deref(), suffix) {
        Some(body) => {
            write_response(out, 200, &[("Content-Type", "application/json")], body.as_bytes())
        }
        None => write_response(out, 404, &[], b""),
    }
}

#[cfg(test)]
#[path = "door_tests.rs"]
mod tests;
