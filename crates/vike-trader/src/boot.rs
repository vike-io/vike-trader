//! The boot: the one environment sweep, the settings load and the log file ([`log_file`]). What
//! it answers folds into `vike_client::resolved`'s `Resolved`, and the two lazy hub-key
//! resolutions live there too.

use std::collections::HashMap;

use vike_client::resolved::Resolved;

/// Refuse a stale environment, then resolve this machine's per-order notional ceiling
/// (the `policy.order_value_max` row of the settings database).
///
/// `VIKE_MAX_ORDER_NOTIONAL` is no longer read by anything: it named the same per-order ceiling the
/// trading binaries enforce, and a ceiling any exported variable can raise is not a ceiling. An
/// operator who still has it set believes a cap is in force, so this REFUSES rather than ignoring
/// it — `vike_config::refuse_removed_env` writes the message, naming the file and key that replace
/// it. The check runs for every subcommand that runs, including read-only ones (a verb's help page
/// runs nothing and is answered before this, `crate::run`'s doc): a variable that is stale is stale,
/// and the error is exactly the diagnostic that explains it.
///
/// A key with no row is not an error (`None` — no advisory cap, today's behaviour); a row the
/// settings schema refuses is.
///
/// The read of `std::env::vars()` happens HERE, at the dispatcher, per the settings-registry rule;
/// neither `vike_config` nor `vike_boot` ever touches `std::env`. The ORDER of the steps below is
/// `vike_boot::boot`'s — four other roots run the same one — and each way this dispatcher departs
/// from it is a named arm of [`vike_boot::BootSpec`] carrying its own reason.
///
/// [`Resolved::from_booted`] SURFACES the loader's non-fatal resolutions, which this dispatcher used
/// to drop on the floor; a preference clamped to a policy ceiling used to take effect here with no
/// output at all: a limit the operator believes they set and does not have. They go to **stderr**,
/// never stdout, the stream a verb's answer owns.
///
/// The same sweep also yields THE settings directory, which `cmd::secrets` and `cmd::trade` both
/// need, and its SIBLING `<project>/user_data` for `cmd::init`. Several consumers, one read — which
/// is also what keeps `cmd::init` free of any `std::env` call of its own.
///
/// `command_line` is the verb and its tail, for the log file's one line naming the run ([`log_file`],
/// whose guard comes back beside the [`Resolved`] and must outlive the verb).
pub(super) fn resolve_policy(
    command_line: (&str, &[String]),
) -> Result<(Resolved, Option<impl Sized + use<>>), String> {
    let vars: HashMap<String, String> = std::env::vars().collect();
    let cwd = std::env::current_dir().ok();
    // ⚠ The ORDER — refuse, resolve the directory ONCE, load — belongs to `vike-boot`, not to this
    // file. Four other composition roots run the same sequence, each used to carry its own copy of
    // it, and the walk happening in five places is what made the CI box's "no policy, no credentials,
    // every venue silently paper" expensive to fix. The arms below that are not the full sequence
    // are the ways THIS root genuinely departs, each stating its reason where a diff can see it.
    let booted = vike_boot::boot(&vike_boot::BootSpec {
        fence: vike_boot::Fence::None(
            "the operator's shell tool (decision 0288 item 6: who holds a shell is the owner); its verbs run and are gone",
        ),
        env: &vars,
        cwd: cwd.as_deref(),
        identity: vike_boot::Identity {
            name: env!("CARGO_PKG_NAME"),
            version: env!("CARGO_PKG_VERSION"),
        },
        removed_env: vike_boot::RemovedEnv::Refuse,
        // ⚠ REPORT, and this is the arm the whole design turns on. `resolve_policy` runs for EVERY
        // subcommand, so a refusal here would take down `config set`, `config check` and every
        // `secrets` verb — the exact commands whose names the refusal prints. That is the JSON
        // incident of 2026-09-18 in one line: its first implementation refused a row it could not
        // read, a stale Windows path took every binary down on upgrade, and
        // `vike-trader config set` went with them. The mark rides `Settings::store_refusal`, and
        // `trade` refuses on it where a repair verb does not.
        settings: vike_boot::SettingsLoad::Load,
        credentials: vike_boot::Credentials::Deferred(
            "the credential store is opened ONLY for the node-facing surfaces (trade — the REPL, \
             the group-less one-shot status/halt/resume, and every one-shot verb under its \
             order/position/strategy groups, alike — and the top-level read-only report), \
             inside their own dispatch arms — see `hub_keyring`. A provenance \
             or backtest command has no business opening the file that holds every venue key on \
             the box, and this crate must not link `vike_bridge_core`'s transport stack to read \
             it.",
        ),
        // The rolling file `vike-trader.<date>` (decision 0306, verdict 8): see [`log_file`].
        log_home: vike_boot::LogHome::UnderSettings,
        disclosure: vike_boot::Disclosure::Skip(
            "`boot_lines` re-reads every settings file to recover each row's ORIGIN, which is a \
             daemon's one-off cost and a command-line tool's per-invocation one. `vike-trader config \
             show` is the surface that prints all of it, on request.",
        ),
    })?;
    // ⚠ **NO BOOT ANCHOR is written here, and the exclusion is deliberate.** The two roots that
    // write one — `vike-desktop` and `vike-tradehub` (it said `vike-app`, "the two roots that
    // ENFORCE the ceilings", until 2026-09-28; the desktop mounts no venue since #1610, so the
    // ceilings it loads cap only its order-entry preview) — each call
    // `vike_boot::journal_boot_settings(..)` once, appending one `boot_settings` line per start to
    // `vike_change_journal`. This one does not, for two reasons, and
    // `crates/vike-boot/tests/one_owner/boot_journal_wiring.rs` is where the row carrying them lives (it
    // fails if this file quietly starts writing one).
    //
    // First, RATE: this function runs for EVERY subcommand, `secrets path` and `config show`
    // included, so the ledger's growth would track how often a human or an MCP client types a
    // command — unbounded, and uncorrelated with anything changing. That is the shape the change
    // journal's own module doc refuses for connectivity events: a per-invocation stream mixed into
    // a per-change ledger buries the ledger.
    //
    // Second, and worse, TRUTH: a `boot_settings` record claims the EFFECTIVE ceilings, and in this
    // process none of them is. `order_value_max` is this box's client-side cap on two surfaces
    // (`trade` refuses an order over it, `vike-mcp` in its own process only prints it), never the node's;
    // the other two govern a venue mount this binary never performs.
    //
    // What is LOST is real and worth naming: on a box where `vike-trader` is the only vike binary that
    // ever runs, no anchor is ever written, so a hand edit of the `policy` rows there (anything but
    // `vike-trader config set`, which journals its own write) is bracketed by nothing. `vike-trader
    // config show` still PRINTS the effective values and their origin on demand — it just does not
    // durably record them.
    let log = log_file(&booted, command_line);
    Ok((Resolved::from_booted(booted, vars, crate::cmd::args::PROGRAM), log))
}

/// **The rolling file `vike-trader.<date>`** in the project's log directory (decision 0306, verdict 8):
/// `vike-log`'s caps and retention, the `preferences.log_file_level` row, and a slot of its own for
/// each concurrent run (`vike-trader@2.<date>`, ...). `None`, and nothing written, when no settings
/// directory is ON DISK: a bare PC stays quiet, and the walk's answer in a checkout that never
/// configured anything (`<repo>/settings`, off a `Cargo.toml`) is not a project to create one in.
///
/// ⚠ **The console stays OFF, `RUST_LOG` or not**: stdout is a verb's answer and stderr a script's or
/// a model's to read, so both are exactly what they were. The file gets the identity line and the
/// command line through [`command_line_text`], never the raw argv.
fn log_file(
    booted: &vike_boot::Booted,
    (verb, tail): (&str, &[String]),
) -> Option<impl Sized + use<>> {
    let home = booted.log_home.clone()?;
    if !booted.settings_dir.as_deref().is_some_and(std::path::Path::is_dir) {
        return None;
    }
    let guards = vike_log::init(vike_log::LogConfig {
        file_prefix: crate::cmd::args::PROGRAM.to_string(),
        file_level: booted.settings.preferences.log_file_level.clone(),
        project_dir: Some(home),
        console_enabled: false,
        ..Default::default()
    });
    tracing::info!("{}", booted.identity_line);
    tracing::info!(argv = %command_line_text(verb, tail), "vike-trader: run");
    Some(guards)
}

/// The verbs whose tail is the credential surface (decision 0036): a value typed there by mistake
/// has no secret NAME in front of it, so nothing after the sub-verb word is kept.
const CREDENTIAL_VERBS: [&str; 2] = ["secrets", "account"];

/// The command line as the log file records it, masked by the STRICT rule
/// (`vike_venues::secret_names::matches_secret_rule`, where over-masking is harmless and a miss leaks): a
/// token whose name (a flag without its dashes, the part before `=`, or a dotted key's leaf) matches
/// keeps the name and loses its value, inline or as the next token; a URL loses its user and
/// password (`config set`'s socks proxy carries them under a name no rule sees); and on the
/// [`CREDENTIAL_VERBS`] every token after the sub-verb word is masked.
fn command_line_text(verb: &str, tail: &[String]) -> String {
    use vike_config::redact::REDACTED;
    use vike_venues::secret_names::matches_secret_rule;
    let mut out = vec![verb.to_string()];
    if CREDENTIAL_VERBS.contains(&verb) {
        let tree = crate::dispatch::VERB_TREES.iter().find(|(v, _)| *v == verb).map(|(_, t)| t());
        for (i, token) in tail.iter().enumerate() {
            let sub_verb =
                i == 0 && tree.as_ref().is_some_and(|t| t.find_subcommand(token).is_some());
            out.push(if sub_verb { token.clone() } else { REDACTED.to_string() });
        }
        return out.join(" ");
    }
    let secret = |name: &str| {
        let name = name.trim_start_matches('-').replace('-', "_");
        matches_secret_rule(&name)
            || name.rsplit_once('.').is_some_and(|(_, leaf)| matches_secret_rule(leaf))
    };
    let mut mask_next = false;
    for token in tail {
        if std::mem::take(&mut mask_next) {
            out.push(REDACTED.to_string());
            continue;
        }
        let masked = match token.split_once('=') {
            Some((name, _)) if secret(name) => format!("{name}={REDACTED}"),
            Some(_) => without_url_userinfo(token),
            None => {
                mask_next = secret(token);
                without_url_userinfo(token)
            }
        };
        out.push(masked);
    }
    out.join(" ")
}

/// `scheme://user:pass@host...` as `scheme://<redacted>@host...`; any other token unchanged.
fn without_url_userinfo(token: &str) -> String {
    let Some((scheme, rest)) = token.split_once("://") else { return token.to_string() };
    let authority_end = rest.find('/').unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{scheme}://{}{}", vike_config::redact::REDACTED, &rest[at..]),
        None => token.to_string(),
    }
}

#[cfg(test)]
#[path = "boot_tests.rs"]
mod boot_tests;
