//! The operator, deploy and documentation command lines of `config`, `secrets`, `account`,
//! `backend`, `gatewayhub`, `report`, `research`, `init`, `indicators`, `surface`, `strategy sdk-pins` and the
//! top-level help/version tokens, pinned as ACCEPTED (decision 0155).
//!
//! Written against the hand-rolled `Flags` parsers and run UNCHANGED against the `clap` ones: the
//! only question each line asks is whether the argument reader let it through (`common::accepted`
//! explains the sandbox, and why "not exit 2" is that question). A sandbox has an EMPTY settings
//! directory, so most lines go on to a clean `1` ("no store") or `3` (a refused loopback dial) AFTER
//! the reader accepted them; that is fine, and it is why each argv here is also chosen to be fully
//! valid, so that no post-parse refusal answers `2`. The lines that are REFUSED on purpose (the
//! retired top-level verbs, a removed flag, a value on argv, a spelling stage 5 renamed or moved —
//! `secrets list`, `secrets accounts`, `access list`, ..) are pinned as refused so a rewrite keeps
//! refusing them, and `config` with no or an unknown verb is pinned at `1`, not `2`.

use crate::common;

use common::accepted::{assert_accepted, pin, pin_code};

/// `-h` / `--help` / `help` / `-V` / `--version` at the top: every trailing token is ignored.
#[test]
fn top_level_help_and_version() {
    assert_accepted(&[
        pin_code(&["-h"], 0, "dispatch: the short help"),
        pin_code(&["--help"], 0, "dispatch: the long help, which scripts/cli_mcp_smoke.sh asserts"),
        pin_code(&["help"], 0, "dispatch: the word form"),
        pin_code(&["help", "config"], 0, "dispatch ignores whatever follows `help`"),
        pin_code(&["--help", "--json", "extra"], 0, "dispatch ignores whatever follows --help"),
        pin_code(&["-V"], 0, "dispatch: the short version, an installer's first probe"),
        pin_code(&["--version"], 0, "dispatch: the long version"),
        pin_code(&["--version", "extra"], 0, "dispatch ignores whatever follows --version"),
    ]);
}

/// Refused ON PURPOSE (exit 2): the retired top-level verbs ignore everything after their name, an
/// unknown verb and a bare `vike-trader` are usage errors, and the removed and renamed spellings are
/// refused by name. `config` with no verb or an unknown verb is `1`, not `2` (the old dispatcher's
/// rung).
#[test]
fn retired_and_refused_on_purpose() {
    assert_accepted(&[
        pin_code(&["sweep"], 2, "lib.rs RETIRED_COMMANDS: bare"),
        pin_code(&["sweep", "--help"], 2, "retired verbs answer 2 even for --help"),
        pin_code(&["sweep", "-h"], 2, "retired verbs answer 2 even for -h"),
        pin_code(
            &["sweep", "--profile", "sweep.toml", "--rank-by", "sharpe"],
            2,
            "the retired message's own `was:` line",
        ),
        pin_code(
            &["sweep", "--no-such-flag", "=", "--"],
            2,
            "everything after a retired verb is ignored",
        ),
        pin_code(&["walkforward"], 2, "lib.rs RETIRED_COMMANDS: bare"),
        pin_code(&["walkforward", "--help"], 2, "retired verbs answer 2 even for --help"),
        pin_code(
            &["walkforward", "--profile", "wf.toml"],
            2,
            "the retired message's own `was:` line",
        ),
        pin_code(&["study"], 2, "lib.rs RETIRED_COMMANDS: bare"),
        pin_code(&["study", "--help"], 2, "the top-level study stays retired for --help"),
        pin_code(
            &[
                "study",
                "--study",
                "NAME",
                "--recipe",
                "recipe.toml",
                "--from",
                "2026-01-01",
                "--to",
                "2026-02-01",
            ],
            2,
            "the retired message's own `was:` line",
        ),
        pin_code(&["study", "--study=NAME", "--json"], 2, "inline form after a retired verb"),
        pin_code(&[], 2, "dispatch: no verb prints help on the usage rung"),
        pin_code(&["definitely-not-a-verb"], 2, "dispatch: an unknown verb (cli_mcp_smoke.sh)"),
        pin_code(&["mcp"], 2, "decision 0252: the server is `vike-mcp`, with no alias here"),
        pin_code(&["mcp", "--help"], 2, "decision 0252: unknown as any other word"),
        pin_code(&["--json"], 2, "dispatch: a flag where the verb belongs is an unknown command"),
        pin_code(&["secrets"], 2, "secrets grammar: a subcommand is required"),
        pin_code(
            &["secrets", "template"],
            2,
            "TEMPLATE_REMOVED: refused by name (cli_mcp_smoke.sh)",
        ),
        pin_code(&["secrets", "ls", "--file", "x"], 2, "FILE_FLAG_REMOVED: refused by name"),
        // Stage 5 (the owner's ruling 2 moved the account table to `account`): every retired
        // spelling is a hidden word refused by name, naming what replaced it
        // (`crates/vike-trader/src/refusals.rs`'s `RefusalCliRetiredSpelling`); the word disables its own help,
        // so `--help` after it is refused too.
        pin_code(&["secrets", "list"], 2, "SecretsList: refused naming `secrets ls`"),
        pin_code(&["secrets", "list", "--help"], 2, "a retired word answers 2 for --help"),
        pin_code(
            &["secrets", "delete", "BINANCE_LIVE_API_KEY", "--confirm", "BINANCE_LIVE_API_KEY"],
            2,
            "SecretsDelete: refused naming `secrets rm`, quoting nothing",
        ),
        pin_code(&["secrets", "delete", "--help"], 2, "a retired word answers 2 for --help"),
        pin_code(&["secrets", "accounts"], 2, "SecretsAccounts: refused naming `account ls`"),
        pin_code(&["secrets", "accounts", "--help"], 2, "a retired word answers 2 for --help"),
        pin_code(
            &["secrets", "account", "add", "--venue", "binance", "--tier", "demo", "--no-label"],
            2,
            "SecretsAccount: refused naming `account add`",
        ),
        pin_code(
            &["secrets", "account", "remove", "--id", "7", "--confirm", "7"],
            2,
            "SecretsAccount: refused naming `account rm`",
        ),
        pin_code(&["secrets", "account", "--help"], 2, "a retired word answers 2 for --help"),
        pin_code(&["secrets", "account", "add", "--help"], 2, "everything after it is ignored"),
        pin_code(
            &["secrets", "set-book", "--id", "7", "--venue-account-id", "1234567"],
            2,
            "SecretsSetBook: refused naming `account set-book`",
        ),
        pin_code(&["secrets", "set-book", "--help"], 2, "a retired word answers 2 for --help"),
        pin_code(&["secrets", "confirm"], 2, "SecretsConfirm: refused naming `account confirm`"),
        pin_code(&["secrets", "confirm", "--help"], 2, "a retired word answers 2 for --help"),
        pin_code(
            &["secrets", "set", "--account", "7", "API_KEY"],
            2,
            "SecretsSetAccountFlag: refused naming `secrets set --id`, quoting nothing",
        ),
        pin_code(
            &["secrets", "set", "--account=7", "API_KEY", "--from-env=SECRET_VAR"],
            2,
            "the inline `--account=7` is refused the same way",
        ),
        pin_code(&["secrets", "ls", "--account", "7"], 2, "--account is refused on every sub-verb"),
        pin_code(&["account", "ls", "--account", "7"], 2, "...and on every `account` verb"),
        pin_code(
            &["account", "remove", "--id", "7", "--confirm", "7"],
            2,
            "AccountRemove: refused naming `account rm`",
        ),
        pin_code(&["account", "remove", "--help"], 2, "a retired word answers 2 for --help"),
        pin_code(&["access", "list"], 2, "AccessList: refused naming `access ls`"),
        pin_code(&["access", "list", "--help"], 2, "a retired word answers 2 for --help"),
        pin_code(&["account"], 2, "account grammar: a subcommand is required"),
        pin_code(
            &["account", "--venue", "binance", "--tier", "Demo", "--no-label", "add"],
            2,
            "the ACTION is a sub-verb now, no longer a positional: a flag before it is unknown",
        ),
        pin_code(
            &["secrets", "set", "BINANCE_LIVE_API_KEY", "notavalue"],
            2,
            "ARGV_VALUE_REFUSAL: a value on argv is refused",
        ),
        pin_code(&["backend"], 2, "node/mod.rs parse: a subcommand is required"),
        pin_code(&["datahub"], 2, "decision 0288: the `datahub` verb is retired, an unknown verb"),
        pin_code(&["gatewayhub"], 2, "gatewayhub parse: a subcommand is required"),
        pin_code(&["research"], 2, "research.rs: a subcommand is required"),
        pin_code(
            &[
                "config",
                "set",
                "preferences.log_file_level",
                "warn",
                "--confirm",
                "preferences.log_file_level",
            ],
            2,
            "config set: --confirm was removed (0086)",
        ),
        pin_code(
            &["config", "recorder"],
            2,
            "RefusalCliRetiredConfigSpelling: `profile ls recorder`",
        ),
        pin_code(
            &["config", "activate", "--help"],
            2,
            "RefusalCliRetiredConfigSpelling, --help too",
        ),
        pin_code(
            &["config", "deactivate", "run"],
            2,
            "RefusalCliRetiredConfigSpelling: `profile deactivate`",
        ),
        pin_code(
            &["config", "delete-profile", "run", "a", "--yes"],
            2,
            "RefusalCliRetiredConfigSpelling",
        ),
        pin_code(&["config", "bootstrap-daemon", "x"], 2, "RefusalCliRetiredConfigSpelling"),
        pin_code(&["config", "bootstrap-recorder", "x"], 2, "RefusalCliRetiredConfigSpelling"),
        pin_code(&["config", "bootstrap-run", "x"], 2, "RefusalCliRetiredConfigSpelling"),
        pin_code(&["config", "set-mount-param", "--help"], 2, "RefusalCliRetiredConfigSpelling"),
        pin_code(
            &["config", "set-mount-max-leverage", "--help"],
            2,
            "RefusalCliRetiredConfigSpelling",
        ),
        pin_code(
            &["config", "delete-operator-instrument", "x"],
            2,
            "RefusalCliRetiredConfigSpelling",
        ),
        pin_code(
            &["config", "rename-symbol", "--account", "4", "--from", "A", "--to", "B"],
            2,
            "RefusalCliRetiredConfigSpelling: `--id`",
        ),
        pin_code(
            &["config", "profile", "create", "daemon", "x", "--strategy-file", "a.rs"],
            2,
            "RefusalCliRetiredConfigSpelling: `--strategy`",
        ),
        pin_code(
            &["config", "profile", "create", "daemon", "x", "--interval-ms", "60000"],
            2,
            "RefusalCliRetiredConfigSpelling: `--interval`",
        ),
        pin_code(
            &["indicators", "--name", "sma", "--category", "trend"],
            2,
            "--name XOR --category",
        ),
        pin_code(
            &[
                "research", "study", "--study", "s", "--recipe", "r.toml", "--from", "a", "--to",
                "b", "--store", "x",
            ],
            2,
            "study: --store names a path on the backend's box",
        ),
    ]);
}

/// `-h` / `--help` on every verb path of this file's verbs: exit 0, never the sentinel.
#[test]
fn help_for_every_verb_path() {
    assert_accepted(&[
        pin_code(&["config", "--help"], 0, "config.rs run: the verb list"),
        pin_code(&["config", "-h"], 0, "config.rs run: short"),
        pin_code(&["config", "help"], 0, "config.rs run: the word form"),
        pin_code(&["config", "show", "--help"], 0, "config show"),
        pin_code(&["config", "show", "-h"], 0, "config show, short"),
        pin_code(&["config", "check", "--help"], 0, "config check"),
        pin_code(&["config", "check", "-h"], 0, "config check, short"),
        pin_code(&["config", "set", "--help"], 0, "config set"),
        pin_code(&["config", "set", "-h"], 0, "config set, short"),
        pin_code(&["config", "unset", "--help"], 0, "config unset"),
        pin_code(&["config", "unset", "-h"], 0, "config unset, short"),
        pin_code(
            &["config", "profile", "ls", "recorder", "--help"],
            0,
            "config profile ls recorder",
        ),
        pin_code(&["config", "profile", "activate", "--help"], 0, "config profile activate"),
        pin_code(&["config", "profile", "activate", "-h"], 0, "config profile activate, short"),
        pin_code(&["config", "profile", "deactivate", "--help"], 0, "config profile deactivate"),
        pin_code(&["config", "profile", "rm", "--help"], 0, "config profile rm"),
        pin_code(
            &["config", "profile", "create", "daemon", "--help"],
            0,
            "config profile create daemon",
        ),
        pin_code(
            &["config", "profile", "create", "recorder", "--help"],
            0,
            "config profile create recorder",
        ),
        pin_code(&["config", "profile", "create", "run", "--help"], 0, "config profile create run"),
        pin_code(&["config", "profile", "--help"], 0, "config profile: the group"),
        pin_code(&["config", "profile", "create", "--help"], 0, "config profile create"),
        pin_code(&["config", "profile", "mount", "--help"], 0, "config profile mount"),
        pin_code(&["config", "profile", "mount", "set-param", "--help"], 0, "mount set-param"),
        pin_code(&["config", "profile", "mount", "set-max-leverage", "-h"], 0, "set-max-leverage"),
        pin_code(
            &["config", "profile", "mount", "set-not-active-policy", "-h"],
            0,
            "set-not-active-policy",
        ),
        pin_code(&["config", "operator-instrument", "rm", "--help"], 0, "operator-instrument rm"),
        pin_code(&["secrets", "--help"], 0, "secrets grammar: the roster"),
        pin_code(&["secrets", "-h"], 0, "secrets grammar: short"),
        pin_code(&["secrets", "help"], 0, "secrets grammar: the word form"),
        pin_code(&["secrets", "ls", "--help"], 0, "secrets ls"),
        pin_code(&["secrets", "path", "-h"], 0, "secrets path"),
        pin_code(
            &["secrets", "set", "--help"],
            0,
            "secrets set (the help arm precedes the KEY arm)",
        ),
        pin_code(&["secrets", "set", "-h"], 0, "secrets set, short"),
        pin_code(&["secrets", "rm", "--help"], 0, "secrets rm"),
        pin_code(&["secrets", "init", "--help"], 0, "secrets init"),
        pin_code(&["secrets", "copy-hub-keys", "--help"], 0, "secrets copy-hub-keys"),
        pin_code(&["secrets", "ibc-start", "--help"], 0, "docs/ops: `secrets ibc-start --help`"),
        pin_code(&["secrets", "ibkr-cp-login", "--help"], 0, "secrets ibkr-cp-login"),
        pin_code(&["account", "--help"], 0, "account grammar: the roster"),
        pin_code(&["account", "-h"], 0, "account grammar: short"),
        pin_code(&["account", "help"], 0, "account grammar: the word form"),
        pin_code(&["account", "ls", "--help"], 0, "account ls"),
        pin_code(&["account", "add", "--help"], 0, "account add"),
        pin_code(&["account", "rename", "--help"], 0, "account rename"),
        pin_code(&["account", "set-tier", "--help"], 0, "account set-tier"),
        pin_code(&["account", "set-exposure", "--help"], 0, "account set-exposure"),
        pin_code(&["account", "set-leverage", "--help"], 0, "account set-leverage"),
        pin_code(&["account", "set-symbol", "--help"], 0, "account set-symbol"),
        pin_code(&["account", "set-fact", "--help"], 0, "account set-fact"),
        pin_code(&["account", "deactivate", "--help"], 0, "account deactivate"),
        pin_code(&["account", "activate", "--help"], 0, "account activate"),
        pin_code(&["account", "rm", "--help"], 0, "account rm"),
        pin_code(&["account", "copy-credentials", "--help"], 0, "account copy-credentials"),
        pin_code(&["account", "set-book", "--help"], 0, "account set-book"),
        pin_code(&["account", "confirm", "--help"], 0, "account confirm"),
        pin_code(&["access", "ls", "--help"], 0, "access ls, the spelling `access list` became"),
        pin_code(&["backend", "--help"], 0, "node/mod.rs: skills/connect-to-a-node.md"),
        pin_code(&["backend", "-h"], 0, "backend, short"),
        pin_code(&["backend", "help"], 0, "backend, the word form"),
        pin_code(&["backend", "mint-missing", "--help"], 0, "backend mint-missing"),
        pin_code(&["backend", "probe-copy", "--help"], 0, "backend probe-copy"),
        pin_code(&["backend", "connect", "--help"], 0, "backend connect, no HOST needed for help"),
        pin_code(&["backend", "status", "--help"], 0, "backend status"),
        pin_code(&["backend", "disconnect", "--help"], 0, "backend disconnect"),
        pin_code(&["backend", "ping", "--help"], 0, "backend ping"),
        pin_code(&["gatewayhub", "--help"], 0, "gatewayhub"),
        pin_code(&["gatewayhub", "-h"], 0, "gatewayhub, short"),
        pin_code(&["gatewayhub", "help"], 0, "gatewayhub, the word form"),
        pin_code(&["gatewayhub", "setup", "--help"], 0, "gatewayhub setup"),
        pin_code(&["report", "--help"], 0, "report"),
        pin_code(&["report", "-h"], 0, "report, short"),
        pin_code(&["research", "--help"], 0, "research"),
        pin_code(&["research", "-h"], 0, "research, short"),
        pin_code(&["research", "help"], 0, "research, the word form"),
        pin_code(&["research", "study", "--help"], 0, "research study"),
        pin_code(&["research", "study", "-h"], 0, "research study, short"),
        pin_code(&["init", "--help"], 0, "init"),
        pin_code(&["init", "-h"], 0, "init, short"),
        pin_code(&["indicators", "--help"], 0, "indicators"),
        pin_code(&["indicators", "-h"], 0, "indicators, short"),
        pin_code(&["surface", "--help"], 0, "surface"),
        pin_code(&["surface", "-h"], 0, "surface, short"),
    ]);
}

/// `backend mint-missing | connect | status | disconnect | ping` and `gatewayhub setup`; the verbs
/// decision 0288 retired (`backend setup | admin-key`, `datahub setup | control-key`) are refused.
#[test]
fn backend_and_datahub() {
    assert_accepted(&[
        pin(&["backend", "mint-missing"], "deploy/docker/entrypoint.sh: at every server start"),
        pin(
            &[
                "backend",
                "probe-copy",
                "--into",
                "probe/settings",
                "--drop-key",
                "VIKE_STRATEGY_BUILDER_KEY",
                "--paper-accounts",
                "--numeric-key",
                "VIKE_TELEGRAM_ALLOWED_CHAT_IDS",
            ],
            "deploy/docker/vikectl's probe_copy: a pre-flight's settings copy, no sqlite3 (a box's \
             vikectl from before row 7.1 still drops the retired builder key row)",
        ),
        pin_code(&["backend", "setup"], 2, "decision 0288: retired, `mint-missing` mints"),
        pin_code(&["backend", "admin-key"], 2, "decision 0288: no hub reads an admin key"),
        pin_code(&["datahub", "setup"], 2, "decision 0288: the `datahub` verb is retired"),
        pin_code(&["datahub", "control-key"], 2, "decision 0288: no key is handed to a pipe"),
        pin(
            &["backend", "connect", "my-node", "--no-tunnel"],
            "node/mod.rs: --no-tunnel, HOST positional",
        ),
        pin(
            &["backend", "connect", "127.0.0.1", "--port", "7879", "--no-tunnel"],
            "docs/ops: `connect HOST --port N --no-tunnel`",
        ),
        pin(&["backend", "connect", "127.0.0.1", "--port=7879", "--no-tunnel"], "inline --port"),
        pin(
            &["backend", "connect", "--port", "7879", "--no-tunnel", "127.0.0.1"],
            "the HOST positional last, after the flags",
        ),
        pin(
            &["backend", "connect", "the CI box", "--server-project", "/srv/vike", "--no-tunnel"],
            "connect-to-a-node.md: `connect <host> --server-project DIR`",
        ),
        pin(&["backend", "connect", "--invitation"], "a guest's paste, the line on stdin"),
        pin_code(&["backend", "client-keys"], 2, "decision 0288: no shared key is handed over"),
        pin_code(
            &["backend", "connect", "the CI box", "--manual"],
            2,
            "decision 0288: --manual is gone",
        ),
        pin(
            &["backend", "connect", "the CI box"],
            "connect-to-a-node.md: `connect <host>` (no store: 1)",
        ),
        pin(
            &["backend", "connect", "user@my-node", "--port", "7879"],
            "an ssh destination with user@",
        ),
        pin(&["backend", "status"], "connect-to-a-node.md; entrypoint-thin.sh"),
        pin(&["backend", "disconnect"], "connect-to-a-node.md: close the forward"),
        pin(
            &["backend", "disconnect", "--port", "65001"],
            "node/mod.rs: --port on disconnect (an unused port: pkill matches nothing)",
        ),
        pin(&["backend", "ping", "--addr", "127.0.0.1:1"], "node/ping.rs: dial an address"),
        pin(&["backend", "ping", "--addr=127.0.0.1:1", "--json"], "ping --json, inline --addr"),
        pin(&["backend", "ping"], "ping with the resolved default address"),
        // gatewayhub
        pin(&["gatewayhub", "setup"], "decision 0164 verdict 6: mint the gatewayhub pair"),
        pin(
            &["gatewayhub", "setup", "--rotate"],
            "decision 0164 verdict 6: `gatewayhub setup --rotate`",
        ),
    ]);
}

/// `report` (a stored run, the schema; the two retired spellings) and `research study`.
#[test]
fn report_and_research_study() {
    assert_accepted(&[
        pin_code(&["report", "--schema"], 0, "report.rs USAGE: no run, no node, no key"),
        pin(&["report", "run:@last"], "report.rs USAGE: the @last selector (no run: 1)"),
        pin(&["report", "run:@last:backtest"], "report.rs USAGE: @last:<kind>"),
        pin(&["report", "run:20260101-abc-1"], "report.rs USAGE: a run id or unique prefix"),
        pin(&["report", "run:baseline/momentum"], "a bare mark spelled with `/`"),
        pin(&["report", "run:@baseline"], "report.rs USAGE: a @mark"),
        pin(&["report", "run:@last", "--json"], "report.rs USAGE: --json"),
        pin(
            &["report", "run:@last", "--breakdown", "day"],
            "docs: report run:<run> --breakdown day",
        ),
        pin(&["report", "run:@last", "--breakdown", "month", "--json"], "report.rs USAGE: month"),
        pin(&["report", "run:@last", "--breakdown=day"], "inline --breakdown"),
        pin(&["report", "--breakdown", "day", "run:@last"], "the selector after the flag"),
        pin(&["report", "--json", "run:@last", "--breakdown", "day"], "flags around the selector"),
        pin(&["report", "run:run=with-equals"], "a selector containing `=` is put back whole"),
        pin(&["report", "run:@last", "--html", "out.html"], "report.rs USAGE: a run's HTML page"),
        pin(
            &["report", "run:@last:forward", "--cash", "5000", "--without-foreign"],
            "a forward run takes the account knobs (a stored one refuses them once read)",
        ),
        // The ACCOUNT source (2026-11-18). A sandbox holds no `config.node_addr`, so each accepted line
        // ends in 1 before it dials anything.
        pin(&["report", "account:binance/MAIN"], "docs: report account:<venue>/<LABEL>"),
        pin(
            &["report", "account:binance"],
            "report.rs USAGE: <venue> alone, the unlabelled account",
        ),
        pin(
            &["report", "account:binance/DEFAULT", "--from", "2026-11-01", "--to", "2026-11-18"],
            "report.rs USAGE: the window, as dates",
        ),
        pin(
            &[
                "report",
                "account:binance/MAIN",
                "--cash",
                "5000",
                "--periods-per-year",
                "365",
                "--mark-to-market",
                "--interval",
                "5m",
                "--without-foreign",
                "--name",
                "mine",
                "--html",
                "out.html",
            ],
            "every account knob",
        ),
        pin(&["report", "account:binance/MAIN", "--json"], "report.rs USAGE: --json"),
        // `--compare <A> <B>` (2026-11-18): a sandbox holds no run, so each accepted line ends in 1.
        pin_code(&["report", "--schema", "--compare"], 0, "the comparison document's shape"),
        pin(
            &["report", "--compare", "run:@last", "account:binance/MAIN"],
            "docs: report --compare run:<backtest> account:<venue>/<LABEL>",
        ),
        pin(
            &["report", "--compare", "run:@last", "run:@last:forward", "--json"],
            "docs: report --compare run:<backtest> run:<forward-run>",
        ),
        pin(
            &[
                "report",
                "--compare",
                "account:binance/MAIN",
                "account:bybit/DEMO",
                "--from",
                "2026-11-01",
                "--to",
                "2026-11-18",
                "--html",
                "c.html",
            ],
            "two accounts over one window",
        ),
        // RETIRED 2026-11-18 (owner): a bare selector and the live-journal `--node` are refused on the
        // usage rung, naming the spelling that replaced each, in every form they used to be accepted in.
        pin_code(&["report", "@last"], 2, "report.rs: a bare selector is retired"),
        pin_code(&["report", "-1"], 2, "a single-dash positional is a (retired) bare selector"),
        pin_code(&["report", "help"], 2, "`help` is a (retired) bare selector, not a help word"),
        pin_code(
            &["report", "--node", "127.0.0.1:1"],
            2,
            "report.rs: the live-journal door is retired",
        ),
        pin_code(&["report", "--node=127.0.0.1:1", "--json"], 2, "inline --node"),
        pin_code(
            &["report", "--node", "127.0.0.1:1", "--cash=10000", "--periods-per-year=252"],
            2,
            "every live flag beside the retired door",
        ),
        // research study (the recipe file is missing, so the reader's acceptance ends in 1)
        pin(
            &[
                "research",
                "study",
                "--study",
                "cohort",
                "--recipe",
                "recipe.toml",
                "--from",
                "2026-01-01",
                "--to",
                "2026-02-01",
            ],
            "study.rs USAGE: the four required flags",
        ),
        pin(
            &[
                "research",
                "study",
                "--study",
                "cohort",
                "--recipe",
                "recipe.toml",
                "--from",
                "2026-01-01T00",
                "--to",
                "1767225600",
                "--addr",
                "127.0.0.1:1",
            ],
            "study.rs USAGE: --addr, an hour spelling and bare unix seconds",
        ),
        pin(
            &[
                "research",
                "study",
                "--study",
                "cohort",
                "--recipe",
                "recipe.toml",
                "--from",
                "a",
                "--to",
                "b",
                "--json",
            ],
            "study.rs USAGE: --json",
        ),
        pin(
            &[
                "research",
                "study",
                "--study=cohort",
                "--recipe=recipe.toml",
                "--from=2026-01-01",
                "--to=2026-02-01",
                "--addr=127.0.0.1:1",
            ],
            "inline forms of every valued flag",
        ),
        pin(
            &[
                "research",
                "study",
                "--to",
                "b",
                "--from",
                "a",
                "--recipe",
                "recipe.toml",
                "--study",
                "cohort",
            ],
            "the flags in another order",
        ),
    ]);
}

/// `init`, `indicators`, `surface`, `strategy sdk-pins`: the offline verbs.
#[test]
fn init_indicators_surface() {
    assert_accepted(&[
        pin(&["init"], "README.md; scripts/mirror_readme.md: scaffold user_data/"),
        pin(&["init", "--dry-run"], "init/mod.rs USAGE"),
        pin(&["init", "--reset"], "init/mod.rs USAGE"),
        pin(&["init", "--json"], "init/mod.rs USAGE"),
        pin(&["init", "--dir", "scaffold"], "init/mod.rs USAGE: --dir PATH (relative here)"),
        pin(&["init", "--dir=scaffold"], "inline --dir"),
        pin(
            &["init", "--dir", "scaffold", "--reset", "--dry-run", "--json"],
            "every init flag at once",
        ),
        pin_code(&["indicators"], 0, "indicators.rs USAGE: the grouped listing"),
        pin_code(&["indicators", "--json"], 0, "indicators.rs USAGE: machine rows"),
        pin(&["indicators", "--name", "sma"], "indicators.rs USAGE: one indicator (or why not)"),
        pin(&["indicators", "--name=sma", "--json"], "inline --name, with --json"),
        pin(
            &["indicators", "--category", "Trend"],
            "indicators.rs USAGE: a category (case-insensitive)",
        ),
        pin(&["indicators", "--category=trend", "--json"], "inline --category, lowercase"),
        pin(
            &["indicators", "--category", "not-a-category"],
            "an unknown category is a run failure (1)",
        ),
        pin_code(&["surface", "--list"], 0, "release.yml / surface.rs: the asset names"),
        pin_code(&["surface"], 0, "surface.rs: print every asset to stdout"),
        pin_code(
            &["surface", "--out", "dist"],
            0,
            "release.yml: `surface --out DIR` (relative here)",
        ),
        pin_code(&["surface", "--out=dist"], 0, "inline --out"),
        pin_code(&["surface", "--list", "--out", "dist"], 0, "--list wins and writes nothing"),
        pin_code(
            &["strategy", "sdk-pins"],
            0,
            "deploy/docker/vikectl's sdk_pins: a deploy's read of the pins",
        ),
    ]);
}

/// Command lines that WERE accepted by the hand-rolled readers and are REFUSED now, each by a row of
/// decision 0155's rule table (verdict 3): a flag given twice that is not repeatable used to
/// overwrite silently (last wins) and is refused with `clap`'s wording; a switch given a value, a
/// single-dash token that is not a number as a value, and every usage error's exit code (2, where
/// `config` used to exit 1) are the other rows. They are pinned here as REFUSED so a rewrite cannot
/// make them silently accepted again. Moved out of the accepted tests above, unchanged otherwise.
#[test]
fn what_decision_0155_refuses_now() {
    assert_accepted(&[
        pin_code(&["config"], 2, "config.rs run: a missing verb is FAILURE (1), not usage"),
        pin_code(&["config", "no-such-verb"], 2, "config.rs run: an unknown verb is FAILURE (1)"),
        pin_code(
            &["config", "show", "--filter", "-policy"],
            2,
            "a single-dash token is a VALUE (args.rs)",
        ),
        pin_code(
            &["config", "show", "--filter", "first", "--filter", "second", "--json", "--json"],
            2,
            "repeated flags: last wins, a repeated switch is fine",
        ),
        pin_code(
            &["config", "show", "--section", "files", "--section", "env"],
            2,
            "repeated --section: last wins",
        ),
        pin_code(&["config", "check", "--json", "--json"], 2, "a repeated switch"),
        pin_code(
            &[
                "config",
                "profile",
                "create",
                "daemon",
                "last-wins",
                "--strategy",
                "nothing.rhai",
                "--venue",
                "okx",
                "--venue",
                "binance",
                "--asset-class",
                "CryptoSpot",
                "--symbol",
                "A",
                "--symbol",
                "BTCUSDT",
                "--dry-run",
            ],
            2,
            "repeated valued flags: last wins",
        ),
        pin_code(
            &[
                "config",
                "profile",
                "create",
                "recorder",
                "lw",
                "--store",
                "a",
                "--store",
                "history",
                "--venue",
                "binance",
                "--symbols",
                "X",
                "--symbols",
                "BTCUSDT",
            ],
            2,
            "repeated --store: last wins; a later --symbols replaces an earlier one",
        ),
        pin_code(
            &["secrets", "set", "BINANCE_LIVE_API_KEY", "--from-env", "A", "--from-env", "B"],
            2,
            "a repeated --from-env: last wins",
        ),
        pin_code(
            &["account", "deactivate", "--id", "7", "--id", "8"],
            2,
            "a repeated --id: last wins",
        ),
        pin_code(
            &["backend", "ping", "--addr", "127.0.0.1:1", "--addr", "127.0.0.1:7879"],
            2,
            "a repeated --addr: last wins",
        ),
        pin_code(
            &["report", "--cash", "1", "--cash", "2", "--node", "127.0.0.1:1"],
            2,
            "repeated --cash: last wins",
        ),
        pin_code(
            &[
                "research",
                "study",
                "--study",
                "cohort",
                "--recipe",
                "recipe.toml",
                "--from",
                "a",
                "--to",
                "b",
                "--json=1",
            ],
            2,
            "ACCIDENTAL: study's --json ignores an inline value (no no_value call)",
        ),
        pin_code(
            &[
                "research",
                "study",
                "--study",
                "x",
                "--study",
                "cohort",
                "--recipe",
                "recipe.toml",
                "--from",
                "a",
                "--to",
                "b",
            ],
            2,
            "a repeated --study: last wins",
        ),
        pin_code(&["init", "--dir", "a", "--dir", "scaffold"], 2, "a repeated --dir: last wins"),
        pin_code(&["init", "--json", "--json"], 2, "a repeated switch"),
        pin_code(
            &["indicators", "--name", "rsi", "--name", "sma"],
            2,
            "a repeated --name: last wins",
        ),
        pin_code(&["surface", "--out", "a", "--out", "dist"], 2, "a repeated --out: last wins"),
    ]);
}
