//! A live mount's INPUTS (decision 0271's live half, `crate::runtime::inputs`), white-box over the REAL
//! `dispatch` path: the opener's history and the bar lane's bars read as of the decision's close (the
//! boundary seen, the bar in progress never), each input read by its declared place, an input series no
//! mount hears moving nothing else, a missing input refused by name at both doors, a stale input holding opening
//! orders while a reduce passes, a restart reading every input again, and a decision at a close it shares with an
//! input bar waiting for that bar as its whole live moment (`crate::runtime::moment`): released by its arrival, by
//! the moment's timeout, or by the venue's next bar.

use super::*;
use std::sync::Mutex as TestMutex;
use vike_execution::MountSpec;
use vike_execution::testing::RecordingClient;
use vike_model::OrderBroker;
use vike_order_sessions::OrderSessions;

use crate::runtime::runtime_mount_tests::{
    mount_command, order_client_id_fill, reason, refused_ids, spec,
};
use crate::runtime::test_support::{
    BOOK_NOTES, INPUT_STALE_NOTES, MOMENT_TIMEOUT_NOTES, core_with, mount_refusals,
    order_client_id_of, param, params_of, said_note, said_notes, said_times,
};
use vike_model::{InputId, SymbolId};

const H: i64 = 3_600_000;
const H4: i64 = 4 * H;
const DAY: i64 = 24 * H;
/// The traded symbol's own higher timeframe, on the mount's venue: the case where a stray bar would do harm.
const HIGHER: &str = "sim:BTCUSDT:4h";
/// The traded symbol's own SHORTER timeframe, which a mount trading its 4h series reads: that symbol's MAIN series.
const SHORTER: &str = "sim:BTCUSDT:1h";
/// A user's lane (a CSV import): its key leads the symbol with the lane, as `vike-tradehub` spells it.
const LANE: &str = "user-mine:binance:USDT-USD:1d";

/// An FX pair on an FX-week broker: an input whose market keeps a calendar (`InputRead::calendar`). Its
/// stored hours end at the week's close.
const FX: &str = "fxcm:EURUSD:1h";
/// Another, whose stored hours end on a Thursday morning, its market open.
const FX_THU: &str = "fxcm:GBPUSD:1h";
/// 2024-01-05, a Friday, 00:00 UTC (winter: the FX week closes at 22:00 UTC and opens Sunday 22:00 UTC).
const FRI: i64 = 19_727 * DAY;

fn fx_key(symbol: &str) -> SeriesKey {
    SeriesKey::from_words("fxcm", symbol, "1h").expect("roster words")
}

/// FX's stored hours: Friday 00:00 to 21:00, the last closing at the week's close, 22:00.
fn fx_history() -> Vec<Bar> {
    (0..=21).map(|h| bar(FRI + h * H, 1.2)).collect()
}

/// FX_THU's stored hours: Thursday 00:00 to 10:00, the last closing at 11:00.
fn fx_thursday() -> Vec<Bar> {
    (0..=10).map(|h| bar(FRI - DAY + h * H, 1.1)).collect()
}

fn higher_key() -> SeriesKey {
    SeriesKey::from_words("sim", "BTCUSDT", "4h").expect("roster words")
}

fn lane_key() -> SeriesKey {
    // a user lane keys its venue's series with the lane leading its symbol (`SeriesKey`'s doc)
    SeriesKey::from_words("binance", "user-mine:USDT-USD", "1d").expect("roster words")
}

fn own_key() -> SeriesKey {
    SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("roster words")
}

fn bar(ts: i64, close: f64) -> Bar {
    Bar::ohlcv(ts, close, close, close, close, 1.0)
}

/// The stored histories the opener answers: the 4h input's bars at 0 and 4h (closing at 4h and 8h), the
/// lane's one day bar at 0 (closing at 24h). Every name it is asked is recorded; any other name is refused.
fn opener(asked: &Arc<TestMutex<Vec<String>>>, higher: Vec<Bar>) -> InputOpener {
    let asked = Arc::clone(asked);
    Box::new(move |name: &str, _venue: &str, _symbol: &str, _interval: &str| {
        asked.lock().unwrap().push(name.to_string());
        match name {
            HIGHER => Ok(InputRead {
                key: higher_key(),
                interval_ms: H4,
                bars: higher.clone(),
                calendar: None,
                streamed: false,
                perp_metrics: None,
            }),
            SHORTER => Ok(InputRead {
                key: own_key(),
                interval_ms: H,
                bars: vec![bar(-H, 100.0)],
                calendar: None,
                streamed: false,
                perp_metrics: None,
            }),
            LANE => Ok(InputRead {
                key: lane_key(),
                interval_ms: DAY,
                bars: vec![bar(0, 1.0)],
                calendar: None,
                streamed: false,
                perp_metrics: None,
            }),
            "sim:ETHUSDT:1h" => Ok(InputRead {
                key: vike_model::SeriesKey::from_words(
                    vike_model::Venue::Sim.word(),
                    "ETHUSDT",
                    "1h",
                )
                .expect("a series key"),
                interval_ms: H,
                bars: Vec::new(),
                calendar: None,
                streamed: false,
                perp_metrics: None,
            }),
            FX | FX_THU => Ok(InputRead {
                key: fx_key(if name == FX { "EURUSD" } else { "GBPUSD" }),
                interval_ms: H,
                bars: if name == FX { fx_history() } else { fx_thursday() },
                calendar: Some(vike_venues::session::FX_WEEK),
                streamed: false,
                perp_metrics: None,
            }),
            other => Err(format!("the datahub holds no series named {other}")),
        }
    })
}

fn stored_higher() -> Vec<Bar> {
    vec![bar(0, 10.0), bar(H4, 20.0)]
}

/// What one decision read: its bar's open, the 4h input's close, the lane's close.
type Seen = Arc<TestMutex<Vec<(i64, Option<f64>, Option<f64>)>>>;

/// Reads both inputs at each decision and submits, at market, every `(side, qty)` queued in `orders`; the
/// denial of every order the core refused is in `denied`, by its word (its words are the operator's: [`listed`]).
struct Reader {
    names: Vec<String>,
    seen: Seen,
    orders: Arc<TestMutex<Vec<(i32, f64)>>>,
    denied: Arc<TestMutex<Vec<String>>>,
}

impl Strategy<LiveBroker<'_>> for Reader {
    fn inputs(&self) -> Vec<String> {
        self.names.clone()
    }
    fn on_bar(&mut self, b: &mut LiveBroker, bar: &Bar) {
        // each input by its declared place: a name this reader did not declare reads nothing
        let place = |name: &str| self.names.iter().position(|n| n == name).map(InputId::nth);
        let read = |name: &str| place(name).and_then(|p| b.input(p)).map(|x| x.close);
        let look = (bar.timestamp, read(HIGHER), read(LANE));
        self.seen.lock().unwrap().push(look);
        let past = InputId::nth(self.names.len());
        assert_eq!(b.input(past), None, "a place past the declared inputs reads nothing");
        // each under the id its place returns, so its refusal is heard (decision 0313)
        for (side, qty) in self.orders.lock().unwrap().drain(..) {
            b.place(SymbolId::OWN, "", side, qty, vike_model::OrderPlacement::Market, false);
        }
    }
    fn on_order_event(&mut self, _b: &mut LiveBroker, event: &vike_model::OrderEvent) {
        if let vike_model::OrderEventKind::Denied { denial, .. } = &event.kind {
            self.denied.lock().unwrap().push(denial.to_string());
        }
    }
}

fn reader(names: &[&str], seen: &Seen, orders: &Arc<TestMutex<Vec<(i32, f64)>>>) -> Reader {
    Reader {
        names: names.iter().map(|n| n.to_string()).collect(),
        seen: Arc::clone(seen),
        orders: Arc::clone(orders),
        denied: Arc::default(),
    }
}

fn mount(strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, id: &str) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1h".into(),
        strategy: strategy.into(),
        symbols: Vec::new(),
        underlying_symbol: None,
        controller_id: Some(id.to_string()),
    }
}

fn close(core: &mut CoreThread<RecordingClient<OrderSessions>>, key: SeriesKey, bar: Bar) {
    core.dispatch(Ingest::BarClose(BarUpdate {
        venue: key.instrument.venue,
        symbol: key.instrument.symbol,
        interval: key.interval,
        bar,
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    }));
}

/// How many notes under the id `word` name mount `mount` reading `input`.
fn said_input(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    word: &str,
    mount: &str,
    input: &str,
) -> usize {
    said_note(core, word)
        .iter()
        .filter(|code| params_of(code, &["mount", "input"]) == [mount, input])
        .count()
}

/// The words of every order the core refused, as the operator's record lists them (the strategy hears the denial
/// and its error, never words: SPEC_NO_TEXT §2).
fn listed(core: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<String> {
    let denied = core.cold.denied_orders.as_deref().unwrap_or_default();
    denied
        .iter()
        .map(|d| {
            vike_execution::testing::said(
                d.event.error.map(vike_errors::NestedError::written).as_ref(),
                "",
            )
        })
        .collect()
}

struct Rig {
    core: CoreThread<RecordingClient<OrderSessions>>,
    seen: Seen,
    orders: Arc<TestMutex<Vec<(i32, f64)>>>,
    denied: Arc<TestMutex<Vec<String>>>,
    asked: Arc<TestMutex<Vec<String>>>,
}

fn rig(higher: Vec<Bar>) -> Rig {
    let (seen, orders, asked) = (Seen::default(), Arc::default(), Arc::default());
    let strategy = reader(&[HIGHER, LANE], &seen, &orders);
    let denied = Arc::clone(&strategy.denied);
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(Box::new(strategy), "reads")),
        input_opener: Some(opener(&asked, higher)),
        // The core's clock at the epoch, behind every bar here: the order-event lane's instant then never
        // runs ahead of the decisions the test makes (the stale hold judges the latest instant it saw).
        clock: Box::new(|| 0_i64),
        ..CoreConfig::default()
    });
    // What `spawn_core` arms for a core with a mount, so a refused order's `Denied` reaches its strategy.
    core.hot.engine.collect_applied_fills = true;
    Rig { core, seen, orders, denied, asked }
}

#[path = "inputs/reads.rs"]
#[cfg(test)]
mod reads;

#[path = "inputs/stale_holds.rs"]
#[cfg(test)]
mod stale_holds;

#[path = "inputs/timing.rs"]
#[cfg(test)]
mod timing;
