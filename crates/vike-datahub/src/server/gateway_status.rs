//! The `GatewayStatus` verb: what this datahub can say about the gatewayhub, from a cache of a second or
//! two. It gives `vike_gatewayhub_client::client::GatewayClient::status` its production caller.
//!
//! Three rules, one test each in `crates/vike-datahub/tests/default_build/gateway_status.rs`:
//!
//! * **A read loop cannot become a dial loop.** An answer is served for [`GATEWAY_STATUS_TTL`], and one
//!   ask runs at a time however many connections are reading.
//! * **Never a hang.** A dial can sit for tens of seconds on a wedged daemon (the handshake's two reads, then the
//!   status's own bound), so it runs on its own thread and a reader waits [`GATEWAY_STATUS_WAIT`], then is told.
//! * **A gatewayhub that is down is an answer.** Every outcome is a [`GatewayStatusReply`] in words, and
//!   [`gateway_status_verb`] never answers `Response::Error`. `GatewayStatus` touches no venue: the daemon answers it from
//!   its own counters (`crates/vike-gatewayhub/src/server/rpc.rs`), and its `Status` block, asked on the same
//!   connection, is relayed as it came (one type, `vike_hub_protocol::status::DaemonStatus`).
//!
//! The same module RELAYS an operator's credential change to the gatewayhub ([`CredentialsRelay`], decision 0287), by
//! the same third rule and with no cache: a surface reaches the gatewayhub only through a hub (decision 0253).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use vike_datahub_client::gateway_status::{CredentialsChangedReply, GatewayStatusReply};
use vike_datahub_client::proto::Response;
use vike_gatewayhub_client::client::{GatewayClient, GatewayLink, gateway_text, gateway_words};
use vike_gatewayhub_client::proto::GatewayStatusReport;
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::status::DaemonStatus;

/// How long one answer is served before the next read asks the gatewayhub again.
pub const GATEWAY_STATUS_TTL: Duration = Duration::from_secs(2);

/// How long a read waits for an ask in flight. A gatewayhub on its own box answers in milliseconds, so past
/// this it is stalled; `vike-trader trade health` waits longer than this for the reply.
pub const GATEWAY_STATUS_WAIT: Duration = Duration::from_secs(3);

/// The answer of a datahub mounted with no lane: a test's server. `crate::datahub_cli`'s `run` always mounts one.
const NO_GATEWAY_LINK: &str = "this datahub was started with no gatewayhub link";

/// The ask a [`GatewayStatusLane`] runs. A parameter so a test scripts the gatewayhub's answer.
type Probe = Box<dyn Fn() -> GatewayStatusReply + Send + Sync>;

#[derive(Default)]
struct ProbeState {
    /// The latest answer and when it landed.
    last: Option<(Instant, GatewayStatusReply)>,
    /// An ask is running.
    asking: bool,
}

/// The cached, bounded way to the gatewayhub's state. The module doc is its contract.
pub struct GatewayStatusLane {
    addr: String,
    probe: Probe,
    ttl: Duration,
    wait: Duration,
    state: Mutex<ProbeState>,
    landed: Condvar,
}

impl GatewayStatusLane {
    /// The production lane: `GatewayStatus` over `link`, under the observe key, at the two constants.
    pub fn dialling(link: GatewayLink) -> Self {
        let addr = link.addr().to_string();
        Self::with_probe(addr, move || ask(&link), GATEWAY_STATUS_TTL, GATEWAY_STATUS_WAIT)
    }

    /// A lane over any ask: `addr` is only for the words a stalled ask is answered with.
    pub fn with_probe(
        addr: impl Into<String>,
        probe: impl Fn() -> GatewayStatusReply + Send + Sync + 'static,
        ttl: Duration,
        wait: Duration,
    ) -> Self {
        Self {
            addr: addr.into(),
            probe: Box::new(probe),
            ttl,
            wait,
            state: Mutex::default(),
            landed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ProbeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The answer a reader gets: the cached one, or the next ask's within the lane's wait, or the words
    /// saying that ask has not come back.
    pub fn answer(self: &Arc<Self>) -> GatewayStatusReply {
        let mut state = self.lock();
        if let Some((at, reply)) = &state.last
            && at.elapsed() < self.ttl
        {
            return reply.clone();
        }
        if !state.asking {
            let lane = Arc::clone(self);
            let spawned =
                std::thread::Builder::new().name("dh-gw-status".into()).spawn(move || {
                    // A panic here would leave `asking` set, and every later read would call a live daemon stalled.
                    let reply = catch_unwind(AssertUnwindSafe(|| (lane.probe)()))
                        .unwrap_or_else(|_| lane.not_reached("the status ask panicked"));
                    let mut state = lane.lock();
                    state.last = Some((Instant::now(), reply));
                    state.asking = false;
                    lane.landed.notify_all();
                });
            match spawned {
                Ok(_) => state.asking = true,
                Err(e) => return self.not_reached(&format!("could not start the status ask: {e}")),
            }
        }
        let (state, _) = self
            .landed
            .wait_timeout_while(state, self.wait, |s| s.asking)
            .unwrap_or_else(PoisonError::into_inner);
        match &state.last {
            Some((_, reply)) if !state.asking => reply.clone(),
            _ => self.not_reached(&format!("no answer within {:?}", self.wait)),
        }
    }

    fn not_reached(&self, why: &str) -> GatewayStatusReply {
        unanswered(false, gateway_words(&self.addr, &why))
    }
}

/// A reply with no word from the daemon: `reached` says whether it took the handshake, `error` why there is none.
fn unanswered(reached: bool, error: String) -> GatewayStatusReply {
    GatewayStatusReply {
        reached,
        error: Some(error),
        status: None,
        market_data_venues: Vec::new(),
        credentialed_data_venues: Vec::new(),
        list_refusals: Vec::new(),
    }
}

/// One real ask: the daemon's report and its status block, on one connection. Which step failed is what `reached`
/// says: a daemon that took the handshake and gave no report (stalled, or older than `gateway_status`) is not one the
/// datahub cannot reach.
fn ask(link: &GatewayLink) -> GatewayStatusReply {
    let mut client = match GatewayClient::connect(link, Scope::Read) {
        Ok(client) => client,
        Err(e) => return unanswered(false, gateway_text(link.addr(), &e)),
    };
    let report = match client.status() {
        Ok(report) => report,
        Err(e) => return unanswered(true, gateway_text(link.addr(), &e)),
    };
    // A gatewayhub older than its `Status` verb still says the rest; its block is then unknown, never down.
    let status = client.daemon_status().ok();
    let mut reply = relayed(report, status.clone());
    if status.is_none() {
        reply.error = Some(gateway_words(link.addr(), &"it answered no status block"));
    }
    reply
}

/// The daemon's report as this wire carries it beside its block, destructured whole so a new field does not compile
/// until somebody decides. The counters are the block's (`status`), and `budget` stays behind: SHADOW counters of
/// orders alone, which would read as headroom (`vike_datahub_client::gateway_status`'s module doc). The rest crosses
/// as it is, each a name list or a row type below both clients.
fn relayed(report: GatewayStatusReport, status: Option<DaemonStatus>) -> GatewayStatusReply {
    let GatewayStatusReport {
        epoch: _,
        started_ms: _,
        uptime_ms: _,
        connections: _,
        stream_sessions: _,
        fetches_running: _,
        market_data_venues,
        credentialed_data_venues,
        budget: _,
        list_refusals,
    } = report;
    GatewayStatusReply {
        reached: true,
        error: None,
        status,
        market_data_venues,
        credentialed_data_venues,
        list_refusals,
    }
}

/// **How this datahub tells the running gatewayhub that an account's credentials changed** (decision 0287): the
/// account's row id in, what the gatewayhub did out, in words when it was not reached. A parameter, so a test scripts
/// the gatewayhub; production's is [`credentials_relay`].
pub type CredentialsRelay = Arc<dyn Fn(i64) -> CredentialsChangedReply + Send + Sync>;

/// The production relay: `CredentialsChanged` over `link` under the CONTROL key, one dial per call (an operator's
/// credential write is rare, and an answer must be fresh: no cache). Every outcome is a [`CredentialsChangedReply`].
pub fn credentials_relay(link: GatewayLink) -> CredentialsRelay {
    Arc::new(move |account| {
        let refused = |reached: bool, e: &HubCallError| CredentialsChangedReply {
            reached,
            reconnected: Vec::new(),
            error: Some(gateway_text(link.addr(), e)),
        };
        let mut client = match GatewayClient::connect(&link, Scope::Write) {
            Ok(client) => client,
            Err(e) => return refused(false, &e),
        };
        match client.credentials_changed(account) {
            Ok(reconnected) => CredentialsChangedReply { reached: true, reconnected, error: None },
            Err(e) => refused(true, &e),
        }
    })
}

/// The `Request::CredentialsChanged` handler: the relay's answer, or the words of a datahub that holds no gatewayhub
/// link. Never `Response::Error`: the operator's write has landed, and only its live effect is being reported.
pub(super) fn credentials_changed_verb(relay: Option<&CredentialsRelay>, account: i64) -> Response {
    Response::CredentialsChanged(match relay {
        Some(relay) => relay(account),
        None => CredentialsChangedReply {
            reached: false,
            reconnected: Vec::new(),
            error: Some(NO_GATEWAY_LINK.to_string()),
        },
    })
}

/// The `Request::GatewayStatus` handler. Every outcome is the same variant: the module doc.
pub(super) fn gateway_status_verb(lane: Option<&Arc<GatewayStatusLane>>) -> Response {
    Response::GatewayStatus(match lane {
        Some(lane) => lane.answer(),
        None => unanswered(false, NO_GATEWAY_LINK.to_string()),
    })
}
