//! `config rename-keys`: the plan, its refusals, and the rename end to end through the one writer,
//! with the verdict each scale-changing key judges by held bit for bit across the move.

use std::collections::BTreeMap;

use vike_secrets::profile_store::{MountRow, ProfileKind, ProfileRow};

use super::*;
use crate::cmd::config::rename_symbol::tests::{journal_text, store, store_body};

fn row(section: &str, key: &str, value: &str) -> SettingRow {
    SettingRow { section: section.into(), key: key.into(), value: value.into() }
}

fn body(name: &str, rows: &[(&str, &str)]) -> ProfileRecord {
    ProfileRecord {
        row: ProfileRow { name: name.into(), kind: ProfileKind::Daemon, active: false, note: None },
        mounts: Vec::new(),
        params: BTreeMap::new(),
        settings: rows.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
        recorder: None,
    }
}

fn ctx<'a>(dir: &'a Path, state: &'a Path) -> settings_write::Context<'a> {
    settings_write::Context {
        settings_dir: Some(dir),
        state_dir: Some(state),
        now_ms: 1_797_000_000_000,
        surface: BIN,
    }
}

/// The rows the CI box's daemon body carries in the old words (`risk.max_notional_per_order`,
/// `risk.max_total_exposure`), plus every other renamed run-part key at a number whose double is not
/// exact (`0.07`), so the move is the TEXT's.
const OLD_RUN_PART: &[(&str, &str)] = &[
    ("daemon.summary_ms", "60000"),
    ("risk.max_notional_per_order", "100000.0"),
    ("risk.max_total_exposure", "1000000.0"),
    ("risk.max_leverage", "5.0"),
    ("risk.max_orders_per_window", "20"),
    ("risk.window_ms", "1000"),
    ("risk.required_free_buying_power_percent", "0.07"),
    ("guards.max_drawdown", "0.25"),
];

#[test]
fn the_parser_takes_yes_and_nothing_else() {
    let parsed = |argv: &[&str]| parse(argv.iter().map(|s| (*s).to_string()));
    assert!(!parsed(&[]).unwrap().yes, "a dry run by default");
    assert!(parsed(&["--yes"]).unwrap().yes);
    assert!(parsed(&["--force"]).is_err());
}

/// **The plan names every old row, policy first, each with its new key and number**: a `policy` row
/// keeps its number, a scaled run-part row is moved in its text, an unscaled one keeps its text.
#[test]
fn the_plan_moves_every_old_row_and_only_those() {
    let settings = [
        row("policy", "leverage_max", "3.0"),
        row("policy", "max_notional_per_order", "250.0"),
        row("policy", "max_mount_loss", "100.0"),
        row("config", "journal_dir", "\"/srv/journal\""),
    ];
    let moves = plan(&settings, &[body("tradehub", OLD_RUN_PART)]).unwrap();
    let got: Vec<(String, String, String)> = moves
        .iter()
        .map(|m| (m.first().0.to_string(), m.new.clone(), m.new_value.clone()))
        .collect();
    let want = [
        ("policy.max_notional_per_order", "policy.order_value_max", "250.0"),
        ("policy.max_mount_loss", "policy.mount_loss_max", "100.0"),
        ("guards.max_drawdown", "guards.drawdown_percent_max", "25"),
        ("risk.max_leverage", "risk.leverage_max", "5.0"),
        ("risk.max_notional_per_order", "risk.order_value_max", "100000.0"),
        ("risk.max_orders_per_window", "risk.orders_per_window_max", "20"),
        ("risk.max_total_exposure", "risk.position_value_max", "1000000.0"),
        ("risk.required_free_buying_power_percent", "risk.equity_reserve_percent", "7"),
        ("risk.window_ms", "risk.orders_window_ms", "1000"),
    ];
    let want: Vec<(String, String, String)> =
        want.iter().map(|(a, b, c)| ((*a).into(), (*b).into(), (*c).into())).collect();
    assert_eq!(got, want);
    assert!(plan(&[row("policy", "order_value_max", "1.0")], &[]).unwrap().is_empty());
}

/// A row under BOTH names, and a scaled number that is no plain decimal, refuse the whole plan.
#[test]
fn the_plan_refuses_two_names_and_a_number_it_cannot_move() {
    let both =
        [row("policy", "max_sizing_equity", "1.0"), row("policy", "sizing_equity_max", "2.0")];
    let why = plan(&both, &[]).unwrap_err().to_string();
    assert!(
        why.contains("`policy.max_sizing_equity` and `policy.sizing_equity_max` are BOTH"),
        "{why}"
    );
    let twice = body("x", &[("risk.max_leverage", "2.0"), ("risk.leverage_max", "3.0")]);
    assert!(plan(&[], &[twice]).unwrap_err().to_string().contains("BOTH"));
    let text = body("x", &[("guards.max_drawdown", "\"a quarter\"")]);
    let why = plan(&[], &[text]).unwrap_err().to_string();
    assert!(why.contains("no plain decimal number"), "{why}");
}

/// **A mount's cost params move to the one-table form** (step 2b's grammar, section C), the amount's
/// text kept: a unit becomes the table's one key, no unit is `percent` (as the Studio always wrote
/// it), ticks take their tick price; a cost already a table moves nothing; and a cost whose meaning
/// is its strategy file's (a unit with no amount, a bare `slippage`, ticks with no tick, an unknown
/// unit) is refused, never guessed.
#[test]
fn a_mounts_cost_params_move_to_one_table_each_or_are_refused() {
    let moved = |rows: &[(&str, &str)]| -> Result<Vec<(String, String)>, String> {
        let params: BTreeMap<&str, &str> = rows.iter().copied().collect();
        cost_moves("tradehub", 0, &params)
            .map(|ms| ms.into_iter().map(|m| (m.new, m.new_value)).collect())
            .map_err(|r| r.to_string())
    };
    let pair = |k: &str, v: &str| (k.to_string(), v.to_string());
    assert_eq!(
        moved(&[("commission", "0.05")]),
        Ok(vec![pair("commission", "{ percent = 0.05 }")])
    );
    assert_eq!(
        moved(&[("commission", "1.0"), ("commission_unit", "\"per_contract\"")]),
        Ok(vec![pair("commission", "{ per_contract = 1.0 }")])
    );
    assert_eq!(
        moved(&[("slippage", "0.05"), ("slippage_unit", "\"percent\"")]),
        Ok(vec![pair("slippage", "{ percent = 0.05 }")])
    );
    assert_eq!(
        moved(&[("slippage", "2.0"), ("slippage_tick", "0.5"), ("slippage_unit", "\"ticks\"")]),
        Ok(vec![pair("slippage", "{ tick_size = 0.5, ticks = 2.0 }")])
    );
    assert_eq!(moved(&[("commission", "{ percent = 0.05 }"), ("qty", "0.001")]), Ok(vec![]));
    for refused in [
        &[("commission_unit", "\"per_order\"")][..],
        &[("commission", "0.05"), ("commission_unit", "\"per_lot\"")][..],
        &[("slippage", "2.0")][..],
        &[("slippage", "2.0"), ("slippage_unit", "\"ticks\"")][..],
        &[("slippage_tick", "0.5")][..],
    ] {
        let why = moved(refused).expect_err("a cost the file's own decides is not guessed");
        assert!(why.contains("profile `tradehub` mount 0 stores"), "{why}");
    }
}

/// **End to end, through the one writer**: the dry run writes nothing, `--yes` moves every row, a
/// second run has nothing to do, the store loads with the ceiling under its new name, and the body
/// loads with every verdict input it had: the latch fraction and the buying-power haircut are the
/// old doubles BIT FOR BIT (`0.07` included, whose float product would not be), every unscaled
/// ceiling the same number.
#[test]
fn a_store_is_renamed_through_the_writer_and_every_verdict_holds() {
    let dir = store();
    let state = tempfile::tempdir().unwrap();
    let rows = StoredSettings {
        settings: vec![
            row("policy", "max_leverage", "3.0"),
            row("policy", "max_mount_leverage", "4.0"),
            row("policy", "max_notional_per_order", "250.0"),
        ],
        ..StoredSettings::default()
    };
    vike_secrets::plant_settings_rows(dir.path(), &rows).unwrap();
    let db = vike_secrets::db_path_in(dir.path());
    let mut held = body("tradehub", OLD_RUN_PART);
    let mut mount = MountRow::new(0, "bybit", "CryptoPerp");
    mount.symbol = Some("BTCUSDT".into());
    mount.interval = Some("1m".into());
    mount.strategy_file = Some("market_making/spread_maker.rs".into());
    held.mounts.push(mount);
    for (key, value) in [
        ("commission", "0.055"),
        ("commission_unit", "\"percent\""),
        ("qty", "0.001"),
        ("slippage", "2.0"),
        ("slippage_tick", "0.5"),
        ("slippage_unit", "\"ticks\""),
    ] {
        held.params.insert((0, key.to_string()), value.to_string());
    }
    store_body(dir.path(), &held);
    let ctx = ctx(dir.path(), state.path());

    let dry = execute(false, &ctx).unwrap();
    assert!(dry.contains("NOTHING WAS WRITTEN"), "{dry}");
    assert!(dry.contains("risk.equity_reserve_percent = 7  (× 100: a percent now)"), "{dry}");
    assert_eq!(vike_secrets::read_settings_in(dir.path()).unwrap().rows(), Some(&rows));

    let done = execute(true, &ctx).unwrap();
    assert!(done.starts_with("renamed 12 row(s):"), "{done}");
    assert_eq!(
        execute(true, &ctx).unwrap(),
        "nothing to rename: no stored row carries a retired name."
    );

    let vike_secrets::SettingsSource::Rows { rows: now, adopted } =
        vike_secrets::read_settings_in(dir.path()).unwrap()
    else {
        panic!("the store keeps its rows")
    };
    let mut settings = vike_config::Settings::default();
    vike_config::apply_rows(&mut settings, &now, adopted.as_ref());
    assert!(settings.seal_refusal.is_none() && settings.store_refusal.is_none());
    assert_eq!(settings.policy.order_value_max, Some(250.0));
    assert_eq!(settings.policy.mount_leverage_max, Some(4.0));
    assert_eq!(settings.policy.leverage_max, Some(3.0));

    let stored = read_profiles(&db).unwrap().by_name("tradehub").unwrap().clone();
    assert!(stored.settings.keys().all(|k| vike_model::ProfileKeyRename::of(k).is_none()));
    assert_eq!(stored.settings.get("daemon.summary_ms").map(String::as_str), Some("60000"));
    let params: Vec<(&str, &str)> =
        stored.params.iter().map(|((_, k), v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(
        params,
        [
            ("commission", "{ percent = 0.055 }"),
            ("qty", "0.001"),
            ("slippage", "{ tick_size = 0.5, ticks = 2.0 }"),
        ],
        "each cost is one table, the amounts as written, every other param untouched"
    );
    let run = vike_config::rows_to_run_profile(&stored).expect("the renamed body loads");
    let limits = run.risk.to_risk_limits();
    assert_eq!(limits.required_free_buying_power_percent.to_bits(), 0.07_f64.to_bits());
    assert_eq!(run.guards.drawdown_fraction_max().map(f64::to_bits), Some(0.25_f64.to_bits()));
    assert_eq!(limits.max_notional_per_order, Some(100_000.0));
    assert_eq!(limits.max_total_exposure, Some(1_000_000.0));
    assert_eq!(limits.max_leverage, Some(5.0));
    assert_eq!((limits.max_orders_per_window, limits.window_ms), (Some(20), 1000));
    let journal = journal_text(state.path());
    assert!(journal.contains("order_value_max") && journal.contains("equity_reserve_percent"));
}

/// A store that would not load even renamed (here: a row no key reads) is refused BEFORE any row is
/// removed, so no ceiling is lost to a write that cannot follow.
#[test]
fn a_store_that_would_not_load_renamed_is_left_untouched() {
    let dir = store();
    let state = tempfile::tempdir().unwrap();
    let rows = StoredSettings {
        settings: vec![
            row("policy", "max_notional_per_order", "250.0"),
            row("policy", "no_such_ceiling", "1.0"),
        ],
        ..StoredSettings::default()
    };
    vike_secrets::plant_settings_rows(dir.path(), &rows).unwrap();
    let e = execute(true, &ctx(dir.path(), state.path())).unwrap_err();
    assert!(e.message.contains("would still not load once renamed"), "{}", e.message);
    assert_eq!(vike_secrets::read_settings_in(dir.path()).unwrap().rows(), Some(&rows));
}
