//! The `data` and `trade` planes' command lines, pinned as ACCEPTED (decision 0155).
//!
//! Written against the hand-rolled `Flags` parsers (`cmd/data/**/grammar.rs`, `cmd/data/hist/parse*.rs`,
//! `cmd/trade/**`) and run UNCHANGED against the `clap` ones: every line below is one an operator, a
//! runbook, a skill or a verb's own usage page writes today, and the only question asked is whether
//! the argument reader let it through (`common::accepted` explains the sandbox and why "not exit 2"
//! is that question). Lines the old readers REFUSE on purpose (a retired spelling, a flag answered
//! by name) are pinned as refused so a rewrite keeps refusing them. Dials go to [`DEAD`] (exit 3)
//! and engine routes to [`NO_ENGINE`] (exit 3), never to a live default address or a located engine;
//! the one exception is `data_hist_reads_on_the_default_address` (read-only). The `trade` lines end
//! at exit 1 before any socket opens: the sandbox holds no device key.

use crate::common;

use common::accepted::{Pin, assert_accepted, pin_code};

/// A loopback port nothing listens on: a dial is refused at once (exit 3).
pub(super) const DEAD: &str = "127.0.0.1:1";

/// An engine path that does not exist: the spawn fails (exit 3) instead of running a located engine.
pub(super) const NO_ENGINE: &str = "no-such-engine";

/// A bar spec every verb that takes `VENUE:SYMBOL:INTERVAL` accepts.
pub(super) const SPEC: &str = "binance:BTCUSDT:1h";

// ─── -h / --help on every verb path ──────────────────────────────────────────────────────────────

/// Every verb path the two planes route, each a prefix of a real command line.
const HELP_PATHS: &[&[&str]] = &[
    &["data"],
    &["data", "history"],
    &["data", "history", "fetch"],
    &["data", "history", "running"],
    &["data", "history", "cancel"],
    &["data", "history", "import"],
    &["data", "history", "export"],
    &["data", "history", "get"],
    &["data", "history", "ls"],
    &["data", "history", "gaps"],
    &["data", "history", "coverage"],
    &["data", "history", "health"],
    &["data", "history", "universe"],
    &["data", "history", "gate"],
    &["data", "history", "rm"],
    &["data", "history", "repair"],
    &["data", "catalog"],
    &["data", "catalog", "ls"],
    &["data", "catalog", "show"],
    &["data", "catalog", "refresh"],
    &["data", "catalog", "venues"],
    &["data", "realtime"],
    &["data", "realtime", "watch"],
    &["data", "realtime", "status"],
    &["data", "realtime", "record"],
    &["data", "realtime", "record", "ls"],
    &["data", "realtime", "record", "add"],
    &["data", "realtime", "record", "rm"],
    &["data", "instruments"],
    &["data", "instruments", "add"],
    &["data", "instruments", "rm"],
    &["data", "instruments", "ls"],
    &["data", "source"],
    &["data", "source", "ls"],
    &["data", "source", "show"],
    &["trade"],
    &["trade", "status"],
    &["trade", "halt"],
    &["trade", "resume"],
    &["trade", "order"],
    &["trade", "order", "ls"],
    &["trade", "order", "submit"],
    &["trade", "order", "bracket"],
    &["trade", "order", "oco"],
    &["trade", "order", "oto"],
    &["trade", "order", "ladder"],
    &["trade", "order", "combo"],
    &["trade", "order", "cancel"],
    &["trade", "order", "modify"],
    &["trade", "order", "mass-cancel"],
    &["trade", "position"],
    &["trade", "position", "ls"],
    &["trade", "position", "flatten"],
    &["trade", "position", "close-all"],
    &["trade", "strategy"],
    &["trade", "strategy", "ls"],
    &["trade", "strategy", "mount"],
    &["trade", "strategy", "unmount"],
];

/// `path` followed by one more argument, leaked so it can live in a `Pin` (a test process, so the
/// leak is a few dozen small slices).
fn with_flag(path: &[&'static str], flag: &'static str) -> &'static [&'static str] {
    let mut argv = path.to_vec();
    argv.push(flag);
    Box::leak(argv.into_boxed_slice())
}

#[test]
fn help_on_every_verb_path() {
    let mut pins: Vec<Pin> = Vec::new();
    for path in HELP_PATHS {
        for flag in ["-h", "--help"] {
            pins.push(pin_code(
                with_flag(path, flag),
                0,
                "-h / --help prints the usage and succeeds",
            ));
        }
    }
    assert_accepted(&pins);
}

/// The word `help` is a group's help spelling, and `-h` / `--help` also work mid-line.
#[test]
fn the_help_word_and_help_amid_other_flags() {
    assert_accepted(&[
        pin_code(&["data", "help"], 0, "data help"),
        pin_code(&["data", "history", "help"], 0, "data history help"),
        pin_code(&["data", "catalog", "help"], 0, "data catalog help"),
        pin_code(&["data", "realtime", "help"], 0, "data realtime help"),
        pin_code(&["data", "realtime", "record", "help"], 0, "data realtime record help"),
        pin_code(&["data", "source", "help"], 0, "data source help"),
        pin_code(&["trade", "order", "help"], 0, "trade order help"),
        pin_code(&["trade", "position", "help"], 0, "trade position help"),
        pin_code(&["trade", "strategy", "help"], 0, "trade strategy help"),
        pin_code(&["data", "history", "get", SPEC, "--help"], 0, "--help after a positional"),
        pin_code(
            &["data", "history", "ls", "--help", "--addr", DEAD],
            0,
            "--help before other flags",
        ),
        pin_code(
            &["data", "history", "fetch", SPEC, "--days", "30", "-h"],
            0,
            "-h after a complete fetch line",
        ),
        pin_code(
            &["data", "catalog", "ls", "--venue", "binance", "--help"],
            0,
            "catalog ls: --help after a flag",
        ),
        pin_code(
            &["data", "realtime", "watch", "binance:BTCUSDT", "--lane", "depth", "-h"],
            0,
            "watch: -h after the spec and lane",
        ),
        pin_code(&["trade", "--node", DEAD, "--help"], 0, "the REPL: --help after --node"),
        pin_code(&["trade", "-h", "--node", DEAD], 0, "the REPL: -h before --node"),
        pin_code(&["trade", "status", "--node", DEAD, "-h"], 0, "trade status: -h after --node"),
        pin_code(
            &["trade", "halt", "--node", DEAD, "--yes", "--help"],
            0,
            "trade halt: --help after --yes",
        ),
        pin_code(
            &["trade", "order", "submit", "binance", "BTCUSDT", "buy", "1", "--help"],
            0,
            "submit: --help amid a full line",
        ),
        pin_code(&["trade", "order", "ls", "binance", "-h"], 0, "order ls: -h after the book"),
        pin_code(
            &["trade", "strategy", "mount", "--help", "binance"],
            0,
            "mount: --help among the positionals",
        ),
    ]);
}

// ─── refusals that must STAY refused ─────────────────────────────────────────────────────────────

/// Retired verbs and spellings the parsers answer BY NAME (exit 2 with the replacement), and the
/// flags a verb refuses on purpose. A rewrite that starts accepting one of these is a regression too.
#[test]
fn retired_and_named_refusals_stay_refused() {
    assert_accepted(&[
        // pre-group `data` verbs
        pin_code(&["data"], 2, "no bare `data`: a group is required"),
        pin_code(&["data", "ls"], 2, "retired: data ls is data history ls"),
        pin_code(&["data", "list"], 2, "retired: data list"),
        pin_code(
            &["data", "fetch", SPEC, "--days", "30"],
            2,
            "retired: data fetch is data history fetch",
        ),
        pin_code(&["data", "fetch-starter"], 2, "retired: data fetch-starter"),
        pin_code(&["data", "seed-demo"], 2, "retired: data seed-demo"),
        pin_code(&["data", "export", SPEC, "--out", "x.parquet"], 2, "retired: data export"),
        pin_code(&["data", "coverage"], 2, "retired: data coverage"),
        pin_code(&["data", "tape-health"], 2, "retired: data tape-health"),
        pin_code(&["data", "universe"], 2, "retired: data universe"),
        pin_code(&["data", "rm", "--kind", "bar", "--venue", "binance"], 2, "retired: data rm"),
        pin_code(
            &["data", "repair", "--kind", "bar", "--venue", "binance"],
            2,
            "retired: data repair",
        ),
        pin_code(&["data", "nonsense"], 2, "an unknown group"),
        // renamed or absorbed `data history` verbs
        pin_code(&["data", "history"], 2, "data history needs a verb"),
        pin_code(&["data", "history", "list"], 2, "retired: data history list is data history ls"),
        pin_code(
            &["data", "history", "tape-health"],
            2,
            "retired: data history tape-health is data history health",
        ),
        pin_code(&["data", "history", "fetch-starter"], 2, "retired: data history fetch-starter"),
        pin_code(&["data", "history", "seed-demo"], 2, "retired: data history seed-demo"),
        pin_code(&["data", "history", "nonsense"], 2, "an unknown data history verb"),
        // flags answered by name
        pin_code(
            &["data", "history", "ls", "--gaps", "--addr", DEAD],
            2,
            "retired: ls --gaps is the gaps verb",
        ),
        pin_code(
            &["data", "history", "ls", "--store", "store"],
            2,
            "a read verb refuses --store (decision 0084)",
        ),
        pin_code(
            &["data", "history", "export", SPEC, "--out", "x.parquet", "--store", "store"],
            2,
            "export refuses --store",
        ),
        pin_code(
            &["data", "history", "ls", "--format", "jsonl", "--addr", DEAD],
            2,
            "jsonl is get's, not a catalog verb's",
        ),
        pin_code(
            &["data", "history", "ls", "--limit", "5", "--addr", DEAD],
            2,
            "--limit belongs to get alone",
        ),
        pin_code(&["data", "history", "ls", "--bogus"], 2, "an unknown option"),
        pin_code(
            &["data", "history", "fetch", SPEC, "--days", "30", "--store", "store"],
            2,
            "a venue fetch refuses --store and --engine",
        ),
        pin_code(
            &[
                "data", "history", "fetch", "--source", "starter", "--addr", DEAD, "--engine",
                NO_ENGINE,
            ],
            2,
            "starter refuses --addr",
        ),
        pin_code(
            &["data", "history", "fetch", "--source", "demo", "--engine", NO_ENGINE],
            2,
            "--source demo: no demo or fake data ships (the owner's ruling of 2026-11-13)",
        ),
        pin_code(
            &["data", "history", "fetch", "--source", "tardis"],
            2,
            "an unbuilt source is refused by name",
        ),
        pin_code(
            &["data", "history", "fetch", "--source", "recorder"],
            2,
            "recorder is a verb group, not a source",
        ),
        pin_code(&["data", "history", "fetch", SPEC], 2, "a venue fetch needs a window"),
        pin_code(
            &[
                "data",
                "history",
                "fetch",
                SPEC,
                "--days",
                "30",
                "--from",
                "2024-01-01",
                "--addr",
                DEAD,
            ],
            2,
            "--days and --from are two ways to say one thing",
        ),
        pin_code(
            &[
                "data",
                "history",
                "repair",
                "--kind",
                "bar",
                "--venue",
                "binance",
                "--symbol",
                "BTCUSDT",
                "--interval",
                "1h",
                "--addr",
                DEAD,
            ],
            2,
            "repair has no --addr",
        ),
        pin_code(
            &[
                "data",
                "history",
                "rm",
                "--kind",
                "bar",
                "--venue",
                "binance",
                "--addr",
                DEAD,
                "--store",
                "store",
                "--dry-run",
            ],
            2,
            "rm: --addr and --store are two stores",
        ),
        // the sub-groups
        pin_code(&["data", "catalog", "list"], 2, "retired: data catalog list is data catalog ls"),
        pin_code(&["data", "catalog"], 2, "data catalog needs a verb"),
        pin_code(&["data", "catalog", "ls", "--addr", DEAD], 2, "catalog ls needs --venue"),
        pin_code(&["data", "realtime"], 2, "data realtime needs a verb"),
        pin_code(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "bars",
                "--for",
                "5s",
                "--addr",
                DEAD,
            ],
            2,
            "a lane the wire does not serve is refused by name",
        ),
        pin_code(
            &["data", "realtime", "watch", "binance:BTCUSDT", "--lane", "depth", "--addr", DEAD],
            2,
            "watch is bounded by default: it needs --for/--events/--unbounded",
        ),
        pin_code(&["data", "realtime", "record", "status"], 2, "record status does not exist"),
        pin_code(
            &["data", "realtime", "record", "add", "binance:BTCUSDT", "--addr", DEAD],
            2,
            "record --addr is designed and refused by name",
        ),
        pin_code(
            &["data", "realtime", "record", "add", "binance:BTCUSDT", "--lane", "depth"],
            2,
            "record has no --lane grain",
        ),
        pin_code(&["data", "source", "ls", "--addr", DEAD], 2, "source ls reaches no server"),
        pin_code(
            &["data", "source", "ls", "--store", "store"],
            2,
            "a data history flag on data source is refused by name",
        ),
        pin_code(&["data", "source", "show"], 2, "source show needs a name"),
        // trade
        pin_code(
            &["trade", "state", "halted", "--node", DEAD],
            2,
            "retired: trade state halted is trade halt",
        ),
        pin_code(&["trade", "state"], 2, "retired: trade state"),
        pin_code(
            &["trade", "submit", "binance", "BTCUSDT", "buy", "1", "--node", DEAD],
            2,
            "retired REPL word: submit is trade order submit",
        ),
        pin_code(
            &["trade", "buy", "binance", "BTCUSDT", "1", "--node", DEAD],
            2,
            "retired REPL word: buy",
        ),
        pin_code(
            &["trade", "orders", "--node", DEAD],
            2,
            "retired REPL word: orders is trade order ls",
        ),
        pin_code(
            &["trade", "positions", "--node", DEAD],
            2,
            "retired REPL word: positions is trade position ls",
        ),
        pin_code(
            &["trade", "flatten", "binance", "BTCUSDT", "--node", DEAD],
            2,
            "retired REPL word: flatten is trade position flatten",
        ),
        pin_code(
            &["trade", "panic", "--node", DEAD],
            2,
            "renamed: panic is trade position close-all",
        ),
        pin_code(
            &["trade", "close-all", "--node", DEAD],
            2,
            "retired REPL word: close-all is trade position close-all",
        ),
        pin_code(
            &["trade", "mount", "--node", DEAD],
            2,
            "retired REPL word: mount is trade strategy mount",
        ),
        pin_code(&["trade", "account"], 2, "trade account needs a verb"),
        pin_code(&["trade", "watch"], 2, "an unbuilt group is refused by name"),
        pin_code(&["trade", "nonsense"], 2, "an unknown group"),
        pin_code(&["trade"], 2, "the REPL needs --node"),
        pin_code(&["trade", "status"], 2, "trade status needs --node"),
        pin_code(&["trade", "halt"], 2, "trade halt needs --node"),
        pin_code(&["trade", "order"], 2, "trade order needs a verb"),
        pin_code(&["trade", "order", "ls"], 2, "trade order ls needs --node"),
        pin_code(&["trade", "order", "stops"], 2, "trade order stops needs --node"),
        pin_code(
            &["trade", "order", "submit", "binance", "BTCUSDT", "buy", "0.01", "@market", "--yes"],
            2,
            "a one-shot write needs --node",
        ),
        pin_code(
            &["trade", "order", "submit", "BTCUSDT", "buy", "0.01", "--node", DEAD, "--yes"],
            2,
            "submit needs a book first (three positionals is the old grammar)",
        ),
        pin_code(
            &[
                "trade", "order", "submit", "binance", "BTCUSDT", "buy", "0", "@market", "--node",
                DEAD, "--yes",
            ],
            2,
            "an order that cannot be sized is a usage error",
        ),
        pin_code(
            &["trade", "order", "ls", "binance#ALT", "--node", DEAD],
            2,
            "a route key is not a book selector",
        ),
        pin_code(
            &["trade", "order", "ls", "@mark", "--node", DEAD],
            2,
            "a mark is a designed-not-built form",
        ),
        pin_code(
            &["trade", "strategy", "mount", "binance", "BTCUSDT", "1m", "--node", DEAD, "--yes"],
            2,
            "mount needs --strategy",
        ),
        pin_code(
            &[
                "trade",
                "strategy",
                "mount",
                "binance",
                "BTCUSDT",
                "1m",
                "--strategy",
                "a.rs",
                "--name",
                "a",
                "--node",
                DEAD,
                "--yes",
            ],
            2,
            "the retired --name is no flag",
        ),
        pin_code(
            &[
                "trade",
                "strategy",
                "mount",
                "binance",
                "BTCUSDT",
                "1m",
                "--strategy",
                "a.rs",
                "--rhai",
                "b.rhai",
                "--node",
                DEAD,
                "--yes",
            ],
            2,
            "the retired --rhai is no flag",
        ),
        pin_code(
            &[
                "trade", "strategy", "mount", "binance", "BTCUSDT", "1m", "--file", "a.rs",
                "--node", DEAD, "--yes",
            ],
            2,
            "the renamed --file is refused naming --strategy",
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
        pin_code(
            &[
                "data", "history", "ls", "--addr", DEAD, "--kind", "bar", "--kind", "trade",
                "--json", "--json",
            ],
            2,
            "ls: a repeated flag is tolerated, the last value wins",
        ),
        pin_code(
            &[
                "data",
                "history",
                "universe",
                "--addr",
                DEAD,
                "--from",
                "2024-01-01",
                "--from",
                "2024-02-01",
            ],
            2,
            "universe: a repeated --from, last wins",
        ),
        pin_code(
            &["data", "history", "get", SPEC, "--days", "7", "--days", "9", "--addr", DEAD],
            2,
            "get: a repeated --days, last wins",
        ),
        pin_code(
            &["data", "history", "fetch", SPEC, "--days", "30", "--days", "60", "--addr", DEAD],
            2,
            "fetch: a repeated --days, last wins",
        ),
        pin_code(
            &[
                "data",
                "history",
                "rm",
                "--dry-run",
                "--dry-run",
                "--yes",
                "--kind",
                "bar",
                "--venue",
                "binance",
                "--engine",
                NO_ENGINE,
            ],
            2,
            "rm: repeated bare switches are tolerated",
        ),
        pin_code(
            &["data", "catalog", "ls", "--venue", "binance", "--search", "-perp", "--addr", DEAD],
            2,
            "catalog ls: a --search needle that starts with a single dash is a value",
        ),
        pin_code(
            &["data", "catalog", "ls", "--venue", "binance", "--venue", "okx", "--addr", DEAD],
            2,
            "catalog ls: a repeated --venue, last wins",
        ),
        pin_code(
            &[
                "data",
                "realtime",
                "watch",
                "binance:BTCUSDT",
                "--lane",
                "depth",
                "--lane",
                "book",
                "--events",
                "5",
                "--addr",
                DEAD,
            ],
            2,
            "watch: a repeated --lane, last wins",
        ),
    ]);
}
