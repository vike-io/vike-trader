//! The `config` verbs' command lines (`show`, `check`, `set`, `unset` and `config profile` `ls`,
//! `activate`, `deactivate` and `rm`), pinned as ACCEPTED (decision 0155); `config profile create` is
//! `argv_accepted_config_create.rs`. The sandbox and why "not exit 2" is the question are the module doc of
//! `crates/vike-trader/tests/shipped_cli/argv_accepted_ops.rs`.

use crate::common::accepted::{assert_accepted, pin, pin_code};

/// `config show`, `config check`, `config profile ls recorder`: the read verbs.
#[test]
fn config_read_verbs() {
    assert_accepted(&[
        // show
        pin(&["config", "show"], "README.md; docs/ops: the provenance table"),
        pin(&["config", "show", "--json"], "scripts/cli_mcp_smoke.sh: config show --json"),
        pin(&["config", "show", "--changed-only"], "cmd/config.rs module doc"),
        pin(&["config", "show", "--filter", "policy"], "docs/ops: config show --filter policy"),
        pin(&["config", "show", "--filter", "notional"], "docs/ops: config show --filter notional"),
        pin(&["config", "show", "--filter", "risk"], "the run-profile row: read the numbers back"),
        pin(&["config", "show", "--filter", "tradehub_live"], "activate.rs RUN_ARMING_WARNING"),
        pin(&["config", "show", "--filter", "bridges/okx"], "module doc: a crate path filter"),
        pin(&["config", "show", "--section", "files"], "cmd/config.rs: --section files"),
        pin(&["config", "show", "--section", "env"], "cmd/config.rs: --section env"),
        pin(&["config", "show", "--section", "all"], "cmd/config.rs: --section all"),
        pin(
            &["config", "show", "--section", "files", "--filter", "notional"],
            "docs/ops: --section files --filter notional",
        ),
        pin(
            &[
                "config",
                "show",
                "--json",
                "--filter",
                "reconcile",
                "--changed-only",
                "--section",
                "all",
            ],
            "every show flag at once",
        ),
        pin(&["config", "show", "--filter=policy"], "inline form of --filter"),
        pin(&["config", "show", "--section=env", "--filter=flags"], "inline forms"),
        pin(&["config", "show", "--filter", "a=b"], "a value containing `=` is taken raw"),
        pin(&["config", "show", "--filter=a=b"], "inline value containing `=` splits on the first"),
        // check
        pin(&["config", "check"], "every deploy/*.service ExecStartPre= and docker pre-flight"),
        pin(&["config", "check", "--strict"], "docs/ops: config check --strict"),
        pin(&["config", "check", "--json"], "entrypoint.sh hint; cli_mcp_smoke.sh"),
        pin(&["config", "check", "--strict", "--json"], "both switches"),
        pin(&["config", "check", "--json", "--strict"], "both switches, other order"),
        // recorder
        pin(
            &["config", "profile", "ls", "recorder"],
            "docs/ops/recorder-deploy.md: what the store holds",
        ),
        pin(&["config", "profile", "ls", "recorder", "--name", "default"], "profile/ls.rs: --name"),
        pin(
            &["config", "profile", "ls", "recorder", "--name=default"],
            "profile/ls.rs: inline --name",
        ),
    ]);
}

/// `config set <key> <value>`: two positionals, `--` ends options, the value is never split on `=`.
#[test]
fn config_set() {
    assert_accepted(&[
        pin(
            &["config", "set", "preferences.log_file_level", "warn"],
            "scripts/cli_mcp_smoke.sh; docs/ops/*.md: the log level row",
        ),
        pin(&["config", "set", "flags.reconcile_off", "true"], "docs/ops/reconcile-on-restart.md"),
        pin(&["config", "set", "flags.tradehub_live", "true"], "the live mount recipes"),
        pin(&["config", "set", "flags.tradehub_live", "false"], "docs/ops: disarm"),
        pin(&["config", "set", "flags.tradehub_control", "true"], "cli_mcp_smoke.sh row"),
        pin(&["config", "set", "flags.poly_reconcile", "false"], "docs/ops: polymarket reconcile"),
        pin(&["config", "set", "flags.poly_exec", "false"], "docs/ops: polymarket exec"),
        pin(&["config", "set", "flags.cancel_orders_on_shutdown", "true"], "docs/ops"),
        pin(&["config", "set", "flags.datahub_live", "true"], "docs/ops: datahub live"),
        pin(&["config", "set", "policy.order_value_max", "250"], "docs/ops: a risk ceiling"),
        pin(&["config", "set", "policy.order_value_max", "25"], "docs/ops: a risk ceiling"),
        pin(
            &["config", "set", "policy.account_positions_value_max", "5000"],
            "docs/ops: <n> substituted",
        ),
        pin(&["config", "set", "policy.sizing_equity_max", "250000"], "docs/ops"),
        pin(&["config", "set", "policy.mount_loss_max", "50"], "docs/ops: a mount's loss budget"),
        pin(&["config", "set", "policy.mount_loss_action", "cancel_only"], "docs/ops: the mode"),
        pin(
            &["config", "set", "policy.deadman_timeout_ms", "60000"],
            "skills/arm-the-dead-man-switches",
        ),
        pin(&["config", "set", "policy.deadman_timeout_ms", "0"], "skills: 0 turns it off"),
        pin(&["config", "set", "policy.link_deadman_grace_ms", "0"], "skills: 0 turns it off"),
        pin(
            &["config", "set", "policy.deadman_action", "cancel_all_and_halt"],
            "skills: the default",
        ),
        pin(&["config", "set", "policy.deadman_action", "cancel_all"], "skills"),
        pin(&["config", "set", "policy.halt_admit", "verify"], "docs/ops"),
        pin(
            &["config", "set", "config.tradehub_addr", "127.0.0.1:7879"],
            "docs/ops: the operator's door",
        ),
        pin(&["config", "set", "config.datahub_addr", "127.0.0.1:7878"], "docs/ops: <addr>"),
        pin(&["config", "set", "config.backtest_addr", "127.0.0.1:7882"], "docs/ops"),
        pin(&["config", "set", "config.journal_dir", "journal"], "docs/ops: a RELATIVE dir here"),
        pin(&["config", "set", "config.reconcile_policy", "quarantine"], "docs/ops/reconcile"),
        pin(
            &["config", "set", "config.reconcile_policy", "external-quarantine"],
            "docs/ops/reconcile: a hyphenated word",
        ),
        pin(&["config", "set", "config.instance_origin", "west"], "docs/ops"),
        pin(&["config", "set", "config.tradehub_control_rate", "20"], "docs/ops"),
        pin(
            &["config", "set", "config.pin_cores", "md:2,core:3,exec:4"],
            "docs/ops: colons and commas",
        ),
        pin(&["config", "set", "venue.polymarket.proxy_enabled", "false"], "docs/ops: a venue row"),
        pin(&["config", "set", "venue.polymarket.rate_gate", "1"], "docs/ops: a venue row"),
        pin(
            &["config", "set", "venue.polymarket.proxy_host", "host.docker.internal"],
            "docs/ops/tradehub-container.md",
        ),
        pin(
            &["config", "set", "venue.ibkr.demo.backend", "cpapi"],
            "docs/ops/ibkr-cpapi-gateway.md",
        ),
        pin(&["config", "set", "venue.ibkr.live.backend", "socket"], "docs/ops: a tier-scoped row"),
        // The gateway ADDRESSES are `venue_url` rows since decision 0265 (`config url set`).
        pin(
            &[
                "config",
                "url",
                "set",
                "ibkr",
                "live",
                "trade",
                "socket",
                "127.0.0.1:4101",
                "--product",
                "gateway",
            ],
            "docs/ops: the live port",
        ),
        pin(
            &[
                "config",
                "url",
                "set",
                "ibkr",
                "demo",
                "trade",
                "rest",
                "--product",
                "cpapi",
                "https://127.0.0.1:5000",
            ],
            "docs/ops: a URL value",
        ),
        // The shapes a reader must not mis-tokenise.
        pin(&["config", "set", "config.journal_dir", "a=b"], "the VALUE is never split on `=`"),
        pin(&["config", "set", "config.journal_dir", "a=b=c"], "the VALUE keeps every `=`"),
        pin(
            &["config", "set", "--", "config.journal_dir", "--dark"],
            "set.rs SET_USAGE: `--` makes everything after it positional",
        ),
        pin(
            &["config", "set", "config.journal_dir", "--", "--dark"],
            "set.rs SET_USAGE: a value beginning with `--`, after the key",
        ),
        pin(
            &["config", "set", "policy.link_deadman_grace_ms", "-1"],
            "a single-dash value is a positional",
        ),
        pin(&["config", "set", "config.journal_dir", "with space"], "one argv token with a space"),
    ]);
}

/// `config unset <key>`: ONE positional and nothing else (decision 0161). The lines are the ones
/// `docs/ops/config-unset.md` and the refusals' own text tell an operator to type; in the sandbox
/// there is no database, so each ends in a refused local precondition (1) AFTER the reader accepted
/// it. The lines the reader REFUSES on purpose — no key, a second token, `KEY=VALUE` — are pinned as
/// usage errors so a rewrite keeps refusing them.
#[test]
fn config_unset() {
    assert_accepted(&[
        pin(
            &["config", "unset", "policy.max_total_exposure"],
            "docs/ops/config-unset.md: the retired-key cure; also the tombstone refusals' text",
        ),
        pin(&["config", "unset", "preferences.rate_utilization"], "docs/ops/config-unset.md"),
        pin(&["config", "unset", "policy.rate.max_utilization"], "a dotted in-section key"),
        pin(
            &["config", "unset", "policy.link_deadman_grace_ms"],
            "the link dead-man warning's way back to its default",
        ),
        pin(&["config", "unset", "flags.reconcile_off"], "docs/ops/config-unset.md: a flag"),
        pin_code(&["config", "unset"], 2, "unset.rs: a KEY is required"),
        pin_code(&["config", "unset", "config.log_dir", "x"], 2, "unset.rs: no value, one key"),
        pin_code(&["config", "unset", "config.log_dir=x"], 2, "unset.rs: KEY=VALUE is refused"),
    ]);
}

/// `config profile activate`, `config profile deactivate`: the profile-selection verbs.
#[test]
fn config_activate_deactivate() {
    assert_accepted(&[
        pin(
            &["config", "profile", "activate", "daemon", "default"],
            "docs/ops: `config profile activate daemon <name>`",
        ),
        pin(
            &["config", "profile", "activate", "run", "run-live", "--dry-run"],
            "activate.rs: run + --dry-run (refused after the parse: the kind is retired, 0297)",
        ),
        pin(
            &["config", "profile", "activate", "recorder", "default"],
            "docs/ops/recorder-deploy.md",
        ),
        pin(
            &["config", "profile", "activate", "--dry-run", "daemon", "default"],
            "flags interleaved before the positionals",
        ),
        pin(&["config", "profile", "deactivate", "run"], "activate.rs DEACTIVATE_USAGE"),
        pin(
            &["config", "profile", "deactivate", "daemon", "--dry-run"],
            "deactivate with --dry-run",
        ),
        pin(&["config", "profile", "deactivate", "--dry-run", "recorder"], "flag before the kind"),
    ]);
}

/// `config profile rm <kind> <name>`: `--yes` deletes, `--dry-run` asks the verdict, and
/// neither is a usage refusal. The sandbox's empty store holds no profile, so a dry run of any
/// name is refused on the usage rung AFTER the reader let it through.
#[test]
fn config_delete_profile() {
    assert_accepted(&[
        pin(
            &["config", "profile", "rm", "daemon", "default", "--yes"],
            "docs/ops/tradehub-container.md: the daemon profile that took the recorder's name",
        ),
        pin(&["config", "profile", "rm", "--yes", "recorder", "old"], "flag before the kind"),
        pin_code(
            &["config", "profile", "rm", "run", "old", "--dry-run"],
            2,
            "profile/rm.rs: the store holds no `run` profile called `old`",
        ),
        pin_code(&["config", "profile", "rm", "daemon", "default"], 2, "--yes is required"),
        pin_code(&["config", "profile", "rm", "daemon", "--yes"], 2, "the NAME is required"),
    ]);
}
