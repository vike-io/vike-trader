//! **THE AGENT TRANSCRIPT** — an append-only record of what the AGENT ATTEMPTED through
//! `vike-mcp`: one line per `tools/call`, carrying the tool, whether it is a write, the
//! arguments with every secret-shaped value redacted, the verdict, and — for a gated write — the
//! preview token's IDENTITY.
//!
//! # The gap it closes
//!
//! `vike_tradehub::audit` writes one line per ACCEPTED control command, pinned above the file level
//! so an `Environment=` line cannot take it off disk. That is the NODE's record, and it is the
//! record of what SUCCEEDED. Nothing anywhere recorded what the agent TRIED: the tools it called,
//! the arguments it called them with, and — the half an operator actually wants after a bad night —
//! what was REFUSED and why. A refusal reaches the node's audit trail never, by construction: it
//! was refused before a byte left this process.
//!
//! # Why this is a SIBLING of `vike_change_journal` rather than a fifth record kind in it
//!
//! That module's own "A future sibling" section states the rule this file follows: a per-EVENT
//! stream does not belong in a per-CHANGE ledger, and the cure is a separate subdirectory with a
//! separate writer of the same SHAPE — "no shared file and therefore nothing to migrate". Three
//! concrete reasons it applies here rather than being a matter of taste:
//!
//!   * **Rate class.** That ledger records settings, credential and arming changes — tens of records
//!     a day. An agent session makes a tool call every few seconds. Mixing them buries the ledger,
//!     which is the exact argument that module makes for connectivity events.
//!   * **Size.** `vike_change_journal::MAX_RECORD_BYTES` is one page and every free-text cell
//!     is capped far below it. A `run_backtest` call carries a whole profile TOML AND a whole Rhai
//!     script as ARGUMENTS; recording those at that cap would refuse the record outright. This
//!     writer caps and truncates instead (see [`MAX_RECORD_BYTES`] and [`redact`]).
//!   * **What a torn record costs.** The change journal REFUSES an oversized record, because a
//!     truncated ledger line cannot be told from a forged one. Here the opposite holds: losing the
//!     fact that a write was ATTEMPTED is the worst outcome this file has, so an oversized record
//!     DEGRADES — the arguments are dropped and replaced by a marker naming what happened — and the
//!     row survives. [`McpTrace::line_for`] is that fallback, and
//!     `an_oversized_record_keeps_the_call_and_drops_the_arguments` pins it.
//!
//! What it does NOT re-decide is the storage medium:
//! `docs/decisions/0054-settings-move-into-one-database.md` now carries the verdict that JSONL beats
//! an embedded database for this workspace's ledgers (0028 settled it first and reads `superseded`).
//! ⚠ The deciding property named here until 2026-09-13 — "an embedded store's connection-lifetime
//! write lock turns a second writer into a failure rather than a wait" — was measured FALSE for
//! SQLite, which locks for a write TRANSACTION and serves WAL readers alongside a writer. What
//! survives and does apply here is cheaper: multi-process APPEND with no schema, no migration and no
//! query to run — two agent sessions on one project
//! are the ordinary case. So the write is the same one: one buffer, one [`std::io::Write::write`]
//! on an append-opened descriptor, `sync_data`, all of it under an exclusive advisory lock on
//! [`TRACE_LOCK_FILE`]. The measurement behind that lock (a host bind mount silently losing most of
//! 100 concurrent appends) is in `vike_change_journal`'s module doc and is not re-derived
//! here.
//!
//! # ⚠ Redaction: one table, applied in TWO positions
//!
//! `vike_venues::secret_names`' `SECRET_RULES` is the workspace's ONE authority on whether a NAME holds a credential
//! (its shape, or the venue tables' `secret` flag for a name with no shape), and this module spells no
//! second table of its own, so a field added there is redacted here with no edit (the test
//! `a_planted_secret_under_every_venue_credential_name_stays_out_of_the_file` plants one under
//! each). It asks the STRICT entry point, `vike_venues::secret_names::matches_secret_rule`, never the looser
//! `vike_config::is_secret_key` ([`names_a_credential`]): this record is on by default and nobody can re-run it,
//! so a knob that entry point excuses by name (`allow_withdraw_keys`) costs its value here, the direction
//! `vike_config::redact` calls free. It is applied to:
//!
//!   1. every object KEY in the arguments — a `secret`/`_api_key`/`_token`-shaped key never has its
//!      value recorded. That is also why `preview_token`'s value is redacted IN THE ARGUMENTS: the
//!      token identity the record carries is the one this SERVER minted or the call presented, in
//!      the record's own `token` field, never a string an agent handed us under that name;
//!   2. every SHOUTING_CASE identifier appearing inside a string VALUE — so
//!      `reason: "rotating BINANCE_LIVE_API_SECRET=…"` redacts the whole value, and says which name did
//!      it ([`redacted_for`]). The shouting-case precondition is deliberate: the rule matches the
//!      bare word `TOKEN`, and without it an ordinary English `reason` mentioning a token would be erased.
//!      Any other spelling (`PASSWORD=…`, a profile's `api_key = "…"`) counts only when it is ASSIGNED
//!      ([`names_a_secret`]), and in a `reason` not on the words prose ends on before a colon
//!      ([`counts_in_prose`]);
//!
//!   3. the `value` beside a `key` that names a credential ([`key_names_a_secret`]), because
//!      `set_setting`'s two arguments are one row and the node's fence refuses it only after this
//!      record is written;
//!   4. a `detail` that assigns such a name ([`recorded_detail`]): a refusal can quote the text it
//!      refuses, a daemon's TOML error its line. A name a refusal merely MENTIONS stays, because
//!      "VIKE_GATEWAYHUB_CONTROL_KEY is not in the hub-key store" is the reason it exists to record.
//!
//! ⚠ **The residual, stated rather than implied: a secret with no NAME anywhere near it is not
//! detectable.** A bare high-entropy string an agent chose to send is recorded (capped). What this
//! module guarantees is that no value the workspace's own naming conventions identify as a
//! credential reaches the file — and, structurally, that nothing here ever READS the credential
//! store or the environment: the arguments are the only input.
//!
//! # Retention
//!
//! ON by default since decision 0306 (`--no-trace` turns it off), so the project's own directory is
//! bounded as the logs are: DAILY UTC files, pruned at startup and again when an append opens a new day
//! ([`McpTrace::keep_bounded`]) to the newest [`DEFAULT_MAX_TRACE_DAYS`] and at most
//! [`DEFAULT_MAX_TRACE_BYTES`] in all, the logs'
//! own defaults (`vike_log::DEFAULT_MAX_LOG_DAYS`, `vike_log::DEFAULT_MAX_TOTAL_BYTES`), held equal by
//! `the_retention_is_the_logs`. A count rather than an age, for the same reason
//! `vike_change_journal::ChangeJournal::prune` uses one: the file NAME sorts in calendar order, so the
//! bound needs no clock. A monthly file the opt-in writer left behind (`mcp-YYYY-MM.jsonl`) sorts before
//! its month's days and goes first. ⚠ A `--trace-dir` is NEVER pruned: the caller owns that directory
//! (`vike-agent-run` keeps its per-call records there on purpose).
//!
//! ⚠ **Today's file is never pruned**, so one day of a hammering session is bounded by nothing but
//! [`MAX_RECORD_BYTES`] per call. `docs/decisions/0039-the-agent-transcript-is-opt-in-and-argument-redacted.md`
//! carries the whole disposition.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use vike_change_journal::ChangeProcess;

/// Every transcript file name starts with this: `mcp-2026-09-06.jsonl`.
pub(crate) const TRACE_FILE_PREFIX: &str = "mcp-";
/// …and ends with this. JSON Lines: one record per line, `jq`-able, appendable.
pub(crate) const TRACE_FILE_SUFFIX: &str = ".jsonl";
/// The sentinel every appender locks before it writes. Its BYTES are meaningless; its LIFETIME is
/// the lock, and the kernel releases it if the holder dies — the `journal_lock`/`live_lock` idiom,
/// verbatim. Its name carries no [`TRACE_FILE_PREFIX`], so [`McpTrace::prune`] can never delete the
/// file every writer is coordinating on.
pub(crate) const TRACE_LOCK_FILE: &str = "mcp.lock";
/// How many daily transcript files [`McpTrace::prune`] keeps: the logs' three days.
///
/// The opt-in writer kept two years of monthly files; a record on every box by default keeps what the
/// logs keep, because support reads the two side by side ("what did the agent do last night") and a
/// longer transcript than log would describe calls nothing else on the box can explain.
pub(crate) const DEFAULT_MAX_TRACE_DAYS: usize = 3;
/// The cap on all transcript files together, the logs' total cap: the oldest goes first.
pub(crate) const DEFAULT_MAX_TRACE_BYTES: u64 = 3 << 30;
/// The hard ceiling on ONE serialized record, newline included.
///
/// Larger than the change journal's single page because the arguments here are agent-authored text
/// (a profile TOML, a Rhai script), and a cap that refused those would refuse exactly the calls a
/// reader wants. Over-cap DEGRADES rather than refusing — see [`McpTrace::line_for`].
pub(crate) const MAX_RECORD_BYTES: usize = 8192;
/// The cap on ONE recorded string, in BYTES. Bytes rather than chars: one char is up to four bytes
/// and up to six more after JSON escaping, so a char cap bounds nothing about the line.
pub(crate) const MAX_STRING_BYTES: usize = 512;
/// How many keys of one argument object are recorded; the rest are COUNTED, never dropped silently.
pub(crate) const MAX_OBJECT_KEYS: usize = 32;
/// How many elements of one argument array are recorded; the rest are counted.
pub(crate) const MAX_ARRAY_ITEMS: usize = 16;
/// How deep [`redact`] walks before it elides. An MCP client can send arbitrarily nested JSON, and
/// a recursive walk over client-shaped input needs a floor that is not the stack.
pub(crate) const MAX_DEPTH: usize = 6;
/// What a redacted value is replaced by.
pub(crate) const REDACTED: &str = "<redacted>";
/// The key an elision is reported under, so a reader never has to wonder whether a short record
/// means "the agent sent little" or "we recorded little".
pub(crate) const ELIDED: &str = "<elided>";
/// The `kind` discriminator every record carries, so a reader who one day finds this file beside
/// another JSONL stream can tell them apart on a prefix match.
pub(crate) const RECORD_KIND: &str = "mcp_tool_call";

/// Orders two records written in the same millisecond by one process. A TIEBREAKER, not a ledger
/// index: it starts at zero in every process, so a gap means "a record was refused or the process
/// restarted", never "a line was deleted". Same contract as `vike_change_journal`'s own
/// sequence.
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// What happened to the call.
///
/// [`Verdict::Refused`] is a first-class outcome rather than a flavour of error, and it is the whole
/// reason this file exists: "the agent tried to send an order and was refused" is exactly as much of
/// an audit fact as one that went through, and it is the fact NO other record in this workspace
/// holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The tool ran and answered.
    Ok,
    /// A write tool returned its mandatory PREVIEW — nothing was sent. Distinct from [`Verdict::Ok`]
    /// because "the agent called submit_order" and "an order left this process" are different facts,
    /// and a transcript that spelled them the same would be unreadable exactly when it matters.
    Preview,
    /// A GATE said no — the profile, or the preview-token binding. Nothing was attempted.
    Refused,
    /// The tool was admitted and failed: a bad argument, an unreachable node, a panic.
    Error,
}

impl Verdict {
    /// The wire word. A `jq` filter's vocabulary, so it is spelled once, here.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Verdict::Ok => "ok",
            Verdict::Preview => "preview",
            Verdict::Refused => "refused",
            Verdict::Error => "error",
        }
    }
}

/// The token identity was MINTED by this call's preview.
pub(crate) const TOKEN_MINTED: &str = "minted";
/// The token identity was PRESENTED by this call (a confirming write).
///
/// ⚠ Deliberately not "spent". Whether the store actually held it is the VERDICT's business beside
/// this field — a `refused` whose detail says "unknown or already used" is a token that was
/// presented and consumed nothing. Recording "spent" would claim something this record cannot see.
pub(crate) const TOKEN_PRESENTED: &str = "presented";

/// One `tools/call`, as the transcript sees it. Everything here is already known to the caller;
/// nothing in this module reads the environment, the clock or the credential store.
pub(crate) struct Call<'a> {
    /// The tool name as the client spelled it, which is client text like the arguments.
    pub(crate) tool: &'a str,
    /// Whether it goes through the mandatory-preview write gate (`crate::is_write_tool`).
    pub(crate) write: bool,
    /// The scoping profile this server is running under — so a refusal in the file can be read
    /// without knowing how the process was launched.
    pub(crate) profile: &'a str,
    /// The arguments AS SENT. Redacted and capped on the way in; never stored raw.
    pub(crate) args: &'a Value,
    /// Ok / preview / refused / error.
    pub(crate) verdict: Verdict,
    /// The refusal's reason, the error's message, or what a write's answer says when it did not come
    /// back accepted (`Server::trace_call`). `None` for a clean call.
    pub(crate) detail: Option<String>,
    /// The preview token's IDENTITY — `pv-3`, a per-session counter. ⚠ Not a secret and not treated
    /// as one: `crate::PendingPreviews`' own doc argues why a token encodes a SEQUENCE rather
    /// than an authorization (this is a stdio server; the only party that can send it a request
    /// already holds both ends of the pipe). It is single-use, expiring and command-bound, so the
    /// identity is the whole of it and there are no bytes to withhold. A token the agent PRESENTED
    /// is its text until proven otherwise, so it arrives through [`presented_token`].
    pub(crate) token: Option<String>,
    /// [`TOKEN_MINTED`] or [`TOKEN_PRESENTED`].
    pub(crate) token_role: Option<&'static str>,
}

/// Why an append did not happen. Returned rather than logged: the caller owns the `eprintln!`,
/// because `vike-mcp`'s STDOUT is a protocol and only the caller knows that.
#[derive(Debug)]
pub(crate) enum TraceError {
    /// The directory could not be created, or the file could not be opened, written or synced.
    Io(std::io::Error),
    /// The record did not fit even after its arguments were dropped. Unreachable through
    /// [`McpTrace::append`] (the degraded record is bounded by construction) and reported rather
    /// than unwrapped anyway.
    TooLarge {
        /// The serialized size, newline included.
        bytes: usize,
    },
    /// The single `write` did not deliver the whole buffer. Reported, never retried: a retry is a
    /// second chance to interleave with a concurrent appender.
    ShortWrite {
        /// Bytes the kernel accepted.
        wrote: usize,
        /// Bytes the record needed.
        expected: usize,
    },
    /// The record could not be serialized.
    Serialize(String),
    /// The append lock could not be TAKEN — not contention (a contended acquire WAITS), but a
    /// sentinel that could not be created or a platform that refused to lock at all.
    Lock(std::io::Error),
}

impl std::fmt::Display for TraceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TraceError::Io(e) => write!(f, "agent transcript I/O: {e}"),
            TraceError::TooLarge { bytes } => write!(
                f,
                "agent transcript record is {bytes} bytes, over the {MAX_RECORD_BYTES}-byte cap"
            ),
            TraceError::ShortWrite { wrote, expected } => {
                write!(f, "agent transcript short write: {wrote} of {expected} bytes")
            }
            TraceError::Serialize(e) => write!(f, "agent transcript serialize: {e}"),
            TraceError::Lock(e) => {
                write!(
                    f,
                    "agent transcript append lock ({TRACE_LOCK_FILE}) could not be taken: {e}"
                )
            }
        }
    }
}

impl std::error::Error for TraceError {}

/// The append-only agent transcript for one project.
///
/// Cheap to construct and cheap to hold: a directory and a process identity. It opens no file until
/// something is appended and holds no descriptor between appends, which is what lets two agent
/// sessions write the same day with nothing to coordinate.
#[derive(Debug, Clone)]
pub(crate) struct McpTrace {
    dir: PathBuf,
    process: ChangeProcess,
    /// Whether [`McpTrace::keep_bounded`] prunes: the project's own directory only. A `--trace-dir`
    /// belongs to its caller (`vike-agent-run` keeps its per-call records there on purpose).
    bounded: bool,
}

impl McpTrace {
    /// A transcript writing into `dir` directly — the form `--trace-dir` produces. Never pruned.
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir, process: ChangeProcess::current(env!("CARGO_PKG_VERSION")), bounded: false }
    }

    /// A transcript at `<state_dir>/agent` (`vike_paths::state_path::TRACE_SUBDIR`), over the state
    /// directory the composition root ALREADY resolved. Taking the resolved directory rather than walking
    /// for one is the rule `vike_paths::state_path::user_data_dir_beside` exists to enforce: a second walk
    /// is `$VIKE_SETTINGS_DIR`-blind and would answer with a different project than the settings came
    /// from.
    pub(crate) fn in_state_dir(state_dir: &Path) -> Self {
        Self { bounded: true, ..Self::new(state_dir.join(vike_paths::state_path::TRACE_SUBDIR)) }
    }

    /// The retention, at startup and when an append opens a new day: the project's directory is pruned to
    /// [`DEFAULT_MAX_TRACE_DAYS`] and [`DEFAULT_MAX_TRACE_BYTES`]; a `--trace-dir` is left alone.
    pub(crate) fn keep_bounded(&self) {
        if self.bounded {
            self.prune(DEFAULT_MAX_TRACE_DAYS, DEFAULT_MAX_TRACE_BYTES);
        }
    }

    /// The file `ts_ms` belongs in: `<dir>/mcp-YYYY-MM-DD.jsonl`.
    pub(crate) fn file_for(&self, ts_ms: i64) -> PathBuf {
        self.dir.join(day_file_name(ts_ms))
    }

    /// Stamp `call` with `ts_ms` and the next [`SEQUENCE`] value, producing the record that would be
    /// written. Consumes a sequence number, exactly as an append does.
    ///
    /// Nulls are written rather than omitted (`"detail":null`, `"token":null`): a `jq` filter over a
    /// year of records should not have to branch on a field's PRESENCE as well as on its value.
    pub(crate) fn record(&self, ts_ms: i64, call: &Call<'_>) -> Value {
        json!({
            "ts_ms": ts_ms,
            "seq": SEQUENCE.fetch_add(1, Ordering::Relaxed),
            "kind": RECORD_KIND,
            "tool": redact_string(call.tool),
            "write": call.write,
            "profile": call.profile,
            "verdict": call.verdict.as_str(),
            "detail": call.detail.as_deref().map(recorded_detail),
            "token": call.token,
            "token_role": call.token_role,
            "args": redact(call.args),
            "proc": serde_json::to_value(&self.process).unwrap_or(Value::Null),
        })
    }

    /// The exact line an append would write, newline included — and the DEGRADE step.
    ///
    /// ⚠ An over-cap record drops its ARGUMENTS and keeps the call. That is the deliberate inversion
    /// of `vike_change_journal`'s refusal, argued in the module doc: for a ledger of changes
    /// a truncated line is worse than a missing one, while for a record of ATTEMPTS the missing line
    /// IS the failure — an operator asking "did the agent try to send this" must never be answered
    /// by an absence that only means "the arguments were long".
    pub(crate) fn line_for(&self, ts_ms: i64, call: &Call<'_>) -> Result<String, TraceError> {
        let mut record = self.record(ts_ms, call);
        let line = line_of(&record)?;
        if line.len() <= MAX_RECORD_BYTES {
            return Ok(line);
        }
        record["args"] = json!({
            ELIDED: format!("arguments dropped: the record was {} bytes, over the cap", line.len())
        });
        let line = line_of(&record)?;
        if line.len() > MAX_RECORD_BYTES {
            return Err(TraceError::TooLarge { bytes: line.len() });
        }
        Ok(line)
    }

    /// Append ONE call, durably, and return the file it landed in.
    ///
    /// ⚠ The lock spans the open, the write and the sync, and nothing else — no caller code runs
    /// inside it, which is what makes a blocking acquire safe to wait on. `write` rather than
    /// `write_all`: the latter LOOPS on a short write, and a second write is a second chance to
    /// interleave.
    pub(crate) fn append(&self, ts_ms: i64, call: &Call<'_>) -> Result<PathBuf, TraceError> {
        let line = self.line_for(ts_ms, call)?;
        std::fs::create_dir_all(&self.dir).map_err(TraceError::Io)?;
        let path = self.file_for(ts_ms);
        let new_day = !path.exists();
        {
            let _lock = AppendLock::acquire(&self.dir)?;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(TraceError::Io)?;
            let wrote = file.write(line.as_bytes()).map_err(TraceError::Io)?;
            if wrote != line.len() {
                return Err(TraceError::ShortWrite { wrote, expected: line.len() });
            }
            file.sync_data().map_err(TraceError::Io)?;
        }
        // A session outlives midnight (a desktop's MCP server runs for days), so a new day prunes as a start does.
        if new_day {
            self.keep_bounded();
        }
        Ok(path)
    }

    /// Prune to the newest `max_days` daily files and `max_total_bytes` in all, oldest first; the
    /// newest file is never removed, and a file that cannot be removed counts as not freed (the logs'
    /// rule, `crates/vike-log/src/rolling_file.rs`'s `RollingFile`).
    ///
    /// ⚠ Ordered by NAME, not by mtime — a `mcp-YYYY-MM-DD.jsonl` name sorts in calendar order, while
    /// an mtime says only when a file was last touched. Anything in the directory that is not a
    /// well-formed transcript file ([`file_stamp`]) is left ALONE, so a reader's own export cannot be
    /// deleted by housekeeping and cannot make the bound bite early. An absent or unreadable directory
    /// is not an error: a session that recorded nothing has no directory, and a startup must never fail
    /// over housekeeping.
    pub(crate) fn prune(&self, max_days: usize, max_total_bytes: u64) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return };
        let mut found: Vec<(String, PathBuf, u64)> = entries
            .flatten()
            .filter_map(|e| {
                let stamp = file_stamp(e.file_name().to_str()?)?.to_string();
                let meta = e.metadata().ok().filter(std::fs::Metadata::is_file)?;
                Some((stamp, e.path(), meta.len()))
            })
            .collect();
        found.sort();
        let mut total: u64 = found.iter().map(|(.., len)| len).sum();
        let mut over_count = found.len().saturating_sub(max_days);
        let all_but_the_newest = &found[..found.len().saturating_sub(1)];
        for (_, path, len) in all_but_the_newest {
            if over_count == 0 && total <= max_total_bytes {
                break;
            }
            over_count = over_count.saturating_sub(1);
            if std::fs::remove_file(path).is_ok() {
                total -= len;
            }
        }
    }
}

/// The held append lock: one exclusive advisory lock on `<dir>/`[`TRACE_LOCK_FILE`], released when
/// this value drops.
///
/// Private on purpose — it is not a capability a caller can hold across several appends, which is
/// the whole argument for a BLOCKING acquire.
#[derive(Debug)]
struct AppendLock(std::fs::File);

impl AppendLock {
    /// Take the exclusive lock on `dir`, creating the sentinel if absent. `dir` must already exist
    /// (the caller's `create_dir_all` runs first). BLOCKS while another writer holds it.
    fn acquire(dir: &Path) -> Result<Self, TraceError> {
        let path = dir.join(TRACE_LOCK_FILE);
        // `read(true).write(true)`, NOT `append(true)`: Windows refuses to lock an append-opened
        // handle. `truncate(false)`: the bytes are meaningless, and a file another process is
        // holding must never be rewritten. (The `journal_lock`/`live_lock` idiom, verbatim.)
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(TraceError::Lock)?;
        file.lock().map_err(TraceError::Lock)?;
        Ok(AppendLock(file))
    }
}

impl Drop for AppendLock {
    fn drop(&mut self) {
        // Closing the descriptor releases the lock on its own; unlocking first makes the release
        // explicit and ordered. The FILE stays on disk — see [`TRACE_LOCK_FILE`].
        let _ = self.0.unlock();
    }
}

/// Serialize ONE record to its wire line, the trailing `\n` included.
fn line_of(record: &Value) -> Result<String, TraceError> {
    let mut line =
        serde_json::to_string(record).map_err(|e| TraceError::Serialize(e.to_string()))?;
    line.push('\n');
    Ok(line)
}

/// `mcp-YYYY-MM-DD.jsonl` for an epoch-ms instant, UTC.
///
/// Built on `vike_model::time::utc_parts` — the one millisecond-to-calendar split, over the
/// workspace's one calendar (`vike_utility::calendar`). Its day floor is a `div_euclid`, so a pre-1970
/// instant lands in its own day rather than the next one.
fn day_file_name(ts_ms: i64) -> String {
    let (y, m, d, ..) = vike_model::time::utc_parts(ts_ms);
    format!("{TRACE_FILE_PREFIX}{y:04}-{m:02}-{d:02}{TRACE_FILE_SUFFIX}")
}

/// The date stamp of a well-formed transcript file: `YYYY-MM-DD` of `mcp-YYYY-MM-DD.jsonl`, or `YYYY-MM` of a monthly
/// file the opt-in writer left (`mcp-YYYY-MM.jsonl`), which sorts before every day of its month.
///
/// Strict on purpose: [`McpTrace::prune`] DELETES what this accepts, so anything it is unsure about
/// (a hand-made `mcp-old.jsonl`, an editor's `.bak`, the lock sentinel) falls outside and is left
/// alone.
fn file_stamp(name: &str) -> Option<&str> {
    let stamp = name.strip_prefix(TRACE_FILE_PREFIX)?.strip_suffix(TRACE_FILE_SUFFIX)?;
    let shape =
        stamp.bytes().map(|b| if b.is_ascii_digit() { b'9' } else { b }).collect::<Vec<u8>>();
    matches!(shape.as_slice(), b"9999-99" | b"9999-99-99").then_some(stamp)
}

/// What a record keeps of a token an AGENT presented: the token itself when it has the shape of one
/// (`pv-` and a short tail, `crate::preview`'s `PendingPreviews::issue` mints a counter; a mistyped one
/// is still an identity worth reading), and otherwise a marker with its length.
///
/// ⚠ Anything else is agent text under a credential-shaped name, which `args` redacts. Copied into
/// [`Call::token`] it would walk around that, and past [`MAX_RECORD_BYTES`] it would lose the record:
/// [`McpTrace::line_for`]'s degrade drops only the arguments.
pub(crate) fn presented_token(raw: &str) -> String {
    let shaped = raw.strip_prefix("pv-").is_some_and(|tail| {
        !tail.is_empty() && tail.len() <= 20 && tail.bytes().all(|b| b.is_ascii_alphanumeric())
    });
    if shaped {
        raw.to_string()
    } else {
        format!("{ELIDED} not a token this server mints, {} bytes", raw.len())
    }
}

/// Redact and cap one argument payload. PURE — the whole of this module's exposure to
/// agent-authored text goes through here.
pub(crate) fn redact(value: &Value) -> Value {
    redact_at(value, 0)
}

fn redact_at(value: &Value, depth: usize) -> Value {
    match value {
        Value::String(s) => Value::String(redact_string(s)),
        Value::Array(items) => {
            if depth >= MAX_DEPTH {
                return json!(format!("{ELIDED} nested deeper than {MAX_DEPTH}"));
            }
            let mut out: Vec<Value> =
                items.iter().take(MAX_ARRAY_ITEMS).map(|v| redact_at(v, depth + 1)).collect();
            if items.len() > MAX_ARRAY_ITEMS {
                out.push(json!(format!("{ELIDED} {} more items", items.len() - MAX_ARRAY_ITEMS)));
            }
            Value::Array(out)
        }
        Value::Object(map) => {
            if depth >= MAX_DEPTH {
                return json!(format!("{ELIDED} nested deeper than {MAX_DEPTH}"));
            }
            let mut out = serde_json::Map::new();
            let secret_value = map.get("key").is_some_and(key_names_a_secret);
            for (key, v) in map.iter().take(MAX_OBJECT_KEYS) {
                // ⚠ THE KEY RULE. `vike_venues::secret_names`' table is the workspace's one authority on a
                // NAME that holds a credential — a venue or a knob added there is redacted here by
                // construction, and `preview_token` is caught by the same `_TOKEN` shape that catches
                // a hub key.
                if names_a_credential(key) || (key == "value" && secret_value) {
                    out.insert(key.clone(), json!(REDACTED));
                } else if key == "reason"
                    && let Value::String(reason) = v
                {
                    out.insert(key.clone(), json!(recorded_reason(reason)));
                } else {
                    out.insert(key.clone(), redact_at(v, depth + 1));
                }
            }
            if map.len() > MAX_OBJECT_KEYS {
                out.insert(
                    ELIDED.to_string(),
                    json!(format!("{} more keys", map.len() - MAX_OBJECT_KEYS)),
                );
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// One string value: redacted whole if it NAMES a credential, saying which name, capped otherwise.
fn redact_string(s: &str) -> String {
    names_a_secret(s).map_or_else(|| cap_string(s), redacted_for)
}

/// One `reason`, the agent's rationale for a write, in prose: what decision 0039 keeps the record for, so a word
/// that merely precedes a colon stays ([`counts_in_prose`]). Redacted whole, saying which name, otherwise as a string.
fn recorded_reason(s: &str) -> String {
    secret_word(s, counts_in_prose).map_or_else(|| cap_string(s), redacted_for)
}

/// What stands in for a value: the marker and the NAME that triggered it, so a reader can tell a credential from a
/// false alarm. Never the value, and not a word that could be one: only a plain one-case name is repeated.
fn redacted_for(word: &str) -> String {
    let lower = word.chars().all(|c| c == '_' || c.is_ascii_lowercase());
    let upper = word.chars().all(|c| c == '_' || c.is_ascii_uppercase());
    if word.len() <= 64 && (lower || upper) {
        format!("{REDACTED}: the text names `{word}`")
    } else {
        format!("{REDACTED}: the text names a credential")
    }
}

/// One `detail`: redacted whole if it ASSIGNS a credential name, capped otherwise.
fn recorded_detail(s: &str) -> String {
    if secret_word(s, |_, assigned| assigned.is_some()).is_some() {
        format!("{REDACTED}: the message assigned a credential name")
    } else {
        cap_string(s)
    }
}

/// Does a `key` argument make the `value` beside it a credential? Every dotted segment is asked, and
/// a `key` that is no text names nothing this can judge, so its `value` stays out too.
fn key_names_a_secret(key: &Value) -> bool {
    key.as_str().is_none_or(|key| key.split('.').any(|part| names_a_credential(part.trim())))
}

/// The one name rule of this module: the STRICT `vike_venues::secret_names::matches_secret_rule`, over a dotted
/// name's leaf, so nothing `vike_config::redact::NOT_SECRET` excuses for `config show` is excused here (the
/// module doc's "Redaction").
fn names_a_credential(name: &str) -> bool {
    vike_venues::secret_names::matches_secret_rule(name.rsplit('.').next().unwrap_or(name))
}

/// The SHOUTING_CASE identifier in this string that holds a credential ([`names_a_credential`]),
/// if any.
///
/// ⚠ The shouting-case precondition is the whole difference between a rule and a nuisance.
/// The rule matches the bare word `TOKEN` (correctly — a setting spelled exactly
/// that must be redacted), so applied to prose it would erase every `reason` that mentions a token.
/// A credential leaking into an argument does not look like prose: it looks like
/// `BINANCE_LIVE_API_SECRET=…`, which is what this catches. Any other spelling (`PASSWORD`, `SECRET`,
/// `FUNDER` — bare field words of the venue tables — and every lower-case one, which is how a profile's
/// TOML and a Rhai script spell it) is a name only when it is ASSIGNED: followed by `=` or `:`, an
/// optional quote or space between (`PASSWORD=hunter2`, `"SECRET": "…"`, `api_key = "…"`), so a word in
/// a sentence still survives. A knob that merely reads as one costs that argument's text in the record, the
/// direction `vike_config::redact` calls free, and says so ([`redacted_for`]); the seed knobs alone are excused
/// ([`is_a_seed_knob_set_to_a_number`]).
fn names_a_secret(s: &str) -> Option<&str> {
    secret_word(s, counts_in_text)
}

/// [`names_a_secret`]'s rule, for agent-written text in general: an assigned name in any case, a shouting one
/// with an underscore anywhere.
fn counts_in_text(token: &str, assigned: Option<char>) -> bool {
    assigned.is_some() || (is_shouting(token) && token.contains('_'))
}

/// [`recorded_reason`]'s rule: a shouting name as in [`counts_in_text`] and assigned or not, and any name assigned with
/// `=`, which prose does not write. `:` is prose's own mark, so the words a sentence ends on before one
/// (`asked by the user: close BTC`, `token: SOL`) are not read as assignments of a credential; any other
/// name before one is, because `password: hunter2` is still a password.
fn counts_in_prose(token: &str, assigned: Option<char>) -> bool {
    const PROSE_BEFORE_A_COLON: [&str; 3] = ["user", "token", "key"];
    (is_shouting(token) && (token.contains('_') || assigned.is_some()))
        || assigned == Some('=')
        || (assigned == Some(':')
            && !PROSE_BEFORE_A_COLON.iter().any(|word| word.eq_ignore_ascii_case(token)))
}

fn is_shouting(token: &str) -> bool {
    token.chars().any(|c| c.is_ascii_uppercase())
        && token.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// A profile's seed knobs read as credentials by shape and are not: excused by their exact name and only when what
/// is assigned is a number, so a seed PHRASE under the same word still goes.
fn is_a_seed_knob_set_to_a_number(token: &str, value: &str) -> bool {
    const SEED_KNOBS: [&str; 3] = ["seed", "seed_bar_interval_ms", "queue_seed_depth"];
    let value = value.trim_start().split([' ', '\t', '\r', '\n', ',', ';', '#', '}']).next();
    SEED_KNOBS.contains(&token) && value.is_some_and(|value| value.parse::<f64>().is_ok())
}

/// The first word in `s` that `counts`, given the word and what assigns it (`=` or `:`, an optional quote or space
/// before it), and that [`names_a_credential`] answers for.
fn secret_word(s: &str, counts: impl Fn(&str, Option<char>) -> bool) -> Option<&str> {
    let is_word_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut rest = s;
    while let Some(start) = rest.find(is_word_char) {
        let tail = &rest[start..];
        let len = tail.find(|c: char| !is_word_char(c)).unwrap_or(tail.len());
        let (token, after) = tail.split_at(len);
        let quoted = after.trim_start_matches(['"', '\'', ' ']);
        let assigned = quoted.chars().next().filter(|c| matches!(c, '=' | ':'));
        let excused = assigned.is_some() && is_a_seed_knob_set_to_a_number(token, &quoted[1..]);
        if !excused && counts(token, assigned) && names_a_credential(token) {
            return Some(token);
        }
        rest = after;
    }
    None
}

/// Truncate to [`MAX_STRING_BYTES`] on a char boundary, saying how much was dropped.
///
/// The count is stated rather than a bare ellipsis: a reader deciding whether a recorded Rhai script
/// is the WHOLE script needs to know, and "the record shows what it shows" is the claim this file
/// has to be able to make.
fn cap_string(s: &str) -> String {
    if s.len() <= MAX_STRING_BYTES {
        return s.to_string();
    }
    let end = s.floor_char_boundary(MAX_STRING_BYTES);
    format!("{}…(+{} bytes)", &s[..end], s.len() - end)
}

#[path = "trace_tests.rs"]
#[cfg(test)]
mod trace_tests;
