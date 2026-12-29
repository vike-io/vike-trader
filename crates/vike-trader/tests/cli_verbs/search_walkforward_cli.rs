//! End-to-end tests for `vike-trader backtest run`'s parameter SEARCH and its WALK-FORWARD over the
//! v7 PROFILE-shaped datahub verbs.
//!
//! ⚠ The file name says `walkforward` and there is no such VERB any more — decision 3 of
//! `docs/superpowers/specs/2026-09-12-backtest-cli-surface-design.md` folded it into
//! `backtest run`, where the PROFILE selects it. The name is kept deliberately: other files cite
//! this exact path — `crates/vike-trader/src/cmd/backtest.rs` and `crates/vike-trader/src/surface.rs`
//! among them — and a rename invalidates every one of them at once, the #1754 failure
//! `crates/vike-ops/tests/hygiene/path_key_gate.rs` exists to generalise.
//! ⚠ This used to give `crates/vike-ops/tests/hygiene/journal_scratch_gate.rs`'s `TREE_PIN` as the reason.
//! That row LEFT when `write_temp_profile` stopped leaking (it returns a self-deleting handle
//! now), so it no longer names this path.
//!
//! ⚠ This file was `sweep_walkforward_cli.rs`. Ruling 13 of
//! `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md` deleted the `sweep` verb
//! — the word "optimize" lives in `--optimizer`, not in a second verb — so the search half now
//! drives `backtest`. What each case asserts is unchanged except where the ROUTING changed, and
//! the one that did is called out at its site.
//!
//! Hermetic and loopback-only, the exact pattern of `backtest_cli.rs`: spawn the REAL
//! [`vike_backtesthub::backtesthub_server::serve`] over an in-memory `HistoryStoreMemory` on an ephemeral `127.0.0.1:0` port and
//! run the SHIPPED bin against that address. These verbs run the DataFusion-free
//! `vike_backtest` over that store — the same profile verbs a Studio sends since row 5.4 of the
//! research-cloud plan retired its DTO-shaped `RunParamscan`/`RunWalkforward` (there is no
//! Studio-less server mode any more: decision 0153).
//!
//! A run that must answer a report is served ONE bar of its series ([`spawn_server_with_a_bar`]: a series
//! holding no bar in the window is refused), so these assert the PLUMBING —
//! profile TOML → server → harness → report JSON → rendered table — not results. The bit-parity of
//! the numbers is `vike-datahub`'s `run_sweep_walkforward_profile_roundtrip` gate.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

// ⚠ The backtesthub, not `vike_datahub::serve`. Ruling 7 of
// `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md` moved the `Run*` verbs to
// `vike-backend backtesthub --addr`, so pointing this harness at the data daemon would now prove a
// wrong-plane refusal while claiming to prove the command works.
use vike_backtesthub::test_support::{spawn_server, spawn_server_holding};

/// A loopback backtesthub holding one `1d` bar of [`profile`]'s series inside its window.
fn spawn_server_with_a_bar() -> SocketAddr {
    let day = vike_marketdata::interval::BarInterval::from_word("1d").expect("an interval");
    let bar = vike_marketdata::Bar::ohlcv(0, 100.0, 100.0, 100.0, 100.0, 1.0);
    let binance = vike_model::SeriesOrigin::venue(vike_model::Venue::Binance);
    spawn_server_holding(binance, "BTCUSDT", day, &[bar], vike_strategy_lab::stand_in)
}

/// A minimal, valid bar-mode profile. `{extra}` appends the `[sweep]` / `[walkforward]` section a
/// given test needs.
fn profile(extra: &str) -> String {
    format!(
        r#"
name = "vike_trader_profile_verb_smoke"

[data]
venue = "binance"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "1d"
from = "0"
to = "100000"

[account]
initial_capital = 1000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
symbol = "BTCUSDT"
{extra}
"#
    )
}

/// The `[paramscan]` section of a two-point grid over the trade size's units.
const SIZE_AXIS: &str = "\n[paramscan]\nsize.order_units = [1.0, 2.0]\n";

/// A temp profile that DELETES ITSELF — the file and the private directory holding it — when the
/// handle drops, on a passing case and on a failing assertion's unwind alike. It derefs to the
/// profile's `Path`, so every call site reads exactly as it did when this was a bare `PathBuf`.
struct TempProfile {
    /// Owns the directory the profile sits in; its `Drop` IS the cleanup. Never read — it exists to
    /// be dropped, and binding it here rather than to `_` is what keeps it alive for the case.
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl std::ops::Deref for TempProfile {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

/// Write `contents` to a profile inside a fresh, uniquely-named temp directory owned by the
/// returned handle — so parallel cases never collide, and nothing outlives the case.
///
/// ⚠ This returned a bare `PathBuf` under the system temp directory and said "the OS reclaims the
/// temp dir", which is false wherever `TMPDIR` points at a directory nothing sweeps (the CI runners
/// and the verification lanes) — the leak `crates/vike-trader/tests/shipped_cli/backtest_cli.rs`'s
/// `write_temp_profile` was found committing at scale, one `vike_trader_pv_*.toml` per call here. The
/// `remove_file` each case ended with ran on a PASSING case only, so every failing one leaked too.
fn write_temp_profile(contents: &str, tag: &str) -> TempProfile {
    let dir = tempfile::Builder::new()
        .prefix(&format!("vike_trader_pv_{tag}_"))
        .tempdir()
        .expect("create temp profile directory");
    let path = dir.path().join("profile.toml");
    std::fs::write(&path, contents).expect("write temp profile");
    TempProfile { _dir: dir, path }
}

/// The helper's own contract, pinned because every case in this file leans on it: the profile is a
/// real file while its handle lives, and once the handle drops neither the file nor the directory
/// holding it is left behind. A helper returning a bare path fails here — dropping a `PathBuf`
/// removes nothing.
#[test]
fn a_temp_profile_is_removed_when_its_handle_drops() {
    let handle = write_temp_profile(&profile(""), "dropcheck");
    let path = handle.to_path_buf();
    let dir = path.parent().expect("a profile path has a parent").to_path_buf();
    assert!(path.is_file(), "the profile must exist while its handle lives: {}", path.display());

    drop(handle);
    assert!(!path.exists(), "the profile outlived its handle: {}", path.display());
    assert!(
        !dir.exists(),
        "the profile's private directory outlived its handle — the profile must live in a \
         directory the handle OWNS, never loose in the shared temp root: {}",
        dir.display()
    );
}

/// …and the half a trailing `remove_file` never had: a case that PANICS mid-way leaves nothing
/// behind either, because the unwind drops the handle.
#[test]
fn a_temp_profile_is_removed_when_the_case_panics() {
    let mut seen: Option<PathBuf> = None;
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let handle = write_temp_profile(&profile(""), "unwindcheck");
        seen = Some(handle.to_path_buf());
        panic!("a failing assertion, mid-case");
    }));
    assert!(unwound.is_err(), "the closure must have panicked");
    let path = seen.expect("the closure wrote the profile before it panicked");
    assert!(!path.exists(), "a panicking case leaked its profile: {}", path.display());
}

/// Run the shipped bin as `vike-trader backtest run --profile <file> --addr <addr> [extra…]`.
///
/// ⚠ The sub-verb is not a parameter any more. It was, while `backtest` and `walkforward` were two
/// top-level verbs; decision 3 folded the second into the first and decision 11 made the sub-verb
/// mandatory, so every case in this file drives the SAME two tokens and what varies is the
/// PROFILE — which is the routing property the file exists to pin.
fn run_cli(profile_path: &Path, addr: SocketAddr, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args(["backtest", "run"])
        .arg("--profile")
        .arg(profile_path)
        .arg("--addr")
        .arg(addr.to_string())
        .args(extra)
        .output()
        .unwrap_or_else(|e| panic!("run vike-trader backtest run: {e}"))
}

/// A profile with a `[sweep]` grid: the CLI ships the TOML, the server expands + ranks it, and the
/// rendered table names every grid point.
#[test]
fn a_sweep_profile_routes_to_the_search_verb_and_prints_the_server_ranked_table() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let path = write_temp_profile(&profile(SIZE_AXIS), "sweep");

    let out = run_cli(&path, addr, &["--rank-by", "return"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "vike-trader backtest must exit 0; stderr: {stderr}");

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("parameter search — 2 point(s)"), "stdout: {stdout}");
    // The header echoes the metric the SERVER applied, under the server's own name for it
    // (`--rank-by return` resolves to `RankMetric::TotalReturn`).
    assert!(
        stdout.contains("ranked server-side by total_return"),
        "names the SERVER's metric: {stdout}"
    );
    let shown = stdout.contains("size.order_units=1");
    assert!(shown, "each grid point's overrides are shown: {stdout}");
}

/// `--json` prints the search's SUMMARY (decision 0078's amendment of 2026-11-19): valid JSON carrying the metric the
/// SERVER ranked by (no client-side re-ranking exists any more) and the whole report's own keys, each row's
/// `overrides` and `report.<metric id>`, with its point count; no row carries a trade or a nested block. `--whole`
/// prints the server's ranked `ParamscanReport` verbatim, each row's whole `TradingResults`.
#[test]
fn the_search_json_is_the_server_report_verbatim() {
    let addr = spawn_server_with_a_bar();
    let path = write_temp_profile(&profile(SIZE_AXIS), "sweepjson");

    let json = |extra: &[&str]| {
        let out = run_cli(&path, addr, extra);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "vike-trader backtest run {extra:?} must exit 0: {stderr}");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        serde_json::from_str::<serde_json::Value>(stdout.trim()).expect("--json stdout is JSON")
    };
    for v in [json(&["--json"]), json(&["--json", "--whole"])] {
        assert_eq!(v["rank_by"], "sharpe", "no --rank-by ⇒ the server's default metric");
        assert_eq!(v["rows"].as_array().map(Vec::len), Some(2));
        assert!(v["rows"][0]["report"]["final_equity"].is_number(), "each row's numbers: {v}");
        assert_eq!(v["rows"][0]["overrides"][0][0], "size.order_units", "{v}");
    }
    let summary = json(&["--json"]);
    assert_eq!(summary["total"], 2, "the summary counts its points: {summary}");
    let table = summary["rows"][0]["report"].as_object().expect("a metric table");
    assert!(
        table.values().all(|v| v.is_number() || v.is_null() || v.is_string()),
        "a summarized row is its metric table, flat, no list and no block: {summary}"
    );
    let whole = json(&["--json", "--whole"]);
    assert!(whole.get("total").is_none(), "--whole is the plain verb's report: {whole}");
    assert!(whole["rows"][0]["report"]["per_symbol_pnl"].is_array(), "its whole results: {whole}");
}

/// **The fallback**: a backtesthub from before the summarized search (no `paramscan_profile_summary` in its
/// `Welcome`) is sent the plain verb, and `--json` prints its whole report verbatim, as before.
#[test]
fn an_older_backtesthub_is_sent_the_plain_search_and_printed_verbatim() {
    use vike_backtesthub_client::proto::{PROTO_VERSION, Request, Response};
    use vike_hub_protocol::frame::{read_frame, write_frame};
    use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};

    const WHOLE: &str = "{\"rows\":[],\"rank_by\":\"sharpe\",\"summary\":\"an older backtesthub\"}";
    // `WHOLE` typed, as the backtesthub answers it (protocol 10's step V7); the CLI prints its document.
    let whole = vike_analytics::paramscan::ParamscanReport {
        rows: Vec::new(),
        rank_by: vike_analytics::paramscan::RankBy::Metric(
            vike_analytics::paramscan::RankMetric::Sharpe,
        ),
        summary: Some("an older backtesthub".to_string()),
        account_currency: None,
        engine: Default::default(),
        strategy_file: String::new(),
        strategy_sha256: String::new(),
        strategy_sdk: None,
        overfit: None,
    };
    let whole =
        vike_backtesthub_client::report::ReportKindWire::Paramscan(Box::new(whole)).into_report();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("its address");
    let older = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("the CLI dials");
        let hello = read_frame::<_, HandshakeFrame>(&mut stream);
        assert!(matches!(hello, Ok(HandshakeFrame::Hello { .. })), "{hello:?}");
        let features = ["backtest", "run_paramscan_profile", "search_method"].map(String::from);
        let welcome = HandshakeReply::Welcome {
            proto_version: PROTO_VERSION,
            features: features.into(),
            nonce: None,
            catalog: None,
        };
        write_frame(&mut stream, &welcome).expect("welcome");
        let request = read_frame::<_, Request>(&mut stream).expect("the search");
        let answer = match &request {
            Request::RunParamscanProfile { .. } => Response::ParamscanReport(whole),
            other => Response::Error(format!("an older backtesthub cannot decode {other:?}")),
        };
        write_frame(&mut stream, &answer).expect("answer");
        request
    });
    let path = write_temp_profile(&profile(SIZE_AXIS), "oldhub");
    let out = run_cli(&path, addr, &["--json"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "the fallback answers: {stderr}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{WHOLE}\n"), "verbatim");
    let sent = older.join().expect("the fake hub thread");
    assert!(matches!(sent, Request::RunParamscanProfile { .. }), "the plain verb: {sent:?}");
}

/// ⚠ **THE CASE WHOSE MEANING CHANGED, and it changed for the better.**
///
/// It asserted that `vike-trader sweep` on a profile with no `[sweep]` table came back as a clean
/// server-side error naming the missing section. That refusal existed because the VERB promised a
/// grid the profile could not supply. There is no such verb now: the PROFILE selects, on both
/// routes and on both machines (`declares_a_paramscan_grid` here, `ProfileBacktest::is_paramscan` there),
/// so this input is simply one backtest — which is what `--local` had always done with it, and the
/// divergence `crates/vike-trader/src/cmd/backtest.rs`'s routing closes.
///
/// ⚠ **What it asserts is the report SHAPE, not an error string, and the first writing of this
/// case got that wrong.** It claimed the run was "a clean server-side DATA error" over the inert
/// `HistoryStoreMemory` and asserted a non-zero exit naming "no bars". It was not then: an empty slice
/// was a SUCCESSFUL backtest reporting zero trades. It is refused now (`profile.data.series.no_bars_in_window`),
/// so this case is served one bar of its series ([`spawn_server_with_a_bar`]), over which the backtest runs
/// and a four-split walk has no windows to cut.
///
/// So the two wire verbs are told apart POSITIVELY, by the document that comes back: `RunBacktest`
/// answers a `TradingResults` carrying the profile's `name`, while `RunParamscanProfile` answers a
/// `ParamscanReport` of `rows`/`rank_by` (and, on a profile with no grid, an error naming `[paramscan]`).
/// Asserting the shape is stronger than asserting a message and cannot go stale against one.
#[test]
fn a_profile_with_no_grid_runs_one_backtest_rather_than_refusing() {
    let addr = spawn_server_with_a_bar();
    let path = write_temp_profile(&profile(""), "nogrid");

    // `--whole`: the report `RunBacktest` answers (a single backtest's default answer is its summary since
    // decision 0078's amendment of 2026-11-18, whose metric `rows` would blur the shape this case reads).
    let out = run_cli(&path, addr, &["--json", "--whole"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "a no-grid profile is one backtest, not a refusal: {stderr}");
    assert!(
        !stderr.contains("[paramscan]"),
        "…and NOT a missing grid: the profile decides what runs, so a profile without one is a \
         backtest rather than a refused search: {stderr}"
    );

    let stdout = String::from_utf8_lossy(&out.stdout);
    let v: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("--json stdout must be valid JSON");
    assert_eq!(
        v["name"].as_str(),
        Some("vike_trader_profile_verb_smoke"),
        "the document is a TradingResults — the shape `RunBacktest` answers: {stdout}"
    );
    assert!(
        v.get("rows").is_none() && v.get("rank_by").is_none(),
        "…and NOT the ParamscanReport `RunParamscanProfile` would have answered, which is the routing this \
         case exists to pin: {stdout}"
    );
}

/// `--rank-by` is validated LOCALLY against the metric roster, so a typo never costs a round trip
/// (and needs no server at all). `--optimizer` is checked the same way, on the same rung.
#[test]
fn an_unknown_search_selector_is_a_local_usage_error() {
    for (flag, value) in [("--rank-by", "bogus"), ("--optimizer", "bogus")] {
        let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
            .args(["backtest", "run", "--local", "--profile", "run.toml", flag, value])
            .output()
            .expect("run vike-trader backtest");
        assert!(!out.status.success(), "an unknown {flag} must exit non-zero");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(flag), "names the flag: {stderr}");
        assert!(stderr.contains("expected"), "names what was expected: {stderr}");
    }
}

/// ⚠ **The narrowing this verb shipped with is GONE, and this test is its inverse.** It used to
/// assert that six knob spellings were refused on the USAGE rung without a socket being opened,
/// because `Request::RunParamscanProfile` carried no method selector. Stage 7 of
/// `docs/superpowers/specs/2026-09-12-backtest-cli-surface-design.md` widened the wire, so each of
/// them now REACHES the daemon — proven here by the one thing a refusal could never produce: a
/// CONNECT failure against an address nothing listens on.
///
/// ⚠ `--addr 127.0.0.1:1` is load-bearing. Without it the command dials the DEFAULT compute
/// address, and on a box where a daemon happens to be listening this test would run real searches.
#[test]
fn every_search_knob_now_reaches_the_dial() {
    let path = write_temp_profile(&profile(SIZE_AXIS), "remotemethod");
    let p = path.to_str().expect("utf-8 temp path");
    for extra in [
        vec!["--optimizer", "tpe"],
        vec!["--optimizer", "euler"],
        vec!["--optimizer", "genetic", "--seed", "7"],
        vec!["--rank-by", "multi"],
        // Any metric id of the catalog ranks a search (the owner's word of 2026-12-29), on the CLI as on the MCP.
        vec!["--rank-by", "Sortino"],
        vec!["--trials", "8"],
        vec!["--seed", "1"],
        vec!["--euler-depth", "2"],
    ] {
        let mut args = vec!["backtest", "run", "--profile", p, "--addr", "127.0.0.1:1"];
        args.extend(extra.iter().copied());
        let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
            .args(&args)
            .output()
            .expect("run vike-trader backtest");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(3), "{args:?} must reach the dial: {stderr}");
        assert!(stderr.contains("cannot connect"), "{args:?} must have dialled: {stderr}");
        assert!(
            !stderr.contains("--local only"),
            "{args:?} must NOT be refused as local-only any more: {stderr}"
        );
    }
}

/// ⚠ …and the ONE thing still refused before the dial: a method that is not in the roster at all.
/// That is a SPELLING check against `vike_model::run_request::search_methods::SEARCH_METHODS`, so it stays on the usage
/// rung and costs no round trip — the property the whole `one_of` family exists for.
#[test]
fn an_unknown_method_is_still_refused_before_the_dial() {
    let path = write_temp_profile(&profile(SIZE_AXIS), "unknownmethod");
    let p = path.to_str().expect("utf-8 temp path");
    let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args(["backtest", "run", "--profile", p, "--addr", "127.0.0.1:1", "--optimizer", "bogus"])
        .output()
        .expect("run vike-trader backtest");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(!stderr.contains("cannot connect"), "a typo must not cost a round trip: {stderr}");
}

/// ⚠ **THE ROUTING HOLE, closed.** A method named on a profile with NO grid table must not route to
/// `RunBacktest`, whose server arm ignores the method entirely — that is the same silent downgrade
/// one verb over. It routes to the search verb, where the server's own "profile has no [paramscan]
/// table" refusal answers, exactly as the local engine's pre-flight does. Proven here by the dial:
/// reaching a CONNECT failure means this side did not quietly pick the other verb.
#[test]
fn a_method_on_a_profile_with_no_grid_still_goes_to_the_search_verb() {
    let path = write_temp_profile(&profile(""), "nogrid");
    let p = path.to_str().expect("utf-8 temp path");
    let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args(["backtest", "run", "--profile", p, "--addr", "127.0.0.1:1", "--optimizer", "tpe"])
        .output()
        .expect("run vike-trader backtest");
    assert_eq!(out.status.code(), Some(3), "{}", String::from_utf8_lossy(&out.stderr));
}

/// A `[walkforward]` profile reaches the server's walk-forward runner THROUGH `backtest run` —
/// decision 3's fold. Over ONE bar a four-split walk has no windows to cut, so the run is a clean
/// server-side refusal naming the split count rather than a zero-window report, which is also the POSITIVE
/// discrimination this case needs: the same profile through the plain-backtest verb SUCCEEDS with
/// a `TradingResults` over that bar (`a_profile_with_no_grid_runs_one_backtest_rather_than_refusing` pins
/// that), so "exit non-zero, naming `walkforward.n_splits`" can only have come from the walk-forward arm.
#[test]
fn a_walkforward_profile_routes_to_the_walk_forward_verb() {
    let addr = spawn_server_with_a_bar();
    let path = write_temp_profile(&profile("\n[walkforward]\nn_splits = 4\n"), "wf");

    let out = run_cli(&path, addr, &[]);
    assert!(!out.status.success(), "a four-split walk over one bar must exit non-zero");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("walkforward.n_splits = 4 cuts the 1 bar(s)"), "the walk's: {stderr}");
}

/// ⚠ `--rank-by` configures NOTHING on the walk-forward route and is refused by name rather than
/// dropped. `BacktesthubClient::run_walkforward_profile` takes the profile TOML and nothing else —
/// there is no ranking field on that call — while a window's own ranking is `[walkforward].rank_by`
/// in the profile. A flag that parsed, set a field and then changed nothing is the shape
/// `Policy::max_total_exposure` was DELETED for: positive confirmation of something false.
///
/// ⚠ The address is an unreachable one and the refusal must beat it. That is the half a
/// code-only assertion would miss: exit 2 rather than exit 3 is what says the flag was judged
/// BEFORE the dial.
#[test]
fn a_ranking_flag_on_a_walkforward_run_is_refused_naming_the_profile_key() {
    let path = write_temp_profile(&profile("\n[walkforward]\nn_splits = 2\n"), "wfrank");
    for extra in [vec!["--rank-by", "sharpe"], vec!["--optimizer", "grid"]] {
        let mut args =
            vec!["backtest", "run", "--profile", path.to_str().expect("utf-8 temp path")];
        args.extend(["--addr", "127.0.0.1:1"]);
        args.extend(extra.iter().copied());
        let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
            .args(&args)
            .output()
            .expect("run vike-trader backtest run");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains(extra[0]), "{args:?} names the flag: {stderr}");
        assert!(stderr.contains("[walkforward]"), "{args:?} names where it belongs: {stderr}");
        assert!(!stderr.contains("cannot connect"), "{args:?} must not have dialled: {stderr}");
    }
}

/// **`--explain-data` answers the data PLAN whatever the profile runs.** Every profile arm of the backtesthub answers
/// a plan as a `Response::Report` before it reads its own table, so a walk, a combinatorial walk, a permutation test
/// and a search each print the plan: rendered, under `--json`, and under `--json --whole`. Before the CLI carried a
/// plan over the plain `RunBacktest` (`crates/vike-trader/src/cmd/backtest/execute.rs`'s `execute`), a walk failed
/// `protocol desync: expected WalkforwardReport, got Report` and a permutation test its `PermutationReport` twin.
#[test]
fn explain_data_answers_the_plan_for_every_run_kind() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    for (tag, section) in [
        ("xwf", "\n[walkforward]\nn_splits = 4\n"),
        ("xcwf", "\n[walkforward]\ngroups = 4\ntest_groups = 2\n"),
        ("xperm", "\n[permutation]\npermutations = 10\n"),
        ("xscan", SIZE_AXIS),
    ] {
        let path = write_temp_profile(&profile(section), tag);
        for extra in [vec![], vec!["--json"], vec!["--json", "--whole"]] {
            let out = run_cli(&path, addr, &[vec!["--explain-data"], extra.clone()].concat());
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{tag} {extra:?}: the plan must exit 0: {stderr}");
            let stdout = String::from_utf8_lossy(&out.stdout);
            // The rendered answer is the plan pretty-printed, so it parses too.
            let v: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
                panic!("{tag} {extra:?}: stdout is the plan's JSON: {e}: {stdout}")
            });
            assert_eq!(v["explained"], true, "{tag} {extra:?}: the plan document: {stdout}");
        }
    }
}
