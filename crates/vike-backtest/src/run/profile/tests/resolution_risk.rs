//! The `[exchange.resolution]` settlement source and the opt-in `[risk]` section.

use super::*;

// --- G6: the settlement source ------------------------------------------------------------

#[test]
fn resolution_is_absent_unless_configured() {
    assert!(
        ProfileBacktest::from_toml_str(BAR_TOML)
            .unwrap()
            .with_stand_in(vike_strategy_lab::stand_in)
            .exchange
            .resolution
            .is_none()
    );
}

/// The source pays 1.0 to the winning outcome and 0.0 to the loser, and ONLY from the
/// window close onward — a spot symbol or another window's token is never touched.
#[test]
fn binary_outcome_source_pays_the_winner_from_the_close() {
    let p = ProfileBacktest::from_toml_str(CROSS_VENUE_TOML)
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    let symbols: Vec<String> = p.data.resolved_series().into_iter().map(|s| s.symbol).collect();
    let (src, end_timestamp) =
        resolution_build(p.exchange.resolution.as_ref().unwrap(), None, &symbols).unwrap();

    let res_ms = (1_775_001_600 + 300) * 1000;
    assert_eq!(
        end_timestamp,
        Some(res_ms),
        "the sweep probes at THIS window's close, not a sentinel"
    );

    // still trading
    assert_eq!(src("btc-updown-5m-1775001600#0", res_ms - 1), None);
    // resolved: outcome 0 won
    assert_eq!(src("btc-updown-5m-1775001600#0", res_ms), Some(1.0));
    assert_eq!(src("btc-updown-5m-1775001600#1", res_ms), Some(0.0));
    // the reference series is never settled or latched (port backlog G5)
    assert_eq!(src("BTCUSDT", res_ms), None);
    // a window with no winner row is never invented
    assert_eq!(src("btc-updown-5m-1775001900#0", i64::MAX / 4), None);
}

/// A non-binary INLINE `winning_index` is an authoring mistake, not a data fact — reject it
/// rather than coerce it to "both sides lose".
#[test]
fn a_non_binary_inline_winning_index_is_rejected() {
    for bad in ["2", "-1", "4"] {
        let toml = CROSS_VENUE_TOML.replace(
            "\"btc-updown-5m-1775001600\" = 0",
            &format!("\"btc-updown-5m-1775001600\" = {bad}"),
        );
        refused_at_load(&toml, HarnessError::Validation, &["not a binary outcome index"]);
    }
}

/// A window token in the slice with no payout would end the run marked at its last traded
/// price. That must be loud.
#[test]
fn a_window_with_no_resolution_row_is_rejected_at_build() {
    let p = ProfileBacktest::from_toml_str(CROSS_VENUE_TOML)
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    let symbols = vec![
        "BTCUSDT".to_string(),
        "btc-updown-5m-1775001600#0".to_string(),
        "btc-updown-5m-1775001900#0".to_string(), // no winner row
    ];
    // `ResolutionSource` is a boxed closure and therefore not `Debug`, so match on the
    // Result rather than `unwrap_err`.
    match resolution_build(p.exchange.resolution.as_ref().unwrap(), None, &symbols) {
        Err(HarnessError::Validation(m)) => {
            let m = m.to_string();
            assert!(m.contains("no binary winning_index"), "{m}");
            assert!(m.contains("btc-updown-5m-1775001900"), "{m}");
        }
        Err(other) => panic!("expected a validation error, got {other:?}"),
        Ok(_) => panic!("expected a validation error, got Ok"),
    }
}

/// The `slug,winning_index` CSV the ClickHouse export produces: header row, quoted slugs,
/// and non-binary rows that are DROPPED (a real on-chain fact) rather than coerced.
#[test]
fn resolution_reads_the_clickhouse_csv_and_drops_non_binary_rows() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("res.csv"),
        "\"slug\",\"winning_index\"\n\
             \"btc-updown-5m-1775001600\",1\n\
             \"btc-updown-5m-1775001900\",4\n",
    )
    .unwrap();

    let toml = CROSS_VENUE_TOML.replace(
        "[exchange.resolution.winners]\n\"btc-updown-5m-1775001600\" = 0",
        "path = \"res.csv\"",
    );
    let p =
        ProfileBacktest::from_toml_str(&toml).unwrap().with_stand_in(vike_strategy_lab::stand_in);
    let symbols = vec!["btc-updown-5m-1775001600#0".to_string()];
    let (src, _) =
        resolution_build(p.exchange.resolution.as_ref().unwrap(), Some(dir.path()), &symbols)
            .unwrap();
    // The slug is UNQUOTED before use — a quoted key matches no token symbol at all.
    assert_eq!(src("btc-updown-5m-1775001600#0", i64::MAX / 4), Some(0.0));
    assert_eq!(src("btc-updown-5m-1775001600#1", i64::MAX / 4), Some(1.0));
    // The `winning_index = 4` row was dropped, so that window has no payout...
    assert_eq!(src("btc-updown-5m-1775001900#0", i64::MAX / 4), None);
    // ...and asking to RUN it is an error, not a silent unsettled position.
    assert!(
        resolution_build(
            p.exchange.resolution.as_ref().unwrap(),
            Some(dir.path()),
            &["btc-updown-5m-1775001900#0".to_string()]
        )
        .is_err()
    );
}

/// A relative sidecar path resolves next to the PROFILE, not against the CWD.
#[test]
fn a_relative_resolution_path_resolves_against_the_profile_dir() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("res.csv"), "btc-updown-5m-1775001600,0\n").unwrap();
    let toml = CROSS_VENUE_TOML.replace(
        "[exchange.resolution.winners]\n\"btc-updown-5m-1775001600\" = 0",
        "path = \"res.csv\"",
    );
    let profile_path = dir.path().join("run.toml");
    std::fs::write(&profile_path, &toml).unwrap();

    let p = ProfileBacktest::from_path(&profile_path)
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    assert_eq!(p.base_dir.as_deref(), Some(dir.path()));
    let symbols = vec!["btc-updown-5m-1775001600#0".to_string()];
    assert!(
        resolution_build(p.exchange.resolution.as_ref().unwrap(), p.base_dir.as_deref(), &symbols)
            .is_ok()
    );
}

#[test]
fn an_unknown_resolution_kind_is_rejected() {
    let toml = CROSS_VENUE_TOML.replace("\"binary_outcome\"", "\"binary\"");
    refused_at_load(&toml, HarnessError::Validation, &["unknown exchange.resolution.kind"]);
}

/// An explicit `end_timestamp` overrides the derived "latest window close in the slice".
#[test]
fn an_explicit_resolution_end_timestamp_overrides_the_derived_one() {
    let toml = CROSS_VENUE_TOML.replace(
        "kind = \"binary_outcome\"",
        "kind = \"binary_outcome\"\nend_timestamp = \"12345\"",
    );
    let p =
        ProfileBacktest::from_toml_str(&toml).unwrap().with_stand_in(vike_strategy_lab::stand_in);
    let symbols = vec!["btc-updown-5m-1775001600#0".to_string()];
    let (_, end) =
        resolution_build(p.exchange.resolution.as_ref().unwrap(), None, &symbols).unwrap();
    assert_eq!(end, Some(12_345));
}

// --- the opt-in `[risk]` section (runprofile-wiring-step2) --------------------------------

/// Absent `[risk]` must parse to `None` — the byte-identical-default claim: nothing in
/// `BAR_TOML`/`TICK_TOML` sets it, so every profile written before this field existed keeps
/// parsing exactly as before.
#[test]
fn risk_is_absent_unless_configured() {
    let p = ProfileBacktest::from_toml_str(BAR_TOML)
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    assert!(p.risk.limits().is_none());
    let p = ProfileBacktest::from_toml_str(TICK_TOML)
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    assert!(p.risk.limits().is_none());
}

/// A `[risk]` section parses into the SAME `vike_model::ProfileRisk` fields paper/live use, and
/// `ProfileRisk::to_risk_limits` maps them onto the real `RiskLimits` the engine reads.
#[test]
fn risk_section_parses_into_profile_risk() {
    let toml = BAR_TOML.replace(
        "# engine",
        "# engine\n\n[risk]\norder_value_max = 250000.0\nleverage_max = 2.0\n\
             order_units_min = 0.001",
    );
    let p =
        ProfileBacktest::from_toml_str(&toml).unwrap().with_stand_in(vike_strategy_lab::stand_in);
    let risk = p.risk.limits().expect("`[risk]` configured");
    assert_eq!(risk.order_value_max, Some(250_000.0));
    assert_eq!(risk.leverage_max, Some(2.0));
    assert_eq!(risk.order_units_min, Some(0.001));

    let limits = risk.to_risk_limits();
    assert_eq!(limits.max_notional_per_order, Some(250_000.0));
    assert_eq!(limits.max_leverage, Some(2.0));
    // A backtest `[risk] leverage_max` arms the SAME buying-power check paper/live arm
    // (issue #822): 2x ⇒ 50% initial margin. `OrderBrokerSimulator::build_risk_gate` already maps its own
    // `StrategyEngineConfig::leverage` this way, so the two edges now agree on what "2x" means.
    assert_eq!(limits.initial_margin_requirement, Some(0.5));
    assert_eq!(limits.min_qty, Some(0.001));
}

/// A typo'd `[risk]` key must fail the profile — `ProfileRisk` carries its own
/// `deny_unknown_fields`, so the nested-denial policy applies inside `[risk]` too, exactly as
/// it does for `vike-core`'s `ProfileRun`.
#[test]
fn unknown_risk_key_is_rejected() {
    let toml = BAR_TOML.replace("# engine", "# engine\n\n[risk]\nmax_levarage = 10.0");
    refused_at_load(&toml, HarnessError::Parse, &[]);
}

/// `risk.orders_per_window_max` is a wall-clock throttle the sim gate always disarms
/// (`OrderBrokerSimulator::build_risk_gate`) — REJECTED at load rather than silently ignored, the
/// documented divergence this wiring step must surface loudly instead of papering over.
#[test]
fn risk_orders_per_window_max_is_rejected_at_load() {
    let toml = BAR_TOML.replace(
        "# engine",
        "# engine\n\n[risk]\norders_per_window_max = 5\norders_window_ms = 1000",
    );
    refused_at_load(&toml, HarnessError::Validation, &["orders_per_window_max", "wall-clock"]);
}

/// The account rules of `[risk]` (`vike_model::AccountRules`) run in the live core's drain; the simulator, every
/// backtest's engine, runs none, so each key is refused at load by its catalog id, naming the key, never run without
/// (the owner's «ok» of 2026-12-18, В17).
#[test]
fn an_account_rule_is_refused_on_the_simulator() {
    for key in
        ["open_risk_percent_max = 6", "drawdown_size_cut = 2", "drawdown_size_percent_min = 25"]
    {
        let toml = BAR_TOML.replace("# engine", &format!("# engine\n\n[risk]\n{key}"));
        let name = key.split(' ').next().unwrap_or_default();
        refused_at_load(&toml, HarnessError::Validation, &[name, "account rule"]);
    }
}

/// The rejection fires from the TICK lane too — the throttle is meaningless in sim time
/// regardless of bar/tick mode.
#[test]
fn risk_orders_per_window_max_is_rejected_on_the_tick_lane_too() {
    let toml = TICK_TOML.replace(
        "snap_to_properties = true",
        "snap_to_properties = true\n\n[risk]\norders_per_window_max = 1\norders_window_ms = 1000",
    );
    refused_at_load(&toml, HarnessError::Validation, &[]);
}

/// Every OTHER `risk.*` limit is unaffected by the `orders_per_window_max` gate — a profile
/// setting only operator-budget fields (no throttle) parses and validates cleanly.
#[test]
fn risk_without_orders_per_window_max_is_accepted() {
    let toml = BAR_TOML.replace(
        "# engine",
        "# engine\n\n[risk]\norder_value_max = 1000.0\nposition_value_max = 5000.0",
    );
    let p = ProfileBacktest::from_toml_str(&toml)
        .expect("no throttle set -> accepted")
        .with_stand_in(vike_strategy_lab::stand_in);
    assert_eq!(p.risk.limits().unwrap().order_value_max, Some(1000.0));
}

// --- The trading names (step 2): every old key refused, a saved run's text moved -------------

/// **Every key the trading names renamed is refused BY NAME** in a backtest profile (`[risk]`,
/// `[account]`, `[exchange.resolution]`, `[report]`), with the new key and its number, moved where the scale
/// changed; the old key is never read.
#[test]
fn every_renamed_key_is_refused_naming_the_new_key_and_its_number() {
    let risk = |line: &str| BAR_TOML.replace("# engine", &format!("# engine\n[risk]\n{line}"));
    for (toml, says) in [
        (
            BAR_TOML.replace("initial_capital = 100000.0", "cash = 100000.0"),
            "`account.initial_capital = 100000`",
        ),
        (risk("max_notional_per_order = 100.0"), "`risk.order_value_max = 100`"),
        (risk("min_notional = 5.0"), "`risk.order_value_min = 5`"),
        (risk("min_qty = 0.5"), "`risk.order_units_min = 0.5`"),
        (risk("max_total_exposure = 500.0"), "`risk.position_value_max = 500`"),
        (risk("max_leverage = 5.0"), "`risk.leverage_max = 5`"),
        (risk("max_orders_per_window = 20"), "`risk.orders_per_window_max = 20`"),
        (risk("window_ms = 1000"), "`risk.orders_window_ms = 1000`"),
        (risk("max_mount_leverage = 3.0"), "`risk.mount_leverage_max = 3`"),
        (risk("max_open_positions = 10"), "`risk.open_positions_max = 10`"),
        (risk("max_open_long = 6"), "`risk.open_long_max = 6`"),
        (risk("max_open_short = 4"), "`risk.open_short_max = 4`"),
        (
            risk("required_free_buying_power_percent = 0.05"),
            "`risk.equity_reserve_percent = 5` (a percent now: the old fraction × 100)",
        ),
        (
            CROSS_VENUE_TOML.replace(
                "kind = \"binary_outcome\"",
                "kind = \"binary_outcome\"\nwindow_secs = 300",
            ),
            "`exchange.resolution.window_ms = 300000` (milliseconds now: the old seconds × 1000)",
        ),
        (
            BAR_TOML.replace("# engine", "# engine\n[report]\nclosed_trades = false"),
            "`report.closed_trades_statistics = false`",
        ),
    ] {
        refused_at_load(&toml, HarnessError::Validation, &["is no longer read", says]);
    }
}

/// **Every renamed `[risk]` key names a key of THIS table**: `vike_model::PROFILE_KEY_RENAMES` holds
/// the backtest's own four beside the live table's, and each new spelling is one `ProfileBacktestRisk`
/// reads (serde's own field list), each old one none, so a refused key always names a key that loads.
#[test]
fn every_renamed_risk_key_is_a_key_of_the_backtests_risk_table() {
    let keys =
        vike_utility::serde_fields::declared_fields::<crate::run::profile::ProfileBacktestRisk>();
    let renamed: Vec<_> =
        vike_model::PROFILE_KEY_RENAMES.iter().filter(|r| r.new.starts_with("risk.")).collect();
    assert!(renamed.len() >= 12, "{renamed:?}");
    for rename in renamed {
        let (old, new) = (&rename.old["risk.".len()..], &rename.new["risk.".len()..]);
        assert!(keys.contains(&new), "{new} is a backtest [risk] key: {keys:?}");
        assert!(!keys.contains(&old), "{old} is no backtest [risk] key any more");
    }
}

/// **The scale-changing `[exchange.resolution] window_ms` settles at the very instant the old
/// seconds did**: the old law was `(sts + window_secs) × 1000`, and the old number moved by the
/// rename's own conversion (`vike_model::ProfileKeyRename::new_value`) gives the same resolution end
/// and the same first paid millisecond.
#[test]
fn a_moved_window_settles_at_the_instant_the_old_seconds_did() {
    let rename = vike_model::ProfileKeyRename::of("exchange.resolution.window_secs").unwrap();
    let sts: i64 = 1_775_001_600;
    for old_secs in [300_i64, 600, 3600] {
        let window_ms = rename.new_value(&old_secs.to_string()).expect("a number moves");
        let toml = CROSS_VENUE_TOML.replace(
            "kind = \"binary_outcome\"",
            &format!("kind = \"binary_outcome\"\nwindow_ms = {window_ms}"),
        );
        let p = ProfileBacktest::from_toml_str(&toml)
            .unwrap()
            .with_stand_in(vike_strategy_lab::stand_in);
        let symbols: Vec<String> = p.data.resolved_series().into_iter().map(|s| s.symbol).collect();
        let (src, end_timestamp) =
            resolution_build(p.exchange.resolution.as_ref().unwrap(), None, &symbols).unwrap();
        let old_instant = (sts + old_secs) * 1000;
        assert_eq!(end_timestamp, Some(old_instant), "{old_secs} s");
        assert_eq!(src("btc-updown-5m-1775001600#0", old_instant - 1), None, "{old_secs} s");
        assert_eq!(src("btc-updown-5m-1775001600#0", old_instant), Some(1.0), "{old_secs} s");
    }
}

/// **A SAVED run's profile with the old keys is moved, never refused** (`renamed_profile_text`, what
/// the curve rebuild reads it through), and loads as the profile written in the new keys; the same
/// old text is refused as a NEW run. A text with no old key is handed back untouched.
#[test]
fn a_saved_runs_old_keys_are_moved_and_a_new_run_of_them_is_refused() {
    let old_risk = "# engine\n[risk]\nmax_notional_per_order = 2500.0\n\
                    required_free_buying_power_percent = 0.07\nmax_leverage = 3.0";
    let old = BAR_TOML.replace("initial_capital = 100000.0", "cash = 100000.0");
    let old = old.replace("# engine", &format!("{old_risk}\n[report]\nclosed_trades = false"));
    let new_risk = "# engine\n[risk]\norder_value_max = 2500.0\n\
                    equity_reserve_percent = 7\nleverage_max = 3.0";
    let new = BAR_TOML
        .replace("# engine", &format!("{new_risk}\n[report]\nclosed_trades_statistics = false"));
    refused_at_load(&old, HarnessError::Validation, &["is no longer read"]);
    let moved = renamed_profile_text(&old);
    assert!(matches!(moved, std::borrow::Cow::Owned(_)), "the old keys were moved");
    let moved = ProfileBacktest::from_toml_str(&moved).expect("the moved text loads");
    let want = ProfileBacktest::from_toml_str(&new).expect("the new keys load");
    assert_eq!(moved.account.initial_capital, want.account.initial_capital);
    assert_eq!(moved.risk, want.risk);
    let block = |p: &ProfileBacktest| p.report.closed_trades_statistics;
    assert_eq!(
        (block(&moved), block(&want)),
        (false, false),
        "the block's switch moved, its value kept"
    );
    assert!(matches!(renamed_profile_text(&new), std::borrow::Cow::Borrowed(_)));
}
