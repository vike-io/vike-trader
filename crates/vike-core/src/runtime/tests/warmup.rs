//! WARMUP PER COIN (the owner's «B-1 - do» of 2026-11-26: a coin trades only after its OWN `warmup` bars), white-box
//! over the real `dispatch` path and its boundary: a strategy on binance BTCUSDT with ETHUSDT on bybit as a declared
//! leg, warmup 3, its own series seeded with three bars and the leg with one (a coin listed late). From its first step
//! on (its own coin's warmup is that step's gate), an order on its own coin passes; an OPENING order on the leg is
//! refused by name (`RefusalOrderDenial::WarmingUp`, the leg's figures in its error) until the leg has closed more bars
//! than the warmup, while a covered reduce of the leg passes; once every leg is warm the slot is cleared for good and
//! the drain's late judges are left. A mount that declares no leg is never counted.

use super::*;
use std::sync::Mutex as TestMutex;
use std::sync::atomic::AtomicI64;

use vike_execution::Account;
use vike_model::{OrderPlacement, OrderStrategyId, RiskLimits, SymbolId, Venue};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;

use crate::runtime::refusals::RefusalCoreDrain;
use crate::runtime::test_support::core_of;
use vike_marketdata::test_support::bar_interval;

const H: i64 = 3_600_000;
/// An hour's open, the first bar's.
const T0: i64 = 472_222 * H;
const BTC: &str = "BTCUSDT";
const ETH: &str = "ETHUSDT";
/// The strategy's warmup: it steps from its own fourth bar on.
const WARMUP: usize = 3;

/// What the strategy placed, by its id: the open of the bar it decided on, and the order (`symbol place, side`).
type Placed = Vec<(OrderStrategyId, i64, (usize, i32))>;

#[derive(Default)]
struct Heard {
    placed: Placed,
    denied: Vec<(Option<OrderStrategyId>, String)>,
}

/// Warmup [`WARMUP`]; on every bar it steps on, a buy limit of its own coin, then of the leg, then a sell limit of 1
/// of the leg (a covered reduce of the long its share of the leg holds), none of them marketable.
struct Warming(Arc<TestMutex<Heard>>);

impl Strategy<LiveBroker<'_>> for Warming {
    fn warmup(&self) -> usize {
        WARMUP
    }
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        let orders = [(0, 1, 50.0), (1, 1, 500.0), (1, -1, 5_000.0)];
        for (place, side, price) in orders {
            let symbol = SymbolId::from_index(place);
            let id = b.place(symbol, "", side, 1.0, OrderPlacement::Limit { price }, false);
            self.0.lock().unwrap().placed.push((id, bar.timestamp, (place, side)));
        }
    }
    fn on_order_event(&mut self, _b: &mut LiveBroker, event: &vike_model::OrderEvent) {
        if let vike_model::OrderEventKind::Denied { denial, .. } = &event.kind {
            self.0.lock().unwrap().denied.push((event.order_strategy_id, denial.to_string()));
        }
    }
}

type Paper = CoreThread<ExecutionClientPaper>;

/// A stated `paper` engine of `venue` on `symbol`'s one book, no costs, its fills and events delivered.
fn paper(venue: Venue, symbol: &str) -> Engine<ExecutionClientPaper> {
    let mut engine = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(venue, symbol, 0.0, 0.0, 0.0),
        venue,
        symbol,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    engine.collect_applied_fills = true;
    engine
}

/// The core: one [`Warming`] mount on binance BTCUSDT 1h trading ETHUSDT on bybit, bybit's account long 10 ETHUSDT, the
/// mount's own share of the leg (its leg row; an opening hold judges a reduce against it, `opens_on_mount`), and a
/// clock the test moves.
fn rig() -> (Paper, Arc<TestMutex<Heard>>, Arc<AtomicI64>) {
    let heard = Arc::new(TestMutex::new(Heard::default()));
    let now = Arc::new(AtomicI64::new(T0 + 3 * H));
    let mut mount =
        crate::testkit::mount_of(Venue::Binance, BTC, "1h", Box::new(Warming(Arc::clone(&heard))));
    mount.symbols = vec![MountLeg::at(ETH, Venue::Bybit)];
    mount.controller_id = Some("warming".into());
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let mut leg = paper(Venue::Bybit, ETH);
    let key =
        (vike_model::InstrumentKey::new(Venue::Bybit, ETH), vike_model::events::PositionSide::Both);
    let held =
        vike_execution::PositionEntry { size: 10.0, average_price: 1_000.0, ..Default::default() };
    leg.account.positions.insert(key, held);
    let mut core = core_of(paper(Venue::Binance, BTC), vec![(10_000.0, leg)], config);
    let row = core.hot.mount_attribution[0].leg_mut(key.0, None);
    (row.size, row.average_price) = (held.size, held.average_price);
    (core, heard, now)
}

/// `msg` at the core clock `at`, then the boundary, as a live core's drain loop takes one message.
fn at(core: &mut Paper, now: &AtomicI64, at: i64, msg: Ingest) {
    now.store(at, Ordering::Relaxed);
    core.dispatch(msg);
    core.boundary();
}

/// The 1h bar of `symbol` opened `k` hours after `T0`, flat at `close`.
fn flat(k: i64, close: f64) -> Bar {
    Bar::ohlcv(T0 + k * H, close, close, close, close, 1.0)
}

/// `symbol`'s 1h series on `venue` seeded with the bars opened at hours `hours`, as the datahub seeds a mount.
fn seed(venue: Venue, symbol: &str, hours: std::ops::Range<i64>, close: f64) -> Ingest {
    let bars = hours.map(|k| flat(k, close)).collect();
    Ingest::BarSeed(Box::new(BarSeed {
        venue,
        symbol: symbol.into(),
        interval: bar_interval("1h"),
        bars,
    }))
}

/// Hour `k` of both venues, binance first, bybit 10 ms later.
fn hour(core: &mut Paper, now: &AtomicI64, k: i64) {
    let close = T0 + (k + 1) * H;
    let bar = |venue, symbol: &str, close| {
        Ingest::BarClose(BarUpdate {
            venue,
            symbol: symbol.into(),
            interval: bar_interval("1h"),
            bar: flat(k, close),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        })
    };
    at(core, now, close, bar(Venue::Binance, BTC, 100.0));
    at(core, now, close + 10, bar(Venue::Bybit, ETH, 1_000.0));
}

/// **A coin trades only after its OWN warmup**: the strategy steps at hours 3 to 6 (its own series has closed more than
/// three bars from hour 3 on). Its own coin's buy passes at every step; the leg's buy is refused `warming-up` at hours 3
/// and 4, when the leg has closed 2 and 3 bars, and passes from hour 5 (4 bars); the leg's covered sell passes at every
/// step. The operator's list carries each refusal under its typed denial with the leg's figures. Once the set is warm
/// the slot's row is `0` and no drain takes the late judges for it.
#[test]
fn a_coin_trades_only_after_its_own_warmup_and_a_covered_reduce_is_not_held() {
    let (mut core, heard, now) = rig();
    at(&mut core, &now, T0 + 3 * H, seed(Venue::Binance, BTC, 0..3, 100.0));
    at(&mut core, &now, T0 + 3 * H, seed(Venue::Bybit, ETH, 2..3, 1_000.0));
    assert_ne!(core.rare & RARE_MOUNT_WARMING, 0, "the leg warms: the late judges ask its warmup");
    for k in 3..=6 {
        hour(&mut core, &now, k);
    }
    let heard = heard.lock().unwrap();
    let mut opens: Vec<i64> = heard.placed.iter().map(|p| p.1).collect();
    opens.dedup();
    assert_eq!(
        opens,
        (3..=6).map(|k| T0 + k * H).collect::<Vec<_>>(),
        "one step an hour from hour 3"
    );
    let leg_buys: Vec<OrderStrategyId> = heard
        .placed
        .iter()
        .filter(|(_, at, order)| *order == (1, 1) && *at <= T0 + 4 * H)
        .map(|(id, ..)| *id)
        .collect();
    assert_eq!(leg_buys.len(), 2);
    let want: Vec<(Option<OrderStrategyId>, String)> =
        leg_buys.iter().map(|&id| (Some(id), "warming-up".to_string())).collect();
    assert_eq!(heard.denied, want, "the leg's opening buys at hours 3 and 4 alone are refused");
    let listed = core.cold.denied_orders.as_deref().unwrap_or_default();
    let figures: Vec<_> = listed
        .iter()
        .map(|d| (d.event.denial, d.event.error.map(vike_errors::NestedError::written)))
        .collect();
    let refused = |bars| {
        let refusal = RefusalCoreDrain::WarmingUp { symbol: ETH.into(), bars, warmup: WARMUP };
        (Some(vike_model::RefusalOrderDenial::WarmingUp), Some(refusal.error_code()))
    };
    assert_eq!(figures, [refused(2), refused(3)], "typed, with the leg's figures");
    assert_eq!(core.cold.mount_warmups, [0], "the set is warm, for good");
    assert_eq!(core.rare & RARE_DRAINS_LATE, 0, "no drain takes the late judges for it any more");
    assert_eq!(core.rare & RARE_MOUNT_WARMING, 0, "nor asks its warmup");
}

/// **A mount that declares no leg is never counted**: its own coin's warmup is its step's gate (`bar_step_call!`, the
/// tick lane's), so its row is `0` from assembly on and no drain of its core takes the late judges for it.
#[test]
fn a_mount_that_declares_no_leg_is_never_counted() {
    let strategy = Box::new(Warming(Arc::default()));
    let mount = crate::testkit::mount_of(Venue::Binance, BTC, "1h", strategy);
    let config = CoreConfig { strategy: Some(mount), ..CoreConfig::default() };
    let core = core_of(paper(Venue::Binance, BTC), Vec::new(), config);
    assert_eq!(core.cold.mount_warmups, [0]);
    assert_eq!(core.rare & RARE_DRAINS_LATE, 0);
    assert_eq!(core.rare & RARE_MOUNT_WARMING, 0);
}
