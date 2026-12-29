//! The history stepper (`vike_core::history::CoreStepper`): the live fold on the history clock with no thread,
//! a boundary timer reached through `next_deadline` with no waker, and the live-only switches it refuses.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use vike_model::Venue;

use vike_core::history::CoreStepper;
use vike_core::testkit::mount_of;
use vike_core::{CoreConfig, LiveBroker, PriceOnlyConfig};
use vike_execution::{BarUpdate, Ingest};
use vike_marketdata::Bar;
use vike_model::Strategy;

use crate::kit::engines::sim_engine;
use vike_model::SymbolId;

#[path = "history_stepper/bar_and_moment_folds.rs"]
mod bar_and_moment_folds;
#[path = "history_stepper/conversion_offers.rs"]
mod conversion_offers;
#[path = "history_stepper/count_runs.rs"]
mod count_runs;
#[path = "history_stepper/cross_section.rs"]
mod cross_section;
#[path = "history_stepper/cross_venue.rs"]
mod cross_venue;
#[path = "history_stepper/day_orders.rs"]
mod day_orders;
#[path = "history_stepper/delivery_reads.rs"]
mod delivery_reads;
#[path = "history_stepper/detail_runs.rs"]
mod detail_runs;
#[path = "history_stepper/funding.rs"]
mod funding;
#[path = "history_stepper/held_releases.rs"]
mod held_releases;
#[path = "history_stepper/in_bar_facts.rs"]
mod in_bar_facts;
#[path = "history_stepper/margin_call.rs"]
mod margin_call;
#[path = "history_stepper/paper_moments.rs"]
mod paper_moments;
#[path = "history_stepper/plain_path_source.rs"]
mod plain_path_source;
#[path = "history_stepper/rare_plain_steps.rs"]
mod rare_plain_steps;
#[path = "history_stepper/read_doors.rs"]
mod read_doors;
#[path = "history_stepper/refusals_and_freed_orders.rs"]
mod refusals_and_freed_orders;
#[path = "history_stepper/restored_book.rs"]
mod restored_book;
#[path = "history_stepper/strategy_panics.rs"]
mod strategy_panics;
#[path = "history_stepper/tick_runs.rs"]
mod tick_runs;

const START: i64 = 1_700_000_000_000;
const HOUR: i64 = 3_600_000;

/// The `k`-th 1h bar of the sim venue's BTCUSDT, opening at `START + k * HOUR`.
fn bar_close(k: i64) -> Ingest {
    Ingest::BarClose(BarUpdate {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1h"),
        bar: Bar {
            timestamp: START + k * HOUR,
            open: 100.0,
            high: 101.0,
            low: 99.0,
            close: 100.5,
            volume: 1.0,
            symbol: None,
        },
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    })
}

/// `n` 1h bars of varying close, opening at `START`, naming their symbol (so a shared source is filed uncopied).
fn source_bars(n: i64) -> Vec<Bar> {
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    let bar = |k: i64| match bar_close(k) {
        Ingest::BarClose(u) => Bar { close: 100.0 + k as f64, symbol, ..u.bar },
        _ => unreachable!("bar_close builds a bar message"),
    };
    (0..n).map(bar).collect()
}

/// How a test hands the stepper its bars: as messages (`send`), filed and folded bar by bar (`moment`), or filed and
/// folded by the history run (`run`).
#[derive(Clone, Copy, PartialEq)]
enum Door {
    Messages,
    Moment,
    Run,
}

/// What a moment's mounts read on each bar, in step order: the mount's label, the bar's open, and its broker's
/// equity's bits and position.
type Reads = Arc<std::sync::Mutex<Vec<(&'static str, i64, u64, f64)>>>;

/// Records [`Reads`] on every bar; with `buy`, places one market buy of 1 of the bar's symbol on its first bar.
struct ReadAccount {
    label: &'static str,
    reads: Reads,
    buy: bool,
}

impl Strategy<LiveBroker<'_>> for ReadAccount {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        let (equity, position) = (vike_model::OrderBroker::equity(broker), broker.position_now().0);
        self.reads.lock().unwrap().push((self.label, bar.timestamp, equity.to_bits(), position));
        if std::mem::take(&mut self.buy) {
            let market = vike_model::OrderPlacement::Market;
            // the bar's symbol's id (`OrderBroker::symbol_id`), the mount's own for a bar naming none
            let symbol = bar.symbol.map_or(Some(vike_model::SymbolId::OWN), |s| {
                vike_model::OrderBroker::symbol_id(broker, s)
            });
            let symbol = symbol.expect("a symbol of the mount");
            vike_model::OrderBroker::place(broker, symbol, "", 1, 1.0, market, false);
        }
    }
}

/// `n` 1h bars of `symbol` opening at `START`, closing at `close(k)`.
fn bars_of(symbol: &str, n: i64, close: impl Fn(i64) -> f64) -> Arc<Vec<Bar>> {
    let symbol = Some(vike_marketdata::Symbol::new(symbol));
    let bars = source_bars(n).into_iter().zip(0..);
    Arc::new(bars.map(|(bar, k)| Bar { close: close(k), symbol, ..bar }).collect())
}

/// A paper engine stated `paper` over the sim venue's BTCUSDT, no commission, no slippage.
fn paper_engine() -> vike_execution::Engine<vike_paper::ExecutionClientPaper> {
    let mut engine = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        vike_paper::ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    engine
}
