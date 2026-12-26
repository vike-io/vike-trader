//! `vike-trader config set <key> <value>` — **write ONE settings row**, and record it in the change
//! journal (`docs/decisions/0086`: settings live only in the database, and a write is one row).
//!
//! # What commissioned it, measured
//!
//! The change journal on a live box held, across two months, twenty-nine boot records and
//! twenty-eight venue mounts and **zero settings writes** — while the credential store's own backup
//! files proved it had changed at least eight times. The journal was never broken: the only
//! journalling settings writers an operator could reach were two `backend` sub-verbs, each writing
//! one fixed key. Every real change was made with an editor over ssh, which no software can see.
//! This verb is the missing writer, and the whole of it is a call to
//! `vike_config::write_setting_row` through `crate::cmd::settings_write` — the path
//! `backend connect` already proves works.
//!
//! It also answers the owner's standing complaint that an operator who must ssh in and hand-edit a
//! database is an operator who leaves.
//!
//! # The surface
//!
//! ```text
//! vike-trader config set <dotted.key> <value>
//! ```
//!
//! - The KEY is the dotted spelling `vike-trader config show` renders, and its first segment picks the
//!   settings SECTION (`policy.` / `config.` / `preferences.` / `flags.`). **There is deliberately
//!   no `--file` flag**: the key already names the section, and an operator-supplied destination
//!   is one of the things
//!   `docs/decisions/0036-credentials-are-read-only-from-the-cli-and-the-mcp-surface.md` names as
//!   re-deciding it from the top. That record's SUBJECT is the credential store and this verb
//!   touches none of it (see *The fence* below) — but the reason transfers whole.
//! - The VALUE is an ordinary command-line argument, and that is a decision rather than an
//!   oversight. The credential surface refuses a value in argv because argv is visible in `ps` to
//!   every user on the box, and a venue key read out of a process listing is a stolen key. A
//!   settings value is not secret — a notional ceiling, a log level, a bind address — so argv costs
//!   nothing there, and a settings verb that could not take one would be unscriptable. The property
//!   that keeps the two apart is mechanical rather than remembered: this verb REFUSES a
//!   credential-shaped key outright (`vike_config::refuse_credential_key`, the refusal every
//!   settings writer shares), so a value that would have needed hiding never reaches the command
//!   line in the first place.
//! - A `venue.<venue>[.<tier>].<field>` KEY is a different table entirely (`docs/decisions/0095`)
//!   and is validated against the DECLARED catalog, `vike_venues::venue_fields`, before the store is
//!   opened: an undeclared field, a field written at the wrong scope, or a value that fails the
//!   field's grammar is refused with nothing written. A venue field marked `secret` is refused on
//!   the command line outright — its value is taken from stdin (`-`) only — and every accepted write
//!   is journalled exactly as a settings-section write is.
//!
//! # The fence: this verb does not touch the credential store
//!
//! `docs/decisions/0036-credentials-are-read-only-from-the-cli-and-the-mcp-surface.md` is about the
//! credential store, and three mechanical facts put this verb outside it: it calls
//! `vike_config::write_setting_row`, never `save_credentials_to_store` (the gate that polices
//! credential writers detects one by those function NAMES); it writes settings ROWS and never a
//! credential or hub-key row; and the key it will accept is gated by
//! `vike_config::refuse_credential_key`, so a credential-shaped name is refused at the door. Three
//! of that record's rules are honoured anyway, because they were paid for: no operator-supplied
//! destination, one journal record per write, and no secret in argv.
//!
//! What it does NOT inherit is that record's MCP rule, which is credential-scoped. Whether a local
//! settings writer belongs on the agent surface is a separate question and the answer here is NO
//! for now: `vike_mcp` already advertises a `set_setting` tool, but that one is a
//! `CommandWire` aimed at a REMOTE node behind a mandatory preview token, and an agent editing the
//! box's own settings database with no node and no preview in front of it is new ground. It is not
//! advertised by this verb and adding it later is its own one-paragraph ruling.
//!
//! # No retype confirm, for any key (0086 point 7)
//!
//! ⚠ **This verb used to demand `--confirm <key>` for the policy risk ceilings and the live-arm /
//! safety-override flags, and the ceremony is DELETED — not merely made optional.** The owner's
//! ruling: *"confirmation over confirmation … `--confirm flags.tradehub_live` is a nightmare"*.
//! `--confirm` is a hard usage error now, naming itself as removed, rather than a silently accepted
//! no-op — a script that still passes it must be told, not let believe it did something.
//!
//! What guards a mistake instead: `vike_config::write_setting_row`'s own loader-backed bounds check
//! (run TWICE — the current store must already boot clean, and the candidate must too, resolving no
//! key but the one named), and the *old -> new* report this verb prints, which makes a fat-fingered
//! ceiling reversible by hand without reading anything.
//!
//! # What the operator is told afterwards
//!
//! **Every write is restart-to-apply.** That is true by construction: the only hot-apply path in
//! this tree is the daemon's own WIRE arm, and nothing in the tree watches the settings database for
//! a LOCAL write (`crates/vike-tradehub/src/tradehub_cli.rs`'s boot anchor states it outright).
//!
//! It also prints the key's READ verdict, from the same tables `config show` renders
//! (`vike_config::consumed::read_status`: `CONSUMPTION` for `config`/`preferences`/`flags`,
//! `POLICY_VERDICTS` for `policy`). A control over a key nothing reads is worse than no control — it
//! is positive confirmation that the operator has looked — and that failure is precisely what
//! `docs/decisions/0055-every-setting-is-editable-from-the-ui.md` names as a condition for
//! reopening itself. A ceiling the table admits nothing enforces (none today: `policy.leverage_max`
//! was the last, and is enforced since it narrows the run profile's leverage) is still WRITTEN,
//! exactly as before; the verdict line says plainly that it limits nothing.

use std::process::ExitCode;

use vike_config::consumed::ReadStatus;
use vike_config::write::RowReport;

use crate::cmd::args;
use crate::cmd::settings_write;
use crate::exit::{CliError, CommandResult};

/// Everything this verb needs from outside itself — the dispatcher's ONE boot walk and its ONE
/// clock read. `crate::cmd::secrets`' `Context` carries the argument for the shape.
#[derive(Clone, Copy)]
pub(crate) struct Context<'a> {
    /// The settings directory, as the boot resolved it — the destination, and the reason this verb
    /// needs no `--file`.
    pub settings_dir: Option<&'a std::path::Path>,
    /// That directory's `state` child, off the same walk: the change journal's home. `None`
    /// journals nothing and still writes.
    pub state_dir: Option<&'a std::path::Path>,
    /// The instant a journal record is stamped with, read once by the dispatcher because
    /// `vike_change_journal` reads no clock.
    pub now_ms: i64,
}

/// The parsed command line.
#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    key: String,
    value: String,
}
/// `config set`'s arguments, as `clap` reads them: two positionals and nothing else.
///
/// ⚠ The VALUE positional is taken RAW and is never split on `=`: `config set config.log_dir a=b`
/// is a legitimate value, and a value-splitting parser would silently write `a`.
///
/// ⚠ **`--` ends option parsing**, and everything after it is a positional verbatim. Without it a
/// settings VALUE cannot begin with `--` at all (`config set preferences.chart_style --dark` is an
/// unknown argument), and worse, a value spelled `--help` prints usage and exits 0 — so a scripted
/// `config set <key> "$VALUE"` whose variable happened to hold `--help` SUCCEEDED while changing
/// nothing. One `--`, the convention every shell and every operator already knows, fixes both; an
/// unknown flag BEFORE it is still refused by name.
///
/// ⚠ **`--confirm` is refused by NAME rather than silently ignored** (0086 point 7): a script that
/// still passes the removed flag must be told, not let believe it retyped anything.
#[derive(clap::Args, Debug)]
#[command(
    about = "Write ONE row into the settings database, and record it in the change journal",
    after_help = "There is no `--confirm` any more (docs/decisions/0086): a write needs no retyped \
                  key."
)]
pub(crate) struct SetCommand {
    #[arg(
        value_name = "KEY / VALUE",
        help = "KEY: the dotted key `vike-trader config show` renders (policy.* | config.* | \
                preferences.* | flags.* | venue.<venue>[.<tier>].<field>) — its first segment \
                picks the section, or `venue` routes to the declared venue-settings catalog. \
                VALUE: the new value, parsed as TOML when it is one (250, true, \"text\") and \
                taken as a string otherwise. Never a credential: a secret-shaped key is refused, \
                and `vike-trader secrets set` is the surface that writes those (stdin, never argv). \
                `-` reads the value from stdin — REQUIRED for a secret venue field \
                (`venue.polymarket.socks_proxy`). `--` ends options: everything after it is a \
                positional, verbatim — use it for a value that begins with `--` (`config set \
                preferences.x -- --dark`)"
    )]
    positionals: Vec<String>,
    // ⚠ Removed (0086 point 7): refused BY NAME, with or without a value.
    #[arg(long, hide = true, num_args = 0..=1)]
    confirm: Option<Option<String>>,
}

impl SetCommand {
    fn into_args(self) -> Result<Args, String> {
        if self.confirm.is_some() {
            return Err(
                "--confirm was removed (docs/decisions/0086): `config set` writes one row \
                        with no retype — there is nothing left to confirm"
                    .to_string(),
            );
        }
        let mut positionals = self.positionals;
        match positionals.len() {
            0 => return Err("a KEY is required (the dotted key `config show` renders)".to_string()),
            1 => return Err(missing_value_message(&positionals[0])),
            2 => {}
            _ => {
                return Err(format!(
                    "exactly ONE key and ONE value (got {}) — quote a value containing spaces",
                    positionals.len()
                ));
            }
        }
        let value = positionals.pop().expect("two positionals");
        let key = positionals.pop().expect("two positionals");
        Ok(Args { key, value })
    }
}

/// Entry point: gate, write, report. `cmd` is everything after `config set`, parsed.
pub(crate) fn run(cmd: SetCommand, ctx: Context<'_>) -> ExitCode {
    let parsed = match cmd.into_args() {
        Ok(a) => a,
        Err(msg) => return args::refuse("vike-trader config set", msg),
    };
    match execute(&parsed, &ctx) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("vike-trader config set: {}", e.message);
            e.exit.into()
        }
    }
}

/// Read `config set`'s argv tail (the arguments after `config set`) through the plane's own
/// parser, so a test meets the grammar an operator does.
#[cfg(test)]
fn parse(argv: impl Iterator<Item = String>) -> Result<Args, args::Stop> {
    use super::Sub;
    parse_config_verb!(argv, "set", cmd in Sub::Set(cmd), "vike-trader config set")
}

/// The one-positional refusal — **and the reason it is a function rather than a `format!`**.
///
/// The old wording echoed the operator's token VERBATIM, twice, to stderr. `KEY=VALUE` is the
/// `.env`-file habit that produces a one-positional command line, so
/// `vike-trader config set BINANCE_LIVE_API_KEY=sk_live_…` printed the credential in full on the
/// stream CI logs and every service manager capture — the exact defect 0036's 2026-09-13 narrowing
/// amendment records ("a refusal that echoed a dash-leading token"), and the rule
/// `crate::cmd::secrets`' `ARGV_VALUE_REFUSAL` arm spends thirty lines of comment on: **a refusal
/// quotes nothing an operator typed** once the token might be a secret.
///
/// So the token is tested BOTH whole and pre-`=` (the `KEY=VALUE` slip puts the shape on the left
/// of the sign), and on a match nothing is quoted at all. `args::finish` prints
/// `SET_USAGE` beneath either message, which is where an operator who merely mistyped reads the
/// spelling. The `config show --filter` pointer stays for an ordinary key, which is the only case
/// it helps.
fn missing_value_message(token: &str) -> String {
    let head = token.split_once('=').map(|(k, _)| k).unwrap_or(token);
    if vike_config::is_secret_key(token) || vike_config::is_secret_key(head) {
        return "that looks like a credential, and this verb neither writes one nor repeats one \
                back. Credentials live in the store, not in the settings database: `vike-trader \
                secrets set <KEY>` is the writer and it takes the value on stdin, never on the \
                command line. (If it was a settings key, `vike-trader config show` prints every key \
                this verb takes.)"
            .to_string();
    }
    format!(
        "a VALUE is required — `config set {token} <value>`. To READ a key instead, run \
         `vike-trader config show --filter {token}`"
    )
}

/// Gate, write, report.
fn execute(args: &Args, ctx: &Context<'_>) -> CommandResult<()> {
    let key = args.key.trim();
    // ⚠ **VENUE SETTINGS ARE ROWS, so they branch BEFORE the section grammar** — `vike_config::
    // Config` carries `#[serde(deny_unknown_fields)]` and has no `venue` field, so no section can
    // spell one of these. `venue_write` validates against `vike_venues::venue_fields` and journals.
    if vike_secrets::venue_setting::parse_venue_setting_key(key).is_some() {
        for line in venue_write(args, ctx, &mut std::io::stdin().lock())? {
            println!("{line}");
        }
        return Ok(());
    }
    settings_write::refuse_a_secret_key(key)?;

    let report = settings_write::set_setting_journalled(
        &settings_write::Context {
            settings_dir: ctx.settings_dir,
            state_dir: ctx.state_dir,
            now_ms: ctx.now_ms,
            surface: "vike-trader config set",
        },
        key,
        &args.value,
    )?;
    for line in report_lines(&report) {
        println!("{line}");
    }
    Ok(())
}

/// What an accepted write prints — PURE, so the wording is unit-tested rather than eyeballed.
///
/// Three things, in the order an operator needs them: WHAT landed, with the previous value (so a
/// mistake is visible immediately and reversible by hand); that it is restart-to-apply; and whether
/// anything READS it.
fn report_lines(report: &RowReport) -> Vec<String> {
    let was = match &report.old_value {
        Some(old) => format!("was {old}"),
        None => "no previous value in the store".to_string(),
    };
    vec![
        format!("{} = {}  ({was})", report.key, report.new_value),
        "not live: the RUNNING process keeps its boot-time value — restart it for this to take \
         effect. A running tradehub can take only the two log-level preferences live, with the \
         `set-setting` word of the `vike-trader trade` REPL."
            .to_string(),
        read_verdict(&report.key),
    ]
}

/// The key's READ verdict, from the tables `config show` renders (`vike_config::consumed::read_status`).
///
/// ⚠ **A `policy.*` key gets a verdict of its own, and the generic "no verdict" line was the
/// defect.** `vike_config::CONSUMPTION` carries no policy row, so this answered the same non-answer
/// for every policy key — including `policy.leverage_max`, then the tree's one ceiling nothing
/// enforced (the fact lived only in `crates/vike-config/tests/policy_is_consumed.rs`, which a
/// shipped command cannot read). A risk ceiling the operator has just written, answered with "no
/// verdict", reads as "this is wired" when it is not —
/// `docs/decisions/0055-every-setting-is-editable-from-the-ui.md`'s second reopening condition
/// exactly: a control given while the operator now believes they have looked.
/// `vike_config::consumed::POLICY_VERDICTS` ships the answer, so it is printed here.
///
/// A key NO table carries is `UNKNOWN`, never borrowed as "read": the write above it succeeded, and
/// the gap is in the tables.
fn read_verdict(key: &str) -> String {
    render_verdict(key, vike_config::consumed::read_status(key))
}

/// [`read_verdict`]'s wording for one [`ReadStatus`] — split out so the rendering of an admitted
/// unenforced CEILING stays under test while no shipped row is one.
fn render_verdict(key: &str, status: ReadStatus) -> String {
    let ceiling = key.starts_with("policy.");
    match status {
        // A ceiling nothing enforces: "reads" is the wrong verb — the operator believes a LIMIT is
        // armed — so the verdict leads (it begins "NOTHING ENFORCES THIS CEILING").
        ReadStatus::Unread { verdict, why } if ceiling => format!("⚠ {verdict} {why}"),
        ReadStatus::Unread { verdict, why } => format!(
            "⚠ NOTHING READS THIS KEY, so the value above changes no behaviour. {verdict} {why}"
        ),
        ReadStatus::Read { binary: Some(bin) } => {
            format!("read by: {bin} — a box not running that binary is unaffected by this key")
        }
        ReadStatus::Read { binary: None } if ceiling => "read by: enforced — \
             `crates/vike-config/tests/policy_is_consumed.rs`'s `POLICY_CONSUMERS` names the code \
             that applies each ceiling, and its gate opens the file to look."
            .to_string(),
        ReadStatus::Read { binary: None } => {
            "read by: a library, so every binary that links it honours this key".to_string()
        }
        ReadStatus::Unknown => format!(
            "read by: UNKNOWN — no consumption table carries `{key}`, so nothing says whether \
             anything reads it. The write above succeeded; the gap is in the tables \
             (`vike_config::consumed`), not in your value."
        ),
    }
}

/// **Write ONE `venue_setting` row** — the branch [`execute`] takes for a `venue.*` key — and return
/// the lines to print.
///
/// The key must name a field `vike_venues::venue_fields` DECLARES, at the scope it declares (a
/// tier-scoped field needs a tier segment, a machine-scoped one must not have one), and the value
/// must satisfy the field's grammar — all checked BEFORE the store is opened, so a refused write
/// touches nothing. That closes the hole this function's previous doc recorded: a mistyped tier
/// (`venue.ibkr.demoo.backend`) used to parse as a machine-scoped field `DEMOO.BACKEND` and be stored
/// for nothing to read.
///
/// A SECRET field takes its value from stdin only — the value argument must be `-` — and nothing
/// here, in the journal or in `config show` ever prints it.
///
/// Journalled through `vike_secrets::set_venue_setting_in`, the same change journal every
/// other settings write lands in (decision 0086).
fn venue_write(
    args: &Args,
    ctx: &Context<'_>,
    stdin: &mut dyn std::io::BufRead,
) -> CommandResult<Vec<String>> {
    let key = args.key.trim();
    let Some((venue, tier, field)) = vike_secrets::venue_setting::parse_venue_setting_key(key)
    else {
        return Err(CliError::usage(format!("`{key}` is not a venue key")));
    };
    let Some(declared) = vike_venues::venue_fields::venue_field(&venue, &field) else {
        let known: Vec<String> =
            vike_venues::venue_fields::fields_of(&venue).map(declared_key).collect();
        return Err(CliError::usage(format!(
            "`{key}` is not a declared field, so nothing would read it and nothing was written. \
             {venue}'s declared fields: {}. If you meant a CREDENTIAL, `vike-trader secrets set <KEY>` \
             is the writer (stdin, never argv). `vike-trader config show` lists every venue field.",
            if known.is_empty() { "none".to_string() } else { known.join(", ") }
        )));
    };
    match (declared.tier_scoped, tier) {
        (true, None) | (false, Some(_)) => {
            return Err(CliError::usage(format!(
                "`{key}` is written as `{}` — nothing was written.",
                declared_key(declared)
            )));
        }
        _ => {}
    }
    let value = if args.value == "-" {
        let mut line = String::new();
        stdin.read_line(&mut line).map_err(|e| CliError::failed(format!("reading stdin: {e}")))?;
        line.trim_end_matches(['\n', '\r']).to_string()
    } else if declared.secret {
        return Err(CliError::usage(format!(
            "`{key}` holds a secret, so it is never taken from the command line (the value you \
             typed was not used and is not repeated here). Pass `-` and write the value on stdin: \
             `vike-trader config set {key} -`"
        )));
    } else {
        args.value.clone()
    };
    // The grammar validates the TRIMMED value (`VenueFieldGrammar::check`), so the row stores that value:
    // a padded argument or a piped line's trailing spaces / `\r\n` must not be recorded as part of
    // it (the row, the journal record and the next write's `(was …)` all carry what is stored).
    let value = value.trim().to_string();
    declared
        .grammar
        .check(&value)
        .map_err(|why| CliError::usage(format!("`{key}`: {why} — nothing was written")))?;

    let Some(dir) = ctx.settings_dir else {
        return Err(CliError::failed(format!(
            "no settings directory resolved, so {key} cannot be written — `cd` into the project, or \
             name one with $VIKE_SETTINGS_DIR"
        )));
    };
    let db = vike_secrets::db_path_in(dir);
    if !db.is_file() {
        return Err(CliError::failed(format!(
            "this box has no settings database, so it holds no venue settings — {} does not \
             exist. `vike-trader secrets init` is what creates it; then this command writes the \
             value as a row.",
            db.display()
        )));
    }
    let journal = vike_secrets::ChangeStamp {
        actor: vike_change_journal::ChangeActor::cli("vike-trader"),
        process: vike_change_journal::ChangeProcess::current(env!("CARGO_PKG_VERSION")),
        now_ms: ctx.now_ms,
    };
    // ⚠ Both arms of `set_venue_setting_in` carry a journal outcome now, not only the
    // Ok one — a REFUSED write whose own refusal also failed to journal must say so too, the same
    // two-outcome shape `crate::cmd::settings_write::set_setting_journalled_within` prints for the
    // settings-row case (that module's `record` closure), mirrored here because a `src/cmd/` file,
    // unlike `vike-secrets`, may print.
    let (previous, journal_error) = match vike_secrets::set_venue_setting_in(
        dir,
        &venue,
        tier,
        &field,
        &value,
        declared.secret,
        journal,
    ) {
        Ok(ok) => ok,
        Err(refusal) => {
            let (e, journal_error) = *refusal;
            if let Some(je) = journal_error {
                eprintln!(
                    "vike-trader config set: ⚠ nothing was written, and the change journal could not \
                     record the refusal of {key} either: {je}"
                );
            }
            return Err(CliError::failed(e.to_string()));
        }
    };
    if let Some(e) = journal_error {
        eprintln!(
            "vike-trader config set: ⚠ {key} WAS written, but the change journal could not record it: {e}"
        );
    }
    let shown = |v: &str| if declared.secret { "<set>".to_string() } else { v.to_string() };
    Ok(vec![
        match &previous {
            Some(old) => format!("{key} = {} (was {})", shown(&value), shown(old)),
            None => format!("{key} = {} (new row)", shown(&value)),
        },
        format!("  in: {}", db.display()),
        format!("  what it does: {}", declared.doc),
        "  not live: a RUNNING process keeps what it booted with — restart it for this to take effect"
            .to_string(),
    ])
}

/// The spelling an operator types for a declared field: `venue.<v>.<field>` or
/// `venue.<v>.<paper|demo|live>.<field>`.
fn declared_key(f: &vike_venues::venue_fields::VenueField) -> String {
    if f.tier_scoped {
        format!("venue.{}.<paper|demo|live>.{}", f.venue, f.field.operator_spelling())
    } else {
        vike_secrets::venue_setting::venue_setting_key(f.venue, None, &f.field)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit::Exit;

    fn parsed(argv: &[&str]) -> Result<Args, args::Stop> {
        parse(argv.iter().map(|s| (*s).to_string()))
    }

    #[test]
    fn a_key_and_a_value_parse_in_order() {
        let a = parsed(&["config.tradehub_addr", "127.0.0.1:17879"]).unwrap();
        assert_eq!(a.key, "config.tradehub_addr");
        assert_eq!(a.value, "127.0.0.1:17879");
        assert!(parsed(&["--help"]).unwrap_err().is_help());
    }

    /// **`--confirm` is refused BY NAME, never silently accepted.**
    #[test]
    fn a_confirm_flag_is_refused_as_removed() {
        for argv in [
            &["policy.order_value_max", "3", "--confirm", "policy.order_value_max"][..],
            &["policy.order_value_max", "3", "--confirm=policy.order_value_max"][..],
        ] {
            let err = parsed(argv).unwrap_err();
            assert!(err.contains("removed"), "{argv:?}: {err}");
            assert!(err.contains("0086"), "{argv:?}: {err}");
        }
    }

    /// ⚠ The VALUE is never re-split on `=`. This is the assertion that goes red the day somebody
    /// routes these positionals through the shared flag iterator.
    #[test]
    fn a_value_containing_an_equals_sign_survives_whole() {
        let a = parsed(&["config.log_dir", "a=b=c"]).unwrap();
        assert_eq!(a.value, "a=b=c");
    }

    #[test]
    fn a_missing_value_and_a_third_positional_are_both_refused_by_name() {
        let err = parsed(&["config.log_dir"]).unwrap_err();
        assert!(err.contains("VALUE"), "{err}");
        assert!(err.contains("config show"), "it must point at the READ verb: {err}");
        assert!(parsed(&[]).unwrap_err().contains("KEY"));
        let err = parsed(&["a.b", "one", "two"]).unwrap_err();
        assert!(err.contains("ONE key and ONE value"), "{err}");
        assert!(parsed(&["a.b", "c", "--nope"]).unwrap_err().contains("--nope"));
    }

    /// **THE REFUSAL MAY NOT REPEAT A CREDENTIAL BACK.**
    #[test]
    fn a_missing_value_never_echoes_a_credential_shaped_token() {
        for argv in ["BINANCE_LIVE_API_KEY=sk_live_deadbeef", "ACME_API_SECRET", "config.bot_token"]
        {
            let err = parsed(&[argv]).unwrap_err();
            assert_eq!(
                &*err,
                "vike-trader config set: that looks like a credential, and this verb neither writes \
                 one nor repeats one back. Credentials live in the store, not in the settings \
                 database: `vike-trader secrets set <KEY>` is the writer and it takes the value on \
                 stdin, never on the command line. (If it was a settings key, `vike-trader config \
                 show` prints every key this verb takes.)\n",
                "{argv}: the credential sentence, which quotes no token back"
            );
            // secret-absent: the planted credential value is never repeated
            assert!(!err.contains("sk_live_deadbeef"), "THE VALUE was echoed back: {err}");
            assert!(err.contains("secrets set"), "it must name the credential writer: {err}");
            assert!(err.contains("stdin"), "…and the channel a credential arrives on: {err}");
        }
        let err = parsed(&["config.log_dir"]).unwrap_err();
        assert!(err.contains("config.log_dir"), "{err}");
    }

    /// ⚠ `--` ends option parsing.
    #[test]
    fn a_double_dash_ends_option_parsing_so_a_value_may_begin_with_dashes() {
        let a = parsed(&["preferences.chart_style", "--", "--dark"]).unwrap();
        assert_eq!(a.key, "preferences.chart_style");
        assert_eq!(a.value, "--dark");

        let a = parsed(&["--", "policy.order_value_max", "--help"]).unwrap();
        assert_eq!(a.value, "--help", "a VALUE spelled --help must be written, not print usage");

        assert!(parsed(&["--file", "/tmp/x", "a.b", "c"]).unwrap_err().contains("--file"));
    }

    /// **The credential fence, asserted at the verb.**
    #[test]
    fn a_secret_shaped_key_is_refused_and_names_both_ways_out() {
        for key in
            ["config.bot_token", "preferences.client_secret", "flags.api_key", "config.no_such_key"]
        {
            let e = settings_write::refuse_a_secret_key(key)
                .expect_err("a credential-shaped key must be refused");
            assert_eq!(e.exit, Exit::Usage, "{key}");
            assert!(e.message.contains("secrets set"), "{}", e.message);
            assert!(
                e.message.contains("stdin"),
                "it must say how a credential arrives: {}",
                e.message
            );
            assert!(
                e.message.contains("config show"),
                "a mistyped SETTINGS key must not be routed into the credential store: {}",
                e.message
            );
        }
        for key in ["config.tradehub_addr", "policy.order_value_max", "flags.reconcile"] {
            settings_write::refuse_a_secret_key(key).expect("an ordinary settings key must pass");
        }
    }

    /// The success report says what landed and names the previous value — which is what makes a
    /// fat-fingered ceiling reversible by hand.
    #[test]
    fn the_report_states_the_old_value_and_that_nothing_is_live() {
        let r = RowReport {
            key: "policy.order_value_max".to_string(),
            old_value: Some("250".to_string()),
            new_value: "500".to_string(),
        };
        let text = report_lines(&r).join("\n");
        assert!(text.contains("was 250"), "{text}");
        assert!(text.contains("500"), "{text}");
        assert!(text.contains("restart"), "the operator must learn it is not live: {text}");

        let r = RowReport {
            key: "config.log_dir".to_string(),
            old_value: None,
            new_value: "\"/tmp/x\"".to_string(),
        };
        assert!(report_lines(&r).join("\n").contains("no previous value"));
    }

    /// The READ verdict is the same tables `config show` renders: an ENFORCED ceiling gets a line
    /// naming the gate that holds it, the ceiling NOTHING enforces says so plainly, and a key no
    /// table carries is `UNKNOWN` rather than borrowing anyone's "read".
    #[test]
    fn the_read_verdict_follows_the_consumption_tables_and_names_an_unenforced_ceiling() {
        let line = read_verdict("policy.order_value_max");
        assert!(line.contains("enforced"), "an enforced ceiling is told it is enforced: {line}");
        assert!(!line.contains("no verdict"), "the generic non-answer is gone: {line}");
        assert!(
            line.contains("crates/vike-config/tests/policy_is_consumed.rs"),
            "it must name where the question IS answered: {line}"
        );

        // The leverage ceiling is enforced now (it narrows the run profile's leverage at the mount),
        // so it is told so, like its siblings.
        let line = read_verdict("policy.leverage_max");
        assert!(line.contains("enforced"), "{line}");
        assert!(!line.contains("NOTHING ENFORCES"), "{line}");

        // A ceiling the shipped table ADMITS nothing enforces (none today): the write succeeds
        // exactly as before, and the line says plainly that it limits nothing — and where the
        // concept is enforced instead. Held on a planted status, since no shipped row is one.
        let line = render_verdict(
            "policy.max_planted",
            ReadStatus::Unread {
                verdict: vike_config::consumed::UNENFORCED_POLICY_VERDICT,
                why: "the run profile enforces it instead (`risk.max_planted`)",
            },
        );
        assert!(line.contains("NOTHING ENFORCES THIS CEILING"), "{line}");
        assert!(line.contains("limits nothing"), "{line}");
        assert!(line.contains("risk.max_planted"), "it must point at what enforces it: {line}");
        assert!(!line.contains("no verdict"), "{line}");

        let key = "config.tradehub_addr";
        let line = read_verdict(key);
        match vike_config::consumed::read_status(key) {
            ReadStatus::Unread { .. } => assert!(line.contains("NOTHING READS"), "{line}"),
            ReadStatus::Read { .. } => assert!(line.contains("read by"), "{line}"),
            ReadStatus::Unknown => panic!("a config key carries a consumption row"),
        }

        let line = read_verdict("config.no_such_key");
        assert!(line.contains("UNKNOWN"), "an unknown key may not read as read: {line}");
        assert!(!line.contains("read by: a library"), "{line}");
    }

    fn store() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        vike_secrets::plant_settings_rows(d.path(), &vike_secrets::StoredSettings::default())
            .unwrap();
        d
    }

    fn venue_rows(d: &std::path::Path) -> Vec<vike_secrets::VenueSettingRow> {
        match vike_secrets::read_settings_in(d).unwrap() {
            vike_secrets::SettingsSource::Rows { rows, .. } => rows.venue,
            other => panic!("{other}"),
        }
    }

    fn set(d: &std::path::Path, key: &str, value: &str, stdin: &str) -> CommandResult<Vec<String>> {
        let args = Args { key: key.to_string(), value: value.to_string() };
        let ctx = Context { settings_dir: Some(d), state_dir: Some(&d.join("state")), now_ms: 1 };
        venue_write(&args, &ctx, &mut stdin.as_bytes())
    }

    /// Review Focus 4.
    #[test]
    fn an_undeclared_venue_field_is_refused_and_nothing_is_written() {
        let d = store();
        for key in [
            "venue.polymarket.proxy_hots",
            "venue.ibkr.demoo.backend",
            "venue.binanse.demo.backend",
            "venue.binance.mainnet",
        ] {
            let e = set(d.path(), key, "x", "").expect_err(key);
            assert_eq!(e.exit, crate::exit::Exit::Usage, "{key}");
            assert!(
                e.message.contains("config show"),
                "it must point at the declared list: {}",
                e.message
            );
        }
        assert!(venue_rows(d.path()).is_empty(), "a refused key wrote a row");
    }

    #[test]
    fn a_field_written_at_the_wrong_scope_or_grammar_is_refused() {
        let d = store();
        let e = set(d.path(), "venue.ibkr.backend", "cpapi", "").unwrap_err();
        assert!(e.message.contains("venue.ibkr.<paper|demo|live>.backend"), "{}", e.message);
        let e = set(d.path(), "venue.polymarket.demo.proxy_host", "h", "").unwrap_err();
        assert!(e.message.contains("venue.polymarket.proxy_host"), "{}", e.message);
        let e = set(d.path(), "venue.polymarket.proxy_port", "ten", "").unwrap_err();
        assert!(e.message.contains("a whole number"), "{}", e.message);
        assert!(venue_rows(d.path()).is_empty());
    }

    #[test]
    fn a_declared_field_is_written_in_the_store_spelling() {
        let d = store();
        set(d.path(), "venue.ibkr.demo.backend", "cpapi", "").unwrap();
        assert_eq!(
            venue_rows(d.path()),
            vec![vike_secrets::VenueSettingRow {
                venue: "ibkr".to_string(),
                tier: Some(vike_model::AccountTier::Demo),
                field: "BACKEND".to_string(),
                value: "cpapi".to_string(),
            }]
        );
        // The same field typed upper-case is the same name, so the same row.
        set(d.path(), "venue.ibkr.demo.BACKEND", "socket", "").unwrap();
        let rows = venue_rows(d.path());
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!((rows[0].field.as_str(), rows[0].value.as_str()), ("BACKEND", "socket"));
    }

    /// **The row stores the value the grammar CHECKED.** `VenueFieldGrammar::check` validates the
    /// trimmed value, so a padded argument (`" 1 "`) or a piped line with trailing spaces and a
    /// `\r\n` passed the check and was stored with the padding: the row, its change-journal record,
    /// `config show` and the `(was …)` of the next write all carried whitespace the operator never
    /// meant. Every reader trims, so behaviour never changed — only what was recorded.
    #[test]
    fn the_stored_value_is_the_value_the_grammar_checked() {
        let d = store();
        set(d.path(), "venue.ibkr.demo.extended_hours", " 1 ", "").unwrap();
        let report =
            set(d.path(), "venue.ibkr.paper.extended_hours", "-", "0 \r\n").unwrap().join("\n");
        assert!(report.contains("venue.ibkr.paper.extended_hours = 0 (new row)"), "{report}");
        let stored = |tier: &str| {
            venue_rows(d.path())
                .into_iter()
                .find(|r| r.tier.map(vike_model::AccountTier::as_str) == Some(tier))
                .map(|r| r.value)
        };
        assert_eq!(stored("demo").as_deref(), Some("1"));
        assert_eq!(stored("paper").as_deref(), Some("0"));
        // …and a rewrite reports the previous value without the padding too.
        let report = set(d.path(), "venue.ibkr.demo.extended_hours", "0", "").unwrap().join("\n");
        assert!(report.contains("= 0 (was 1)"), "{report}");
    }

    /// Review Focus 5.
    #[test]
    fn a_secret_venue_field_is_never_echoed() {
        let d = store();
        let e = set(d.path(), "venue.polymarket.socks_proxy", "socks5h://u:hunter2@h:1", "")
            .unwrap_err();
        assert_eq!(e.exit, crate::exit::Exit::Usage);
        // secret-absent: the proxy password the test planted is never echoed
        assert!(!e.message.contains("hunter2"), "{}", e.message);
        assert!(
            e.message.contains(" -"),
            "it must say how to pass the value on stdin: {}",
            e.message
        );
        assert!(venue_rows(d.path()).is_empty());

        let lines = set(d.path(), "venue.polymarket.socks_proxy", "-", "socks5h://u:hunter2@h:1\n")
            .unwrap();
        let printed = lines.join("\n");
        assert!(!printed.contains("hunter2"), "{printed}");
        assert!(printed.contains("<set>"), "{printed}");
        // A secret field's row holds `vike_secrets::IN_KEYS` on a split store: read it as a venue client does.
        let venues = vike_secrets::venue_setting::load_venue_settings(d.path()).unwrap();
        assert_eq!(
            venues["polymarket"].get(
                vike_secrets::venue_setting::SettingTier::Any,
                &vike_venues::venue_fields::SOCKS_PROXY
            ),
            Some("socks5h://u:hunter2@h:1"),
            "the value is stored"
        );
        let mut journal = String::new();
        for e in std::fs::read_dir(d.path().join("state").join("changes")).unwrap().flatten() {
            journal.push_str(&std::fs::read_to_string(e.path()).unwrap());
        }
        assert!(journal.contains("venue.polymarket.socks_proxy") && !journal.contains("hunter2"));
    }

    #[test]
    fn a_venue_write_is_journalled() {
        let d = store();
        set(d.path(), "venue.polymarket.proxy_port", "11080", "").unwrap();
        let mut journal = String::new();
        for e in std::fs::read_dir(d.path().join("state").join("changes")).unwrap().flatten() {
            journal.push_str(&std::fs::read_to_string(e.path()).unwrap());
        }
        assert!(journal.contains("set_setting") && journal.contains("venue.polymarket.proxy_port"));
        assert!(journal.contains("11080") && journal.contains("pending_restart"), "{journal}");
    }
}
