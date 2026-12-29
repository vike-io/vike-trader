//! The short form `perp_metrics` on a mount with a leg (decision 0328's amendment of 2026-12-16, `crate::runtime::inputs`'
//! "Perp metrics"), white-box over the REAL `dispatch` path: the opener asked once per universe symbol, as that
//! symbol's own; each symbol reading its own rows through `OrderBroker::perp_metrics_of`; a re-read seed filed under
//! its own symbol alone; a leg the datahub holds no row of refusing the mount by its name at both doors; and a leg's
//! stale series holding an opening order by its name.

use super::*;
use std::sync::Mutex as TestMutex;
use vike_execution::MountSpec;
use vike_execution::testing::RecordingClient;
use vike_marketdata::PerpMetric;
use vike_model::{InputId, OrderBroker, SymbolId};
use vike_order_sessions::OrderSessions;

use crate::runtime::runtime_mount_tests::{mount_command, reason, refused_ids, spec};
use crate::runtime::test_support::{core_of, mount_refusals, param, sim_engine_with};

const H: i64 = 3_600_000;
const DAY: i64 = 24 * H;
const OWN: &str = "BTCUSDT";
const LEG: &str = "ETHUSDT";

fn row(ts: i64, rate: f64) -> PerpMetric {
    PerpMetric { ts, funding_rate: Some(rate), ..PerpMetric::default() }
}

/// What the opener answers for `symbol`'s perp metrics: its `rows`, under its own key.
fn read(venue: &str, symbol: &str, rows: Vec<PerpMetric>) -> InputRead {
    InputRead {
        key: SeriesKey::from_words(venue, symbol, "1d").expect("roster words"),
        interval_ms: DAY,
        bars: Vec::new(),
        calendar: None,
        streamed: false,
        perp_metrics: Some(rows),
    }
}

/// Every `(name, symbol)` the opener was asked, in order.
type Asked = Arc<TestMutex<Vec<(String, String)>>>;

/// The datahub: `perp_metrics` read as the asked symbol's own, rows at 0 and 2h, [`OWN`]'s rate 1.0 and [`LEG`]'s 2.0
/// (none of [`LEG`]'s when `leg` is false).
fn opener(asked: &Asked, leg: bool) -> InputOpener {
    let asked = Arc::clone(asked);
    Box::new(move |name: &str, venue: &str, symbol: &str, _interval: &str| {
        asked.lock().unwrap().push((name.to_string(), symbol.to_string()));
        let rate = match symbol {
            OWN => 1.0,
            LEG if leg => 2.0,
            _ => return Ok(read(venue, symbol, Vec::new())),
        };
        Ok(read(venue, symbol, vec![row(0, rate), row(2 * H, rate)]))
    })
}

/// One decision: its bar's open, the rows seen of the own symbol and of the leg, their last rates, the rows the short
/// form's PLACE answered, and the rows of an id past the universe.
type Look = (i64, usize, usize, Option<f64>, Option<f64>, usize, usize);

/// Declares the short form and the leg, reads both symbols' own perp at each decision of its own symbol's bar (the
/// leg's bar of the same step reads the same), and buys at market every qty queued in `orders`.
struct Basket {
    seen: Arc<TestMutex<Vec<Look>>>,
    orders: Arc<TestMutex<Vec<f64>>>,
}

impl Strategy<LiveBroker<'_>> for Basket {
    fn inputs(&self) -> Vec<String> {
        vec!["perp_metrics".to_string()]
    }
    fn symbols(&self) -> Vec<String> {
        vec![LEG.to_string()]
    }
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        let (own, leg) = (SymbolId::OWN, SymbolId::from_index(1));
        if bar.symbol.and_then(|s| b.symbol_id(s)) != Some(own) {
            return;
        }
        let rate = |id| b.perp_metric_of(id).and_then(|r: &PerpMetric| r.funding_rate);
        let look = (
            bar.timestamp,
            b.perp_metrics_of(own).len(),
            b.perp_metrics_of(leg).len(),
            rate(own),
            rate(leg),
            b.perp_metrics(InputId::nth(0)).len(),
            b.perp_metrics_of(SymbolId::from_index(2)).len(),
        );
        self.seen.lock().unwrap().push(look);
        for qty in self.orders.lock().unwrap().drain(..) {
            b.place(SymbolId::OWN, "", 1, qty, vike_model::OrderPlacement::Market, false);
        }
    }
}

fn basket(seen: &Arc<TestMutex<Vec<Look>>>, orders: &Arc<TestMutex<Vec<f64>>>) -> Basket {
    Basket { seen: Arc::clone(seen), orders: Arc::clone(orders) }
}

/// A boot mount of `strategy` on (sim, [`OWN`], 1h) with the leg [`LEG`] declared.
fn mount(strategy: Basket) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        venue: vike_model::Venue::Sim,
        symbol: OWN.into(),
        interval: "1h".into(),
        strategy: Box::new(strategy).into(),
        symbols: vec![MountLeg::same_venue(LEG)],
        underlying_symbol: None,
        controller_id: Some("basket".to_string()),
    }
}

/// The step's bars opened at `ts` close, the own symbol's then the leg's (the mount's set: it decides at `ts + 1h`).
fn close(core: &mut CoreThread<RecordingClient<OrderSessions>>, ts: i64) {
    for symbol in [OWN, LEG] {
        let key = SeriesKey::from_words("sim", symbol, "1h").expect("roster words");
        core.dispatch(Ingest::BarClose(BarUpdate {
            venue: key.instrument.venue,
            symbol: key.instrument.symbol,
            interval: key.interval,
            bar: Bar::ohlcv(ts, 100.0, 100.0, 100.0, 100.0, 1.0),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        }));
    }
}

/// A core over the sim engine that trades the leg too, under `config`.
fn core(config: CoreConfig) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut engine = sim_engine_with(RecordingClient::<OrderSessions>::default());
    engine.set_extra_symbols(vec![LEG.into()]);
    core_of(engine, Vec::new(), config)
}

/// `symbol`'s perp rows read again by the host.
fn seed(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    symbol: &str,
    rows: Vec<PerpMetric>,
) {
    let seed = vike_execution::PerpMetricSeed {
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        rows,
    };
    core.dispatch(Ingest::PerpMetricSeed(Box::new(seed)));
}

/// **Each symbol of the mount reads its own perp**: the opener is asked the short form once as the own symbol's and
/// once as the leg's, each answers under its own id, the place keeps the own symbol's (live's meaning of the short form
/// is unchanged), an id past the universe reads none, and a seed of the leg's perp moves the leg's rows alone.
#[test]
fn a_mount_with_a_leg_reads_each_symbols_own_perp_metrics() {
    let (seen, orders, asked) = (Arc::default(), Arc::default(), Asked::default());
    let mut core = core(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(basket(&seen, &orders))),
        input_opener: Some(opener(&asked, true)),
        ..CoreConfig::default()
    });
    assert!(core.hot.mounts[0].is_some(), "mounted: {:?}", core.hot.recent);
    let ask = |symbol: &str| ("perp_metrics".to_string(), symbol.to_string());
    assert_eq!(*asked.lock().unwrap(), vec![ask(OWN), ask(LEG)]);
    close(&mut core, 0);
    close(&mut core, H);
    seed(&mut core, LEG, vec![row(2 * H, 2.0), row(3 * H, 3.0)]);
    close(&mut core, 3 * H);
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            (0, 1, 1, Some(1.0), Some(2.0), 1, 0),
            (H, 2, 2, Some(1.0), Some(2.0), 2, 0),
            (3 * H, 2, 3, Some(1.0), Some(3.0), 2, 0),
        ]
    );
}

/// **A leg the datahub holds no row of refuses the mount by its name, at both doors**: the spawn door tombstones the
/// slot, the runtime door (whose legs the strategy declares) makes none, each note naming the leg's series.
#[test]
fn a_leg_without_perp_metrics_refuses_the_mount_by_its_name_at_both_doors() {
    let (seen, orders, asked) = (Arc::default(), Arc::default(), Asked::default());
    let (factory_seen, factory_orders) = (Arc::clone(&seen), Arc::clone(&orders));
    let mut core = core(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(basket(&seen, &orders))),
        input_opener: Some(opener(&asked, false)),
        strategy_factory: Some(Box::new(move |_: &MountSpec| {
            Ok((
                Box::new(basket(&factory_seen, &factory_orders))
                    as Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
                None,
            ))
        })),
        ..CoreConfig::default()
    });
    assert!(core.hot.mounts[0].is_none(), "the spawn door tombstones it");
    let why = mount_refusals(&core, "basket");
    assert_eq!(
        why.iter().map(|c| c.id).collect::<Vec<_>>(),
        [reason(RefusalCoreMountId::InputsMissing)]
    );
    let missing = param(&why[0], "missing");
    assert_eq!(missing, "`perp_metrics:sim:ETHUSDT`: the datahub holds no row of it up to now");

    asked.lock().unwrap().clear();
    core.dispatch(mount_command(spec("rt-basket")));
    assert_eq!(core.hot.mounts.len(), 1, "the runtime door makes no slot");
    assert_eq!(refused_ids(&core, "rt_basket"), [reason(RefusalCoreMountId::InputsMissing)]);
    let ask = |symbol: &str| ("perp_metrics".to_string(), symbol.to_string());
    assert_eq!(
        *asked.lock().unwrap(),
        vec![ask(OWN), ask(LEG)],
        "the runtime door asks the leg too"
    );
}

/// **A leg's stale perp holds an opening order by its name**: the own perp kept fresh by a seed, the leg's newest row
/// more than two days old at the decision, a buy is refused naming the leg's series.
#[test]
fn a_legs_stale_perp_metrics_hold_an_opening_order_by_its_name() {
    let (seen, orders, asked) = (Arc::default(), Arc::default(), Asked::default());
    let mut core = core(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(basket(&seen, &orders))),
        input_opener: Some(opener(&asked, true)),
        clock: Box::new(|| 0_i64),
        ..CoreConfig::default()
    });
    core.hot.engine.collect_applied_fills = true;
    let decision = 3 * DAY;
    seed(&mut core, OWN, vec![row(decision - H, 1.0)]);
    orders.lock().unwrap().push(1.0);
    close(&mut core, decision - H);
    let denied = core.cold.denied_orders.as_deref().unwrap_or_default();
    let words: Vec<String> = denied
        .iter()
        .map(|d| {
            vike_execution::testing::said(
                d.event.error.map(vike_errors::NestedError::written).as_ref(),
                "",
            )
        })
        .collect();
    assert_eq!(words.len(), 1, "{words:?}");
    assert!(words[0].contains("`perp_metrics:sim:ETHUSDT`"), "{words:?}");
}
