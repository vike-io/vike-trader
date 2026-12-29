//! `server`'s phase 2, the AUTHED SESSION: `serve_session` and the reply halves of two of its arms.
use vike_change_journal::ChangeActor;
use vike_hub_protocol::access::{ACCESS_DENIED, AccessList, CommandRoles, recheck, role_may};
use vike_hub_protocol::auth::VerbScope;
use vike_hub_protocol::frame::{BodyCodec, decode_body, write_reply_as};
use vike_hub_protocol::handshake::{
    already_authenticated, handshake_frame_of, reads_refusal_frame,
};
use vike_hub_protocol::refusal::{HubRefusal, RefusalHubLoop, RefusalHubLoopId};
use vike_tradehub_client::proto::SETTINGS_NEED_ADMIN;
use vike_tradehub_client::verbs::{command_roles, request_kind};
use vike_tradehub_client::wire::CommandWire;

use super::observer_push::PushShape;
use super::{
    AccountAdminSource, AccountRequestWire, Arc, CommandSink, ControlAcceptReply, ControlLimits,
    ControlLimitsConfig, LinkPolicy, MountViewWire, Person, PublisherHandle, Request, Response,
    Scope, SettingsShowSource, SocketAddr, StrategyStatusWire, TcpStream, accept_command,
    account_admission, command_kind, log_read_end, read_frame_raw, run_push_writer,
    venue_read_reply, write_all_flush,
};
use crate::refusals::RefusalTradehubSession;

/// [`handle_connection`]'s phase 2: the authed session — request/response until the client
/// subscribes (`SubscribeWith`) and this thread becomes the push writer, or a fault or a refusal closes it.
// whole per-connection input set it holds, minus what only the handshake needed.
#[expect(clippy::too_many_arguments)]
pub(super) fn serve_session(
    mut stream: TcpStream,
    publisher: PublisherHandle,
    // The access list this node admitted the person by (`HubKeys::access`); the per-write re-check reads it.
    access: Option<&AccessList>,
    // WHO this connection authenticated AS: the stable, non-secret fingerprint of the key whose mac or
    // signature verified, from the handshake's outcome. `None` would be a shared key nobody configured,
    // carried honestly rather than invented.
    key_id: Option<String>,
    // The person, for a device's connection (decision 0288); the per-write re-check and the journal's
    // person and device read it.
    person: Option<Person>,
    commands: Option<CommandSink>,
    limits: ControlLimitsConfig,
    settings: Option<Arc<SettingsShowSource>>,
    accounts: Option<Arc<AccountAdminSource>>,
    scope: Scope,
    peer: Option<SocketAddr>,
    policy: LinkPolicy,
) {
    // The ACTOR every write of this connection is journalled under, built ONCE: the key's id and, for a
    // device, its person and device (decision 0288). The scope word is the granted one: `control` on the
    // `Command` arm, `admin` on the `Account` arm, each of which refuses any other scope.
    let actor = ChangeActor::wire(
        peer.map(|p| p.to_string()).as_deref(),
        Some(scope.name()),
        key_id.as_deref(),
        person.as_ref().map(|p| (p.person.as_str(), p.device.as_str())),
    );
    // The per-write re-check (decision 0288 item 4): a device connection's row is read again before
    // every write and the write's row of the command table judged by the role read now, so a revoke or a
    // lowered role refuses it at once while reads go on. One SQLite read at an operator's pace, on this
    // connection's thread; a shared-key connection reads nothing.
    let write_refused = |command: CommandRoles| match recheck(access, person.as_ref(), command) {
        Ok(()) => false,
        Err(why) => {
            tracing::warn!(
                ?peer, ?scope, person = ?person, why = why.as_str(),
                "vike-tradehub: a write REFUSED — the device's access was re-read"
            );
            true
        }
    };
    // Control-command limits (a no-op for an Observe peer, which never reaches the Command arm):
    // this connection's own token bucket over the server-lifetime config.
    // ...handed the node's late-retry memory (decision 0270, D7), shared read-only.
    let mut limits = ControlLimits::new(limits)
        .with_boot_order_client_ids(Arc::clone(publisher.boot_order_client_ids()))
        // ...and the core's id session, whose space the door refuses (decision 0207's amendment of 2026-11-28).
        .with_order_client_id_session(Arc::clone(publisher.order_client_id_session()))
        // ...and told which venues the node prices (a paper-only node: the keyless ones it wired) and the series its
        // boot mounts trade (all a paper-only node's feeds reach), so an order on any other is refused in words.
        .with_identity(publisher.identity())
        // The daemon's boot rows leave their series empty (the live overlay owns it), so the series is read off the
        // core's rows: read off the boot rows themselves, it was empty, and every order on a mounted symbol was refused.
        .with_fed_series(publisher.boot_mount_series());
    // ...and the core's order table, which the published rows' keys are said in: every door gate looks a command's id
    // up there. A publisher never handed one keeps the surface's own, which names no published row.
    if let Some(sessions) = publisher.order_sessions_arc() {
        limits = limits.with_order_sessions(sessions);
    }
    // ONE-SHOT latch for the "this node cannot check where your command is going" warning — see its
    // emission in the `Request::Command` arm. Per CONNECTION, not per order, and not per process:
    // a new control link is a new operator session that has not been told.
    let mut unrouted_warned = false;
    // The client said it reads the refusal frame (`HandshakeFrame::Reads`); until then it is answered as it always was.
    let mut reads_frame = false;

    // --- The request loop: authed Observe session, until Subscribe ---
    loop {
        let body = match read_frame_raw(&mut stream) {
            Ok(b) => b,
            Err(e) => {
                log_read_end(&e, peer);
                return;
            }
        };
        // Each request is answered in the form it came in (`vike_hub_protocol::frame::BodyCodec`):
        // msgpack from a client that saw `FEATURE_WIRE_MSGPACK`, JSON from every other.
        let codec = BodyCodec::of(&body);
        // A refusal frame to a client that does not read one goes as the `Error` it always read.
        let reads = reads_frame;
        let reply = move |stream: &mut TcpStream, response: &Response| {
            let older = response.older_form(reads);
            write_reply_as(stream, codec, older.as_ref().unwrap_or(response))
        };
        // An older client's retired order client id key is REFUSED by name before decoding: the
        // decode would drop it and the node would mint, so a retried order would be placed twice.
        // (A JSON check: a client old enough to send the key predates msgpack.)
        if let Some(why) = vike_model::retired_order_client_id_refusal(&body) {
            let _ = reply(&mut stream, &Response::Error(why));
            continue;
        }
        // A handshake frame after AuthOk (a second `Hello`, a late `Auth`) is refused by name and the session kept:
        // every hub's one check and one text (`vike_hub_protocol::handshake`), JSON only, so a verb's msgpack or
        // LZ4 body is decoded once, below.
        if let Some(frame) = handshake_frame_of(&body) {
            // What the client reads (the refusal frame): recorded, never answered.
            if let Some(said) = reads_refusal_frame(&frame) {
                reads_frame = said;
                continue;
            }
            let kind = frame.kind();
            tracing::info!(
                ?peer,
                ?scope,
                verb = kind,
                "vike-tradehub: a {kind} refused — this connection is already authenticated and its scope \
                 is never re-negotiated"
            );
            // Best-effort reply: a dead peer ends the session at the next read.
            let _ = reply(&mut stream, &Response::Error(already_authenticated(&frame)));
            continue;
        }
        let request = match decode_body::<Request>(&body) {
            Ok(r) => r,
            Err(e) => {
                // A well-framed but undecodable body is a bad request, not a bad connection: every hub's
                // loop refusal. Best-effort reply: a dead peer ends the session at the next read.
                let refusal = RefusalHubLoop::Undecodable { why: e.to_string() };
                let _ = reply(&mut stream, &Response::Refused(refusal.into()));
                continue;
            }
        };
        // THE COMMAND TABLE (decision 0288's amendment of 2026-12-10): a device whose role does not admit the
        // request's row (`vike_tradehub_client::verbs::command_roles`) is refused before any arm, under every hub's
        // loop refusal: `backtester` nothing but the status block, `reader` no command, `trader` no setting and no
        // account verb.
        // A shared key carries no role and meets the arms' own gates.
        let row = command_roles(&request);
        let verb = match &request {
            Request::Command { command, .. } | Request::Preview(command) => command_kind(command),
            // The act's word (`set-credential`), never its payload.
            Request::Account(account) => account.verb.word(),
            other => request_kind(other),
        };
        if let Some(role) = person.as_ref().map(|p| p.role)
            && !role_may(role, row)
        {
            tracing::info!(
                ?peer, ?scope, person = ?person, verb,
                "vike-tradehub: a request REFUSED — above the device's role"
            );
            // A settings write keeps the owner's approved sentence (2026-11-16) under the loop's one id.
            let refusal = if is_settings_write(&request) {
                settings_need_admin()
            } else {
                RefusalHubLoop::above_role(verb, row, role).into()
            };
            if reply(&mut stream, &Response::Refused(refusal)).is_err() {
                return;
            }
            continue;
        }
        // THE ACTIVITY RECORD (the research-cloud plan's row 11.1): a request whose row of the command table WRITES
        // (`CommandRoles::writes`: never a read, a dry run or a poll), answered without a refusal, leaves ONE record naming this connection's person and device, whichever arm answered it. Recorded
        // before the reply is written, so a peer that leaves at once cannot drop it.
        let activity = settings.as_deref().and_then(|s| s.activity.as_ref()).filter(|_| row.writes);
        let reply = |stream: &mut TcpStream, response: &Response| {
            if let Some(journal) = activity
                && let Some(order_client_id) = accepted(response)
            {
                crate::audit::journal_wire_command(journal, &actor, verb, order_client_id);
            }
            reply(stream, response)
        };

        match request {
            // A reader's word with no stream behind it says nothing.
            Request::FrameRead | Request::ObserveResync | Request::ObserveSeries { .. } => {}
            // Transition to push mode — this thread becomes the writer for the rest of the session.
            Request::SubscribeWith(subscription) => {
                let shape = PushShape::asked(&subscription, codec);
                let topics = &subscription.topics;
                // THE PUSH WRITE BOUND, applied at the exact transition it governs: from here on
                // this thread only writes, so neither read policy above bounds anything any more,
                // and without this a peer that keeps its socket open and stops reading parks the
                // thread in `write_all` for as long as it likes (`PUSH_WRITE_TIMEOUT`'s doc). Fatal
                // on failure for the same reason the authed-policy replacement is: carrying on
                // would run the writer unbounded, which is precisely the defect.
                if let Err(e) = stream.set_write_timeout(policy.push_write_timeout) {
                    tracing::warn!(
                        ?peer, error = %e,
                        "vike-tradehub observe: could not apply the push write bound, closing"
                    );
                    return;
                }
                tracing::info!(
                    ?peer,
                    ?topics,
                    ?shape,
                    "vike-tradehub observe: subscribed (push mode)"
                );
                run_push_writer(&mut stream, &publisher, peer, policy, shape);
                return;
            }
            // A point-in-time snapshot off the publisher's current cell, in numbers and self-contained (protocol 6).
            Request::Snapshot => {
                let frame = publisher.snapshot_frame_now(codec);
                if let Err(e) = write_all_flush(&mut stream, &frame) {
                    tracing::warn!(?peer, error = %e, "vike-tradehub observe: snapshot write fault, closing");
                    return;
                }
            }
            Request::Ping => {
                if reply(&mut stream, &Response::Pong).is_err() {
                    return;
                }
            }
            // Control path (PR-12): only a Control-authenticated peer, on a node with a CommandSink,
            // may lower a command into the core. Every other case is refused, never folded.
            Request::Command { command: wire_command, reason } => {
                // (a) Scope gate: an Observe peer is read-only and can never command.
                if scope != Scope::Write {
                    // Best-effort reply: a dead peer ends the session at the next read.
                    let _ = reply(
                        &mut stream,
                        &Response::AuthDenied {
                            reason: "read-only: authenticated as Observe".into(),
                        },
                    );
                    continue;
                }
                // (a') The device's row, re-read: revoked or lowered below a command's rung since connect is
                // refused now; a shared key has no role and keeps its connect scope.
                let settings_write = matches!(wire_command, CommandWire::SetSetting { .. });
                let command_rung = CommandRoles::of_scope(VerbScope::Write, false);
                if write_refused(if settings_write { command_rung } else { row }) {
                    let _ =
                        reply(&mut stream, &Response::AuthDenied { reason: ACCESS_DENIED.into() });
                    continue;
                }
                // (a'') A SETTINGS write needs the ADMIN role (the owner's ruling of 2026-11-16) on the role read
                // now, its row of the table: an admin lowered since connect is refused in the approved words.
                if settings_write && write_refused(row) {
                    let _ = reply(&mut stream, &Response::Refused(settings_need_admin()));
                    continue;
                }
                // (b) Sink gate: control may be authenticated but not ENABLED on this node.
                let Some(sink) = &commands else {
                    // Best-effort reply: a dead peer ends the session at the next read.
                    let _ = reply(
                        &mut stream,
                        &Response::Refused(RefusalTradehubSession::ControlNotEnabled.into()),
                    );
                    continue;
                };
                // (c) The ONE acceptance path, `accept_command` (the Telegram channel,
                // `vike-telegram`, reaches it as one more control connection): edge limits (rate
                // token + notional cap), rationale sanitization, lowering, the single-writer lane,
                // and the audit record, in that ONE order. This connection's own `limits` bucket
                // and TCP `peer` are what make it this connection's call; everything else is
                // common by construction. `settings` is
                // the REQ-7 write lowering's source (the same boot-threaded handle the
                // `SettingsShow` arm reads) — a `SetSetting` on a source-less server refuses
                // inside, every other command ignores it.
                // (c.1) THE ENGINE ROSTER this command's address is checked against — read off the
                // publisher's snapshot cell PER COMMAND rather than captured at connect, because
                // this roster has exactly ONE transition, EMPTY -> PUBLISHED, and a per-command
                // read is what lets a connection opened BEFORE the core's first publish start
                // checking the moment it publishes instead of staying blind for as long as that
                // peer holds the socket. `Publisher::engine_venues`' own doc is the authority for
                // why EMPTY means "this core has not published yet" and never "this node runs no
                // engines". Operator cadence, one `Vec` per command, never the fold.
                //
                // ⚠ **This used to give a RUNTIME-MOUNT rationale — "a node can MOUNT an engine at
                // runtime (`CommandWire::MountStrategy`) and a roster frozen at handshake would
                // keep refusing a venue the node had since acquired" — and it was false in a way
                // that INVERTED the failure it named.** A runtime mount cannot add an engine:
                // `vike_core`'s `CoreThread::mount_strategy_runtime` refuses a mount whose route
                // key no engine ALREADY carries ("a mount cannot conjure one"), so this roster
                // never grows a venue after the first publish. And what a handshake-frozen roster
                // would actually cost is the OPPOSITE of over-refusal: frozen EMPTY on a peer that
                // connected before that first publish, it would check NOTHING for the life of the
                // socket — which is precisely the window the ⚠ warning below exists to announce.
                //
                // Written out rather than deleted, because the per-command read LOOKS like it is
                // defending against a roster that grows, and the next reader will re-derive the
                // same wrong reason from the same silence. (c.2) reached the true one first and
                // said it for both; this line now carries it too.
                let engines = publisher.engine_venues();
                // (c.2) …and the ROUTE-KEY roster the ACCOUNT gate is checked against, read off
                // the same cell PER COMMAND — for the reason (c.1) now gives as well, which this
                // line reached first and which is the true one for BOTH: this roster has exactly
                // ONE transition, EMPTY -> PUBLISHED. Nothing adds an engine at runtime
                // (`CoreThread::mount_strategy_runtime` refuses a mount whose route key no engine
                // carries — "a mount cannot conjure one"), so what a per-command read buys is that
                // a connection opened BEFORE the core's first publish starts checking the moment it
                // publishes, instead of staying blind for as long as that peer holds the socket.
                // A SECOND read rather than a second field of one: the two gates take different
                // slices because they answer different questions (`account_refusal`'s doc argues
                // it), and both are empty together because both project one `portfolio.venues`.
                let route_keys = publisher.engine_route_keys();
                // (c.3) …and the engine BLOCKS, the same cell a third time, for the one gate that
                // needs more than a key: a bracket's, which must know what its engine trades
                // (`bracket_refusal`). Read after the route keys, so the one EMPTY -> PUBLISHED
                // transition can only make this read the fuller of the two.
                let blocks = publisher.engine_blocks();
                // (c.4) …and the ROWS a `Modify` names (every row of its id), the same cell once more, for the
                // gates that need them: the notional ceiling, which sizes a `Modify` with the contract
                // multiplier of the instrument its OPEN row rests on (a bare order client id reaches its engine
                // no other way), and the several-accounts gate, which counts them all. Empty for an order the
                // snapshot does not hold — which the ceiling sizes at 1.0, as it always did. A `Submit` gets the order
                // that already carries ITS id, any status, for `order_client_id_reuse_refusal`. Read after the
                // blocks, so the one EMPTY -> PUBLISHED transition can only make it the fresher read.
                let orders = publisher.orders_named_by(&wire_command);
                // …and the held divergence a `ReconcileConfirm` names, for the audit record and the
                // admission of a symbol the row books that the engine does not trade (step 1e'), and a
                // cancel's or a modify's held `UnknownOrder` rows, for the unknown-id refusal's words.
                let recon = publisher.reconcile_alerts_named_by(&wire_command);
                // …and the mount rows an un-latch is judged against (`plan_unlatch`), empty for every other verb.
                let mounts = publisher.mounts_named_by(&wire_command);
                // ⚠ ONCE PER CONNECTION, not per order: the pre-publish window in which this node
                // cannot check an address is exactly the state nobody noticed for as long as the
                // fallback was silent, so it says so — and it says it once, because a per-order
                // line on a busy control link is a line an operator scrolls past.
                if engines.is_empty() && !unrouted_warned {
                    unrouted_warned = true;
                    tracing::warn!(
                        peer = ?peer,
                        "node command routing UNCHECKED on this connection: the core has published \
                         no engine set yet, so a command naming a venue this node does not run \
                         cannot be refused and falls through to the PRIMARY engine (the historical \
                         behaviour). It resolves itself on this core's first publish"
                    );
                }
                match accept_command(
                    wire_command,
                    reason.as_deref(),
                    &mut limits,
                    sink,
                    settings.as_deref(),
                    &engines,
                    &route_keys,
                    &publisher.not_running(),
                    &blocks,
                    &orders,
                    &recon,
                    &mounts,
                    publisher.symbol_admitter(),
                    peer,
                    Some(&actor),
                ) {
                    Ok(ControlAcceptReply::OrderClientId { order_client_id, notes, emulated }) => {
                        let emulated = emulated.map(str::to_string);
                        let ack = Response::Ack { order_client_id, notes, emulated };
                        if reply(&mut stream, &ack).is_err() {
                            return;
                        }
                    }
                    // The REQ-7 settings write: its acceptance is not an Ack (nothing entered
                    // the core, no order client id) — the reply carries the restart-to-apply signal.
                    Ok(ControlAcceptReply::SettingsWritten { restart_required }) => {
                        let written = Response::SettingsWritten { restart_required };
                        if reply(&mut stream, &written).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        // Best-effort reply: a dead peer ends the session at the next read.
                        let _ = reply(&mut stream, &e.reply());
                        // Only a `Gone` (the core's lane closed) ends the connection — a refusal or
                        // a transient `Busy` leaves this peer free to try again, exactly as before.
                        if e.is_fatal() {
                            return;
                        }
                    }
                }
            }
            // Preview path (v3): a Control peer asks what a command WOULD do WITHOUT executing it, the ONE dry run
            // (`preview_verdict`'s module doc is the argument). Not audit-logged as an executed command.
            Request::Preview(wire_command) => {
                // Scope gate: an Observe peer is read-only and can never command — nor preview a
                // command (same gate as `Request::Command`).
                if scope != Scope::Write {
                    // Best-effort reply: a dead peer ends the session at the next read.
                    let _ = reply(
                        &mut stream,
                        &Response::AuthDenied {
                            reason: "read-only: authenticated as Observe".into(),
                        },
                    );
                    continue;
                }
                let verdict =
                    super::preview::preview_verdict(&wire_command, &publisher, &mut limits);
                tracing::debug!(
                    ?peer,
                    kind = command_kind(&wire_command),
                    accepted = verdict.refusal.is_none(),
                    "vike-tradehub control: preview (dry-run, nothing executed)"
                );
                let accepted = verdict.refusal.is_none();
                // The bare text and its id apart: an older client reads `reason` as it always did.
                let (reason, refusal_id) =
                    verdict.refusal.map(|refusal| (refusal.text, refusal.id)).unzip();
                let preview =
                    Response::Preview { accepted, reason, refusal_id, notes: verdict.notes };
                if reply(&mut stream, &preview).is_err() {
                    return;
                }
            }
            // STRATEGY-level read (split-plane B4): what is this node running? Post-auth under
            // EITHER scope — it is read-only (identity + rendered params, data every pushed
            // snapshot already carries), so Observe suffices, exactly like `Snapshot`. Answered
            // from the publisher's process-static identity block plus its per-mount rows
            // (split-plane I10): a `[[mounts]]` daemon publishes one `MountViewWire` per mount
            // (`publish::spawn_with_mounts`); a publisher spawned without rows (the mount-less
            // `publish::spawn`, every pre-I10 caller) falls back to deriving the single row from
            // the identity block — byte-identical to the pre-I10 answer.
            //
            // ⚠ THE FALLBACK'S `live: id.live` IS THE WEAKER ANSWER, and it is kept only because
            // an identity-only publisher has no better one. `HubIdentityWire::live` is the
            // PROCESS-wide `flags.tradehub_live` gate; `MountViewWire::live` is documented as "this
            // MOUNT trades LIVE", a per-VENUE question the gate cannot answer — a mount whose venue
            // has no credentials, or one declared `data_only = true`, is gated LIVE and executes on
            // the paper book. `vike-tradehub`'s own daemon no longer takes this path at all: `main`
            // publishes a row per mount (single-mount daemons included) whose `live` comes from
            // `assemble_runtime`'s arming record and then from the account's tier
            // ([`strategy_status_response`]). Do not "simplify" by dropping those rows again.
            // In numbers and self-contained (protocol 6: `Response::StrategyStatus`'s codec).
            Request::StrategyStatus => {
                let resp = strategy_status_response(&publisher);
                if reply(&mut stream, &resp).is_err() {
                    return;
                }
            }
            // **ACCOUNT ADMINISTRATION** (`docs/decisions/0065`): the settings database's `account`
            // table, plus the one verb on this wire that carries a credential VALUE.
            //
            // The three parts of the barrier meet here, and each is a different KIND of thing:
            //
            //   1. STRUCTURAL — `accounts` is `None` on every box that has not DECLARED one, so
            //      there is no writer in this process to call and the frame is refused because
            //      there is nothing to refuse WITH. `served_features` withheld the capability
            //      string too, so a conforming client sent nothing; what reaches this arm with
            //      `None` is a client that skipped the negotiation.
            //   2. AUTHORIZATION — `Scope::Account`, a THIRD key. Checked here rather than at the
            //      handshake because the handshake grants a scope and this arm is where a scope
            //      becomes a capability; a Control peer that reached this frame is refused by name.
            //   3. CONFIDENTIALITY — decided at BOOT and unknowable here (`AccountAdminSource`'s
            //      own doc measures why the listener and the peer both answer wrongly), so it is
            //      carried on the handle rather than asked at the frame.
            //
            // ⚠ The refusals are audited NOWHERE, which is this daemon's uniform rule for every
            // refused command (`accept_command`'s `SetSetting` arm declares the same thing and
            // argues it). The ACCEPTED writes journal themselves, inside `apply`.
            Request::Account(req) => {
                // Every account verb is a write of the admin role's, so the device's row is re-read first.
                let resp = if write_refused(row) {
                    Response::Refused(RefusalHubLoop::AccessDenied.into())
                } else {
                    // A key's value goes to the gatewayhub over the settings source's link (row 1.3).
                    let key_writer = settings.as_deref().and_then(|s| s.key_writer.as_ref());
                    account_response(&accounts, key_writer, scope, &mut limits, peer, &actor, &req)
                };
                if reply(&mut stream, &resp).is_err() {
                    return;
                }
            }
            // SETTINGS read (split-plane REQ-7, read half): the node's effective settings-file
            // rows, from the boot-threaded [`SettingsShowSource`]. Post-auth under EITHER scope —
            // Observe suffices, and the argument is [`SettingsShowSource`]'s doc: the payload is
            // the FILES half only, redacted ON CONSTRUCTION in the shared `vike_config::show`
            // builder (the env-registry half, whose credential grid discloses `<set>`/`<unset>`
            // per credential key, is never served), leaving paths/addresses/flags — the
            // disclosure class an Observe peer already reads off the identity block. Read-only ⇒
            // no audit record, exactly like `Snapshot`/`StrategyStatus`.
            Request::SettingsShow => {
                let resp = match &settings {
                    Some(src) => src.response(),
                    // A server constructed without a source (possible through `serve(.., None)`;
                    // the shipped daemon always passes one) has no settings truth to report — an
                    // honest error, never a fabricated empty table (the `StrategyStatus`
                    // identity-less shape).
                    None => Response::Refused(RefusalTradehubSession::SettingsUnavailable.into()),
                };
                if reply(&mut stream, &resp).is_err() {
                    return;
                }
            }
            // DIRECTORY read: the settings database's venues and active accounts. Observe
            // suffices because the owner ruled on 2026-09-30 that the observe key may read the
            // account list — NOT because names are left out: the reply still says which venues
            // hold which tiers of account (`SettingsShowSource::directory` argues the scope), and
            // carries no credential value, key name or `credential` row. Read-only ⇒ no audit
            // record, like `Snapshot`/`SettingsShow`.
            Request::Directory => {
                let resp = match &settings {
                    Some(src) => src.directory(),
                    None => Response::Refused(RefusalTradehubSession::DirectoryUnavailable.into()),
                };
                if reply(&mut stream, &resp).is_err() {
                    return;
                }
            }
            // The node's STATUS BLOCK (`vike_hub_protocol::status`), the one every hub answers. Post-auth under EITHER
            // scope: the process's own numbers, nothing about trading. Read-only ⇒ no audit record.
            Request::Status => {
                let resp = Response::Status(Box::new(super::status_block(true)));
                if reply(&mut stream, &resp).is_err() {
                    return;
                }
            }
            // An operator's READ of one account at its venue (balance with allowances, or the venue's own open
            // orders), over the account's open trade lease. Post-auth under EITHER scope: it changes nothing at
            // the venue, in the book or on disk, so Observe suffices exactly as for `Directory`, and it takes no
            // control rate token (a read is no control command; the gatewayhub bounds the venue's cost). The
            // argument for the key, and for what it writes and folds (nothing), is `venue_read.rs`'s module
            // doc. The ask blocks THIS connection's thread for at most the lease registry's bound, never the
            // core's; it leaves no audit record, like every read, but `venue_read_reply` says it at `info`
            // because it spends a venue's request budget on a peer's word.
            Request::VenueRead { venue, account, kind } => {
                let resp =
                    venue_read_reply(publisher.venue_reads(), &venue, &account, kind, || {
                        (publisher.published_orders(), publisher.order_sessions_arc())
                    });
                if reply(&mut stream, &resp).is_err() {
                    return;
                }
            }
            // An operator's RESTART of one account (decision 0314): a WRITE of the trader role, so an Observe peer
            // is refused and a device's row is re-read first, as for a command. The ask blocks THIS connection's
            // thread for at most `RESTART_ANSWER_BOUND`, never the core's; what the watcher does is said at `ARMING:`.
            Request::AccountRestart { venue, account, engine } => {
                let resp = if scope != Scope::Write {
                    Response::AuthDenied { reason: "read-only: authenticated as Observe".into() }
                } else if write_refused(row) {
                    Response::AuthDenied { reason: ACCESS_DENIED.into() }
                } else {
                    crate::audit::record_account_restart(peer, &venue, &account, engine);
                    super::account_restart::account_restart_reply(
                        &venue,
                        &account,
                        engine,
                        super::account_restart::RESTART_ANSWER_BOUND,
                    )
                };
                if reply(&mut stream, &resp).is_err() {
                    return;
                }
            }
        }
    }
}

/// The order client id an ACCEPTED answer names (empty when it names none), or `None` for a refusal, which leaves no
/// activity record: a refused write changed nothing, and a peer the node refuses cannot grow the bounded journal.
fn accepted(response: &Response) -> Option<&str> {
    match response {
        Response::Refused(_) | Response::Error(_) | Response::AuthDenied { .. } => None,
        Response::Ack { order_client_id, .. } => Some(order_client_id),
        _ => Some(""),
    }
}

/// Whether `request` writes a setting: the one command whose refusal below `admin` keeps its own approved words.
fn is_settings_write(request: &Request) -> bool {
    matches!(request, Request::Command { command: CommandWire::SetSetting { .. }, .. })
}

/// A settings write refused below `admin`: the loop's `hub.command.above_role` id, in the owner's approved sentence
/// ([`SETTINGS_NEED_ADMIN`]), which an older client reads as the `Error` it always did.
fn settings_need_admin() -> HubRefusal {
    HubRefusal::new(RefusalHubLoopId::AboveRole.word(), SETTINGS_NEED_ADMIN)
}

/// The [`Request::StrategyStatus`] reply, composed from the publisher alone — the reply half of that
/// arm in [`serve_session`], split out so the arm reads as one request, one reply. The arm's own
/// comment (what the fallback row and the live overlay each argue) stays above it.
fn strategy_status_response(publisher: &PublisherHandle) -> Response {
    match publisher.identity() {
        Some(id) => {
            let mut mounts = publisher.mounts();
            if mounts.is_empty() {
                mounts = vec![MountViewWire {
                    order_client_id_code: None,
                    strategy: id.strategy,
                    params: id.params.clone(),
                    live: id.live,
                    venue: None,
                    symbol: None,
                    interval: None,
                    mount_id: None,
                    typed_params: None,
                    // ⚠ `None` and it cannot be otherwise HERE: this arm synthesises a
                    // row from the process-static IDENTITY BLOCK, which carries a
                    // strategy name and a params string and no mount config at all.
                    // The comment above says this daemon no longer takes this path —
                    // `main` publishes a row per mount, and THOSE carry the class from
                    // the profile. This is the old-shape fallback, so its `None` means
                    // "this row was derived, not published", which is the same thing it
                    // already means for the three empty addressing fields above.
                    asset_class: None,
                    // Derived, not published: the live overlay below writes it where a core row matches.
                    latched: false,
                    stopped: false,
                    stop_cause: None,
                    // Derived from no mount, so it names no account and the account overlay below skips it.
                    route_key: None,
                    tier: None,
                    not_running: false,
                    refused: false,
                    building: false,
                    sandbox: None,
                    error: None,
                }];
            }
            // The LIVE overlay (`FEATURE_STRATEGY_PARAMS`): the rows above are the process-static boot block, so their key
            // is empty and their `params` string is whatever the profile rendered at boot. The core's own snapshot is the
            // only thing that knows which mounts run and what each holds NOW, so the rows go through it here: a runtime
            // mount gains a row and an unmounted one loses its own (`PublisherHandle::mount_rows_now` is the rule).
            let mut mounts = publisher.mount_rows_now(mounts);
            // WHAT THE MOUNT'S ACCOUNT IS NOW, by the row's own route key and not by position: the boot's `live` is
            // stale after a tier change, which restarts the account and moves the mount to the new engine (`vike-core`'s
            // `add_engine_hot`). `engine_blocks` carries the newest block of a key; a key with no block yet (no
            // publish so far) keeps the boot's answer.
            let blocks = publisher.engine_blocks();
            let not_running = publisher.not_running();
            for row in mounts.iter_mut() {
                // The row's key (none: it names no account), compared as the typed key.
                let Some(vike_model::accounts::account_keys::AccountNamed::Known(key)) =
                    row.route_key
                else {
                    continue;
                };
                if let Some(stopped) = crate::publish::stopped_row(&not_running, key) {
                    row.not_running = true;
                    row.tier = stopped.tier.map(vike_model::Named::Known);
                    row.live = false;
                } else if let Some(tier) =
                    blocks.iter().find(|b| b.route_key == key).and_then(|b| b.tier)
                {
                    row.tier = Some(vike_model::Named::Known(tier));
                    row.live = tier != vike_model::AccountTier::Paper;
                }
            }
            Response::StrategyStatus(Box::new(StrategyStatusWire {
                effective_params: id.params.clone(),
                identity: id,
                mounts,
            }))
        }
        // An identity-less publisher (possible through `publish::spawn(.., None)`;
        // the shipped daemon always passes an identity) has no mounted truth to
        // report — an honest error, never a fabricated empty status.
        None => Response::Refused(RefusalTradehubSession::StrategyStatusUnavailable.into()),
    }
}

/// The [`Request::Account`] reply — admission first ([`account_admission`]), then the rate token,
/// then the write — the reply half of that arm in [`serve_session`], split out so the arm reads as
/// one request, one reply. The three parts of the barrier that meet at that arm are argued in the
/// comment that stays above it.
fn account_response(
    accounts: &Option<Arc<AccountAdminSource>>,
    key_writer: Option<&vike_gatewayhub_client::client::GatewayLink>,
    scope: Scope,
    limits: &mut ControlLimits,
    peer: Option<SocketAddr>,
    actor: &ChangeActor,
    req: &AccountRequestWire,
) -> Response {
    // ⚠ The decision is [`account_admission`]'s, not this arm's — see its doc for the
    // mutation that measured what an in-arm `match` cost. This tuple exists only to
    // bind `src` once admission has already said yes.
    match (accounts, account_admission(accounts.is_some(), scope)) {
        (Some(src), Ok(())) => {
            // ⚠ `req.verb.word()`, never `{req:?}` and never the request. The `Debug`
            // impl on `AccountRequestWire` redacts — but a redacting impl is a PROMISE, and
            // `word()` cannot carry a value at all. This is the line that says an
            // account verb happened on a box where the audit trail is the only record.
            tracing::warn!(
                ?peer,
                verb = req.verb.word(),
                barrier = src.barrier.as_str(),
                "vike-tradehub: ACCOUNT ADMIN verb accepted — this peer may write \
                 the credential store"
            );
            // The rate token, consumed for an account verb exactly as it is for every
            // control command: a flood is still a flood, and this surface opens a
            // SQLite transaction per frame. The notional cap is n/a — an account verb
            // is not an order and carries no qty×price to size, the `SetSetting`
            // vetting decision verbatim.
            match limits.vet_rate() {
                Some(refusal) => Response::Refused(refusal),
                None => match src.apply(req, actor, key_writer) {
                    Ok(r) => r,
                    Err(refusal) => Response::Refused(refusal),
                },
            }
        }
        // Both refusals — absent capability and wrong scope — carry the refusal
        // `account_admission` composed, so there is ONE authority for each string.
        (_, Err(refusal)) => Response::Refused(refusal),
        // Unreachable by construction: admission is handed `accounts.is_some()`, so an
        // `Ok` with a `None` source cannot occur. A daemon REFUSES rather than panics
        // (`docs/decisions/0013`), and the message says the impossible thing happened
        // rather than pretending the capability is merely unarmed.
        (None, Ok(())) => Response::Error(
            "account administration: internal inconsistency — admission passed while \
             this node holds no account writer. Nothing was written. Please report \
             this, it indicates a defect rather than a configuration problem."
                .into(),
        ),
    }
}
