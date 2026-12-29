//! **`data.detail_interval` on the core**: the run files each slot's detail tape beside its bars, as a live core files
//! a symbol's shorter series, and the tape's bars judge the slot's paper fills (the owner's ruling of 2026-12-09,
//! "main is always smaller tf"); the strategy steps on its own bars, and the equity curve keeps one point a bar of
//! them. Market orders fill as on the simulator's detail lane, and an order a detail bar inside the strategy's bar
//! reaches fills at that detail bar, stamped there, on either engine.

use super::*;

/// The detail tapes' bars, on [`VENUE`].
const QUARTERLY: BarInterval = BarInterval::Time { count: 15, unit: TimeUnit::Minute };
const QUARTER: i64 = HOUR / 4;

/// `text` with its `[data]` stating a 15m detail tape.
pub(super) fn with_detail(text: &str) -> String {
    text.replace("kind = \"bar\"\n", "kind = \"bar\"\ndetail_interval = \"15m\"\n")
}

/// `quarters`' bars four by four, each an hour from its first: its open, the high and low of the four, the last close
/// and the volumes summed.
fn hours_of(quarters: &[Bar]) -> Vec<Bar> {
    quarters
        .chunks(4)
        .map(|q| Bar {
            timestamp: q[0].timestamp,
            open: q[0].open,
            high: q.iter().map(|b| b.high).fold(f64::MIN, f64::max),
            low: q.iter().map(|b| b.low).fold(f64::MAX, f64::min),
            close: q[q.len() - 1].close,
            volume: q.iter().map(|b| b.volume).sum(),
            symbol: None,
        })
        .collect()
}

/// `n` hours of each of `symbols` on 15m and on 1h, each symbol its own seed, the hours made of the quarters
/// ([`hours_of`]): a store with no DataFusion tree.
pub(super) fn detail_store(symbols: &[&str], n: usize) -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    for (k, symbol) in symbols.iter().enumerate() {
        let seed = SEED ^ (k as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let quarters: Vec<Bar> = (lcg_bars(4 * n, seed).into_iter().enumerate())
            .map(|(i, b)| Bar { timestamp: START + i as i64 * QUARTER, ..b })
            .collect();
        store.append_bars(VENUE, symbol, QUARTERLY, &quarters, None).expect("the double stores");
        store
            .append_bars(VENUE, symbol, HOURLY, &hours_of(&quarters), None)
            .expect("the double stores");
    }
    Arc::new(store)
}

/// **Market orders over a detail tape fill on the core as on the simulator**: the probes' EMA cross on one slot and on
/// three, each slot's 1h bars made of its 15m tape, so a market order meets the next hour's open on either engine.
/// `both` finds every figure it compares equal, one equity point an hour on each.
#[test]
fn both_agrees_on_market_orders_over_a_detail_tape() {
    for (tag, symbols, n) in
        [("detail-single", &["BTCUSDT"][..], 2_000), ("detail-folio", &FOLIO[..], 1_000)]
    {
        let run = |word, tag: &str| {
            let text = with_detail(&probe_text(word, symbols, n, tag, "cross", ""));
            run_backtest(&probe_profile(&text), detail_store(symbols, n))
        };
        assert_both_runs_agree(tag, symbols, false, "cross", run);
        let core = run(EventsEngine::Core, &format!("{tag}-points")).expect("the core runs");
        assert_eq!(core.equity_curve.len(), n, "{tag}: one point an hour");
    }
}

/// Buys one unit by a limit at its params' `price` on its first bar, and keeps the fills it hears in [`Heard`] under
/// its params' `tag`.
struct LimitOnce {
    heard: Arc<Mutex<Heard>>,
    price: f64,
    placed: bool,
}

impl LimitOnce {
    fn of(engine: &str, params: &Params) -> Result<Self, String> {
        let tag = params.get("tag").and_then(|v| v.as_str()).ok_or("the limit reads a tag")?;
        let price =
            params.get("price").and_then(|v| v.as_f64()).ok_or("the limit reads a price")?;
        Ok(LimitOnce { heard: heard(engine, tag, "BTCUSDT"), price, placed: false })
    }
}

impl<B: OrderBroker> Strategy<B> for LimitOnce {
    fn on_bar(&mut self, broker: &mut B, _bar: &Bar) {
        if !std::mem::replace(&mut self.placed, true) {
            let limit = OrderPlacement::Limit { price: self.price };
            broker.place(SymbolId::OWN, "", 1, 1.0, limit, false);
        }
    }
    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        self.heard.lock().unwrap_or_else(PoisonError::into_inner).fills.push(fill.clone());
    }
}

fn sim_limit(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn Strategy<OrderBrokerSimulator> + Send>, String> {
    Ok(Box::new(LimitOnce::of("sim", params)?))
}

fn core_limit(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String> {
    Ok(Box::new(LimitOnce::of("core", params)?))
}

/// Six hours of BTCUSDT on 15m and 1h, flat at 100 (high 100.2, low 99.8) but the 15m bar of 02:30, whose low is 98.5,
/// and so its hour's.
fn dip_store() -> Arc<dyn HistoryStore + Send + Sync> {
    let quarters: Vec<Bar> = (0..24)
        .map(|k| {
            let low = if k == 10 { 98.5 } else { 99.8 };
            Bar::ohlcv(START + k * QUARTER, 100.0, 100.2, low, 100.0, 1.0)
        })
        .collect();
    let store = HistoryStoreMemory::new();
    store.append_bars(VENUE, "BTCUSDT", QUARTERLY, &quarters, None).expect("the double stores");
    store
        .append_bars(VENUE, "BTCUSDT", HOURLY, &hours_of(&quarters), None)
        .expect("the double stores");
    Arc::new(store)
}

/// The run of [`LimitOnce`] at 99 on `word` over [`dip_store`], with or without the detail tape.
fn limit_run(word: EventsEngine, tag: &str, detail: bool) -> Result<TradingRecord, HarnessError> {
    let strategy = format!(
        "[strategy]\nfile = \"trend/backtest_single_ema_cross.rs\"\n[strategy.params]\ntag = \"{tag}\"\nprice = 99.0\n"
    );
    let text = probe_text_of(word, &["BTCUSDT"], 6, &strategy, "");
    let text = if detail { with_detail(&text) } else { text };
    let profile = ProfileBacktest::from_toml_str(&text)
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
        .with_stand_in(sim_limit)
        .with_stand_in_core(core_limit);
    run_backtest(&profile, dip_store())
}

/// What the run tagged `tag` heard on `engine`: each fill's time and price.
fn limit_fills(engine: &str, tag: &str) -> Vec<(i64, f64)> {
    let heard = heard(engine, tag, "BTCUSDT");
    let heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
    heard.fills.iter().map(|f| (f.timestamp, f.price)).collect()
}

/// **A detail bar inside the strategy's bar judges the slot's book on the core, at its own time**: a buy limit at 99
/// placed at the first hour's close meets the 02:30 15m bar's low of 98.5. On the core it fills at 99 stamped at that
/// 15m bar, and at the 02:00 hour's bar without the tape; the simulator's detail lane fills it as the core does, so
/// `both` finds the two engines agree.
#[test]
fn a_detail_bar_inside_the_strategys_bar_fills_its_order_at_its_own_time_on_the_core() {
    let dip = START + 2 * HOUR + 2 * QUARTER;
    limit_run(EventsEngine::Core, "limit-detail", true).expect("the core runs over the tape");
    assert_eq!(limit_fills("core", "limit-detail"), [(dip, 99.0)], "the 15m bar that reached it");
    limit_run(EventsEngine::Core, "limit-hours", false).expect("the core runs");
    assert_eq!(limit_fills("core", "limit-hours"), [(START + 2 * HOUR, 99.0)], "the hour's bar");
    limit_run(EventsEngine::Simulator, "limit-sim", true).expect("the simulator runs");
    assert_eq!(limit_fills("sim", "limit-sim"), [(dip, 99.0)], "the simulator's detail lane");
    let both = limit_run(EventsEngine::Both, "limit-both", true).expect("both run");
    let line = both.data_warnings.last().map(|w| w.words.clone()).unwrap_or_default();
    let agree = "run.events = \"both\": the simulator and the core agree on everything compared";
    assert!(line.starts_with(agree), "{line}");
}
