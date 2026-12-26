//! `vike-trader support bundle` — ONE masked zip of this box's evidence, for the user to send to support
//! (decision 0306, step 4): the CLI door of [`vike_support`], on the server and on a PC.
//!
//! # What goes in
//!
//! The shape follows the box. A `config.journal_dir` row makes it the SERVER's bundle: the journal's
//! segments and its latest snapshot, and `processes.txt` (vike's own processes and sockets). Without one it
//! is a PC's. Both take every program's log lines of the window, the MCP agent transcript, the active run
//! row (`vike_support::active_run_profile`), the masked environment this process was started with (and
//! this box's host name read from the kernel, `vike_support::os_host_name`: bash exports no `HOSTNAME`,
//! and every journald line carries it), and
//! three parts made IN THIS PROCESS by this binary's own verbs, never a child process:
//! - `config_show.json`: `config show --json`;
//! - `config_check.json`: `config check --json`;
//! - `health.json`: `trade health --json` against `config.node_addr`, as seen from this box. A node that
//!   does not answer is a FAIL row like any other; a box with no node address or no device key gets a part
//!   saying why, never a failed bundle.
//!
//! On the server, two more, best effort (decision 0306, verdict 2), each saying why when it could not be
//! taken: `journal_slice.txt`, the journald lines of the window under coreutils' `timeout` (the
//! supervisor's and every daemon's stderr, where an OOM kill or a restart loop shows when a hub's own log
//! cannot: `journalctl --user -u vike.service`, then the system units `vike-*` without the IBKR gateway
//! units, whose lines carry its login), and `vikectl_status.txt`, the files `vikectl status` prints read
//! directly, since `vikectl` is a vike tool and this process spawns none (`supervisor_status`).
//!
//! Every value of this box's credential store, read here through the boot's one handle
//! (`store_secret_values`: only a binary reads the store, and `vike_support` receives the values), is masked
//! wherever it appears, name or none in front of it; the values are never logged or printed.
//!
//! ⚠ The logs are `<project>/settings/state/logs`, the directory every daemon writes to, and NOT
//! `$VIKE_LOG_DIR`: this shell's environment is not the daemons' (a unit may not set the variable), so
//! honouring it here would take the CLI's own logs and miss every hub's.
//!
//! # What it prints
//!
//! The file list with every size (`vike_support::Plan::listing`) BEFORE it packs, then the path, the size
//! and `vike_support::SEND_HINT`. Over the cap it writes NOTHING, says what to leave out and exits on
//! [`Exit::Refused`]. `--json` puts one object on stdout (`path`, `bytes`, `files`) and the list and the hint
//! on stderr. It never sends anything: the user sends the file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use vike_client::hubkeys::HubKeyring;
use vike_hub_protocol::auth::HubKeys;
use vike_model::secret::Secret;
use vike_paths::state_path::{LOGS_SUBDIR, PROJECT_BIN_DIR, SUPPORT_SUBDIR, TRACE_SUBDIR};
use vike_support::{DEFAULT_SINCE, Options, Part, SEND_HINT, SupportBuild, SupportError};
use vike_utility::bytes::iec_bytes;
use vike_venues::venue_fields::venue_field;

use crate::cmd::args;
use crate::cmd::config::check::DirOrigin;
use crate::exit::Exit;

/// The program name this verb is read under.
const BIN: &str = "vike-trader support";

#[derive(clap::Parser, Debug)]
#[command(
    about = "Collect this box's evidence into ONE zip for support (bundle), masked except the server's raw \
             journal; it sends nothing",
    after_help = "Send the file in Discord to support, in your private channel \
                  (https://discord.gg/CYCKqRbPW), never in an open channel: the journal shows your \
                  strategy."
)]
struct Cli {
    #[command(subcommand)]
    sub: Sub,
}

#[derive(clap::Subcommand, Debug)]
enum Sub {
    /// Collect the last hours of this box into ONE zip under 19 MiB: every program's log lines, the
    /// settings (`config show`, `config check`), the health of the node as seen from here, the active
    /// run profile, the environment and the agent (MCP) transcript, with secrets, addresses and account
    /// ids masked; on the server also the journal, vike's own processes, the journald lines of the
    /// window and `vikectl status`. The server's journal segments are NOT masked (binary; they show
    /// your strategy, and --without journal leaves them out). It prints
    /// the file list first, then writes
    /// <project>/settings/state/support/support-<UTC>.zip, or refuses over the cap and says what to
    /// leave out.
    Bundle(BundleArgs),
}

#[derive(clap::Args, Debug)]
struct BundleArgs {
    #[arg(
        long,
        value_name = "DUR",
        value_parser = vike_support::parse_since,
        help = "how far back the evidence reaches: a vike interval (30s, 15m, 2h, 1d) [default: 2h]"
    )]
    since: Option<Duration>,
    #[arg(
        long,
        value_name = "PART",
        value_parser = ["journal"],
        help = "leave a part out: journal (the journal, its snapshot and the agent transcript, which \
                show your strategy)"
    )]
    without: Option<String>,
    #[arg(long, value_name = "TEXT", help = "your own words about what went wrong, as note.txt")]
    note: Option<String>,
    #[arg(
        long,
        help = "keep IP addresses, host names and venue account ids, which are masked by default; \
                secrets are masked either way"
    )]
    keep_addresses: bool,
    #[arg(
        long,
        value_name = "DIR",
        help = "where the zip is written [default: <project>/settings/state/support]"
    )]
    out: Option<PathBuf>,
    #[arg(long, help = "one JSON object on stdout (path, bytes, files); the list goes to stderr")]
    json: bool,
}

/// What this verb takes from the dispatcher's one boot and its one clock read: a `src/cmd/` file reads no
/// environment, no setting and no clock of its own.
pub(crate) struct Context<'a> {
    pub(crate) now_ms: i64,
    pub(crate) settings_dir: Option<&'a Path>,
    pub(crate) origin: DirOrigin,
    pub(crate) state_dir: Option<&'a Path>,
    pub(crate) project_root: Option<&'a Path>,
    /// `config.journal_dir`: `Some` makes this the server's bundle.
    pub(crate) journal_dir: Option<&'a Path>,
    pub(crate) log_file_level: &'a str,
    /// The environment the boot swept; the library masks it.
    pub(crate) env: &'a HashMap<String, String>,
    pub(crate) scope: vike_secrets::CredentialScope,
    /// The boot's one store handle: every credential value it reads is masked wherever it appears.
    pub(crate) store: &'a vike_secrets::CredentialStore,
    pub(crate) keys: &'a HubKeyring,
    pub(crate) datahub_addr: Option<&'a str>,
    pub(crate) datahub_keys: &'a dyn Fn() -> Option<HubKeys>,
}

/// This verb as a `clap` command, for the help before the boot and the published reference.
pub(crate) fn command() -> clap::Command {
    args::command::<Cli>(BIN)
}

fn parse(argv: impl Iterator<Item = String>) -> Result<BundleArgs, args::Stop> {
    // One sub-verb, so the destructuring cannot fail; a second one turns this into a `match`.
    let Sub::Bundle(a) = args::parse::<Cli, _, _>(BIN, argv)?.sub;
    Ok(a)
}

pub(crate) fn run(argv: impl Iterator<Item = String>, ctx: &Context<'_>) -> ExitCode {
    let a = match parse(argv) {
        Ok(a) => a,
        Err(stop) => return args::finish(&stop),
    };
    let Some(out) = a.out.clone().or_else(|| ctx.state_dir.map(|d| d.join(SUPPORT_SUBDIR))) else {
        return args::refuse(
            BIN,
            "no project here, so the bundle has no home: name one with --out DIR",
        );
    };
    let plan = match vike_support::plan(&options(&a, ctx)) {
        Ok(plan) => plan,
        Err(e) => {
            eprintln!("{BIN}: {e}");
            return Exit::Failed.into();
        }
    };
    // The list BEFORE anything is written, for the person: under `--json` stdout is the one object.
    if a.json {
        eprint!("{}", plan.listing());
    } else {
        print!("{}", plan.listing());
    }
    match vike_support::pack(&plan, &out) {
        Ok(packed) => {
            if a.json {
                let doc = serde_json::json!({
                    "path": packed.path.display().to_string(),
                    "bytes": packed.bytes,
                    "files": plan.files,
                });
                println!("{doc}");
                eprintln!("{SEND_HINT}");
            } else {
                println!("{} ({})", packed.path.display(), iec_bytes(packed.bytes));
                println!("{SEND_HINT}");
            }
            Exit::Ok.into()
        }
        Err(e) => {
            eprintln!("{BIN}: {e}");
            // Over the cap is a ceiling refusing locally, with nothing written; anything else failed.
            match e {
                SupportError::OverCap { .. } => Exit::Refused.into(),
                _ => Exit::Failed.into(),
            }
        }
    }
}

/// The bundle this box's command line asks for.
fn options(a: &BundleArgs, ctx: &Context<'_>) -> Options {
    Options {
        build: SupportBuild::of("vike-trader", env!("CARGO_PKG_VERSION")),
        since: a.since.unwrap_or(DEFAULT_SINCE),
        journal_dir: ctx.journal_dir.map(Path::to_path_buf),
        log_dir: ctx.state_dir.map(|d| d.join(LOGS_SUBDIR)),
        transcript_dir: ctx.state_dir.map(|d| d.join(TRACE_SUBDIR)),
        run_profile: ctx.settings_dir.and_then(vike_support::active_run_profile),
        log_file_level: Some(ctx.log_file_level.to_string()),
        env: ctx.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        host_name: vike_support::os_host_name(),
        secret_values: store_secret_values(ctx.store),
        account_ids: venue_account_ids(ctx.store, ctx.state_dir),
        without_journal: a.without.is_some(),
        keep_addresses: a.keep_addresses,
        note: a.note.clone(),
        parts: parts(ctx, a.since.unwrap_or(DEFAULT_SINCE)),
        processes: ctx.journal_dir.is_some(),
        ..Options::new(ctx.now_ms)
    }
}

/// The three parts this binary's own verbs make, in this process, and on the server ([`server_parts`]) the
/// journald slice and the supervisor's status. A part that could not be made says why in its own text, so the
/// bundle is never refused for it.
fn parts(ctx: &Context<'_>, since: Duration) -> Vec<Part> {
    let part = |name: &str, what: &str, text: Result<String, String>| Part {
        name: name.to_string(),
        what: what.to_string(),
        text: text.unwrap_or_else(|why| serde_json::json!({ "not_collected": why }).to_string()),
    };
    let check = crate::cmd::config::check::json_document(
        ctx.settings_dir,
        ctx.origin,
        ctx.scope,
        ctx.project_root,
    );
    let mut parts = vec![
        part(
            "config_show.json",
            "the output of `vike-trader config show --json` on this box",
            crate::cmd::config::show_json(ctx.settings_dir),
        ),
        part(
            "config_check.json",
            "the output of `vike-trader config check --json` on this box",
            serde_json::to_string_pretty(&check).map_err(|e| e.to_string()),
        ),
        part(
            "health.json",
            "the output of `vike-trader trade health --json` against config.node_addr, as seen from this box",
            crate::cmd::trade::health::json_document(
                ctx.keys,
                ctx.datahub_addr,
                ctx.datahub_keys,
                ctx.settings_dir,
            ),
        ),
    ];
    if ctx.journal_dir.is_some() {
        parts.extend(server_parts(ctx, since));
    }
    parts
}

/// How long one outside tool may run before `timeout` stops it, its children with it.
const TOOL_WAIT_SECS: &str = "30";

/// The most journald lines one call prints: the newest of the window.
const JOURNAL_LINES: &str = "20000";

/// The server's two best-effort parts: `journal_slice.txt` and `vikectl_status.txt`.
fn server_parts(ctx: &Context<'_>, since: Duration) -> Vec<Part> {
    let since_ms = i64::try_from(since.as_millis()).unwrap_or(i64::MAX);
    let from = format!("@{}", ctx.now_ms.saturating_sub(since_ms).max(0) / 1000);
    let window = ["--since", from.as_str(), "--no-pager", "-n", JOURNAL_LINES];
    let user = [&["--user", "-u", "vike.service", "-o", "short-iso"][..], &window[..]].concat();
    // `with-unit`, not `short-iso`: a line must name its unit for the IBKR gateway units' to be left out.
    let system = [&["-u", "vike-*", "-o", "with-unit"][..], &window[..]].concat();
    let journal = format!(
        "{}\n{}",
        bounded("journalctl", &user),
        without_ibkr_units(&bounded("journalctl", &system))
    );
    let status = supervisor_status(ctx.state_dir, ctx.project_root);
    vec![
        Part {
            name: "journal_slice.txt".to_string(),
            what: "the journald lines of the window: the supervisor's and every daemon's stderr (the \
                   user unit vike.service, the system units vike-* but the IBKR gateway's)"
                .to_string(),
            text: journal,
        },
        Part {
            name: "vikectl_status.txt".to_string(),
            what: "what `vikectl status` prints of the supervisor, read from its files: each daemon's \
                   state, each sidecar's and the build the box runs"
                .to_string(),
            text: status,
        },
    ]
}

/// The files `vikectl status` prints, read here rather than by spawning it (one vike tool per process,
/// `crates/vike-ops/tests/container_deploy/multicall_gate.rs`): the supervisor's state, each sidecar's
/// state (`deploy/docker/vike-sidecars`' `<name>.state`) and `<project>/bin/.built-from`. One section per
/// file, named relative to the project; a file that cannot be read says why. Why a daemon is parked is in
/// `journal_slice.txt`.
fn supervisor_status(state_dir: Option<&Path>, project_root: Option<&Path>) -> String {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    if let Some(state) = state_dir {
        files.push(("settings/state/supervisor.state".to_string(), state.join("supervisor.state")));
        let mut sidecars: Vec<PathBuf> = std::fs::read_dir(state.join("sidecars"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|p| p.extension().is_some_and(|x| x == "state"))
            .collect();
        sidecars.sort();
        for path in sidecars {
            let name =
                path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            files.push((format!("settings/state/sidecars/{name}"), path));
        }
    }
    if let Some(root) = project_root {
        files.push((
            format!("{PROJECT_BIN_DIR}/.built-from"),
            root.join(PROJECT_BIN_DIR).join(".built-from"),
        ));
    }
    let mut text = String::new();
    for (name, path) in files {
        match std::fs::read_to_string(&path) {
            Ok(body) => text.push_str(&format!("== {name}\n{body}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => text.push_str(&format!(
                "== {name}\nabsent (a box on system units has no supervisor: the journal slice carries \
                 their lines)\n"
            )),
            Err(e) => text.push_str(&format!("== {name}\nnot read: {e}\n")),
        }
        if !text.ends_with('\n') {
            text.push('\n');
        }
    }
    text
}

/// `program args` under `timeout`, as one section: the command line, everything it printed, and how it
/// ended when that was not a success. Never an error: a tool that is missing, slow or refused says so here.
fn bounded(program: &str, args: &[&str]) -> String {
    let mut text = format!("$ {program} {}\n", args.join(" "));
    match Command::new("timeout")
        .args(["-k", "5", TOOL_WAIT_SECS, program])
        .args(args)
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => {
            text.push_str(&String::from_utf8_lossy(&out.stdout));
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            match out.status.code() {
                Some(0) => {}
                Some(124) => text.push_str(&format!(
                    "(stopped after {TOOL_WAIT_SECS} s: the lines above are what it printed first)\n"
                )),
                Some(code) => text.push_str(&format!("(it exited {code})\n")),
                None => text.push_str("(it was killed by a signal)\n"),
            }
        }
        Err(e) => text.push_str(&format!(
            "not collected: `timeout` (coreutils), which bounds it, could not be started: {e}\n"
        )),
    }
    text
}

/// `text` without the lines of an IBKR gateway unit (`vike-ibkr-*`, the unit `-o with-unit` names before
/// the first `: `), and a line counting what was left out.
fn without_ibkr_units(text: &str) -> String {
    let (mut out, mut left_out, mut ibkr) = (String::new(), 0usize, false);
    for line in text.lines() {
        // A continuation line (journalctl indents a multi-line message) belongs to the line above.
        if !line.starts_with(char::is_whitespace) {
            ibkr = line
                .split_once(": ")
                .and_then(|(head, _)| head.rsplit(' ').next())
                .is_some_and(|unit| unit.starts_with("vike-ibkr"));
        }
        if ibkr {
            left_out += 1;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if left_out > 0 {
        out.push_str(&format!(
            "({left_out} line(s) of the IBKR gateway units left out: they carry its login)\n"
        ));
    }
    out
}

/// **Every credential value `store` holds**, under its scope, for [`Options::secret_values`]: the credential
/// table (the venue keys, the webhook and bot tokens), the hub-key table, every `venue_setting` value its
/// venue table calls secret or no field declares (nothing can say that one is safe), and this box's device
/// key in hex. Never logged, never printed: each one goes straight into a [`Secret`]. The binary side's read
/// (only a binary reads the credential store), so `vike_support` only receives the values.
///
/// A table that cannot be read is warned and left out, its values then masked by name and shape alone;
/// the bundle is never refused for it. Under a narrowed scope (`VIKE_NO_LIVE_KEYS`) the withheld rows are
/// not read, so not masked by value either.
///
/// shortcut: the device key is masked as hex only, its one plausible text form; no code prints it in any
/// form. Add base64 if one ever does.
fn store_secret_values(store: &vike_secrets::CredentialStore) -> Vec<Secret<String>> {
    let mut values: Vec<String> = Vec::new();
    for (table, read) in [("credential", store.read_all()), ("hub_key", store.hub_keys(|_| true))] {
        match read {
            Ok(read) => values.extend(read.secrets.into_map().into_values()),
            Err(e) => unread(table, &e),
        }
    }
    if let Some(dir) = store.location().map(vike_secrets::StoreLocation::settings_dir) {
        match vike_secrets::venue_setting::load_venue_settings(dir) {
            Ok(venues) => {
                for s in venues.values() {
                    for (_, field, value) in s.rows() {
                        if venue_field(s.venue(), field).is_none_or(|f| f.secret) {
                            values.push(value.to_string());
                        }
                    }
                }
            }
            Err(e) => unread("venue_setting", &e),
        }
        match vike_secrets::access::device_key_load(dir) {
            Ok(Some(row)) => values.push(vike_utility::hex::hex_lower(&row.private_key)),
            Ok(None) => {}
            Err(e) => unread("device_key", &e),
        }
    }
    values.into_iter().filter(|v| !v.is_empty()).map(Secret::new).collect()
}

/// **Every venue account id this box knows**, for [`Options::account_ids`] (masked as `<account>` unless
/// `--keep-addresses`): each account row's book (`account.venue_account_id`, an operator's or a
/// confirmed one) and each parked handshake answer under `state_dir`
/// (`vike_secrets::account_confirmation`, the Dukascopy account a sidecar reported). The binary side's
/// read, as [`store_secret_values`]; a source that cannot be read is warned and left out.
fn venue_account_ids(
    store: &vike_secrets::CredentialStore,
    state_dir: Option<&Path>,
) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    match store.accounts() {
        Ok(rows) => ids.extend(
            rows.known().unwrap_or_default().iter().filter_map(|r| r.venue_account_id.clone()),
        ),
        Err(e) => unread("account", &e),
    }
    match vike_secrets::account_confirmation::read(state_dir) {
        Ok(parked) => ids.extend(
            parked
                .into_iter()
                .flat_map(|c| std::iter::once(c.handshake_account_id).chain(c.observed_book)),
        ),
        Err(e) => unread("account confirmation", &e),
    }
    ids.sort();
    ids.dedup();
    ids
}

/// One table left out of the values: its error names the store, never a value.
fn unread(table: &str, e: &dyn std::fmt::Display) {
    tracing::warn!(
        "support bundle: the {table} table could not be read, so its values are masked by name and \
         shape only: {e}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(items: &[&str]) -> Result<BundleArgs, args::Stop> {
        parse(items.iter().map(|s| s.to_string()))
    }

    /// Every flag reaches the arguments, and a bare `bundle` is the default window with both masks on.
    #[test]
    fn the_bundle_flags_are_read() {
        let plain = parsed(&["bundle"]).expect("a bare bundle");
        assert!(plain.since.is_none() && plain.without.is_none() && plain.note.is_none());
        assert!(!plain.keep_addresses && !plain.json && plain.out.is_none());
        let all = parsed(&[
            "bundle",
            "--since",
            "30m",
            "--without",
            "journal",
            "--note",
            "no fills since 9:00",
            "--keep-addresses",
            "--out",
            "/var/vike/support",
            "--json",
        ])
        .expect("every flag");
        assert_eq!(all.since, Some(Duration::from_secs(1_800)));
        assert_eq!(all.without.as_deref(), Some("journal"));
        assert_eq!(all.note.as_deref(), Some("no fills since 9:00"));
        assert!(all.keep_addresses && all.json);
        assert_eq!(all.out, Some(PathBuf::from("/var/vike/support")));
    }

    /// `--since` takes a vike interval and nothing else; `--without` takes `journal` and nothing else; the
    /// sub-verb is required.
    #[test]
    fn a_bad_window_a_bad_part_and_no_sub_verb_are_refused() {
        for bad in ["0m", "2", "2 hours", "1.5h"] {
            let stop = parsed(&["bundle", "--since", bad]).expect_err("a bad window");
            assert!(!stop.is_help() && stop.contains("--since"), "{bad}: {stop}");
        }
        let part = parsed(&["bundle", "--without", "logs"]).expect_err("a bad part");
        assert!(part.contains("journal"), "{part}");
        let none = parsed(&[]).expect_err("no sub-verb");
        assert!(!none.is_help() && none.contains("bundle"), "{none}");
    }

    /// The help page names every flag and where to send the file.
    #[test]
    fn the_help_names_every_flag_and_the_invite() {
        let help = parsed(&["bundle", "--help"]).expect_err("help is a stop");
        assert!(help.is_help(), "{help}");
        for flag in ["--since", "--without", "--note", "--keep-addresses", "--out", "--json"] {
            assert!(help.contains(flag), "{flag}: {help}");
        }
        let top = parsed(&["--help"]).expect_err("help is a stop");
        assert!(top.contains("https://discord.gg/CYCKqRbPW"), "{top}");
        assert!(SEND_HINT.contains("https://discord.gg/CYCKqRbPW"), "{SEND_HINT}");
        assert!(SEND_HINT.contains("never in an open channel: the journal shows your strategy"));
    }

    /// An IBKR gateway unit's lines leave the journal slice, its indented continuation lines with them, and
    /// the slice counts them; every other unit's line, the command line and a tool's own error stay.
    #[test]
    fn the_ibkr_gateway_units_lines_are_left_out_of_the_journal_slice() {
        let slice = "$ journalctl -u vike-* -o with-unit\n\
                     Thu 2026-11-26 10:00:01 UTC box vike-datahub.service[8]: restarted\n\
                     Thu 2026-11-26 10:00:02 UTC box vike-ibkr-gateway.service[9]: login user\n\
                     \x20   password line\n\
                     Thu 2026-11-26 10:00:03 UTC box vike-ibkr-cpapi.service[10]: token\n\
                     Thu 2026-11-26 10:00:04 UTC box vike-tradehub.service[11]: up, vike-ibkr named\n\
                     timeout: failed to run command 'journalctl': No such file or directory\n";
        let kept = without_ibkr_units(slice);
        assert_eq!(
            kept,
            "$ journalctl -u vike-* -o with-unit\n\
             Thu 2026-11-26 10:00:01 UTC box vike-datahub.service[8]: restarted\n\
             Thu 2026-11-26 10:00:04 UTC box vike-tradehub.service[11]: up, vike-ibkr named\n\
             timeout: failed to run command 'journalctl': No such file or directory\n\
             (3 line(s) of the IBKR gateway units left out: they carry its login)\n"
        );
        assert_eq!(without_ibkr_units("a: b\n"), "a: b\n", "nothing left out, nothing counted");
    }
}
