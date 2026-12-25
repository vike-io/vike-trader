//! The `secrets` and `account` planes' command lines (the store's reads, `init`, `set`, `rm`, the account
//! table verbs, `copy-hub-keys` and the IBKR launchers), pinned as ACCEPTED (decision 0155). The sandbox and
//! why "not exit 2" is the question are the module doc of `crates/vike-trader/tests/shipped_cli/argv_accepted_ops.rs`.

use crate::common::accepted::{assert_accepted, pin, pin_code};

/// `secrets ls | path | init`, the reads and the one creator.
#[test]
fn secrets_reads_and_init() {
    assert_accepted(&[
        pin(&["secrets", "ls"], "README.md; docs/ops: key NAMES only"),
        pin(&["secrets", "ls", "--json"], "docs/ops; cli_mcp_smoke.sh: secrets ls --json"),
        pin(&["secrets", "path"], "README.md; every ops page: where the store is"),
        pin(
            &["secrets", "init"],
            "deploy/docker/vikectl's pre-flight; README: create the empty store",
        ),
        pin(&["secrets", "init", "--dry-run"], "docs/ops: rehearse init"),
    ]);
}

/// `secrets set` (FIELD or NAME; value on stdin or `--from-env`, never argv) and `secrets rm KEY`.
#[test]
fn secrets_set_and_delete() {
    assert_accepted(&[
        // Decision 0156 item 6: an account's credential is a FIELD of an EXISTING account row.
        pin(
            &["secrets", "set", "--id", "7", "API_KEY"],
            "secrets.rs USAGE: the value on stdin, aimed at an account row",
        ),
        pin(
            &["secrets", "set", "--id", "7", "API_SECRET", "--from-env", "SECRET_VAR"],
            "secrets.rs USAGE: the CI/deploy form",
        ),
        pin(
            &["secrets", "set", "--id=7", "API_KEY", "--from-env=SECRET_VAR"],
            "the inline spelling of both flags",
        ),
        pin(
            &["secrets", "set", "--venue", "binance", "API_KEY"],
            "secrets.rs USAGE: the one active unlabelled account of a venue",
        ),
        pin(
            &["secrets", "set", "--venue", "binance", "--label", "HEDGE", "API_KEY"],
            "secrets.rs USAGE: a labelled account of a venue",
        ),
        pin(
            &["secrets", "set", "API_KEY", "--venue", "binance", "--label", "HEDGE"],
            "the FIELD positional first, flags after",
        ),
        pin(
            &["secrets", "set", "--venue", "ctrader", "CLIENT_ID"],
            "a VENUE-wide field takes --venue alone",
        ),
        pin_code(
            &["secrets", "set", "--id", "7", "--venue", "binance", "API_KEY"],
            2,
            "0156: an id IS an account; a venue beside it is refused",
        ),
        pin_code(
            &["secrets", "set", "--label", "HEDGE", "API_KEY"],
            2,
            "0156: a label names an account of a venue, so it needs --venue",
        ),
        pin_code(&["secrets", "set", "--id", "seven", "API_KEY"], 2, "0156: --id takes a row id"),
        pin_code(&["secrets", "ls", "--id", "7"], 2, "0156: --id names no row on `secrets ls`"),
        pin(
            &["secrets", "set", "BINANCE_LIVE_API_KEY"],
            "the retired tiered NAME: the reader accepts it, the verb refuses it by name later (0156)",
        ),
        pin(
            &["secrets", "set", "BYBIT_DEMO_API_SECRET"],
            "the retired tiered NAME: reader-accepted, refused at run time (0156)",
        ),
        pin(&["secrets", "set", "IBKR_DEMO_USERNAME"], "docs/ops/ibkr-*.md: the login pair"),
        pin(&["secrets", "set", "IBKR_LIVE_PASSWORD"], "docs/ops/ibkr-*.md: the login pair"),
        pin(
            &["secrets", "set", "OANDA_DEMO_API_KEY"],
            "the retired tiered NAME: reader-accepted, refused at run time (0156)",
        ),
        pin(
            &["secrets", "set", "VIKE_ALERT_TELEGRAM_TOKEN"],
            "docs/ops: the pager token, on stdin",
        ),
        pin(&["secrets", "set", "VIKE_ALERT_TELEGRAM_CHAT_ID"], "docs/ops: the pager chat id"),
        pin(&["secrets", "set", "VIKE_ALERT_WEBHOOK_URL"], "docs/ops: the generic webhook url"),
        pin(
            &["secrets", "set", "VIKE_SUPPORT_WEBHOOK_URL"],
            "decision 0306: the support webhook url",
        ),
        pin(
            &["secrets", "set", "BINANCE_LIVE_API_KEY", "--from-env", "BINANCE_KEY"],
            "secrets.rs USAGE: the CI/deploy form",
        ),
        pin(
            &["secrets", "set", "BYBIT_DEMO_API_SECRET", "--from-env", "VIKE_SMOKE_SECRET_SOURCE"],
            "scripts/cli_mcp_smoke.sh: --from-env",
        ),
        pin(
            &["secrets", "set", "BINANCE_LIVE_API_KEY", "--from-env=BINANCE_KEY"],
            "the inline spelling of --from-env",
        ),
        pin(
            &["secrets", "set", "--from-env", "BINANCE_KEY", "BINANCE_LIVE_API_KEY"],
            "the KEY positional after the flag",
        ),
        pin(
            &["secrets", "set", "BINANCE_LIVE_API_KEY__HEDGE"],
            "the retired KEY__LABEL NAME: reader-accepted, refused at run time (0156)",
        ),
        // rm
        pin(
            &["secrets", "rm", "BINANCE_LIVE_API_KEY", "--confirm", "BINANCE_LIVE_API_KEY"],
            "secrets.rs USAGE: the typed confirm",
        ),
        pin(
            &[
                "secrets",
                "rm",
                "BINANCE_LIVE_API_KEY",
                "--confirm",
                "BINANCE_LIVE_API_KEY",
                "--dry-run",
            ],
            "secrets.rs USAGE: --dry-run after the confirm",
        ),
        pin(
            &[
                "secrets",
                "rm",
                "BINANCE_LIVE_API_KEY",
                "--dry-run",
                "--confirm",
                "BINANCE_LIVE_API_KEY",
            ],
            "secrets.rs USAGE: the documented order",
        ),
        pin(
            &["secrets", "rm", "BINANCE_LIVE_API_KEY", "--confirm=BINANCE_LIVE_API_KEY"],
            "the inline spelling of --confirm",
        ),
        pin(
            &[
                "secrets",
                "rm",
                "--dry-run",
                "--confirm",
                "BINANCE_LIVE_API_KEY",
                "BINANCE_LIVE_API_KEY",
            ],
            "the KEY positional last, after the flags",
        ),
    ]);
}

/// The `account` group: `ls`, `confirm`, `set-book` and the row verbs (all go to the account
/// table).
#[test]
fn account_table_verbs() {
    assert_accepted(&[
        pin(&["account", "ls"], "scripts/skills/arm-a-venue.md: the account table"),
        pin(&["account", "confirm"], "secrets.rs USAGE: fold the parked confirmations"),
        pin(&["account", "confirm", "--dry-run"], "secrets.rs USAGE: rehearse the fold"),
        // set-book
        pin(
            &["account", "set-book", "--id", "7", "--venue-account-id", "1234567"],
            "grammar.rs set-book message: the documented line (1234567 is made up)",
        ),
        pin(
            &["account", "set-book", "--id", "7", "--venue-account-id", "1234567", "--dry-run"],
            "set-book --dry-run echoes the row",
        ),
        pin(
            &["account", "set-book", "--id", "7", "--venue-account-id", "1234567", "--replace"],
            "set-book --replace",
        ),
        pin(&["account", "set-book", "--id", "7", "--clear"], "set-book --clear"),
        pin(
            &["account", "set-book", "--id", "7", "--clear", "--dry-run"],
            "set-book --clear rehearsed",
        ),
        pin(
            &["account", "set-book", "--id=7", "--venue-account-id=1234567"],
            "inline spellings of --id and --venue-account-id",
        ),
        pin(
            &["account", "set-book", "--venue-account-id", "1234567", "--id", "7"],
            "the two flags in the other order",
        ),
        // the row verbs
        pin(
            &["account", "add", "--venue", "binance", "--tier", "demo", "--label", "HEDGE"],
            "scripts/skills/arm-a-venue.md: account add (with a label)",
        ),
        pin(
            &["account", "add", "--venue", "binance", "--tier", "demo", "--no-label"],
            "account add --no-label",
        ),
        pin(
            &[
                "account",
                "add",
                "--venue",
                "binance",
                "--tier",
                "live",
                "--label",
                "HEDGE",
                "--dry-run",
            ],
            "account add rehearsed",
        ),
        pin(
            &["account", "add", "--venue=binance", "--tier=LIVE", "--label=HEDGE"],
            "inline forms; --tier is case-insensitive",
        ),
        pin(
            &["account", "add", "--no-label", "--tier", "Demo", "--venue", "binance"],
            "the flags in another order; a mixed-case tier",
        ),
        pin(&["account", "rename", "--id", "7", "--label", "SWISS"], "account.rs usage line"),
        pin(&["account", "rename", "--id", "7", "--no-label"], "account rename --no-label"),
        pin(
            &["account", "rename", "--id", "7", "--label", "SWISS", "--dry-run"],
            "account rename rehearsed",
        ),
        pin(
            &["account", "set-tier", "--id", "7", "--tier", "demo"],
            "scripts/skills/arm-a-venue.md; docs/ops",
        ),
        pin(
            &["account", "set-tier", "--id", "7", "--tier", "live", "--dry-run"],
            "account set-tier rehearsed",
        ),
        pin(
            &["account", "set-tier", "--tier", "paper", "--id", "7"],
            "the flags in the other order",
        ),
        pin(
            &["account", "set-exposure", "--id", "7", "--max-exposure", "5000"],
            "account.rs usage line",
        ),
        pin(
            &["account", "set-exposure", "--id", "7", "--max-exposure", "none"],
            "set-exposure: `none` clears the ceiling",
        ),
        pin(
            &["account", "set-exposure", "--id", "7", "--max-exposure", "-5"],
            "a single-dash value is accepted by the reader (refused later by the store)",
        ),
        pin(
            &["account", "set-exposure", "--max-exposure=2500.5", "--id=7", "--dry-run"],
            "inline forms and a fractional figure",
        ),
        pin(
            &["account", "set-leverage", "--id", "11", "--leverage", "10"],
            "docs/ops/trading-any-symbol.md, the leverage section",
        ),
        pin(
            &["account", "set-leverage", "--id", "11", "--leverage", "none"],
            "set-leverage: `none` clears the leverage",
        ),
        pin(&["account", "activate", "--id", "7"], "scripts/skills/arm-a-venue.md"),
        pin(&["account", "activate", "--id", "7", "--dry-run"], "activate rehearsed"),
        pin(&["account", "deactivate", "--id", "7"], "docs/ops, skills: deactivate --id <N>"),
        pin(&["account", "deactivate", "--id", "7", "--dry-run"], "deactivate rehearsed"),
        pin(
            &["account", "rm", "--id", "7", "--confirm", "7"],
            "account rm with its typed confirm (the id)",
        ),
        pin(&["account", "rm", "--id", "7", "--confirm", "7", "--dry-run"], "account rm rehearsed"),
        pin(&["account", "rm", "--confirm=7", "--id=7"], "inline forms"),
    ]);
}

/// `secrets copy-hub-keys`, `secrets ibc-start`, `secrets ibkr-cp-login`: the launchers never run
/// anything in a sandbox (the driver or the install is missing), so they answer 1 or 4.
#[test]
fn secrets_copy_hub_keys_and_ibkr_launchers() {
    assert_accepted(&[
        pin(
            &["secrets", "copy-hub-keys", "--from-settings-dir", "old/settings"],
            "docs/ops: copy-hub-keys --from-settings-dir <old ..>",
        ),
        pin(
            &["secrets", "copy-hub-keys", "--from-settings-dir", "old/settings", "--dry-run"],
            "copy-hub-keys rehearsed",
        ),
        pin(
            &[
                "secrets",
                "copy-hub-keys",
                "--from-settings-dir",
                "old/settings",
                "--only",
                "datahub",
            ],
            "docs/ops: --only datahub",
        ),
        pin(
            &[
                "secrets",
                "copy-hub-keys",
                "--from-settings-dir",
                "old/settings",
                "--only",
                "gatewayhub",
                "--replace",
                "--dry-run",
            ],
            "every copy-hub-keys flag at once",
        ),
        pin_code(
            &[
                "secrets",
                "copy-hub-keys",
                "--from-settings-dir",
                "old/settings",
                "--only",
                "tradehub",
            ],
            2,
            "decision 0288: the tradehub verifies no hub key of its own",
        ),
        pin(
            &["secrets", "copy-hub-keys", "--from-settings-dir=old/settings", "--only=datahub"],
            "inline forms",
        ),
        pin(
            &[
                "secrets",
                "copy-hub-keys",
                "--from-settings-dir",
                "old/settings",
                "--only",
                "gatewayhub",
            ],
            "docs/ops/datahub-the CI box.md: --only gatewayhub",
        ),
        // ibkr-cp-login
        pin(&["secrets", "ibkr-cp-login"], "deploy/vike-ibkr-cpapi-login.service ExecStart="),
        pin(
            &["secrets", "ibkr-cp-login", "--check"],
            "docs/ops/ibkr-cpapi-gateway.md: ExecCondition",
        ),
        pin(&["secrets", "ibkr-cp-login", "--tier", "live"], "docs/ops/ibkr-cpapi-gateway.md"),
        pin(
            &["secrets", "ibkr-cp-login", "--check", "--tier", "live"],
            "docs/ops/ibkr-cpapi-gateway.md: the live probe",
        ),
        pin(&["secrets", "ibkr-cp-login", "--tier", "demo"], "the explicit default tier"),
        pin(
            &["secrets", "ibkr-cp-login", "--check", "--tier=LIVE"],
            "inline; a tier word is case-insensitive",
        ),
        pin(&["secrets", "ibkr-cp-login", "--tier", "Live", "--check"], "flags in the other order"),
        // ibc-start
        pin(&["secrets", "ibc-start", "--check"], "docs/ops/ibkr-*.md: ibc-start --check"),
        pin(&["secrets", "ibc-start", "--check", "--tier", "live"], "docs/ops/ibkr-*.md"),
        pin(
            &[
                "secrets",
                "ibc-start",
                "--root",
                "bin/ibkr-gateway",
                "--gateway-version",
                "1045",
                "--java-path",
                "jre/bin",
            ],
            "grammar.rs: the three required operands",
        ),
        pin(
            &[
                "secrets",
                "ibc-start",
                "--root",
                "bin/ibkr-gateway",
                "--gateway-version",
                "1045",
                "--java-path",
                "jre/bin",
                "--tier",
                "live",
            ],
            "the same for the live gateway",
        ),
        pin(
            &[
                "secrets",
                "ibc-start",
                "--root=bin/ibkr-gateway",
                "--gateway-version=10.37",
                "--java-path=jre/bin",
                "--tier=demo",
            ],
            "inline forms; a dotted version",
        ),
        pin(
            &[
                "secrets",
                "ibc-start",
                "--java-path",
                "jre/bin",
                "--gateway-version",
                "1045",
                "--root",
                "bin/ibkr-gateway",
            ],
            "the operands in another order",
        ),
    ]);
}
