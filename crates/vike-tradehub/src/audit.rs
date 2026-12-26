//! `audit` — the control-command audit trail (headless two-layer plan, Layer 2, PR-12).
//!
//! This is a SECURITY-SENSITIVE network write path: a remote `Scope::Write` peer can place and
//! cancel REAL orders on a live daemon, so every ACCEPTED control command (one the core's
//! [`vike_core::CommandSink`] took) must leave a durable record. v1 keeps that deliberately minimal:
//! ONE structured `tracing::info!` event per accepted command. A DENIED or malformed command is
//! surfaced by the server's `Response::Error` / `Response::AuthDenied` reply and by the connection
//! log; this records only what the core actually accepted, keyed by peer + verb + order-client-id.
//!
//! ⚠ **That "and by the connection log" used to be a stronger claim than the code supported, and
//! this lane is what exposed it.** The refusals were `tracing::info!` lines on
//! `vike_tradehub::server`, and the same `warn` file level (the `preferences.log_file_level` row)
//! that swallowed THIS module's records swallowed them too — so pinning only the accepted half
//! would have left a log file
//! holding a complete record of every command that was taken and no evidence whatever that anyone
//! had ever been turned away, which is WORSE than the old shape because the file now looks
//! authoritative. `crates/vike-tradehub/src/server/handshake.rs`'s two auth refusals (the bad-mac arm and
//! the control-disabled arm) are therefore emitted at `warn`, which is a level statement rather
//! than a pin: a refused handshake IS a fault, where an accepted command is not — that asymmetry
//! is the whole reason [`FILE_PIN`] exists for this module and not for that one.
//!
//! ⚠ The residual, declared rather than closed: the PRE-AUTH protocol refusals in the same
//! function (an undecodable opener, a verb before `Hello`, a frame that is not `Auth`) log NOTHING
//! at any level — they answer on the wire and drop the socket. A malformed-frame flood is visible
//! to a peer and to a packet capture, and to nothing on disk.
//!
//! # ⚠ A rolling log line is NOT a durable record — and the SETTINGS half no longer relies on one
//!
//! This module's original doc claimed the `tracing::info!` line "IS the durable audit record"
//! because [`vike_log`] writes a daily-rolling JSON `trace` file. That was measured and it is
//! false, twice over:
//!
//! * `vike_log::DEFAULT_MAX_LOG_DAYS` is the retention, `vike_log::LogConfig`'s `Default` uses it,
//!   and no binary overrides it. Rotation is daily, so a change from a handful of days ago has
//!   already been deleted.
//! * The live box runs its `preferences.log_file_level` row at `warn`, which is `LogConfig`'s
//!   `file_level`. These records are emitted at `info`. Measured on
//!   the live the CI box box: that daemon's 23 MB log file held **53,160 ERROR lines, 1,928 WARN lines
//!   and ZERO INFO lines.** The record never reached disk there at all.
//!   ⚠ **That second bullet is now CLOSED, and the first is not.** [`FILE_PIN`] raises this
//!   module's own target above the global file level, so an accepted command reaches the file
//!   again at the `warn` the shipped units set — `crates/vike-tradehub/tests/daemon/audit_reaches_disk.rs`
//!   is the proof, and it drives a real daemon at that exact level rather than an in-memory
//!   subscriber. The RETENTION half stands untouched: three daily files is still three daily files,
//!   which is why the change journal below remains the durable channel and the pin is not offered
//!   as a substitute for it.
//!
//! So [`record_settings_write`] now ALSO appends to the append-only CHANGE JOURNAL
//! ([`vike_change_journal`], `<project>/settings/state/changes/changes-YYYY-MM.jsonl`),
//! which nothing rotates away and no log level can silence. **The `tracing` line stays** — it is
//! the console/journald copy, and it is the right thing for an operator tailing a unit. The two are
//! built from the SAME sanitized, redacted cells, so they can never disagree about what changed.
//!
//! [`record`] — the ORDER-command trail — is journalled too since decision 0288 (item 5), by
//! [`journal_wire_command`]: one `wire_command` record per ACCEPTED write of the command table, naming
//! the person and device whose key sent it, in the ACTIVITY journal (`<project>/activity`, outside
//! `settings/`: the research-cloud plan's row 11.1), not in the change journal. Strategies run inside
//! the node and never cross the wire, so what is journalled there is a person's pace.
//!
//! ## The rationale (proto v4) and why it is SANITIZED
//!
//! The record answers *that* a command was accepted; `reason` answers *why*. It is an optional free
//! text an operator (or an agent) supplies alongside the command
//! ([`vike_tradehub_client::proto::Request::Command`]'s `reason` field), so an incident review reads
//! "peer 127.0.0.1 submitted order client id a3f10007 — *flattening ahead of the CPI print*" instead of the
//! order client id alone.
//!
//! That text is **remote input landing verbatim in a structured JSON log line**, which makes it a
//! LOG-INJECTION vector: a newline followed by a forged `{"kind":...}` object would append entries
//! that read exactly like genuine audit records, and an unbounded string would let one command
//! write an arbitrarily large line into the trace file. [`sanitize_reason`] is therefore mandatory
//! at the call site, not advisory — it strips every Unicode control character (so nothing can end
//! the line or embed a NUL) and caps the length ([`MAX_REASON_CHARS`], counted in CHARS so a
//! multi-byte sequence is never split). It is a pure function with its own unit tests below.
//!
//! The rationale is audit-only. It never reaches `OrderRequest`, the core fold, the journal, or any
//! venue — `server/control.rs` lowers the command and passes the reason here, nowhere else.

use std::net::SocketAddr;

use vike_change_journal::{Change, ChangeActor, ChangeJournal, ChangeOutcome};
use vike_model::accounts::account_keys::AccountRef;

/// The file-layer pin that keeps this module's records ON DISK, whatever the global file level is.
///
/// `(target, level)`, handed to `vike_log::LogConfig::file_target_pins` by
/// [`crate::tradehub_cli`]'s `run` — the composition root, which is where a binary's logging
/// decisions belong. The target is this module's own `tracing` target (a `tracing` event's default
/// target is the emitting module path), so the pin and the emit cannot drift apart without moving
/// this file.
///
/// **Why it has to exist**, and it is the module doc's own measurement: [`record`] emits at `info`,
/// every deployed daemon runs its `preferences.log_file_level` row at `warn` to bound the write
/// rate (a backfill once wrote 341 GB and nearly filled the disk under a live trading node), and
/// that row is the whole of `LogConfig::file_level` inside `vike_log::file_level_directive`. So on
/// the
/// live the CI box box an accepted control command left NO durable trace at all: a 23 MB log file held
/// 53,160 ERROR lines, 1,928 WARN lines and **zero INFO**. A gated surface with no record of what
/// passed the gate is half a gate.
///
/// ⚠ Three fixes were available and two are wrong. Raising [`record`] to `warn` makes an ORDINARY
/// accepted command look like a fault and pollutes every alerting rule that keys on the level.
/// Lowering the row to `info` re-opens the firehose the knob exists to close, and leaves the audit
/// trail at the mercy of the next operator who turns it down again. A pin is the only one of the
/// three that raises exactly the record that must survive and nothing else — and the file layer's
/// `off` does not exempt it either (`vike_log::file_level_directive_with_pins` carries that rule
/// and the one way to override it, which is naming this target outright).
pub const FILE_PIN: (&str, &str) = ("vike_tradehub::audit", "info");

/// The SECOND target the global file level may not silence: the core's own verdict on an operator
/// reconcile confirm (`reconcile confirm applied` at `info`, `REFUSED` at `warn`), which
/// [`record_reconcile_confirm`]'s line cannot carry because it is written when the command reaches the
/// core's QUEUE, before the fold decides anything. [`vike_core::CONFIRM_VERDICT_TARGET`] is the target
/// the core logs it on; it is a child of `vike_core::reconcile` on purpose, because the parent also
/// carries the per-pass `reconcile pass folded` INFO line (one a minute per venue under
/// `quarantine`, measured), and pinning the parent would put exactly that flood on disk.
///
/// Handed to `vike_log::LogConfig::file_target_pins` beside [`FILE_PIN`] by [`crate::tradehub_cli`]'s
/// `run`, and held by `confirm_verdict_pin_reaches_the_file_directive` below: remove either half and
/// an applied confirm leaves nothing durable but the audit line that says it was only accepted.
pub const CONFIRM_VERDICT_PIN: (&str, &str) = (vike_core::CONFIRM_VERDICT_TARGET, "info");

/// Every pin the daemon's file layer carries, in the order [`crate::tradehub_cli`]'s `run` hands
/// them to `vike_log::LogConfig::file_target_pins`: the ONE list, so a pin added here cannot be
/// forgotten there.
pub const FILE_PINS: [(&str, &str); 2] = [FILE_PIN, CONFIRM_VERDICT_PIN];

/// The recorded-rationale cap, in CHARS (not bytes): a bound on how much remote free text one
/// accepted command can write into the audit line. 512 is far more than a real "why" needs and far
/// less than a log-flooding payload wants.
pub const MAX_REASON_CHARS: usize = 512;

/// Record ONE accepted control command to the audit trail (the vike-log JSON trace file). `kind` is
/// the command verb (`"submit"` / `"cancel"` / `"modify"` / `"mass_cancel"` / `"flatten"` /
/// `"market_exit"` / `"set_trading_state"` / `"update_params"` — `server::control::lowering::command_kind` is the
/// authority); `order_client_id` is the order-client-id it targeted (empty for the
/// account-wide verbs, `update_params` included). `reason` is the caller-supplied rationale — it MUST already have been run
/// through [`sanitize_reason`] (the server's Command arm does exactly that); `None` records no
/// `reason` field at all, so a command with no rationale logs byte-identically to pre-v4. Emitted at
/// `info` so it always reaches the file layer. `peer` is optional because `TcpStream::peer_addr` can
/// fail — the whole server module carries it as `Option`.
pub fn record(peer: Option<SocketAddr>, kind: &str, order_client_id: &str, reason: Option<&str>) {
    tracing::info!(?peer, kind, order_client_id, reason, "vike-tradehub control: command accepted");
}

/// The actor a control write is journalled under: the connection's own (`actor`, built once per
/// connection by the session), or — for a surface that authenticated no key — the peer alone under
/// `control` and NO key id, never an invented one.
pub fn wire_actor(peer: Option<SocketAddr>, actor: Option<&ChangeActor>) -> ChangeActor {
    actor.cloned().unwrap_or_else(|| {
        ChangeActor::wire(peer.map(|p| p.to_string()).as_deref(), Some("control"), None, None)
    })
}

/// Record ONE accepted WRITE of the command table in the ACTIVITY journal (decision 0288 item 5, the research-cloud
/// plan's row 11.1; `crates/vike-tradehub/src/server/session.rs`'s `serve_session` calls it for every write it
/// answers without a refusal): `verb` is the command's word ([`record`]'s `kind`, or the request's name),
/// `order_client_id` empty for a verb that names none. Names and ids only: the reason and every value stay in the log
/// line. A failed append is an `error` and never fails the command the node already took.
pub fn journal_wire_command(
    journal: &ChangeJournal,
    actor: &ChangeActor,
    verb: &str,
    order_client_id: &str,
) {
    let change =
        Change::wire_command(ChangeOutcome::Applied, actor.clone(), verb, order_client_id, "");
    if let Err(e) = journal.append(vike_model::now_ms(), &change) {
        tracing::error!(
            error = %e,
            dir = %journal.dir().display(),
            verb,
            order_client_id,
            "vike-tradehub: an accepted write NOT recorded to the activity journal"
        );
    }
}

/// Record ONE accepted reconcile CONFIRM (`CommandWire::ReconcileConfirm`): [`record`]'s twin for the one
/// verb whose subject is neither an order nor the account, so `order_client_id` is empty and the line would
/// otherwise say only that SOME divergence was confirmed.
///
/// `row` is the held divergence the id names, read off the PUBLISHED snapshot at acceptance (what
/// the operator's `trade reconcile ls` showed); `None` when that snapshot no longer holds the id
/// (`reconcile_held = false`: confirmed already, cleared by a later pass, or from before a restart) -
/// the core will refuse it, and the line says what was asked for anyway. The id is the digest of the
/// divergence's identity, so the same id names the same divergence across a restart.
///
/// ⚠ This records that the command was ACCEPTED INTO THE CORE'S QUEUE, like every line here; the
/// core's own verdict (applied, or refused with a reason) is the `vike_core::reconcile::confirm`
/// line `reconcile confirm applied` / `reconcile confirm REFUSED` carrying the same `id`, which
/// [`CONFIRM_VERDICT_PIN`] keeps on disk at the `warn` file level.
///
/// `detail` is venue-derived text landing in a structured line, so it passes [`sanitize_value`]'s
/// control-strip and cap like every remote-influenced cell here. No credential can reach it: the
/// row is an id, a route key, a kind name and a description of a position or an order.
pub fn record_reconcile_confirm(
    peer: Option<SocketAddr>,
    id: u64,
    row: Option<&vike_execution::ReconcileAlertView>,
    reason: Option<&str>,
) {
    record_reconcile("recon_confirm", peer, id, row, reason);
}

/// The ONE line [`record_reconcile_confirm`] and [`record_reconcile_cancel`] write, `command` being the verb's
/// audit `kind`: the held row's account, kind and sanitized detail beside the id, `order_client_id` empty.
fn record_reconcile(
    command: &'static str,
    peer: Option<SocketAddr>,
    id: u64,
    row: Option<&vike_execution::ReconcileAlertView>,
    reason: Option<&str>,
) {
    let account = row.map(|r| r.account.word());
    let kind = row.map_or("", |r| r.kind.word());
    let detail = row.map(|r| sanitize_value(&r.detail));
    tracing::info!(
        ?peer,
        kind = command,
        order_client_id = "",
        reconcile_id = id,
        reconcile_held = row.is_some(),
        reconcile_account = account.as_deref().unwrap_or(""),
        reconcile_kind = kind,
        reconcile_detail = detail.as_deref(),
        reason,
        "vike-tradehub control: command accepted"
    );
}

/// Record ONE accepted reconcile CANCEL (`CommandWire::ReconcileCancel`, decision 0196 rule (b)):
/// [`record_reconcile_confirm`]'s twin, with the same row read off the published snapshot, so the line
/// names WHICH held order the operator asked the core to send a cancel for (`reconcile_held = false`: the
/// snapshot no longer holds the id, the core will refuse it).
///
/// ⚠ It records that the command reached the core's QUEUE. The core's own verdict (`reconcile cancel
/// SENT` at `info`, `REFUSED` at `warn`, carrying the same `id`) is on [`CONFIRM_VERDICT_PIN`]'s target.
/// `detail` is venue-derived text and passes [`sanitize_value`] like [`record_reconcile_confirm`]'s.
pub fn record_reconcile_cancel(
    peer: Option<SocketAddr>,
    id: u64,
    row: Option<&vike_execution::ReconcileAlertView>,
    reason: Option<&str>,
) {
    record_reconcile("recon_cancel", peer, id, row, reason);
}

/// Record ONE accepted PER-VENUE RESUME (`CommandWire::ResumeVenue`, decision 0180): [`record`]'s twin
/// for the one account-wide-shaped verb that names a VENUE, so the line carries it (and whether the
/// operator forced past a link that was still down). Without them the generic line would read as
/// the node-wide `set_trading_state` it is not.
///
/// ⚠ This records that the command was ACCEPTED INTO THE CORE'S QUEUE, like every line here. The
/// core's own verdict (which engines went back to which state, or why it refused: the link is still
/// down, nothing is halted) is the `vike_core::link_deadman` WARN `OPERATOR RESUMED THE VENUE` /
/// `OPERATOR RESUME OF THE VENUE REFUSED` carrying the same `venue`; it is a WARN so it reaches the
/// file at the shipped level, and a note in the recent events.
///
/// `venue` is remote text landing in a structured line, so it passes [`sanitize_value`] like every
/// remote-influenced cell here.
pub fn record_resume_venue(
    peer: Option<SocketAddr>,
    venue: &str,
    force: bool,
    reason: Option<&str>,
) {
    let venue = sanitize_value(venue);
    tracing::info!(
        ?peer,
        kind = "resume_venue",
        order_client_id = "",
        venue = venue.as_str(),
        force,
        reason,
        "vike-tradehub control: command accepted"
    );
}

/// Record ONE accepted ACCOUNT-scoped trading state (`CommandWire::SetAccountTradingState`):
/// [`record`]'s twin for the one state verb that names a BOOK, so the line carries the account's route key
/// and the state asked for. Without them the generic line would read as the node-wide
/// `set_trading_state` it is not.
///
/// ⚠ This records that the command was ACCEPTED INTO THE CORE'S QUEUE, like every line here. The
/// core's own verdict (set, clamped to the node's floor, skipped because the link dead-man holds the
/// venue, or refused) is the `SetAccountTradingState` note in the recent events and the matching
/// `vike_core::core` / `vike_core::link_deadman` line, which are WARN when the state asked for was not
/// the state set.
///
/// `route_key` is the key the door read (a venue's word and a label of `[A-Z0-9]`): its word goes on the line as it is.
pub fn record_set_account_state(
    peer: Option<SocketAddr>,
    route_key: AccountRef,
    state: vike_model::TradingState,
    reason: Option<&str>,
) {
    let route_key = route_key.word();
    tracing::info!(
        ?peer,
        kind = "set_account_trading_state",
        order_client_id = "",
        route_key = route_key.as_str(),
        state = ?state,
        reason,
        "vike-tradehub control: command accepted"
    );
}

/// Record ONE accepted GIVE-BACK of an admitted symbol (`CommandWire::UnadmitSymbol`, decision 0205): [`record`]'s
/// twin for the verb that names a BOOK and a SYMBOL, so the line carries both. Without them the generic line would
/// not say which slot the operator freed.
///
/// ⚠ This records that the statement was ACCEPTED INTO THE CORE'S QUEUE, like every line here. The engine's own
/// verdict (given back, or refused because it still holds a position or an order in the symbol) is the
/// `AdmitSymbol` note in the recent events and the matching `vike_core::core` line, which is a WARN on a refusal.
///
/// `symbol` is remote text landing in a structured line, so it passes [`sanitize_value`]; `route_key` is the key the
/// door read, written as its word.
pub fn record_unadmit_symbol(
    peer: Option<SocketAddr>,
    route_key: AccountRef,
    symbol: &str,
    reason: Option<&str>,
) {
    let route_key = route_key.word();
    let symbol = sanitize_value(symbol);
    tracing::info!(
        ?peer,
        kind = "unadmit_symbol",
        order_client_id = "",
        route_key = route_key.as_str(),
        symbol = symbol.as_str(),
        reason,
        "vike-tradehub control: command accepted"
    );
}

/// Record ONE operator's RESTART of an account (`Request::AccountRestart`, decision 0314) as it reaches the watcher:
/// the venue and account words as the peer sent them (bounded and stripped), and whether its ENGINE was asked too.
/// What came of it is the watcher's `ARMING:` line.
pub fn record_account_restart(peer: Option<SocketAddr>, venue: &str, account: &str, engine: bool) {
    let (venue, account) = (sanitize_value(venue), sanitize_value(account));
    tracing::info!(
        ?peer,
        kind = "account_restart",
        order_client_id = "",
        venue = venue.as_str(),
        account = account.as_str(),
        engine,
        "vike-tradehub control: command accepted"
    );
}

/// Record ONE accepted UN-LATCH of a mount's budget (`CommandWire::UnlatchMount`, decision 0239): [`record`]'s twin
/// for the verb that names a MOUNT, so the line carries its id. Without it the generic line would not say whose
/// budget the operator cleared.
///
/// ⚠ This records that the command was ACCEPTED INTO THE CORE'S QUEUE, like every line here. The core's own verdict
/// (cleared with the new base, or refused because the mount still holds a position or a live order) is the
/// `MOUNT BUDGET UNLATCHED` / `MOUNT UNLATCH REFUSED` note in the recent events and the matching
/// `vike_core::risk_clock` WARN, which carry the same mount id.
///
/// `mount_id` is remote text landing in a structured line, so it passes [`sanitize_value`].
pub fn record_unlatch_mount(peer: Option<SocketAddr>, mount_id: &str, reason: Option<&str>) {
    let mount_id = sanitize_value(mount_id);
    tracing::info!(
        ?peer,
        kind = "unlatch_mount",
        order_client_id = "",
        mount_id = mount_id.as_str(),
        reason,
        "vike-tradehub control: command accepted"
    );
}

/// Record ONE accepted SETTINGS WRITE (`CommandWire::SetSetting`, split-plane REQ-7) — the
/// [`record`] twin for the one control command that lands on DISK rather than in the core (no
/// order client id to key by). The record carries the file, the full dotted key, and the **old → new
/// values** — a `None` `old` (recorded as an absent field, the `reason` idiom) means the key was
/// not set in the file before — because a POLICY edit's whole audit story is what the ceiling
/// changed FROM and TO, and a record without both would leave an incident review diffing file
/// history to learn it.
///
/// `old`/`new` are REMOTE-INFLUENCED text (the new value is the peer's own string; the old value
/// came off a disk file a peer may have written earlier) landing in the structured JSON line, so
/// both pass the same control-strip + length-cap discipline as the rationale
/// ([`sanitize_value`]). A credential-shaped KEY's values are additionally redacted outright
/// (`vike_config::is_secret_key`) — pure insurance today, since no settings key is
/// credential-shaped (`vike_config::show`'s construction-time pin), but this line must not be
/// the one surface that leaks if that ever changes. `reason` follows [`record`]'s contract
/// exactly (already sanitized by the caller).
///
/// ⚠ **TWO destinations, one set of cells.** The `tracing::info!` line is the console/journald
/// copy; the append-only CHANGE JOURNAL ([`SettingsWriteAudit::journal`]) is the durable one, and
/// the module doc carries the measurement that made the second necessary. Both are built from the
/// same sanitized-and-redacted `old`/`new`, so no redaction can apply to one and not the other.
pub fn record_settings_write(audit: SettingsWriteAudit<'_>) {
    let SettingsWriteAudit { peer, actor, journal, now_ms, write, reason, outcome } = audit;
    // ⚠ There is no FILE any more (0086) — the change-journal's `ChangeTargetSetting.file` cell carries
    // the key's own SECTION WORD instead (`"policy"`, never `"policy.toml"`), which is what
    // `RowReport` itself has no field for: it is a pure function of the key `write` already names.
    let key = write.key.as_str();
    let file = key.split('.').next().unwrap_or("");
    let (old, new) = if vike_config::is_secret_key(key) {
        (
            write.old_value.as_ref().map(|_| vike_config::redact::REDACTED.to_string()),
            vike_config::redact::REDACTED.to_string(),
        )
    } else {
        (write.old_value.as_deref().map(sanitize_value), sanitize_value(&write.new_value))
    };
    tracing::info!(
        ?peer,
        kind = "set_setting",
        file,
        key,
        old = old.as_deref(),
        new = new.as_str(),
        reason,
        "vike-tradehub control: settings write accepted"
    );

    // …and the DURABLE half. Built from the SAME `old`/`new` locals the line above used, so the
    // console copy and the ledger can never disagree about what changed — including about a
    // redaction. A journal-less surface (a server booted with no settings directory: the walk found
    // no project) keeps the pre-journal behaviour exactly.
    let Some(journal) = journal else { return };
    let change = Change::set_setting(
        outcome,
        // The connection's actor: its scope is `control` (the server's `Request::Command` arm refuses
        // anything but `Scope::Write` before `crate::server::control::accept_command` is reached),
        // its key id the key that authenticated and, for a device, its person and device.
        actor,
        file,
        key,
        old.as_deref(),
        &new,
    )
    .with_reason(reason);
    if let Err(e) = journal.append(now_ms, &change) {
        // A journal failure must not fail the write that already landed on disk — the setting IS
        // changed, and refusing to acknowledge it would be a worse lie than a missing record. It is
        // logged at `error` deliberately: that is the ONE level a `warn` file level (the live box's
        // `preferences.log_file_level` row) still lets through, so the failure of the durable
        // channel is itself durable.
        tracing::error!(
            error = %e,
            dir = %journal.dir().display(),
            file,
            key,
            "vike-tradehub control: settings write NOT recorded to the change journal"
        );
    }
}

/// ONE accepted settings write and everywhere it is recorded — [`record_settings_write`]'s whole
/// argument list.
///
/// A struct rather than seven positional parameters, for two reasons that both bite: clippy's
/// `too_many_arguments` fires at eight and this path is under `-D warnings`, and — the one that
/// matters — `file`/`key`/`old`/`new` as four adjacent `&str`s is a call site where a transposition
/// compiles. `write` is taken WHOLE, as `vike_config::write::SettingsWrite` (since replaced by
/// [`vike_config::write::RowReport`]), whose own doc calls
/// itself "the audit record's raw material": the four cells travel together, in the order the type
/// declares, and cannot be re-ordered at a call site at all.
pub struct SettingsWriteAudit<'a> {
    /// The TCP peer, or `None` for a surface that has none (`TcpStream::peer_addr` can also fail —
    /// the whole server module carries it as an `Option` for that reason).
    pub peer: Option<SocketAddr>,
    /// WHO — the connection's actor ([`wire_actor`]): the key that authenticated it and, when a
    /// device key signed, its person and device (decision 0288). The peer ADDRESS is not an
    /// identity (it changes with the tunnel and is trivially shared); the credential is. A caller
    /// that authenticated no key records an ABSENT `key_id`, never an empty or placeholder one.
    pub actor: ChangeActor,
    /// Where the DURABLE record goes. `None` keeps the pre-journal behaviour (the `tracing` line
    /// alone) — the honest state for a server whose boot walk found no project directory.
    pub journal: Option<&'a ChangeJournal>,
    /// The instant to stamp, supplied by the caller: [`vike_change_journal`] reads no clock
    /// (it is inside `crates/vike-ops/tests/architecture/clock_pin.rs`'s scope), so the timestamp is a
    /// parameter all the way down.
    pub now_ms: i64,
    /// What the write did, verbatim from the writer.
    pub write: &'a vike_config::write::RowReport,
    /// The operator's rationale — already through [`sanitize_reason`] at the call site.
    pub reason: Option<&'a str>,
    /// Whether the running node picked the change up, or keeps its boot-time value until restarted
    /// — the same bit `crate::server::control::ControlAcceptReply`'s `SettingsWritten { restart_required }` carries to
    /// the peer. Recording it is what makes the journal answer "was that ceiling ACTUALLY armed"
    /// rather than only "was it written".
    pub outcome: ChangeOutcome,
}

/// [`sanitize_reason`]'s discipline for a VALUE cell: strip every Unicode control character and
/// cap at [`MAX_REASON_CHARS`] chars — but, unlike a rationale, an EMPTY value stays an empty
/// string rather than becoming `None`: "the key was set to nothing" is a real old/new value, not
/// an absent one (absence is [`record_settings_write`]'s `old: None`, meaning "not set at all").
fn sanitize_value(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).take(MAX_REASON_CHARS).collect()
}

/// Make a remote-supplied rationale SAFE to write into the structured audit line — the pure gate
/// [`record`]'s callers must pass every `reason` through. In order:
///
/// 1. **Strip every Unicode control character** (`char::is_control` — C0 `\n` `\r` `\t` `\0` … and
///    C1). This is the load-bearing step: without it a newline plus a forged JSON object could
///    fabricate audit entries in the trace file.
/// 2. **Cap at [`MAX_REASON_CHARS`] chars** of what survives. Counted in CHARS, so a multi-byte
///    UTF-8 sequence is never split (a byte-wise truncation could emit invalid UTF-8).
/// 3. **Trim surrounding whitespace**, then map an EMPTY result to `None` rather than `Some("")` —
///    a rationale of nothing is no rationale, and an empty field in the audit line is noise that
///    reads like a supplied-but-blank explanation.
///
/// A `None` input is `None` out (no rationale given). Note the ONE residual, documented rather than
/// silently carried: non-control text is preserved verbatim, so display-layer trickery that needs no
/// control characters (e.g. bidirectional-override formatting characters) survives. That cannot
/// forge a record — the line, its field set, and its framing are intact — it can only render oddly
/// in a terminal.
pub fn sanitize_reason(raw: Option<&str>) -> Option<String> {
    let cleaned: String = raw?.chars().filter(|c| !c.is_control()).take(MAX_REASON_CHARS).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The reconcile confirm and cancel audit lines, field for field** (one `record_reconcile` since they
    /// were two copies): INFO on this module's target, the verb's own `kind`, the held row's account, kind
    /// and SANITIZED detail, and the same line with empty cells and `reconcile_held = false` for an id the
    /// snapshot no longer holds.
    #[test]
    fn the_reconcile_confirm_and_cancel_lines_are_pinned() {
        let row = vike_execution::ReconcileAlertView {
            id: 7,
            kind: vike_model::ReconcileDivergenceKind::PositionDrift,
            detail: "long 2\nvs 1".to_string(),
            detail_says: None,
            proposed_event_count: 1,
            account: vike_execution::testing::account_key("bybit#DEMO"),
            fill_symbol: None,
            fill_qty: 0.0,
        };
        let peer: Option<SocketAddr> = Some("127.0.0.1:9".parse().expect("an address"));
        type Record =
            fn(Option<SocketAddr>, u64, Option<&vike_execution::ReconcileAlertView>, Option<&str>);
        let cases: [(&str, Record); 2] = [
            ("recon_confirm", record_reconcile_confirm),
            ("recon_cancel", record_reconcile_cancel),
        ];
        for (verb, record) in cases {
            let ((), events) = vike_log::capture::captured(|| {
                record(peer, 7, Some(&row), Some("checked"));
                record(None, 8, None, None);
            });
            assert_eq!(events.len(), 2, "{verb}: {events:#?}");
            let field =
                |e: &vike_log::capture::CapturedEvent, k: &str| e.field(k).map(str::to_string);
            for event in &events {
                assert_eq!(event.level, tracing::Level::INFO, "{verb}");
                assert_eq!(event.target, "vike_tradehub::audit", "{verb}");
                assert_eq!(event.message, "vike-tradehub control: command accepted", "{verb}");
                assert_eq!(field(event, "kind").as_deref(), Some(verb));
                assert_eq!(field(event, "order_client_id").as_deref(), Some(""));
            }
            let (held, gone) = (&events[0], &events[1]);
            let names =
                |e: &vike_log::capture::CapturedEvent| e.fields.keys().cloned().collect::<Vec<_>>();
            assert_eq!(
                names(held),
                [
                    "kind",
                    "order_client_id",
                    "peer",
                    "reason",
                    "reconcile_account",
                    "reconcile_detail",
                    "reconcile_held",
                    "reconcile_id",
                    "reconcile_kind"
                ],
                "{verb}"
            );
            assert_eq!(field(held, "peer").as_deref(), Some("Some(127.0.0.1:9)"), "{verb}");
            assert_eq!(field(held, "reconcile_id").as_deref(), Some("7"), "{verb}");
            assert_eq!(field(held, "reconcile_held").as_deref(), Some("true"), "{verb}");
            assert_eq!(field(held, "reconcile_account").as_deref(), Some("bybit#DEMO"), "{verb}");
            assert_eq!(field(held, "reconcile_kind").as_deref(), Some("PositionDrift"), "{verb}");
            assert_eq!(field(held, "reconcile_detail").as_deref(), Some("long 2vs 1"), "{verb}");
            assert_eq!(field(held, "reason").as_deref(), Some("checked"), "{verb}");
            assert_eq!(field(gone, "reconcile_id").as_deref(), Some("8"), "{verb}");
            assert_eq!(field(gone, "reconcile_held").as_deref(), Some("false"), "{verb}");
            assert_eq!(field(gone, "reconcile_account").as_deref(), Some(""), "{verb}");
            assert_eq!(field(gone, "reconcile_kind").as_deref(), Some(""), "{verb}");
            assert_eq!(field(gone, "peer").as_deref(), Some("None"), "{verb}");
            assert_eq!(field(gone, "reconcile_detail"), None, "{verb}: no row, no detail");
            assert_eq!(field(gone, "reason"), None, "{verb}: no reason, no field");
        }
    }

    /// ⚠ The core's verdict on an operator reconcile confirm is `info` when applied, and the shipped
    /// units run the file at `warn`: without its pin the `applied` line never reaches the file. The
    /// directive at `warn` names the confirm target and the audit target, and NOT their parent
    /// `vike_core::reconcile`, which carries the once-a-minute `reconcile pass folded` INFO line.
    #[test]
    fn confirm_verdict_pin_reaches_the_file_directive() {
        let pins: Vec<(String, String)> =
            FILE_PINS.iter().map(|(t, l)| (t.to_string(), l.to_string())).collect();
        let directive = vike_log::file_level_directive_with_pins("warn", &pins);
        let named =
            |target: &str| directive.split(',').any(|d| d.trim() == format!("{target}=info"));
        assert!(named("vike_tradehub::audit"), "{directive}");
        assert!(named("vike_core::reconcile::confirm"), "{directive}");
        assert!(
            !directive.split(',').any(|d| d.trim().starts_with("vike_core::reconcile=")),
            "the parent target must not be pinned: {directive}"
        );
        // The pin is a child of the target the per-pass line uses, so filters naming the parent
        // (and the console's) still reach it.
        assert!(CONFIRM_VERDICT_PIN.0.starts_with("vike_core::reconcile::"));
    }

    #[test]
    fn sanitize_reason_passes_ordinary_text_through() {
        assert_eq!(
            sanitize_reason(Some("flattening ahead of the CPI print")).as_deref(),
            Some("flattening ahead of the CPI print")
        );
        // Non-ASCII, non-control text is NOT mangled — only control characters are removed.
        assert_eq!(
            sanitize_reason(Some("écart trop large — 幅が広い")).as_deref(),
            Some("écart trop large — 幅が広い")
        );
        assert_eq!(sanitize_reason(None), None);
    }

    #[test]
    fn sanitize_reason_strips_every_control_char() {
        // THE reason this function exists: a newline + a forged audit-shaped JSON object must not
        // survive into the structured trace line.
        let injected = "flat\n{\"kind\":\"forged\",\"order_client_id\":\"evil\"}\r\nmore";
        let out = sanitize_reason(Some(injected)).unwrap();
        assert_eq!(out, "flat{\"kind\":\"forged\",\"order_client_id\":\"evil\"}more");
        assert!(!out.contains('\n') && !out.contains('\r'), "no line terminator survives: {out:?}");
        // Tabs, NUL and the C1 block go the same way.
        assert_eq!(sanitize_reason(Some("a\tb\u{0}c\u{7f}d\u{85}e")).as_deref(), Some("abcde"));
        // …and nothing but control characters is nothing at all.
        assert_eq!(sanitize_reason(Some("\n\r\t\u{0}")), None);
    }

    #[test]
    fn sanitize_reason_truncates_at_the_cap() {
        let long = "x".repeat(MAX_REASON_CHARS + 88);
        let out = sanitize_reason(Some(&long)).unwrap();
        assert_eq!(out.chars().count(), MAX_REASON_CHARS);
        assert_eq!(out, "x".repeat(MAX_REASON_CHARS));
        // Exactly at the cap is NOT truncated.
        let exact = "y".repeat(MAX_REASON_CHARS);
        assert_eq!(sanitize_reason(Some(&exact)).as_deref(), Some(exact.as_str()));
        // The cap counts what SURVIVES the strip, not the raw input: 600 payload chars interleaved
        // with newlines still yields 512 payload chars, not 512 minus the newlines.
        let noisy = "z\n".repeat(600);
        assert_eq!(sanitize_reason(Some(&noisy)).unwrap().chars().count(), MAX_REASON_CHARS);
    }

    #[test]
    fn sanitize_reason_never_splits_a_multibyte_sequence() {
        // '☃' is 3 bytes: a BYTE-wise truncation at 512 would land mid-sequence and produce invalid
        // UTF-8. Char-wise truncation keeps exactly 512 whole chars = 1536 bytes.
        let snow = "☃";
        assert_eq!(snow.len(), 3, "the fixture must actually be multi-byte");

        let exactly_cap = snow.repeat(MAX_REASON_CHARS);
        let out = sanitize_reason(Some(&exactly_cap)).unwrap();
        assert_eq!(out, exactly_cap, "a 512-CHAR multibyte string is untouched");
        assert_eq!(out.chars().count(), MAX_REASON_CHARS);
        assert_eq!(out.len(), MAX_REASON_CHARS * 3, "…and every char survived whole");

        let over = snow.repeat(MAX_REASON_CHARS + 40);
        let out = sanitize_reason(Some(&over)).unwrap();
        assert_eq!(out.chars().count(), MAX_REASON_CHARS);
        assert_eq!(out.len(), MAX_REASON_CHARS * 3);
        assert!(out.chars().all(|c| c == '☃'), "no replacement char / partial sequence: {out:?}");
    }

    #[test]
    fn sanitize_reason_empty_result_is_none_not_some_empty() {
        // An empty or whitespace-only rationale is NO rationale — never `Some("")`, which would log
        // an empty `reason` field that reads like a supplied-but-blank explanation.
        for raw in ["", "   ", "\t\t", " \n ", "\u{0}"] {
            assert_eq!(sanitize_reason(Some(raw)), None, "{raw:?} must sanitize to None");
        }
        // Surrounding whitespace is trimmed off a real rationale.
        assert_eq!(sanitize_reason(Some("  keep me  ")).as_deref(), Some("keep me"));
    }
}
