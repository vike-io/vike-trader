//! `vike-trader config show` — **settings provenance**: every setting, its EFFECTIVE value, and
//! WHERE that value came from.
//!
//! Phase 0 of the settings-unification design
//! (`docs/superpowers/specs/2026-08-04-settings-unification-design.md`). Settings live in eight
//! mechanisms today with no root and no stated precedence, so "why is this 150 ms?" cannot be
//! answered without grepping source, the credential store, TOML profiles and process env. This
//! command is that answer — and it is deliberately the FIRST phase because it doubles as the
//! regression harness for every later one: as stores move underneath, **this output must stay
//! stable**.
//!
//! Nothing here changes behavior. It reads two catalogs and resolves each against the stores that
//! exist today.
//!
//! # Usage
//!
//! ```text
//! vike-trader config show [--json] [--filter <substr>] [--changed-only] [--section files|env|all]
//! ```
//!
//! - `--section`: which half to print. `files` = the settings rows (the name outlived the files);
//!   `env` = the environment-variable registry; `all` (the default) = both. It exists because the
//!   env half is several hundred rows on its own, and the question that motivated the files half —
//!   *did my `policy` rows get read?* — should not require scrolling past them. ⚠ The row COUNT is
//!   deliberately no longer written here: it was, and the credential grid moved it by more than
//!   half again in one PR. [`vike_config::settings::all_settings`] is the authority.
//! - `--filter <substr>`: case-insensitive substring match on the setting NAME/KEY or the reading
//!   CRATE/file (so `--filter reconcile`, `--filter bridges/okx` and `--filter policy` all work).
//! - `--changed-only`: only rows something actually configured — the "what have I set?" view.
//! - `--json`: one OBJECT carrying the settings directory, the per-file status, both row sets and
//!   the loader's warnings. (It was a bare ARRAY of the env rows before the files half existed;
//!   nothing in the tree consumed it.)
//!
//! ⚠ **`show` DISCLOSES; it does not judge.** Its exit code says only whether the loader refused,
//! so nothing here can be put in front of a daemon. That is the sibling verb's job —
//! [`crate::cmd::config::check`] resolves the same directory through the same loader and makes the
//! EXIT CODE the product, which is what a systemd `ExecStartPre=` can act on.
//!
//! # Two halves, because there are two kinds of setting
//!
//! **The files half** — the `policy`/`config`/`preferences`/`flags` rows of the settings database
//! (`<project>/settings/rows/settings.db`), via [`vike_config::describe_with_source`]. Its provenance is
//! EXACT: an origin is decided by key PRESENCE in a parsed layer, so a `policy` row that sets a key
//! to the same number as the code default still reports `db`. This half is why the command exists
//! in its current shape. [`vike_config::Policy`] implements neither `EnvOverride` nor
//! `CliOverride` — both sealed — so a risk ceiling can ONLY be set in a settings row, and until
//! this half existed **nothing anywhere printed whether those settings had been read**. A typo'd
//! filename or a settings directory resolved from the wrong project produced a silently uncapped
//! node.
//!
//! **The env half** — the [`vike_config::settings::all_settings`] registry, the machine-gated catalog of
//! every environment variable the workspace reads, resolved against the two stores below.
//!
//! # Precedence, and the one thing this command cannot know
//!
//! For the env half: **process env > the credential store > documented default.** The printed
//! `source` is the store that WON under that order, never the highest store that merely holds a
//! key. Presence is what wins, not non-emptiness: an exported `NAME=` overrides the store with an
//! empty string, and this command reports that honestly (`source = env`, empty value) rather than
//! silently falling through.
//!
//! ⚠ **"The credential store" is the settings database (`<project>/settings/rows/settings.db` beside
//! `db/keys.db`, or `db/vike.db` before the split), and whether there IS one is a per-RUN fact
//! this command asks about rather than assuming.** The
//! choice is `vike_secrets::backend_in`'s, asked ONCE in [`store_status`] and carried down as data,
//! so the header's store row, the precedence line, the stranded-row diagnosis, the unmatched-key
//! complement and `--json`'s `secrets` object all describe the store that answered; a per-KEY
//! fallback is the ladder `docs/decisions/0051-node-keys-live-in-their-own-store.md` forbids and is
//! not written anywhere here. `crates/vike-trader/src/cmd/config/check/findings.rs`'s `store_findings` is the
//! sibling verb's twin.
//!
//! ⚠ **That order is what the STORES support. It is not a promise that any given reader honors
//! it** — most consumers read exactly ONE store, so a `source` word alone asserts a provenance the
//! tool cannot verify. Each row therefore also prints what its reader DOES:
//!
//! | `READS` | derived from | meaning |
//! |---|---|---|
//! | `env` | `Naming::Literal` / `Naming::Konst` | a direct `env::var` — the PROCESS environment |
//! | `caller-map` | `Naming::MapLookup` | a map the caller supplies; WHICH one is the caller's choice, which the registry's `Medium` column records and this column does not print |
//! | `unknown` | `Naming::Dynamic` | a computed name; the site is allowlisted, not resolved |
//!
//! and a row whose value came ONLY from the credential store while its reader calls `env::var` is
//! named in a warning under the table. That case was real: `VIKE_TRADEHUB_CONTROL_KEY` once sat in
//! the store while `vike-trader`'s own `trade`/`mcp` read it with `std::env::var` (decision 0288 has
//! since retired the key), and a bare source word would assert a source that is never consulted.
//!
//! ⚠ [`vike_config::settings::Setting::layer`] is NOT that signal and must not be read as one — this
//! doc used to say it was. `Layer` is computed from the FILE PATH of the read (`main.rs` ⇒
//! `Binary`, a `src/` file ⇒ `Library`, …), so it records where the read LIVES, not which store it
//! consults: when this was written `VIKE_TRADEHUB_CONTROL_KEY` was `Binary` in `vike-app` (reading
//! the credential map) and `Library` in `vike-trader` (reading process env) — the exact inverse of any
//! layer-based rule. (Every row of it is an `Injected` map lookup now.)
//! `Naming` is the signal, because it is the column that distinguishes a direct `env::var` from a
//! map lookup, which is the actual question.
//!
//! # The `READ` column — the one thing this command must never get wrong
//!
//! Attributing a value to a file and printing its origin is an ASSERTION that the value is in
//! force. When nothing reads it, that assertion is positive confirmation of something false, which
//! is strictly worse than an unimplemented feature — an unimplemented feature has no output
//! claiming it works. A clean-install validation found five keys in exactly that state
//! (`flags.tradehub_control`, `config.tradehub_addr`, `config.log_dir`, `config.state_dir`,
//! `preferences.log_file_level`): all displayed as effective, none read by anything.
//!
//! So every row now carries `READ`, straight from [`vike_config::consumed::read_status`] — the
//! tables `crates/vike-config/tests/settings_are_consumed.rs` (`CONSUMPTION`) and
//! `crates/vike-config/tests/policy_is_consumed.rs` (`POLICY_VERDICTS`) gate by opening the claimed
//! consumer's file and looking for the read. A `NO` is followed, under the table, by the verdict
//! and the reason nothing reads the key (and, for the dead settlement flags, whether its retired
//! variable is any way round), so the operator is not left with a value that does nothing.
//!
//! `policy.*` keys are NOT exempt, and were: this paragraph used to say reporting one as unread
//! "would warn about an enforced ceiling", and the exemption answered `yes` for `policy.leverage_max`,
//! which nothing enforced at the time. Every ceiling has a shipped verdict now: `yes` for the
//! enforced ones (all of them today, that one included since it narrows the run profile's
//! leverage), `NO` ("NOTHING ENFORCES THIS CEILING") for one the table admits nothing enforces. A
//! key NO table carries reads `?` and gets its own block — it is never borrowed as `yes`.
//!
//! ## …and WHICH binary reads it
//!
//! `yes`/`NO` turned out not to be enough, for the same reason `READ` had to exist at all. A later
//! clean install, on a headless box, found `config.state_dir`, `config.store_root` and
//! `preferences.chart_style` all reporting `READ: yes` while their ONLY reader is `vike-app` — the
//! GUI, which will never execute on a tradehub or recorder host. Setting `config.state_dir` there
//! was measured to do nothing, which was CORRECT behaviour (it was vike-app's strategy-state
//! SIDECAR, not the `settings/state/` root the README names) — reported as though it had worked.
//! And `state_dir` is the obvious name for the directory an operator is looking for, so it was
//! precisely the row they landed on. (`config.state_dir` is deleted since: its one reader went with
//! the desktop's local core, and `consumed.rs` records the key's removal where its row stood.)
//!
//! The cell therefore names the BINARY (`desktop`, `tradehub`), DERIVED by
//! [`vike_config::Consumer::binary`] from the consuming file the table already records and the
//! gate above already opens — never a second hand-written column. `yes` survives for a LIBRARY
//! consumer, where the read genuinely belongs to every binary that links it and there is no single
//! honest name to print; `--json` carries the same answer as `read_by`, `null` for both `NO` and
//! the library case (which `consumed` disambiguates, and `read_status` — `read` / `unread` /
//! `unknown` — spells out).
//!
//! # Redaction
//!
//! This output is meant to be pasted into issues, so **a secret's value never enters the program's
//! own data structures**: redaction happens inside `resolve`/`resolve_file_row`, not in either
//! printer, so the `--json` path cannot leak what the tables hide. A secret-shaped row prints
//! `<set>`/`<unset>` and still reports its true `source`. Store keys that match NO registry row —
//! [`unknown_store_keys`], the complement printed under the env table — are disclosed by KEY COUNT
//! only when they are credential-shaped: never a name, never a value (`vike-trader secrets ls` is
//! the surface for names). And the files half is redacted by the SAME name shapes applied to each
//! key's leaf segment, so a credential-shaped field added to `Config` tomorrow is redacted by
//! construction rather than by anyone remembering.
//!
//! ⚠ Read that middle rule for what it is — a rule about the COMPLEMENT, not a promise that this
//! command names no credential key. It never was one (a declared credential row has always printed
//! its name with `<set>`/`<unset>`), and the ⚠ below is what that now amounts to in practice.
//!
//! ⚠ **What the default env table now discloses, stated plainly.** The registry declares every
//! name of its generated grid (`crates/vike-config/src/settings/grid.rs`), so
//! this table NAMES every one of those keys and marks each `<set>` or `<unset>` — i.e. pasting the
//! default output into an issue reveals which venues and which tiers the box holds credentials for.
//! That is a real change and it is recorded here rather than left to be discovered. Three things
//! bound it, and they are why the answer was to state it rather than to hide the rows: no VALUE can
//! leak (every one of those names ends in `_API_KEY`/`_API_SECRET`/`_API_PASSPHRASE`, which
//! [`is_secret`] matches, and this file's own `no_settings_row_leaks` is the standing gate, driven
//! off `all_settings()` so it covers the grid rows automatically); the NAMES are not a new disclosure
//! class, because `vike-trader secrets ls` names store keys outright and is documented as the
//! surface that does; and this table was ALREADY disclosing exactly this for whichever grid keys a
//! test fixture happened to spell, so what changed is that an accidental subset became a complete
//! one. **The narrow view for a paste is `--filter`, and it is the only one.** ⚠ `--changed-only`
//! is the WRONG instinct here and reads like the right one: it keeps precisely the rows something
//! actually set (`changed_only_keeps_the_rows_a_store_actually_set` and
//! `changed_only_drops_every_defaulted_row` pin that semantics), so on this table it strips the
//! `<unset>` noise and prints exactly the list of venues and tiers the box holds credentials for —
//! the sensitive half of the disclosure this paragraph exists to record, concentrated. `--filter`
//! narrows by substring and so requires knowing what to exclude, which is a real cost and still the
//! honest answer. (The attribution codes print in the clear, correctly: a builder address or broker
//! tag is public.)
//!
//! # The one thing the two tables cannot show: a key that is in the store and in no registry
//!
//! Both tables are driven by CATALOGS — the settings types and the `all_settings()` registry — so a store
//! key that matches no row of either is not a `<unset>` row, it is **no row at all**. A typo'd
//! variable name therefore looked EXACTLY like one that was never set, which is the same
//! silent-by-construction failure this whole command exists to remove (found by a clean-install
//! validation: `VIKE_NODE_CONTROL_KEY`, a plausible mis-spelling of `VIKE_TRADEHUB_CONTROL_KEY`,
//! sat in the store and appeared nowhere). [`unknown_store_keys`] is the complement, printed under
//! the env table.
//!
//! ⚠ It is split by NAME SHAPE, and the split is the design, not a convenience. Naming every
//! unmatched key would make this command an enumerator of the credential store, which is the one
//! thing the redaction rule above forbids; counting all of them would be useless, because a real
//! store holds bespoke per-venue credentials (`FXCM_{TIER}_USER`, `DUKASCOPY_DEMO1_LOGIN`,
//! per-account ids) that no registry row matches, so on a real box that count is a large,
//! meaningless number. So: credential-SHAPED unmatched keys are counted and never named, everything
//! else is named outright. See [`unknown_store_keys`] for the full argument — including why this
//! count used to be larger still, back when the `{VENUE}_{TIER}_API_*` grid was undeclared.
//!
//! # The stores are read through the workspace's ONE store handle
//!
//! `vike_secrets::CredentialStore` is what every composition root reads the store through, so this
//! command reads it too rather than parsing the store itself — a second parser would drift from the
//! first and nothing would catch it, which is precisely the failure this whole program exists to
//! remove. `config show` opens it with `vike_secrets::open_credential_store`, which takes
//! `VIKE_SETTINGS_DIR` and `VIKE_NO_LIVE_KEYS` out of the same env sweep, so this command's store is
//! the store every other surface reads; the previous CWD-walking entry point did not, and could name
//! a directory nothing else used. `config check`'s DIRECTORY and scope come from the dispatcher,
//! which resolved them once for `secrets` and `trade`.
//!
//! Reaching it used to mean linking the venue transport stack (ureq+rustls, tungstenite, the
//! signers, vike-execution) into a CLI whose entire identity is being light. That was a packaging
//! problem, not a reason to copy code. The store now lives in `vike_secrets`
//! (docs/decisions/0135), below the transport stack, so this crate reaches the one definition with
//! no `vike-bridge-core` edge at all.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::cmd::args;
use crate::cmd::config::check::DirOrigin;
use crate::refusals::RefusalCliRetiredConfigSpelling;

/// A TEST's read of one `config` verb's argv tail through the plane's own parser, so it meets the
/// grammar an operator does: the `$words` of the verb (`"profile create daemon"`) go back in front
/// of `$argv`, the command `$cmd` the `$variant` pattern binds makes the arguments with its own
/// `into_args`, and a post-parse refusal is lifted as `$bin: <msg>`. A macro because each verb's
/// command is its own type with its own private `into_args`; it is defined above the `mod` lines
/// so every verb module sees it.
#[cfg(test)]
macro_rules! parse_config_verb {
    ($argv:expr, $words:literal, $cmd:ident in $variant:pat, $bin:expr) => {
        match $crate::cmd::config::parse($words.split(' ').map(str::to_string).chain($argv))? {
            $variant => $cmd.into_args().map_err(|msg| $crate::cmd::args::Stop::message($bin, msg)),
            other => unreachable!("`{}` parsed as {:?}", $words, other),
        }
    };
}

pub(crate) mod check;
mod delete_operator_instrument;
mod ibkr_cash_settled_roots;
mod profile;
mod rename_keys;
mod rename_symbol;
mod set;
mod show;
mod unset;
pub(crate) mod url;

use self::profile::{
    activate, create, ls, rm, set_mount_max_leverage, set_mount_not_active_policy, set_mount_param,
};
use self::show::store::execute;

#[cfg(test)]
use self::show::human::{print_ceilings, print_human, print_profile_risk};
#[cfg(test)]
use self::show::json::{json_text, settings_json};
#[cfg(test)]
use self::show::resolve::{Reads, Source, UnknownKeys, resolve, resolve_all, unknown_store_keys};
#[cfg(test)]
use self::show::store::store_status;
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use vike_config::file_rows;
#[cfg(test)]
use vike_config::settings::{Naming, Setting, all_settings};

// The redaction SHAPES, and the words a redacted row prints — see the Redaction section below
// for why they live one crate down.
#[cfg(test)]
use vike_config::redact::{REDACTED, SET, UNSET, is_secret};

#[cfg(doc)]
use self::show::resolve::unknown_store_keys;
#[cfg(doc)]
use self::show::store::store_status;
#[cfg(doc)]
use vike_config::redact::is_secret;

/// The program name this plane is read under.
const BIN: &str = "vike-trader config";

// The prose half of `config --help`; the usage line and each verb's option table are `clap`'s,
// derived from [`Cli`] and the per-verb structs.
const LONG_ABOUT: &str = "\
verbs:
  show    every setting, its effective value, and WHERE that value came from
  check   validate this box's settings store, credential store and active daemon profile; the
          EXIT CODE is the product
  set     write ONE row into the settings database, and record it in the change journal
  unset   remove ONE row (a retired or refused key, or a known key back to its default), keeping
          the integrity seal valid in the same transaction, and record it

  profile  the stored PROFILES (daemon | recorder; the `run` kind is RETIRED, 0297: its ceilings
           are the daemon profile's run part):
    ls recorder      print the recorder profile ROWS, leading with the store that answered
    activate         make a STORED profile (daemon|recorder) the one this box READS from its next
                     restart; the stored profile must exist (`profile create` stores one)
    deactivate       clear that kind's active row (run|daemon|recorder; no rung is left below it:
                     with no daemon row the daemon does not start); the stored bodies are
                     untouched, so it is the rollback and needs no redeploy
    rm               delete ONE stored body (run|daemon|recorder) and record it; never the active
                     one, and it takes --yes (--dry-run shows the verdict)
    create daemon    build a daemon profile FROM ARGUMENTS (no file, ever) and activate it — the
                     one act that gets a box with no profile at all to a running paper daemon; a
                     re-store keeps the body's stored run part
    create recorder  the recorder twin: build a ONE-subscription recorder profile FROM ARGUMENTS
                     and activate it — the one act that gets a box with no recorder profile at
                     all to a running recording data daemon
    create run       write a stored daemon profile's RUN part (the [risk] budget, [guards],
                     [sinks]) FROM ARGUMENTS — every key its dotted path,
                     `--risk.order_value_max 5000` — keeping its mounts: the only place
                     the trading daemon reads a run profile from (0111, 0297)
    mount set-param         set ONE stored daemon mount's ONE [strategy.params] row (--mount
                            PROFILE:ORD --key NAME --value V), keeping the rest of the body;
                            binds at the daemon's next start
    mount set-max-leverage  set or clear ONE stored daemon mount's own leverage cap (--mount
                            PROFILE:ORD --max-leverage X|none), never above
                            policy.mount_leverage_max; binds at the daemon's next start
    mount set-not-active-policy
                            set ONE stored daemon mount's not-active policy (--mount PROFILE:ORD
                            --policy pause|stop|keep_running): what the core does for it while
                            its trading status is not active; binds at the daemon's next start

  rename-keys             move every stored row still under an old trading name (the five policy
                          rows, every profile body's risk.*/guards.max_drawdown, each mount's cost
                          params into one table) to its new name, × 100 where the scale changed;
                          a dry run unless --yes
  rename-symbol           rename ONE account's (--id) or ONE stored mount's symbol from exactly OLD
                          to NEW (a release's row step: no kept list is read; a row already
                          holding NEW is unchanged)
  operator-instrument rm  delete ONE instrument the operator added by hand, with no hub running

  url  the venue ADDRESS rows: `ls`, `set` (source = operator, applies at the next restart),
       `unset` (back to the release default) and `probes` (what the gatewayhub's probe found)

  ibkr-cash-settled-roots  the futures roots on which IBKR admits a dated future: `ls`, `add`,
                           `rm`, and `seed` (the release's roots, only when the table is absent)

run `vike-trader config <verb> --help` for a verb's own options";

/// The `config` plane: a verb is required. The verb list in `--help` and in every refusal is
/// `clap`'s own, so a verb cannot be added without showing up there.
#[derive(clap::Parser, Debug)]
#[command(
    about = "This box's settings: provenance (show), a validating pre-flight (check), and \
             journalled one-key changes (set, unset)",
    long_about = LONG_ABOUT
)]
struct Cli {
    #[command(subcommand)]
    sub: Sub,
}

/// The `config` verbs, each with its own `clap` arguments.
#[derive(clap::Subcommand, Debug)]
pub(crate) enum Sub {
    #[command(about = "Every setting, its effective value, and WHERE that value came from")]
    Show(ShowCommand),
    #[command(
        about = "Validate this box's settings store, credential store and active daemon profile; \
                 the EXIT CODE is the product"
    )]
    Check(check::CheckCommand),
    #[command(
        about = "Write ONE row into the settings database, and record it in the change journal"
    )]
    Set(set::SetCommand),
    #[command(
        about = "Remove ONE row from the settings database, keeping the seal valid, and record it \
                 in the change journal"
    )]
    Unset(unset::UnsetCommand),
    #[command(
        about = "The stored PROFILES (daemon|recorder): ls, activate, deactivate, rm, create, mount"
    )]
    Profile {
        #[command(subcommand)]
        verb: ProfileVerb,
    },
    #[command(
        about = "Move every stored row still under an old trading name to its new name (dry run unless --yes)"
    )]
    RenameKeys(rename_keys::RenameKeysCommand),
    #[command(about = "Rename ONE account's or ONE stored mount's symbol from exactly OLD to NEW")]
    RenameSymbol(rename_symbol::RenameSymbolCommand),
    #[command(about = "The instruments the operator added by hand: rm, with no hub running")]
    OperatorInstrument {
        #[command(subcommand)]
        verb: OperatorInstrumentVerb,
    },
    #[command(about = "The venue ADDRESS rows (venue_url): ls, set, unset, probes")]
    Url {
        #[command(subcommand)]
        verb: url::UrlVerb,
    },
    #[command(
        about = "The futures roots on which IBKR admits a dated future (ibkr_cash_settled_root): ls, add, rm, seed"
    )]
    IbkrCashSettledRoots {
        #[command(subcommand)]
        verb: ibkr_cash_settled_roots::RootsVerb,
    },
}

/// `config profile`'s verbs: one noun, every act on a stored profile body (the audit's G3).
#[derive(clap::Subcommand, Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "one parsed command line per process; boxing buys nothing"
)]
pub(crate) enum ProfileVerb {
    #[command(about = "Print the recorder profile ROWS, leading with the store that answered")]
    Ls(ls::RecorderCommand),
    #[command(
        about = "Make a STORED profile (daemon|recorder) the one this box READS from its next restart"
    )]
    Activate(activate::ActivateCommand),
    #[command(
        about = "Clear that kind's active row; the stored bodies are untouched, so it is the rollback"
    )]
    Deactivate(activate::DeactivateCommand),
    #[command(about = "Delete ONE stored profile body (run|daemon|recorder); never the active one")]
    Rm(rm::DeleteProfileCommand),
    #[command(about = "Store a profile body FROM ARGUMENTS (no file, ever): daemon, recorder, run")]
    Create {
        #[command(subcommand)]
        kind: CreateKind,
    },
    #[command(about = "Change ONE stored daemon mount, keeping the rest of the body: set-param, \
                 set-max-leverage, set-not-active-policy")]
    Mount {
        #[command(subcommand)]
        verb: MountVerb,
    },
}

/// `config profile create`'s kinds: each builds its body from arguments.
#[derive(clap::Subcommand, Debug)]
pub(crate) enum CreateKind {
    #[command(about = "Build a daemon profile FROM ARGUMENTS and activate it")]
    Daemon(create::daemon::BootstrapDaemonCommand),
    #[command(about = "Build a ONE-subscription recorder profile FROM ARGUMENTS and activate it")]
    Recorder(create::recorder::BootstrapRecorderCommand),
    #[command(
        about = "Write a stored daemon profile's RUN part FROM ARGUMENTS, every key its dotted path"
    )]
    Run(create::run::BootstrapRunCommand),
}

/// `config profile mount`'s verbs: ONE stored daemon mount, the rest of the body kept.
#[derive(clap::Subcommand, Debug)]
#[expect(clippy::enum_variant_names, reason = "clap spells each verb from its variant: `set-…`")]
pub(crate) enum MountVerb {
    #[command(
        about = "Set ONE stored daemon mount's ONE strategy param, keeping the rest of the body"
    )]
    SetParam(set_mount_param::SetMountParamCommand),
    #[command(
        about = "Set or clear ONE stored daemon mount's own leverage cap, never above the policy row"
    )]
    SetMaxLeverage(set_mount_max_leverage::SetMountMaxLeverageCommand),
    #[command(
        about = "Set ONE stored daemon mount's not-active policy: pause, stop or keep_running"
    )]
    SetNotActivePolicy(set_mount_not_active_policy::SetMountNotActivePolicyCommand),
}

/// `config operator-instrument`'s verbs.
#[derive(clap::Subcommand, Debug)]
pub(crate) enum OperatorInstrumentVerb {
    #[command(about = "Delete ONE instrument the operator added by hand, with no hub running")]
    Rm(delete_operator_instrument::DeleteOperatorInstrumentCommand),
}

/// This plane as a `clap` command, for the published reference (`crate::surface`).
pub(crate) fn command() -> clap::Command {
    args::command::<Cli>(BIN)
}

/// Read a `config` argv tail — everything after the verb word. A retired spelling is refused by its
/// id before `clap` reads the line, naming the one that replaced it ([`retired_spelling`]).
pub(crate) fn parse(argv: impl IntoIterator<Item = String>) -> Result<Sub, args::Stop> {
    let argv: Vec<String> = argv.into_iter().collect();
    if let Some(refusal) = retired_spelling(&argv) {
        let text = vike_utility::errors::render_refusal(refusal.id().word(), refusal);
        return Err(args::Stop::message(BIN, text));
    }
    args::parse::<Cli, _, _>(BIN, argv).map(|cli| cli.sub)
}

/// The retired spelling a `config` argv tail opens with, if any. No alias: the old word does nothing
/// but refuse, and `clap`'s own "unrecognized subcommand" would not name the new one. An undo of
/// `deploy/row-steps` may spell one of these: it runs on the OLDER build, which this table proves
/// had it (`crate::surface`'s `row_steps_tests`).
pub(crate) fn retired_spelling(argv: &[String]) -> Option<RefusalCliRetiredConfigSpelling> {
    let word = |at: usize| argv.get(at).map(String::as_str);
    let flag = |name: &str| {
        argv.iter().any(|a| a == name || a.strip_prefix(name).is_some_and(|v| v.starts_with('=')))
    };
    Some(match word(0)? {
        "recorder" => RefusalCliRetiredConfigSpelling::Recorder,
        "activate" => RefusalCliRetiredConfigSpelling::Activate,
        "deactivate" => RefusalCliRetiredConfigSpelling::Deactivate,
        "delete-profile" => RefusalCliRetiredConfigSpelling::DeleteProfile,
        "bootstrap-daemon" => RefusalCliRetiredConfigSpelling::BootstrapDaemon,
        "bootstrap-recorder" => RefusalCliRetiredConfigSpelling::BootstrapRecorder,
        "bootstrap-run" => RefusalCliRetiredConfigSpelling::BootstrapRun,
        "set-mount-param" => RefusalCliRetiredConfigSpelling::SetMountParam,
        "set-mount-max-leverage" => RefusalCliRetiredConfigSpelling::SetMountMaxLeverage,
        "delete-operator-instrument" => RefusalCliRetiredConfigSpelling::DeleteOperatorInstrument,
        "rename-symbol" if flag("--account") => {
            RefusalCliRetiredConfigSpelling::RenameSymbolAccount
        }
        "profile"
            if (word(1), word(2)) == (Some("create"), Some("daemon"))
                && flag("--strategy-file") =>
        {
            RefusalCliRetiredConfigSpelling::StrategyFile
        }
        "profile"
            if (word(1), word(2)) == (Some("create"), Some("daemon")) && flag("--interval-ms") =>
        {
            RefusalCliRetiredConfigSpelling::IntervalMs
        }
        "url" if word(1) == Some("reset") => RefusalCliRetiredConfigSpelling::UrlReset,
        "url" if word(1) == Some("check") => RefusalCliRetiredConfigSpelling::UrlCheck,
        "ibkr-cash-settled-roots" if word(1) == Some("list") => {
            RefusalCliRetiredConfigSpelling::IbkrCashSettledRootsList
        }
        "ibkr-cash-settled-roots" if word(1) == Some("remove") => {
            RefusalCliRetiredConfigSpelling::IbkrCashSettledRootsRemove
        }
        _ => return None,
    })
}

/// The long help page of one `config` verb (the page `config <verb> --help` renders) — for a test
/// asserting the help names what the parser reads, instead of a hand-kept usage text that could
/// say otherwise.
#[cfg(test)]
pub(crate) fn help_of(verb: &str) -> String {
    let mut cmd = args::command::<Cli>(BIN);
    cmd.find_subcommand_mut(verb).expect("a `config` verb").render_long_help().to_string()
}

// ---------------------------------------------------------------------------------------------
// Redaction
// ---------------------------------------------------------------------------------------------
//
// ⚠ The SHAPES moved DOWN to `vike_config::redact` (and on 2026-11-25 to `vike_venues::secret_names`,
// the excuses staying in `vike_config::redact`); the PROOF stayed here. This command was the
// only settings-disclosure surface when they were written, so they lived beside the printer. It is
// not any more — `vike_config::boot` renders the same rows into a daemon's startup log — and a
// second copy of a SECURITY table is the one duplication this tree cannot afford: a venue added to
// one list and not the other prints a live key into a log file.
//
// What could not move is `no_settings_row_leaks`, the test that runs the shapes over the REAL
// `vike_config::settings::SETTINGS` registry (which sat in vike-ops, below which vike-config could
// not see it, until 2026-10-12; it is a module of vike-config now and the test stays here).
// So the shapes have one home and the exhaustiveness gate has another, which is the correct split —
// the table is a definition, the registry sweep is evidence about this workspace.

// `SET` / `UNSET` — the two words a redacted row prints — moved DOWN with the shapes and are
// imported at the top of this file. Same argument: `vike_config::boot` prints the same rows into a
// daemon's startup log, and an operator comparing that block against this table is reading ONE
// fact, so two surfaces spelling the sentinel differently would make one value look like two.

// `REDACTED` — the DEFAULT-column sentinel for a secret row that somehow declares a non-empty
// default — moved down with them (`vike_config::redact::REDACTED`, imported at the top) the day
// the FILES-half row builder became `vike_config::show`; the env half below still uses it.

// ---------------------------------------------------------------------------------------------
// Command entry
// ---------------------------------------------------------------------------------------------

/// Which half to print.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Section {
    /// The settings rows only (the name outlived the files).
    Files,
    /// The environment-variable registry only.
    Env,
    #[default]
    All,
}

impl Section {
    fn parse(s: &str) -> Result<Self, String> {
        match s {
            "files" => Ok(Section::Files),
            "env" => Ok(Section::Env),
            "all" => Ok(Section::All),
            other => Err(format!("unknown --section '{other}' (expected files|env|all)")),
        }
    }
    fn files(self) -> bool {
        self != Section::Env
    }
    fn env(self) -> bool {
        self != Section::Files
    }
}

/// The parsed `config show` command line.
#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    json: bool,
    filter: Option<String>,
    changed_only: bool,
    section: Section,
}

/// Everything the `config` family needs from the dispatcher's ONE boot walk and its ONE clock read.
///
/// It was three positional parameters until `set` landed — a WRITER needs two facts a reader does
/// not (the ledger's home and the instant to stamp a record with), and five positional `Option`s in
/// a row is the signature nobody can read a call site of. The same argument
/// `crate::cmd::secrets`' `Context` makes, and the same rule behind it: a `src/cmd/` file reads no
/// environment and performs no second walk of its own.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    /// THE settings directory the dispatcher already resolved (`VIKE_SETTINGS_DIR`, else the
    /// project walk) — the same value `secrets` and `trade` receive. A parameter rather than a
    /// re-derivation, so this command can never report or WRITE a different directory than the one
    /// every other surface reads.
    pub settings_dir: Option<&'a Path>,
    /// Which of those two rungs answered — an answer only the dispatcher has, and one
    /// [`crate::cmd::config::check`] needs: a NAMED directory that is not there is a refusal, while
    /// a WALKED one that is not there is an unconfigured checkout.
    pub origin: DirOrigin,
    /// That directory's `state` child, off the SAME walk: the change journal's home for
    /// [`crate::cmd::config::set`]. `None` journals nothing and still writes.
    pub state_dir: Option<&'a Path>,
    /// The credential scope this process declared (`VIKE_NO_LIVE_KEYS`, parsed once by the boot):
    /// the scope [`crate::cmd::config::check`] opens the credential store under, so its key count is
    /// what THIS process may read.
    pub scope: vike_secrets::CredentialScope,
    /// The instant a journal record is stamped with, read once by the dispatcher because
    /// `vike_change_journal` reads no clock.
    pub now_ms: i64,
    /// The project root off the SAME walk, whose `bin/` is where [`crate::cmd::config::check`] looks
    /// first for the daemon that judges the active daemon profile.
    pub project_root: Option<&'a Path>,
    /// The `policy.mount_leverage_max` row off the SAME boot's settings load: the ceiling
    /// `crate::cmd::config::profile::set_mount_max_leverage` refuses a mount's own figure above.
    pub mount_leverage_max: Option<f64>,
}

/// Entry point the dispatcher routes to. `argv` is everything AFTER the `config` verb word — the
/// first of which is the sub-verb (`show`, `check`, `set`, …).
pub fn run(argv: impl Iterator<Item = String>, ctx: Context<'_>) -> ExitCode {
    let sub = match parse(argv) {
        Ok(s) => s,
        Err(stop) => return args::finish(&stop),
    };
    match sub {
        Sub::Show(cmd) => run_show(cmd, ctx.settings_dir),
        Sub::Check(cmd) => {
            check::run(cmd, ctx.settings_dir, ctx.origin, ctx.scope, ctx.project_root)
        }
        Sub::Set(cmd) => set::run(
            cmd,
            set::Context {
                settings_dir: ctx.settings_dir,
                state_dir: ctx.state_dir,
                now_ms: ctx.now_ms,
            },
        ),
        // The remover (decision 0161): one `setting` row out, the seal's count down by one in the
        // same transaction — the cure for a retired or refused row. See
        // `crate::cmd::config::unset`'s module doc.
        Sub::Unset(cmd) => unset::run(
            cmd,
            unset::Context {
                settings_dir: ctx.settings_dir,
                state_dir: ctx.state_dir,
                now_ms: ctx.now_ms,
            },
        ),
        Sub::Profile { verb } => run_profile(verb, ctx),
        // The trading names' rename of every stored row (2026-12-17), through the one writer — see
        // `crate::cmd::config::rename_keys`'s module doc.
        Sub::RenameKeys(cmd) => rename_keys::run(
            cmd,
            crate::cmd::settings_write::Context {
                settings_dir: ctx.settings_dir,
                state_dir: ctx.state_dir,
                now_ms: ctx.now_ms,
                surface: "vike-trader config rename-keys",
            },
        ),
        // Decision 0290's rename of ONE row, a release's row step that reads no kept list — see
        // `crate::cmd::config::rename_symbol`'s module doc.
        Sub::RenameSymbol(cmd) => rename_symbol::run(
            cmd,
            crate::cmd::settings_write::Context {
                settings_dir: ctx.settings_dir,
                state_dir: ctx.state_dir,
                now_ms: ctx.now_ms,
                surface: "vike-trader config rename-symbol",
            },
        ),
        // The offline twin of `data instruments rm` — see
        // `crate::cmd::config::delete_operator_instrument`'s module doc.
        Sub::OperatorInstrument { verb: OperatorInstrumentVerb::Rm(cmd) } => {
            delete_operator_instrument::run(cmd, ctx.settings_dir)
        }
        // Every venue address as a row — see `crate::cmd::config::url`'s module doc.
        Sub::Url { verb } => {
            url::run(verb, url::Context { settings_dir: ctx.settings_dir, now_ms: ctx.now_ms })
        }
        // IBKR's cash-settled futures roots as rows — see `crate::cmd::config::ibkr_cash_settled_roots`'s module doc.
        Sub::IbkrCashSettledRoots { verb } => ibkr_cash_settled_roots::run(verb, ctx.settings_dir),
    }
}

/// `config profile <verb>`: every act on a stored profile body.
fn run_profile(verb: ProfileVerb, ctx: Context<'_>) -> ExitCode {
    let write = |surface: &'static str| crate::cmd::settings_write::Context {
        settings_dir: ctx.settings_dir,
        state_dir: ctx.state_dir,
        now_ms: ctx.now_ms,
        surface,
    };
    match verb {
        // The recorder profile, READ back out of the store. It is the replacement for the
        // `grep '^store' <root>/settings/recorder.toml` an operator ran (and which two shipped
        // units embedded in their troubleshooting comments) — see
        // `crate::cmd::config::profile::ls`'s module doc for why a read verb was unavoidable rather
        // than a convenience.
        ProfileVerb::Ls(cmd) => ls::run(cmd, ctx.settings_dir),
        // WHICH stored profile this box reads — the owner's *the ROW wins* ruling (0057 Question 3)
        // as an operator act, for a body already stored under another name. Neither journals: they
        // state no VALUE, only which ARTIFACT this box reads.
        ProfileVerb::Activate(cmd) => activate::run_activate(cmd, ctx.settings_dir),
        ProfileVerb::Deactivate(cmd) => activate::run_deactivate(cmd, ctx.settings_dir),
        // The one verb that removes a stored BODY, journalled as `unset` journals a removal — see
        // `crate::cmd::config::profile::rm`'s module doc.
        ProfileVerb::Rm(cmd) => rm::run(cmd, write("vike-trader config profile rm")),
        // The writer of a daemon profile body — see `crate::cmd::config::profile::create::daemon`'s module
        // doc: it stores AND activates, from arguments, with no file anywhere.
        ProfileVerb::Create { kind: CreateKind::Daemon(cmd) } => {
            create::daemon::run(cmd, ctx.settings_dir)
        }
        // The recorder twin — see `crate::cmd::config::profile::create::recorder`'s module doc.
        ProfileVerb::Create { kind: CreateKind::Recorder(cmd) } => {
            create::recorder::run(cmd, ctx.settings_dir)
        }
        // The RUN part's writer (decisions 0111, 0297): the daemon reads the run part of its
        // active daemon row and no file — see `crate::cmd::config::profile::create::run`'s module doc.
        ProfileVerb::Create { kind: CreateKind::Run(cmd) } => {
            create::run::run(cmd, ctx.settings_dir)
        }
        // ONE `[strategy.params]` row of ONE stored mount, the rest of the body kept — see
        // `crate::cmd::config::profile::set_mount_param`'s module doc.
        ProfileVerb::Mount { verb: MountVerb::SetParam(cmd) } => {
            set_mount_param::run(cmd, write("vike-trader config profile mount set-param"))
        }
        // ONE stored mount's `max_leverage` column, the rest of the body kept, never above the
        // `policy.mount_leverage_max` row — see `crate::cmd::config::profile::set_mount_max_leverage`'s module doc.
        ProfileVerb::Mount { verb: MountVerb::SetMaxLeverage(cmd) } => set_mount_max_leverage::run(
            cmd,
            write("vike-trader config profile mount set-max-leverage"),
            ctx.mount_leverage_max,
        ),
        // ONE stored mount's `not_active_policy` column, the rest of the body kept — see
        // `crate::cmd::config::profile::set_mount_not_active_policy`'s module doc.
        ProfileVerb::Mount { verb: MountVerb::SetNotActivePolicy(cmd) } => {
            set_mount_not_active_policy::run(
                cmd,
                write("vike-trader config profile mount set-not-active-policy"),
            )
        }
    }
}

/// `config show`: read the stores, print.
fn run_show(cmd: ShowCommand, settings_dir: Option<&Path>) -> ExitCode {
    let args = match cmd.into_args() {
        Ok(a) => a,
        Err(msg) => return args::refuse("vike-trader config show", msg),
    };
    match execute(&args, settings_dir) {
        Ok(json) => {
            if let Some(text) = json {
                println!("{text}");
            }
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("vike-trader config show: {msg}");
            ExitCode::FAILURE
        }
    }
}

/// `config show --json`'s document, whole, for the support bundle's `config_show.json`: the same reads
/// `config show` makes. `Err` is the refusal `config show` would print.
pub(crate) fn show_json(settings_dir: Option<&Path>) -> Result<String, String> {
    execute(&Args { json: true, ..Args::default() }, settings_dir).map(Option::unwrap_or_default)
}

/// `config show`'s arguments, as `clap` reads them.
#[derive(clap::Args, Debug)]
#[command(about = "Every setting, its effective value, and WHERE that value came from")]
pub(crate) struct ShowCommand {
    #[arg(
        long,
        help = "one OBJECT carrying the settings directory, the per-file status, both row sets \
                and the loader's warnings"
    )]
    json: bool,
    #[arg(
        long,
        value_name = "SUBSTR",
        help = "case-insensitive substring match on the setting NAME/KEY or the reading \
                CRATE/file (so `--filter reconcile`, `--filter bridges/okx` and `--filter policy` \
                all work)"
    )]
    filter: Option<String>,
    #[arg(long, help = "only rows something actually configured — the \"what have I set?\" view")]
    changed_only: bool,
    #[arg(
        long,
        value_name = "files|env|all",
        help = "which half to print: files = the settings rows, env = the environment-variable \
                registry, all (the default) = both"
    )]
    section: Option<String>,
}

impl ShowCommand {
    fn into_args(self) -> Result<Args, String> {
        let section = match self.section.as_deref() {
            Some(s) => Section::parse(s)?,
            None => Section::default(),
        };
        Ok(Args { json: self.json, filter: self.filter, changed_only: self.changed_only, section })
    }
}

/// Read `config show`'s argv tail (the arguments after `config show`) through the plane's own
/// parser, so a test meets the grammar an operator does.
#[cfg(test)]
fn parse_args(argv: impl Iterator<Item = String>) -> Result<Args, args::Stop> {
    parse_config_verb!(argv, "show", cmd in Sub::Show(cmd), BIN)
}

/// The credential store's own status — **the store that ANSWERED**, not the file this command
/// could always name. Key COUNT only: never a name, never a value.
///
/// ⚠ **Every field describes ONE store** — the path, the presence bit and the loader's key count
/// are three facts about the settings database, so no two of them can describe different stores
/// and read as one confident answer.
struct StoreStatus {
    /// Which store answered — `vike_secrets::backend_in`'s per-RUN answer, asked ONCE in
    /// [`execute`] and carried here as DATA. Nothing below re-probes, so no printed cell can
    /// disagree with any other.
    backend: vike_secrets::StoreBackend,
    /// The store, as a path: the settings database — the only credential store — whether or not it
    /// exists. `None` only when no settings directory resolved at all.
    path: Option<PathBuf>,
    /// Whether that store is on disk. A `Backend::Database` is present by construction — the probe
    /// that produced it IS an `is_file` — and `Backend::Absent` is not.
    present: bool,
    /// How many keys the loader returned, i.e. how many the ANSWERING store holds.
    keys: usize,
}

impl StoreStatus {
    /// The FILE NAME the header's store row is labelled with — the file that answered: `vike.db` for a
    /// store not yet split, else `settings.db` (a split store, or the one `secrets init` creates).
    fn label(&self) -> &'static str {
        match self.path.as_deref().and_then(Path::file_name) {
            Some(name) if name == vike_secrets::DB_FILE => vike_secrets::DB_FILE,
            _ => vike_secrets::SETTINGS_DB_FILE,
        }
    }

    /// The machine word for WHICH KIND of store answered — the same vocabulary
    /// `vike-trader secrets ls --json`'s `kind` field prints, so a tool reading both surfaces is
    /// reading one fact.
    fn kind(&self) -> &'static str {
        match self.backend {
            vike_secrets::StoreBackend::Absent => "absent",
            vike_secrets::StoreBackend::Database(_) => "database",
        }
    }

    /// How the answering store is NAMED in a sentence: its resolved path when there is one, else
    /// the conventional `settings/<file>` shorthand the no-directory arm falls back to.
    fn named(&self) -> String {
        match &self.path {
            Some(p) => p.display().to_string(),
            None => vike_secrets::split_db_path_in(Path::new(
                vike_paths::state_path::PROJECT_SETTINGS_DIR,
            ))
            .display()
            .to_string(),
        }
    }
}

/// **The run profile's `[risk]` values, read off the PROFILE BODY plane, plus WHICH body the box
/// reads.**
///
/// ⚠ The carrier is still `vike_secrets::ProfileRiskSource` / `ProfileRiskRows`, deliberately:
/// those are pure DATA types with no store behind them, every renderer and every JSON field in this
/// file is already built on them, and rebuilding all of that to change where the rows come FROM
/// would be churn with no reader-visible benefit. What is new is [`Self::active`], and it is the
/// half that matters — on this plane a row can BIND.
struct RunProfileRows {
    /// The `[risk]` rows of every stored daemon profile's run part, or the store's own account of
    /// why there are none.
    source: vike_secrets::ProfileRiskSource,
    /// The name of the ACTIVE daemon profile, when one is selected. `Some` means the daemon builds
    /// its pre-trade ceilings from that body's run part (decision 0297), so the rows below are
    /// ENFORCEABLE and the block must say so; `None` means no run profile binds at all (decision
    /// 0111 left no file rung below the row).
    active: Option<String>,
}

/// The sentence a `profile create daemon` / `profile create recorder` report ends with:
/// what storing `name` as the box's ACTIVE `kind` profile did to the selection (`already` is the
/// one that was active). `unselected` is the kind's own sentence for a store that selected none.
fn crossing_line(
    kind: &str,
    unselected: &str,
    already: &Option<String>,
    name: &str,
    dry_run: bool,
) -> String {
    match already {
        Some(held) if held == name => {
            let was = if dry_run { "is" } else { "was" };
            format!(" `{name}` {was} already the active {kind} profile; its body is this one now.")
        }
        Some(held) => {
            let verb = if dry_run { "would REPOINT" } else { "REPOINTED" };
            format!(" This {verb} the box's {kind} profile from `{held}` to `{name}`.")
        }
        None => unselected.to_string(),
    }
}

#[cfg(test)]
mod tests;
