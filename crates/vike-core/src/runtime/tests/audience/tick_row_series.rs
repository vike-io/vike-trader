//! A tick step's series, kept in the tick row and read at its number.

use super::*;
use vike_order_sessions::OrderSessions;

// ---- a tick step's series, kept in the tick row ------------------------------------------------------

/// The open times of the history each quote tick's step lent, by the slot that heard it, in hearing order.
type Lent = Arc<Mutex<Vec<(usize, Vec<i64>)>>>;

/// Records, on every quote tick, its slot and the open times of the history its step lent (`LiveBroker::history`).
struct HistoryProbe {
    slot: usize,
    lent: Lent,
}

impl Strategy<LiveBroker<'_>> for HistoryProbe {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        let opens = broker.history().iter().map(|b| b.timestamp).collect();
        self.lent.lock().unwrap().push((self.slot, opens));
    }
}

/// One quote on `(sim, symbol)` through the real `Ingest::Quote` arm (the row found and resolved by `tick_row`).
fn quote_on(core: &mut CoreThread<RecordingClient<OrderSessions>>, symbol: &str, ts: i64) {
    core.dispatch(Ingest::Quote(QuoteUpdate {
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        quote: TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid: 99.0,
            ask: 101.0,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    }));
}

/// **A tick step lends the series its row keeps for it** (`runtime/tick_rows.rs`'s `TickRow::series`): what the step
/// asked the map per tick before, the pair's series at the hearer's interval, read as words. Three mounts on `sim`:
/// slot 0 on BTCUSDT 1m declaring ETHUSDT, slot 1 on ETHUSDT 5m, slot 2 on BTCUSDT 1m. ETHUSDT 1m is filed BEFORE the
/// first tick (the declared leg's history on an ETHUSDT tick), ETHUSDT 5m and BTCUSDT 1m only AFTER each pair's row has
/// ticked, and a bar is appended to a filed series between ticks: every quote lends each hearer exactly that history.
#[test]
fn a_tick_step_lends_the_series_its_row_keeps_filed_before_or_after_its_first_tick() {
    let lent: Lent = Arc::new(Mutex::new(Vec::new()));
    let probe = |controller_id: &str, symbol: &str, interval: &str, legs, slot| Mount {
        strategy: Box::new(HistoryProbe { slot, lent: Arc::clone(&lent) }).into(),
        ..mount(controller_id, symbol, interval, legs, None)
    };
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(probe("legs", "BTCUSDT", "1m", vec![MountLeg::same_venue("ETHUSDT")], 0)),
        extra_mounts: vec![
            probe("eth-5m", "ETHUSDT", "5m", Vec::new(), 1),
            probe("btc", "BTCUSDT", "1m", Vec::new(), 2),
        ],
        ..CoreConfig::default()
    });
    let bar = |open: i64| vike_marketdata::Bar::ohlcv(open, 1.0, 1.0, 1.0, 1.0, 1.0);
    let file = |core: &mut CoreThread<RecordingClient<OrderSessions>>,
                symbol: &str,
                interval: &str,
                opens: &[i64]| {
        let key = vike_model::SeriesKey::from_words("sim", symbol, interval).expect("sim");
        let id = core.series_id(key);
        core.hot.bars[id].seed(opens.iter().copied().map(bar).collect());
    };
    // each quote: every hearer of the pair, in mount order, lent the history its words name (empty: none filed)
    let mut ts = 0;
    let mut tick = |core: &mut CoreThread<RecordingClient<OrderSessions>>, symbol: &str| {
        ts += 1;
        lent.lock().unwrap().clear();
        quote_on(core, symbol, ts);
        let want: Vec<(usize, Vec<i64>)> = hearers(core, "sim", symbol, Audience::Tick)
            .into_iter()
            .map(|slot| {
                let m = core.hot.mounts[slot].as_ref().expect("a live hearer");
                let key = vike_model::SeriesKey::from_words("sim", symbol, &m.interval).ok();
                let history = key
                    .and_then(|k| core.hot.bars.get_index_of(&k))
                    .map(|id| &core.hot.bars[id].closed);
                (slot, history.map(|h| h.iter().map(|b| b.timestamp).collect()).unwrap_or_default())
            })
            .collect();
        let got = lent.lock().unwrap().clone();
        assert_eq!(got, want, "a {symbol} quote at {ts}: each hearer's lent history");
        got
    };
    file(&mut core, "ETHUSDT", "1m", &[0, 60_000]);
    assert_eq!(tick(&mut core, "ETHUSDT"), [(0, vec![0, 60_000]), (1, vec![])], "filed before");
    assert_eq!(tick(&mut core, "BTCUSDT"), [(0, vec![]), (2, vec![])], "none filed yet");
    file(&mut core, "ETHUSDT", "5m", &[0]);
    file(&mut core, "BTCUSDT", "1m", &[0, 60_000, 120_000]);
    assert_eq!(tick(&mut core, "ETHUSDT"), [(0, vec![0, 60_000]), (1, vec![0])], "filed after");
    let btc = [0, 60_000, 120_000];
    assert_eq!(tick(&mut core, "BTCUSDT"), [(0, btc.to_vec()), (2, btc.to_vec())], "filed after");
    let id =
        core.series_id(vike_model::SeriesKey::from_words("sim", "ETHUSDT", "1m").expect("sim"));
    core.hot.bars[id].push(bar(120_000));
    assert_eq!(
        tick(&mut core, "ETHUSDT")[0],
        (0, vec![0, 60_000, 120_000]),
        "a bar appended since"
    );
}

/// **A stamped tick reads its row at its number, and a number never decides which row** (`runtime/hot/tick_rows.rs`'s
/// `CoreThread::tick_row`). A row filed before the core's tick lane exists is numbered as it stands when the lane is
/// made; three more pairs are numbered before any tick of theirs, the last first; the first tick of the last-numbered
/// pair files the two before it in the lane's order, so every row stands at its pair's number. Interleaved stamped
/// ticks then find their rows with no lookup past them (the last row a lookup found stays where it was), and a tick
/// with another pair's number, one with a number past every row and one with none each find their own row by its names,
/// filing nothing twice. A pair no producer numbered is filed at the lane's next number.
#[test]
fn a_stamped_tick_reads_its_row_at_its_number_and_a_stale_number_never_moves_it() {
    let mut core = core_with(CoreConfig::default());
    let sim = |s: &str| vike_model::InstrumentKey::new(Venue::Sim, s);
    let row = |core: &mut CoreThread<RecordingClient<OrderSessions>>, at: usize, s: &str| {
        core.tick_row(at, Venue::Sim, vike_marketdata::Symbol::from(s))
    };
    let names = |core: &CoreThread<RecordingClient<OrderSessions>>| {
        core.hot.tick_rows.iter().map(|r| r.symbol.as_str().to_string()).collect::<Vec<_>>()
    };
    assert_eq!(row(&mut core, usize::MAX, "S0"), 0, "a row filed with no lane");
    let lanes = core.tick_lanes();
    assert_eq!(lanes.number(sim("S0")).index(), 0, "the lane numbers the row filed before it");
    let numbers = ["S3", "S2", "S1"].map(|s| lanes.number(sim(s)).index());
    assert_eq!(numbers, [1, 2, 3]);
    assert_eq!(row(&mut core, 3, "S1"), 3, "S1's first tick, at its number");
    assert_eq!(names(&core), ["S0", "S3", "S2", "S1"], "the pairs numbered before it filed first");
    let last = core.hot.tick_row_last;
    for _ in 0..3 {
        for (s, no) in [("S2", 2), ("S0", 0), ("S3", 1), ("S1", 3)] {
            assert_eq!(row(&mut core, no, s), no, "{s} at its number");
            assert_eq!(core.hot.tick_row_last, last, "{s}: no lookup past its number");
        }
    }
    assert_eq!(row(&mut core, 1, "S2"), 2, "another pair's number: its own row");
    assert_eq!(row(&mut core, 99, "S1"), 3, "a number past every row: its own row");
    let none = vike_execution::TickLaneNo::NONE.index();
    assert_eq!(row(&mut core, none, "S0"), 0, "no number: its own row");
    assert_eq!(names(&core), ["S0", "S3", "S2", "S1"], "nothing filed twice");
    assert_eq!(row(&mut core, none, "S4"), 4, "a pair no producer numbered");
    assert_eq!(lanes.number(sim("S4")).index(), 4, "filed at the lane's next number");
}
