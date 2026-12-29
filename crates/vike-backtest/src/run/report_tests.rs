use super::*;
use vike_analytics::results::{DAILY_PERIODS_PER_YEAR, DEFAULT_PERIODS_PER_YEAR};

/// Build a minimal BAR profile at `interval`. Only the two fields `periods_per_year` reads
/// are meaningful; the rest is the smallest thing that parses.
fn bar_profile(interval: &str) -> ProfileBacktest {
    let toml = format!(
        r#"
name = "ppy"
[data]
kind = "bar"
interval = "{interval}"
from = "0"
to = "1"
venue = "binance"
symbols = ["BTCUSDT"]
[account]
initial_capital = 1000.0
[strategy]
file = "trend/buy_hold.rs"
"#
    );
    toml::from_str(&toml).expect("fixture profile must parse")
}

/// The anchor does not move: a daily run reports exactly what it always did.
#[test]
fn a_daily_bar_profile_still_returns_the_daily_constant_exactly() {
    assert_eq!(
        periods_per_year(&bar_profile("1d")).to_bits(),
        DAILY_PERIODS_PER_YEAR.to_bits(),
        "the 1d anchor must be bit-identical to its pre-fix value"
    );
}

/// The bug this function exists to prevent: an intraday interval annualized as though daily.
#[test]
fn intraday_intervals_scale_off_the_daily_anchor_instead_of_collapsing_onto_it() {
    // 1440 one-minute bars per day, 24 one-hour bars per day.
    assert_eq!(periods_per_year(&bar_profile("1m")), 252.0 * 1440.0);
    assert_eq!(periods_per_year(&bar_profile("1h")), 252.0 * 24.0);
    assert_eq!(periods_per_year(&bar_profile("5m")), 252.0 * 288.0);

    // The regression itself: 1m must NOT equal the daily constant.
    assert_ne!(
        periods_per_year(&bar_profile("1m")),
        DAILY_PERIODS_PER_YEAR,
        "a 1m run annualized at 252 understates Sharpe by sqrt(1440)"
    );
}

/// Sharpe scales by sqrt(periods_per_year), so this pins the SIZE of the correction the fix
/// applies — the number quoted in the doc comment above.
#[test]
fn the_one_minute_correction_is_sqrt_1440() {
    let ratio = periods_per_year(&bar_profile("1m")) / DAILY_PERIODS_PER_YEAR;
    assert_eq!(ratio, 1440.0);
    assert!(
        (ratio.sqrt() - 37.947).abs() < 0.001,
        "sharpe was understated by ~37.9x, got {}",
        ratio.sqrt()
    );
}

/// Longer-than-daily intervals scale DOWN off the same anchor — the arithmetic is not
/// intraday-only.
#[test]
fn a_weekly_interval_scales_down_off_the_same_anchor() {
    assert_eq!(periods_per_year(&bar_profile("7d")), 252.0 / 7.0);
}

/// An unparseable interval must fall back, never fabricate a scale from a bad parse.
#[test]
fn an_unparseable_interval_falls_back_rather_than_fabricating_a_scale() {
    for bad in ["", "m", "1x", "xm", "-1m"] {
        assert_eq!(
            periods_per_year(&bar_profile(bad)),
            DEFAULT_PERIODS_PER_YEAR,
            "interval {bad:?} must fall back"
        );
    }
}

// --- the realism stamp ---------------------------------------------------------------------

/// Parse a profile from a body appended after `[account]`: account keys, then whole tables.
fn profile_with_engine(extra: &str) -> ProfileBacktest {
    let toml = format!(
        r#"
name = "realism"
[data]
kind = "bar"
interval = "1d"
from = "0"
to = "1"
venue = "binance"
symbols = ["BTCUSDT"]
[account]
initial_capital = 1000.0
{extra}
[strategy]
file = "trend/buy_hold.rs"
"#
    );
    toml::from_str(&toml).expect("fixture profile must parse")
}

/// Parse a profile whose `[strategy.params]` holds `params`.
fn profile_with_params(params: &str) -> ProfileBacktest {
    let toml = format!(
        r#"
name = "realism"
[data]
kind = "bar"
interval = "1d"
from = "0"
to = "1"
venue = "binance"
symbols = ["BTCUSDT"]
[account]
initial_capital = 1000.0
[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
{params}
"#
    );
    toml::from_str(&toml).expect("fixture profile must parse")
}

/// The words of one stamp: `(fees, slippage, funding)`.
fn words(s: &RealismStamp) -> (&str, &str, &str) {
    let c = s.charged.as_ref().expect("every stamp this producer writes carries its words");
    (c.commissions.as_str(), c.slippage.as_str(), c.funding.as_str())
}

/// ⚠ **THE DEFECT, as a test.** A profile that names no cost and a strategy that states none are charged
/// none (`crate::run::costs`; no kept list served, so no venue table: the owner's law of 2026-12-25), and the
/// stamp says so in words and in keys, recorded though the file never wrote them.
#[test]
fn a_profile_that_names_no_cost_is_stamped_free() {
    let s = realism_stamp(&profile_with_engine(""));
    assert_eq!(words(&s), ("none", "none", "not applicable"));
    assert_eq!(
        s.charged_nothing.as_deref(),
        Some("every fill was free: commissions none, slippage none")
    );
    assert_eq!(s.digest(), "commissions: none; slippage: none; funding: not applicable");
    assert_eq!(s.get("strategy.params.commission"), Some("none"));
    assert_eq!(s.get("strategy.params.slippage"), Some("none"));
    assert_eq!(s.get("risk.margin_call"), Some("(absent)"));
    assert_eq!(s.get("report.whole_entry_commission"), Some("false"));
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(json["frictionless"], "every fill was free: commissions none, slippage none");
    assert_eq!(json["charged"]["commissions"], "none");
}

/// A commission param is said in its unit (the kind its table names), and whose.
#[test]
fn a_commission_param_is_stamped_in_its_unit() {
    for (params, said) in [
        ("commission = { percent = 0.05 }", "0.05% of the fill's value (strategy.params)"),
        ("commission = { per_order = 1.5 }", "1.5 per order (strategy.params)"),
        ("commission = { per_contract = 0.005 }", "0.005 per contract (strategy.params)"),
        (
            "commission = { probability_scaled = 0.072 }",
            "0.072 x p(1-p) a share, taker (strategy.params)",
        ),
    ] {
        let s = realism_stamp(&profile_with_params(params));
        assert_eq!(words(&s).0, said, "{params}");
        assert_eq!(s.charged_nothing, None, "{params}");
    }
}

/// Any ONE armed cost channel ends the charged-nothing reason, and the slippage term names it.
#[test]
fn any_one_armed_cost_channel_ends_the_charged_nothing_reason() {
    let slipped = realism_stamp(&profile_with_params("slippage = { percent = 0.01 }"));
    assert_eq!(words(&slipped).1, "0.01% of the price a fill (strategy.params)");
    assert_eq!(slipped.charged_nothing, None);
    assert_eq!(slipped.get("strategy.params.slippage"), Some("0.01% of the price a fill"));
    let ticked = realism_stamp(&profile_with_params("slippage = { ticks = 2, tick_size = 0.5 }"));
    assert_eq!(words(&ticked).1, "2 ticks of 0.5 a fill (strategy.params)");
    assert_eq!(ticked.charged_nothing, None);
    // A zero amount charges nothing: the run stays free.
    for none in [
        "slippage = { percent = 0 }",
        "slippage = { ticks = 0, tick_size = 0.01 }",
        "commission = { per_order = 0 }",
    ] {
        let s = realism_stamp(&profile_with_params(none));
        assert_eq!((words(&s).0, words(&s).1), ("none", "none"), "{none}");
        assert!(s.charged_nothing.is_some(), "{none}");
    }
    let costed = realism_stamp(&profile_with_params("commission = { percent = 0.04 }"));
    assert_eq!(costed.charged_nothing, None);
}

/// Funding in words: `not applicable` for a spot pair, `charged` for a perpetual that says `true`, `no
/// funding history` when the RUN reported the store held none, `off` when the profile did not turn it
/// on (absent is off since 2026-11-21) or turned it off.
#[test]
fn the_funding_term_says_what_the_run_did() {
    let perp = |extra: &str| -> ProfileBacktest {
        toml::from_str(&format!(
            "name = \"f\"\n[data]\nkind = \"bar\"\ninterval = \"1h\"\nfrom = \"0\"\nto = \"1\"\n\
             venue = \"bybit\"\nsymbols = [\"BTCUSDT.P\"]\n[account]\ninitial_capital = 1000.0\n{extra}\n\
             [strategy]\nfile = \"trend/buy_hold.rs\"\n"
        ))
        .expect("fixture profile must parse")
    };
    let absent = perp("");
    assert_eq!(words(&realism_stamp(&absent)).2, "off (run.attach_funding absent)");
    let p = perp("[run]\nattach_funding = true");
    assert_eq!(words(&realism_stamp(&p)), ("none", "none", "charged"));
    let missing = TradingRecord {
        data_warnings: vec![vike_analytics::record::DataWarning::words_only(format!(
            "BTCUSDT.P: a perpetual, and {} for it in this window, so this report charged it NO \
             FUNDING",
            super::super::NO_FUNDING_HISTORY
        ))],
        ..TradingRecord::default()
    };
    assert_eq!(words(&realism_stamp_of_run(&p, &missing)).2, "no funding history (BTCUSDT.P)");
    assert_eq!(words(&realism_stamp_of_run(&p, &TradingRecord::default())).2, "charged");
    let off = perp("[run]\nattach_funding = false");
    assert_eq!(words(&realism_stamp(&off)).2, "off (run.attach_funding = false)");
}

/// **A run's report is stamped with the profile's name, the run's realism stamp and its strategy
/// file**, whatever name the report came with: the shared unstamped one (`None`) and a named one end
/// the same, and the stamp is the RUN's (its funding term reads the run's warnings).
#[test]
fn a_run_report_takes_the_profiles_name_the_runs_stamp_and_its_strategy_file() {
    let p = bar_profile("1h");
    let run = TradingRecord::default();
    let report = |name: Option<String>| {
        stamp_run_report(&p, &run, TradingResults::from_record(name, &run, periods_per_year(&p)))
    };
    let stamped = report(None);
    assert_eq!(stamped.name.as_deref(), Some("ppy"));
    assert_eq!(stamped.realism, Some(realism_stamp_of_run(&p, &run)));
    assert_eq!(stamped.strategy_file, "trend/buy_hold.rs");
    assert_eq!(
        (stamped.strategy_sha256.as_str(), stamped.strategy_sdk),
        ("", None),
        "no door read it"
    );
    let renamed = report(Some("another".into()));
    assert_eq!(renamed.name, stamped.name, "the profile's name wins");
}

/// **A report lists its first `vike_runs::MAX_TRADES` closed rows and says how many there were** (decision 0078's
/// amendment of 2026-12-18): two rows past the bound are cut off the list's END, `trades_of` names every row, and the
/// statistics are the run's over all of them, untouched; a list at the bound stays whole and names nothing. A list the
/// profile keeps (`[report] closed_trades_list = true`); one it does not is the next test's.
#[test]
fn a_report_lists_its_first_closed_rows_and_says_how_many_there_were() {
    use vike_trade_ledger::{TradeClosedEntry, TradeClosedMetrics, TradeClosedStatistics};
    let mut p = bar_profile("1h");
    p.report.closed_trades_list = true;
    let run = TradingRecord::default();
    let closed = |rows: usize| {
        let all = TradeClosedStatistics { trades: rows, net_profit: 12.5, ..Default::default() };
        let row = |k: usize| TradeClosedEntry { exit_timestamp: k as i64, ..Default::default() };
        TradeClosedMetrics { all, trades: (0..rows).map(row).collect(), ..Default::default() }
    };
    let stamped = |rows: usize| {
        let mut report = TradingResults::from_record(None, &run, periods_per_year(&p));
        report.closed_trades = Some(closed(rows));
        stamp_run_report(&p, &run, report).closed_trades.expect("the block")
    };
    let cut = stamped(vike_runs::MAX_TRADES + 2);
    assert_eq!(cut.trades.len(), vike_runs::MAX_TRADES);
    assert_eq!(cut.trades.last().map(|r| r.exit_timestamp), Some(vike_runs::MAX_TRADES as i64 - 1));
    assert_eq!(cut.trades_of, Some(vike_runs::MAX_TRADES + 2));
    assert_eq!(cut.all, closed(vike_runs::MAX_TRADES + 2).all, "the statistics are over every row");
    let whole = stamped(vike_runs::MAX_TRADES);
    assert_eq!((whole.trades.len(), whole.trades_of), (vike_runs::MAX_TRADES, None));
    let json = serde_json::to_value(&whole).expect("the block writes");
    assert!(json.get("trades_of").is_none(), "a whole list names nothing: {}", json["all"]);
}

/// **By default a report lists NO closed row and says how many there were** (the owner's word of 2026-12-28, decision
/// 0078's amendment of that day): a profile that does not write `[report] closed_trades_list = true` keeps no list,
/// `trades_of` names every row the run closed, and every statistic of the block is the run's over all of them.
#[test]
fn a_report_lists_no_closed_row_unless_the_profile_keeps_the_list() {
    use vike_trade_ledger::{TradeClosedEntry, TradeClosedMetrics, TradeClosedStatistics};
    let p = bar_profile("1h");
    assert!(!p.report.closed_trades_list, "no profile keeps the list unless it says so");
    let run = TradingRecord::default();
    let all = TradeClosedStatistics { trades: 3, net_profit: 12.5, ..Default::default() };
    let rows = vec![TradeClosedEntry::default(); 3];
    let closed = TradeClosedMetrics { all: all.clone(), trades: rows, ..Default::default() };
    let mut report = TradingResults::from_record(None, &run, periods_per_year(&p));
    report.closed_trades = Some(closed);
    let stamped = stamp_run_report(&p, &run, report).closed_trades.expect("the block");
    assert!(stamped.trades.is_empty(), "no row is listed");
    assert_eq!(stamped.trades_of, Some(3), "and every row is counted");
    assert_eq!(stamped.all, all, "the statistics are over every row");
    let stamp = realism_stamp(&p);
    assert_eq!(stamp.get("report.closed_trades_list"), Some("false"));
}

/// ⚠ **A sub-basis-point rate must not render as free.** A fixed `{:.4}` would print a 0.2bp
/// commission as `0.0000`, which is exactly the conflation the stamp exists to prevent.
#[test]
fn a_sub_basis_point_rate_survives_the_rendering() {
    let s = realism_stamp(&profile_with_params("commission = { percent = 0.002 }"));
    assert_eq!(s.get("strategy.params.commission"), Some("0.002% of the fill's value"));
    assert_eq!(s.charged_nothing, None);
}

/// The comparability question the stamp exists for: two runs whose only difference is the commission
/// diverge on exactly that key, by the TOML path an operator would edit.
#[test]
fn two_runs_differing_only_in_commission_diverge_on_exactly_that_key() {
    let free = realism_stamp(&profile_with_engine(""));
    let costed = realism_stamp(&profile_with_params("commission = { percent = 0.04 }"));

    let d = free.divergence(&costed);
    assert_eq!(d.len(), 1, "expected one divergence, got {d:?}");
    assert_eq!(d[0].key, "strategy.params.commission");
}

/// An absent optional records as `-`, never as `0`. `RealismStamp` compares values as strings,
/// so a zero would make "this knob was off" and "this knob was set to zero" one answer.
#[test]
fn an_absent_optional_records_as_a_dash_rather_than_a_zero() {
    let s = realism_stamp(&profile_with_engine(""));
    assert_eq!(s.get("exchange.volume_limit"), Some("-"));
    assert_eq!(s.get("risk.max_leverage"), Some("-"));
    assert_eq!(s.get("data.warmup"), Some("-"));
    assert_eq!(s.get("data.detail_interval"), Some("-"));

    let set = realism_stamp(&profile_with_engine("[exchange]\nvolume_limit = 0.0"));
    assert_eq!(
        set.get("exchange.volume_limit"),
        Some("0"),
        "a volume_limit of ZERO is a real (and drastic) setting and must not read as unset"
    );
}

/// Batch A's two `[data]` keys and the resolved universe are on the stamp: a run priced
/// identically over a different tape, or with a different warm-up, is not a comparable result.
#[test]
fn the_data_keys_that_change_the_fills_are_on_the_stamp() {
    let s = realism_stamp(&profile_with_engine(""));
    assert_eq!(s.get("data.kind"), Some("bar"));
    assert_eq!(s.get("data.interval"), Some("1d"));
    assert_eq!(s.get("data.series"), Some("binance:BTCUSDT"));
}

/// Every key the stamp owes, as its dotted path: each key the `[account]`, `[exchange]`, `[run]` and `[report]`
/// tables declare, and of `[risk]` the backtest's own keys and `leverage_max` (the other gate keys are
/// ceilings, which the stamp leaves out: `realism_stamp`'s doc). Serde's own field lists, so a key added to a
/// section owes its line here.
fn declared_engine_fields() -> Vec<String> {
    use crate::run::profile::{
        ProfileAccount, ProfileBacktestRisk, ProfileBacktestRun, ProfileReport,
    };
    use vike_model::ProfileExchange;
    use vike_utility::serde_fields::declared_fields;
    let gate = vike_model::ProfileRisk::keys();
    let of = |section: &str, fields: &[&str]| -> Vec<String> {
        fields
            .iter()
            .filter(|field| section != "risk" || **field == "leverage_max" || !gate.contains(field))
            .map(|field| format!("{section}.{field}"))
            .collect()
    };
    [
        of("account", declared_fields::<ProfileAccount>()),
        of("exchange", declared_fields::<ProfileExchange>()),
        of("run", declared_fields::<ProfileBacktestRun>()),
        of("report", declared_fields::<ProfileReport>()),
        of("risk", declared_fields::<ProfileBacktestRisk>()),
    ]
    .concat()
}

/// ⚠ **Every key the run sections declare owes exactly one `<section>.<field>` key** — the assertion
/// the first version of this test claimed to make and could not.
///
/// That version pinned `s.values.len()` against a literal `41`, under the doc "a knob added to
/// a section and not to `realism_stamp` reddens here with the instruction rather than
/// silently going unrecorded". A length pin cannot see that direction: a field added with no
/// `put` leaves the length at 41 and the assert holds. It reddened only in the OPPOSITE case,
/// when somebody had already added the line — a change-detector sold as a completeness gate,
/// which is the class this tree corrects rather than tolerates. Deriving one side is the shape
/// that works here as elsewhere, so the field list comes from [`declared_engine_fields`] and
/// only the KEYS are local.
///
/// Why a BARE profile makes the check total, and why there is deliberately NO exemption table:
/// an absent `[engine.*]` sub-table stamps as `(absent)` rather than being skipped (the
/// argument is at `realism_stamp`'s opt-in sub-tables), so a struct-typed field owes a key
/// here exactly as a scalar one does. A field this test cannot find is therefore a cost knob no
/// operator can compare — the defect, not an exception to it.
///
/// ⚠ It found one the moment it was written. `run.decide` was declared, resolved, implied
/// `cash_gate` and disabled the granular sub-bar lane, and reached no stamp.
#[test]
fn a_bare_profile_stamps_every_declared_engine_field() {
    let s = realism_stamp(&profile_with_engine(""));
    let fields = declared_engine_fields();
    // A FLOOR, not a pin: a scan that silently returned nothing would make the loop below
    // vacuous and this test green. The sections declared 41 keys when this was written
    // and fields are only ever added, so a handful means the scan broke rather than the struct
    // shrinking.
    assert!(fields.len() > 30, "the scan found only {} fields — it is broken", fields.len());
    for field in fields {
        // The stamp keeps the key it had before the trading names renamed the profile's.
        let key = match field.as_str() {
            "account.initial_capital" => "account.cash".to_string(),
            "risk.leverage_max" => "risk.max_leverage".to_string(),
            "risk.mount_leverage_max" => "risk.max_mount_leverage".to_string(),
            "risk.open_positions_max" => "risk.max_open_positions".to_string(),
            "risk.open_long_max" => "risk.max_open_long".to_string(),
            "risk.open_short_max" => "risk.max_open_short".to_string(),
            _ => field.clone(),
        };
        assert!(
            s.get(&key).is_some(),
            "the profile key `{field}` is declared and `realism_stamp` records no {key:?}. Add a \
                 `put({key:?}, …)` line beside the knobs it belongs with; if it genuinely prices \
                 nothing, argue that at `realism_stamp`'s \"What it deliberately does NOT record\" \
                 section first. A knob missing from the stamp is a cost model nobody can \
                 compare.\nkeys: {:?}",
            s.values.keys().collect::<Vec<_>>()
        );
    }
}

/// **A result says which KIND of run made it** (the vector door's decision 5): every stamp carries `run.engine` as
/// the resolved word, `events` for a profile that states none, so a vector result is labelled wherever its stamp is
/// read and two runs of one profile in the two engines differ on exactly this key.
#[test]
fn every_stamp_names_the_run_engine() {
    use vike_analytics::realism::ENGINE_KEY;
    let events = realism_stamp(&profile_with_engine(""));
    let vector = realism_stamp(&profile_with_engine("[run]\nengine = \"vector\""));
    assert_eq!(events.get(ENGINE_KEY), Some("events"), "resolved, not `(absent)`");
    assert_eq!(vector.get(ENGINE_KEY), Some("vector"));
    let stated = realism_stamp(&profile_with_engine("[run]\nengine = \" Events \""));
    assert_eq!(stated.get(ENGINE_KEY), Some("events"), "resolved, not the text typed");
    let differing: Vec<String> = events.divergence(&vector).into_iter().map(|d| d.key).collect();
    assert_eq!(differing, [ENGINE_KEY], "the two runs differ on the engine alone");
}

/// ⚠ The key COUNT, kept as a change-detector and no longer sold as anything more. Two things
/// it still earns, neither of which the derived test above can see: the `data.*` half of the
/// stamp is a deliberately chosen SUBSET of `ProfileData` (the cost-relevant keys — the argument is
/// at `realism_stamp`'s `let d: &ProfileData` block), so nothing derives it; and a `put` whose key
/// DUPLICATES another is silently collapsed by `RealismStamp::new`'s `BTreeMap`, which shows up
/// here as a count that fell.
#[test]
fn a_bare_profile_stamps_a_pinned_key_count() {
    let s = realism_stamp(&profile_with_engine(""));
    assert_eq!(
        s.values.len(),
        55,
        "the stamp's key set changed. If you ADDED a section/`[data]` line, bump this \
             number; if you removed one, drop it. If the count FELL without a line being removed, \
             two `put` calls now share a key and the map collapsed them.\nkeys: {:?}",
        s.values.keys().collect::<Vec<_>>()
    );
}
