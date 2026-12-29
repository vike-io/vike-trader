//! [`super`]: a Studio run's profile text, read back through the harness's own parser (`vike-backtest`, a DEV edge
//! of this crate), so what the Studio writes is what the server reads.

use super::*;
use vike_backtest::run::profile::ProfileBacktest;
use vike_data::TimestampRange;

fn slice() -> DataSlice {
    DataSlice::bars("binance", "BTCUSDT", "1h", TimestampRange { start: Some(0), end: None })
}

fn file<'a>(name: &'a str, sdk: Option<u32>, params: &'a Params) -> StudioProfileStrategy<'a> {
    StudioProfileStrategy { file: name, sdk, params }
}

fn parsed(text: &str) -> ProfileBacktest {
    ProfileBacktest::from_toml_str(text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

/// One backtest: the slice, the capital, the funding switch only when on, the file, its SDK pin and its params (a
/// cost row among them, a strategy param); no cost of its own and no grid or walk. An open end is empty.
#[test]
fn a_single_run_is_the_slice_the_engine_row_and_the_file() {
    let mut params = Params::new();
    params.insert("fast", ParamValue::Int(7));
    vike_model::set_axis(&mut params, "commission.percent", ParamValue::Float(0.1));
    let text = slice_profile_text(
        &slice(),
        Some(5_000.0),
        false,
        file("trend/a.rs", Some(4), &params),
        StudioProfileRun::Single,
    )
    .expect("a profile");
    let profile = parsed(&text);
    assert_eq!(profile.account.initial_capital, 5_000.0);
    assert_eq!(profile.run.attach_funding, None, "absent is OFF: {text}");
    assert!(profile.report.closed_trades_list, "a Studio run keeps its trade list: {text}");
    assert_eq!(
        (profile.data.symbols.as_slice(), profile.data.to.as_str()),
        (&["BTCUSDT".to_string()][..], "")
    );
    let strategy = profile.strategy.as_ref().expect("[strategy]");
    assert_eq!((strategy.file.as_str(), strategy.sdk), ("trend/a.rs", Some(4)));
    assert_eq!(strategy.params.get("fast"), Some(&ParamValue::Int(7)));
    assert!(
        !text.contains("fee") && !text.contains("[engine.slippage]"),
        "no cost of its own: {text}"
    );
    assert!(profile.paramscan.is_none() && profile.walkforward.is_none());

    let funded = slice_profile_text(
        &slice(),
        None,
        true,
        file("a.rhai", None, &Params::new()),
        StudioProfileRun::Single,
    )
    .expect("a profile");
    let funded = parsed(&funded);
    assert_eq!(funded.run.attach_funding, Some(true));
    assert_eq!(funded.account.initial_capital, DEFAULT_RUN_CASH, "the run default");
    let pinned_rhai = slice_profile_text(
        &slice(),
        None,
        false,
        file("a.rhai", Some(4), &Params::new()),
        StudioProfileRun::Single,
    )
    .expect("written");
    let refused =
        ProfileBacktest::from_toml_str(&pinned_rhai).expect_err("a .rhai file pins no SDK");
    assert!(refused.message().contains("strategy.sdk = 4"), "{refused:?}");
}

/// A search writes its grid as `[paramscan]`, each value its own kind; a walk its `[walkforward]`, searching that grid
/// when it is not empty and FIXED when it is.
#[test]
fn a_search_writes_its_grid_and_a_walk_its_table() {
    let grid = vec![("fast".to_string(), vec![ParamValue::Int(5), ParamValue::Float(7.5)])];
    let params = Params::new();
    let text = slice_profile_text(
        &slice(),
        None,
        false,
        file("a.rhai", None, &params),
        StudioProfileRun::Paramscan(&grid),
    )
    .expect("a profile");
    let search = parsed(&text);
    assert!(search.is_paramscan(), "{text}");
    let axis = search.paramscan.as_ref().and_then(|grid| grid.get("fast"));
    let kinds = ParamValue::List(vec![ParamValue::Int(5), ParamValue::Float(7.5)]);
    assert_eq!(axis, Some(&kinds), "each value its own kind: {text}");

    let fixed = StudioProfileRun::Walkforward { n_splits: 4, grid: &[] };
    let walk = parsed(
        &slice_profile_text(&slice(), None, false, file("a.rhai", None, &params), fixed)
            .expect("a walk"),
    );
    let config = walk.walkforward.as_ref().expect("[walkforward]");
    assert_eq!((config.n_splits, config.search.as_deref()), (Some(4), None));
    assert!(walk.paramscan.is_none(), "a fixed walk searches no grid");

    let searching = StudioProfileRun::Walkforward { n_splits: 3, grid: &grid };
    let walk = parsed(
        &slice_profile_text(&slice(), None, false, file("a.rhai", None, &params), searching)
            .expect("a walk"),
    );
    let config = walk.walkforward.as_ref().expect("[walkforward]");
    assert_eq!((config.n_splits, config.search.as_deref()), (Some(3), Some("paramscan")));
    assert!(walk.is_paramscan(), "each window searches the grid");
}

/// A point of a search is the search's profile with no grid and the point's overrides over its params, the rest kept;
/// a text with no `[strategy]` is refused in words.
#[test]
fn a_point_is_the_search_without_its_grid_at_its_overrides() {
    let mut params = Params::new();
    params.insert("slow", ParamValue::Int(20));
    let grid = vec![("fast".to_string(), vec![ParamValue::Int(5), ParamValue::Int(8)])];
    let search = slice_profile_text(
        &slice(),
        Some(2_500.0),
        false,
        file("a.rhai", None, &params),
        StudioProfileRun::Paramscan(&grid),
    )
    .expect("a search");
    let point = parsed(
        &point_profile(&search, &[("fast".to_string(), ParamValue::Int(8))]).expect("a point"),
    );
    assert!(!point.is_paramscan(), "one backtest");
    let strategy = point.strategy.as_ref().expect("[strategy]");
    assert_eq!(strategy.params.get("fast"), Some(&ParamValue::Int(8)));
    assert_eq!(strategy.params.get("slow"), Some(&ParamValue::Int(20)), "the base kept");
    assert_eq!(point.account.initial_capital, 2_500.0);
    assert_eq!(
        point_profile("[data]\nvenue = \"x\"\n", &[]).expect_err("no strategy"),
        NO_PARAMS_TABLE
    );
}

/// A luck test writes its `[permutation]` table, and the profile's one parser reads the text.
#[test]
fn a_luck_test_writes_its_permutation_table() {
    let text = slice_profile_text(
        &slice(),
        None,
        false,
        file("a.rhai", None, &Params::new()),
        StudioProfileRun::Permutation { permutations: 200 },
    )
    .expect("a profile");
    assert!(text.contains("[permutation]") && text.contains("permutations = 200"), "{text}");
    parsed(&text);
}
