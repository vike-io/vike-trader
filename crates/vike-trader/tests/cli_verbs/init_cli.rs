//! `vike-trader init` — the scaffold is IDEMPOTENT, `--reset` is narrow, and every shipped example
//! actually runs.
//!
//! Two kinds of test live here, and both are about a promise that is easy to make and hard to keep.
//!
//! # 1. The scaffold must never eat somebody's work
//!
//! These drive the REAL binary (`CARGO_BIN_EXE_vike-trader`) against a throwaway directory rather than
//! calling the parser, because the property is about what lands on DISK. `--dir` points every run
//! at a temp directory, so the tests are hermetic and never touch a real project — a scaffolding
//! command whose test suite wrote into the checkout would be its own worst example.
//!
//! # 2. The Rhai examples must RUN, and compiling is not evidence of that
//!
//! Rhai resolves function names at CALL time. A script naming a misspelled indicator — or any name
//! outside `crates/vike-rhai/src/engine/bindable.rs`'s `RHAI_INDICATORS`, the set the host actually
//! registers — compiles perfectly, then errors on every bar and self-disables after the
//! consecutive-error cap. It would look mounted and silently never trade. A shipped example that
//! teaches that is worse than no example, so `every_shipped_rhai_strategy_reaches_the_broker`
//! mounts each one through the real `RhaiStrategy`, drives real bars, and asserts an order arrives.
//!
//! ⚠ Nothing here names an indicator: every assertion about the callable set reads
//! `vike_rhai::RHAI_INDICATORS`, the same const the host binds from, so no test in this file can
//! pass while the shipped documentation describes a different set.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use vike_model::Strategy;
use vike_model::strategy::OrderBrokerMock;
use vike_rhai::RhaiStrategy;
use vike_trader::cmd::init::content;
use vike_trader::test_support::rising_bars;

/// Every file the scaffold ships, as the test's OWN list.
///
/// Deliberately a second copy rather than a read of `init`'s private table: a test that asked the
/// implementation what it ships could only ever agree with itself. This is the list a user was
/// promised, so a file silently dropped from the scaffold fails here.
const EXPECTED: &[&str] = &[
    "README.md",
    "presets/sma_cross/fast.toml",
    "presets/sma_cross/slow.toml",
    "presets/rsi_reversion/default.toml",
    "presets/ema_trend/default.toml",
    "indicators/README.md",
    "indicators/donchian_high.rhai",
    "indicators/streak.rhai",
    "profiles/README.md",
    "backtest_results/README.md",
    "notebooks/README.md",
    "notebooks/backtest_report.ipynb",
    "logs/README.md",
];

/// Every STARTER Rhai strategy, `(its path, its text)`: the strategy LIBRARY's files marked `starter = true`
/// (`strategies/` at the repository root, `vendor/vike-strategies` on an install), the one list the template
/// surfaces read and the presets tune (`vike_strategy::file::scan::starters`). `init` writes none of them since decision 0281's
/// amendment of 2026-12-10: a backtest reads a library file in place. Never none.
fn shipped_scripts() -> Vec<(String, String)> {
    let library = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    let found = vike_strategy::file::scan::starters(&library);
    assert!(!found.is_empty(), "{} holds no file marked `starter = true`", library.display());
    found
}

/// A file of the repository's strategy library, read at run time.
fn library(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Each shipped user INDICATOR, beside its source constant. Same second-copy discipline as
/// [`EXPECTED`]: asking `init` what it ships could only agree with itself.
const SHIPPED_INDICATORS: &[(&str, &str)] =
    &[("donchian_high", content::DONCHIAN_HIGH_RHAI), ("streak", content::STREAK_RHAI)];

/// ⚠ **The rosters' own completeness — the hole that let a shipped example be executed by nothing.**
///
/// [`SHIPPED_SCRIPTS`] and [`SHIPPED_INDICATORS`] are hand-written second copies, like [`EXPECTED`]
/// and for the same reason. Nothing held them TO it, and the gap is not theoretical:
/// [`every_shipped_rhai_strategy_reaches_the_broker`] and
/// [`every_shipped_indicator_computes_a_finite_value_by_its_own_warmup`] iterate the ROSTERS, while
/// every scaffold test iterates [`EXPECTED`]. So a sixth `.rhai` added to the scaffold joins
/// `EXPECTED`, passes every scaffold assertion, and is RUN by no gate at all — which is exactly the
/// "looks mounted and silently never trades" example this file's header calls worse than no example.
///
/// The direction is [`EXPECTED`] -> rosters and never the reverse. `EXPECTED` is the promise a user
/// was made, and it is itself pinned to what `init` really writes by the `--json` report tests'
/// `paths.len() == EXPECTED.len()`. With this test the chain closes end to end: what `init` ships
/// == `EXPECTED` == what a gate executes.
///
/// Both directions, because a stale row is the other half of the same defect: a roster naming a
/// file the scaffold no longer carries keeps passing while driving a script nobody receives.
///
/// It pins the LAYOUT as a side effect, and that is wanted: an indicator is promised at
/// `indicators/<name>.rhai` of the user's home, so an example shipped anywhere else reads here as unexecuted
/// rather than passing unnoticed. The library starters ([`SHIPPED_SCRIPTS`]) are each driven below too.
#[test]
fn every_shipped_rhai_file_is_executed_by_a_gate() {
    let executed: Vec<(&str, String)> =
        SHIPPED_INDICATORS.iter().map(|(n, _)| (*n, format!("indicators/{n}.rhai"))).collect();
    let shipped: Vec<String> =
        EXPECTED.iter().map(|r| r.to_string()).filter(|r| r.ends_with(".rhai")).collect();
    let shipped: Vec<&str> = shipped.iter().map(String::as_str).collect();

    let unexecuted: Vec<&str> =
        shipped.iter().copied().filter(|r| !executed.iter().any(|(_, p)| p == r)).collect();
    assert!(
        unexecuted.is_empty(),
        "these shipped .rhai files are executed by NO gate. Add a row to SHIPPED_SCRIPTS or \
         SHIPPED_INDICATORS so the execution tests drive them — a shipped example that nothing \
         runs is the one this file exists to prevent: {unexecuted:?}"
    );

    let stale: Vec<&str> = executed
        .iter()
        .filter(|(_, path)| !shipped.contains(&path.as_str()))
        .map(|(name, _)| *name)
        .collect();
    assert!(
        stale.is_empty(),
        "these roster rows name a file the scaffold no longer ships — delete the row: {stale:?}"
    );
}

/// Run the shipped binary in an environment that resolves no project settings, so `resolve_policy`
/// (which runs before EVERY subcommand) cannot pick up this machine's real `policy` rows.
fn run(args: &[&str]) -> Output {
    let empty_settings = std::env::temp_dir().join("vike_trader_init_no_settings");
    Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args(args)
        .env("VIKE_SETTINGS_DIR", &empty_settings)
        .env_remove("VIKE_MAX_ORDER_NOTIONAL")
        .env_remove("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL")
        .output()
        .unwrap_or_else(|e| panic!("run vike-trader {args:?}: {e}"))
}

/// `vike-trader init --dir <root> [extra]` in the project ABOVE `root` (its settings folder named), asserted to
/// have succeeded. `--dir` names the one folder `user_data/`'s samples and the home's indicators both go to.
fn init(root: &Path, extra: &[&str]) -> String {
    let mut args = vec!["init", "--dir", root.to_str().unwrap()];
    args.extend_from_slice(extra);
    let project = root.parent().expect("user_data sits in a project");
    let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args(&args)
        .env("VIKE_SETTINGS_DIR", project.join("settings"))
        .env_remove("VIKE_USER_DATA_DIR")
        .env_remove("VIKE_MAX_ORDER_NOTIONAL")
        .env_remove("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL")
        .output()
        .unwrap_or_else(|e| panic!("run vike-trader {args:?}: {e}"));
    assert!(
        out.status.success(),
        "init {extra:?} must exit 0; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn read(root: &Path, rel: &str) -> String {
    let path = at(root, rel);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
        .replace("\r\n", "\n")
}

/// Join a `/`-separated relative path, one component at a time — the tests describe paths the way
/// the docs do, and a literal join would make ONE oddly-named component on Windows.
fn at(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(root.to_path_buf(), |p, c| p.join(c))
}

fn scratch(name: &str) -> tempfile::TempDir {
    tempfile::Builder::new().prefix(&format!("vike_init_{name}_")).tempdir().expect("temp dir")
}

// ── 1. the scaffold ──────────────────────────────────────────────────────────────────────────

/// A fresh scaffold creates every promised file, and PRINTS the map — the command's other job. A
/// user who has to go looking for a README to find out what was just created got half a feature.
#[test]
fn a_fresh_scaffold_creates_every_file_and_prints_the_map() {
    let tmp = scratch("fresh");
    let root = tmp.path().join("user_data");
    let stdout = init(&root, &[]);

    for rel in EXPECTED {
        assert!(at(&root, rel).is_file(), "{rel} was not created");
    }
    assert!(!tmp.path().join("strategies").exists(), "init writes no strategy file");
    assert!(!tmp.path().join("users").exists(), "...nor anything in a user's home outside --dir");
    // The one folder that ships no example still exists — an absent folder makes the feature
    // undiscoverable, which is the whole reason it is created empty rather than on demand.
    assert!(at(&root, "logs").is_dir(), "logs/ must exist even though it ships only a README");

    assert!(stdout.contains(content::MAP), "the printed output must carry the map verbatim");
    assert!(stdout.contains("user_data:"), "the output must name WHERE it scaffolded");
}

/// ⚠ The property this command lives or dies by: **a re-run never overwrites an edited file.**
/// Also covers the file the user ADDED, which no flag in this command may touch — `--reset` works
/// off a fixed table, so a strategy somebody wrote is not reachable by it.
#[test]
fn re_running_leaves_edits_and_new_files_alone() {
    let tmp = scratch("rerun");
    let root = tmp.path().join("user_data");
    init(&root, &[]);

    let edited = "// MY EDIT — this must survive\nfn indicator() {}\n";
    std::fs::write(at(&root, "indicators/streak.rhai"), edited).unwrap();
    std::fs::write(at(&root, "presets/sma_cross/slow.toml"), "# my preset\n").unwrap();
    let mine = at(&root, "indicators/my_own.rhai");
    std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
    std::fs::write(&mine, "fn on_bar(strategy) { strategy.close_all(); }\n").unwrap();
    // A shipped file the user DELETED comes back on a plain re-run: absent is not "edited".
    std::fs::remove_file(at(&root, "presets/ema_trend/default.toml")).unwrap();

    let stdout = init(&root, &[]);

    assert_eq!(
        read(&root, "indicators/streak.rhai"),
        edited,
        "a re-run must not overwrite an edited sample indicator"
    );
    assert_eq!(read(&root, "presets/sma_cross/slow.toml"), "# my preset\n", "nor an edited sample");
    assert!(mine.is_file(), "a file the user added must be untouched");
    assert!(at(&root, "presets/ema_trend/default.toml").is_file(), "a deleted sample is restored");
    assert!(
        stdout.contains("ema_trend/default.toml"),
        "the report must name what it recreated: {stdout}"
    );
}

/// A re-run that changes nothing says so, rather than printing a wall of lines that all mean
/// "nothing happened".
#[test]
fn a_clean_re_run_reports_nothing_to_do() {
    let tmp = scratch("noop");
    let root = tmp.path().join("user_data");
    init(&root, &[]);
    let stdout = init(&root, &[]);
    assert!(stdout.contains("nothing to do"), "expected a no-op report, got: {stdout}");
}

/// `--reset` restores a sample the user edited — the Freqtrade `create-userdir --reset` behaviour,
/// and the reason the DEFAULT is safe. It is still narrow: a file the user ADDED is not in the
/// shipped table, so no flag here can reach it.
#[test]
fn reset_restores_an_edited_sample_but_not_a_file_you_wrote() {
    let tmp = scratch("reset");
    let root = tmp.path().join("user_data");
    init(&root, &[]);

    std::fs::write(at(&root, "presets/sma_cross/fast.toml"), "# broken\n").unwrap();
    std::fs::remove_file(at(&root, "notebooks/backtest_report.ipynb")).unwrap();
    let mine = at(&root, "indicators/my_own.rhai");
    std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
    std::fs::write(&mine, "fn on_bar(strategy) { strategy.close_all(); }\n").unwrap();

    let stdout = init(&root, &["--reset"]);

    assert_eq!(
        read(&root, "presets/sma_cross/fast.toml"),
        content::PRESET_SMA_FAST,
        "--reset must restore an edited sample to the shipped bytes"
    );
    assert_eq!(
        read(&root, "notebooks/backtest_report.ipynb"),
        content::NOTEBOOK_IPYNB,
        "--reset must restore a DELETED sample too"
    );
    assert_eq!(
        std::fs::read_to_string(&mine).unwrap(),
        "fn on_bar(strategy) { strategy.close_all(); }\n",
        "--reset must never touch a file the user wrote"
    );
    assert!(stdout.contains("restore"), "the report must say what it restored: {stdout}");
}

/// `--dry-run` reports and writes nothing — a command that can overwrite must be able to answer
/// "what would you do?" before it does it.
#[test]
fn dry_run_writes_nothing() {
    let tmp = scratch("dry");
    let root = tmp.path().join("user_data");

    let stdout = init(&root, &["--dry-run"]);
    assert!(stdout.contains("nothing was written"), "the report must say it wrote nothing");
    assert!(!root.exists(), "--dry-run must not create the directory");
    assert!(!tmp.path().join("strategies").exists(), "...nor the strategies folder");

    // ...and on an EDITED tree, --reset --dry-run reports the restore without performing it.
    init(&root, &[]);
    std::fs::write(at(&root, "presets/sma_cross/slow.toml"), "# mine\n").unwrap();
    let stdout = init(&root, &["--reset", "--dry-run"]);
    assert!(
        stdout.contains("sma_cross/slow.toml"),
        "must report the file it would restore: {stdout}"
    );
    assert_eq!(
        read(&root, "presets/sma_cross/slow.toml"),
        "# mine\n",
        "--dry-run must not perform the restore it reported"
    );
}

/// ⚠ **A capability somebody expects and does not find must be explained where they look.**
///
/// This test used to assert that the root README explained the ABSENCE of `indicators/`. The folder
/// ships now, so that premise is gone — but the half of the guarantee that survives is the half
/// that was always load-bearing: a `.rs` indicator is still impossible here, and an unexplained
/// "no" is indistinguishable from a broken scaffold.
///
/// It is stated as OUT OF SCOPE rather than deferred, deliberately: `vike-indicators`' registry is a
/// compile-time table under a bit-parity law, so "later" would leave somebody waiting for something
/// that is not coming. And a refusal has to name the thing you CAN do, or it is only bad news.
#[test]
fn the_root_readme_explains_the_indicator_it_still_cannot_ship() {
    let readme = content::readme();
    assert!(readme.contains("`.rs` indicator"), "the impossible half must be named");
    assert!(
        readme.contains("out of scope"),
        "the Rust half is not deferred — saying so is the point"
    );
    assert!(
        readme.contains("Rhai indicator"),
        "it must point at what IS writable, not only at what is refused"
    );
    assert!(
        readme.contains("vike-trader indicators"),
        "...and at the way to see what is already callable"
    );
}

/// ⚠ The user-facing Rhai README must POINT AT the roster instead of reproducing it.
///
/// It used to say "`sma(period)`, `ema(period)`, `rsi(period)`. These three, and no others." — true
/// on the day it was written, and a lie the moment the host widened. A page that names a closed set
/// has to be edited in lockstep with a binding it cannot see; a page that names the COMMAND cannot
/// go stale at all. Non-vacuity: the command it names is asserted to exist, and
/// `crates/vike-trader/tests/cli_verbs/indicators_cli.rs` pins that its output is exactly the bound set.
#[test]
fn the_rhai_readme_names_the_roster_command_rather_than_a_closed_set() {
    let readme = library("README.md");
    assert!(
        readme.contains("vike-trader indicators"),
        "the README must tell a user how to SEE the callable set"
    );
    assert!(
        !readme.contains("and no others"),
        "the README must not claim a closed indicator set — it cannot see the binding"
    );
    // The command it points at is real and discoverable from the top-level help.
    let top = run(&["--help"]);
    assert!(top.status.success());
    assert!(
        String::from_utf8_lossy(&top.stdout).contains("indicators"),
        "the README points at `vike-trader indicators`; the top-level help must list it"
    );
}

// ── 2. the examples ──────────────────────────────────────────────────────────────────────────

// The bars are `vike_trader::test_support::rising_bars`: 80 of them clear the slowest shipped warm-up
// (`slow = 30`) with room to spare, and monotone closes put all three strategies in a decided state
// (fast above slow, RSI pinned high, close above its EMA), so every one of them has something to do.

/// ⚠ **The gate behind "the shipped examples actually run."** Each script is mounted through the
/// REAL `RhaiStrategy` and driven over real bars; an order must reach the broker.
///
/// Non-vacuous by construction: a script whose indicator name the host does not bind returns `NaN`
/// forever, so its `is_nan()` guard returns early on every bar and NOTHING reaches the broker —
/// which is exactly what this asserts against. The same is true of a hook that errors: the
/// strategy self-disables and submits nothing.
#[test]
fn every_shipped_rhai_strategy_reaches_the_broker() {
    for (name, src) in shipped_scripts() {
        let src = &src;
        let mut strat =
            RhaiStrategy::compile(src).unwrap_or_else(|e| panic!("{name} must compile: {e}"));
        // a script sizes by a share of the equity, so the inert broker's 0.0 would size nothing
        let mut broker = OrderBrokerMock { equity: 10_000.0, ..OrderBrokerMock::default() };
        for bar in rising_bars(80) {
            broker.price = bar.close;
            let seen = broker.placed.len();
            strat.on_bar(&mut broker, &bar);
            // what it OPENS is 10% of the equity at this close, never a fixed quantity (the broker
            // never fills, so every order opens)
            let want = 10_000.0 * 10.0 / 100.0 / bar.close;
            for (_, _, _, qty, _, _) in &broker.placed[seen..] {
                assert!(
                    (qty - want).abs() <= 1e-12 * want,
                    "{name} sized {qty} at {}, not 10% of the equity ({want})",
                    bar.close
                );
            }
        }
        // A script's orders go through the `strategy` object, so they land on the order seam
        // (`placed`), not on the untagged `markets` lane the removed order functions used.
        assert!(
            !broker.placed.is_empty(),
            "{name} placed no order over 80 bars — an example that silently never trades is worse \
             than no example. Check that every indicator it calls is host-bound \
             (`vike_rhai::RHAI_INDICATORS`)."
        );
        for (_, tag, side, qty, _, _) in &broker.placed {
            assert!(!tag.is_empty(), "{name} placed an order with no name");
            assert!(*side == 1 || *side == -1, "{name} sent side {side}, not ±1");
            assert!(*qty > 0.0, "{name} sent a non-positive qty {qty}");
        }
    }
}

/// Every shipped script's knobs are DISCOVERABLE — `param()` is called at the top level, which is
/// where `vike-trader backtest params` and a profile's `[sweep]` grid look for it. A `param()`
/// call moved inside `on_bar` still works at run time and reports nothing here, so the two surfaces
/// that show a user their knobs would show an empty list. The size every example shares is no `param()` knob:
/// it is the header's `[params.size]`, which the host hands every entry stating none.
#[test]
fn every_shipped_rhai_strategy_declares_its_knobs_at_the_top_level() {
    for (name, src) in shipped_scripts() {
        let src = &src;
        let params =
            vike_rhai::discover_params(src).unwrap_or_else(|e| panic!("{name} must compile: {e}"));
        assert!(!params.is_empty(), "{name} declares no param() knobs");
        let header = vike_strategy::file::StrategyFileHeader::parse(src)
            .unwrap_or_else(|e| panic!("{name}'s header: {e}"));
        assert!(header.param("size").is_some(), "{name} must declare `[params.size]`");
    }
}

/// ⚠ The rule the examples exist to teach: **an indicator is read on every bar, before any branch
/// or early return.** An indicator only advances when the script calls it, so a call inside an `if`
/// silently stops being an average of the last N bars.
///
/// Checked structurally — the first statement of `on_bar` that mentions an indicator must come
/// before the first `if` or `return` in the body. Crude, and deliberately so: the alternative is
/// trusting that whoever edits an example remembers, and this failure is invisible in a result.
///
/// ⚠ The set of names searched for is `vike_rhai::RHAI_INDICATORS`, not a hard-coded
/// `["sma(", "ema(", "rsi("]`. The hard-coded form was correct only while the host bound exactly
/// those three: an example switched to a fourth indicator would have tripped the
/// "calls no indicator at all" panic with a message describing the opposite of the truth.
#[test]
fn every_shipped_rhai_strategy_reads_its_indicators_before_it_branches() {
    for (name, src) in shipped_scripts() {
        let src = &src;
        let body = src
            .split("fn on_bar(strategy)")
            .nth(1)
            .unwrap_or_else(|| panic!("{name} has no fn on_bar(strategy)"));
        // Strip comment lines: the examples EXPLAIN this rule in prose containing both words.
        let code: String = body
            .lines()
            .map(|l| l.split("//").next().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n");
        let first_indicator = vike_rhai::RHAI_INDICATORS
            .iter()
            .filter_map(|n| code.find(&format!("{n}(")))
            .min()
            .unwrap_or_else(|| panic!("{name}'s on_bar calls no indicator at all"));
        let first_branch =
            ["if ", "return"].iter().filter_map(|n| code.find(n)).min().unwrap_or(usize::MAX);
        assert!(
            first_indicator < first_branch,
            "{name} branches before reading its indicator — the indicator would skip bars and \
             quietly stop being an average of the last N"
        );
    }
}

// The shipped scripts must REACH THE BROKER, not merely compile.
//
// ⚠ This replaced a test that asserted the opposite of the truth. It forbade `abs(` on the belief
// that the host does not register it — and rhai 1.25.1 DOES: `abs(f64)` arrives from
// `packages/arithmetic.rs`'s `f64_functions` via `ArithmeticPackage` -> `CorePackage` ->
// `StandardPackage`, which `vike_rhai::engine`'s `build_engine` starts from. Three tests that
// already pass drive `abs` over real bars and assert trades happen, so the claim was refutable
// from inside the repo. A merge gate asserting a falsehood does not merely fail to catch bugs; it
// FORBIDS CORRECT CODE, and it shipped that falsehood to users in `RHAI_README`.
//
// The real hazard is the class, not the name: rhai resolves a function name when the line RUNS, so
// an unbound call compiles, raises on every bar, and self-disables after ten failures. Only
// EXECUTION catches that — which is what `every_shipped_rhai_strategy_reaches_the_broker` does.
// This test is deliberately gone rather than rewritten; a name-based check cannot see the class.

/// **A fresh `init` writes NO run profile and NO result, and prints how to load real bars and run a
/// strategy file without one** (the owner's rulings of 2026-11-13: no demo or fake data, and no
/// example profiles — a profile is the user's own recipe). The printed lines are examples with
/// placeholders, never a ticker; `crate::cmd::init`'s unit tests drive each through the real parser.
#[test]
fn a_fresh_init_writes_no_profile_and_prints_how_to_load_data_and_run() {
    let tmp = scratch("accepted");
    let root = tmp.path().join("user_data");
    let stdout = init(&root, &[]);
    let listed = |dir: &str| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(at(&root, dir))
            .unwrap_or_else(|e| panic!("{dir}/ was not created: {e}"))
            .map(|e| e.expect("an entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    assert_eq!(listed("profiles"), ["README.md"], "no run profile ships");
    assert_eq!(listed("backtest_results"), ["README.md"], "no result ships");
    assert!(stdout.contains("vike-trader data history import <FORMAT> <DATASET>"), "{stdout}");
    assert!(stdout.contains("vike-trader backtest run --local --strategy <FILE>"), "{stdout}");
    assert!(stdout.contains("--venue <VENUE> --symbol <SYMBOL> --interval <INTERVAL>"), "{stdout}");
    // A run has no default window, and the balance (10000 when left out) is printed to be seen.
    assert!(stdout.contains("--from <FROM> --to <TO> --cash <CASH>"), "{stdout}");
    assert!(!stdout.contains("--source demo"), "no demo data exists: {stdout}");
    assert!(!stdout.contains("--profile"), "no profile ships to name: {stdout}");
}

/// The notebook is a valid notebook, reads the results folder the user fills, and ships beside NO
/// sample: a result nobody ran would be invented numbers (the owner's ruling of 2026-11-13).
#[test]
fn the_notebook_is_valid_json_and_reads_the_results_the_user_saves() {
    let nb: serde_json::Value =
        serde_json::from_str(content::NOTEBOOK_IPYNB).expect("the notebook must be JSON");
    assert_eq!(nb["nbformat"].as_i64(), Some(4), "must be nbformat 4");
    assert!(nb["cells"].as_array().is_some_and(|c| !c.is_empty()), "the notebook has no cells");
    assert!(
        content::NOTEBOOK_IPYNB.contains("../backtest_results"),
        "the notebook must read the folder the user saves results into"
    );
    assert!(!content::NOTEBOOK_IPYNB.contains("sample_"), "no sample result ships to read");
}

/// `--help` is a success on stdout, like every other subcommand, and the top-level help lists the
/// command — a scaffolding command nobody can find is the same as no scaffolding command.
#[test]
fn help_is_clean_and_the_command_is_advertised() {
    let out = run(&["init", "--help"]);
    assert!(out.status.success(), "`init --help` must exit 0");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.to_lowercase().contains("usage:"), "help must go to stdout");
    assert!(stdout.contains("--reset"), "help must document --reset");
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("help requested"),
        "the internal short-circuit token must never reach a user"
    );

    let top = run(&["--help"]);
    assert!(
        String::from_utf8_lossy(&top.stdout).contains("init"),
        "the top-level help must list `init`"
    );
}

/// ⚠ **The indicator twin of `every_shipped_rhai_strategy_reaches_the_broker`.** Each shipped
/// `indicators/*.rhai` is compiled through the REAL `vike_rhai::compile_indicator` and streamed
/// over real bars; it must produce a FINITE value, and it must have stopped warming up by the time
/// its own `warmup()` says it has.
///
/// Non-vacuous by construction, and this is the whole point: a broken indicator does not fail — it
/// returns NaN forever, which is indistinguishable from warming up, so a user copying the example
/// would get a strategy that silently never trades. Compiling proves nothing here (rhai resolves a
/// name when the line RUNS), and neither does one bar.
#[test]
fn every_shipped_indicator_computes_a_finite_value_by_its_own_warmup() {
    use vike_indicators::Indicator;

    for (name, src) in SHIPPED_INDICATORS {
        let mut indicator = vike_rhai::compile_indicator(name, src)
            .unwrap_or_else(|e| panic!("{name} must compile: {e}"));
        let warm = indicator.lookback();
        let bars = rising_bars(80);
        assert!(warm < bars.len(), "{name} declares a warm-up of {warm}, longer than this test");

        let mut lines = indicator.value();
        let out: Vec<f64> = bars
            .iter()
            .map(|b| {
                indicator.next(b, &mut lines);
                lines[0]
            })
            .collect();
        assert!(
            out[warm].is_finite(),
            "{name} is still NaN at bar {warm}, its own declared warm-up — a user copying this \
             example would get a strategy that silently never trades. Fault: {:?}",
            indicator.fault()
        );
        assert!(indicator.fault().is_none(), "{name} faulted: {:?}", indicator.fault());
        assert!(
            out.iter().skip(warm).all(|v| v.is_finite()),
            "{name} goes back to NaN after warming up, which no caller can distinguish from a \
             fault: {out:?}"
        );
    }
}

/// A shipped indicator must be CALLABLE under the name its filename gives it — the load path
/// refuses a name that shadows a built-in or a host verb, so an example that tripped that rule
/// would scaffold and then never load.
#[test]
fn every_shipped_indicator_has_a_name_the_loader_accepts() {
    for (name, _) in SHIPPED_INDICATORS {
        assert!(
            vike_rhai::user_indicator_conflict(name).is_none(),
            "{name} would be refused at load: {:?}",
            vike_rhai::user_indicator_conflict(name)
        );
    }
}

/// The README teaches `this`-carried state as the reason the folder exists, so an example that
/// carried none would contradict the document beside it — and would also be expressible as a plain
/// function in a strategy, making the folder pointless.
#[test]
fn every_shipped_indicator_actually_keeps_state_between_bars() {
    for (name, src) in SHIPPED_INDICATORS {
        assert!(
            src.contains("this."),
            "{name} keeps no state, so it demonstrates nothing this folder is for"
        );
    }
}

/// The shipped `donchian_high` example declares a `param()` knob, and that knob must be REACHABLE
/// from a call site — the README beside it now teaches `donchian_high(50)`, so an example whose
/// parameter was decorative would make the document wrong.
#[test]
fn a_shipped_indicators_declared_knob_is_reachable_from_a_call_site() {
    use vike_indicators::Indicator;

    let indicator = vike_rhai::compile_indicator("donchian_high", content::DONCHIAN_HIGH_RHAI)
        .expect("compiles");
    assert!(!indicator.params().is_empty(), "the example must declare a knob the README can teach");

    // The knob must MOVE something observable. Warm-up is the cheapest such witness: a wider window
    // warms later, and an implementation that recorded the argument without applying it would
    // report the same warm-up for both.
    let default_warm = indicator.lookback();
    let wider =
        vike_rhai::compile_indicator_with("donchian_high", content::DONCHIAN_HIGH_RHAI, &[50.0])
            .expect("compiles with an argument");
    assert!(
        wider.lookback() > default_warm,
        "a wider lookback must warm later ({} vs {default_warm}) — otherwise the argument did \
         nothing",
        wider.lookback()
    );
}

/// The two shipped indicators demonstrate BOTH answers to `fn overlay()`, and each is the right one
/// for what it computes: `donchian_high` is a PRICE and declares the hook, `streak` is a bar count
/// and takes the default (its own pane).
///
/// Non-vacuous in both directions — a hard-coded `true` fails on `streak` and a hard-coded `false`
/// fails on `donchian_high` — and that is the point: the scaffold is the one file a new user reads,
/// its comment invites them to DELETE the hook to see the difference, and the README beside it
/// teaches the same three lines. An edit that dropped the hook, or a compile that stopped reading
/// it, would leave all three documents describing a feature the shipped example no longer shows,
/// with nothing anywhere to notice.
#[test]
fn the_shipped_indicators_demonstrate_both_chart_placements() {
    let price = vike_rhai::compile_indicator("donchian_high", content::DONCHIAN_HIGH_RHAI)
        .expect("compiles");
    assert!(
        price.is_overlay(),
        "donchian_high is a price — it declares `fn overlay() {{ true }}` and must draw over the \
         candles"
    );

    let counter = vike_rhai::compile_indicator("streak", content::STREAK_RHAI).expect("compiles");
    assert!(
        !counter.is_overlay(),
        "streak is a bar count — it declares no `overlay()`, and the safe default is its own pane"
    );
}

// ── 3. the machine rendering ─────────────────────────────────────────────────────────────────

/// `init --dry-run --json` answers with ONE JSON document naming every shipped file and what would
/// happen to it — and writes nothing, which is what `--dry-run` promises and what a caller running
/// this to plan an install depends on.
///
/// ⚠ It asserts the document is the WHOLE of stdout. The human rendering prints the folder map and
/// four blocks of next-step prose; leaving any of that beside the JSON would hand a caller a stream
/// that does not parse, which is the one way a machine-readable flag can be worse than no flag.
#[test]
fn dry_run_json_lists_every_file_and_writes_nothing() {
    let scratch = scratch("json_dry");
    let root = scratch.path().join("user_data");

    let text = init(&root, &["--dry-run", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("`init --json` must print ONE JSON document: {e}\n{text}"));

    assert_eq!(doc["dry_run"], serde_json::json!(true));
    assert_eq!(doc["reset"], serde_json::json!(false));
    assert_eq!(doc["user_data"].as_str(), root.to_str());

    // `user_data/`'s rows and the home's (the indicator samples): `--dir` names one folder for both.
    let files: Vec<&serde_json::Value> = doc["files"]
        .as_array()
        .expect("files is an array")
        .iter()
        .chain(doc["home"]["files"].as_array().expect("home.files is an array"))
        .collect();
    let paths: Vec<&str> = files.iter().map(|f| f["path"].as_str().expect("a string")).collect();
    for rel in EXPECTED {
        assert!(paths.contains(rel), "the report must name every shipped file; missing {rel}");
    }
    assert_eq!(paths.len(), EXPECTED.len(), "…and nothing else: {paths:?}");
    assert!(doc.get("strategies").is_none(), "init writes no strategy file and reports none");
    assert_eq!(doc["home"]["dir"].as_str(), root.to_str(), "--dir is the home too");
    // A fresh directory: every one of them WOULD be created.
    for f in files {
        assert_eq!(f["action"], serde_json::json!("created"), "{f}");
    }

    assert!(!root.exists(), "--dry-run must write nothing, not even the directory");
}

/// The second run reports `kept` for every file — and reports them at all. The human rendering
/// COUNTS the unchanged ones (a wall of `kept` lines buries the one line that matters); a machine
/// has the opposite need, because a filtered array cannot distinguish "unchanged" from "not
/// shipped".
#[test]
fn a_json_report_names_the_unchanged_files_the_human_one_only_counts() {
    let scratch = scratch("json_second");
    let root = scratch.path().join("user_data");

    init(&root, &[]); // the real scaffold
    let text = init(&root, &["--json"]);
    let doc: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");

    assert_eq!(doc["dry_run"], serde_json::json!(false));
    let files: Vec<&serde_json::Value> = doc["files"]
        .as_array()
        .expect("files is an array")
        .iter()
        .chain(doc["home"]["files"].as_array().expect("home.files is an array"))
        .collect();
    assert_eq!(files.len(), EXPECTED.len(), "every shipped file has a row, kept included");
    for f in files {
        assert_eq!(f["action"], serde_json::json!("kept"), "{f}");
    }

    // …and the human rendering of the same run counts them instead of listing them.
    let human = init(&root, &[]);
    assert!(human.contains("nothing to do"), "{human}");
}

/// `--reset` over an edited sample reports `restored`, and the flag is echoed — the two together
/// are what let a caller read an `action` without knowing which flags produced it.
#[test]
fn a_restored_sample_is_reported_as_restored() {
    let scratch = scratch("json_reset");
    let root = scratch.path().join("user_data");

    init(&root, &[]);
    std::fs::write(at(&root, "presets/sma_cross/fast.toml"), "# edited by hand\n").expect("edit");

    let text = init(&root, &["--reset", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(doc["reset"], serde_json::json!(true));

    let restored: Vec<&str> = doc["files"]
        .as_array()
        .expect("files is an array")
        .iter()
        .filter(|f| f["action"] == serde_json::json!("restored"))
        .map(|f| f["path"].as_str().expect("a string"))
        .collect();
    assert_eq!(
        restored,
        vec!["presets/sma_cross/fast.toml"],
        "only the edited sample: {restored:?}"
    );
}
