//! **`/v1/ws`, the page's door** (the research-cloud plan's row 10.6, decision 0320): a WebSocket a page of the site
//! opens to the two research hubs, carrying their own JSON bodies.
//!
//! - **Before the upgrade.** The request's `Origin` must be one of `config.accesshub_allowed_origins`, or it is 403
//!   with no upgrade: a page of another site cannot ride a signed-in browser in (cross-site WebSocket hijacking), and
//!   a request with no `Origin` is no page of the site. A request that is no WebSocket upgrade is 400.
//! - **The pass.** The first message, within [`PASS_WAIT`], is `{"pass":"<pass>"}`: a site pass for this route (row
//!   10.3's `vike_hub_protocol::pass::Judge::check` on `Route::Ws`, a life of at most two minutes), and single use
//!   (`vike_hub_protocol::pass::ReplayLog`). A browser cannot put `Authorization` on a WebSocket, and a pass in the
//!   address would land in every log on its way. No pass in time, a refused or a replayed one: the connection is
//!   closed (1008), the close's reason the refusal's id.
//! - **The envelope.** Every later message is `{"id":7,"hub":"backtesthub"|"datahub","request":{…}}`, `request` the
//!   hub's own request body (the externally tagged serde JSON of its client's `Request`). The door reads it as that
//!   type and judges it as every hub judges a person ([`role_may`] at `backtester` over the client's
//!   `command_roles`, the one judge): a command `backtester` may not send is refused HERE and no hub is dialled. An
//!   open one is sent on a connection of its own, in JSON, dialled as the door's device acting for the pass's user
//!   and tariff (row 10.4), under the process's dial slots (row 10.5).
//! - **The answers.** Each frame of the hub's reply is `{"id":7,"reply":<frame>}` while it is a progress frame
//!   (`vike_hub_protocol::progress`), and the frame that ends it is `{"id":7,"end":<frame>}`: the end the hub's own
//!   client reads (`vike_backtesthub_client::BacktesthubClient::job_result`). A refusal of the door's own (a closed
//!   command, a request that does not decode, a hub that gave no answer, a reply that is not JSON) ends its request as
//!   the hubs' refusal frame does: `{"id":7,"end":{"Refused":{"id":…,"text":…}}}`.
//! - **Bounds.** A user holds at most [`PER_USER`] live connections: one more is closed (1013) with the reason
//!   `accesshub.ws.per_user` once its pass names the user, before anything is dialled. A message is at most
//!   `vike_transport::server::MAX_BODY_BYTES`, as a `/mcp` body; at most [`IN_FLIGHT`] requests of one connection
//!   wait on an answer (one more is refused `accesshub.ws.busy`, ask again); a connection with none waiting that sent
//!   nothing for `crate::door::SESSION_IDLE` is closed. A message that is no envelope (not a JSON object with an
//!   `id`) closes the connection (1008).
//! - **The heartbeat.** A ping every `vike_cloud_tunnel::pump::KEEP_ALIVE` (30 s), so a proxy in front (Cloudflare cuts a
//!   WebSocket silent for 100 s) never cuts a page that only waits; a page that answers nothing within
//!   `vike_cloud_tunnel::pump::PONG_WAIT` (20 s) of one is gone, closed 1001 `accesshub.ws.no_pong`. A PC's tunnels beat the
//!   same way (`vike_cloud_tunnel::pump::Heartbeat`).
//!
//! The page's types are `crates/vike-accesshub/ws-schema/ws.schema.json`, rendered from the hub clients' own wire
//! enums (`ws_schema_tests.rs`); the site makes its TypeScript from it.

use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tungstenite::protocol::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{Message, WebSocket};
use vike_backtesthub_client::proto as backtest;
use vike_datahub_client::proto as data;
use vike_hub_protocol::access::{CommandRoles, Role, role_may};
use vike_hub_protocol::auth::{
    BACKTESTHUB_DOMAIN, DATAHUB_DOMAIN, Domain, HubKeys, Scope, VerbScope,
};
use vike_hub_protocol::call::{HubCallError, RefusalHubAccess};
use vike_hub_protocol::conn::HubConnection;
use vike_hub_protocol::limits::ConnSlot;
use vike_hub_protocol::pass::{Caller, RefusalPass};
use vike_hub_protocol::plane::{Plane, frame_tag};
use vike_hub_protocol::progress::{PROGRESS_STALL_FLOOR, stall_bound};
use vike_hub_protocol::refusal::{HubRefusal, RefusalHubLoop};
use vike_transport::server::{
    MAX_BODY_BYTES, Request, ServerStream, accept_websocket, websocket_accept_key, write_response,
};
use vike_transport::websocket::is_timeout;

use vike_cloud_tunnel::pump::{Beat, Heartbeat};

use crate::door::{Door, SESSION_IDLE};
use crate::refusals::RefusalWs;

/// The page's WebSocket path.
pub(crate) const WS_PATH: &str = "/v1/ws";
/// How long a connection has to send its pass, its first message.
pub(crate) const PASS_WAIT: Duration = Duration::from_secs(5);
/// The most requests of one connection waiting on an answer at once.
pub(crate) const IN_FLIGHT: usize = 4;
/// The most live connections one user holds.
pub(crate) const PER_USER: usize = 4;
/// How long one read of the socket waits before the answers waiting to go out are written: the delay an answer may
/// take on its way, never more.
const POLL: Duration = Duration::from_millis(25);

/// What the page's connections dial: the two research hubs' addresses, and the keys a caller's requests go under
/// (`crate::accesshub_cli::session_keys`: the door's device acting for the caller, under the process's dial slots).
pub(crate) struct WsHubs {
    pub(crate) backtest: String,
    pub(crate) datahub: String,
    pub(crate) keys: Box<dyn Fn(&Caller) -> HubKeys + Send + Sync>,
}

/// The first message: the pass, and nothing else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PassMessage {
    pass: String,
}

/// Every later message: the id its answers carry, the hub, and the request as that hub's body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    #[serde(rename = "id")]
    _id: u64,
    hub: String,
    request: Value,
}

/// **`GET /v1/ws`**: the origin and the upgrade judged, then the connection served until it closes. `leftover` is what
/// the request read took past the request.
pub(crate) fn upgrade<S: ServerStream + Read>(
    door: &Door,
    request: &Request,
    leftover: Vec<u8>,
    stream: &mut S,
) {
    let closing = [("Connection", "close")];
    if !request.header("origin").is_some_and(|origin| door.takes_origin(origin)) {
        let _ = write_response(stream, 403, &closing, b"");
        return;
    }
    let Some(hubs) = door.ws.as_ref() else {
        let _ = write_response(stream, 404, &closing, b"");
        return;
    };
    let Some(key) = websocket_accept_key(request) else {
        let _ = write_response(stream, 400, &closing, b"a WebSocket upgrade is asked here");
        return;
    };
    let Ok(mut ws) = accept_websocket(stream, &key, leftover, MAX_BODY_BYTES) else { return };
    let Some(caller) = pass(door, &mut ws) else { return };
    // Held for the connection's life: one of the user's live connections.
    let Some(_live) = door.ws_sockets.enter(&caller.sub) else {
        let refusal = RefusalWs::PerUser { most: PER_USER };
        return close(&mut ws, CloseCode::Again, refusal.id().word());
    };
    serve(hubs, &caller, &mut ws, door.heartbeat);
}

/// The caller the connection's first message names, within the door's pass wait; `None` once the connection was
/// closed under the refusal's id.
fn pass<S: ServerStream + Read>(door: &Door, ws: &mut WebSocket<&mut S>) -> Option<Caller> {
    let deadline = Instant::now() + door.pass_wait;
    let refusal = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break RefusalPass::Missing;
        }
        if ws.get_ref().socket().set_read_timeout(Some(left)).is_err() {
            return None;
        }
        match ws.read() {
            Ok(Message::Text(text)) => {
                let Ok(PassMessage { pass }) = serde_json::from_str(text.as_str()) else {
                    break RefusalPass::Missing;
                };
                let admitted = door.pass.ws_pass(&pass).and_then(|admitted| {
                    door.replay.admit(&admitted, crate::pass::now_s())?;
                    Ok(admitted.caller)
                });
                match admitted {
                    Ok(caller) => return Some(caller),
                    Err(refusal) => break refusal,
                }
            }
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            Ok(_) => break RefusalPass::Missing,
            Err(e) if is_timeout(&e) => {}
            Err(_) => return None,
        }
    };
    // The refusal's words name a rule and a key id, never the pass.
    tracing::debug!("accesshub: a /v1/ws pass refused: {}", refusal.rendered());
    close(ws, CloseCode::Policy, refusal.id().word());
    None
}

/// The connection's requests until it closes: each read for at most [`POLL`], the answers waiting written between,
/// and a ping every `heartbeat.0` (a page that answers none within `heartbeat.1` is gone: closed), so a proxy in front
/// never cuts a page that is only waiting (`vike_cloud_tunnel::pump::Heartbeat`, the tunnels' own).
fn serve<S: ServerStream + Read>(
    hubs: &WsHubs,
    caller: &Caller,
    ws: &mut WebSocket<&mut S>,
    heartbeat: (Duration, Duration),
) {
    if ws.get_ref().socket().set_read_timeout(Some(POLL)).is_err() {
        return;
    }
    let (out, answers) = mpsc::channel::<String>();
    let waiting = Arc::new(AtomicUsize::new(0));
    let mut last = Instant::now();
    let mut beat = Heartbeat::new(heartbeat.0, heartbeat.1, last);
    loop {
        while let Ok(answer) = answers.try_recv() {
            if ws.send(Message::text(answer)).is_err() {
                return;
            }
        }
        match beat.due(Instant::now()) {
            Beat::Quiet => {}
            Beat::Ping => {
                if ws.send(Message::Ping(Vec::new().into())).is_err() {
                    return;
                }
            }
            Beat::Gone => return close(ws, CloseCode::Away, "accesshub.ws.no_pong"),
        }
        let read = ws.read();
        if read.is_ok() {
            beat.heard();
        }
        match read {
            Ok(Message::Text(text)) => {
                last = Instant::now();
                if take(hubs, caller, text.as_str(), &out, &waiting).is_err() {
                    return close(ws, CloseCode::Policy, "accesshub.ws.not_an_envelope");
                }
            }
            Ok(Message::Binary(_)) => {
                return close(ws, CloseCode::Unsupported, "accesshub.ws.not_an_envelope");
            }
            // tungstenite answers a close of the page's, and a ping, at the next write: flushed here.
            Ok(Message::Close(_)) => {
                let _ = ws.flush();
                return;
            }
            Ok(_) => {}
            Err(e) if is_timeout(&e) => {
                if waiting.load(Ordering::Acquire) == 0 && last.elapsed() >= SESSION_IDLE {
                    return close(ws, CloseCode::Away, "idle");
                }
            }
            Err(_) => return,
        }
    }
}

/// Close the connection with `code`, its reason `why` (an id, never a pass): what is queued is flushed, the close
/// handshake not waited out.
fn close<S: Read + Write>(ws: &mut WebSocket<S>, code: CloseCode, why: &str) {
    let _ = ws.close(Some(CloseFrame { code, reason: why.to_string().into() }));
    let _ = ws.flush();
}

/// One request of the page: judged, then answered on a thread of its own (`Err`: the message is no envelope).
fn take(
    hubs: &WsHubs,
    caller: &Caller,
    text: &str,
    out: &Sender<String>,
    waiting: &Arc<AtomicUsize>,
) -> Result<(), ()> {
    let message: Value = serde_json::from_str(text).map_err(|_| ())?;
    let id = message.get("id").and_then(Value::as_u64).ok_or(())?;
    let request = serde_json::from_value::<Envelope>(message)
        .map_err(|e| RefusalHubLoop::Undecodable { why: e.to_string() })
        .and_then(|envelope| HubRequest::read(&envelope.hub, envelope.request));
    let request = match request {
        Ok(request) => request,
        Err(refusal) => {
            end_refused(out, id, refusal.into());
            return Ok(());
        }
    };
    let roles = request.roles();
    if !role_may(Role::Backtester, roles) {
        let refusal = RefusalHubLoop::above_role(request.kind(), roles, Role::Backtester);
        end_refused(out, id, refusal.into());
        return Ok(());
    }
    let taken = waiting.fetch_add(1, Ordering::AcqRel) + 1;
    let slot = ConnSlot(Arc::clone(waiting));
    if taken > IN_FLIGHT {
        end_refused(out, id, ws_refusal(&RefusalWs::Busy { most: IN_FLIGHT }));
        return Ok(());
    }
    let (keys, answers) = ((hubs.keys)(caller), out.clone());
    let addr = match request.plane() {
        Plane::Backtest => hubs.backtest.clone(),
        Plane::Data => hubs.datahub.clone(),
    };
    let spawned = std::thread::Builder::new().name("accesshub-ws-call".into()).spawn(move || {
        let _slot = slot;
        forward(&addr, &keys, id, &request, &answers);
    });
    if spawned.is_err() {
        // The closure (and with it the slot) is gone with the failed spawn.
        let refusal = RefusalWs::HubFailed { hub: "door", why: "no thread to send it on".into() };
        end_refused(out, id, ws_refusal(&refusal));
    }
    Ok(())
}

/// A request of one of the two hubs, read off an envelope.
enum HubRequest {
    Backtest(Box<backtest::Request>),
    Data(Box<data::Request>),
}

impl HubRequest {
    /// `request` as the request of `hub` (`backtesthub` or `datahub`).
    fn read(hub: &str, request: Value) -> Result<HubRequest, RefusalHubLoop> {
        let undecodable = |e: serde_json::Error| RefusalHubLoop::Undecodable { why: e.to_string() };
        match hub {
            "backtesthub" => {
                serde_json::from_value(request).map(HubRequest::Backtest).map_err(undecodable)
            }
            "datahub" => serde_json::from_value(request).map(HubRequest::Data).map_err(undecodable),
            other => Err(RefusalHubLoop::Undecodable {
                why: format!("no hub `{other}`: a request names `backtesthub` or `datahub`"),
            }),
        }
    }

    /// Its wire tag.
    fn kind(&self) -> &'static str {
        match self {
            HubRequest::Backtest(r) => backtest::request_kind(r),
            HubRequest::Data(r) => data::request_kind(r),
        }
    }

    /// Its row of the command table.
    fn roles(&self) -> CommandRoles {
        match self {
            HubRequest::Backtest(r) => backtest::command_roles(r),
            HubRequest::Data(r) => data::command_roles(r),
        }
    }

    /// The plane that serves it.
    fn plane(&self) -> Plane {
        match self {
            HubRequest::Backtest(_) => Plane::Backtest,
            HubRequest::Data(_) => Plane::Data,
        }
    }

    /// The hub's word, as a refusal names it.
    fn hub(&self) -> &'static str {
        match self {
            HubRequest::Backtest(_) => "backtesthub",
            HubRequest::Data(_) => "datahub",
        }
    }

    /// Its handshake's domain and protocol version, the scope it is sent under and its reply's default idle bound:
    /// what its own client dials and waits with.
    fn dial(&self) -> (Domain, u32, Scope, Option<Duration>) {
        let scope = |needs| match needs {
            VerbScope::Read => Scope::Read,
            VerbScope::Write => Scope::Write,
            VerbScope::Trade => Scope::Trade,
        };
        match self {
            HubRequest::Backtest(r) => (
                BACKTESTHUB_DOMAIN,
                backtest::PROTO_VERSION,
                scope(backtest::required_scope(r)),
                backtest::reply_wait(r).default_bound(),
            ),
            HubRequest::Data(r) => (
                DATAHUB_DOMAIN,
                data::PROTO_VERSION,
                scope(data::required_scope(r)),
                data::reply_wait(r).default_bound(),
            ),
        }
    }
}

/// How a reply carried back ended.
enum Carried {
    /// Its last frame, JSON.
    End(String),
    /// A body that is not JSON (a binary one a request may ask for, such as `columns`).
    Binary,
    /// The page left: nothing more to carry.
    Left,
}

/// **One request sent and its reply carried back**: the hub at `addr` dialled under `keys`, the request written in
/// JSON, each progress frame sent as `reply` and the last frame as `end`. The page leaving ends it at its next frame.
fn forward(addr: &str, keys: &HubKeys, id: u64, request: &HubRequest, out: &Sender<String>) {
    match carry(addr, keys, id, request, out) {
        Ok(Carried::End(frame)) => {
            let _ = out.send(answer(id, "end", &frame));
        }
        Ok(Carried::Binary) => {
            end_refused(out, id, ws_refusal(&RefusalWs::BinaryReply { verb: request.kind() }));
        }
        Ok(Carried::Left) => {}
        Err(e) => end_refused(out, id, call_refusal(request.hub(), e)),
    }
}

/// [`forward`]'s exchange: the progress frames sent as they come, the last one handed back.
fn carry(
    addr: &str,
    keys: &HubKeys,
    id: u64,
    request: &HubRequest,
    out: &Sender<String>,
) -> Result<Carried, HubCallError> {
    let (domain, version, scope, bound) = request.dial();
    let verb = request.kind();
    let mut conn =
        HubConnection::connect_authed_on(addr, keys, scope, request.plane(), domain, version)?;
    let body = match request {
        HubRequest::Backtest(r) => conn.exchange_frame_raw(verb, bound, r.as_ref())?,
        HubRequest::Data(r) => conn.exchange_frame_raw(verb, bound, r.as_ref())?,
    };
    // Every binary body of the protocol opens with a NUL, which no JSON body has (`vike_hub_protocol::frame`).
    let Some(mut frame) = String::from_utf8(body).ok().filter(|b| !b.starts_with('\0')) else {
        return Ok(Carried::Binary);
    };
    while frame_tag(frame.as_bytes()).as_deref() == Some("Progress") {
        let promise: Value = serde_json::from_str(&frame).unwrap_or_default();
        let next_in_ms = promise["Progress"]["next_in_ms"].as_u64().unwrap_or(0);
        if out.send(answer(id, "reply", &frame)).is_err() {
            return Ok(Carried::Left);
        }
        let next: Value =
            conn.read_next_frame(verb, stall_bound(PROGRESS_STALL_FLOOR, next_in_ms))?;
        frame = next.to_string();
    }
    Ok(Carried::End(frame))
}

/// `{"id":<id>,"<key>":<frame>}`, `frame` being JSON already.
fn answer(id: u64, key: &str, frame: &str) -> String {
    format!("{{\"id\":{id},\"{key}\":{frame}}}")
}

/// End request `id` with `refusal`, as the hubs' refusal frame.
fn end_refused(out: &Sender<String>, id: u64, refusal: HubRefusal) {
    let _ = out.send(answer(id, "end", &json!({ "Refused": refusal }).to_string()));
}

/// The door's own refusal as the hubs' frame.
fn ws_refusal(refusal: &RefusalWs) -> HubRefusal {
    HubRefusal::new(refusal.id().word(), refusal)
}

/// A dial or an exchange that failed, as the page reads it: a refusal the hub or the door's slots declared keeps its
/// id; anything else is `accesshub.ws.hub_failed`, naming `hub`.
fn call_refusal(hub: &'static str, e: HubCallError) -> HubRefusal {
    match e {
        HubCallError::NotNow { id: Some(id), text, error }
        | HubCallError::Refused { id: Some(id), text, error } => {
            HubRefusal::new(&id, text).with_error(error.map(|e| *e))
        }
        HubCallError::AccessDenied(why) => {
            let refusal = RefusalHubAccess::Denied { why };
            HubRefusal::new(refusal.id().word(), &refusal)
        }
        e => ws_refusal(&RefusalWs::HubFailed { hub, why: e.to_string() }),
    }
}

#[cfg(test)]
#[path = "ws_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "ws_schema_tests.rs"]
mod schema_tests;
