//! The `trade order` group's command lines (`ls` and the four writes), pinned as ACCEPTED (decision 0155),
//! and its pre-stage-5 spellings pinned as refused naming their replacement. The sandbox and the question
//! each line asks are the module doc of `crates/vike-trader/tests/shipped_cli/argv_accepted_data_trade.rs`.

use crate::argv_accepted_data_trade::DEAD;
use crate::argv_accepted_trade::assert_renamed;
use crate::common::accepted::{assert_accepted, pin, pin_code};

// ─── trade order ─────────────────────────────────────────────────────────────────────────────────

/// `trade order ls` (a read) and the four writes. The writes end at exit 1 (no device key); the
/// wrapper flags `--node/--yes/-y/--json/--reason/-h` are recognised ANYWHERE among the arguments,
/// but only in the `--flag value` spelling (`--node=ADDR` is not a wrapper flag there).
#[test]
fn trade_order() {
    assert_accepted(&[
        pin(&["trade", "order", "ls", "--node", DEAD], "order ls: --node"),
        pin(
            &["trade", "order", "ls", "binance", "--node", DEAD],
            "order ls: a bare-venue book FIRST",
        ),
        pin(
            &["trade", "order", "ls", "binance/DEFAULT", "--node", DEAD],
            "order ls: the DEFAULT account spelled out",
        ),
        pin(&["trade", "order", "ls", "binance/ALT", "--node", DEAD], "order ls: a labelled book"),
        pin(
            &["trade", "order", "ls", "binance", "--node", DEAD, "--symbol", "BTCUSDT", "--json"],
            "order ls: --symbol --json",
        ),
        pin(&["trade", "order", "ls", "--node", DEAD, "--symbol", "BTCUSDT"], "order ls: --symbol"),
        pin(
            &[
                "trade",
                "order",
                "ls",
                "binance",
                "--node=127.0.0.1:1",
                "--symbol=BTCUSDT",
                "--json",
            ],
            "order ls: inline spellings",
        ),
        pin(&["trade", "order", "ls", "--json", "--node", DEAD], "order ls: --json first"),
        pin(&["trade", "order", "stops", "--node", DEAD], "order stops: --node"),
        pin(&["trade", "order", "stops", "--json", "--node", DEAD], "order stops: --json"),
        // submit
        pin(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "buy", "0.01", "@50000",
                "--node", DEAD, "--yes",
            ],
            "docs/ops: order submit ... --node ... --yes (a limit order)",
        ),
        pin_code(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "buy", "0.01", "--node", DEAD,
                "--yes",
            ],
            2,
            "submit: no price token is refused, never a market order (PowerShell drops an \
             unquoted @60000)",
        ),
        pin(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "sell", "2", "@market", "--node",
                DEAD, "--yes",
            ],
            "submit: @market",
        ),
        pin(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "BUY", "0.01", "@market",
                "--node", DEAD, "-y",
            ],
            "submit: the side is case-insensitive; -y",
        ),
        pin(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "b", "1", "@market", "--node",
                DEAD, "--yes",
            ],
            "submit: side word b",
        ),
        pin(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "long", "1", "@market", "--node",
                DEAD, "--yes",
            ],
            "submit: side word long",
        ),
        pin(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "s", "1", "@market", "--node",
                DEAD, "--yes",
            ],
            "submit: side word s",
        ),
        pin(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "short", "1", "@market",
                "--node", DEAD, "--yes",
            ],
            "submit: side word short",
        ),
        pin(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "buy", "1e-3", "@1.5e4",
                "--node", DEAD, "--yes",
            ],
            "submit: float syntax in qty and price",
        ),
        pin(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "@100", "buy", "1", "--node",
                DEAD, "--yes",
            ],
            "submit: the @price may sit among the positionals",
        ),
        pin(
            &[
                "trade",
                "order",
                "submit",
                "binance/ALT",
                "BTCUSDT",
                "sell",
                "2",
                "@market",
                "--reduce-only",
                "--node",
                DEAD,
                "--yes",
            ],
            "submit: a labelled book and --reduce-only",
        ),
        pin(
            &[
                "trade",
                "order",
                "submit",
                "binance",
                "BTCUSDT",
                "buy",
                "1",
                "@market",
                "--node",
                DEAD,
                "--yes",
                "--json",
                "--no-wait",
            ],
            "submit: --no-wait skips the look at the node's recent events",
        ),
        pin(
            &[
                "trade",
                "order",
                "submit",
                "binance/DEFAULT",
                "BTCUSDT",
                "buy",
                "1",
                "@market",
                "--node",
                DEAD,
                "--yes",
            ],
            "submit: binance/DEFAULT",
        ),
        pin(
            &[
                "trade",
                "order",
                "submit",
                "binance",
                "BTCUSDT",
                "buy",
                "1",
                "@market",
                "--order-client-id",
                "abc123",
                "--node",
                DEAD,
                "--yes",
            ],
            "submit: --order-client-id ID",
        ),
        pin(
            &[
                "trade",
                "order",
                "submit",
                "binance",
                "BTCUSDT",
                "buy",
                "1",
                "@market",
                "--order-client-id=abc123",
                "--node",
                DEAD,
                "--yes",
            ],
            "submit: --order-client-id=ID is the one inline wrapper-side spelling",
        ),
        pin(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "buy", "1", "@market", "--node",
                DEAD, "--yes", "--json",
            ],
            "submit: --json",
        ),
        pin(
            &[
                "trade", "order", "submit", "--node", DEAD, "--yes", "binance", "BTCUSDT", "buy",
                "1", "@50000",
            ],
            "submit: wrapper flags before the positionals",
        ),
        pin(
            &[
                "trade", "order", "submit", "binance", "--node", DEAD, "BTCUSDT", "buy", "--yes",
                "1", "@market",
            ],
            "submit: wrapper flags between the positionals",
        ),
        pin(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "buy", "1", "@market", "--node",
                DEAD, "--yes", "--reason", "scale in",
            ],
            "submit: --reason LAST, unquoted words",
        ),
        pin(
            &[
                "trade",
                "order",
                "submit",
                "binance",
                "BTCUSDT",
                "buy",
                "1",
                "@market",
                "--node",
                DEAD,
                "--yes",
                "--reason",
                "scale in, tranche 2",
            ],
            "submit: --reason LAST, one quoted argument",
        ),
        pin(
            &[
                "trade",
                "order",
                "submit",
                "binance",
                "BTCUSDT",
                "buy",
                "1",
                "@market",
                "--node",
                "127.0.0.1:2",
                "--node",
                DEAD,
                "--yes",
            ],
            "submit: a repeated --node, last wins",
        ),
        // cancel
        pin(
            &["trade", "order", "cancel", "abc123", "--node", DEAD, "--yes"],
            "cancel: ORDER CLIENT ID",
        ),
        pin(
            &["trade", "order", "cancel", "--node", DEAD, "--yes", "abc123"],
            "cancel: flags before the order client id",
        ),
        pin(
            &[
                "trade",
                "order",
                "cancel",
                "abc123",
                "--node",
                DEAD,
                "-y",
                "--json",
                "--reason",
                "fat finger",
            ],
            "cancel: -y --json --reason",
        ),
        // modify
        pin(
            &["trade", "order", "modify", "abc123", "--qty", "2", "--node", DEAD, "--yes"],
            "modify: --qty",
        ),
        pin(
            &["trade", "order", "modify", "abc123", "--price", "100.5", "--node", DEAD, "--yes"],
            "modify: --price",
        ),
        pin(
            &[
                "trade", "order", "modify", "abc123", "--qty", "2", "--price", "100.5", "--node",
                DEAD, "--yes", "--json",
            ],
            "modify: --qty and --price",
        ),
        pin(
            &["trade", "order", "modify", "--node", DEAD, "--yes", "abc123", "--price", "1"],
            "modify: wrapper flags before the order client id",
        ),
        pin(
            &["trade", "order", "modify", "abc123", "--price", "-5", "--node", DEAD, "--yes"],
            "modify: a negative price is a value (a single-dash token)",
        ),
        // mass-cancel
        pin(
            &["trade", "order", "mass-cancel", "--node", DEAD, "--yes"],
            "mass-cancel: no book is the widest, risk-reducing form",
        ),
        pin(
            &["trade", "order", "mass-cancel", "binance", "--node", DEAD, "--yes"],
            "mass-cancel: a bare venue",
        ),
        pin(
            &["trade", "order", "mass-cancel", "binance", "BTCUSDT", "--node", DEAD, "--yes"],
            "mass-cancel: venue and symbol",
        ),
        pin(
            &[
                "trade",
                "order",
                "mass-cancel",
                "binance/ALT",
                "BTCUSDT",
                "--node",
                DEAD,
                "-y",
                "--json",
                "--reason",
                "flat",
            ],
            "mass-cancel: a labelled book",
        ),
        pin(
            &["trade", "order", "mass-cancel", "--node", DEAD, "--yes", "binance"],
            "mass-cancel: flags before the book",
        ),
        // bracket
        pin(
            &[
                "trade",
                "order",
                "bracket",
                "ig",
                "CS.D.EURUSD.CFD.IP",
                "buy",
                "1",
                "@market",
                "--stop-loss",
                "1.05",
                "--take-profit",
                "1.15",
                "--node",
                DEAD,
                "--yes",
            ],
            "bracket: a market entry with both exits (the IG whole-bracket proof)",
        ),
        pin(
            &[
                "trade",
                "order",
                "bracket",
                "dukascopy",
                "USDJPY",
                "buy",
                "1000",
                "@150.2",
                "--stop-loss",
                "148.7",
                "--take-profit",
                "151.7",
                "--node",
                DEAD,
                "--yes",
                "--json",
                "--no-wait",
                "--reason",
                "whole-bracket proof",
            ],
            "bracket: a limit entry, the wrapper flags and a reason",
        ),
        pin(
            &[
                "trade",
                "order",
                "bracket",
                "--node",
                DEAD,
                "--yes",
                "--take-profit=3",
                "--stop-loss=1",
                "binance/ALT",
                "BTCUSDT",
                "buy",
                "1",
                "@market",
            ],
            "bracket: flags before the book, the inline spelling and a labelled book",
        ),
        // a limit order's lifetime
        pin(
            &[
                "trade",
                "order",
                "submit",
                "binance",
                "BTCUSDT",
                "buy",
                "1",
                "@50000",
                "--time-in-force",
                "ioc",
                "--node",
                DEAD,
                "--yes",
            ],
            "submit: --time-in-force WORD",
        ),
        pin(
            &[
                "trade",
                "order",
                "submit",
                "binance",
                "BTCUSDT",
                "buy",
                "1",
                "@50000",
                "--time-in-force=day",
                "--node",
                DEAD,
                "--yes",
            ],
            "submit: --time-in-force=WORD",
        ),
    ]);
    // The pre-stage-5 `--tif`, inline too: refused naming `--time-in-force`.
    for argv in [
        &[
            "trade", "order", "submit", "binance", "BTCUSDT", "buy", "1", "@50000", "--tif", "ioc",
            "--node", DEAD, "--yes",
        ][..],
        &[
            "trade",
            "order",
            "submit",
            "binance",
            "BTCUSDT",
            "buy",
            "1",
            "@50000",
            "--tif=ioc",
            "--node",
            DEAD,
            "--yes",
        ][..],
    ] {
        assert_renamed(
            argv,
            "vike-trader trade order submit: error [cli.trade.renamed]: `--tif` is now \
             `--time-in-force`: use the new spelling",
        );
    }
}
