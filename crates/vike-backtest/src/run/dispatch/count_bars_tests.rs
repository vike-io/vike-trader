//! **A trade-count run (`"5t"`, decision 0315) over a stored tape**: its bars are the law's (`TradeCountFold` over the
//! whole tape, numbered from the first live-recorded trade, an archive's older rows numbered backward), whatever window
//! reads them; a burst in one millisecond is several bars; a walk's windows keep each bar's close; a tick run reads
//! the bar run's closed bars at their closing trades; and a series with no live tape, or a second series beside the
//! word, is refused by name.

use super::*;
use crate::run::refusals::RefusalBacktestProfileId;
use crate::run::tick_replay::{TickReplayConfig, replay_ticks};
use std::sync::Mutex;
use vike_marketdata::{TickTrade, TradeCountFold};
use vike_model::OrderBroker;
use vike_model::SeriesOrigin;
use vike_model::SymbolId;
use vike_model::Venue;
use vike_store::HistoryStoreDataFusion;

// Not binance: its books count from the instant they took single fills (the last test here).
const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Bybit);
const SYMBOL: &str = "BTCUSDT";
const DAY: i64 = 86_400_000;
const N: u32 = 5;

fn trade(ts: i64, k: usize) -> TickTrade {
    TickTrade {
        timestamp: ts,
        local_timestamp: 0,
        price: 100.0 + (k % 7) as f64 - 0.5 * (k % 3) as f64,
        size: 1.0 + (k % 4) as f64,
        is_buyer_maker: false,
        symbol: SYMBOL.into(),
    }
}

/// Day 0: 13 archive trades (no live key). Day 1: the live tape, 21 trades, then a burst of 15 in one millisecond
/// (ordinals 21 to 35), then 9 more. Day 2: 24 live trades. Every trade in tape order.
fn tape() -> (Vec<TickTrade>, Vec<TickTrade>, Vec<TickTrade>) {
    let mut k = 0;
    let mut next = |ts: i64| {
        k += 1;
        trade(ts, k)
    };
    let archive: Vec<TickTrade> = (0..13).map(|i| next(1_000 + i * 997)).collect();
    let mut live: Vec<TickTrade> = (0..21).map(|i| next(DAY + 500 + i * 1_013)).collect();
    live.extend((0..15).map(|_| next(DAY + 40_000)));
    live.extend((0..9).map(|i| next(DAY + 41_000 + i * 2_011)));
    let later: Vec<TickTrade> = (0..24).map(|i| next(2 * DAY + 300 + i * 1_499)).collect();
    (archive, live, later)
}

fn live_key(rows: &[TickTrade], seq: u64) -> String {
    let (first, last) = (rows[0].timestamp, rows[rows.len() - 1].timestamp);
    format!("live-{VENUE}-{SYMBOL}-trade-{first}-{last}-{seq}")
}

/// The tape stored, and every trade of it in order.
fn stored() -> (tempfile::TempDir, Arc<dyn HistoryStore + Send + Sync>, Vec<TickTrade>) {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let (archive, live, later) = tape();
    store.append_trades(VENUE, SYMBOL, &archive, Some("binance-archive:day-0")).unwrap();
    store.append_trades(VENUE, SYMBOL, &live, Some(&live_key(&live, 0))).unwrap();
    store.append_trades(VENUE, SYMBOL, &later, Some(&live_key(&later, 1))).unwrap();
    let all = [archive, live, later].concat();
    (dir, Arc::new(store), all)
}

/// A `buy_hold` profile on `"5t"` bars of `symbols` (a TOML list's body) over `[from, to]`, `extra` appended.
fn count_toml(from: i64, to: i64, symbols: &str, kind: &str, extra: &str) -> String {
    format!(
        r#"
[data]
venue = "{VENUE}"
symbols = [{symbols}]
kind = "{kind}"
interval = "{N}t"
from = "{from}"
to = "{to}"

[account]
initial_capital = 1000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
symbol = "{SYMBOL}"
{extra}"#
    )
}

fn count_profile(from: i64, to: i64, extra: &str) -> ProfileBacktest {
    let toml = count_toml(from, to, &format!("\"{SYMBOL}\""), "bar", extra);
    ProfileBacktest::from_toml_str(&toml).unwrap().with_stand_in(vike_strategy_lab::stand_in)
}

/// The law over the whole tape, numbered from the live origin (the archive's 13 rows are ordinals −13 … −1), cut to
/// the bars that open at or after `from` and close by `to`.
fn law(all: &[TickTrade], from: i64, to: i64) -> (Vec<Bar>, Vec<i64>) {
    let (bars, closes) = TradeCountFold::from_trades(all, N, -13);
    bars.into_iter()
        .zip(closes)
        .filter(|(bar, close)| bar.timestamp >= from && *close <= to)
        .unzip()
}

#[test]
fn the_bars_are_the_law_whatever_window_reads_them() {
    let (_dir, store, all) = stored();
    let windows = [
        (DAY + 500, 3 * DAY),           // from the origin
        (DAY + 3_000, 2 * DAY + 9_000), // a start off an edge, an end inside day 2
        (0, 3 * DAY),                   // from the archive, across the origin
        (5_000, DAY + 40_000),          // ends inside the burst's millisecond
    ];
    for (from, to) in windows {
        let profile = count_profile(from, to, "");
        let (series, _, closes) =
            load_profile_bars(&profile, &store, None, &mut Vec::new()).unwrap();
        let (bars, want_closes) = law(&all, from, to);
        assert!(!bars.is_empty(), "[{from}, {to}]");
        assert_eq!(series.len(), 1);
        assert_eq!(series[0].1, bars, "[{from}, {to}]: the bars");
        assert_eq!(closes, Some(want_closes), "[{from}, {to}]: the closes");
    }
}

/// The 15 trades in one millisecond close bars that open (and close) there: several bars at one instant, each its own.
#[test]
fn a_burst_in_one_millisecond_is_several_bars() {
    let (_dir, store, _) = stored();
    let profile = count_profile(DAY + 500, 3 * DAY, "");
    let (series, _, closes) = load_profile_bars(&profile, &store, None, &mut Vec::new()).unwrap();
    let closes = closes.unwrap();
    let in_burst = series[0]
        .1
        .iter()
        .zip(&closes)
        .filter(|(b, c)| b.timestamp == DAY + 40_000 && **c == DAY + 40_000);
    assert_eq!(in_burst.count(), 2, "ordinals 25..30 and 30..35 lie inside the burst (21..36)");
}

/// A run decides on every count bar, the burst's two included: one equity point per bar, at its open.
#[test]
fn a_run_steps_every_count_bar() {
    let (_dir, store, all) = stored();
    let (from, to) = (DAY + 500, 3 * DAY);
    let result = run_backtest(&count_profile(from, to, ""), store).unwrap();
    let (bars, _) = law(&all, from, to);
    let opens: Vec<i64> = bars.iter().map(|b| b.timestamp).collect();
    assert_eq!(result.equity_timestamp, opens);
}

/// A walk's windows are views of the one held series, and each keeps its bars' closes.
#[test]
fn a_walks_windows_keep_their_bars_closes() {
    let (_dir, store, all) = stored();
    let (from, to) = (0, 3 * DAY);
    let profile = count_profile(from, to, "\n[walkforward]\nn_splits = 2\n");
    let held =
        crate::walkforward::runner::held_bars_preflight(&profile, &store, "a walk", None).unwrap();
    let (_, want) = law(&all, from, to);
    let series = &held.series[0].1;
    assert_eq!(series.closes(), Some(&want[..]));
    let window = series.slice(3..7);
    assert_eq!(window.closes(), Some(&want[3..7]), "a window keeps its bars' closes");
    let report = crate::walkforward::runner::run_walkforward(&profile, store).unwrap();
    assert_eq!(report.steps.len(), 2, "the walk runs over the count bars");
}

#[test]
fn a_series_with_no_live_tape_is_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let (archive, _, _) = tape();
    store.append_trades(VENUE, SYMBOL, &archive, Some("binance-archive:day-0")).unwrap();
    let err = run_backtest(&count_profile(0, DAY, ""), Arc::new(store)).unwrap_err();
    match err {
        HarnessError::Validation(refusal) => {
            assert_eq!(
                refusal.id(),
                RefusalBacktestProfileId::DataIntervalCountNoLiveTape,
                "{refusal}"
            );
        }
        other => panic!("{other}"),
    }
}

#[test]
fn a_second_series_or_a_tick_lanes_time_keys_beside_a_count_word_are_refused_by_name() {
    let one = format!("\"{SYMBOL}\"");
    let two = count_toml(0, DAY, &format!("{one}, \"ETHUSDT\""), "bar", "");
    let tick = count_toml(0, DAY, &one, "tick", "");
    assert!(ProfileBacktest::from_toml_str(&tick).is_ok(), "the tick lane runs count bars");
    let engine = |key: &str| {
        tick.replace(
            "initial_capital = 1000.0",
            &format!("initial_capital = 1000.0\n\n[run]\n{key}"),
        )
    };
    let (seeded, late) = (engine("seed_bar_interval_ms = 60000"), engine("feed_latency = true"));
    for toml in [two, seeded, late] {
        match ProfileBacktest::from_toml_str(&toml) {
            Err(HarnessError::Validation(refusal)) => {
                assert_eq!(
                    refusal.id(),
                    RefusalBacktestProfileId::DataIntervalCountBeside,
                    "{refusal}"
                );
            }
            other => panic!("{toml}: {:?}", other.err()),
        }
    }
}

/// A Binance USDⓈ-M run starting before its tape took single fills (2026-08-02T22:16:00.572Z) is refused by name: the
/// trades before it are aggregated, and one tick is one single fill.
#[test]
fn a_run_over_aggregated_trades_is_refused_by_name() {
    let since: i64 = 1_785_708_960_572;
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let rows: Vec<TickTrade> =
        (0..20).map(|k| trade(since - 10_000 + k * 1_000, k as usize)).collect();
    let key =
        format!("live-binance-BTCUSDT.P-trade-{}-{}-0", rows[0].timestamp, rows[19].timestamp);
    store
        .append_trades(SeriesOrigin::venue(Venue::Binance), "BTCUSDT.P", &rows, Some(&key))
        .unwrap();
    let toml = count_toml(since - 10_000, since + 10_000, "\"BTCUSDT.P\"", "bar", "")
        .replace(&format!("venue = \"{VENUE}\""), "venue = \"binance\"");
    let profile =
        ProfileBacktest::from_toml_str(&toml).unwrap().with_stand_in(vike_strategy_lab::stand_in);
    let refused = run_backtest(&profile, Arc::new(store)).unwrap_err().to_string();
    assert!(refused.contains("data.trade_ordinal.aggregated"), "{refused}");
    assert!(refused.contains("count bars start at 2026-08-02T22:16:00.572Z"), "{refused}");
}

/// What a run's strategy read each time its closed bars grew: how many of its trades it had heard before that hook (a
/// tick run's; a bar run hears none), `now()`, and the closed bars.
type Grew = (usize, i64, Vec<Bar>);

/// Reads the closed bars at every bar (a bar run) or trade (a tick run), noting each time they grew.
struct Probe {
    trades: usize,
    grew: Arc<Mutex<Vec<Grew>>>,
}

impl Probe {
    fn read<B: OrderBroker>(&self, b: &B) {
        let bars = b.bars(SymbolId::OWN);
        let mut grew = self.grew.lock().unwrap();
        if grew.last().map_or(0, |g| g.2.len()) != bars.len() {
            grew.push((self.trades, b.now(), bars.to_vec()));
        }
    }
}

impl<B: OrderBroker> Strategy<B> for Probe {
    fn on_bar(&mut self, b: &mut B, _: &Bar) {
        self.read(b);
    }
    fn on_tick_trade(&mut self, b: &mut B, _: &TickTrade) {
        self.read(b);
        self.trades += 1;
    }
}

/// The probe's reads over `[from, to]`: a bar run's (the harness's held series, `run_counted`) or a tick run's
/// (`replay_ticks` on the count seed).
fn reads(store: &Arc<dyn HistoryStore + Send + Sync>, from: i64, to: i64, tick: bool) -> Vec<Grew> {
    let grew = Arc::new(Mutex::new(Vec::new()));
    let probe = Probe { trades: 0, grew: Arc::clone(&grew) };
    let profile = count_profile(from, to, "");
    let params = StrategyEngineConfig { cash: 1000.0, ..StrategyEngineConfig::default() };
    if tick {
        let config = TickReplayConfig {
            venue: VENUE.to_string(),
            symbols: vec![SYMBOL.to_string()],
            range: profile.range().unwrap(),
            seed_bar_interval_ms: None,
            seed_bar_count: Some(N),
            params,
            snap_to_properties: false,
            feed_latency: false,
            series: None,
            reference: Vec::new(),
            mark: Vec::new(),
            feed_status: false,
        };
        replay_ticks(Arc::clone(store), probe, config).unwrap();
    } else {
        let (series, _, closes) =
            load_profile_bars(&profile, store, None, &mut Vec::new()).unwrap();
        StrategyEngine::new_shared(held_series(series, closes), probe, params).run_counted();
    }
    grew.lock().unwrap().clone()
}

/// A tick run and a bar run over one tape read the same closed bars, the tick run from each bar's closing trade on:
/// the trade before it, one in the same millisecond included (the burst closes three bars in one), still reads the
/// bars before it (decision 0315's point 7).
#[test]
fn a_tick_run_reads_the_bar_runs_closed_bars_from_their_closing_trades() {
    let (_dir, store, all) = stored();
    let windows = [(DAY + 500, 3 * DAY), (DAY + 3_000, 2 * DAY + 9_000), (5_000, DAY + 40_000)];
    for (from, to) in windows {
        let (bar, tick) = (reads(&store, from, to, false), reads(&store, from, to, true));
        let (bars, closes) = law(&all, from, to);
        assert_eq!(bar.len(), bars.len(), "[{from}, {to}]: the bar run steps every bar");
        // the engine hands a strategy each bar tagged with its bare symbol (`BarSeriesShared::tagged`)
        let tagged: Vec<Bar> =
            bars.into_iter().map(|b| Bar { symbol: Some(SYMBOL.into()), ..b }).collect();
        assert_eq!(bar.last().map(|g| &g.2), Some(&tagged), "[{from}, {to}]: the law's bars");
        let seen = |g: &[Grew]| g.iter().map(|(_, now, b)| (*now, b.clone())).collect::<Vec<_>>();
        assert_eq!(
            seen(&tick),
            seen(&bar),
            "[{from}, {to}]: the same closed bars at the same instants"
        );
        let nows: Vec<i64> = tick.iter().map(|g| g.1).collect();
        assert_eq!(nows, closes, "[{from}, {to}]: each read at its bar's close");
        // the law's closing trades, counted among the window's trades as the tick run hears them
        let first = all.iter().filter(|t| t.timestamp < from).count() as i64 - 13;
        let mut fold = TradeCountFold::new(N, first);
        let window = all.iter().filter(|t| (from..=to).contains(&t.timestamp));
        let closing: Vec<usize> =
            window.enumerate().filter_map(|(i, t)| fold.push(t).map(|_| i)).collect();
        let heard: Vec<usize> = tick.iter().map(|g| g.0).collect();
        assert_eq!(heard, closing, "[{from}, {to}]: each bar closes at its own last trade");
    }
}

/// A tick profile on a count word runs, and one over a series with no live tape is refused by name, as a bar run's.
#[test]
fn a_tick_profile_on_a_count_word_runs_or_is_refused_by_name() {
    let (_dir, store, _) = stored();
    let toml = count_toml(DAY + 500, 3 * DAY, &format!("\"{SYMBOL}\""), "tick", "");
    let profile =
        ProfileBacktest::from_toml_str(&toml).unwrap().with_stand_in(vike_strategy_lab::stand_in);
    run_backtest(&profile, store).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let archive_only = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let (archive, _, _) = tape();
    archive_only.append_trades(VENUE, SYMBOL, &archive, Some("binance-archive:day-0")).unwrap();
    let toml = count_toml(0, DAY, &format!("\"{SYMBOL}\""), "tick", "");
    let profile =
        ProfileBacktest::from_toml_str(&toml).unwrap().with_stand_in(vike_strategy_lab::stand_in);
    let refused = run_backtest(&profile, Arc::new(archive_only)).unwrap_err().to_string();
    assert!(refused.contains("profile.data.interval.count_no_live_tape"), "{refused}");
}
