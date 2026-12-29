//! The loader doors: the parsed text handed back, and `validate_all` accumulating diagnostics.

use super::*;
use std::assert_matches;

/// The text a profile was parsed FROM comes back with it, so the run record can store the bytes
/// that actually drove the run rather than re-reading a file that may have changed since.
#[test]
fn loading_a_profile_hands_back_the_exact_text_it_parsed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sma.toml");
    std::fs::write(&path, BAR_TOML).unwrap();

    let (profile, text) = ProfileBacktest::from_path_with_text(&path).unwrap();

    assert_eq!(text, BAR_TOML, "byte for byte, comments and blank lines included");
    assert_eq!(profile.data.interval, "1h");
    assert!(profile.base_dir.is_some(), "and it still records the sidecar base directory");
}

/// The old door keeps working and keeps meaning the same thing — it has callers this plan does
/// not touch, and it must not grow a second parse.
#[test]
fn the_path_loader_still_answers_and_delegates_to_the_same_parse() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sma.toml");
    std::fs::write(&path, BAR_TOML).unwrap();

    let only =
        ProfileBacktest::from_path(&path).unwrap().with_stand_in(vike_strategy_lab::stand_in);
    let (both, _) = ProfileBacktest::from_path_with_text(&path).unwrap();

    assert_eq!(only.data.interval, both.data.interval);
    assert_eq!(only.base_dir, both.base_dir);
}

/// A profile with mistakes in four section keys and one in `[data]`, kept deliberately
/// PARSEABLE so every one of them is semantic: this is what the accumulating door exists for,
/// and the exact KEY SEQUENCE is asserted rather than a count, because the sequence is the
/// contract `ProfileBacktest::validate` reads element zero of.
const FIVE_MISTAKES_TOML: &str = r#"
name = "five-mistakes"

[data]
venue = "binance"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "1h"
from = "2026-01-02T00"
to = "2026-01-01T00"

[account]
initial_capital = 0.0
multiplier = 0.0

[run]
feed_latency = true

[risk]
maint_margin = -1.0

[strategy]
file = "trend/sma_cross.rs"
"#;

/// ⚠ **Five mistakes, ONE pass** — the whole point of the second door. Before it existed an
/// operator learned about `account.initial_capital`, fixed it, learned about `run.feed_latency`, fixed
/// that, and paid five edit-and-rerun cycles for one file; on the remote route each of those
/// was also a dial to a backtesthub.
#[test]
fn validate_all_reports_every_mistake_in_one_pass() {
    let p: ProfileBacktest =
        toml::from_str(FIVE_MISTAKES_TOML).expect("it PARSES — every mistake here is semantic");
    let all = p.validate_all();
    let keys: Vec<&str> = all.iter().map(|d| d.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "account.initial_capital",
            "run.feed_latency",
            "risk.maint_margin",
            "account.multiplier",
            "data.from",
        ],
        "every rule that refused, in the order the rules run: {all:?}"
    );
    assert!(
        all.iter().all(|d| d.severity == vike_utility::errors::DiagnosticSeverity::Error),
        "a load-time refusal is all this validator has to say, so every row is an Error: \
             {all:?}"
    );
    assert!(
        all[3].message.contains("scales every position's notional"),
        "and each row carries the validator's OWN sentence, not a summary of it: {:?}",
        all[3].message
    );
}

/// ⚠ **The first diagnostic is the error the first-error door returns.** The two doors are one
/// walk, so they cannot disagree about which mistake governs — and if a future edit reorders a
/// rule, this is what goes red rather than the published surface (which sorts its refusal rows
/// by message text and would notice nothing).
#[test]
fn the_first_diagnostic_is_what_validate_itself_returns() {
    let p: ProfileBacktest = toml::from_str(FIVE_MISTAKES_TOML).expect("it parses");
    let err = p.validate().expect_err("five mistakes is not zero mistakes");
    let all = p.validate_all();
    assert_eq!(all[0].key, "account.initial_capital");
    assert_eq!(all[0].message, err.message(), "same walk, same governing refusal");
}

/// ⚠ **The accumulator carries the real [`HarnessError`], which is why the VARIANT survives.**
/// An unparseable stamp is a [`HarnessError::Parse`] — `rejects_unparsable_timestamp` asserts
/// exactly that — and rebuilding an error from a `Diagnostic`'s text would have quietly turned
/// it into a `Validation`, changing what every existing caller sees for a profile nobody
/// edited.
#[test]
fn the_accumulating_door_does_not_change_the_error_variant() {
    let toml = BAR_TOML.replace("from = \"2026-01-01T00\"", "from = \"not-a-timestamp\"");
    let p: ProfileBacktest = toml::from_str(&toml).expect("it parses; the stamp is semantic");
    let err = p.validate().expect_err("an unparseable stamp is refused");
    assert_matches!(err, HarnessError::Parse(_), "got {err:?}");
    let all = p.validate_all();
    assert_eq!(all.len(), 1, "one mistake, one diagnostic: {all:?}");
    assert_eq!(all[0].key, "data", "anchored on the table, since the range spans two keys");
    assert_eq!(all[0].message, err.message());
}

/// A profile that loads collects nothing — the emptiness is the success signal, so a caller
/// can drive the accumulating door alone and never ask the other one.
#[test]
fn a_profile_that_loads_collects_no_diagnostics() {
    let p = ProfileBacktest::from_toml_str(BAR_TOML)
        .expect("the fixture loads")
        .with_stand_in(vike_strategy_lab::stand_in);
    assert!(p.validate_all().is_empty(), "{:?}", p.validate_all());
}

/// ⚠ A refused `[data]` slice SKIPS the `account.multipliers` key check rather than answering
/// it from wreckage: that rule names the loaded symbols back, and a "the data slice is: "
/// listing built from a malformed slice would be a second, wrong refusal chasing the first.
/// One diagnostic, not two.
#[test]
fn a_refused_slice_does_not_produce_a_second_refusal_about_the_symbols_it_never_resolved() {
    let toml = BAR_TOML
        .replace("\"BTCUSDT\", \"ETHUSDT\"", "\"BTCUSDT\", \"BTCUSDT\"")
        .replace("# engine", "# engine\nmultipliers = { NOPE = 50.0 }");
    let p: ProfileBacktest = toml::from_str(&toml).expect("it parses; the duplicate is semantic");
    let all = p.validate_all();
    assert_eq!(all.len(), 1, "the duplicate symbol alone: {all:?}");
    assert_eq!(all[0].key, "data");
    assert!(all[0].message.contains("duplicate symbol"), "{:?}", all[0].message);
}

/// A strategy file's header the way a shipped file opens, declaring the two keys `BAR_TOML` hands it.
const HEADER: &str = "//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! [params.fast]\n\
                      //! type = \"integer\"\n//! [params.slow]\n//! type = \"integer\"\n\
                      //! range = [1, 50]\n//! ```\n";

/// `BAR_TOML` with its `[strategy] file = …` line replaced by `line`.
fn selecting(line: &str) -> String {
    BAR_TOML.replace("file = \"trend/sma_cross.rs\"", line)
}

/// The retired `name` key is refused BEFORE the typed read, with the line to write instead: the
/// file the scan finds where the door knows the folder, the `<name>.rs` to look for where it does
/// not. `name = "rhai"` (an inline script) and the daemon's `rhai =` are refused the same way.
#[test]
fn a_retired_selection_key_is_refused_with_the_line_to_write() {
    let refused = |toml: &str| match ProfileBacktest::from_toml_str(toml) {
        Err(HarnessError::Validation(m)) => m.to_string(),
        other => panic!("expected a validation refusal, got {other:?}"),
    };
    let named = selecting("name = \"sma_cross\"");
    assert_eq!(
        refused(&named),
        "[strategy] name = \"sma_cross\" is no longer read: a profile names its strategy's file. \
         Write [strategy] file = \"<folder>/sma_cross.rs\""
    );
    assert!(refused(&selecting("name = \"rhai\"")).contains(".rhai file"));
    assert!(refused(&selecting("rhai = \"x.rhai\"")).starts_with("[strategy] rhai = \"x.rhai\""));

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("trend")).unwrap();
    std::fs::write(dir.path().join("trend/sma_cross.rs"), HEADER).unwrap();
    match ProfileBacktest::from_toml_str_in(
        &named,
        &vike_strategy::file::scan::StrategyRoots::mine_only(dir.path().to_path_buf()),
    ) {
        Err(HarnessError::Validation(m)) => {
            let m = m.to_string();
            assert!(m.ends_with("Write [strategy] file = \"trend/sma_cross.rs\""), "{m}");
        }
        other => panic!("expected a validation refusal, got {other:?}"),
    }
}

/// `strategy.file` is a path under the `strategies/` folder, `.rs` or `.rhai`: anything else is
/// refused at load, naming the key.
#[test]
fn a_strategy_file_outside_the_folder_or_of_another_kind_is_refused_at_load() {
    for path in ["/etc/passwd.rs", "../x.rs", "trend/../../x.rs", "x.py", "x", ""] {
        refused_at_load(
            &selecting(&format!("file = {path:?}")),
            HarnessError::Validation,
            &["strategy.file"],
        );
    }
    for (path, language) in
        [("trend/a.rs", StrategyFileLanguage::Rust), ("a.rhai", StrategyFileLanguage::Rhai)]
    {
        assert_eq!(
            ProfileStrategy::new(path, Params::new()).language().unwrap(),
            language,
            "{path}"
        );
    }
}

/// `[strategy] sdk = N` loads beside a `.rs` file (the backtest's SDK override, decision 0296), is absent
/// by default, and is refused beside a `.rhai` file, naming the key.
#[test]
fn the_sdk_override_loads_beside_a_rust_file_and_is_refused_beside_a_rhai_file() {
    let pinned =
        ProfileBacktest::from_toml_str(&selecting("file = \"trend/sma_cross.rs\"\nsdk = 3"))
            .expect("loads");
    assert_eq!(pinned.strategy.as_ref().unwrap().sdk, Some(3));
    assert_eq!(
        ProfileBacktest::from_toml_str(BAR_TOML).expect("loads").strategy.as_ref().unwrap().sdk,
        None
    );
    refused_at_load(
        &selecting("file = \"a.rhai\"\nsdk = 3"),
        HarnessError::Validation,
        &["strategy.sdk = 3", ".rhai"],
    );
}

/// The door that holds a project reads the file: its text, its sha256 (lowercase hex, the FIPS
/// 180-2 vector pins the spelling) and its header's backtest word. A file that is missing or whose
/// header does not parse is refused naming it.
#[test]
fn a_door_reads_the_strategy_file_and_records_its_sha256() {
    assert_eq!(
        StrategySource::of("abc".to_string()).sha256,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let dir = tempfile::tempdir().unwrap();
    let text = format!("{HEADER}fn on_bar() {{}}\n");
    std::fs::write(dir.path().join("demo.rhai"), &text).unwrap();
    let read = |file: &str| {
        let mut p = ProfileBacktest::from_toml_str_in(
            &selecting(&format!("file = {file:?}")),
            &vike_strategy::file::scan::StrategyRoots::mine_only(dir.path().to_path_buf()),
        )?;
        p.strategy
            .as_mut()
            .unwrap()
            .read_file(&vike_strategy::file::scan::StrategyRoots::mine_only(
                dir.path().to_path_buf(),
            ))
            .map(|()| p)
    };
    let p = read("demo.rhai").expect("the file is read");
    let source = p.strategy.as_ref().unwrap().source.as_ref().expect("read");
    assert_eq!(*source.text, *text);
    assert_eq!(source.sha256, StrategySource::of(text.clone()).sha256);
    assert_eq!(p.strategy.as_ref().unwrap().sha256(), source.sha256);
    assert!(!source.quotes_maker);

    let missing = read("gone.rhai");
    assert_matches!(missing, Err(HarnessError::Validation(m)) if m.to_string().contains("cannot read"));
    std::fs::write(dir.path().join("bare.rhai"), "fn on_bar() {}\n").unwrap();
    let bare = read("bare.rhai");
    assert_matches!(bare, Err(HarnessError::Validation(m)) if m.to_string().starts_with("strategy.file \"bare.rhai\": "));
}

/// The header's load-time refusals over the params: an undeclared key, a value of the wrong type
/// and one outside its range are each refused naming the key, never run on a default.
#[test]
fn a_strategy_file_refuses_params_its_header_does_not_take() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("demo.rhai"), format!("{HEADER}fn on_bar() {{}}\n")).unwrap();
    let read = |params: &str| {
        let toml = selecting("file = \"demo.rhai\"").replace("fast = 10\nslow = 20", params);
        let mut p = ProfileBacktest::from_toml_str(&toml).expect("loads");
        p.strategy
            .as_mut()
            .unwrap()
            .read_file(&vike_strategy::file::scan::StrategyRoots::mine_only(
                dir.path().to_path_buf(),
            ))
            .map(|()| p)
    };
    read("fast = 10\nslow = 20").expect("declared keys of the right type, in range");
    for (params, needle) in [
        ("fast = 10\nqty = 2.0", "qty not declared"),
        // `size` is the trade size: a file that declares none is told where to declare it
        ("fast = 10\nsize = { order_units = 2 }", "declares no size setting: add `[params.size]`"),
        ("fast = \"ten\"", "`fast` wants an integer"),
        ("slow = 900", "`slow` wants a value in [1, 50]"),
    ] {
        match read(params) {
            Err(HarnessError::Validation(m)) => {
                assert!(m.to_string().contains(needle), "{params}: {m}")
            }
            other => panic!("{params}: expected a refusal, got {other:?}"),
        }
    }
}

/// **A `[paramscan]` axis is judged by the file's header as a `[strategy.params]` key is**: one the header does not
/// declare varies nothing (every row one run, its ranking noise), so the search is refused naming it and what the
/// file reads, before any point runs, by the grid's reader and the numeric methods' alike, for a `.rhai` and a `.rs`
/// file. A declared axis still sweeps, and a cost param's entry (`commission.percent`) is every file's. A table no
/// door read (a stand-in) has no header to judge by: `crate::search::paramscan::paramscan_tests`' grids run over one.
#[test]
fn a_paramscan_axis_its_header_does_not_declare_is_refused_before_any_run() {
    use crate::search::paramscan::{
        ParamscanExecution, expand_paramscan, expand_paramscan_overrides, numeric_sweep_axes,
        run_paramscan_execution,
    };
    use std::sync::Arc;
    use vike_model::params::ParamValue::Int;
    let dir = tempfile::tempdir().unwrap();
    for file in ["demo.rhai", "demo.rs"] {
        std::fs::write(dir.path().join(file), format!("{HEADER}fn on_bar() {{}}\n")).unwrap();
    }
    let read = |file: &str, grid: &str| {
        let toml = format!("{}\n[paramscan]\n{grid}\n", selecting(&format!("file = {file:?}")));
        let mut p = ProfileBacktest::from_toml_str(&toml).expect("loads");
        let roots = vike_strategy::file::scan::StrategyRoots::mine_only(dir.path().to_path_buf());
        p.strategy.as_mut().unwrap().read_file(&roots).expect("the file reads");
        p
    };
    let refusal = |result: Result<(), HarnessError>| match result {
        Err(HarnessError::Validation(m)) => m.to_string(),
        other => panic!("expected a refusal, got {other:?}"),
    };
    for file in ["demo.rhai", "demo.rs"] {
        let said = format!(
            "strategy.file {file:?}: [paramscan] refused: fats not declared by the file's header \
             (it reads fast ("
        );
        let typo = read(file, "fats = [5, 10]\nslow = [20, 30]");
        for words in [
            refusal(expand_paramscan_overrides(&typo).map(drop)),
            refusal(numeric_sweep_axes(&typo, "tpe").map(drop)),
        ] {
            assert!(words.starts_with(&said), "{file}: {words}");
        }
        // a trade size the file declares no `[params.size]` for varies nothing either
        let size = read(file, "size.order_units = [1.0, 2.0]");
        let size = refusal(expand_paramscan_overrides(&size).map(drop));
        assert!(size.contains("size not declared by the file's header"), "{file}: {size}");

        let declared = read(file, "fast = [5, 10]\ncommission.percent = [0.05, 0.1]");
        assert_eq!(numeric_sweep_axes(&declared, "tpe").expect("both axes").len(), 2, "{file}");
        let points = expand_paramscan(&declared).expect("the grid expands");
        let fast = |p: &crate::search::paramscan::ParamscanPoint| {
            p.profile.strategy.as_ref().unwrap().params.get("fast").cloned()
        };
        let fast: Vec<_> = points.iter().map(fast).collect();
        assert_eq!(fast, [Some(Int(5)), Some(Int(10)), Some(Int(5)), Some(Int(10))], "{file}");
    }
    // A search's door: the misspelled grid is refused before a point runs, the declared one runs each point.
    let store: Arc<dyn vike_data::HistoryStore + Send + Sync> =
        Arc::new(vike_data::HistoryStoreMemory::new());
    let run = |p: &ProfileBacktest| {
        let rank = vike_analytics::paramscan::RankMetric::Sharpe;
        run_paramscan_execution(p, Arc::clone(&store), rank, ParamscanExecution::Sequential)
    };
    let typo = refusal(run(&read("demo.rhai", "fats = [5, 10]")).map(drop));
    assert!(typo.contains("fats not declared"), "{typo}");
    let swept = run(&read("demo.rhai", "fast = [5, 10]")).expect("the search answers");
    assert_eq!(swept.rows.len(), 2, "every point of the grid ran");
}

/// **Each `[paramscan]` axis VALUE is judged by the file's header as a `[strategy.params]` value is**, before any point
/// runs, by the grid's reader and the numeric methods' alike: one outside the declared range, or of the wrong type, is
/// refused in the header's words (an axis's values refused alike say it once), and a grid of values the file takes
/// still runs every point. A `.rhai` file reads numbers alone, so a value its script would drop (a declared `text`
/// param's) is refused rather than dropped; a `.rs` file reads it.
#[test]
fn a_paramscan_axis_value_its_header_refuses_is_refused_before_any_run() {
    use crate::run::refusals::RefusalBacktestProfileId;
    use crate::search::paramscan::{
        ParamscanExecution, expand_paramscan, expand_paramscan_overrides, numeric_sweep_axes,
        run_paramscan_execution,
    };
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let text = HEADER.replace("//! ```\n", "//! [params.mode]\n//! type = \"text\"\n//! ```\n");
    for file in ["demo.rhai", "demo.rs"] {
        std::fs::write(dir.path().join(file), format!("{text}fn on_bar() {{}}\n")).unwrap();
    }
    let read = |file: &str, grid: &str| {
        let toml = format!("{}\n[paramscan]\n{grid}\n", selecting(&format!("file = {file:?}")));
        let mut p = ProfileBacktest::from_toml_str(&toml).expect("loads");
        let roots = vike_strategy::file::scan::StrategyRoots::mine_only(dir.path().to_path_buf());
        p.strategy.as_mut().unwrap().read_file(&roots).expect("the file reads");
        p
    };
    let refusal = |result: Result<(), HarnessError>| match result {
        Err(HarnessError::Validation(m)) => (m.id(), m.to_string()),
        other => panic!("expected a refusal, got {other:?}"),
    };
    let refused = RefusalBacktestProfileId::ParamscanAxisValueRefused;
    for file in ["demo.rhai", "demo.rs"] {
        let said =
            |what: &str| format!("strategy.file {file:?}: [paramscan] value refused: {what}");
        let wide = read(file, "fast = [5, 10]\nslow = [20, 900]");
        let floats = read(file, "fast = [5.0, 7.5]");
        for (profile, what) in [
            (&wide, "`slow` wants a value in [1, 50], got 900"),
            (&floats, "`fast` wants an integer, got float"),
        ] {
            for got in [
                refusal(expand_paramscan_overrides(profile).map(drop)),
                refusal(numeric_sweep_axes(profile, "tpe").map(drop)),
            ] {
                assert_eq!(got, (refused, said(what)), "{file}");
            }
        }
        let fits = read(file, "fast = [5, 10]\nslow = [1, 50]");
        assert_eq!(expand_paramscan(&fits).expect("the grid expands").len(), 4, "{file}");
        assert_eq!(numeric_sweep_axes(&fits, "tpe").expect("both axes").len(), 2, "{file}");
    }
    // A text value: a `.rs` file reads it, a `.rhai` file's script would drop it, so the grid is refused.
    assert_eq!(expand_paramscan(&read("demo.rs", "mode = [\"a\", \"b\"]")).unwrap().len(), 2);
    let dropped =
        refusal(expand_paramscan_overrides(&read("demo.rhai", "mode = [\"a\", \"b\"]")).map(drop));
    assert_eq!(dropped.0, RefusalBacktestProfileId::ParamscanAxisValueNotNumberForRhai);
    assert!(
        dropped.1.starts_with(
            "strategy.file \"demo.rhai\": [paramscan] mode holds \"a\", and a .rhai file reads numbers alone"
        ),
        "{}",
        dropped.1
    );
    // A search's door: each unfit grid is refused before a point runs, the one that fits runs each point.
    let store: Arc<dyn vike_data::HistoryStore + Send + Sync> =
        Arc::new(vike_data::HistoryStoreMemory::new());
    let run = |p: &ProfileBacktest| {
        let rank = vike_analytics::paramscan::RankMetric::Sharpe;
        run_paramscan_execution(p, Arc::clone(&store), rank, ParamscanExecution::Sequential)
    };
    let wide = refusal(run(&read("demo.rhai", "slow = [20, 900]")).map(drop));
    assert_eq!(wide.0, refused, "{}", wide.1);
    let text = refusal(run(&read("demo.rhai", "mode = [\"a\"]")).map(drop));
    assert_eq!(text.0, RefusalBacktestProfileId::ParamscanAxisValueNotNumberForRhai, "{}", text.1);
    let swept = run(&read("demo.rhai", "slow = [20, 50]")).expect("the search answers");
    assert_eq!(swept.rows.len(), 2, "every point of the grid ran");
}

/// **A `size.<kind>` axis value is judged as ONE entry of the size table**, written into it as its point writes it
/// (`vike_model::TradeSize::write_axis`), never as a scalar against `type = "size"`: over a header declaring
/// `[params.size] type = "size"` with no default (a Studio draft's), numbers sweep, on a `.rhai` and a `.rs` file
/// alike, and one that is no size is refused in the size's own words.
#[test]
fn a_size_axis_value_is_judged_as_one_entry_of_the_size_table() {
    use crate::run::refusals::RefusalBacktestProfileId;
    use crate::search::paramscan::{
        ParamscanExecution, expand_paramscan, expand_paramscan_overrides, numeric_sweep_axes,
        run_paramscan_execution,
    };
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let text = HEADER.replace("//! ```\n", "//! [params.size]\n//! type = \"size\"\n//! ```\n");
    for file in ["size.rhai", "size.rs"] {
        std::fs::write(dir.path().join(file), format!("{text}fn on_bar() {{}}\n")).unwrap();
    }
    let read = |file: &str, grid: &str| {
        let toml = format!("{}\n[paramscan]\n{grid}\n", selecting(&format!("file = {file:?}")));
        let mut p = ProfileBacktest::from_toml_str(&toml).expect("loads");
        let roots = vike_strategy::file::scan::StrategyRoots::mine_only(dir.path().to_path_buf());
        p.strategy.as_mut().unwrap().read_file(&roots).expect("the file reads");
        p
    };
    for file in ["size.rhai", "size.rs"] {
        let sizes = read(file, "size.order_units = [1.0, 2.0]");
        assert_eq!(expand_paramscan(&sizes).expect("a size sweep expands").len(), 2, "{file}");
        assert_eq!(numeric_sweep_axes(&sizes, "tpe").expect("the size axis").len(), 1, "{file}");
        let no_size = read(file, "size.order_units = [1.0, -1.0]");
        match expand_paramscan_overrides(&no_size) {
            Err(HarnessError::Validation(m)) => {
                assert_eq!(m.id(), RefusalBacktestProfileId::ParamscanAxisValueRefused, "{m}");
                assert!(m.to_string().contains("`order_units = -1` is no size"), "{file}: {m}");
            }
            other => panic!("{file}: expected a refusal, got {other:?}"),
        }
    }
    let store: Arc<dyn vike_data::HistoryStore + Send + Sync> =
        Arc::new(vike_data::HistoryStoreMemory::new());
    let rank = vike_analytics::paramscan::RankMetric::Sharpe;
    let sizes = read("size.rhai", "size.order_units = [1.0, 2.0]");
    let swept = run_paramscan_execution(&sizes, store, rank, ParamscanExecution::Sequential)
        .expect("a size sweep is not refused");
    assert_eq!(swept.rows.len(), 2, "every point of the grid ran");
}

/// **A `.rhai` file's `[strategy.params]` value its script never reads is refused at the read**, never dropped
/// while the script runs its own default: a declared `text` param's value, after the header's own checks passed. A
/// `.rs` file reads the same value, and a `.rhai` file's numbers (and its size) still read and build.
#[test]
fn a_rhai_files_text_param_is_refused_and_a_rust_files_is_read() {
    use crate::run::refusals::RefusalBacktestProfileId;
    use vike_model::params::ParamValue;
    let dir = tempfile::tempdir().unwrap();
    let text = HEADER.replace("//! ```\n", "//! [params.mode]\n//! type = \"text\"\n//! ```\n");
    for file in ["demo.rhai", "demo.rs"] {
        std::fs::write(dir.path().join(file), format!("{text}fn on_bar() {{}}\n")).unwrap();
    }
    let read = |file: &str, mode: Option<&str>| {
        let toml = selecting(&format!("file = {file:?}"));
        let mut p = ProfileBacktest::from_toml_str(&toml).expect("loads");
        let strategy = p.strategy.as_mut().unwrap();
        if let Some(mode) = mode {
            strategy.params.insert("mode", ParamValue::Str(mode.to_string()));
        }
        let roots = vike_strategy::file::scan::StrategyRoots::mine_only(dir.path().to_path_buf());
        strategy.read_file(&roots).map(|()| p)
    };
    match read("demo.rhai", Some("a")) {
        Err(HarnessError::Validation(m)) => {
            assert_eq!(
                m.id(),
                RefusalBacktestProfileId::StrategyParamsValueNotNumberForRhai,
                "{m}"
            );
            let said = "strategy.file \"demo.rhai\": [strategy.params] mode = \"a\", and a .rhai file reads \
                        numbers alone";
            assert!(m.to_string().starts_with(said), "{m}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    read("demo.rs", Some("a")).expect("a .rs file reads a text param");
    // `fast = 10` and `slow = 20` (`BAR_TOML`'s numbers) read and build on a `.rhai` file.
    let numbers = read("demo.rhai", None).expect("a .rhai file reads its numbers");
    assert!(numbers.strategy.as_ref().unwrap().build().is_ok(), "the script builds with them");
}

/// `ProfileStrategy::build`: a `.rhai` file's text compiles here, a `.rhai` file no door read and a
/// `.rs` file with no sandbox route are refused, and a builder a door set wins over both.
#[test]
fn build_compiles_a_read_rhai_file_and_never_a_rust_file() {
    let refusal = |config: &ProfileStrategy| match config.build() {
        Err(HarnessError::Validation(m)) => m.to_string(),
        Err(other) => panic!("expected a validation refusal, got {other:?}"),
        Ok(_) => panic!("expected a refusal, it built"),
    };
    let rust = ProfileStrategy::new("trend/buy_hold.rs", Params::new());
    assert!(refusal(&rust).contains("runs only in a sandboxed child process"));
    let unread = ProfileStrategy::new("demo.rhai", Params::new());
    assert!(refusal(&unread).contains("was not read"));
    let read = ProfileStrategy {
        source: Some(StrategySource::of("fn on_bar() {}".to_string())),
        ..unread.clone()
    };
    assert!(read.build().is_ok());
    let broken =
        ProfileStrategy { source: Some(StrategySource::of("fn on_bar( {".to_string())), ..unread };
    assert!(refusal(&broken).contains("rhai compile error"));
    let standing_in = ProfileBacktest::from_toml_str(&selecting("file = \"trend/buy_hold.rs\""))
        .expect("loads")
        .with_stand_in(vike_strategy_lab::stand_in);
    assert!(
        standing_in.strategy.as_ref().unwrap().build().is_ok(),
        "the stand-in builds the compiled twin"
    );
}

/// A two-mount portfolio over `BAR_TOML`'s slice, the second mount sharing the first's slot: the profile every
/// `[[mounts]]` test below perturbs.
const MOUNTS_TOML: &str = r#"
[data]
venue = "binance"
symbols = ["BTCUSDT", "ETHUSDT"]
kind = "bar"
interval = "1h"
from = "2026-01-01T00"
to = "2026-01-02T00"

[account]
initial_capital = 100000.0

[risk]
mount_leverage_max = 3.0
# engine

[[mounts]]
symbols = ["BTCUSDT"]
max_leverage = 2.0
max_loss = 1500.0
[mounts.strategy]
file = "trend/sma_cross.rs"
[mounts.strategy.params]
fast = 10

[[mounts]]
symbols = ["ETHUSDT", "BTCUSDT"]
[mounts.strategy]
file = "trend/buy_hold.rs"
"#;

/// Every `(key, message)` a typed read of `toml` collects ([`ProfileBacktest::validate_all`]).
fn diagnostics_of(toml: &str) -> Vec<(String, String)> {
    let p: ProfileBacktest =
        toml::from_str(toml).unwrap_or_else(|e| panic!("it parses: {e}\n{toml}"));
    p.validate_all().into_iter().map(|d| (d.key, d.message)).collect()
}

/// A portfolio loads, a slot two mounts name included, and is read in mount order: its strategies, the table
/// whose header laws the run takes (the first mount's), and its identity (the files joined, a hash over each
/// file and its hash once the files are read). A route that runs one strategy refuses it in words.
#[test]
fn a_portfolio_loads_and_reads_its_strategies_in_mount_order() {
    let p = ProfileBacktest::from_toml_str(MOUNTS_TOML).expect("a portfolio loads");
    assert!(p.is_portfolio() && p.strategy.is_none());
    let files: Vec<&str> = p.strategies().map(|s| s.file.as_str()).collect();
    assert_eq!(files, ["trend/sma_cross.rs", "trend/buy_hold.rs"]);
    assert_eq!(p.law_strategy().map(|s| s.file.as_str()), Some("trend/sma_cross.rs"));
    assert_eq!(p.mounts[1].symbols, ["ETHUSDT", "BTCUSDT"], "a slot two mounts name loads");
    assert_eq!((p.mounts[0].max_leverage, p.mounts[0].max_loss), (Some(2.0), Some(1500.0)));
    assert!(p.one_strategy().unwrap_err().message().contains("names [[mounts]]"));
    let joined = "trend/sma_cross.rs + trend/buy_hold.rs".to_string();
    assert_eq!(p.strategy_identity(), (joined.clone(), String::new(), None), "no file read");
    let mut read = p.clone();
    for strategy in read.strategies_mut() {
        strategy.source = Some(StrategySource::of(format!("// {}", strategy.file)));
    }
    let listed: String =
        read.strategies().map(|s| format!("{}\t{}\n", s.file, s.sha256())).collect();
    assert_eq!(read.strategy_identity(), (joined, StrategySource::of(listed).sha256, None));
    let one = ProfileBacktest::from_toml_str(BAR_TOML).expect("loads");
    assert_eq!(one.strategy_identity(), ("trend/sma_cross.rs".to_string(), String::new(), None));
    assert!(!one.is_portfolio() && one.one_strategy().is_ok());
}

/// Every load-time `[[mounts]]` rule refuses naming its key: what a mount names, its two budget figures, the
/// slots (a mount names only the slice's, and every slot is a mount's), and every route or key that runs one
/// strategy or cannot run several.
#[test]
fn every_mount_rule_refuses_naming_its_key() {
    let engine = |line: &str| MOUNTS_TOML.replace("# engine", &format!("# engine\n{line}"));
    let first = |from: &str, to: &str| MOUNTS_TOML.replacen(from, to, 1);
    let cases: Vec<(String, &str, &str)> = vec![
        (
            MOUNTS_TOML.split("[[mounts]]").next().unwrap_or_default().to_string(),
            "strategy",
            "a profile names what it trades",
        ),
        (
            first("symbols = [\"BTCUSDT\"]\n", "symbols = []\n"),
            "mounts.symbols",
            "mounts[0].symbols is empty",
        ),
        (
            first("[\"ETHUSDT\", \"BTCUSDT\"]", "[\"ETHUSDT\", \"ETHUSDT\", \"BTCUSDT\"]"),
            "mounts.symbols",
            "mounts[1].symbols names \"ETHUSDT\" twice",
        ),
        (first("max_leverage = 2.0", "max_leverage = 0.5"), "mounts.max_leverage", "at least 1"),
        (
            first("max_leverage = 2.0", "max_leverage = 4.0"),
            "mounts.max_leverage",
            "above risk.mount_leverage_max = 3",
        ),
        (first("max_loss = 1500.0", "max_loss = 0.0"), "mounts.max_loss", "mounts[0].max_loss"),
        (
            first("symbols = [\"BTCUSDT\"]\n", "symbols = [\"SOLUSDT\"]\n"),
            "mounts.symbols",
            "\"SOLUSDT\", which is no slot of the data slice",
        ),
        (
            first("[\"BTCUSDT\", \"ETHUSDT\"]", "[\"BTCUSDT\", \"ETHUSDT\", \"SOLUSDT\"]"),
            "mounts",
            "\"SOLUSDT\" is traded by no mount",
        ),
        (format!("{MOUNTS_TOML}\n[walkforward]\nn_splits = 2\n"), "mounts", "beside [walkforward]"),
        (format!("{MOUNTS_TOML}\n[paramscan]\nfast = [5, 10]\n"), "mounts", "beside a [paramscan]"),
        (
            format!("{MOUNTS_TOML}\n[permutation]\npermutations = 10\n"),
            "mounts",
            "beside [permutation]",
        ),
        (engine("[run]\ndecide = \"simultaneous\""), "mounts", "beside run.decide"),
        (first("kind = \"bar\"", "kind = \"tick\""), "mounts", "on the tick lane"),
        (
            engine("[exchange]\nin_bar = { fill_at_close = true }"),
            "exchange.in_bar",
            "fill_at_close with two or more mounts",
        ),
        (
            engine("[exchange]\nin_bar = { committed_stops = true }"),
            "exchange.in_bar",
            "committed_stops with two or more mounts",
        ),
        (
            engine("[report]\nclosed_trades_statistics = false"),
            "report.closed_trades_statistics",
            "each mount's trades",
        ),
        (
            first("file = \"trend/buy_hold.rs\"", "file = \"x.py\""),
            "mounts.strategy.file",
            "mounts[1].strategy.file",
        ),
        (
            first("file = \"trend/buy_hold.rs\"", "file = \"b.rhai\"\nsdk = 3"),
            "mounts.strategy.sdk",
            "mounts[1].strategy.sdk = 3",
        ),
    ];
    for (toml, key, needle) in cases {
        let all = diagnostics_of(&toml);
        assert!(
            all.iter().any(|(k, m)| k == key && m.contains(needle)),
            "{key}: {needle:?} is not among {all:?}"
        );
    }
    // The two in-bar rules are refused only beside a SECOND mount: one mount's book is its own.
    for rule in ["fill_at_close", "committed_stops"] {
        let mut alone: ProfileBacktest =
            toml::from_str(&engine(&format!("[exchange]\nin_bar = {{ {rule} = true }}")))
                .expect("parses");
        alone.mounts.truncate(1);
        let messages: Vec<String> = alone.validate_all().into_iter().map(|d| d.message).collect();
        assert!(messages.iter().all(|m| !m.contains(rule)), "{rule}, one mount: {messages:?}");
    }
    // Both ways at once is a hand-built profile's (the text's is refused before the typed read, below).
    let mut both = ProfileBacktest::from_toml_str(MOUNTS_TOML).expect("loads");
    both.strategy = Some(both.mounts[0].strategy.clone());
    assert!(
        both.validate_all().iter().any(|d| d.key == "strategy" && d.message.contains("two ways"))
    );
}

/// `[strategy]` beside `[[mounts]]` is refused BEFORE the typed read (P1), naming the CLI flags and the MCP
/// argument that write `[strategy]`: a `--param`-shaped `[strategy.params]` alone would otherwise meet serde's
/// "missing field `file`".
#[test]
fn a_strategy_table_beside_mounts_is_refused_before_the_typed_read() {
    let param = format!("{MOUNTS_TOML}\n[strategy.params]\nfast = 5\n");
    refused_at_load(&param, HarnessError::Validation, &["names no [strategy] table", "--param"]);
}

/// A strategy that trades nothing and reads `inputs` beside its bars.
struct Idle(Vec<String>);

impl vike_model::Strategy<vike_simulator::OrderBrokerSimulator> for Idle {
    fn inputs(&self) -> Vec<String> {
        self.0.clone()
    }
    fn on_bar(&mut self, _: &mut vike_simulator::OrderBrokerSimulator, _: &vike_marketdata::Bar) {}
}

/// The run-time rules over what the doors read and the run built: the mounts' header laws (a different
/// `quotes_maker`, unless `[exchange.quotes]` states one; a `fill = "close"` file beside another mount), their
/// costs (one commission for the run) and their inputs (the union, read whole only when every file is
/// backtest-only, and a mixed portfolio declaring any refused).
#[test]
fn the_mounts_share_one_header_law_one_cost_and_one_input_reading() {
    let p = ProfileBacktest::from_toml_str(MOUNTS_TOML).expect("loads");
    p.mount_laws().expect("no file read: both the plain law");
    let header = |words: &str| {
        StrategySource::of(format!(
            "//! ```toml\n//! [strategy]\n//! {words}\n//! ```\nfn on_bar() {{}}\n"
        ))
    };
    let mut maker = p.clone();
    maker.mounts[1].strategy.source = Some(header("quotes_maker = true"));
    assert!(maker.mount_laws().unwrap_err().message().contains("different laws"));
    maker.exchange.quotes = Some(vike_model::ProfileExchangeQuotes { maker: true });
    maker.mount_laws().expect("a stated [exchange.quotes] is every mount's law");
    let mut close = p.clone();
    close.mounts[0].strategy.source = Some(header("fill = \"close\""));
    assert!(close.mount_laws().unwrap_err().message().contains("fill = \"close\""));

    let idle =
        |inputs: &[&str]| -> Box<dyn vike_model::Strategy<vike_simulator::OrderBrokerSimulator>> {
            Box::new(Idle(inputs.iter().map(|n| (*n).to_string()).collect()))
        };
    let built = [idle(&["binance:SPY:1d"]), idle(&["binance:SPY:1d", "binance:QQQ:1d"])];
    p.mount_costs(&built).expect("neither mount states a cost: one cost, none");
    let mut charged = p.clone();
    let mut percent = vike_model::params::Params::new();
    percent.insert("percent", vike_model::params::ParamValue::Float(0.05));
    let commission = vike_model::params::ParamValue::Table(percent);
    charged.mounts[0].strategy.params.insert("commission", commission);
    assert!(charged.mount_costs(&built).unwrap_err().message().contains("different commissions"));

    let (inputs, whole) = p.mount_inputs(&built).expect("one reading");
    assert_eq!(inputs, ["binance:SPY:1d", "binance:QQQ:1d"], "each once, in mount order");
    assert!(!whole, "neither file is backtest-only");
    let mut mixed = p.clone();
    mixed.mounts[0].strategy.source = Some(header("runs_on = \"backtest\""));
    assert!(mixed.mount_inputs(&built).unwrap_err().message().contains("backtest-only"));
    for mount in &mut mixed.mounts {
        mount.strategy.source = Some(header("runs_on = \"backtest\""));
    }
    assert!(mixed.mount_inputs(&built).expect("every file backtest-only").1);
}

/// `BAR_TOML` with a policy line ahead of it and a `[[trading_status]]` schedule after its last table.
fn with_schedule(policy: &str, rows: &str) -> String {
    format!("{policy}\n{BAR_TOML}\n{rows}")
}

const HALT_ROWS: &str = "[[trading_status]]\nat = \"2026-01-01T06\"\nstate = \"halted\"\n\
                         cause = \"Operator\"\n\n[[trading_status]]\nat = \"2026-01-01T12\"\n\
                         state = \"active\"\n";

/// A schedule loads: each row its status from its `at` (an active row with no cause), the policy by its
/// word; absent, the schedule is empty and the policy unstated.
#[test]
fn a_trading_status_schedule_loads_with_its_policy() {
    use vike_model::{NotActivePolicy, TradingState, TradingStatusCause};
    let toml = with_schedule("not_active_policy = \"stop\"", HALT_ROWS);
    let p = ProfileBacktest::from_toml_str(&toml).expect("a schedule loads");
    assert_eq!(p.not_active_policy, Some(NotActivePolicy::Stop));
    let points = p.trading_status_points().expect("its stamps parse");
    let six = parse_timestamp("2026-01-01T06").expect("a stamp");
    let noon = parse_timestamp("2026-01-01T12").expect("a stamp");
    let read: Vec<_> = points.iter().map(|s| (s.since_ms(), s.state(), s.cause())).collect();
    assert_eq!(
        read,
        [
            (six, TradingState::Halted, Some(TradingStatusCause::Operator)),
            (noon, TradingState::Active, None)
        ]
    );
    let plain = ProfileBacktest::from_toml_str(BAR_TOML).expect("loads");
    assert!(plain.trading_status.is_empty() && plain.not_active_policy.is_none());
    assert!(plain.trading_status_points().expect("none").is_empty());
}

/// Every schedule rule refuses naming its key: a cause exactly when not active, no mount's own cause, the
/// rows in time order and inside the window, and a policy only beside a schedule; an unknown policy word
/// is refused at the parse.
#[test]
fn every_trading_status_rule_refuses_naming_its_key() {
    let row = |at: &str, state: &str, cause: &str| {
        format!("[[trading_status]]\nat = \"{at}\"\nstate = \"{state}\"\n{cause}\n")
    };
    let halted = row("2026-01-01T06", "halted", "cause = \"Operator\"");
    let cases: Vec<(String, &str, &str)> = vec![
        (
            with_schedule("", &row("2026-01-01T06", "halted", "")),
            "trading_status.cause",
            "does not stand at its state",
        ),
        (
            with_schedule("", &row("2026-01-01T06", "active", "cause = \"Operator\"")),
            "trading_status.cause",
            "does not stand at its state",
        ),
        (
            with_schedule("", &row("2026-01-01T06", "reducing", "cause = \"GatewayLinkDown\"")),
            "trading_status.cause",
            "stands at that step",
        ),
        (
            with_schedule("", &row("2026-01-01T06", "reducing", "cause = \"MountBudgetLatch\"")),
            "trading_status.cause",
            "a mount's own",
        ),
        (
            with_schedule("", &format!("{halted}{}", row("2026-01-01T06", "active", ""))),
            "trading_status.at",
            "trading_status[1].at is not later",
        ),
        (
            with_schedule("", &row("2026-01-03T00", "halted", "cause = \"Operator\"")),
            "trading_status.at",
            "after data.to",
        ),
        (with_schedule("not_active_policy = \"pause\"", ""), "not_active_policy", "states neither"),
    ];
    for (toml, key, needle) in cases {
        let all = diagnostics_of(&toml);
        assert!(
            all.iter().any(|(k, m)| k == key && m.contains(needle)),
            "{key}: {needle:?} is not among {all:?}\n{toml}"
        );
    }
    let unknown = with_schedule("not_active_policy = \"flatten\"", HALT_ROWS);
    assert!(toml::from_str::<ProfileBacktest>(&unknown).is_err(), "no such policy");
    let fine = with_schedule("not_active_policy = \"keep_running\"", HALT_ROWS);
    assert!(diagnostics_of(&fine).is_empty(), "{:?}", diagnostics_of(&fine));
    // a portfolio whose mount states a loss budget gives the policy a change to answer: its latch
    let latching = format!("not_active_policy = \"stop\"\n{MOUNTS_TOML}");
    let said = diagnostics_of(&latching);
    assert!(!said.iter().any(|(k, _)| k == "not_active_policy"), "{said:?}");
}
