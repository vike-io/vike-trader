//! `vike-trader data realtime record` — **what this BOX persists, written as rows.**
//!
//! `watch` streams to THIS terminal and persists nothing. This group edits the SUBSCRIPTION SET a
//! recording datahub mounts: one row per `venue` + (`family` | `symbols`), stored in
//! `<project>/settings/db/vike.db` and rendered back into the TOML document the mount already knew
//! how to read (`vike_secrets::profile_store::render_recorder_toml`).
//!
//! # The rulings this group is shaped by
//!
//! `docs/superpowers/specs/2026-09-22-data-realtime-record-design.md` carries the measurement
//! behind each; the ones that show up as CODE here:
//!
//! 1. **A subscription chooses its streams with `--stream`, never `--lane`** (decision 0334, which replaced
//!    the 2026-09-22 ruling "there is no per-stream grain, `--stream` is reserved"). `add VENUE:SYMBOL
//!    --stream quotes,depth` stores the row's `streams` column; absent is every stream the venue serves, which is
//!    what every row meant before the column. A stream the venue does not serve (`vike_venues::venue_caps`, through
//!    `vike_datahub_client::recording::served_streams`, the table the datahub's profile check asks too) is refused
//!    by name before anything is written. Changing a row's streams is `rm` then `add`. ⚠ `--lane` stays refused:
//!    it already means something else one module up, `crate::cmd::data::realtime`'s `--lane` names what a viewer
//!    may watch, not what this row records.
//! 2. **A row is live at the daemon's NEXT RESTART**, never within a tick — [`RESTART_NOTE`], said
//!    on every write. `add` and `rm` behave IDENTICALLY here: the asymmetry the code offers for
//!    free (`vike_recorder::runtime`'s `RecorderRuntime` has `add_feed` and no removal) is
//!    REFUSED, because an operator would otherwise see `record ls` come back empty while the tape
//!    kept growing.
//! 3. **`--addr` is accepted and REFUSED by name** — [`remote_refusal`]. The remote half needs wire
//!    verbs `vike_datahub_client::proto::Request` has no arm of, and
//!    `docs/decisions/0081-a-recorded-subscription-is-a-write-verb.md` classifies them Write.
//! 4. **The DEFAULT profile is the `active` row of kind Recorder** — [`resolve_target`], through
//!    `vike_secrets::profile_store::ProfileSet::resolve_active`, which is the ONE resolution the
//!    daemon's own read shares. Zero recorder profiles is an ERROR naming
//!    `vike-trader config profile create recorder`, never a silent create.
//! 5. **`rm` takes a SPEC and refuses an ambiguous match by printing the candidates with their
//!    `ord`** — [`remove_one`]. The schema's unique index is PARTIAL
//!    (`subscription_one_family_per_venue … WHERE family IS NOT NULL`), so two symbols-based rows
//!    on one venue are legal and a SPEC is not an identity.
//! 6. **On a box whose daemon reads a FILE, `record add` writes the row and WARNS** —
//!    [`FILE_DAEMON_NOTE`]. Nothing in this CLI reads the daemon's unit, so the warning is
//!    unconditional prose rather than a detected fact, and it is said on `rm` too: the sentence is
//!    symmetric even though the ruling names `add`.
//! 7. **An unrecordable venue is refused BY NAME when the box can say so** — [`probe_venue`]. See
//!    below; it is `docs/decisions/0013-degrade-vs-refuse.md` rather than a new policy.
//!
//! # ⚠ THE WRITE PATH GOES THROUGH ROWS, NEVER THROUGH THE RENDERED TOML
//!
//! `vike_secrets::profile_store::render_recorder_toml` **never emits the per-subscription `note`
//! column** — `ProfileRecorderRow`'s own doc calls that "the largest unpriced loss in the move" — so a
//! read-modify-write that went out through the rendered document would silently drop every note on
//! the profile, including the ones `--note` writes. So [`plan_write`] mutates the `ProfileRecord`
//! this module READ and hands that same value back to the store, which writes `note` as a
//! column. The rendering is used as a PARSE CHECK and for nothing else ([`parse_check`]).
//!
//! The whole `ProfileRecord` is carried rather than a rebuilt one, for the same reason: its
//! `mounts`, `params`, `settings` and profile-level `note` are re-inserted verbatim, and the store
//! preserves the `active` bit itself.
//!
//! ⚠ **The write is a whole-body `DELETE FROM profile` + re-INSERT, so the edit is planned AGAIN on
//! the body read inside the write's own `IMMEDIATE` transaction**
//! (`vike_secrets::profile_store::update_profile`). A plan built only on the read above it was
//! LAST-WRITER-WINS: a concurrent `record add` or `config profile create recorder` landing between the
//! read and the write was silently undone. Now the second writer waits on the lock and plans its
//! edit on the first one's result, and the report printed is that locked plan's (the whole
//! resulting subscription list, not only the row this line touched).
//!
//! # ⚠ The venue check is BEST-EFFORT and degrades, and here is exactly when
//!
//! The shipped binary records only what `crates/vike-datahub/src/recording.rs`'s `supported` lists,
//! while the LIVE market-data plane serves six venues — so `record add okx:…` would write a legal
//! row that takes the data daemon down at its next restart under `Restart=on-failure`. The datahub
//! advertises a recordable venue as `rec_venue=<slug>` (`vike_datahub_client::proto::FEATURE_REC_VENUE_PREFIX`) in its
//! handshake features, the twin of the `market_data_venue=` entries `vike_hub_protocol::features::market_data_venue_feature`
//! builds.
//! [`probe_venue`] answers one of three ways, and only ONE of them refuses:
//!
//! | what the probe saw | verdict |
//! |---|---|
//! | the datahub answered and advertises this venue | write |
//! | the datahub answered, advertises SOME venues, and not this one | **REFUSE by name** |
//! | unreachable, or it advertises NO recordable venue at all | WARN and write |
//!
//! The third row is what makes this forward-compatible with a datahub that predates the
//! advertisement: an empty advertisement advertises nothing, so it is read as "this server cannot
//! say" rather than as "this server records nothing" — the same absence-is-the-answer rule
//! `vike_hub_protocol::features::values_after` applies to every `prefix=value` entry; the reader is
//! `vike_datahub_client::proto::advertised_rec_venues`, named there and spelled nowhere here.

mod grammar;
mod plan;
mod render;

use std::path::Path;
use std::process::ExitCode;

use vike_hub_protocol::auth::HubKeys;
use vike_secrets::profile_store::{
    ProfileKind, ProfileOperatorWrite, read_profiles, update_profile,
};

use super::{col, connect};
use crate::cmd::args;
use crate::exit::{CliError, CommandResult};

use self::grammar::args_of;
use self::plan::{VenueVerdict, plan_write, probe_venue, resolve_target, unrecordable_refusal};
use self::render::{render_profiles, render_subscriptions};

/// What a refusal and every sentence that names a command by its words call this command. The
/// whole four-token path, for `crate::cmd::data::realtime`'s reason: a shorter name sends a reader
/// to a usage page that does not contain the flag they got wrong.
const COMMAND: &str = "data realtime record";

/// The program name `clap` reads the line under: [`COMMAND`] with the binary in front of it.
const BIN: &str = "vike-trader data realtime record";

// The prose half of `data realtime record --help`; the verb roster and the option table are
// `clap`'s, derived from [`RecordVerb`] and [`RecordFlags`].
const PREAMBLE: &str = "\
WHAT THIS BOX PERSISTS. `data realtime watch` streams to THIS terminal and keeps nothing;
these verbs edit the SUBSCRIPTION ROWS a recording datahub mounts, in this project's
settings database. A subscription is a VENUE plus a GROUP or a SYMBOL.";

const LS_ABOUT: &str = "\
The stored subscriptions — ord, venue, what, streams, note — leading with a `source:` line naming
the store that answered. --profiles lists the recorder profiles instead, which is how you see what
--profile may name";

const ADD_ABOUT: &str = "\
Write one subscription row. SPEC is VENUE:SYMBOL or VENUE:@GROUP, where `@` marks a whole market
GROUP, recorded as ONE grouped series. --stream quotes,depth records those streams alone; without it
the row records every stream the venue serves. A polymarket `book` writes its derived quotes too";

const RM_ABOUT: &str = "\
Remove one. A SPEC is not an identity — two symbols-based rows on one venue are legal — so an
ambiguous match is REFUSED with every candidate's `ord` printed, and --ord N is how you pick";

/// The page's closing warnings. A FUNCTION because the stream words are `vike_model::StreamLabel::WORDS`'
/// to spell, and a copy typed into an attribute is exactly the shape this repository has watched rot.
fn after_help() -> String {
    [
        "⚠ A ROW IS LIVE AT THE DAEMON'S NEXT RESTART, not now — and `add` and `rm` are identical",
        "  in this. The recorder re-resolves a subscription's SYMBOLS every tick and does not",
        "  re-read the PROFILE.",
        &format!(
            "⚠ --stream picks a subscription's streams ({}); without it the row records every",
            vike_model::StreamLabel::WORDS.join(", ")
        ),
        "  stream the venue serves, and a stream it does not serve is refused by name. Each stream",
        "  is one socket at the gatewayhub. To change a row's streams, `rm` it and `add` it again.",
        "  There is no --lane here: that word is `data realtime watch`'s.",
        "⚠ --addr is accepted and REFUSED by name: editing another box's rows needs wire verbs that",
        "  do not exist yet. Run this on the box whose daemon records.",
    ]
    .join("\n")
}

// The three verbs, each reading the group's ONE flag set ([`RecordFlags`]): every flag is accepted
// by the parse and refused PER VERB afterwards, naming the verb it belongs to. (`//` rather than
// `///`: `clap` would print a doc comment on this enum as the group's help.)
#[derive(clap::Subcommand, Debug)]
#[command(long_about = PREAMBLE, after_help = after_help())]
pub(super) enum RecordVerb {
    /// The stored subscriptions, or with --profiles the recorder profiles
    #[command(long_about = LS_ABOUT)]
    Ls(RecordFlags),
    /// Write one subscription row, VENUE:SYMBOL or VENUE:@GROUP
    #[command(long_about = ADD_ABOUT)]
    Add(RecordFlags),
    /// Remove one subscription row (--ord N picks among several candidates)
    #[command(long_about = RM_ABOUT)]
    Rm(RecordFlags),
    // A word that is no verb: refused BY NAME after the parse — the deleted `status` with where its
    // columns went, anything else with the roster.
    #[command(external_subcommand)]
    Other(Vec<String>),
}

// Every flag of the group, raw: the values are validated, and the flags that belong to another
// verb refused, by `RecordFlags::into_args`. (`//` rather than `///`: `clap` would print a doc
// comment on this struct as help.)
#[derive(clap::Args, Debug)]
pub(super) struct RecordFlags {
    // `add`/`rm`'s one positional. Kept as a list so the arity rule (and the refusal naming both
    // specs) stays the group's own, post-parse. Its id is its name in a refusal:
    // `<spec> needs a non-empty value`.
    #[arg(value_name = "SPEC", help = "add/rm: VENUE:SYMBOL or VENUE:@GROUP")]
    spec: Vec<String>,
    #[arg(
        long,
        value_name = "N",
        help = "which recorder profile to read or edit. DEFAULT: the profile marked `active`, \
                which is the same row the daemon resolves, so the two cannot disagree. Zero \
                recorder profiles is an ERROR naming the verb that creates one — this verb never \
                creates a profile"
    )]
    profile: Option<String>,
    #[arg(
        long,
        help = "ls: list the recorder profiles (name, active, store, how many rows) rather than \
                one profile's subscriptions"
    )]
    profiles: bool,
    #[arg(
        long,
        value_name = "TEXT",
        help = "add: the operator's own note for this subscription. It is a COLUMN, so it \
                survives; the TOML rendering does not carry it and never did"
    )]
    note: Option<String>,
    #[arg(
        long,
        value_name = "N",
        help = "rm: pick one of several candidates by its `ord`, as printed by `ls`"
    )]
    ord: Option<String>,
    #[arg(long, help = "add/rm: print the plan and write NOTHING")]
    dry_run: bool,
    #[arg(long, value_name = "F", help = "ls: `table` or `json`")]
    format: Option<String>,
    #[arg(long, help = "ls: shorthand for --format json")]
    json: bool,
    // ⚠ Accepted and then REFUSED by name (ruling 3), so it is a real flag taking a value: a
    // trailing `--addr` with nothing after it still reports the ordinary missing-value error.
    #[arg(long, value_name = "HOST:PORT", hide = true)]
    addr: Option<String>,
    #[arg(
        long,
        value_name = "LIST",
        help = "add: the streams this subscription records, comma-separated, e.g. quotes,depth. \
                ABSENT = every stream the venue serves. A stream the venue does not serve is refused \
                by name, before anything is written"
    )]
    stream: Option<String>,
    // ⚠ `--lane`, accepted so it can be refused BY NAME, pointing at `--stream` (ruling 1): it is the word an
    // operator reaches for. Optional valued, so the value typed beside the flag is swallowed with it.
    #[arg(long, hide = true, num_args = 0..=1)]
    lane: Option<Option<String>>,
}

/// **The disclosure every write carries.** A row is a fact about the next mount, not about this
/// minute, and an operator watching `ls` show a row while the tape shows nothing is the failure
/// this sentence exists to prevent.
const RESTART_NOTE: &str = "⚠ this takes effect at the recording daemon's NEXT RESTART, not now: \
                            the recorder re-resolves a subscription's SYMBOLS every tick and does \
                            not re-read the PROFILE.";

/// **The warning ruling 6 requires, said unconditionally because nothing here can detect it.**
const FILE_DAEMON_NOTE: &str = "⚠ if this box's datahub unit names `--record <path>` rather than \
                                the profile flag, it reads that TOML FILE and will not read this \
                                row at all. `vike-trader config profile ls recorder` prints what is stored; the \
                                unit's own ExecStart is what decides which of the two is read.";

/// Which verb ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verb {
    /// `ls` — the stored subscriptions, or (with `--profiles`) the profiles to choose among.
    Ls,
    /// `add SPEC` — one more subscription row.
    Add,
    /// `rm SPEC` — one fewer.
    Rm,
}

impl Verb {
    /// The name the operator typed, which is also what every refusal names it by.
    fn as_str(self) -> &'static str {
        match self {
            Verb::Ls => "ls",
            Verb::Add => "add",
            Verb::Rm => "rm",
        }
    }

    /// Does this verb WRITE? Two separate refusals key on it, so it is answered once rather than by
    /// two matches that can drift.
    fn writes(self) -> bool {
        match self {
            Verb::Ls => false,
            Verb::Add | Verb::Rm => true,
        }
    }
}

/// What a subscription names: a whole market FAMILY recorded as one grouped series, or ONE symbol.
///
/// ⚠ The two are the `family` and `symbols` columns and the schema keeps them apart: only `family`
/// carries the partial unique index, which is exactly why [`match_rows`] cannot treat a SPEC as an
/// identity on the symbol side.
#[derive(Debug, Clone, PartialEq, Eq)]
enum What {
    /// `VENUE:@GROUP` — `subscription.family`.
    Family(String),
    /// `VENUE:SYMBOL` — one element of `subscription.symbols`.
    Symbol(String),
}

/// The `VENUE:SYMBOL` / `VENUE:@GROUP` positional, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Spec {
    venue: String,
    what: What,
}

impl Spec {
    /// The spec as an operator typed it — what every refusal echoes.
    fn render(&self) -> String {
        match &self.what {
            What::Family(f) => format!("{}:@{f}", self.venue),
            What::Symbol(s) => format!("{}:{s}", self.venue),
        }
    }
}

/// HOW `ls` renders its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Render {
    /// Aligned columns and the disclosures, for a person at a terminal.
    Table,
    /// ONE JSON document — the machine form, and what `--json` has always meant.
    Json,
}

/// The parsed `data realtime record …` line: what [`args_of`] makes of `clap`'s [`RecordVerb`].
/// PURE — the whole grammar is unit-tested below.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Args {
    verb: Verb,
    /// The positional. Always `Some` on `add`/`rm`, always `None` on `ls`.
    spec: Option<Spec>,
    /// `--profile NAME`. `None` means the ACTIVE recorder profile — ruling 4.
    profile: Option<String>,
    /// `--profiles`: list the profiles rather than one profile's rows. `ls` only.
    profiles: bool,
    /// `--note TEXT`. `add` only.
    note: Option<String>,
    /// `--stream LIST`, read into labels once, in `StreamLabel`'s order. `add` only; `None` = every stream the
    /// venue serves — ruling 1.
    streams: Option<Vec<vike_model::StreamLabel>>,
    /// `--ord N`, the `rm` disambiguator — ruling 5.
    ord: Option<i64>,
    /// `--dry-run`: print the plan and write nothing.
    dry_run: bool,
    /// `None` = `table` on `ls`; the write verbs render no document at all.
    render: Option<Render>,
    /// The datahub the venue check dials. Resolved from the configured rung or the default — NEVER
    /// from `--addr`, which this group refuses (ruling 3).
    addr: String,
    /// `config.hub_proxy`: the one local SOCKS5 port [`Self::addr`] is dialled through (decision 0342).
    hub_proxy: Option<std::net::SocketAddr>,
}

// ─── running ─────────────────────────────────────────────────────────────────────────────────────

/// Run a `data realtime record …` line: `verb` is what `clap` read after the `record` word.
///
/// ⚠ `settings_dir` is a PARAMETER and had to become one: `crate::cmd::data::run` received
/// `project_root` and no settings notion, and `crate::run` derives that root as
/// `booted.settings_dir.parent()` — so under a `VIKE_SETTINGS_DIR` override not ending in
/// `settings`, a `project_root.join("settings")` here would name a DIFFERENT directory than the one
/// the boot loaded credentials and settings from. A `src/cmd/` file may not resolve it for itself.
pub(super) fn run(
    verb: RecordVerb,
    settings_dir: Option<&Path>,
    keys: Option<&HubKeys>,
    configured_address: Option<&str>,
    hub_proxy: Option<std::net::SocketAddr>,
) -> ExitCode {
    let args = match args_of(&verb, configured_address, hub_proxy) {
        Ok(a) => a,
        Err(msg) => return args::refuse(BIN, msg),
    };
    match execute(&args, settings_dir, keys) {
        Ok(report) => {
            print!("{report}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{BIN}: {}", e.message);
            e.exit.into()
        }
    }
}

/// PARSE ONLY: does the group's grammar accept this line? For `crate::cmd::data::accepts`, through
/// `realtime`'s `judge`, which routes the `record` word here.
#[cfg(test)]
pub(super) fn judge(verb: &RecordVerb, configured_address: Option<&str>) -> Result<(), String> {
    args_of(verb, configured_address, None).map(|_| ())
}

// The sub-group alone as a program, so a test reads a line the way an operator types it after
// `record` (the verb word first) and renders the help `--help` prints.
#[cfg(test)]
#[derive(clap::Parser, Debug)]
struct TestCli {
    #[command(subcommand)]
    verb: RecordVerb,
}

/// Read a `data realtime record` argv tail — the verb word first — through the real grammar,
/// `clap`'s half and the group's own.
#[cfg(test)]
fn parse(argv: &[String], configured_address: Option<&str>) -> Result<Args, args::Stop> {
    let cli: TestCli = args::parse(BIN, argv)?;
    args_of(&cli.verb, configured_address, None).map_err(|msg| args::Stop::message(BIN, msg))
}

/// Route the parsed line. Every arm produces its whole answer as TEXT and the caller prints it —
/// there is no stream here and no rows, so there is nothing to keep stdout clean FOR, and splitting
/// the warnings onto stderr would hide them from the `| tee` transcript an operator keeps of a
/// write.
fn execute(
    args: &Args,
    settings_dir: Option<&Path>,
    keys: Option<&HubKeys>,
) -> CommandResult<String> {
    let dir = settings_dir.ok_or_else(|| {
        CliError::failed(
            "no settings directory resolved, so there is no store to read. Set VIKE_SETTINGS_DIR, \
             or run from a project that has one — `vike-trader secrets path` prints where this box \
             looks",
        )
    })?;
    let db = vike_secrets::db_path_in(dir);
    let profiles = read_profiles(&db).map_err(|e| CliError::failed(e.to_string()))?;
    let source = db.display().to_string();
    if args.verb == Verb::Ls {
        if args.profiles {
            return Ok(render_profiles(&source, &profiles, args.render.unwrap_or(Render::Table)));
        }
        // ⚠ `resolve_target` is called for its REFUSALS as much as for its answer: a read that
        // printed an empty list where the write verbs refuse would be the one place in this group
        // where "no recorder profile" looked like "no subscriptions".
        let target = resolve_target(&db, &profiles, args.profile.as_deref())?;
        return Ok(render_subscriptions(&source, target, args.render.unwrap_or(Render::Table)));
    }

    let spec = args.spec.as_ref().expect("parse guarantees a spec on `add`/`rm`");
    let target = resolve_target(&db, &profiles, args.profile.as_deref())?;
    let plan = plan_write(args, spec, target)?;
    // ⚠ The venue check runs ONCE, HERE — before anything is written and after the edit has been
    // shown to make sense. Running it inside the write arm would dial a datahub for an edit the
    // store was going to refuse anyway; running it twice would open two connections to answer one
    // question.
    let mut warning = None;
    if args.verb == Verb::Add {
        match probe_venue(&args.addr, args.hub_proxy, keys, &spec.venue) {
            VenueVerdict::Recordable => {}
            VenueVerdict::NotRecordable(advertised) => {
                return Err(CliError::failed(unrecordable_refusal(&spec.venue, &advertised)));
            }
            VenueVerdict::CannotSay(why) => warning = Some(format!("⚠ {why}.\n")),
        }
    }
    let mut out = plan.report;
    if args.dry_run {
        out.push_str(&format!("\n--dry-run: NOTHING was written.\n{RESTART_NOTE}\n"));
        if let Some(w) = &warning {
            out.push_str(w);
        }
        return Ok(out);
    }
    let write = ProfileOperatorWrite::claim("vike-trader data realtime record");
    let name = target.row.name.clone();
    update_profile(
        &db,
        &name,
        &write,
        vike_model::time::clock::now_secs(),
        vike_model::AssetClass::SQL_WORDS,
        |held| {
            let held = held.filter(|p| p.row.kind == ProfileKind::Recorder).ok_or_else(|| {
                format!("recorder profile `{name}` is no longer stored. NOTHING was written.")
            })?;
            let locked = plan_write(args, spec, &held).map_err(|e| e.message)?;
            out = locked.report;
            Ok(Some(locked.stored))
        },
    )
    .map_err(|e| CliError::failed(e.to_string()))?;
    out.push_str(&format!("\nwritten to {source}\n{RESTART_NOTE}\n{FILE_DAEMON_NOTE}\n"));
    if let Some(w) = &warning {
        out.push_str(w);
    }
    Ok(out)
}

#[cfg(test)]
use vike_secrets::profile_store::{ProfileRecord, ProfileRecorderBody, ProfileSet};
#[cfg(test)]
use vike_secrets::profile_store::{
    ProfileRecorderSubscriptionRow, render_recorder_toml, toml_string_array,
};

#[cfg(test)]
use self::grammar::{VERBS, parse_spec};
#[cfg(test)]
use self::plan::{parse_column_array, remove_one};
#[cfg(test)]
use vike_datahub_client::proto::advertised_rec_venues;

#[path = "record/tests.rs"]
#[cfg(test)]
mod record_tests;
