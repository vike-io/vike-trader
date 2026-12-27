//! The `backtest` READING verbs, driven as the SHIPPED binary — the convention every exit-code and
//! stream assertion in this crate follows (`crate`-internal `#[cfg(test)]` modules cover grammar;
//! these cover rungs and streams).
//!
//! ⚠ The child's environment is PINNED. Without `VIKE_SETTINGS_DIR` a case picks up the developer's
//! real `policy` rows, and without the two `env_remove`s a box with a stale `VIKE_MAX_ORDER_NOTIONAL`
//! exits on `vike_config::refuse_removed_env` — the startup refusal, not the rung under test.
//! `VIKE_USER_DATA_DIR` is pinned for the same reason: `--local` reads a runs directory, and the one it must
//! read is the case's own. The other run verbs read the BACKTESTHUB's runs (the research-cloud plan's row
//! 4.5), so [`run`] stands a real one up over the case's runs folder and names it with `--addr`.

use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;

use vike_backtesthub::test_support::{spawn_hub_over, spawn_server, spawn_server_over_saving_to};
use vike_data::HistoryStoreMemory;

fn manifest_json(run_id: &str, kind: &str, started: &str) -> String {
    format!(
        r#"{{
  "run_id": "{run_id}",
  "kind": "{kind}",
  "produced_by": "backtest",
  "started_at": "{started}",
  "finished_at": "{started}",
  "git_sha": null,
  "config": {{ "path": "profiles/sma.toml", "name": "sma cross" }},
  "detail": {{ "strategy": "sma_cross", "store": "/tmp/store" }}
}}
"#
    )
}

fn report_json(sharpe: f64, trades: usize) -> String {
    format!(
        r#"{{"name":"sma cross","final_equity":10500.0,"total_return":0.05,"n_trades":{trades},"win_rate":0.55,"sharpe":{sharpe},"max_drawdown":-0.12,"profit_factor":null,"funding_paid":0.0,"per_symbol_pnl":[["BTCUSDT",500.0]]}}
"#
    )
}

/// A project with a home for its runs. Returns `(settings_dir, user_data_dir)`.
fn project(tmp: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let settings = tmp.join("settings");
    let user_data = tmp.join("user_data");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::create_dir_all(&user_data).unwrap();
    (settings, user_data)
}

/// The runs database of the home `user_data` (`vike_paths::state_path::RUNS_DB_FILE`), where the CLI reads.
fn runs_db(user_data: &Path) -> std::path::PathBuf {
    user_data.join(vike_paths::state_path::RUNS_SUBDIR).join(vike_paths::state_path::RUNS_DB_FILE)
}

fn seed_run(user_data: &Path, run_id: &str, kind: &str, started: &str, sharpe: f64, trades: usize) {
    let dir = runs_db(user_data).join(run_id);
    let report = report_json(sharpe, trades);
    plant_run(&dir, &manifest_json(run_id, kind, started), &[("report.json", &report)]);
}

/// A finished backtest run `run_id` holding `documents` (each `(document, text)`), its manifest
/// [`manifest_json`]'s.
fn seed_run_with(user_data: &Path, run_id: &str, documents: &[(&str, &str)]) {
    let dir = runs_db(user_data).join(run_id);
    plant_run(&dir, &manifest_json(run_id, "backtest", "2026-08-24T09:15:04Z"), documents);
}

/// Plant a FINISHED run at `dir` (`<runs database>/<run id>`) as `vike_runs`' writer lays one down (decision 0078's
/// amendments of 2026-12-15): each `(document, text)` in the section that document is made from
/// (`vike_runs::document_section`), with `manifest` (its text, parsed).
fn plant_run(dir: &Path, manifest: &str, documents: &[(&str, &str)]) {
    let mut results = vike_runs::RunWriter::create_in(dir).unwrap();
    for (file, text) in documents {
        let section = vike_runs::document_section(file).expect("a run document");
        results.section(section, text.as_bytes()).unwrap();
    }
    results.finish_run(&serde_json::from_str(manifest).unwrap()).unwrap();
}

/// The sub-verbs that read and write the backtesthub's saved runs.
const SERVER_VERBS: [&str; 6] = ["ls", "show", "tag", "diff", "gate", "prune"];

/// The shipped binary over `args`; a server run verb is pointed (`--addr`) at a real backtesthub whose runs database is
/// `user_data/runs/runs.db` and whose marks sit beside it, as a local project's do.
fn run(settings: &Path, user_data: &Path, args: &[&str]) -> Output {
    let mut args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    let server_verb = args.first().is_some_and(|w| w == "backtest")
        && args.get(1).is_some_and(|v| SERVER_VERBS.contains(&v.as_str()))
        && !args.iter().any(|a| a == "--addr" || a == "--local" || a == "--help");
    if server_verb {
        let addr = spawn_server_over_saving_to(
            std::sync::Arc::new(vike_data::HistoryStoreMemory::new()),
            vike_strategy_lab::stand_in,
            runs_db(user_data),
        );
        args.extend(["--addr".to_string(), addr.to_string()]);
    }
    Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args(&args)
        .env("VIKE_SETTINGS_DIR", settings)
        .env("VIKE_USER_DATA_DIR", user_data)
        .env_remove("VIKE_MAX_ORDER_NOTIONAL")
        .env_remove("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL")
        .output()
        .unwrap_or_else(|e| panic!("run vike-trader {args:?}: {e}"))
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}
fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).to_string()
}

/// **`--local` reads THIS machine's runs** (where `backtest run --local` saves them) through the same renderers, and
/// without it the run verbs ask the backtesthub: a run only this machine holds is listed and shown with `--local`,
/// and a server whose runs folder is elsewhere lists none of it.
#[test]
fn local_reads_this_machines_runs_and_without_it_the_server_is_asked() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run(&user_data, "1789213143-8821-00", "backtest", "2026-08-24T09:15:04Z", 1.25, 7);

    let out = run(&settings, &user_data, &["backtest", "ls", "--local", "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("one JSON document");
    assert_eq!(doc["count"], serde_json::json!(1), "{doc}");
    assert_eq!(doc["runs"][0]["run_id"], serde_json::json!("1789213143-8821-00"));
    assert_eq!(doc["root"], serde_json::json!(runs_db(&user_data).display().to_string()));

    let out = run(&settings, &user_data, &["backtest", "show", "@last", "--local", "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("one JSON document");
    assert_eq!(doc["report"]["n_trades"], serde_json::json!(7), "{doc}");

    // Without it: the server's runs, and this one is not among them.
    let elsewhere = tempfile::tempdir().unwrap();
    let addr = spawn_server_over_saving_to(
        std::sync::Arc::new(vike_data::HistoryStoreMemory::new()),
        vike_strategy_lab::stand_in,
        elsewhere.path().join("runs"),
    )
    .to_string();
    let out = run(&settings, &user_data, &["backtest", "ls", "--addr", &addr, "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("one JSON document");
    assert_eq!(doc["count"], serde_json::json!(0), "the server holds no run: {doc}");
    assert_eq!(doc["root"], serde_json::json!(format!("the backtest server at {addr}")));
}

/// The exit ladder this stage takes, all three rungs, in one place.
#[test]
fn the_reading_verbs_take_the_declared_exit_rungs() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run(&user_data, "1789213143-8821-00", "backtest", "2026-08-24T09:15:04Z", 1.25, 7);
    seed_run(&user_data, "1789213999-8821-00", "search", "2026-08-24T09:20:04Z", 0.9, 3);

    // AMBIGUOUS prefix → 2, naming both candidates.
    let out = run(&settings, &user_data, &["backtest", "show", "1789213", "--local"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("1789213143-8821-00"), "{}", stderr(&out));
    assert!(stderr(&out).contains("1789213999-8821-00"), "{}", stderr(&out));
    assert!(stdout(&out).is_empty(), "a failure writes nothing to stdout: {}", stdout(&out));

    // NO MATCH → 1.
    let out = run(&settings, &user_data, &["backtest", "show", "nope", "--local"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));

    // ⚠ A MARK that was never set → 1, not 2, and the rung MOVED when marks shipped. This row used
    // to assert `@baseline/momentum` was a deferred FORM on the usage rung; the tag/diff/gate stage
    // made the form real, so the command line is now well-formed and the failure is a fact about the
    // store — the same classification a mistyped run id already had. The message still names `tag`,
    // because that is the verb that sets one.
    let out = run(&settings, &user_data, &["backtest", "show", "@baseline/momentum", "--local"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).contains("tag"), "{}", stderr(&out));
    assert!(stderr(&out).contains("baseline/momentum"), "{}", stderr(&out));

    // …and the one form that IS still deferred → 2, naming the form and what has to persist first.
    let out = run(&settings, &user_data, &["backtest", "show", "1789213143-8821-00#12", "--local"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains('#'), "{}", stderr(&out));

    // `--help` → 0, on STDOUT.
    let out = run(&settings, &user_data, &["backtest", "--help"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    // ⚠ Assert the ROW the plane's help prints for each verb, and the verb's OWN usage line, not the
    // bare verb. `"ls"` is a substring of `--cols` and `"params"` of `--list-params`, so a
    // `contains("ls")` passes with the whole row deleted — the assertion would then pin nothing while
    // reading as coverage.
    for verb in ["ls", "show", "tag", "diff", "gate", "params", "strategies"] {
        let row = format!("\n  {verb} ");
        assert!(stdout(&out).contains(&row), "`backtest --help` must carry a `{verb}` row");
        let own = run(&settings, &user_data, &["backtest", verb, "--help"]);
        assert_eq!(own.status.code(), Some(0), "{}", stderr(&own));
        let line = format!("Usage: vike-trader backtest {verb}");
        assert!(stdout(&own).contains(&line), "`backtest {verb} --help` must carry `{line}`");
    }
}

/// ⚠ The RUNS ROOT honours `VIKE_USER_DATA_DIR`, which is the whole of D3: the writer does too
/// (`vike_paths::state_path::user_runs_db_from`). Before that, an override moved the indicators
/// and not the runs.
///
/// ⚠ This said the two halves therefore "cannot answer with different directories", and that held
/// only while the override was SET. Unset, the writer walks from its working directory and does not
/// read `VIKE_SETTINGS_DIR`, while this reader is the sibling of the settings directory — so the
/// `--local` engine is now TOLD the reader's directory instead.
/// `crates/vike-trader/tests/shipped_cli/backtest_cli/local.rs`'s
/// `the_local_engine_is_told_the_user_data_directory_a_local_read_reads` is that half.
#[test]
fn the_runs_root_follows_the_user_data_override() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, _ignored) = project(tmp.path());
    let elsewhere = tmp.path().join("somewhere-else");
    std::fs::create_dir_all(&elsewhere).unwrap();
    seed_run(&elsewhere, "1789213143-8821-00", "backtest", "2026-08-24T09:15:04Z", 1.25, 7);

    let out = run(&settings, &elsewhere, &["backtest", "ls", "--local", "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("somewhere-else"), "{}", stdout(&out));
}

/// An EMPTY listing is an ANSWER, on rung 0, with a note that says which tree was looked in. There
/// is no exit rung for "nothing was evaluated" — spec §14 proposes `7` and stages it elsewhere, and
/// `crates/vike-trader/src/exit.rs` has no such variant.
#[test]
fn an_empty_ls_exits_zero_with_a_note_naming_the_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    let out = run(&settings, &user_data, &["backtest", "ls"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("no runs"), "{text}");
    // ⚠ Assert WHERE, not the word "runs" — which the line above already guarantees through "no runs". The runs are
    // the backtesthub's, so the note names the server it asked, by address.
    assert!(
        text.contains("the backtest server at 127.0.0.1:"),
        "the note names the server: {text}"
    );
}

#[test]
fn ls_lists_every_run_and_a_selector_narrows_it() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run(&user_data, "1789213143-8821-00", "backtest", "2026-08-24T09:15:04Z", 1.25, 7);
    seed_run(&user_data, "1789213999-8821-00", "search", "2026-08-24T09:20:04Z", 0.9, 3);

    let out = run(&settings, &user_data, &["backtest", "ls"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("1789213143-8821-00"));
    assert!(stdout(&out).contains("1789213999-8821-00"));

    let out = run(&settings, &user_data, &["backtest", "ls", "@last:search", "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("one JSON document");
    assert_eq!(doc["count"], serde_json::json!(1));
    assert_eq!(doc["runs"][0]["kind"], serde_json::json!("search"));
}

#[test]
fn ls_cols_and_sort_and_limit_compose() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run(&user_data, "a-1-0", "backtest", "2026-08-24T09:15:04Z", 0.5, 2);
    seed_run(&user_data, "b-1-0", "backtest", "2026-08-24T09:16:04Z", 3.5, 9);
    seed_run(&user_data, "c-1-0", "backtest", "2026-08-24T09:17:04Z", 1.5, 4);

    let out = run(
        &settings,
        &user_data,
        &[
            "backtest",
            "ls",
            "--cols",
            "run_id,sharpe",
            "--sort",
            "sharpe",
            "--limit",
            "2",
            "--json",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(doc["count"], serde_json::json!(2), "--limit bounds the document too");
    assert_eq!(doc["runs"][0]["run_id"], serde_json::json!("b-1-0"), "best first");
    assert_eq!(doc["runs"][1]["run_id"], serde_json::json!("c-1-0"));
    assert!(doc["runs"][0].get("kind").is_none(), "--cols is the whole column set");
}

/// A broken run (here one saved in a FOLDER before the runs database, `user_data/runs/<id>/`, which is never read) is
/// a NAMED problem on stderr while the good rows still render on stdout — and under `--json` the document stays
/// parseable, which is the whole reason problems go to the other stream.
#[test]
fn a_broken_run_is_named_on_stderr_and_does_not_break_the_json() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run(&user_data, "a-1-0", "backtest", "2026-08-24T09:15:04Z", 0.5, 2);
    let broken = user_data.join("runs").join("b-1-0");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("manifest.json"), "not json at all").unwrap();

    let out = run(&settings, &user_data, &["backtest", "ls", "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("still one document");
    assert_eq!(doc["count"], serde_json::json!(1));
    assert!(stderr(&out).contains("b-1-0"), "the broken run is NAMED: {}", stderr(&out));
}

#[test]
fn ls_where_filters_on_a_metric_from_the_report() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run(&user_data, "a-1-0", "backtest", "2026-08-24T09:15:04Z", 0.5, 2);
    seed_run(&user_data, "b-1-0", "backtest", "2026-08-24T09:16:04Z", 3.5, 90);

    let out = run(
        &settings,
        &user_data,
        &["backtest", "ls", "--where", "sharpe>1,n_trades>=30", "--json"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(doc["count"], serde_json::json!(1));
    assert_eq!(doc["runs"][0]["run_id"], serde_json::json!("b-1-0"));
}

#[test]
fn show_renders_a_stored_run_and_its_json_is_one_document() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run(&user_data, "a-1-0", "backtest", "2026-08-24T09:15:04Z", 1.25, 7);

    let out = run(&settings, &user_data, &["backtest", "show", "@last"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("a-1-0"));
    assert!(stdout(&out).contains("sharpe"));

    let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("one JSON document");
    assert_eq!(doc["manifest"]["kind"], serde_json::json!("backtest"));
    assert_eq!(doc["report"]["n_trades"], serde_json::json!(7));
}

/// ⚠ The unbuilt renderers are USAGE refusals that say what is missing — not "unknown option".
/// `--trades` is deliberately NOT among them: the run record grew a ledger, so that flag SHIPS.
///
/// ⚠ **`--html` LEFT this list too, and for a different reason than `--trades` did.** `--trades`
/// left because the run record grew the document it renders; `--html` left because this crate
/// gained the vike-report EDGE its refusal had always blamed. Its shipping behaviour is driven
/// over this same binary by
/// [`html_over_the_shipped_binary_writes_a_document_and_refuses_a_second_one`] below, so promoting
/// it out of here did not cost a binary-level assertion — it moved one.
#[test]
fn the_unbuilt_show_renderers_are_named_refusals_and_trades_is_not_one() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run(&user_data, "a-1-0", "backtest", "2026-08-24T09:15:04Z", 1.25, 7);

    for (flag, needle) in [("--drawdowns", "renderer"), ("--breakdown", "PER-BAR")] {
        let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", flag]);
        assert_eq!(out.status.code(), Some(2), "{flag}: {}", stderr(&out));
        assert!(stderr(&out).contains(needle), "{flag}: {}", stderr(&out));
        assert!(!stderr(&out).contains("unknown option"), "{flag}: {}", stderr(&out));
    }

    // ...and `--trades` is accepted and rendered, over a run whose producer wrote no ledger.
    let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", "--trades"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("no trades.json"), "{}", stdout(&out));
}

/// **`show --metrics-list` prints the metric CATALOG over the SHIPPED BINARY, with no run named and
/// nothing on disk to read** — the whole chain, which no unit test reaches: the dispatcher,
/// `claim_subcommand`, `parse_read`'s selector exemption, `execute_read` and `run_show`'s
/// short-circuit.
///
/// ⚠ `VIKE_USER_DATA_DIR` names a directory that DOES NOT EXIST, and the honest statement of what
/// that buys is narrower than it looks: `vike_paths::state_path::user_runs_db_from` answers with
/// where the runs directory BELONGS whether or not it is there (its own doc says so), so
/// `Context::runs_root` here is `Some(<missing>/runs)` and NOT `None`. What this case therefore proves
/// is that the listing returns above the SELECTOR resolution — there is no selector to resolve —
/// and over a scan that finds nothing. The `runs_root == None` half is the unit test's:
/// `crates/vike-trader/src/cmd/backtest/read/show_tests.rs`'s
/// `the_metric_listing_prints_the_catalog_with_no_project_and_no_run` builds that `Context` directly,
/// because an environment variable cannot produce it.
///
/// ⚠ The mutations this fails on, in PRODUCTION, and which one each test owns. Deleting the
/// `ReadSub::Show if a.metrics_list` arm from `crates/vike-trader/src/cmd/backtest/read.rs`'s `parse_read`
/// → rung 2 demanding a run selector, caught HERE. Moving the `a.metrics_list` block in `run_show`
/// below its `resolve_one` call → non-zero rung and empty stdout, also caught here. Moving it below
/// the `ctx.runs_root` requirement → caught by the unit test named above and NOT by this one, which
/// is exactly why both exist.
#[test]
fn the_metric_listing_prints_the_catalog_over_the_shipped_binary_with_no_project() {
    let tmp = tempfile::tempdir().unwrap();
    let settings = tmp.path().join("settings");
    std::fs::create_dir_all(&settings).unwrap();
    // NOT created: the listing must answer without one.
    let absent_user_data = tmp.path().join("nothing-here");

    let out = run(&settings, &absent_user_data, &["backtest", "show", "--metrics-list"]);
    assert!(out.status.success(), "exit {:?}; stderr: {}", out.status.code(), stderr(&out));
    let text = stdout(&out);
    // Every id the catalog holds, asserted against the catalog rather than a literal — so a door
    // that printed some other renderer cannot satisfy this.
    for m in vike_analytics::metric_catalog::METRICS {
        let id = m.id.word();
        assert!(text.contains(id), "{id} is missing from the printed catalog:\n{text}");
    }
    assert!(text.contains("core"), "the storage column is rendered: {text}");
    assert!(!text.contains("run     "), "no run header — this is not a `show` rendering: {text}");

    // …and the two refusals, over the same binary. `--metrics` beside it is rung 2 naming both;
    // `--json` beside it is rung 2 naming the asset that does carry the ids.
    let out =
        run(&settings, &absent_user_data, &["backtest", "show", "--metrics-list", "--metrics"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("--metrics-list"), "{}", stderr(&out));
    assert!(stderr(&out).contains("two different documents"), "{}", stderr(&out));

    let out = run(&settings, &absent_user_data, &["backtest", "show", "--metrics-list", "--json"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("cli.json"), "{}", stderr(&out));

    // …and on a SIBLING reading verb it is refused by its own named rule rather than by the
    // `show_only` roster, whose sentence ("selects a SECTION of one stored run") is false of a
    // listing.
    let out = run(&settings, &absent_user_data, &["backtest", "ls", "--metrics-list"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("METRIC CATALOG"), "{}", stderr(&out));
    assert!(!stderr(&out).contains("unknown option"), "{}", stderr(&out));
}

/// ⚠ **`--export` is refused per VALUE, not per flag.** Refusing the whole flag because ONE of its
/// three values is unstorable was inconsistent with its two neighbours, both refused narrowly —
/// and it withheld two documents the run record fully holds.
#[test]
fn export_serves_the_two_stored_values_and_refuses_fills_by_name() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run_with(
        &user_data,
        "a-1-0",
        &[
            ("report.json", &report_json(1.25, 7)),
            (
                "trades.json",
                r#"{"schema":1,"trades":[{"entry_price":100.0,"exit_price":110.0,"size":2.0,"pnl":20.0,"symbol":"BTCUSDT","is_long":true}],"source_len":9}"#,
            ),
            (
                "series.json",
                r#"{"schema":1,"equity":[100.0,101.0],"equity_timestamp":[1,2],"per_symbol_equity":[],"stride":1,"source_len":2}"#,
            ),
        ],
    );

    let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", "--export", "trades"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("one JSON document");
    assert_eq!(doc["source_len"], serde_json::json!(9), "the TRUE closed count rides along");
    assert_eq!(doc["trades"][0]["symbol"], serde_json::json!("BTCUSDT"));

    let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", "--export", "equity"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("one JSON document");
    assert_eq!(doc["equity"], serde_json::json!([100.0, 101.0]));
    // ⚠ `stride` is not decoration: above 1 the curve is a SAMPLE, and an export that dropped it
    // would hand somebody a curve with no way to know that.
    assert_eq!(doc["stride"], serde_json::json!(1));

    // `fills` is the ONE value the record cannot serve, refused BY NAME with the reason.
    let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", "--export", "fills"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("not stored at ANY size"), "{}", stderr(&out));
    assert!(!stderr(&out).contains("unknown option"), "{}", stderr(&out));

    // ...and a multi-value list, which one `--out` cannot honestly write.
    let out =
        run(&settings, &user_data, &["backtest", "show", "a-1-0", "--export", "trades,equity"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("one value at a time"), "{}", stderr(&out));

    // ...and it composes with `--out`, which is the whole point of a raw document.
    let dest = tmp.path().join("trades-export.json");
    let out = run(
        &settings,
        &user_data,
        &["backtest", "show", "a-1-0", "--export", "trades", "--out", dest.to_str().unwrap()],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&dest).unwrap()).unwrap();
    assert_eq!(written["source_len"], serde_json::json!(9));
}

/// ⚠ `--trades --json` carries the ledger. Before this it accepted the flag and emitted a document
/// with no `trades` key at all, so `jq '.trades'` answered `null` on exit 0 — indistinguishable
/// from a run whose producer wrote none.
#[test]
fn trades_under_json_carries_the_ledger_over_the_shipped_binary() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run_with(
        &user_data,
        "a-1-0",
        &[
            ("report.json", &report_json(1.25, 7)),
            (
                "trades.json",
                r#"{"schema":1,"trades":[{"entry_price":100.0,"exit_price":110.0,"size":2.0,"pnl":20.0,"symbol":"BTCUSDT","is_long":true}],"source_len":9}"#,
            ),
        ],
    );

    let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", "--trades", "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("one JSON document");
    assert_eq!(doc["trades"]["closed"], serde_json::json!(9));
    assert_eq!(doc["trades"]["trades"][0]["symbol"], serde_json::json!("BTCUSDT"));

    // ...and without the flag the key is absent, not null: nobody asked, so nothing was opened.
    let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert!(doc.get("trades").is_none(), "absent flag means absent key: {doc}");
}

/// ⚠ `ls --sort` over an EMPTY store is rung `0`, not a typo accusation. `all(Missing)` is
/// vacuously true over an empty slice, so the typo check fired on every fresh project.
#[test]
fn ls_sort_over_an_empty_store_is_an_answer_not_a_usage_error() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());

    let out = run(&settings, &user_data, &["backtest", "ls", "--sort", "sharpe"]);
    assert_eq!(out.status.code(), Some(0), "an empty store is an ANSWER: {}", stderr(&out));
    assert!(stdout(&out).contains("no runs"), "{}", stdout(&out));

    // ...and the same one step along: a `--where` that legitimately matched nothing, over a store
    // that DOES carry the key.
    seed_run(&user_data, "a-1-0", "backtest", "2026-08-24T09:15:04Z", 0.5, 2);
    let out = run(
        &settings,
        &user_data,
        &["backtest", "ls", "--where", "sharpe>99", "--sort", "sharpe", "--json"],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(doc["count"], serde_json::json!(0));

    // ...while a genuine typo over a NON-empty store is still refused, which is the half a check
    // against the survivors could never do.
    let out = run(&settings, &user_data, &["backtest", "ls", "--sort", "sharp"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("no run carries that field"), "{}", stderr(&out));
}

/// `--out` writes the document and stdout stays empty — the property a pipeline needs.
#[test]
fn out_writes_the_document_and_prints_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run(&user_data, "a-1-0", "backtest", "2026-08-24T09:15:04Z", 1.25, 7);
    let dest = tmp.path().join("run.json");

    let out = run(
        &settings,
        &user_data,
        &["backtest", "show", "a-1-0", "--json", "--out", dest.to_str().unwrap()],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&dest).unwrap()).unwrap();
    assert_eq!(written["run_id"], serde_json::json!("a-1-0"));
}

/// `params --strategy <file>` lists the keys a strategy FILE of the BACKTESTHUB's `strategies/`
/// folder declares in its header (`ReadStrategyFile`), and a file the daemon does not hold is
/// refused in the daemon's words, naming it.
#[test]
fn params_lists_a_strategy_files_declared_keys_and_says_when_it_cannot() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    // The DAEMON's folder, apart from the project this CLI runs in.
    let folder = tmp.path().join("daemon_strategies");
    let file = folder.join("trend").join("demo.rs");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let header = "//! ```toml\n//! [strategy]\n//! [params.qty]\n//! type = \"number\"\n//! ```\n";
    std::fs::write(&file, header).unwrap();
    let addr: &str = &spawn_hub_over(Arc::new(HistoryStoreMemory::new()), folder).to_string();

    let out = run(
        &settings,
        &user_data,
        &["backtest", "params", "--strategy", "trend/demo.rs", "--addr", addr],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("qty : number"), "{}", stdout(&out));

    let out = run(
        &settings,
        &user_data,
        &["backtest", "params", "--strategy", "trend/gone.rs", "--addr", addr],
    );
    assert_eq!(out.status.code(), Some(1), "{}", stdout(&out));
    assert!(stderr(&out).contains("trend/gone.rs"), "it names the file: {}", stderr(&out));
}

/// `params --script` reads the file HERE and the backtesthub compiles it (`CheckRhai`): the knobs
/// are the server's answer.
#[test]
fn params_lists_a_scripts_knobs_from_the_backtesthub() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    let script = tmp.path().join("s.rhai");
    std::fs::write(&script, "let t = param(\"threshold\", 60.0);\nfn on_bar(b) { }\n").unwrap();
    let addr: &str = &spawn_server(vike_strategy_lab::stand_in).to_string();

    let script = script.to_str().unwrap();
    let out = run(
        &settings,
        &user_data,
        &["backtest", "params", "--script", script, "--json", "--addr", addr],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(doc["source"], serde_json::json!("script"));
    assert_eq!(doc["params"][0]["name"], serde_json::json!("threshold"));
}

/// ⚠ **The authoring verbs answer from the BACKTESTHUB** (`StrategyCatalog`, `CheckRhai`), as MCP's
/// strategy tools do: the starters, the callable indicator spellings and the compile verdict are the
/// server's, and a script the server refuses at load (`buy()` was removed) is the Failed rung.
#[test]
fn the_authoring_verbs_answer_from_the_backtesthub() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    // The starters are the daemon's library files marked `starter = true`: this checkout's `strategies/`.
    let library = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    let addr =
        vike_backtesthub::test_support::spawn_server_reading(vike_strategy_lab::stand_in, library);
    let addr: &str = &addr.to_string();

    let out = run(&settings, &user_data, &["backtest", "templates", "--json", "--addr", addr]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let first: &str = doc["templates"][0]["id"].as_str().expect("the server serves a starter");

    let out = run(&settings, &user_data, &["backtest", "templates", first, "--addr", addr]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("fn "), "the starter's source: {}", stdout(&out));
    let saved = tmp.path().join("starter.rhai");
    let saved_arg = saved.to_str().unwrap();
    let out = run(
        &settings,
        &user_data,
        &["backtest", "templates", first, "--write-strategy", saved_arg, "--addr", addr],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(saved.is_file(), "the starter was written");

    let out = run(&settings, &user_data, &["backtest", "script-api", "--json", "--addr", addr]);
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let callable = doc["indicators"]["callable"].as_array().expect("the server's spellings");
    assert!(callable.iter().any(|s| s == "sma"), "{callable:?}");

    // The starter just written compiles; a removed order function does not.
    let out = run(
        &settings,
        &user_data,
        &["backtest", "script-check", "--script", saved_arg, "--addr", addr],
    );
    assert_eq!(out.status.code(), Some(0), "{}{}", stdout(&out), stderr(&out));
    let bad = tmp.path().join("bad.rhai");
    std::fs::write(&bad, "fn on_bar() { buy(1.0); }\n").unwrap();
    let bad = bad.to_str().unwrap();
    let out = run(
        &settings,
        &user_data,
        &["backtest", "script-check", "--script", bad, "--json", "--addr", addr],
    );
    assert_eq!(out.status.code(), Some(1), "{}{}", stdout(&out), stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(doc["ok"], serde_json::json!(false));
    assert!(doc["error"].as_str().is_some_and(|e| e.contains("buy")), "{doc}");
}

/// With no backtesthub every checking verb is the CONNECT rung, and the message names how to start
/// one (a local one is the offline path); nothing is compiled on this box.
#[test]
fn the_checks_with_no_backtesthub_are_the_connect_rung() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    let script = tmp.path().join("s.rhai");
    std::fs::write(&script, "let t = param(\"t\", 1.0);\n").unwrap();
    let script = script.to_str().unwrap();
    // Port 1 is privileged and never listening; no bind race with a sibling test.
    for argv in [
        vec!["backtest", "templates"],
        vec!["backtest", "script-api"],
        vec!["backtest", "script-check", "--script", script],
        vec!["backtest", "params", "--script", script],
        vec!["backtest", "params", "--strategy", "trend/demo.rs"],
    ] {
        let mut argv = argv;
        argv.extend(["--addr", "127.0.0.1:1"]);
        let out = run(&settings, &user_data, &argv);
        assert_eq!(out.status.code(), Some(3), "{argv:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("vike-backend backtesthub"), "{argv:?}: {}", stderr(&out));
    }
}

// ⚠ **`the_old_list_params_flag_still_answers_and_names_params` WAS HERE, and it was DELETED
// rather than repaired.** It asserted that `backtest --list-params --script s.rhai` still
// SUCCEEDED and printed the knobs, with a deprecation note on stderr — true when this stage was
// written, and the opposite of what stage 3 shipped days later: decision 11 makes a sub-verb
// mandatory, so that command line is now an exit-2 that names `backtest params`. The two tests
// asserted opposite outcomes for the same argv and git merged both without a conflict, because
// they live in different files.
//
// Its ground is covered, and more of it: `crates/vike-trader/tests/shipped_cli/backtest_cli/remote.rs`'s
// `the_retired_list_params_flag_names_the_subcommand_that_replaced_it` drives BOTH spellings that
// used to work — the bare `backtest --list-params` (the router's arm) and
// `backtest run --list-params` (the run parser's) — and holds each to the exit rung, the flag's own
// name, the replacement's name, and the absence of "unknown argument".
//
// The half worth keeping is the WORRY, not the assertion: the old spelling was in every scaffolded
// README and in a published skill. Both were swept with the same change —
// `crates/vike-trader/src/cmd/init/content.rs` writes `backtest run` and `backtest params`, and
// `scripts/skills/run-a-backtest-locally.md` says the sub-verb is the spelling.

/// ⚠ The roster comes over the WIRE — that is the whole point of §8.3: an operator with `vike-trader`
/// and a remote daemon enumerates what `--strategy` may name, the files of the DAEMON's
/// `strategies/` folder, which this machine cannot see.
#[test]
fn strategies_asks_the_daemon_rather_than_a_local_const() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());

    let out = run(
        &settings,
        &user_data,
        &["backtest", "strategies", "--addr", &addr.to_string(), "--json"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(doc["addr"], serde_json::json!(addr.to_string()));
    // The test daemon's folder is its working directory's `strategies/`; every entry is a file path.
    let files = doc["strategies"].as_array().expect("an array");
    assert!(
        files
            .iter()
            .all(|f| f.as_str().is_some_and(|f| f.ends_with(".rs") || f.ends_with(".rhai"))),
        "{files:?}"
    );
}

/// The starters come over the WIRE too: the DAEMON's library files marked `starter = true` (its
/// `StrategyCatalog`, here over this checkout's `strategies/`), each named by its path there.
#[test]
fn templates_asks_the_daemon_for_its_library_starters() {
    let library = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    let addr = vike_backtesthub::test_support::spawn_server_reading(
        vike_strategy_lab::stand_in,
        library.clone(),
    );
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());

    let out = run(
        &settings,
        &user_data,
        &["backtest", "templates", "--addr", &addr.to_string(), "--json"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let served: Vec<&str> = doc["templates"]
        .as_array()
        .expect("an array")
        .iter()
        .map(|t| t["name"].as_str().expect("a name"))
        .collect();
    let library_starters: Vec<String> =
        vike_strategy::file::scan::starters(&library).into_iter().map(|(name, _)| name).collect();
    assert!(!library_starters.is_empty(), "{} holds no starter", library.display());
    assert_eq!(served, library_starters);

    let one = run(
        &settings,
        &user_data,
        &["backtest", "templates", served[0], "--addr", &addr.to_string()],
    );
    assert!(one.status.success(), "{}", stderr(&one));
    assert_eq!(
        stdout(&one),
        vike_strategy::file::scan::starters(&library)[0].1,
        "the file's text, verbatim"
    );
}

/// A daemon that is not there is the CONNECT rung, and the message names how to start one.
#[test]
fn strategies_with_no_daemon_is_the_connect_rung() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    // Port 1 is privileged and never listening; no bind race with a sibling test.
    let out = run(&settings, &user_data, &["backtest", "strategies", "--addr", "127.0.0.1:1"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    assert!(stderr(&out).contains("vike-backend backtesthub"), "{}", stderr(&out));
}

/// A flag that belongs to a SIBLING sub-verb is refused by name with the reason, never dropped.
#[test]
fn a_flag_from_a_sibling_subverb_is_refused_by_name() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run(&user_data, "a-1-0", "backtest", "2026-08-24T09:15:04Z", 1.25, 7);

    let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", "--json"]);
    // `--json` is shared, so it is NOT refused — this asserts the sibling-only one is.
    assert!(out.status.success(), "{}", stderr(&out));

    let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", "--sort", "sharpe"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("--sort"), "{}", stderr(&out));
    assert!(stderr(&out).contains("listing"), "{}", stderr(&out));
}

/// **`show --html` over the SHIPPED BINARY: it writes a document, and a second document is
/// refused.** The whole chain no unit test reaches — the dispatcher, `claim_subcommand`,
/// `parse_read`, the two document guards, `run_show`'s selection, `html_document`, and the
/// vike-report edge that makes the renderer reachable at all.
///
/// ⚠ This is the assertion that moved out of
/// [`the_unbuilt_show_renderers_are_named_refusals_and_trades_is_not_one`] when `--html` was
/// promoted. It is the SAME binary and the SAME seeded run; only the expected outcome inverted,
/// which is what a promotion means.
///
/// ⚠ The mutation this fails on, in PRODUCTION: remove the `vike-report` line from
/// `crates/vike-trader/Cargo.toml`. The build breaks rather than the test, which is the point — the
/// edge is load-bearing and nothing else in this crate needs it.
#[test]
fn html_over_the_shipped_binary_writes_a_document_and_refuses_a_second_one() {
    let tmp = tempfile::tempdir().unwrap();
    let (settings, user_data) = project(tmp.path());
    seed_run(&user_data, "a-1-0", "backtest", "2026-08-24T09:15:04Z", 1.25, 7);

    // To stdout: an HTML document carrying the catalog's own metric ids.
    let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", "--html"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let html = stdout(&out);
    assert!(html.contains("<html"), "an HTML document: {}", &html[..80.min(html.len())]);
    assert!(html.contains("max_drawdown"), "…carrying the catalog's ids: {html:.200}");

    // ...and to a file through the `--out` this verb already had, which is why the flag takes no
    // path of its own.
    let sheet = tmp.path().join("sheet.html");
    let out = run(
        &settings,
        &user_data,
        &["backtest", "show", "a-1-0", "--html", "--out", sheet.to_str().unwrap()],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let written = std::fs::read_to_string(&sheet).expect("--out wrote the document");
    assert!(written.contains("<html"), "the file is the document");

    // A second document is refused by NAME, with the reason neither wins.
    let out = run(&settings, &user_data, &["backtest", "show", "a-1-0", "--html", "--json"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("--html") && stderr(&out).contains("--json"), "{}", stderr(&out));
    assert!(stdout(&out).is_empty(), "a refusal leaves stdout empty: {}", stdout(&out));

    // ...and so is the flag on a sub-verb that renders no run, by its own named rule.
    let out = run(&settings, &user_data, &["backtest", "ls", "--html"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("does not apply"), "{}", stderr(&out));
}
