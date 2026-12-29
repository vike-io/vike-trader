//! **A mount is handed only what its strategy declares it hears** (`vike_model::Strategy::hears`): one deaf to quotes,
//! trades and books is in the tick table only until it starts. Its first tick starts it and tells its status, as a
//! hearing mount's does, without stepping it; from then on no tick reaches it, while a hearing mount on the same pair
//! is stepped on every one.

use std::sync::{Arc, Mutex};
use vike_order_sessions::OrderSessions;

use vike_execution::testing::RecordingClient;
use vike_model::{StrategyHears, TradingStatus, Venue};

use super::*;
use crate::runtime::test_support::core_with;

/// What a mount heard, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heard {
    Start(i64),
    Status,
    Tick,
}

/// Records its start, its status tells and its ticks; hears what `hears` says.
struct Recorder {
    hears: StrategyHears,
    heard: Arc<Mutex<Vec<Heard>>>,
}

impl Strategy<LiveBroker<'_>> for Recorder {
    fn hears(&self) -> StrategyHears {
        self.hears
    }
    fn on_start(&mut self, b: &mut LiveBroker) {
        let now = vike_model::OrderBroker::now(b);
        self.heard.lock().expect("heard").push(Heard::Start(now));
    }
    fn on_trading_status(&mut self, _b: &mut LiveBroker, _status: &TradingStatus) {
        self.heard.lock().expect("heard").push(Heard::Status);
    }
    fn on_tick_quote(&mut self, _b: &mut LiveBroker, _q: &vike_marketdata::TickQuote) {
        self.heard.lock().expect("heard").push(Heard::Tick);
    }
}

fn mount(id: &str, hears: StrategyHears, heard: &Arc<Mutex<Vec<Heard>>>) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some(id.to_string()),
        underlying_symbol: None,
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1h".into(),
        strategy: Box::new(Recorder { hears, heard: Arc::clone(heard) }).into(),
    }
}

/// One quote of `(sim, BTCUSDT)` at `at`, through the tick lane.
fn quote(core: &mut CoreThread<RecordingClient<OrderSessions>>, at: i64) {
    core.hot.engine.now_ms = at;
    let q = vike_marketdata::TickQuote {
        timestamp: at,
        local_timestamp: at,
        bid: 99.9,
        ask: 100.1,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: "BTCUSDT".into(),
    };
    core.drive_strategy_tick_named("sim", "BTCUSDT", 99.9, 100.1, at, |s, b| {
        s.on_tick_quote(b, &q)
    });
}

#[test]
fn a_mount_deaf_to_ticks_starts_and_is_told_on_its_first_tick_and_hears_none() {
    let (deaf, hearing) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
    let bar_only = StrategyHears::ALL.without(StrategyHears::TICKS);
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount("deaf", bar_only, &deaf)),
        clock: Box::new(|| 5_000_i64),
        ..CoreConfig::default()
    });
    core.add_mounts_hot(Box::new(vec![mount("hearing", StrategyHears::ALL, &hearing)]));
    let key = vike_model::InstrumentKey::new(Venue::Sim, "BTCUSDT");
    assert_eq!(
        core.tick_audience_of(key).as_deref(),
        Some(&[0, 1][..]),
        "before its start the deaf mount is listed, to be started on its first tick"
    );
    quote(&mut core, 6_000);
    let deaf_heard = deaf.lock().expect("heard").clone();
    assert_eq!(
        deaf_heard.first(),
        Some(&Heard::Start(6_000)),
        "started on the first tick: {deaf_heard:?}"
    );
    assert!(deaf_heard.contains(&Heard::Status), "and told its status then: {deaf_heard:?}");
    assert!(!deaf_heard.contains(&Heard::Tick), "never stepped: {deaf_heard:?}");
    assert_eq!(
        core.tick_audience_of(key).as_deref(),
        Some(&[1][..]),
        "once started it leaves the tick table"
    );
    for at in [7_000, 8_000, 9_000] {
        quote(&mut core, at);
    }
    assert!(!deaf.lock().expect("heard").contains(&Heard::Tick), "no tick reaches it");
    let ticks = hearing.lock().expect("heard").iter().filter(|h| **h == Heard::Tick).count();
    assert_eq!(ticks, 4, "the hearing mount on the pair is stepped on every quote");
}
