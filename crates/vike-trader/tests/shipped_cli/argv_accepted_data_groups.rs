//! The `data` plane's groups beside `history` (`catalog`, `realtime`, `splits warnings`, `realtime record`
//! and `source`), pinned as ACCEPTED (decision 0155). The sandbox, the dead targets and the one question each
//! line asks are the module doc of `crates/vike-trader/tests/shipped_cli/argv_accepted_data_trade.rs`.

use crate::argv_accepted_data_trade::DEAD;
use crate::common::accepted::{assert_accepted, pin, pin_code};

// ─── data catalog ────────────────────────────────────────────────────────────────────────────────

#[test]
fn data_catalog() {
    assert_accepted(&[
        pin(
            &["data", "catalog", "ls", "--venue", "binance", "--addr", DEAD],
            "catalog ls: --venue",
        ),
        pin(
            &[
                "data",
                "catalog",
                "ls",
                "--venue",
                "binance",
                "--asset-class",
                "CryptoPerp",
                "--addr",
                DEAD,
            ],
            "catalog ls: --asset-class takes a VALUE here (a bare switch on `data history ls`)",
        ),
        pin(
            &[
                "data",
                "catalog",
                "ls",
                "--venue",
                "binance",
                "--asset-class",
                "cryptoperp",
                "--addr",
                DEAD,
            ],
            "catalog ls: --asset-class is case-insensitive",
        ),
        pin(
            &["data", "catalog", "ls", "--venue", "oanda", "--asset-class", "fx", "--addr", DEAD],
            "catalog ls: --asset-class fx (any case of a stored word)",
        ),
        pin(
            &[
                "data",
                "catalog",
                "ls",
                "--venue",
                "polymarket",
                "--asset-class",
                "PredictionMarket",
                "--addr",
                DEAD,
            ],
            "catalog ls: a multi-word class",
        ),
        pin(
            &["data", "catalog", "ls", "--venue", "binance", "--search", "btc", "--addr", DEAD],
            "catalog ls: --search",
        ),
        pin(
            &[
                "data",
                "catalog",
                "ls",
                "--venue",
                "binance",
                "--search",
                "perp usdt",
                "--addr",
                DEAD,
            ],
            "catalog ls: --search with a space (one argv element)",
        ),
        pin(
            &[
                "data",
                "catalog",
                "ls",
                "--venue",
                "binance",
                "--asset-class",
                "Fx",
                "--search",
                "eur",
                "--addr",
                DEAD,
                "--json",
            ],
            "catalog ls: every flag",
        ),
        pin(
            &["data", "catalog", "ls", "--venue", "binance", "--addr", DEAD, "--format", "json"],
            "catalog ls: --format json",
        ),
        pin(
            &["data", "catalog", "ls", "--venue", "binance", "--addr", DEAD, "--format", "table"],
            "catalog ls: --format table",
        ),
        pin(
            &[
                "data",
                "catalog",
                "ls",
                "--venue=binance",
                "--asset-class=Fx",
                "--search=eur",
                "--addr=127.0.0.1:1",
                "--format=json",
            ],
            "catalog ls: inline spellings",
        ),
        pin(
            &["data", "catalog", "ls", "--addr", DEAD, "--json", "--venue", "binance"],
            "catalog ls: flag order is free",
        ),
        pin(
            &["data", "catalog", "show", "binance:BTCUSDT", "--addr", DEAD],
            "catalog show: VENUE:SYMBOL",
        ),
        pin(
            &["data", "catalog", "show", "binance:BTCUSDT", "--addr", DEAD, "--json"],
            "catalog show: --json",
        ),
        pin(
            &["data", "catalog", "show", "binance:BTCUSDT", "--addr", DEAD, "--format", "json"],
            "catalog show: --format json",
        ),
        pin(
            &["data", "catalog", "show", "--addr", DEAD, "binance:BTCUSDT"],
            "catalog show: flags before the positional",
        ),
        pin(
            &["data", "catalog", "show", "binance:BTCUSDT", "--addr=127.0.0.1:1", "--format=json"],
            "catalog show: inline spellings",
        ),
        pin(&["data", "catalog", "refresh", "--addr", DEAD], "catalog refresh: every venue"),
        pin(
            &["data", "catalog", "refresh", "--venue", "binance", "--addr", DEAD],
            "catalog refresh: --venue",
        ),
        pin(
            &["data", "catalog", "refresh", "--venue", "binance", "--addr", DEAD, "--json"],
            "catalog refresh: --json",
        ),
        pin(
            &["data", "catalog", "refresh", "--venue=binance", "--addr=127.0.0.1:1"],
            "catalog refresh: inline spellings",
        ),
        pin(
            &["data", "catalog", "venues", "--addr", DEAD],
            "catalog venues: an unreachable datahub is REPORTED, not fatal",
        ),
        pin(&["data", "catalog", "venues", "--addr", DEAD, "--json"], "catalog venues: --json"),
        pin(
            &["data", "catalog", "venues", "--addr", DEAD, "--format", "json"],
            "catalog venues: --format json",
        ),
        pin(
            &["data", "catalog", "venues", "--addr", DEAD, "--format", "table"],
            "catalog venues: --format table",
        ),
        pin(&["data", "catalog", "venues", "--addr=127.0.0.1:1"], "catalog venues: inline --addr"),
    ]);
}

// ─── data realtime ───────────────────────────────────────────────────────────────────────────────

#[test]
fn data_realtime() {
    assert_accepted(&[
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "depth",
                "--for",
                "30s",
                "--addr",
                DEAD,
            ],
            "watch: --lane depth --for 30s",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "oanda:EUR_USD",
                "--lane",
                "quotes",
                "--for",
                "30s",
                "--addr",
                DEAD,
            ],
            "watch: --lane quotes --for 30s",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "book",
                "--events",
                "10",
                "--addr",
                DEAD,
            ],
            "watch: --lane book --events N",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "trades",
                "--unbounded",
                "--addr",
                DEAD,
            ],
            "watch: --lane trades --unbounded",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "depth",
                "--depth",
                "20",
                "--for",
                "5m",
                "--events",
                "100",
                "--addr",
                DEAD,
            ],
            "watch: --depth with both bounds",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "depth",
                "--depth",
                "500",
                "--for",
                "2h",
                "--addr",
                DEAD,
            ],
            "watch: a --depth above the wire ceiling is clamped by the server, not refused",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "book",
                "--for",
                "2H",
                "--addr",
                DEAD,
            ],
            "watch: --for units are case-insensitive (except M)",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "book",
                "--for",
                "30S",
                "--addr",
                DEAD,
            ],
            "watch: --for 30S",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "trades",
                "--events",
                "5",
                "--format",
                "jsonl",
                "--addr",
                DEAD,
            ],
            "watch: --format jsonl",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "trades",
                "--events",
                "5",
                "--format",
                "table",
                "--addr",
                DEAD,
            ],
            "watch: --format table",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "trades",
                "--events",
                "5",
                "--out",
                "out.jsonl",
                "--addr",
                DEAD,
            ],
            "watch: --out FILE",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "hyperliquid:@107",
                "--lane",
                "trades",
                "--events",
                "5",
                "--addr",
                DEAD,
            ],
            "watch: a symbol beginning with @ is a symbol, not a family marker",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "--lane",
                "depth",
                "--for",
                "30s",
                "--addr",
                DEAD,
                "binance:BTCUSDT",
            ],
            "watch: flags before the positional key",
        ),
        pin(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane=depth",
                "--events=5",
                "--for=1m",
                "--depth=10",
                "--addr=127.0.0.1:1",
            ],
            "watch: inline spellings of every valued flag",
        ),
        pin(&["data", "realtime", "status", "--addr", DEAD], "status: --addr"),
        pin(&["data", "realtime", "status", "--addr", DEAD, "--json"], "status: --json"),
        pin(
            &["data", "realtime", "status", "--addr", DEAD, "--format", "json"],
            "status: --format json",
        ),
        pin(
            &["data", "realtime", "status", "--addr", DEAD, "--format", "table"],
            "status: --format table",
        ),
        pin(
            &["data", "realtime", "status", "--addr=127.0.0.1:1", "--format=json"],
            "status: inline spellings",
        ),
        pin_code(&["data", "realtime", "live-tokens", "--addr", DEAD], 3, "live-tokens: --addr"),
        pin_code(
            &["data", "realtime", "live-tokens", "--family", "btc-updown-5m", "--addr", DEAD],
            3,
            "live-tokens: --family",
        ),
        pin_code(
            &["data", "realtime", "live-tokens", "--lane", "trades", "--addr", DEAD],
            2,
            "live-tokens: a stream verb's flag is no flag of its",
        ),
    ]);
}

// ─── data splits warnings ────────────────────────────────────────────────────────────────────────

/// `warnings` asks the datahub, so the dead address is the connect rung (exit 3), with or without `--venue`.
#[test]
fn data_splits_warnings() {
    assert_accepted(&[
        pin_code(&["data", "splits", "warnings", "--addr", DEAD], 3, "warnings: --addr"),
        pin_code(
            &["data", "splits", "warnings", "--venue", "dukascopy", "--addr", DEAD],
            3,
            "warnings: --venue",
        ),
    ]);
}

// ─── data realtime record ────────────────────────────────────────────────────────────────────────

/// `record` edits the sandbox's own settings database; with no recorder profile stored every line
/// ends in a refused precondition (exit 1), never in the usage rung.
#[test]
fn data_realtime_record() {
    assert_accepted(&[
        pin(&["data", "realtime", "record", "ls"], "record ls"),
        pin(
            &["data", "realtime", "record", "ls", "--profile", "default"],
            "record ls: --profile NAME",
        ),
        pin(&["data", "realtime", "record", "ls", "--profiles"], "record ls: --profiles"),
        pin(&["data", "realtime", "record", "ls", "--json"], "record ls: --json"),
        pin(&["data", "realtime", "record", "ls", "--format", "json"], "record ls: --format json"),
        pin(
            &["data", "realtime", "record", "ls", "--format", "table"],
            "record ls: --format table",
        ),
        pin(
            &["data", "realtime", "record", "ls", "--profile=default", "--format=json"],
            "record ls: inline spellings",
        ),
        pin(&["data", "realtime", "record", "add", "binance:BTCUSDT"], "record add: VENUE:SYMBOL"),
        pin(
            &["data", "realtime", "record", "add", "binance:BTCUSDT.P", "--dry-run"],
            "record add: a dotted symbol, --dry-run",
        ),
        pin(
            &["data", "realtime", "record", "add", "polymarket:@btc-updown-5m", "--dry-run"],
            "record add: VENUE:@GROUP (@ marks a whole family HERE)",
        ),
        pin(
            &["data", "realtime", "record", "add", "binance:BTCUSDT", "--note", "x y", "--dry-run"],
            "record add: --note with a space",
        ),
        pin(
            &[
                "data",
                "realtime",
                "record",
                "add",
                "binance:BTCUSDT",
                "--profile",
                "default",
                "--dry-run",
            ],
            "record add: --profile",
        ),
        pin(
            &[
                "data",
                "realtime",
                "record",
                "add",
                "--note=-leading-dash",
                "--profile=default",
                "--dry-run",
                "binance:BTCUSDT",
            ],
            "record add: inline spellings, a --note beginning with a single dash, flags before the spec",
        ),
        pin(&["data", "realtime", "record", "rm", "binance:BTCUSDT"], "record rm: VENUE:SYMBOL"),
        pin(
            &["data", "realtime", "record", "rm", "binance:BTCUSDT", "--ord", "0", "--dry-run"],
            "record rm: --ord N",
        ),
        pin(
            &[
                "data",
                "realtime",
                "record",
                "rm",
                "polymarket:@btc-updown-5m",
                "--profile",
                "default",
                "--dry-run",
            ],
            "record rm: a family, --profile",
        ),
        pin(
            &[
                "data",
                "realtime",
                "record",
                "rm",
                "--ord=1",
                "--profile=default",
                "binance:BTCUSDT",
            ],
            "record rm: inline spellings, flags before the spec",
        ),
    ]);
}

// ─── data source ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn data_source() {
    assert_accepted(&[
        pin_code(&["data", "source", "ls"], 0, "source ls"),
        pin_code(&["data", "source", "ls", "--json"], 0, "source ls: --json"),
        pin_code(&["data", "source", "ls", "--format", "json"], 0, "source ls: --format json"),
        pin_code(
            &["data", "source", "ls", "--format=table"],
            0,
            "source ls: --format table, inline",
        ),
        pin_code(
            &["data", "source", "show", "binance"],
            0,
            "get-market-data skill: source show VENUE",
        ),
        pin_code(
            &["data", "source", "show", "oanda"],
            0,
            "get-market-data skill: a credentialed venue",
        ),
        pin_code(&["data", "source", "show", "starter"], 0, "source show: a built source"),
        pin_code(&["data", "source", "show", "demo"], 2, "source show: the demo source is gone"),
        pin_code(
            &["data", "source", "show", "recorder"],
            0,
            "source show: a designed (unbuilt) source",
        ),
        pin_code(&["data", "source", "show", "tardis"], 0, "source show: a designed vendor source"),
        pin_code(&["data", "source", "show", "vike"], 0, "source show: the vike source"),
        pin_code(
            &["data", "source", "show", "some-venue-nobody-knows"],
            0,
            "source show: any other word is a venue class",
        ),
        pin_code(
            &["data", "source", "show", "a=b"],
            0,
            "source show: a positional containing = is kept whole",
        ),
        pin_code(
            &["data", "source", "show", "binance", "--json"],
            0,
            "source show: --json after the name",
        ),
        pin_code(
            &["data", "source", "show", "--json", "binance"],
            0,
            "source show: --json before the name",
        ),
        pin_code(
            &["data", "source", "show", "binance", "--format", "json"],
            0,
            "source show: --format json",
        ),
        pin(
            &["data", "source", "show", "binance", "--addr", DEAD],
            "source show: --addr asks one datahub (a roster venue)",
        ),
        pin(
            &["data", "source", "show", "binance", "--addr=127.0.0.1:1", "--json"],
            "source show: inline --addr, --json",
        ),
        pin(
            &["data", "source", "show", "--addr", DEAD, "oanda"],
            "source show: --addr before the name",
        ),
    ]);
}
