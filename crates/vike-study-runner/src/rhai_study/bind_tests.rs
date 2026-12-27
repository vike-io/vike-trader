use super::*;

fn a_bar() -> Bar {
    Bar::ohlcv(7, 1.0, 2.0, 0.5, 1.5, 10.0)
}

fn a_quote() -> TickQuote {
    TickQuote {
        timestamp: 1,
        local_timestamp: 2,
        bid: 1.0,
        ask: 1.1,
        bid_size: 3.0,
        ask_size: 4.0,
        symbol: "BTCUSDT".into(),
    }
}

fn a_trade() -> TickTrade {
    TickTrade {
        timestamp: 1,
        local_timestamp: 2,
        price: 1.0,
        size: 3.0,
        is_buyer_maker: true,
        symbol: "BTCUSDT".into(),
    }
}

fn a_book() -> L2BookUpdate {
    L2BookUpdate {
        timestamp: 1,
        local_timestamp: 2,
        sequence: 9,
        kind: vike_marketdata::L2BookUpdateKind::Snapshot,
        tick_size: 0.01,
        bids: vec![L2BookLevel::new(1.0, 2.0)],
        asks: vec![L2BookLevel::new(1.1, 3.0)],
        symbol: "BTCUSDT".into(),
    }
}

/// [`RowKind::columns`] is what an error message advertises and [`field_of`] is what actually
/// projects. A name in one and not the other is a silent `()` column or an unreachable field,
/// so the two are checked against each other rather than trusted to stay in step.
#[test]
fn every_advertised_column_actually_projects_and_nothing_else_does() {
    let rows: [(RowKind, Dynamic); 4] = [
        (RowKind::Bar, Dynamic::from(a_bar())),
        (RowKind::Quote, Dynamic::from(a_quote())),
        (RowKind::Trade, Dynamic::from(a_trade())),
        (RowKind::Book, Dynamic::from(a_book())),
    ];
    for (kind, row) in &rows {
        for field in kind.columns() {
            assert!(
                field_of(*kind, row, field).is_some(),
                "{}.{field} is advertised but does not project",
                kind.label()
            );
        }
        assert!(
            field_of(*kind, row, "definitely_not_a_field").is_none(),
            "{} projected a field it does not have",
            kind.label()
        );
        assert_eq!(row_kind(row), Some(*kind));
    }
    assert_eq!(row_kind(&Dynamic::from(1_i64)), None, "a plain int is not a row");
}

/// `bids`/`asks` are level LISTS, not scalars — reachable as properties, never as a column. If
/// they ever joined the table, `column(rows, "bids")` would build an array of arrays that
/// nothing downstream (the fit matrix above all) could consume.
#[test]
fn the_level_lists_are_properties_and_not_columns() {
    for f in ["bids", "asks"] {
        assert!(!RowKind::Book.columns().contains(&f));
    }
    assert_eq!(levels(&[L2BookLevel::new(1.0, 2.0)]).len(), 1);
}

/// An absent symbol is `()` in a column — never an empty string, which reads as a name.
#[test]
fn an_absent_symbol_projects_as_unit() {
    let row = Dynamic::from(a_bar());
    assert!(field_of(RowKind::Bar, &row, "symbol").unwrap().is_unit());
}

#[test]
fn a_count_past_the_rhai_integer_saturates_rather_than_wrapping() {
    assert_eq!(saturating_int(9), 9);
    assert_eq!(saturating_int(u64::MAX), i64::MAX);
}

#[test]
fn column_refuses_an_unknown_field_and_a_mixed_array_by_naming_both() {
    let bars = vec![Dynamic::from(a_bar())];
    let e = column(bars.clone(), "clsoe".into()).unwrap_err().to_string();
    assert!(e.contains("clsoe") && e.contains("close"), "{e}");

    let mixed = vec![Dynamic::from(a_bar()), Dynamic::from(a_quote())];
    let e = column(mixed, "timestamp".into()).unwrap_err().to_string();
    assert!(e.contains("row 1") && e.contains("TickQuote"), "{e}");

    let e = column(vec![Dynamic::from(1_i64)], "timestamp".into()).unwrap_err().to_string();
    assert!(e.contains("not a row"), "{e}");

    assert!(
        column(rhai::Array::new(), "anything".into()).unwrap().is_empty(),
        "empty in, empty out"
    );
    assert_eq!(column(bars, "close".into()).unwrap()[0].as_float().unwrap(), 1.5);
}

/// A study written before the field renames reads a row's OLD name: it fails on that read with the
/// one-line fix, while the new name answers.
#[test]
fn a_renamed_fields_old_name_refuses_with_the_fix_and_the_new_one_answers() {
    let mut engine = rhai::Engine::new();
    register_rows(&mut engine);
    let [(old_time, _), (old_sequence, _)] = RENAMED_FIELDS_RHAI;
    let mut scope = rhai::Scope::new();
    scope.push("b", a_bar());
    scope.push("u", a_book());
    let e = engine.eval_with_scope::<i64>(&mut scope, &format!("b.{old_time}")).unwrap_err();
    assert!(e.to_string().contains("is now `.timestamp`"), "{e}");
    let e = engine.eval_with_scope::<i64>(&mut scope, &format!("u.{old_sequence}")).unwrap_err();
    assert!(e.to_string().contains("is now `.sequence`"), "{e}");
    assert_eq!(engine.eval_with_scope::<i64>(&mut scope, "b.timestamp").unwrap(), 7);
    assert_eq!(engine.eval_with_scope::<i64>(&mut scope, "u.sequence").unwrap(), 9);
}

#[test]
fn an_unknown_fit_parameter_is_refused_by_name_rather_than_ignored() {
    let mut m = rhai::Map::new();
    m.insert("learning_Rate".into(), Dynamic::from(0.1_f64));
    let e = fit_params(&m).unwrap_err().to_string();
    assert!(e.contains("learning_Rate") && e.contains("learning_rate"), "{e}");
}

/// Both of rhai's numeric types reach every axis: `num_leaves: 31` and `num_leaves: 31.0` must
/// mean the same thing, which is the `param`-shaped trap this workspace has already shipped
/// once.
#[test]
fn a_fit_parameter_takes_an_integer_and_a_float_alike() {
    let mut m = rhai::Map::new();
    m.insert("num_leaves".into(), Dynamic::from(31_i64));
    m.insert("learning_rate".into(), Dynamic::from(0.25_f64));
    m.insert("seed".into(), Dynamic::from(7_i64));
    m.insert("capture_text".into(), Dynamic::from(true));
    let (p, seed, want) = fit_params(&m).unwrap();
    assert_eq!(p.num_leaves, 31);
    assert_eq!(p.learning_rate, 0.25);
    assert_eq!(p.max_depth, DEFAULT_POINT.max_depth, "an unset axis keeps the default point");
    assert_eq!(seed, 7);
    assert_eq!(want, Capture { importance: false, text: true });

    let mut m = rhai::Map::new();
    m.insert("num_leaves".into(), Dynamic::from(31.0_f64));
    assert_eq!(fit_params(&m).unwrap().0.num_leaves, 31);
}

#[test]
fn a_non_numeric_fit_parameter_is_refused_rather_than_coerced() {
    let mut m = rhai::Map::new();
    m.insert("learning_rate".into(), Dynamic::from("0.1"));
    let e = fit_params(&m).unwrap_err().to_string();
    assert!(e.contains("learning_rate") && e.contains("must be a number"), "{e}");

    let mut m = rhai::Map::new();
    m.insert("capture_text".into(), Dynamic::from(1_i64));
    assert!(fit_params(&m).unwrap_err().to_string().contains("true or false"));
}

#[test]
fn a_non_numeric_matrix_entry_is_refused_by_index() {
    let a = vec![Dynamic::from(1.0_f64), Dynamic::from("nope")];
    let e = floats(&a, "fit: x").unwrap_err().to_string();
    assert!(e.contains("fit: x[1]"), "{e}");
    let one = vec![Dynamic::from(2_i64)];
    assert_eq!(floats(&one, "fit: x").unwrap(), vec![2.0]);
}

/// A column of symbols or of book kinds spells each value once and shares it: the strings are the
/// ones a per-row `to_string()` / `{:?}` made, row for row, across a change of value.
#[test]
fn a_symbol_or_kind_column_reads_the_words_each_row_spells() {
    let words = |column: rhai::Array| -> Vec<String> {
        column.into_iter().map(|d| d.into_string().unwrap()).collect()
    };
    let quote = |s: &str| Dynamic::from(TickQuote { symbol: s.into(), ..a_quote() });
    let quotes = vec![quote("BTCUSDT"), quote("ETHUSDT"), quote("BTCUSDT")];
    assert_eq!(words(column(quotes, "symbol".into()).unwrap()), ["BTCUSDT", "ETHUSDT", "BTCUSDT"]);

    let kinds = [
        L2BookUpdateKind::Snapshot,
        L2BookUpdateKind::Delta,
        L2BookUpdateKind::Delta,
        L2BookUpdateKind::GapStart,
    ];
    let books = kinds.iter().map(|&kind| Dynamic::from(L2BookUpdate { kind, ..a_book() }));
    assert_eq!(
        words(column(books.collect(), "kind".into()).unwrap()),
        kinds.map(|k| format!("{k:?}"))
    );
}

/// **A Rhai study fills the known part a Rust one does**: the same verbs build the same outcome as
/// `vike_user_research::StudyPoint` and `StudyOutcome`'s own; a catalog word the catalog does not hold, a param that
/// is no value and a point the outcome refuses each stop the study by name.
#[test]
fn a_rhai_study_fills_the_known_part_as_a_rust_one_does() {
    let mut engine = rhai::Engine::new();
    register_types(&mut engine);
    register_outcome(&mut engine);
    register_known_part(&mut engine);
    let script = r#"
        let out = outcome();
        let best = point().param("fast", 5).param("slow", 20.5).param("long", true).metric("sharpe", 1)
            .score(1.25);
        out.best(best);
        out.top(best);
        out.top(point().param("fast", 7).param("slow", 30.0).param("long", false));
        out.catalog_metric("total_return", 0.042);
        out.note("the window holds one regime");
        out
    "#;
    let got = engine.eval::<StudyOutcome>(script).expect("the known part fills");
    let mut want = StudyOutcome::new();
    let best = StudyPoint::new()
        .param("fast", 5)
        .param("slow", 20.5)
        .param("long", true)
        .metric(MetricId::Sharpe, 1.0)
        .score(1.25);
    want.best(best.clone()).unwrap();
    want.top(best).unwrap();
    want.top(StudyPoint::new().param("fast", 7).param("slow", 30.0).param("long", false)).unwrap();
    want.catalog_metric(MetricId::TotalReturn, 0.042);
    want.note("the window holds one regime");
    assert_eq!(got, want);

    for (script, says) in [
        (r#"outcome().catalog_metric("sharp", 1.0)"#, "`sharp` is no metric of the catalog"),
        (r#"point().metric("sharp", 1.0)"#, "`sharp` is no metric of the catalog"),
        (r#"point().param("fast", [1])"#, "param `fast`: a param is a number"),
        (r#"point().score("high")"#, "`score`: a value is a NUMBER"),
        (
            r#"let o = outcome(); o.best(point().param("a", 1)); o.top(point().param("b", 1));"#,
            "every point names the same params in the same order",
        ),
    ] {
        let e = engine.eval::<Dynamic>(script).expect_err(script).to_string();
        assert!(e.contains(says), "{script}: {e}");
    }
}

/// The rows each column measurement below walks.
const MEASURED_ROWS: usize = 10_000;

/// One `column` call, alone in its function so callgrind collects it and nothing of the set-up:
/// `valgrind --tool=callgrind --toggle-collect='*bind_tests::project*' <vike_study_runner lib test binary>
/// --ignored --exact rhai_study::bind::bind_tests::column_cost_symbol`, the count over [`MEASURED_ROWS`] a row.
#[inline(never)]
fn project(rows: rhai::Array, field: &str) -> rhai::Array {
    column(rows, field.into()).unwrap()
}

fn measured_bars() -> rhai::Array {
    let bar = |i: usize| Bar {
        symbol: Some("BTCUSDT".into()),
        ..Bar::ohlcv(i as i64, 1.0, 2.0, 0.5, 1.5, 10.0)
    };
    (0..MEASURED_ROWS).map(|i| Dynamic::from(bar(i))).collect()
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release, under callgrind"]
fn column_cost_close() {
    assert_eq!(project(measured_bars(), "close").len(), MEASURED_ROWS);
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release, under callgrind"]
fn column_cost_symbol() {
    assert_eq!(project(measured_bars(), "symbol").len(), MEASURED_ROWS);
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release, under callgrind"]
fn column_cost_kind() {
    let book = |i: usize| {
        let kind = if i == 0 {
            vike_marketdata::L2BookUpdateKind::Snapshot
        } else {
            vike_marketdata::L2BookUpdateKind::Delta
        };
        Dynamic::from(L2BookUpdate { kind, ..a_book() })
    };
    assert_eq!(project((0..MEASURED_ROWS).map(book).collect(), "kind").len(), MEASURED_ROWS);
}
