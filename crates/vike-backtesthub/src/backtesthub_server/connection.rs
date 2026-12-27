//! One connection: the keyed pre-auth handshake, then the read / plane / scope / answer loop. A RUN is a job
//! (`super::jobs`): the loop submits it and writes its answer when it ends, and a client that leaves stops the wait,
//! never the run (decision 0078's amendment of 2026-12-10). A declared refusal is the hubs' refusal frame to a client
//! that reads it, and the `Error` it always read to any other ([`write_answer`]).

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use vike_backtesthub_client::msgpack_body::write_reply;
use vike_backtesthub_client::proto::{
    PROTO_VERSION, Request, Response, command_roles, is_run, request_kind, required_scope,
};
use vike_backtesthub_client::refusals::{RefusalBacktesthub, RefusalBacktesthubRequest};
use vike_change_journal::{Change, ChangeActor, ChangeJournal, ChangeOutcome};
use vike_data::HistoryStore;
use vike_datahub_client::data_rule::connection_rule;
use vike_hub_protocol::access::{AccessRefusal, LOCAL_USER_ID, Person, Role, recheck, role_may};
use vike_hub_protocol::auth::{BACKTESTHUB_DOMAIN, HubKeys, Scope, VerbScope, scope_admits};
use vike_hub_protocol::frame::{
    BodyCodec, MAX_FRAME_LEN, decode_body_capped, read_frame_raw_capped, write_reply_as,
};
use vike_hub_protocol::handshake::{
    HandshakeFrame, HandshakeNote, HandshakeOutcome, HandshakeReply, HandshakeSpec,
    already_authenticated, handshake_frame_of, read_end_words, reads_refusal_frame,
    run_keyed_handshake,
};
#[cfg(doc)]
use vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT;
use vike_hub_protocol::limits::{SERVER_HANDSHAKE_DEADLINE, request_frame_cap};
use vike_hub_protocol::plane::{
    Plane, foreign_verb, retired_verb, retired_verb_message, wrong_plane_message,
};
use vike_hub_protocol::progress::PROGRESS_EVERY;
use vike_hub_protocol::refusal::{HubRefusal, RefusalHubLoop};
use vike_model::Clock;

use super::StudyDirs;
use super::dispatch::{handle_request, served_features};
use super::jobs::{Job, Jobs};
use super::ruled_store;

/// The answer to an `Auth` on a daemon with no hub keys: nothing verified the client's mac, and it is told so.
const AUTH_NEEDS_KEYS: &str = "this backtest server has no hub keys configured and authenticates \
     nothing; connect without Auth";

/// Run `Hello` → `Welcome{nonce}` → `Auth` → verify on a KEYED server: the steps — and the refusal
/// ordering — are `vike_hub_protocol::handshake`'s, the one spelling the datahub shares: a first
/// frame that is not `Hello` is an unauthenticated VERB and the socket is dropped; a scope this
/// server holds no key for is refused WITHOUT consulting the key; the mac (or a device's signature) is
/// verified under this daemon's OWN separator, `BACKTESTHUB_DOMAIN`, so a login signed for the datahub
/// or the tradehub never verifies here (decision 0288's amendment).
/// The whole phase runs under ONE [`SERVER_HANDSHAKE_DEADLINE`], so a peer trickling a byte inside
/// every read timeout is cut off at it too. Each step is logged here, under this module's target, in
/// the words it always had.
///
/// Beside the outcome it returns WHY a refused handshake was refused, in words, for the one
/// `connection closed (handshake refused)` line — the datahub's `run_handshake` does the same. A peer
/// that only hangs up writes no step line, which left the CI box's refusals of 2026-11-16 with no reason in
/// the log at all.
fn run_handshake(
    stream: &mut TcpStream,
    keys: &HubKeys,
    features: &[String],
    peer: Option<SocketAddr>,
) -> (HandshakeOutcome, String) {
    let mut why =
        String::from("an undecodable handshake frame, or a reply that could not be written");
    let spec = HandshakeSpec {
        domain: BACKTESTHUB_DOMAIN,
        hub: vike_hub_protocol::access::Hub::Backtesthub,
        proto_version: PROTO_VERSION,
        plane: Some(Plane::Backtest),
        features,
        deadline: SERVER_HANDSHAKE_DEADLINE,
        reply_ceiling: MAX_FRAME_LEN,
    };
    let outcome = run_keyed_handshake(
        stream,
        keys,
        spec,
        // As the datahub: every scope the keys hold except Account, from anyone.
        |scope| if scope == Scope::Account { Err("bad mac") } else { Ok(()) },
        // The registration door is the tradehub's alone.
        None,
        request_kind,
        |note| match note {
            HandshakeNote::VerbRefused(verb) => {
                why = format!("the verb {verb} before authenticating");
                tracing::info!(
                    ?peer,
                    verb,
                    "backtesthub: verb refused — connection is not authenticated"
                )
            }
            HandshakeNote::VersionDiffers(client_version) => tracing::debug!(
                ?peer,
                client_version,
                server_version = PROTO_VERSION,
                "backtesthub: client protocol version differs; auth will fail on the signed \
             version"
            ),
            HandshakeNote::NoKey(scope) | HandshakeNote::Refused(scope, _) => {
                why = format!("no key for {scope:?} on this server");
                tracing::info!(
                    ?peer,
                    ?scope,
                    "backtesthub: auth refused — no key configured for this scope on this server"
                )
            }
            HandshakeNote::PersonDenied(scope, refusal) => {
                why = format!(
                    "the access list refused the device at {scope:?}: {}",
                    refusal.as_str()
                );
                // A door naming another spelling of the owner's user reached for the owner's home: said louder.
                if refusal == AccessRefusal::ReservedUser {
                    tracing::warn!(
                        ?peer,
                        ?scope,
                        why = refusal.as_str(),
                        "backtesthub: the door named a reserved user (access denied)"
                    )
                } else {
                    tracing::info!(
                        ?peer,
                        ?scope,
                        why = refusal.as_str(),
                        "backtesthub: a device's auth refused (access denied)"
                    )
                }
            }
            HandshakeNote::ReadEnded(kind) => why = read_end_words(kind),
            HandshakeNote::Authenticated(scope) => {
                tracing::info!(?peer, ?scope, "backtesthub: authenticated")
            }
            HandshakeNote::BadMac(scope) => {
                why = format!("bad mac at {scope:?}");
                tracing::info!(?peer, ?scope, "backtesthub: auth denied (bad mac)")
            }
        },
    );
    (outcome, why)
}

/// **A save of a strategy file judged before it runs** (the owner's rulings of 2026-12-10): the refusal, answered as
/// the refusal frame, or `None` for any other request and for a save the verdict admits
/// (`crate::studio_run::StrategyFiles::live_save_verdict`: the library never, a file a LIVE mount trades only
/// confirmed). A `trader` and an `admin` may confirm, and so may a connection signed by the box's own hub key
/// (`role` `None`: the operator's own tool); `reader` and `backtester` may not. A named `user`'s save is in their own
/// home, which no live mount trades from.
fn live_save_refusal(
    request: &Request,
    role: Option<Role>,
    user: &str,
    study: &StudyDirs,
) -> Option<vike_backtesthub_client::strategy_save::RefusalBacktesthubStrategySave> {
    // A `HomeFile` write or delete under the user's `strategies/` folder meets the same verdict.
    let (file, confirm_live) = match request {
        Request::SaveStrategyFile { file, confirm_live, .. } => (file.as_str(), *confirm_live),
        Request::HomeFile(operation) => crate::home_files::strategy_written(operation)?,
        _ => return None,
    };
    let may_confirm = role.is_none_or(|role| matches!(role, Role::Trader | Role::Admin));
    let refusal = study
        .strategies
        .live_save_verdict(study.project_root.as_deref(), user, file, may_confirm, confirm_live)
        .err()?;
    tracing::info!(?role, id = refusal.shown_id(), file, "backtesthub: strategy file save refused");
    Some(refusal)
}

/// Drive one connection: read requests, answer each, until the peer closes, a read times out, or a
/// transport error ends the loop. Framing and decoding are separate, so a well-framed but
/// undecodable request is refused (`hub.request.undecodable`) and the loop CONTINUES — the connection
/// survives a bad request. A read timeout CLOSES the connection and is never recovered into a
/// resumed loop, which would desync the stream.
///
/// A run is a JOB of this connection's user (`super::jobs`): sent plainly, the loop submits it and writes its answer
/// when it ends; `JobResult` writes progress frames until then. The connection writes nothing while it waits but those
/// frames, and reads nothing: a client that leaves meanwhile fails a write, which ends the CONNECTION, never the job.
///
/// `idle_read_timeout` is the read timeout of every frame after the (keyed) handshake —
/// [`SERVER_IDLE_READ_TIMEOUT`] unless the box wrote `config.node_idle_read_timeout_ms`; the
/// handshake itself stays under [`SERVER_HANDSHAKE_DEADLINE`].
pub(super) fn handle_connection(
    mut stream: TcpStream,
    store: Arc<dyn HistoryStore + Send + Sync>,
    study: &StudyDirs,
    jobs: &Jobs,
    keys: Option<&HubKeys>,
    idle_read_timeout: Duration,
) {
    let peer = stream.peer_addr().ok();
    tracing::info!(?peer, "backtesthub: connection opened");
    // Nagle OFF before the first frame. Why, and why a refusal is only logged:
    // `vike_hub_protocol::frame::configure_hub_stream`.
    if let Err(e) = vike_hub_protocol::frame::configure_hub_stream(&stream) {
        tracing::warn!(?peer, error = %e, "backtesthub: TCP_NODELAY refused; frames may wait for an ACK");
    }

    let features = served_features(keys.is_some());

    // `person`: who, when a device key signed (decision 0288); its row is re-read before every write. `key_id`: the
    // non-secret fingerprint of the key that signed, for the activity record.
    let (authed, person, key_id): (Option<Scope>, Option<Person>, Option<String>) = match keys {
        Some(keys) => {
            if let Err(e) = stream.set_read_timeout(Some(SERVER_HANDSHAKE_DEADLINE)) {
                tracing::warn!(?peer, error = %e, "backtesthub: could not set handshake deadline, closing connection");
                return;
            }
            match run_handshake(&mut stream, keys, &features, peer) {
                (HandshakeOutcome::Authed { scope, person, key_id }, _) => {
                    (Some(scope), person, key_id)
                }
                (HandshakeOutcome::Closed, why) => {
                    tracing::info!(
                        ?peer,
                        why = why.as_str(),
                        "backtesthub: connection closed (handshake refused)"
                    );
                    return;
                }
            }
        }
        None => (None, None, None),
    };
    // Who every accepted write of this connection is recorded as (row 11.1): its key and, for a device, its person.
    let actor = ChangeActor::wire(
        peer.map(|p| p.to_string()).as_deref(),
        authed.map(Scope::name),
        key_id.as_deref(),
        person.as_ref().map(|p| (p.person.as_str(), p.device.as_str())),
    );
    // The user this connection works for, named in its handshake (`vike_hub_protocol::access::acting_for`; `local`
    // for a shared key and a key-less daemon), and the directories of that user's home every command of it answers
    // from (`StudyDirs::for_user`, the cloud plan's row 3.6): no command carries a user of its own. Its jobs are that
    // user's too: submitted, read and cancelled as that user's, and run over these directories (`super::jobs`).
    let user = person.as_ref().map_or(LOCAL_USER_ID, |p| p.user.as_str());
    // ...under the tariff its caller holds (`super::quota`, the cloud plan's row 4.6, in CPU units since decision
    // 0330): the one the door's handshake names beside the user (`vike_hub_protocol::access::acting_for`, row 10.4),
    // which the site's signed pass carried to the door (row 10.3). A tariff this box cannot meter (no row of its table,
    // a row still in the runs form, no job cgroups) closes the connection; none, every own install's device and a
    // shared key, is no quota.
    let tariff = person.as_ref().and_then(|p| p.tariff.as_deref());
    let study = match study.for_user(user).and_then(|study| study.with_tariff(tariff)) {
        Ok(study) => Arc::new(study),
        Err(why) => {
            tracing::warn!(?peer, user, why = why.as_str(), "backtesthub: connection closed");
            return;
        }
    };
    let study = &study;
    // What this connection may not read (the research cloud's row 9.1): the box's rule for a `backtester` device,
    // nothing for any other. Every read it causes (its runs' jobs included) goes through the store behind it.
    let rule = connection_rule(person.as_ref().map(|p| p.role), &study.backtester_rule);
    let store = ruled_store::under(store, &rule);

    if let Err(e) = stream.set_read_timeout(Some(idle_read_timeout)) {
        tracing::warn!(?peer, error = %e, "backtesthub: could not set read timeout, closing connection");
        return;
    }

    // A research-cloud user's request is read, and decoded, under its own cap (`vike_hub_protocol::limits`'s
    // `NAMED_USER_REQUEST_MAX_LEN`): a 64 MiB request decodes to gigabytes before its verb is judged.
    let frame_cap = request_frame_cap(user);
    loop {
        let body = match read_frame_raw_capped(&mut stream, frame_cap) {
            Ok(body) => body,
            Err(e) => {
                match e.kind() {
                    // The normal way a connection ends — no log.
                    io::ErrorKind::UnexpectedEof => {}
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                        tracing::info!(?peer, "backtesthub: idle read timeout, closing connection");
                    }
                    // A frame over the connection's cap lands here too, its words naming its length and the cap.
                    _ => {
                        tracing::warn!(?peer, user, error = %e, "backtesthub: read fault, closing connection");
                    }
                }
                break;
            }
        };

        // The request's codec is its reply's (`vike_hub_protocol::frame::BodyCodec`): a client that never asked for
        // msgpack is answered JSON.
        let codec = BodyCodec::of(&body);
        // A HANDSHAKE frame (`vike_hub_protocol::handshake`'s; no verb of this enum) after the handshake: a client's
        // `Reads` is never answered (protocol 10: every client is sent the refusal frame); any other is refused by name on an authenticated connection, which
        // is kept. A KEY-LESS daemon (a test's: production is always keyed) runs no handshake, so it answers `Hello`
        // with its `Welcome`, which carries no nonce and no `auth`, and an answer to a challenge it never made with the
        // refusal that says so. JSON only (`handshake_frame_of`): a verb's msgpack or LZ4 body is decoded once, below.
        if let Some(frame) = handshake_frame_of(&body) {
            if reads_refusal_frame(&frame).is_some() {
                continue;
            }
            let written = match (authed, frame) {
                (Some(scope), frame) => {
                    let kind = frame.kind();
                    tracing::info!(
                        ?peer,
                        ?scope,
                        verb = kind,
                        "backtesthub: a {kind} refused — this connection is already authenticated and its \
                         scope is never re-negotiated"
                    );
                    write_reply(&mut stream, codec, &Response::Error(already_authenticated(&frame)))
                }
                (None, HandshakeFrame::Hello { .. }) => write_reply_as(
                    &mut stream,
                    codec,
                    &HandshakeReply::Welcome {
                        proto_version: PROTO_VERSION,
                        features: features.clone(),
                        nonce: None,
                        catalog: None,
                    },
                ),
                (None, _) => write_reply_as(
                    &mut stream,
                    codec,
                    &HandshakeReply::AuthDenied { reason: AUTH_NEEDS_KEYS.to_string() },
                ),
            };
            if let Err(e) = written {
                tracing::warn!(?peer, error = %e, "backtesthub: write fault, closing connection");
                break;
            }
            continue;
        }
        let reply = match decode_body_capped::<Request>(&body, frame_cap) {
            Ok(request) => match authed {
                Some(scope) => {
                    // The key's scope, and a device's role by the command table (decision 0288's amendment of
                    // 2026-12-10): `backtester` sends only what the table opens to it.
                    let (needed, row) = (required_scope(&request), command_roles(&request));
                    // A submit is named for the run it wraps: its client sent that run.
                    let kind = match &request {
                        Request::SubmitJob(run) => request_kind(run),
                        request => request_kind(request),
                    };
                    let role = person.as_ref().map(|p| p.role);
                    let admitted =
                        scope_admits(scope, needed) && role.is_none_or(|role| role_may(role, row));
                    // An admitted WRITE re-reads the device's row and judges the command by the role read now
                    // (decision 0288 item 4); a read never does.
                    let revoked = admitted
                        && needed == VerbScope::Write
                        && recheck(keys.and_then(HubKeys::access), person.as_ref(), row)
                            .inspect_err(|why| {
                                tracing::warn!(
                                    ?peer, person = ?person, why = why.as_str(),
                                    verb = request_kind(&request),
                                    "backtesthub: a write REFUSED — the device's access was re-read"
                                );
                            })
                            .is_err();
                    // The loop's own refusals are every hub's (`vike_hub_protocol::refusal::RefusalHubLoop`), sent as
                    // the refusal frame. A save of a strategy file the one write verdict refuses is answered the same
                    // way.
                    if revoked {
                        Reply::refused(RefusalHubLoop::AccessDenied)
                    } else if let Some(refusal) =
                        admitted.then(|| live_save_refusal(&request, role, user, study)).flatten()
                    {
                        Reply::refused(refusal)
                    } else if admitted {
                        // A tag names the saved run it writes; a run and a cancel are named by their job, off the reply.
                        let named = row.writes.then(|| match &request {
                            Request::TagRun { run_id, .. } => run_id.clone(),
                            _ => String::new(),
                        });
                        let reply =
                            answer_admitted(request, peer, &store, study, jobs, user, &rule);
                        if let (Some(journal), Some(named)) = (&study.activity, named) {
                            journal_accepted(journal, &actor, kind, &named, &reply);
                        }
                        reply
                    } else {
                        tracing::info!(
                            ?peer,
                            ?scope,
                            ?needed,
                            ?role,
                            person = ?person.as_ref().map(|p| (&p.person, &p.device)),
                            verb = kind,
                            "backtesthub: verb refused — above this connection's scope or role"
                        );
                        Reply::refused(match role {
                            Some(role) if !role_may(role, row) => {
                                RefusalHubLoop::above_role(kind, row, role)
                            }
                            _ => RefusalHubLoop::above_scope(kind, needed, scope),
                        })
                    }
                }
                // ⚠ A daemon with NO hub keys authenticates nothing, so every write would be open to
                // any local process: a strategy FILE (code a live mount may run at its next start) is
                // written only over a connection that proved the Control key.
                // A home's other files are written the same way (`crate::home_files`).
                None if matches!(&request, Request::SaveStrategyFile { .. })
                    || matches!(&request, Request::HomeFile(operation) if operation.writes()) =>
                {
                    let verb = request_kind(&request);
                    tracing::info!(
                        ?peer,
                        verb,
                        "backtesthub: a home file write refused — no hub keys"
                    );
                    Reply::refused(RefusalBacktesthubRequest::SaveNeedsKeys { verb })
                }
                // ...and a Build, whose builder no person's key reaches: forwarding one from a
                // connection that proved nothing would open the compiler to any local process.
                // A migrate builds every step of its walk the same way.
                None if matches!(
                    request,
                    Request::BuildStrategyFile { .. } | Request::MigrateStrategyFile { .. }
                ) =>
                {
                    let verb = request_kind(&request);
                    tracing::info!(
                        ?peer,
                        verb,
                        "backtesthub: strategy file build refused — no hub keys"
                    );
                    Reply::refused(RefusalBacktesthubRequest::BuildNeedsKeys { verb })
                }
                None => answer_admitted(request, peer, &store, study, jobs, user, &rule),
            },
            // ⚠ A DATA VERB DOES NOT DECODE HERE, and the operator who dialled the wrong port is still
            // owed the address (`vike_hub_protocol::plane`'s module doc). Asked on this arm, it also comes
            // before the scope check, the mirror image of `vike_datahub::server`'s connection loop and
            // for the same reason: a verb this daemon does not serve at all is not a scope question, and
            // answering "that requires Control" about a `LoadBars` would send the reader looking for a
            // key when what they need is a different address.
            Err(e) => match foreign_verb(&body, Plane::Backtest) {
                Some(kind) => {
                    tracing::info!(
                        ?peer,
                        verb = kind,
                        "backtesthub: verb refused — it belongs to the data daemon"
                    );
                    Reply::now(Response::Error(wrong_plane_message(
                        kind,
                        Plane::Backtest,
                        Plane::Data,
                    )))
                }
                // A RETIRED verb an older client still sends (the Studio's three runs and its scan's point read, the
                // research-cloud plan's row 5.4): named, with what replaced it, rather than serde's unknown variant.
                None => match retired_verb(&body) {
                    Some(kind) => {
                        tracing::info!(?peer, verb = kind, "backtesthub: retired verb refused");
                        Reply::now(Response::Error(retired_verb_message(kind)))
                    }
                    None => Reply::refused(RefusalHubLoop::Undecodable { why: e.to_string() }),
                },
            },
        };

        let written = match &reply {
            Reply::Now(response, retention) => {
                write_answer(&mut stream, codec, response, *retention, &study.runs_root)
            }
            Reply::Job { job, progress } => write_job_answer(&mut stream, codec, job, *progress),
        };
        if let Err(e) = written {
            match &reply {
                Reply::Job { job, .. } => tracing::info!(
                    ?peer,
                    job = job.id(),
                    error = %e,
                    "backtesthub: the client left while it waited for a job; the job goes on"
                ),
                Reply::Now(..) => {
                    tracing::warn!(?peer, error = %e, "backtesthub: write fault, closing connection")
                }
            }
            break;
        }
    }
    tracing::info!(?peer, "backtesthub: connection closed");
}

/// What the loop writes for one request.
enum Reply<'a> {
    /// An answer now, and the saved-run retention to apply after it ([`write_answer`]).
    Now(Box<Response>, Option<&'a vike_runs::RunRetention>),
    /// A job's answer once it ends ([`write_job_answer`]), after progress frames when `progress`.
    Job { job: Arc<Job>, progress: bool },
}

impl Reply<'_> {
    /// `response` now, with no retention after it.
    fn now(response: Response) -> Self {
        Reply::Now(Box::new(response), None)
    }

    /// A declared refusal now: the refusal frame.
    fn refused(refusal: impl Into<HubRefusal>) -> Self {
        Reply::now(Response::Refused(refusal.into()))
    }
}

/// **THE ACTIVITY RECORD** (decision 0288 item 5, the research-cloud plan's row 11.1): ONE `wire_command` record for a
/// request whose row of the command table WRITES (`vike_hub_protocol::access::CommandRoles::writes`: never a result
/// read or a job's poll) this daemon answered without a refusal, naming the connection's person and device, the verb
/// and the run: the job's id for a run it started or a job it cancelled, else the one the request `named` (a tag's).
/// Never a payload. A refused one leaves none: it changed nothing, and a peer
/// this daemon refuses cannot grow the bounded journal. A failed append is an `error` and never fails the answer.
fn journal_accepted(
    journal: &ChangeJournal,
    actor: &ChangeActor,
    verb: &str,
    named: &str,
    reply: &Reply<'_>,
) {
    let run = match reply {
        Reply::Job { job, .. } => job.id(),
        Reply::Now(response, _) => match &**response {
            Response::Refused(_) | Response::Error(_) => return,
            Response::Job(job) => job.job.as_str(),
            _ => named,
        },
    };
    let change = Change::wire_command(ChangeOutcome::Applied, actor.clone(), verb, "", run);
    // The daemon's clock, as `super::jobs` stamps a job: an audit stamp, never an input a backtest folds.
    if let Err(e) = journal.append(vike_model::ClockLive.now_ms(), &change) {
        tracing::error!(
            error = %e,
            dir = %journal.dir().display(),
            verb,
            "backtesthub: an accepted write NOT recorded to the activity journal"
        );
    }
}

/// Answer one ADMITTED request of `user` (the handshake's: whose jobs it submits and reads, whose home it answers
/// from), over `study`, that user's directories, read under `rule`. A RUN is a job (`super::jobs`), run over them and
/// metered by the connection's tariff (`study.quota`): sent plainly by a client that predates jobs, its answer is
/// written when it ends; submitted, its id goes back at once. The job verbs answer a job of `user`'s under the same
/// rule alone (another's is `backtest.job.unknown`), and a result read a run of `user`'s alone. `Request::Quota`
/// answers `user` and its tariff's units left; `Request::ListRuns` lists `user`'s runs, an unfinished one in its job's
/// state (`Jobs::run_state`). A Build or a migrate under a tariff is a compile outside a job
/// ([`answer_metered_build`]). Every other request is answered here, now ([`answer_caught`]), over `store`, already
/// behind `rule`.
fn answer_admitted<'a>(
    request: Request,
    peer: Option<SocketAddr>,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &'a Arc<StudyDirs>,
    jobs: &Jobs,
    user: &str,
    rule: &vike_model::DataRule,
) -> Reply<'a> {
    let quota = study.quota.as_ref();
    if let Some(quota) = quota
        && matches!(
            request,
            Request::BuildStrategyFile { .. } | Request::MigrateStrategyFile { .. }
        )
    {
        return answer_metered_build(request, (peer, store, study), jobs, user, quota);
    }
    match request {
        request if is_run(&request) => match jobs.submit(request, user, study, quota, rule) {
            Ok((job, _)) => Reply::Job { job, progress: false },
            Err(refusal) => Reply::refused(refusal),
        },
        Request::Quota => Reply::now(Response::Quota(super::quota::wire(
            study,
            user,
            vike_model::ClockLive.now_ms(),
            jobs.units_in_use(user),
        ))),
        Request::SubmitJob(run) => match jobs.submit(*run, user, study, quota, rule) {
            Ok((job, attached)) => {
                tracing::info!(?peer, job = job.id(), attached, "backtesthub: a job was submitted");
                Reply::now(Response::Job(jobs.wire(&job, attached)))
            }
            Err(refusal) => Reply::refused(refusal),
        },
        Request::JobStatus { job: id } => match jobs.find(&id, user, rule) {
            Some(job) => Reply::now(Response::Job(jobs.wire(&job, false))),
            None => Reply::refused(Jobs::unknown(&id)),
        },
        Request::JobResult { job: id } => match jobs.find(&id, user, rule) {
            Some(job) => Reply::Job { job, progress: true },
            None => Reply::refused(Jobs::unknown(&id)),
        },
        Request::CancelJob { job: id } => match jobs.find(&id, user, rule) {
            Some(job) => {
                jobs.cancel(&job);
                tracing::info!(?peer, job = job.id(), "backtesthub: a job was cancelled");
                Reply::now(Response::Job(jobs.wire(&job, false)))
            }
            None => Reply::refused(Jobs::unknown(&id)),
        },
        // The runs list: an unfinished run's state is its job's, `user`'s under `rule` (`crate::study_files::runs_page`).
        Request::ListRuns { page, page_size, whole, filter, sort } => {
            let live = |id: &str| jobs.run_state(id, user, rule);
            let runs_root = &study.runs_root;
            let list = crate::study_files::runs_page(
                runs_root, &filter, sort, page, page_size, whole, live,
            );
            Reply::now(Response::Runs(list))
        }
        request => {
            let (response, retention) = answer_caught(request, peer, store, study, user);
            Reply::Now(Box::new(response), retention)
        }
    }
}

/// **A Build or a migrate of a connection under a tariff** (decision 0330, the units spec's 3.6: a compile outside a
/// job): refused, nothing built, when its user has no unit left beside its running jobs; answered as any other
/// request, then settled to its ledger, `max(1, ceil(cpu / 1000))` units, when any of its builds compiled (a cache hit
/// and a work directory's first build cost nothing, `crate::strategy_sandbox::metering_builds`).
fn answer_metered_build<'a>(
    request: Request,
    (peer, store, study): (
        Option<SocketAddr>,
        &Arc<dyn HistoryStore + Send + Sync>,
        &'a Arc<StudyDirs>,
    ),
    jobs: &Jobs,
    user: &str,
    quota: &super::quota::Quota,
) -> Reply<'a> {
    let now_ms = vike_model::ClockLive.now_ms();
    let (left, next_credit_ms) = quota.left(now_ms);
    let available = left.saturating_sub(jobs.units_in_use(user));
    if available < 1 {
        return Reply::refused(RefusalBacktesthub::QuotaExhausted {
            estimate: 1,
            available,
            tariff: quota.tariff.name.clone(),
            credit_at: vike_model::time::epoch_ms_to_utc_timestamp(next_credit_ms),
        });
    }
    let ((response, retention), cpu_ms) = crate::strategy_sandbox::metering_builds(|| {
        answer_caught(request, peer, store, study, user)
    });
    if cpu_ms > 0 {
        quota.settle(cpu_ms.div_ceil(1000).max(1), vike_model::ClockLive.now_ms());
    }
    Reply::Now(Box::new(response), retention)
}

/// Write `response`, THEN prune the runs root by `retention` (what [`handle_request`]
/// leaves after a request that may have saved; `super::saved_run::prune`): the prune reads every saved run's manifest,
/// so the answer goes out first. The connection reads its next frame only after the prune, so its next request sees
/// the pruned root. A write that fails still prunes; the error is the write's. The answer is in `codec`, the request's
/// own (`vike_backtesthub_client::msgpack_body::write_reply`).
fn write_answer(
    stream: &mut impl io::Write,
    codec: BodyCodec,
    response: &Response,
    retention: Option<&vike_runs::RunRetention>,
    runs_root: &Path,
) -> io::Result<()> {
    let written = write_reply(stream, codec, response);
    if let Some(retention) = retention {
        super::saved_run::prune(retention, runs_root);
    }
    written
}

/// Write `job`'s answer once it ends: first, when `progress`, a progress frame at once and another every
/// [`PROGRESS_EVERY`] until then (a client that sent its run plainly predates them and is sent none); then the answer
/// as it is; then wait for the retention its save left (the job thread prunes), so the
/// connection's next request sees the pruned root, as [`write_answer`]'s did. A write that fails (the client left)
/// ends the wait, never the job.
fn write_job_answer(
    stream: &mut impl io::Write,
    codec: BodyCodec,
    job: &Job,
    progress: bool,
) -> io::Result<()> {
    let mut wait = if progress { Duration::ZERO } else { PROGRESS_EVERY };
    let answer = loop {
        if let Some(answer) = job.answer_within(wait) {
            break answer;
        }
        if progress {
            write_reply(stream, codec, &Response::Progress(job.progress()))?;
        }
        wait = PROGRESS_EVERY;
    };
    write_reply(stream, codec, &answer)?;
    job.wait_settled();
    Ok(())
}

/// [`handle_request`] for a request that is no run, with a request that PANICS answered in words: before this, the
/// panic unwound the connection thread, the client read a closed socket and no reason, and the daemon's only trace was
/// the panic line. The connection stays open (the panic is this request's, not the stream's). A panicked request saved
/// no run, so it leaves no retention to apply after its answer. A result read is `user`'s, by the saved run's id
/// (`crate::run_summary`'s `read`, a curve rebuilt over `store` where its run keeps its event log).
fn answer_caught<'a>(
    request: Request,
    peer: Option<SocketAddr>,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    study: &'a StudyDirs,
    user: &str,
) -> (Response, Option<&'a vike_runs::RunRetention>) {
    let verb = request_kind(&request);
    let rebuild = crate::run_summary::CurveRebuild { store, build: study.build.as_deref() };
    let (held, runs_root) = (&study.held, &study.runs_root);
    let answer = || match crate::run_summary::read(&request, held, user, runs_root, &rebuild) {
        Some(read) => (read, None),
        None => handle_request(request, store, study, None, None, None),
    };
    match catch_unwind(AssertUnwindSafe(answer)) {
        Ok(answered) => answered,
        Err(payload) => {
            let text: String =
                vike_utility::panic::payload_text(&*payload).chars().take(400).collect();
            tracing::error!(?peer, verb, panic = text.as_str(), "backtesthub: a request panicked");
            let response =
                Response::Refused(RefusalBacktesthubRequest::Panicked { verb, text }.into());
            (response, None)
        }
    }
}

/// The refusal line's reason, through a real socket: a key-less dial that leaves after the `Welcome`
/// (the shape of every refusal the CI box logged without a reason on 2026-11-16) is named as a hang-up.
#[cfg(test)]
mod refusal_reason_tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;
    use vike_hub_protocol::frame::{read_frame_raw, write_frame};

    #[test]
    fn a_dial_that_hangs_up_after_the_welcome_is_refused_with_its_reason() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let client = thread::spawn(move || {
            let mut s = TcpStream::connect(addr).expect("dial");
            write_frame(&mut s, &HandshakeFrame::Hello { proto_version: PROTO_VERSION })
                .expect("hello");
            // The Welcome is read, then the dial leaves with no key to answer it.
            let _ = read_frame_raw(&mut s);
        });
        let (mut stream, peer) = listener.accept().expect("accept");
        stream.set_read_timeout(Some(SERVER_HANDSHAKE_DEADLINE)).expect("deadline");
        let keys = HubKeys::new(b"observe".to_vec(), b"control".to_vec());
        let (outcome, why) = run_handshake(&mut stream, &keys, &served_features(true), Some(peer));
        client.join().expect("client");
        assert!(matches!(outcome, HandshakeOutcome::Closed), "refused");
        assert!(why.contains("hung up before authenticating"), "{why}");
    }
}

/// The saved-run retention runs AFTER the answer is written ([`write_answer`]), and saving and pruning leave the
/// answer's bytes those of a process that saves nothing.
#[cfg(test)]
mod answer_before_prune_tests {
    use super::*;
    use vike_data::HistoryStoreMemory;
    use vike_hub_protocol::frame::write_frame;
    use vike_marketdata::interval::BarInterval;
    use vike_marketdata::interval::TimeUnit;
    use vike_model::SeriesOrigin;
    use vike_model::Venue;

    /// A socket that counts the saved runs under `runs_root` when the answer's first byte reaches it.
    struct Recorder<'a> {
        runs_root: &'a Path,
        runs_when_written: Option<usize>,
        bytes: Vec<u8>,
    }

    impl io::Write for Recorder<'_> {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            let root = self.runs_root;
            self.runs_when_written.get_or_insert_with(|| vike_runs::scan_runs(root).runs.len());
            self.bytes.extend_from_slice(buffer);
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Three saved runs of one Studio draft (a Rhai buffer saved as a file) under a retention of 2: each answer
    /// reaches the socket while every saved run is still there, each is the very bytes the unsaved run answers, and
    /// the prune comes after.
    #[test]
    fn a_saved_run_is_answered_before_the_retention_prunes_and_in_an_unsaved_runs_bytes() {
        let store = HistoryStoreMemory::new();
        let bars =
            vike_studio_core::test_support::walk::random_walk_bars(400, 60_000, Some("BTCUSDT"));
        store
            .append_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                &bars,
                None,
            )
            .expect("seed");
        let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(store);
        let root = tempfile::tempdir().expect("user data");
        let runs = root.path().join("runs").join("runs.db");
        let strategies = root.path().join("strategies");
        let script = vike_studio_core::test_support::cross_script::LONG_CROSS_SCRIPT;
        let draft = vike_strategy::file::draft::draft_of(script, &[]).expect("a draft");
        let path = strategies.join(&draft.file);
        std::fs::create_dir_all(path.parent().expect("its folder")).expect("the drafts folder");
        std::fs::write(&path, &draft.text).expect("the draft");
        let profile = format!(
            "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\ninterval = \"1m\"\nfrom = \"\"\n\
             to = \"\"\nkind = \"bar\"\n\n[account]\ninitial_capital = 10000.0\n\n[strategy]\nfile = \"{}\"\n",
            draft.file
        );
        let request = || Request::RunBacktest(profile.clone());
        let files = crate::studio_run::StrategyFiles::hub(
            vike_strategy::file::scan::StrategyRoots::mine_only(strategies.clone()),
        );
        let saving = StudyDirs {
            strategies: files.clone(),
            runs_root: runs.clone(),
            save_backtest_runs: true,
            run_retention: Some(vike_runs::RunRetention {
                keep_per_strategy: 2,
                marks_root: root.path().join("marks"),
            }),
            ..StudyDirs::working_directory()
        };
        let plain = StudyDirs { strategies: files, ..StudyDirs::working_directory() };
        let (unsaved, none) = handle_request(request(), &store, &plain, None, None, None);
        assert!(none.is_none(), "a process that saves nothing prunes nothing");
        assert!(matches!(unsaved, Response::Report(_)), "the run ran: {unsaved:?}");
        let mut expected = Vec::new();
        write_frame(&mut expected, &unsaved).expect("frame");
        let count = || vike_runs::scan_runs(&runs).runs.len();
        for saved in 1..=3 {
            let (response, retention) =
                handle_request(request(), &store, &saving, None, None, None);
            assert!(retention.is_some(), "a saved run leaves the retention for after its answer");
            assert_eq!(count(), saved, "nothing is pruned before the answer is written");
            let mut socket =
                Recorder { runs_root: &runs, runs_when_written: None, bytes: Vec::new() };
            write_answer(&mut socket, BodyCodec::Json, &response, retention, &runs)
                .expect("written");
            assert_eq!(socket.runs_when_written, Some(saved), "the answer went out first");
            assert_eq!(socket.bytes, expected, "the bytes of the run that saved nothing");
            assert_eq!(count(), saved.min(2), "then the retention pruned");
        }
    }
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod connection_tests;
