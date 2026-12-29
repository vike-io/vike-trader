//! `run_backtest_over_bars` under `run.events`: on the core it is the bar door's run on the core of the same bars, a
//! window of them gives one record whether it is a view of the held series or a copy of its own, and `both` is refused
//! by the door that holds the bars.

use vike_analytics::record::DataWarning;
use vike_data::HistoryStoreMemory;
use vike_marketdata::BarSeriesShared;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::params::Params;
use vike_model::{SeriesOrigin, Venue};

use super::*;
use crate::run::data_notes::NoteBacktestEvents;

const SYMBOL: &str = "TESTUSDT";
const HOUR: i64 = 3_600_000;
/// 2020-01-01T00:00Z: the first bar.
const START: i64 = 1_577_836_800_000;
const BARS: i64 = 48;

/// [`BARS`] hourly bars of [`SYMBOL`] that rise, then fall back to where they started, in a store with no DataFusion
/// tree: a buy filled on the second bar ends a point down.
fn store() -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    let bars: Vec<Bar> = (0..BARS)
        .map(|i| {
            let close = 100.0 + (i.min(BARS - 1 - i) as f64);
            vike_marketdata::test_support::flat_bar_unit_volume(START + i * HOUR, close)
        })
        .collect();
    let hourly = BarInterval::Time { count: 1, unit: TimeUnit::Hour };
    let origin = SeriesOrigin::venue(Venue::User);
    store.append_bars(origin, SYMBOL, hourly, &bars, None).expect("the double stores bars");
    Arc::new(store)
}

/// `buy_hold` over the store's window under `run.events = "{events}"`, `tables` after it, built by both stand-ins.
fn profile(events: &str, tables: &str) -> ProfileBacktest {
    let text = format!(
        "[data]\nvenue = \"user\"\nsymbols = [\"{SYMBOL}\"]\nkind = \"bar\"\ninterval = \"1h\"\n\
         from = \"{START}\"\nto = \"{to}\"\n\n[account]\ninitial_capital = 1000.0\nmargin_mode = \"Cross\"\n\n\
         [run]\nevents = \"{events}\"\n\n[strategy]\nfile = \"trend/buy_hold.rs\"\n[strategy.params]\n\
         size = {{ order_units = 1.0 }}\nsymbol = \"{SYMBOL}\"\n\n{tables}",
        to = START + BARS * HOUR - 1,
    );
    ProfileBacktest::from_toml_str(&text)
        .expect("the profile loads")
        .with_stand_in(vike_strategy_lab::stand_in)
        .with_stand_in_core(buy_hold_on_core)
}

/// `trend/buy_hold.rs` built for the core, as a sandboxed child builds it.
fn buy_hold_on_core(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String> {
    Ok(Box::new(vike_strategy_lab::takers::buy_hold::BuyHold::from_params(params)))
}

/// **A run over held bars on the core is the bar door's run on the core**: the same profile's record, field for field,
/// from its bars as the door's own load reads them, handed in; and a window of them gives one record as a view of the
/// held series (copied once, to the core's buffer) and as a copy of its own.
#[test]
fn a_core_run_over_held_bars_is_the_bar_doors_run_on_the_core() {
    let store = store();
    let profile = profile("core", "");
    let alone = run_backtest(&profile, Arc::clone(&store)).expect("the bar door runs on the core");
    let unread = DataWarning::of(&NoteBacktestEvents::CoreForecastsUnread);
    assert!(alone.data_warnings.contains(&unread), "the bar door ran on the core");
    assert_ne!(alone.final_equity, 1000.0, "buy_hold traded: the runs below compare a trade");
    let (bars, funding, _) = load_profile_bars(&profile, &store, None, &mut Vec::new()).unwrap();
    let over = |bars: Vec<(String, BarSeriesShared)>| {
        run_backtest_over_bars(&profile, &store, bars, &funding, &[], &Arc::default(), true)
            .expect("a run over held bars runs")
    };
    let held = over(bars.iter().map(|(slot, b)| (slot.clone(), b.clone().into())).collect());
    assert_eq!(format!("{held:?}"), format!("{alone:?}"), "held bars: the bar door's run");
    let (slot, all) = (bars[0].0.clone(), BarSeriesShared::from(bars[0].1.clone()));
    let view = over(vec![(slot.clone(), all.slice(8..40))]);
    let copy = over(vec![(slot, bars[0].1[8..40].to_vec().into())]);
    assert!(view.data_warnings.contains(&unread), "the window ran on the core");
    assert_eq!(format!("{view:?}"), format!("{copy:?}"), "a window's view and its copy");
}

/// **`both` over held bars is refused by the door that holds them**, whose runs keep its table: a sweep's point
/// (neither table), a walk's run (`[walkforward]`), a permutation test's (`[permutation]`). Nothing runs.
#[test]
fn a_run_over_held_bars_refuses_both_by_the_door_that_holds_them() {
    let store = store();
    let doors = [
        ("", EventsDoor::Sweep),
        ("[walkforward]\nn_splits = 2\n", EventsDoor::WalkForward),
        ("[permutation]\npermutations = 3\n", EventsDoor::Permutation),
    ];
    for (tables, door) in doors {
        let profile = profile("both", tables);
        let (bars, funding, _) =
            load_profile_bars(&profile, &store, None, &mut Vec::new()).unwrap();
        let run =
            run_backtest_over_bars(&profile, &store, bars, &funding, &[], &Arc::default(), true);
        let refused = run.expect_err("both is refused over held bars");
        assert_eq!(
            refused,
            HarnessError::from(RefusalBacktestProfile::RunEventsBothOneRun { door }),
            "{door}"
        );
        assert_eq!(
            refused.message(),
            format!(
                "error [profile.run.events.both_one_run]: run.events = \"both\" compares one run on two \
                 engines, and the {door} door runs many: set run.events = \"core\" or \"simulator\""
            )
        );
    }
}
