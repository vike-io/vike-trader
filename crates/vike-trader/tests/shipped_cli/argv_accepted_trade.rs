//! The `trade` plane's command lines outside the `order` group (`status`, `halt`, `resume`, `health`, the
//! REPL entry, the `venue` and `account` words, `strategy reset-budget`, `position` and `strategy`), pinned
//! as ACCEPTED (decision 0155), and the pre-stage-5 spellings pinned as refused naming their replacement
//! (`assert_renamed`, which `argv_accepted_trade_order.rs` shares). The sandbox and the question each line
//! asks are the module doc of `crates/vike-trader/tests/shipped_cli/argv_accepted_data_trade.rs`.

use crate::argv_accepted_data_trade::DEAD;
use crate::common;

use common::accepted::{assert_accepted, pin, pin_code};

// ─── trade: status, halt, resume, and the REPL entry ─────────────────────────────────────────────

/// A pre-stage-5 spelling: refused on the usage rung (exit 2) with the `cli.trade.renamed` refusal,
/// whose `line` names the spelling that replaced it.
pub(super) fn assert_renamed(argv: &[&str], line: &str) {
    let (code, stderr) = common::accepted::run_in_sandbox(argv);
    let shown = argv.join(" ");
    assert_eq!(code, Some(2), "vike-trader {shown}: {stderr}");
    assert!(stderr.contains(line), "vike-trader {shown}: expected {line:?} in {stderr}");
}

/// `venue resume VENUE [--force]`: the per-venue twin of `resume` (decision 0180). Accepted lines
/// end at exit 1 (no device key in the sandbox) before a socket opens; a missing venue, an account where
/// a venue belongs and a missing `--node` are usage errors (exit 2). The group-less `resume-venue` it
/// was is refused naming it.
#[test]
fn trade_venue_resume() {
    assert_accepted(&[
        pin(&["trade", "venue", "resume", "bybit", "--node", DEAD, "--yes"], "venue resume VENUE"),
        pin(
            &[
                "trade",
                "venue",
                "resume",
                "--force",
                "bybit",
                "--node",
                DEAD,
                "-y",
                "--reason",
                "the link is back",
            ],
            "venue resume: --force before the venue, --reason LAST",
        ),
        pin_code(
            &["trade", "venue", "resume", "--node", DEAD, "--yes"],
            2,
            "the venue is required",
        ),
        pin_code(
            &["trade", "venue", "resume", "bybit/ALT", "--node", DEAD, "--yes"],
            2,
            "an account is not a venue",
        ),
        pin_code(&["trade", "venue", "resume", "bybit"], 2, "venue resume needs --node"),
    ]);
    assert_renamed(
        &["trade", "resume-venue", "bybit", "--node", DEAD, "--yes"],
        "vike-trader trade: error [cli.trade.renamed]: `trade resume-venue` is now `trade venue \
         resume`: use the new spelling",
    );
}

/// `account halt|reduce|resume ACCOUNT`: the per-account twins of `halt`/`resume`. Accepted lines end at
/// exit 1 (no device key in the sandbox) before a socket opens; a missing book, a route key where a book
/// belongs, a word that is no verb of the group and a missing `--node` are usage errors (exit 2).
#[test]
fn trade_account_state_words() {
    assert_accepted(&[
        pin(
            &["trade", "account", "halt", "binance/ALT", "--node", DEAD, "--yes"],
            "account halt ACCOUNT",
        ),
        pin(
            &["trade", "account", "reduce", "binance/ALT", "--node", DEAD, "--yes"],
            "account reduce ACCOUNT",
        ),
        pin(
            &[
                "trade",
                "account",
                "resume",
                "binance",
                "--node",
                DEAD,
                "-y",
                "--reason",
                "resumed after the refused snapshot",
            ],
            "account resume: a bare venue is its default account, --reason LAST",
        ),
        pin_code(&["trade", "account", "halt", "--node", DEAD, "--yes"], 2, "the book is required"),
        pin_code(
            &["trade", "account", "halt", "binance#ALT", "--node", DEAD, "--yes"],
            2,
            "a route key is not a book",
        ),
        pin_code(
            &["trade", "account", "pause", "binance/ALT", "--node", DEAD, "--yes"],
            2,
            "a word that is no verb of the group",
        ),
        pin_code(&["trade", "account", "halt", "binance/ALT"], 2, "needs --node"),
    ]);
}

/// `venue balance|open-orders|positions ACCOUNT`: the operator's read of an account at its venue. Accepted lines
/// end at exit 1 (no device key in the sandbox) before a socket opens; a missing account, a verb that is none, a
/// route key where an account belongs and a missing `--node` are usage errors (exit 2). The pre-stage-5 order, the
/// account before the read, is refused naming the verb-first spelling.
#[test]
fn trade_venue() {
    assert_accepted(&[
        pin(&["trade", "venue", "balance", "polymarket", "--node", DEAD], "venue balance ACCOUNT"),
        pin(
            &["trade", "venue", "open-orders", "hyperliquid/TESTNET", "--json", "--node", DEAD],
            "venue: open-orders, a labelled account, --json",
        ),
        pin(
            &["trade", "venue", "balance", "--node=127.0.0.1:1", "polymarket/DEFAULT"],
            "venue: inline --node before the account",
        ),
        pin_code(&["trade", "venue", "balance", "--node", DEAD], 2, "the account is required"),
        pin(
            &["trade", "venue", "positions", "polymarket", "--node", DEAD],
            "venue positions ACCOUNT (the third read)",
        ),
        pin_code(
            &["trade", "venue", "fills", "polymarket", "--node", DEAD],
            2,
            "a word that is no verb of the group",
        ),
        pin_code(
            &["trade", "venue", "balance", "polymarket#ALT", "--node", DEAD],
            2,
            "a route key is not an account",
        ),
        pin_code(&["trade", "venue", "balance", "polymarket"], 2, "venue needs --node"),
    ]);
    assert_renamed(
        &["trade", "venue", "polymarket", "balance", "--node", DEAD],
        "vike-trader trade venue: error [cli.trade.renamed]: `trade venue polymarket balance` is now \
         `trade venue balance polymarket`: use the new spelling",
    );
}

/// `account remove-symbol ACCOUNT SYMBOL` (decision 0205): give back one admitted symbol of one account. Accepted
/// lines end at exit 1 (no device key in the sandbox) before a socket opens; a missing symbol, a route key where a
/// book belongs, an empty symbol and a missing `--node` are usage errors (exit 2).
#[test]
fn trade_account_remove_symbol() {
    assert_accepted(&[
        pin(
            &[
                "trade",
                "account",
                "remove-symbol",
                "binance/ALT",
                "ETHUSDT.P",
                "--node",
                DEAD,
                "--yes",
            ],
            "account remove-symbol ACCOUNT SYMBOL",
        ),
        pin(
            &[
                "trade",
                "account",
                "remove-symbol",
                "binance",
                "SOLUSDT",
                "--node",
                DEAD,
                "-y",
                "--reason",
                "rotating symbols",
            ],
            "account remove-symbol: a bare venue is its default account, --reason LAST",
        ),
        pin_code(
            &["trade", "account", "remove-symbol", "binance/ALT", "--node", DEAD, "--yes"],
            2,
            "the symbol is required",
        ),
        pin_code(
            &[
                "trade",
                "account",
                "remove-symbol",
                "binance#ALT",
                "ETHUSDT",
                "--node",
                DEAD,
                "--yes",
            ],
            2,
            "a route key is not a book",
        ),
        pin_code(
            &["trade", "account", "remove-symbol", "binance/ALT", " ", "--node", DEAD, "--yes"],
            2,
            "an empty symbol names nothing",
        ),
        pin_code(
            &["trade", "account", "remove-symbol", "binance/ALT", "ETHUSDT"],
            2,
            "needs --node",
        ),
    ]);
}

/// `account restart ACCOUNT [--engine]` (decision 0314): restart one account in the running tradehub. Accepted lines
/// end at exit 1 (no device key in the sandbox) before a socket opens; a missing account, a route key where a book
/// belongs and a missing `--node` are usage errors (exit 2).
#[test]
fn trade_account_restart() {
    assert_accepted(&[
        pin(
            &["trade", "account", "restart", "dukascopy", "--node", DEAD, "--yes"],
            "account restart: a bare venue is its default account",
        ),
        pin(
            &["trade", "account", "restart", "bybit/ALT", "--engine", "--node", DEAD, "-y"],
            "account restart --engine",
        ),
        pin_code(
            &["trade", "account", "restart", "--node", DEAD, "--yes"],
            2,
            "the book is required",
        ),
        pin_code(
            &["trade", "account", "restart", "binance#ALT", "--node", DEAD, "--yes"],
            2,
            "a route key is not a book",
        ),
        pin_code(&["trade", "account", "restart", "binance/ALT", "--yes"], 2, "needs --node"),
    ]);
}

/// `strategy reset-budget MOUNT` (decision 0239): clear one mount's budget latch. Accepted lines end at exit 1 (no
/// device key in the sandbox) before a socket opens; a missing mount id, an empty one and a missing `--node` are usage
/// errors (exit 2).
#[test]
fn trade_strategy_reset_budget() {
    assert_accepted(&[
        pin(
            &["trade", "strategy", "reset-budget", "binance__BTCUSDT__1m", "--node", DEAD, "--yes"],
            "strategy reset-budget MOUNT",
        ),
        pin(
            &[
                "trade",
                "strategy",
                "reset-budget",
                "maker-a",
                "--node",
                DEAD,
                "-y",
                "--reason",
                "flat after the drill, budget re-armed",
            ],
            "strategy reset-budget: a controller id, --reason LAST",
        ),
        pin_code(
            &["trade", "strategy", "reset-budget", "--node", DEAD, "--yes"],
            2,
            "the mount is required",
        ),
        pin_code(
            &["trade", "strategy", "reset-budget", " ", "--node", DEAD, "--yes"],
            2,
            "an empty mount id names nothing",
        ),
        pin_code(&["trade", "strategy", "reset-budget", "maker-a"], 2, "needs --node"),
    ]);
}

/// `status` / `halt` / `resume`: three node-wide words with no group. With no device key in the
/// sandbox each ends at exit 1 before a socket opens.
#[test]
fn trade_status_halt_resume() {
    assert_accepted(&[
        pin(&["trade", "status", "--node", DEAD], "docs/ops: trade status --node"),
        pin(&["trade", "status", "--node", DEAD, "--json"], "trade status: --json"),
        pin(&["trade", "status", "--json", "--node", DEAD], "trade status: --json first"),
        pin(&["trade", "status", "--node=127.0.0.1:1", "--json"], "trade status: inline --node"),
        pin(
            &["trade", "status", "--node", "127.0.0.1:2", "--node", DEAD],
            "trade status: a repeated --node, last wins",
        ),
        pin(
            &[
                "trade",
                "halt",
                "--node",
                DEAD,
                "--yes",
                "--reason",
                "manual stop, incident 2026-09-10",
            ],
            "docs/ops/tradehub-container.md: halt with a one-argument reason",
        ),
        pin(&["trade", "halt", "--node", DEAD, "--yes"], "trade halt: --yes"),
        pin(&["trade", "halt", "--node", DEAD, "-y"], "trade halt: -y"),
        pin(&["trade", "halt", "--node", DEAD], "trade halt: no --yes"),
        pin(
            &["trade", "halt", "--yes", "--reason", "x", "--node", DEAD],
            "trade halt: --reason before --node",
        ),
        pin(
            &["trade", "halt", "--node=127.0.0.1:1", "--yes", "--reason=manual stop"],
            "trade halt: inline --node and --reason",
        ),
        pin(
            &["trade", "halt", "--node", DEAD, "--yes", "--reason", "-urgent"],
            "trade halt: a --reason beginning with a single dash is a value",
        ),
        pin(
            &["trade", "halt", "--node", DEAD, "--yes", "-y", "--yes"],
            "trade halt: --yes and -y repeated",
        ),
        pin(&["trade", "resume", "--node", DEAD], "docs/ops: trade resume --node"),
        pin(&["trade", "resume", "--node", DEAD, "--yes"], "trade resume: --yes"),
        pin(
            &["trade", "resume", "--node", DEAD, "-y", "--reason", "back to active"],
            "trade resume: -y and --reason",
        ),
        pin(
            &["trade", "resume", "--node=127.0.0.1:1", "--reason=back"],
            "trade resume: inline spellings",
        ),
    ]);
}

/// `health`: a node-wide READ word with no group. The sandbox holds no device key, so the plain line is
/// REFUSED at the refused rung (4) before a socket opens: a missing key is not a verdict, and exit 2
/// would be this verb's FAIL verdict as well as the reader's refusal, which is why the line is pinned
/// to the exact rung and not to "not 2".
#[test]
fn trade_health() {
    assert_accepted(&[
        pin_code(&["trade", "health", "--node", DEAD], 4, "docs/ops: trade health --node"),
        pin_code(&["trade", "health", "--node", DEAD, "--json"], 4, "trade health: --json"),
        pin_code(&["trade", "health", "--json", "--node", DEAD], 4, "trade health: --json first"),
        pin_code(
            &["trade", "health", "--node=127.0.0.1:1", "--json"],
            4,
            "trade health: inline --node",
        ),
        pin_code(
            &["trade", "health", "--node", "127.0.0.1:2", "--node", DEAD],
            4,
            "trade health: a repeated --node, last wins",
        ),
    ]);
}

/// The bare `trade` entry opens the REPL (stdin is closed, and no key resolves, so it ends at exit 1).
#[test]
fn trade_repl_flags() {
    assert_accepted(&[
        pin(&["trade", "--node", DEAD], "README / docs/ops: vike-trader trade --node ADDR"),
        pin(&["trade", "--node=127.0.0.1:1"], "trade: inline --node"),
        pin(&["trade", "--node", DEAD, "--yes"], "trade: --yes skips the per-write confirm"),
        pin(&["trade", "--node", DEAD, "-y"], "trade: -y"),
        pin(&["trade", "-y", "--node", DEAD], "trade: -y first (a leading flag is not a group)"),
        pin(&["trade", "--yes", "--node=127.0.0.1:1"], "trade: --yes first, inline --node"),
        pin(
            &["trade", "--node", "127.0.0.1:2", "--node", DEAD],
            "trade: a repeated --node, last wins",
        ),
        pin(&["trade", "--node", DEAD, "--yes", "--yes", "-y"], "trade: repeated switches"),
    ]);
}

// ─── trade position ──────────────────────────────────────────────────────────────────────────────

#[test]
fn trade_position() {
    assert_accepted(&[
        pin(&["trade", "position", "ls", "--node", DEAD], "position ls: --node"),
        pin(
            &["trade", "position", "ls", "binance", "--node", DEAD],
            "position ls: a bare-venue book first",
        ),
        pin(
            &["trade", "position", "ls", "binance/ALT", "--node", DEAD],
            "position ls: a labelled book",
        ),
        pin(
            &[
                "trade", "position", "ls", "binance", "--node", DEAD, "--symbol", "BTCUSDT",
                "--json",
            ],
            "position ls: --symbol --json",
        ),
        pin(
            &["trade", "position", "ls", "--node=127.0.0.1:1", "--symbol=BTCUSDT", "--json"],
            "position ls: inline spellings",
        ),
        pin(
            &["trade", "position", "flatten", "binance", "BTCUSDT", "--node", DEAD, "--yes"],
            "flatten: ACCOUNT SYMBOL",
        ),
        pin(
            &[
                "trade",
                "position",
                "flatten",
                "binance/ALT",
                "BTCUSDT",
                "--node",
                DEAD,
                "-y",
                "--json",
            ],
            "flatten: a labelled book",
        ),
        pin(
            &["trade", "position", "flatten", "--node", DEAD, "--yes", "binance", "BTCUSDT"],
            "flatten: wrapper flags before the positionals",
        ),
        pin(
            &[
                "trade", "position", "flatten", "binance", "BTCUSDT", "--node", DEAD, "--yes",
                "--reason", "risk off",
            ],
            "flatten: --reason LAST",
        ),
        pin(
            &["trade", "position", "close-all", "--node", DEAD, "--yes"],
            "close-all: no book is the panic button",
        ),
        pin(
            &["trade", "position", "close-all", "binance", "--node", DEAD, "--yes"],
            "close-all: one book",
        ),
        pin(
            &["trade", "position", "close-all", "binance/DEFAULT", "--node", DEAD, "-y", "--json"],
            "close-all: binance/DEFAULT",
        ),
        pin(
            &[
                "trade",
                "position",
                "close-all",
                "--node",
                DEAD,
                "--yes",
                "--reason",
                "incident 2026-09-10",
            ],
            "close-all: --reason LAST",
        ),
    ]);
}

// ─── trade strategy ──────────────────────────────────────────────────────────────────────────────

#[test]
fn trade_strategy() {
    assert_accepted(&[
        pin(&["trade", "strategy", "ls", "--node", DEAD], "strategy ls: --node"),
        pin(&["trade", "strategy", "ls", "--node", DEAD, "--json"], "strategy ls: --json"),
        pin(
            &["trade", "strategy", "ls", "--node=127.0.0.1:1", "--json"],
            "strategy ls: inline --node",
        ),
        pin(
            &[
                "trade",
                "strategy",
                "mount",
                "binance",
                "BTCUSDT",
                "1m",
                "--strategy",
                "grid.rs",
                "--node",
                DEAD,
                "--yes",
            ],
            "mount: a --strategy under the node's strategies/ folder",
        ),
        pin(
            &[
                "trade",
                "strategy",
                "mount",
                "binance",
                "BTCUSDT",
                "1m",
                "--strategy",
                "trend/strat.rhai",
                "--node",
                DEAD,
                "--yes",
            ],
            "mount: a .rhai --strategy",
        ),
        pin(
            &[
                "trade",
                "strategy",
                "mount",
                "binance",
                "BTCUSDT",
                "1m",
                "--strategy",
                "grid.rs",
                "--id",
                "grid1",
                "--node",
                DEAD,
                "--yes",
            ],
            "mount: --id",
        ),
        pin(
            &[
                "trade",
                "strategy",
                "mount",
                "binance/ALT",
                "BTCUSDT",
                "1m",
                "--strategy",
                "grid.rs",
                "--node",
                DEAD,
                "--yes",
            ],
            "mount: <venue>/<LABEL>",
        ),
        pin(
            &[
                "trade",
                "strategy",
                "mount",
                "binance/DEFAULT",
                "BTCUSDT",
                "1m",
                "--strategy",
                "grid.rs",
                "--node",
                DEAD,
                "--yes",
            ],
            "mount: <venue>/DEFAULT",
        ),
        pin(
            &[
                "trade",
                "strategy",
                "mount",
                "binance",
                "BTCUSDT",
                "1m",
                "--strategy",
                "grid.rs",
                "--params",
                r#"{"gamma": 0.0008}"#,
                "--node",
                DEAD,
                "--yes",
            ],
            "mount: --params is ONE quoted JSON argument",
        ),
        pin(
            &[
                "trade",
                "strategy",
                "mount",
                "binance/ALT",
                "BTCUSDT",
                "1m",
                "--strategy=grid.rs",
                "--id=grid1",
                "--params={\"gamma\":0.0008}",
                "--node",
                DEAD,
                "--yes",
            ],
            "mount: the inline spellings of every mount flag",
        ),
        pin(
            &[
                "trade",
                "strategy",
                "mount",
                "--strategy",
                "grid.rs",
                "--node",
                DEAD,
                "--yes",
                "binance",
                "BTCUSDT",
                "1m",
            ],
            "mount: every flag before the positionals",
        ),
        pin(
            &[
                "trade",
                "strategy",
                "mount",
                "binance",
                "BTCUSDT",
                "1m",
                "--strategy",
                "grid.rs",
                "--node",
                DEAD,
                "-y",
                "--json",
                "--reason",
                "go live",
            ],
            "mount: -y --json --reason LAST",
        ),
        pin(&["trade", "strategy", "unmount", "grid1", "--node", DEAD, "--yes"], "unmount: ID"),
        pin(
            &[
                "trade",
                "strategy",
                "unmount",
                "binance__BTCUSDT__1m",
                "--node",
                DEAD,
                "-y",
                "--json",
                "--reason",
                "retire",
            ],
            "unmount: the node-derived id, -y --json --reason",
        ),
        pin(
            &["trade", "strategy", "unmount", "--node", DEAD, "--yes", "grid1"],
            "unmount: flags before the id",
        ),
    ]);
    // The pre-stage-5 `--account <LABEL>` flag, inline too: refused naming the positional.
    for argv in [
        &[
            "trade",
            "strategy",
            "mount",
            "binance",
            "BTCUSDT",
            "1m",
            "--strategy",
            "grid.rs",
            "--account",
            "ALT",
            "--node",
            DEAD,
            "--yes",
        ][..],
        &[
            "trade",
            "strategy",
            "mount",
            "binance",
            "BTCUSDT",
            "1m",
            "--strategy",
            "grid.rs",
            "--account=ALT",
            "--node",
            DEAD,
            "--yes",
        ][..],
    ] {
        assert_renamed(
            argv,
            "vike-trader trade strategy mount: error [cli.trade.renamed]: `trade strategy mount \
             <venue> … --account <LABEL>` is now `trade strategy mount <venue>/<LABEL> …`: use the \
             new spelling",
        );
    }
}
