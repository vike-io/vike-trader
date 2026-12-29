//! Two mounts on two symbols of ONE engine (a backtest's portfolio: the engine's first symbol and an extra one) each
//! read their OWN symbol's grid on every lane and price on it, never the engine's scalars for both
//! (`crate::runtime::broker::slot`'s `grid_limits`, the copy the slot's broker keeps,
//! `CoreThread::refresh_mount_trading`); a declared mount's own read stays its own symbol's on a leg's step; a
//! statement of the grid between two fills is read at the second (`CoreThread::grid_moved`); and `grid_limits` is the
//! gate's grid whatever rows the engine holds.

use super::*;
use vike_order_sessions::OrderSessions;

/// What one read saw: the mount, the lane, the tick its own symbol's grid answered.
type Reads = Arc<TestMutex<Vec<(&'static str, &'static str, Option<f64>)>>>;

/// Reads its own symbol's tick on each lane it hears and, on a bar, rests one buy at 100.013 rounded on that tick.
struct GridProbe {
    label: &'static str,
    reads: Reads,
}

impl GridProbe {
    fn read(&self, lane: &'static str, b: &mut LiveBroker) {
        let tick = OrderBroker::instrument_grid(b, SymbolId::OWN).and_then(|g| g.tick_size);
        self.reads.lock().unwrap().push((self.label, lane, tick));
        if lane == "bar" {
            let price = vike_model::round_to(100.013, tick);
            let limit = vike_model::OrderPlacement::Limit { price };
            OrderBroker::place(b, SymbolId::OWN, "bid", 1, 1.0, limit, false);
        }
    }
}

impl Strategy<LiveBroker<'_>> for GridProbe {
    fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
        self.read("bar", b);
    }
    fn on_tick_quote(&mut self, b: &mut LiveBroker, _q: &TickQuote) {
        self.read("tick", b);
    }
    fn on_feed_status(&mut self, b: &mut LiveBroker, _status: FeedStatus) {
        self.read("feed", b);
    }
    fn on_fill(&mut self, b: &mut LiveBroker, _fill: &vike_model::Fill) {
        self.read("fill", b);
    }
}

fn grid_mount(label: &'static str, symbol: &str, reads: &Reads) -> Mount {
    Mount {
        controller_id: Some(format!("grid-{label}")),
        symbol: symbol.into(),
        strategy: Box::new(GridProbe { label, reads: Arc::clone(reads) }).into(),
        ..listener_mount(label, "1m", "unused", false, &Arc::default())
    }
}

/// The engine of BTCUSDT (its scalars' tick 0.5) holding ETHUSDT beside it on a row of its own (tick 0.01).
fn on_two_ticks(core: &mut CoreThread<RecordingClient<OrderSessions>>) {
    core.hot.engine.set_extra_symbols(vec!["ETHUSDT".into()]);
    core.hot.engine.gate.limits.tick_size = Some(0.5);
    let row = vike_model::SymbolGrid { tick_size: Some(0.01), ..vike_model::SymbolGrid::default() };
    core.hot.engine.gate.limits.symbol_rows.set_grid(vike_marketdata::Symbol::new("ETHUSDT"), row);
}

#[test]
fn two_mounts_on_two_ticks_of_one_engine_each_read_and_price_on_their_own() {
    let reads: Reads = Arc::default();
    let mut core = listener_core(vec![
        grid_mount("btc", "BTCUSDT", &reads),
        grid_mount("eth", "ETHUSDT", &reads),
    ]);
    on_two_ticks(&mut core);

    for symbol in ["BTCUSDT", "ETHUSDT"] {
        close_bar(&mut core, symbol, "1m", 60_000);
    }
    for symbol in ["BTCUSDT", "ETHUSDT"] {
        quote_and_trade(&mut core, symbol, 60_500);
    }
    for symbol in ["BTCUSDT", "ETHUSDT"] {
        core.drive_strategy_feed_status(vike_model::Venue::Sim, symbol.into(), FeedStatus::Live);
    }

    let mut got = reads.lock().unwrap().clone();
    got.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    let (btc, eth) = (Some(0.5), Some(0.01));
    assert_eq!(
        got,
        vec![
            ("btc", "bar", btc),
            ("btc", "feed", btc),
            ("btc", "tick", btc),
            ("eth", "bar", eth),
            ("eth", "feed", eth),
            ("eth", "tick", eth),
        ],
        "each mount reads its own symbol's tick on every lane"
    );
    let mut sent: Vec<(String, u64)> = core
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| (r.symbol.to_string(), r.price.expect("a limit").to_bits()))
        .collect();
    sent.sort();
    let on = |tick| vike_model::round_to(100.013, Some(tick)).to_bits();
    assert_eq!(
        sent,
        vec![("BTCUSDT".to_string(), on(0.5)), ("ETHUSDT".to_string(), on(0.01))],
        "each order is priced on its own symbol's grid"
    );
}

/// A mount on BTCUSDT that declares ETHUSDT steps on each bar of the moment (its own, then the leg's): its own read is
/// BTCUSDT's tick on both, never the leg's row.
#[test]
fn a_declared_mounts_own_read_stays_its_own_symbols_on_a_legs_step() {
    let reads: Reads = Arc::default();
    let mut core = listener_core(vec![Mount {
        symbols: vec![MountLeg::same_venue("ETHUSDT")],
        ..grid_mount("btc", "BTCUSDT", &reads)
    }]);
    on_two_ticks(&mut core);

    close_bar(&mut core, "ETHUSDT", "1m", 60_000);
    close_bar(&mut core, "BTCUSDT", "1m", 60_000);

    let got = reads.lock().unwrap().clone();
    assert_eq!(got, vec![("btc", "bar", Some(0.5)); 2], "its own symbol's tick on both steps");
}

/// **A grid statement between two fills is read at the second** (decision 0337; the owner's 2026-12-22: lot size and
/// price step almost never change, so no step or fill reads the engine's grid): the slot's broker keeps its mount's
/// own, taken again only after a grid writer said it moved (`CoreThread::grid_moved`), so the fill before the
/// statement reads the grid the engine was built with and the fill after it the new one.
#[test]
fn a_grid_statement_between_two_fills_is_read_at_the_next_fill() {
    let reads: Reads = Arc::default();
    let mut core = listener_core(vec![grid_mount("btc", "BTCUSDT", &reads)]);
    // what `spawn_core` arms for a core with a mount, so a fill reaches its strategy
    core.hot.engine.collect_applied_fills = true;
    core.hot.engine.gate.limits.tick_size = Some(0.5);
    close_bar(&mut core, "BTCUSDT", "1m", 60_000);
    let order = order_client_id_of(&core, 0);
    let fill = |qty, px| Event::Fill(order_client_id_fill(order.as_str(), 1, qty, px));
    core.hot.bus.publish(fill(0.4, 100.0), &mut core.hot.engine);
    core.dispatch_applied_fills();
    // a statement of the mount's grid names its tick and its lot (`SymbolAdmission::states_the_grid_alone`)
    let finer = vike_model::SymbolGrid {
        tick_size: Some(0.25),
        lot_size: Some(0.001),
        ..vike_model::SymbolGrid::default()
    };
    let route_key = vike_execution::testing::account_key("sim");
    core.dispatch(Ingest::Command(Command::AdmitSymbol(Box::new(
        vike_execution::SymbolAdmission::mount_grid(route_key, "BTCUSDT", finer),
    ))));
    core.hot.bus.publish(fill(0.6, 99.5), &mut core.hot.engine);
    core.dispatch_applied_fills();

    let got = reads.lock().unwrap().clone();
    let (built, moved) = (Some(0.5), Some(0.25));
    assert_eq!(
        got,
        vec![("btc", "bar", built), ("btc", "fill", built), ("btc", "fill", moved)],
        "the new grid at the fill after the statement"
    );
}

/// `grid_limits` answers the gate's `grid_for` whatever the engine's rows hold: none, a margin row alone (a live
/// engine's own, `Engine::admit_symbol`'s, which skips the row search), and a grid row.
#[test]
fn the_lent_grid_is_the_gates_with_no_row_a_margin_row_and_a_grid_row() {
    use crate::runtime::broker::slot::grid_limits;
    use vike_marketdata::Symbol;
    let (btc, eth) = (Symbol::new("BTCUSDT"), Symbol::new("ETHUSDT"));
    let mut limits = vike_model::RiskLimits::default();
    (limits.tick_size, limits.lot_size) = (Some(0.5), Some(0.001));
    // two floors apart, so a swap of the two in the lend is caught
    (limits.min_qty, limits.min_notional) = (Some(0.002), Some(5.0));
    let gate = |limits: &vike_model::RiskLimits, symbol| {
        let g = limits.grid_for(symbol);
        [g.lot_size, g.tick_size, g.min_qty, g.min_notional].map(|l| l.unwrap_or(0.0).to_bits())
    };
    for held in ["none", "margin", "grid"] {
        match held {
            "margin" => limits.symbol_rows.set_initial_margin(btc, 0.1),
            "grid" => {
                let row = vike_model::SymbolGrid { tick_size: Some(0.01), ..Default::default() };
                limits.symbol_rows.set_grid(eth, row);
            }
            _ => {}
        }
        for symbol in [btc, eth] {
            let lent = grid_limits(&limits, || symbol).map(f64::to_bits);
            assert_eq!(lent, gate(&limits, symbol), "{held}: {symbol}");
        }
    }
    assert_eq!(grid_limits(&limits, || eth)[1], 0.01, "the row's tick");
    assert_eq!(grid_limits(&limits, || btc), [0.001, 0.5, 0.002, 5.0], "the scalars, in order");
}
