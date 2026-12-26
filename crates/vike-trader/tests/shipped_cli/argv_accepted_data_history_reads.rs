//! The READ half of `data history` (the filter verbs, `get`, `gate`, `running` and `cancel`) and the few
//! read lines that name no `--addr`, pinned as ACCEPTED (decision 0155). The sandbox, the dead targets and the
//! one question each line asks are the module doc of `crates/vike-trader/tests/shipped_cli/argv_accepted_data_trade.rs`.

use crate::argv_accepted_data_trade::{DEAD, SPEC};
use crate::common::accepted::{assert_accepted, pin};

// ─── data history: the READ half ────────────────────────────────────────────────────────────────────

/// `ls`, `gaps`, `coverage`, `health`, `universe`: the filter verbs, each flag once, in both spellings.
#[test]
fn data_hist_listing_reads() {
    assert_accepted(&[
        pin(&["data", "history", "ls", "--addr", DEAD], "ls: --addr"),
        pin(&["data", "history", "ls", "--addr", DEAD, "--kind", "bar"], "ls: --kind"),
        pin(&["data", "history", "ls", "--addr", DEAD, "--venue", "binance"], "ls: --venue"),
        pin(&["data", "history", "ls", "--addr", DEAD, "--name", "BTC"], "ls: --name"),
        pin(
            &["data", "history", "ls", "--addr", DEAD, "--asset-class"],
            "ls: --asset-class is a bare switch here",
        ),
        pin(&["data", "history", "ls", "--addr", DEAD, "--json"], "ls: --json"),
        pin(&["data", "history", "ls", "--addr", DEAD, "--format", "json"], "ls: --format json"),
        pin(&["data", "history", "ls", "--addr", DEAD, "--format", "table"], "ls: --format table"),
        pin(
            &[
                "data",
                "history",
                "ls",
                "--addr",
                DEAD,
                "--kind",
                "bar",
                "--venue",
                "oanda",
                "--name",
                "EUR",
                "--asset-class",
                "--json",
            ],
            "ls: every flag at once",
        ),
        pin(
            &[
                "data",
                "history",
                "ls",
                "--addr=127.0.0.1:1",
                "--kind=bar",
                "--venue=oanda",
                "--name=EUR",
                "--format=json",
            ],
            "ls: the inline --flag=value spelling of every valued flag",
        ),
        pin(
            &["data", "history", "ls", "--json", "--venue", "oanda", "--addr", DEAD],
            "ls: flag order is free",
        ),
        pin(
            &["data", "history", "ls", "--addr", DEAD, "--json", "--format", "json"],
            "ls: --json beside --format json agree, so both are accepted",
        ),
        pin(&["data", "history", "gaps", "--addr", DEAD], "gaps: --addr"),
        pin(
            &[
                "data", "history", "gaps", "--addr", DEAD, "--kind", "bar", "--venue", "binance",
                "--name", "BTC", "--json",
            ],
            "gaps: --kind --venue --name --json",
        ),
        pin(
            &[
                "data",
                "history",
                "gaps",
                "--addr=127.0.0.1:1",
                "--kind=trade",
                "--venue=binance",
                "--name=BTC",
                "--format=json",
            ],
            "gaps: inline spellings",
        ),
        pin(&["data", "history", "coverage", "--addr", DEAD], "coverage: --addr"),
        pin(
            &[
                "data",
                "history",
                "coverage",
                "--addr",
                DEAD,
                "--venue",
                "binance",
                "--name",
                "BTC",
                "--partial-only",
                "--json",
            ],
            "coverage: --venue --name --partial-only --json",
        ),
        pin(
            &["data", "history", "coverage", "--partial-only", "--addr", DEAD],
            "coverage: --partial-only before --addr",
        ),
        pin(
            &[
                "data",
                "history",
                "coverage",
                "--addr=127.0.0.1:1",
                "--venue=binance",
                "--name=BTC",
                "--format=json",
            ],
            "coverage: inline spellings",
        ),
        pin(&["data", "history", "health", "--addr", DEAD], "health: --addr"),
        pin(
            &[
                "data", "history", "health", "--addr", DEAD, "--kind", "trade", "--venue",
                "binance", "--name", "BTC", "--json",
            ],
            "health: --kind --venue --name --json",
        ),
        pin(
            &["data", "history", "health", "--addr=127.0.0.1:1", "--kind=bar", "--format=json"],
            "health: inline spellings",
        ),
        pin(&["data", "history", "universe", "--addr", DEAD], "universe: no window at all"),
        pin(
            &[
                "data",
                "history",
                "universe",
                "--addr",
                DEAD,
                "--kind",
                "bar",
                "--venue",
                "binance",
                "--name",
                "BTC",
                "--from",
                "2024-01-01",
                "--to",
                "2024-06-01",
                "--json",
            ],
            "universe: every flag",
        ),
        pin(
            &["data", "history", "universe", "--addr", DEAD, "--from", "2024-01-01"],
            "universe: --from stands alone",
        ),
        pin(
            &["data", "history", "universe", "--addr", DEAD, "--to", "2024-06-01"],
            "universe: --to stands alone",
        ),
        pin(
            &[
                "data",
                "history",
                "universe",
                "--addr",
                DEAD,
                "--from",
                "1704067200000",
                "--to",
                "1717200000000",
            ],
            "universe: epoch-ms bounds",
        ),
        pin(
            &["data", "history", "universe", "--addr", DEAD, "--from", "-86400000", "--to", "0"],
            "universe: a NEGATIVE epoch-ms is a value (only a `--` token is a flag)",
        ),
        pin(
            &["data", "history", "universe", "--addr", DEAD, "--from=-86400000", "--to=0"],
            "universe: a negative epoch-ms in the inline spelling",
        ),
        pin(
            &[
                "data",
                "history",
                "universe",
                "--addr=127.0.0.1:1",
                "--from=2024-01-01",
                "--to=2024-06-01",
                "--kind=bar",
                "--venue=binance",
                "--name=BTC",
                "--format=json",
            ],
            "universe: inline spellings",
        ),
    ]);
}

/// `get`: the rows verb, with its window, its ceiling and its three renderings.
#[test]
fn data_hist_get() {
    assert_accepted(&[
        pin(
            &["data", "history", "get", SPEC, "--days", "7", "--limit", "20", "--addr", DEAD],
            "usage.rs / the verb's doc line: --days N --limit N",
        ),
        pin(&["data", "history", "get", SPEC, "--days", "7", "--addr", DEAD], "get: --days"),
        pin(
            &[
                "data",
                "history",
                "get",
                SPEC,
                "--from",
                "2026-09-01",
                "--limit",
                "100",
                "--addr",
                DEAD,
            ],
            "surface design 7.0's worked example: a lone --from",
        ),
        pin(
            &["data", "history", "get", SPEC, "--to", "2026-09-01", "--addr", DEAD],
            "get: a lone --to is a half-open window",
        ),
        pin(
            &[
                "data",
                "history",
                "get",
                SPEC,
                "--from",
                "2026-09-01",
                "--to",
                "2026-09-02",
                "--addr",
                DEAD,
            ],
            "get: --from and --to",
        ),
        pin(
            &["data", "history", "get", SPEC, "--from", "-86400000", "--to", "0", "--addr", DEAD],
            "get: a NEGATIVE epoch-ms bound is a value",
        ),
        pin(
            &["data", "history", "get", SPEC, "--days", "7", "--format", "jsonl", "--addr", DEAD],
            "get: --format jsonl, the pipeline form",
        ),
        pin(
            &["data", "history", "get", SPEC, "--days", "7", "--format", "json", "--addr", DEAD],
            "get: --format json",
        ),
        pin(
            &["data", "history", "get", SPEC, "--days", "7", "--format", "table", "--addr", DEAD],
            "get: --format table",
        ),
        pin(
            &["data", "history", "get", SPEC, "--days", "7", "--json", "--addr", DEAD],
            "get: --json",
        ),
        pin(
            &["data", "history", "get", "--days", "7", "--addr", DEAD, SPEC],
            "get: flags may precede the positional spec",
        ),
        pin(
            &[
                "data",
                "history",
                "get",
                SPEC,
                "--days=7",
                "--limit=20",
                "--format=jsonl",
                "--addr=127.0.0.1:1",
            ],
            "get: inline spellings",
        ),
        pin(
            &[
                "data",
                "history",
                "get",
                "binance:BTCUSDT.P:funding",
                "--days",
                "30",
                "--addr",
                DEAD,
            ],
            "get: the funding lane's spec (interval `funding`, symbol with a dot)",
        ),
    ]);
}

/// `gate`: the verb whose product is the exit code; spec shapes, criteria and the repeatable flag.
#[test]
fn data_hist_gate() {
    assert_accepted(&[
        pin(
            &[
                "data",
                "history",
                "gate",
                SPEC,
                "--require-days",
                "365",
                "--max-gap",
                "1d",
                "--addr",
                DEAD,
            ],
            "gate's own usage example",
        ),
        pin(
            &["data", "history", "gate", SPEC, "--require-days", "1", "--addr", DEAD],
            "gate: the narrowest gate",
        ),
        pin(
            &[
                "data",
                "history",
                "gate",
                SPEC,
                "--require-days",
                "30",
                "--max-gap",
                "4h",
                "--addr",
                DEAD,
            ],
            "gate: --max-gap in hours",
        ),
        pin(
            &[
                "data",
                "history",
                "gate",
                SPEC,
                "--require-days",
                "30",
                "--max-gap",
                "2w",
                "--addr",
                DEAD,
            ],
            "gate: --max-gap in weeks",
        ),
        pin(
            &[
                "data",
                "history",
                "gate",
                SPEC,
                "--require-days",
                "30",
                "--require-kind",
                "bar",
                "--addr",
                DEAD,
            ],
            "gate: --require-kind bar on a spec with an interval",
        ),
        pin(
            &[
                "data",
                "history",
                "gate",
                "binance:BTCUSDT",
                "--require-days",
                "30",
                "--require-kind",
                "trade",
                "--require-kind",
                "quote",
                "--addr",
                DEAD,
            ],
            "gate: --require-kind repeated (a SET), on a spec with no interval",
        ),
        pin(
            &[
                "data",
                "history",
                "gate",
                "binance:BTCUSDT",
                "--require-days",
                "30",
                "--require-kind",
                "trade",
                "--require-kind",
                "trade",
                "--addr",
                DEAD,
            ],
            "gate: a repeated kind collapses",
        ),
        pin(
            &[
                "data",
                "history",
                "gate",
                "polymarket:@btc-5m",
                "--require-days",
                "1",
                "--require-kind",
                "book",
                "--addr",
                DEAD,
            ],
            "gate: VENUE:@GROUP spec (a positional beginning with @ after the colon)",
        ),
        pin(
            &[
                "data",
                "history",
                "gate",
                SPEC,
                "--require-days",
                "365",
                "--max-gap",
                "1d",
                "--json",
                "--addr",
                DEAD,
            ],
            "gate: --json",
        ),
        pin(
            &[
                "data",
                "history",
                "gate",
                SPEC,
                "--require-days",
                "365",
                "--format",
                "json",
                "--addr",
                DEAD,
            ],
            "gate: --format json",
        ),
        pin(
            &["data", "history", "gate", "--require-days", "7", "--addr", DEAD, SPEC],
            "gate: flags may precede the positional spec",
        ),
        pin(
            &[
                "data",
                "history",
                "gate",
                SPEC,
                "--require-days=365",
                "--max-gap=1d",
                "--require-kind=bar",
                "--addr=127.0.0.1:1",
            ],
            "gate: inline spellings, --require-kind included",
        ),
    ]);
}

/// `running` and `cancel`: the registry of a datahub's running fetches.
#[test]
fn data_hist_running_and_cancel() {
    assert_accepted(&[
        pin(&["data", "history", "running", "--addr", DEAD], "docs/ops: running"),
        pin(&["data", "history", "running", "--addr", DEAD, "--json"], "running: --json"),
        pin(
            &["data", "history", "running", "--addr", DEAD, "--format", "json"],
            "running: --format json",
        ),
        pin(
            &["data", "history", "running", "--addr", DEAD, "--format", "table"],
            "running: --format table",
        ),
        pin(&["data", "history", "running", "--addr=127.0.0.1:1"], "running: inline --addr"),
        pin(
            &["data", "history", "cancel", "oanda:EUR_USD:5s", "--addr", DEAD],
            "docs/ops: cancel SPEC",
        ),
        pin(
            &["data", "history", "cancel", "oanda:EUR_USD:5s", "--addr", DEAD, "--json"],
            "cancel: --json",
        ),
        pin(
            &["data", "history", "cancel", "oanda:EUR_USD:5s", "--addr", DEAD, "--format", "json"],
            "cancel: --format json",
        ),
        pin(
            &["data", "history", "cancel", "--addr", DEAD, "oanda:EUR_USD:5s"],
            "cancel: --addr before the spec",
        ),
        pin(
            &["data", "history", "cancel", "oanda:EUR_USD:5s", "--addr=127.0.0.1:1"],
            "cancel: inline --addr",
        ),
    ]);
}

/// The few read lines that name NO `--addr`, so they fold to the configured datahub address.
///
/// Kept apart on purpose: with no row they would dial the compiled default, and a box running a real
/// datahub there (the CI box, beside the lanes; a dev box with the prod tunnel up) logged a key-less
/// handshake refusal per line. The sandbox's `config.datahub_addr` row names a dead port
/// (`crates/vike-trader/src/test_support.rs`'s `dead_address`), so these lines exercise the row rung
/// and reach nothing; the runbook spelling of the row-count check is swapped for that port too.
#[test]
fn data_hist_reads_on_the_default_address() {
    assert_accepted(&[
        pin(
            &["data", "history", "ls", "--venue", "oanda"],
            "docs/ops/oanda-history.md: ls --venue oanda",
        ),
        pin(
            &["data", "history", "ls", "--venue", "dukascopy"],
            "docs/ops/dukascopy-archive-import.md",
        ),
        pin(
            &["data", "history", "ls", "--addr", "127.0.0.1:7878", "--json"],
            "docs/ops/recorder-deploy.md: the row-count check",
        ),
        pin(&["data", "history", "running"], "get-market-data skill: running"),
    ]);
}
