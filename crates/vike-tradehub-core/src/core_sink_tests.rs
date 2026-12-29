//! The mount's one informational line per delayed stream (decision 0140), and the quote sides a
//! closed bar carries to the paper book (decision 0285).
use super::*;
use vike_execution::{ExecutionClient, Ingest, TickSender};
use vike_marketdata::Symbol;
use vike_model::OrderRequest;
use vike_model::Venue;
use vike_order_sessions::test_support::key;

/// One line per not-real-time stream, naming the symbol; a repeat, a flip back to real-time and a
/// real-time stream log nothing; another stream of the same symbol is its own stream.
#[tracing_test::traced_test]
#[test]
fn a_delayed_stream_is_announced_once_and_a_real_time_one_never() {
    let a = DelayAnnouncer::default();
    assert!(!a.note(
        "ibkr",
        "EUR.USD.IDEALPRO",
        vike_model::StreamWord::Lane(vike_model::StreamLabel::Quotes),
        StreamDelay::RealTime
    ));
    assert!(a.note(
        "ibkr",
        "AAPL.SMART.USD",
        vike_model::StreamWord::Lane(vike_model::StreamLabel::Quotes),
        StreamDelay::DELAYED
    ));
    assert!(!a.note(
        "ibkr",
        "AAPL.SMART.USD",
        vike_model::StreamWord::Lane(vike_model::StreamLabel::Quotes),
        StreamDelay::DELAYED
    ));
    assert!(!a.note(
        "ibkr",
        "AAPL.SMART.USD",
        vike_model::StreamWord::Lane(vike_model::StreamLabel::Quotes),
        StreamDelay::RealTime
    ));
    assert!(!a.note(
        "ibkr",
        "AAPL.SMART.USD",
        vike_model::StreamWord::Lane(vike_model::StreamLabel::Quotes),
        StreamDelay::Frozen
    ));
    assert!(a.note(
        "ibkr",
        "AAPL.SMART.USD",
        vike_model::StreamWord::from_word("1m").expect("a stream word"),
        StreamDelay::Frozen
    ));
    assert!(logs_contain("ibkr AAPL.SMART.USD quotes: market data is delayed"));
    assert!(logs_contain("ibkr AAPL.SMART.USD 1m: market data is frozen"));
    assert!(!logs_contain("EUR.USD.IDEALPRO"), "a real-time stream is never announced");
}

// ---- the quote sides a closed bar carries (decision 0285) ----

/// `[open, high, low, close]` of a side path, as bits.
fn ohlc(b: &Bar) -> [u64; 4] {
    [b.open, b.high, b.low, b.close].map(f64::to_bits)
}

fn bits(path: [f64; 4]) -> [u64; 4] {
    path.map(f64::to_bits)
}

/// A window's path opens at the quote standing when it began; a window no quote moved is that quote
/// alone; an older window is unknown; a quote with a side that is no price is skipped; and a series
/// whose day starts at 21:00 UTC is cut there, then re-cut when it moves (daylight saving).
#[test]
fn quote_side_paths_open_at_the_standing_quote_and_cut_where_the_series_does() {
    let mut p = QuoteSidePaths::new(60_000, 0);
    assert!(p.sides(0, 0).is_none(), "no quote yet");
    p.on_quote(1_000, 10.0, 11.0);
    p.on_quote(2_000, 9.0, 10.0);
    p.on_quote(3_000, 0.0, 12.0); // one side is no price: skipped
    p.on_quote(61_000, 12.0, 13.0); // the next window, opened at 9 / 10
    let w0 = p.sides(0, 0).expect("window 0 closed");
    assert_eq!(ohlc(&w0.bid), bits([10.0, 10.0, 9.0, 9.0]));
    assert_eq!(ohlc(&w0.ask), bits([11.0, 11.0, 10.0, 10.0]));
    let w1 = p.sides(60_000, 60_000).expect("window 1 folding");
    assert_eq!(ohlc(&w1.bid), bits([9.0, 12.0, 9.0, 12.0]));
    assert_eq!(ohlc(&w1.ask), bits([10.0, 13.0, 10.0, 13.0]));
    let quiet = p.sides(180_000, 180_000).expect("no quote moved window 3: 12 / 13 stood");
    assert_eq!(ohlc(&quiet.ask), bits([13.0; 4]));
    p.on_quote(250_000, 14.0, 15.0); // window 4: window 1 closes, windows 2 and 3 stood at 12 / 13
    assert_eq!(ohlc(&p.sides(120_000, 120_000).unwrap().bid), bits([12.0; 4]));
    assert!(p.sides(0, 0).is_none(), "older than the last closed window: unknown");

    let (hour, day) = (3_600_000, 86_400_000);
    let mut d = QuoteSidePaths::new(day, 21 * hour);
    d.on_quote(20 * hour, 1.0, 2.0); // the day that began at 21:00 the evening before
    d.on_quote(22 * hour, 3.0, 4.0); // a new day
    assert_eq!(d.sides(21 * hour - day, 0).unwrap().ask.close, 2.0);
    d.realign(22 * hour); // the venue's day now starts an hour later: what was folded goes
    assert!(d.sides(22 * hour, 0).is_none());
}

/// The series `(venue, symbol, interval)` names.
fn series(venue: &str, symbol: &str, interval: &str) -> SeriesKey {
    SeriesKey::from_words(venue, symbol, interval).expect("a series")
}

/// The sink a venue's feed arm builds, over a channel this test reads: the series is seeded at 0
/// (its 1m windows cut there), `quotes` arrive, then the closed bar of window 60 000.
fn closed_bar_after(venue: &str, symbol: &str, quotes: &[(i64, f64, f64)], bar: Bar) -> BarUpdate {
    let (bars, market, mut rx) = vike_execution::market_data_channel(64);
    let ticks = TickSender { ingest: bars.ingest.clone(), lanes: Default::default() };
    let sink = CoreLaneSink::new(bars, market, ticks);
    let key = series(venue, symbol, "1m");
    sink.seed_bars(key, vec![Bar::ohlcv(0, 1.0, 1.0, 1.0, 1.0, 1.0)]);
    for &(ts, bid, ask) in quotes {
        let quote = TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid,
            ask,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: symbol.into(),
        };
        sink.quote(key.instrument, quote);
    }
    sink.close_bar(key, bar);
    loop {
        if let Ingest::BarClose(update) = rx.try_recv().expect("the bar reached the bar lane") {
            return update;
        }
    }
}

/// A paper market order of `side` on `(venue, symbol)`, filled on `update`: its price, or the
/// book's refusal.
fn paper_market(venue: Venue, symbol: &str, side: i32, update: &BarUpdate) -> Result<f64, String> {
    paper_market_stated(venue, symbol, side, update, None)
}

/// [`paper_market`] on a book the engine told `symbol`'s contract value, when `stated` says one
/// (`ExecutionClient::on_contract_value`).
fn paper_market_stated(
    venue: Venue,
    symbol: &str,
    side: i32,
    update: &BarUpdate,
    stated: Option<vike_model::ContractValue>,
) -> Result<f64, String> {
    let mut book = vike_paper::ExecutionClientPaper::new(venue, symbol, 0.0, 0.0, 0.0);
    if let Some(value) = stated {
        book.on_contract_value(vike_marketdata::Symbol::new(symbol), value);
    }
    book.submit(
        &OrderRequest {
            order_client_id: key("m"),
            venue,
            symbol: symbol.into(),
            side,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        },
        &vike_order_sessions::test_support::table(),
    )
    .unwrap();
    let events: Vec<_> = std::iter::from_fn(|| book.poll_events()).collect();
    if let Some(why) = vike_execution::testing::rejection(&events) {
        return Err(why);
    }
    book.on_bar_sides(&update.bar, update.sides.as_deref());
    let fills = book.fills.lock().unwrap().clone();
    Ok(fills.first().expect("a market order fills on the next bar").price)
}

/// The owner's rule (2026-11-16) on a venue whose candles are TRADES or MIDS: the bar opens at
/// `print`, the venue's quote stands at `bid` / `ask`, and a paper market buy pays the ask and a sell
/// gets the bid, never the print (what it paid before).
fn crosses_the_spread(venue: Venue, symbol: &str, bid: f64, ask: f64, print: f64) {
    let bar = Bar::ohlcv(60_000, print, print, print, print, 1.0);
    let update = closed_bar_after(venue.word(), symbol, &[(61_000, bid, ask)], bar);
    assert!(update.sides.is_some(), "{venue}: the closed bar carries its quote sides");
    assert_eq!(paper_market(venue, symbol, 1, &update), Ok(ask), "{venue}: a buy pays the ask");
    assert_eq!(paper_market(venue, symbol, -1, &update), Ok(bid), "{venue}: a sell gets the bid");
    let bare = BarUpdate { sides: None, ..update };
    assert_eq!(paper_market(venue, symbol, 1, &bare), Ok(print), "{venue}: the bar alone");
}

#[test]
fn a_binance_paper_market_order_crosses_the_spread() {
    crosses_the_spread(Venue::Binance, "BTCUSDT", 99_990.0, 100_010.0, 100_000.0);
}

#[test]
fn a_bybit_paper_market_order_crosses_the_spread() {
    crosses_the_spread(Venue::Bybit, "BTCUSDT", 99_990.0, 100_010.0, 100_000.0);
}

#[test]
fn an_okx_paper_market_order_crosses_the_spread() {
    crosses_the_spread(Venue::Okx, "BTC-USDT-SWAP", 99_990.0, 100_010.0, 100_000.0);
}

#[test]
fn an_aster_paper_market_order_crosses_the_spread() {
    crosses_the_spread(Venue::Aster, "BTCUSDT.P", 99_990.0, 100_010.0, 100_000.0);
}

#[test]
fn a_hyperliquid_paper_market_order_crosses_the_spread() {
    crosses_the_spread(Venue::Hyperliquid, "BTC", 99_990.0, 100_010.0, 100_000.0);
}

#[test]
fn a_deribit_paper_market_order_crosses_the_spread() {
    crosses_the_spread(Venue::Deribit, "BTC_USDC-PERPETUAL", 99_990.0, 100_010.0, 100_000.0);
}

#[test]
fn an_alpaca_paper_market_order_crosses_the_spread() {
    crosses_the_spread(Venue::Alpaca, "AAPL", 229.98, 230.02, 230.0);
}

/// OANDA's candles are MIDS (`price=M`): 1.08500 with its quote at 1.08495 / 1.08505.
#[test]
fn an_oanda_paper_market_order_crosses_the_spread() {
    crosses_the_spread(Venue::Oanda, "EUR_USD", 1.08495, 1.08505, 1.08500);
}

/// IG's candles are MIDS too, and its closed candle carries the sides of IG's own quote. A paper book
/// refuses an IG epic until the engine states its contract size (read over ig's demo login, the
/// owner's ruling of 2026-11-16), in his words, and then crosses the spread like every venue.
#[test]
fn an_ig_candle_carries_its_quote_sides_and_the_paper_book_fills_the_epic_once_its_size_is_stated()
{
    let epic = "CS.D.EURUSD.MINI.IP";
    let bar = Bar::ohlcv(60_000, 1.08500, 1.08500, 1.08500, 1.08500, 1.0);
    let update = closed_bar_after("ig", epic, &[(61_000, 1.08495, 1.08505)], bar);
    let sides = update.sides.as_deref().expect("the IG candle carries its quote sides");
    assert_eq!((sides.bid.open, sides.ask.open), (1.08495, 1.08505));
    let refused =
        paper_market(Venue::Ig, epic, 1, &update).expect_err("an unstated IG epic is refused");
    assert!(refused.starts_with("no price: no demo login for ig"), "{refused}");
    let stated = Some(vike_model::ContractValue::linear(10_000.0));
    for (side, price) in [(1, 1.08505), (-1, 1.08495)] {
        assert_eq!(
            paper_market_stated(Venue::Ig, epic, side, &update, stated),
            Ok(price),
            "{side}"
        );
    }
}

/// No quote reached the series, or the interval has no fixed width: the bar closes with no sides and
/// fills as it always did; nothing is guessed.
#[test]
fn a_bar_with_no_quote_or_no_fixed_width_closes_with_no_sides() {
    let bar = Bar::ohlcv(60_000, 100.0, 100.0, 100.0, 100.0, 1.0);
    assert!(closed_bar_after("binance", "BTCUSDT", &[], bar.clone()).sides.is_none());
    let (bars, market, mut rx) = vike_execution::market_data_channel(64);
    let ticks = TickSender { ingest: bars.ingest.clone(), lanes: Default::default() };
    let sink = CoreLaneSink::new(bars, market, ticks);
    sink.seed_bars(series("binance", "BTCUSDT", "1w"), vec![bar.clone()]);
    let quote = TickQuote {
        timestamp: 61_000,
        local_timestamp: 0,
        bid: 99.0,
        ask: 101.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: Default::default(),
    };
    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT"), quote);
    sink.close_bar(series("binance", "BTCUSDT", "1w"), bar);
    let update = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|i| match i {
            Ingest::BarClose(u) => Some(u),
            _ => None,
        })
        .expect("the bar reached the bar lane");
    assert!(update.sides.is_none(), "a week has no fixed width: no sides");
}

/// **A bar comes typed and reaches the lanes under its key**: the close on the bar lane, the forming bar filed
/// under the very key it came with. A venue word this build does not know never reaches the sink: the key's one
/// text door refuses it where the words enter (no stand-in venue).
#[test]
fn a_typed_bar_reaches_the_lanes_under_its_key() {
    let (bars, market, mut rx) = vike_execution::market_data_channel(64);
    let state = std::sync::Arc::clone(&market.inner);
    let ticks = TickSender { ingest: bars.ingest.clone(), lanes: Default::default() };
    let sink = CoreLaneSink::new(bars, market, ticks);
    let bar = Bar::ohlcv(0, 1.0, 1.0, 1.0, 1.0, 1.0);
    for venue in ["no-such-venue", "Binance"] {
        assert!(SeriesKey::from_words(venue, "BTCUSDT", "1m").is_err(), "{venue} is no venue");
    }

    let key = series("binance", "BTCUSDT", "1m");
    sink.close_bar(key, bar.clone());
    sink.forming_bar(key, bar);
    let Some(Ingest::BarClose(update)) = rx.try_recv().ok() else {
        panic!("the close reached the bar lane")
    };
    assert_eq!(
        (update.venue, update.symbol, update.interval),
        (Venue::Binance, "BTCUSDT".into(), vike_marketdata::test_support::bar_interval("1m"))
    );
    assert!(
        state.state.lock().unwrap().forming.contains_key(&key),
        "the forming bar is filed under the typed key"
    );
}

// ---- ticks: typed once, series reached by number ----

fn quote_at(ts: i64, bid: f64, ask: f64, symbol: &str) -> TickQuote {
    TickQuote {
        timestamp: ts,
        local_timestamp: 0,
        bid,
        ask,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: symbol.into(),
    }
}

/// **A tick comes typed and is filed under its key**: each quote reaches the tick lane under the very key it came
/// with. A venue word this build does not know never reaches the sink: the key's one text door refuses it where
/// the words enter (no stand-in venue).
#[test]
fn a_typed_tick_is_filed_under_its_key() {
    let (bars, market, mut rx) = vike_execution::market_data_channel(64);
    let ticks = TickSender { ingest: bars.ingest.clone(), lanes: Default::default() };
    let sink = CoreLaneSink::new(bars, market, ticks);
    for venue in ["no-such-venue", "Bybit"] {
        assert!(Venue::from_word(venue).is_none(), "{venue} is no venue");
    }
    let key = InstrumentKey::new(Venue::Bybit, "ETHUSDT");
    sink.quote(key, quote_at(1, 1.0, 2.0, "ETHUSDT"));
    sink.quote(key, quote_at(2, 1.0, 2.0, "ETHUSDT"));
    for ts in [1, 2] {
        let Some(Ingest::Quote(update)) = rx.try_recv().ok() else {
            panic!("quote {ts} reached the tick lane")
        };
        assert_eq!(
            (update.venue, update.symbol, update.quote.timestamp),
            (key.venue, key.symbol, ts)
        );
    }
}

/// **A thousand series, and a quote reaches its own by number.** One 1m series per symbol is seen; quotes of
/// symbol 737 (typed) fold into that series alone: its closed bar carries the quotes' sides, its neighbour's
/// carries none.
#[test]
fn a_thousand_series_sink_folds_a_quote_into_its_own_series_and_no_other() {
    let (bars, market, mut rx) = vike_execution::market_data_channel(4096);
    let ticks = TickSender { ingest: bars.ingest.clone(), lanes: Default::default() };
    let sink = CoreLaneSink::new(bars, market, ticks);
    let names: Vec<String> = (0..1_000).map(|i| format!("S{i}USDT")).collect();
    for name in &names {
        sink.seed_bars(series("binance", name, "1m"), vec![Bar::ohlcv(0, 1.0, 1.0, 1.0, 1.0, 1.0)]);
    }
    while rx.try_recv().is_ok() {}
    let key = InstrumentKey::new(Venue::Binance, &names[737]);
    sink.quote(key, quote_at(61_000, 10.0, 11.0, &names[737]));
    sink.quote(key, quote_at(62_000, 9.0, 12.0, &names[737]));
    // the next window's first quote closes window 60 000
    sink.quote(key, quote_at(121_000, 9.5, 10.5, &names[737]));
    let mut closed = |name: &str| {
        sink.close_bar(series("binance", name, "1m"), Bar::ohlcv(60_000, 1.0, 1.0, 1.0, 1.0, 1.0));
        loop {
            if let Ingest::BarClose(update) = rx.try_recv().expect("the close reached the bar lane")
            {
                return update;
            }
        }
    };
    let own = closed(&names[737]);
    let sides = own.sides.expect("symbol 737's series folded its quotes");
    assert_eq!(ohlc(&sides.bid), bits([10.0, 10.0, 9.0, 9.0]));
    assert_eq!(ohlc(&sides.ask), bits([11.0, 12.0, 11.0, 12.0]));
    assert!(closed(&names[736]).sides.is_none(), "a neighbour's series saw none of them");
}

// ---- a live mount on TRADE-COUNT bars (`60t`, decision 0315): this sink to the core's count arm ----

mod count_bars {
    use std::sync::{Arc, Mutex};

    use super::*;
    use vike_core::history::CoreStepper;
    use vike_core::{CoreConfig, Mount};
    use vike_execution::rebalance::RebalanceBroken;
    use vike_execution::{Account, BalanceMode, Engine};
    use vike_marketdata::TradeCountFold;
    use vike_model::{
        AccountTier, Fill, OrderBroker, OrderEvent, OrderEventKind, OrderPlacement,
        RebalanceOptions, RefusalOrderDenial, RiskLimits, Strategy, SymbolId, TradeClosedRow,
    };
    use vike_risk::RiskGate;

    const SYMBOL: &str = "BTCUSDT";

    /// The `60t` bars of 1 500 trades and their closes: an LCG price, a trade every 7 to 19 ms, and trades 600 to 719
    /// in one millisecond, so bars 10 and 11 open and close there (the burst).
    fn count_bars() -> (Vec<Bar>, Vec<i64>) {
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        let mut noise = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5
        };
        let (mut price, mut timestamp) = (30_000.0, 1_577_836_800_000);
        let tape: Vec<TickTrade> = (0..1_500)
            .map(|k| {
                price += 25.0 * noise();
                if !(600 < k && k < 720) {
                    timestamp += 7 + (k % 13) as i64;
                }
                let size = 0.5 + noise();
                let symbol = Symbol::default();
                TickTrade {
                    timestamp,
                    local_timestamp: 0,
                    price,
                    size,
                    is_buyer_maker: false,
                    symbol,
                }
            })
            .collect();
        TradeCountFold::from_trades(&tape, 60, 0)
    }

    /// What one hook read: the hook, its event's time, `now()`, the equity bits at a decision, the closed trades.
    type Read = (&'static str, i64, i64, u64, Vec<TradeClosedRow>);
    /// A fill's stamp, side and size, price and commission bits.
    type FillBits = (i64, i32, u64, u64, u64);
    /// One run: every read, every fill, the final equity's bits.
    type Run = (Vec<Read>, Vec<FillBits>, u64);

    /// At the decision on bar `.0` a market order of side `.1` and size `.2`: in, add, out and a flip into the burst
    /// (bar 9's order fills at bar 10's open, which bar 11 shares), out of it on bar 10, in again, out.
    const PLAN: &[(usize, i32, f64)] = &[
        (2, 1, 2.0),
        (5, 1, 1.0),
        (7, -1, 2.5),
        (9, -1, 1.5),
        (10, 1, 0.5),
        (14, 1, 2.0),
        (18, -1, 1.0),
    ];

    struct Script {
        decisions: usize,
        reads: Arc<Mutex<Vec<Read>>>,
        fills: Arc<Mutex<Vec<FillBits>>>,
    }

    impl Script {
        fn read<B: OrderBroker>(&self, hook: &'static str, at: i64, equity: u64, b: &B) {
            let rows = b.closed_trades().expect("a live mount keeps a ledger").to_vec();
            self.reads.lock().unwrap().push((hook, at, b.now(), equity, rows));
        }
    }

    impl<B: OrderBroker> Strategy<B> for Script {
        fn on_bar(&mut self, b: &mut B, bar: &Bar) {
            self.read("bar", bar.timestamp, b.equity().to_bits(), b);
            if let Some(&(_, side, qty)) = PLAN.iter().find(|s| s.0 == self.decisions) {
                b.place(SymbolId::OWN, "", side, qty, OrderPlacement::Market, false);
            }
            self.decisions += 1;
        }
        fn on_fill(&mut self, b: &mut B, fill: &Fill) {
            self.read("fill", fill.timestamp, 0, b);
            let bits = (fill.size.to_bits(), fill.price.to_bits(), fill.commission.to_bits());
            self.fills.lock().unwrap().push((fill.timestamp, fill.side, bits.0, bits.1, bits.2));
        }
    }

    /// A paper core with `strategy` mounted on `sim`/`BTCUSDT`/`60t` (`fill = "close"` when `at_close`).
    fn stepper(
        strategy: Box<dyn for<'a> Strategy<vike_core::LiveBroker<'a>> + Send>,
        at_close: bool,
        start: i64,
    ) -> CoreStepper<vike_paper::ExecutionClientPaper> {
        let client =
            vike_paper::ExecutionClientPaper::new(Venue::Sim, SYMBOL, 0.0002, 0.0002, 0.0007);
        let account = Account::new(1.0, Venue::Sim, None, BalanceMode::Delta);
        let mut engine =
            Engine::new(account, RiskGate::new(RiskLimits::new()), client, Venue::Sim, SYMBOL);
        engine.set_tier(AccountTier::Paper);
        let mount = Mount {
            order_client_id_code: None,
            account: None,
            symbols: Vec::new(),
            controller_id: Some("counter".to_string()),
            underlying_symbol: None,
            venue: Venue::Sim,
            symbol: SYMBOL.to_string(),
            interval: "60t".to_string(),
            strategy: strategy.into(),
        };
        let closers = if at_close { vec![vike_model::MountId::new("counter")] } else { Vec::new() };
        let config = CoreConfig {
            seed_cash: 100_000.0,
            strategy: Some(mount),
            mount_fills_at_close: closers.into_iter().collect(),
            ..CoreConfig::default()
        };
        CoreStepper::new(engine, Vec::new(), config, start)
    }

    /// Each bar's close: the clock at it, then `fold`, a drain-loop boundary and every deadline before the next.
    fn each_close(
        stepper: &mut CoreStepper<vike_paper::ExecutionClientPaper>,
        closes: &[i64],
        mut fold: impl FnMut(&mut CoreStepper<vike_paper::ExecutionClientPaper>, usize),
    ) {
        for (k, &close) in closes.iter().enumerate() {
            stepper.at(close);
            fold(stepper, k);
            stepper.boundary();
            let next = closes.get(k + 1).copied().unwrap_or(i64::MAX);
            while let Some(due) = stepper.next_deadline().filter(|&d| d < next) {
                stepper.at(due.max(close));
                stepper.boundary();
            }
        }
    }

    /// The bars fed to the core as a LIVE core gets them: each through this sink's `close_count_bar`, the message it
    /// sends folded by the core's per-message door (`CoreStepper::send`, the `dispatch` arm a running core runs).
    fn through_the_sink(
        stepper: &mut CoreStepper<vike_paper::ExecutionClientPaper>,
        bars: &[Bar],
        closes: &[i64],
    ) {
        let (bar_lane, market, mut rx) = vike_execution::market_data_channel(4);
        let ticks = TickSender { ingest: bar_lane.ingest.clone(), lanes: Default::default() };
        let sink = CoreLaneSink::new(bar_lane, market, ticks);
        let key = series("sim", SYMBOL, "60t");
        each_close(stepper, closes, |stepper, k| {
            sink.close_count_bar(key, bars[k].clone(), closes[k]);
            while let Ok(msg) = rx.try_recv() {
                stepper.send(msg);
            }
        });
    }

    /// The same bars through the history stepper's count door (`CoreStepper::count_series`, `count_moment`).
    fn through_the_count_door(
        stepper: &mut CoreStepper<vike_paper::ExecutionClientPaper>,
        bars: &[Bar],
        closes: &[i64],
    ) {
        let key = vike_model::SeriesKey::from_words("sim", SYMBOL, "60t").expect("roster words");
        let id = stepper.count_series(key, Arc::new(bars.to_vec()), Arc::new(closes.to_vec()));
        each_close(stepper, closes, |stepper, _| stepper.count_moment(&id));
    }

    fn run(at_close: bool, live: bool) -> Run {
        let (bars, closes) = count_bars();
        let (reads, fills) = (Arc::default(), Arc::default());
        let script = Script { decisions: 0, reads: Arc::clone(&reads), fills: Arc::clone(&fills) };
        let mut stepper = stepper(Box::new(script), at_close, bars[0].timestamp);
        if live {
            through_the_sink(&mut stepper, &bars, &closes);
        } else {
            through_the_count_door(&mut stepper, &bars, &closes);
        }
        assert_eq!(stepper.fault(), None, "the core faulted");
        let equity = stepper.finish().portfolio.equity.to_bits();
        let reads = reads.lock().unwrap().clone();
        let fills = fills.lock().unwrap().clone();
        (reads, fills, equity)
    }

    /// **A live mount on `60t` fed count bars through this sink hears what the history stepper's count door hears**
    /// (the backtest's, `crates/vike-simulator/tests/parity/count_bars_live_parity.rs`): the same hooks, `now()` at
    /// each bar's own close, the same fills, the same equity at every decision and at the end and the same closed
    /// trades, bar indices included, bit for bit, at the next open and under `fill = "close"`, over a tape whose
    /// burst makes two bars of one millisecond.
    #[test]
    fn a_count_mount_fed_through_the_sink_hears_what_the_count_door_hears() {
        let (bars, closes) = count_bars();
        assert_eq!((bars[10].timestamp, closes[10]), (bars[11].timestamp, closes[11]), "the burst");
        for at_close in [false, true] {
            let (door, live) = (run(at_close, false), run(at_close, true));
            let decided: Vec<(i64, i64)> =
                live.0.iter().filter(|r| r.0 == "bar").map(|r| (r.1, r.2)).collect();
            let expected: Vec<(i64, i64)> =
                bars.iter().zip(&closes).map(|(b, &c)| (b.timestamp, c)).collect();
            assert_eq!(
                decided, expected,
                "at_close {at_close}: every bar steps, now() at its close"
            );
            assert_eq!(live.1.len(), PLAN.len(), "at_close {at_close}: every order fills");
            for (k, (d, l)) in door.0.iter().zip(&live.0).enumerate() {
                assert_eq!(d, l, "at_close {at_close}: hook {k}, the count door then live");
            }
            assert_eq!(door, live, "at_close {at_close}");
        }
    }

    /// Rebalances its own symbol to half its equity at the decision on bar 2 and records what it hears.
    struct Rebalancer {
        decisions: usize,
        events: Arc<Mutex<Vec<String>>>,
    }

    impl<B: OrderBroker> Strategy<B> for Rebalancer {
        fn on_bar(&mut self, b: &mut B, _bar: &Bar) {
            if self.decisions == 2 {
                b.rebalance("half", &[(SymbolId::OWN, 0.5)], RebalanceOptions::default());
            }
            self.decisions += 1;
        }
        fn on_order_event(&mut self, _b: &mut B, event: &OrderEvent) {
            self.events.lock().unwrap().push(format!("{:?}", event.kind));
        }
        fn on_fill(&mut self, _b: &mut B, fill: &Fill) {
            self.events.lock().unwrap().push(format!("fill at {}", fill.timestamp));
        }
    }

    /// **A rebalance on a live count mount is refused by name** (the owner's Т3, 2026-12-02), as the backtest and the
    /// count door refuse it: one `Denied` in `RebalanceBroken::CountBars`' words, nothing sent.
    #[test]
    fn a_rebalance_on_a_live_count_mount_is_refused_by_name() {
        let (bars, closes) = count_bars();
        let events = Arc::default();
        let rebalancer = Rebalancer { decisions: 0, events: Arc::clone(&events) };
        let mut stepper = stepper(Box::new(rebalancer), false, bars[0].timestamp);
        through_the_sink(&mut stepper, &bars, &closes);
        assert_eq!(stepper.fault(), None, "the core faulted");
        drop(stepper.finish());
        let denial = RefusalOrderDenial::BrokenRebalance;
        let error =
            RebalanceBroken::CountBars.checked_error().unwrap_or_else(|| denial.error_code());
        let refused =
            OrderEventKind::Denied { error: vike_errors::NestedError::new(error), denial };
        assert_eq!(*events.lock().unwrap(), [format!("{refused:?}")], "one refusal, nothing sent");
    }
}

/// **Every closed bar carries its series' number on the core's bar lane**: a time bar, a trade-count bar and a `1w` bar
/// (no fixed width, so no quote sides) each carry the number the lane handed its row when the series was first seen,
/// the same on every later bar of the series and what any clone of the sink's `BarSender` answers for its key; three
/// series, the three dense numbers.
#[test]
fn a_time_a_count_and_a_week_bar_each_carry_their_rows_number() {
    let (bars, market, mut rx) = vike_execution::market_data_channel(64);
    let lane = bars.clone();
    let ticks = TickSender { ingest: bars.ingest.clone(), lanes: Default::default() };
    let sink = CoreLaneSink::new(bars, market, ticks);
    let (minute, count, week) = (
        series("binance", "BTCUSDT", "1m"),
        series("binance", "BTCUSDT", "60t"),
        series("binance", "ETHUSDT", "1w"),
    );
    let bar = |ts| Bar::ohlcv(ts, 1.0, 1.0, 1.0, 1.0, 1.0);
    sink.close_bar(minute, bar(0));
    sink.close_count_bar(count, bar(0), 5);
    sink.close_bar(week, bar(0));
    sink.close_bar(minute, bar(60_000));
    let carried: Vec<(SeriesKey, SeriesLaneNo)> = std::iter::from_fn(|| rx.try_recv().ok())
        .map(|i| match i {
            Ingest::BarClose(u) => (u.key(), u.lane),
            Ingest::CountBarClose { update, .. } => (update.key(), update.lane),
            other => panic!("only closed bars: {other:?}"),
        })
        .collect();
    let numbered = |key: SeriesKey| (key, lane.series_no(key));
    assert_eq!(carried, [numbered(minute), numbered(count), numbered(week), numbered(minute)]);
    assert_eq!(carried.iter().map(|(_, no)| no.index()).collect::<Vec<_>>(), [0, 1, 2, 0]);
}

/// **Every quote, trade and book carries its pair's number on the core's tick lane**: the number the lane handed the
/// pair's row at its first tick (a pair whose series was seen first included), the same on every later tick of the
/// pair whatever its kind, and what any clone of the sink's `TickSender` answers for its key; two pairs interleaved,
/// the two dense numbers in first-tick order.
#[test]
fn a_quote_a_trade_and_a_book_each_carry_their_pairs_number() {
    let (bars, market, mut rx) = vike_execution::market_data_channel(64);
    let ticks = TickSender { ingest: bars.ingest.clone(), lanes: Default::default() };
    let lane = ticks.clone();
    let sink = CoreLaneSink::new(bars, market, ticks);
    let (eth, btc) = (
        InstrumentKey::new(Venue::Binance, "ETHUSDT"),
        InstrumentKey::new(Venue::Binance, "BTCUSDT"),
    );
    // BTCUSDT's series is seen before any tick: its row holds no number until its first tick
    sink.seed_bars(
        series("binance", "BTCUSDT", "1m"),
        vec![Bar::ohlcv(0, 1.0, 1.0, 1.0, 1.0, 1.0)],
    );
    let trade = |price| TickTrade {
        timestamp: 1,
        local_timestamp: 0,
        price,
        size: 1.0,
        is_buyer_maker: false,
        symbol: Symbol::default(),
    };
    sink.quote(eth, quote_at(1, 99.0, 101.0, "ETHUSDT"));
    sink.trade(btc, trade(100.0));
    sink.book(eth, std::sync::Arc::new(L2Book::new(0.01)));
    sink.quote(btc, quote_at(2, 99.0, 101.0, "BTCUSDT"));
    sink.trade(eth, trade(100.0));
    let carried: Vec<(InstrumentKey, TickLaneNo)> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|i| match i {
            Ingest::Quote(u) => Some((InstrumentKey { venue: u.venue, symbol: u.symbol }, u.lane)),
            Ingest::Trade(u) => Some((InstrumentKey { venue: u.venue, symbol: u.symbol }, u.lane)),
            Ingest::Book(u) => Some((InstrumentKey { venue: u.venue, symbol: u.symbol }, u.lane)),
            Ingest::BarSeed(_) => None,
            other => panic!("only ticks and the seed: {other:?}"),
        })
        .collect();
    let numbered = |key: InstrumentKey| (key, lane.pair_no(key));
    assert_eq!(
        carried,
        [numbered(eth), numbered(btc), numbered(eth), numbered(btc), numbered(eth)]
    );
    assert_eq!(carried.iter().map(|(_, no)| no.index()).collect::<Vec<_>>(), [0, 1, 0, 1, 0]);
}

/// A bars fill reaching the core lane sink (decision 0344) is ONE `Ingest::BarFill` of its series with its bars in
/// order, never its bars as closes.
#[test]
fn a_fill_reaching_the_core_lane_sink_is_one_bar_fill() {
    let (bars, market, mut rx) = vike_execution::market_data_channel(64);
    let ticks = TickSender { ingest: bars.ingest.clone(), lanes: Default::default() };
    let sink = CoreLaneSink::new(bars, market, ticks);
    let series = series("binance", "BTCUSDT", "1m");
    let fill = vec![
        Bar::ohlcv(60_000, 2.0, 2.0, 2.0, 2.0, 1.0),
        Bar::ohlcv(120_000, 3.0, 3.0, 3.0, 3.0, 1.0),
    ];
    sink.fill_bars(series, fill.clone());
    let carried: Vec<Ingest> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    let [Ingest::BarFill(seed)] = &carried[..] else {
        panic!("one bars fill, no close: {carried:?}");
    };
    let SeriesKey { instrument, interval } = series;
    assert_eq!(
        (seed.venue, seed.symbol, seed.interval),
        (instrument.venue, instrument.symbol, interval)
    );
    assert_eq!(seed.bars, fill);
}
