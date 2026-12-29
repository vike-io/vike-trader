//! Live-parameter plane (audit co8): a mounted strategy is re-tuned mid-session via
//! `Command::UpdateParams` WITHOUT unmounting — so it keeps its resting orders / venue queue
//! position. Driven through the REAL runtime (spawn_core + tick lane + command lane + snapshot),
//! mirroring the runtime_smoke / Mount harness. The epoch bump + the atomic field swap are
//! unit-tested in `SpreadMaker`'s own file (`strategies/market_making/spread_maker.rs`); here we
//! prove the END-TO-END effect: the new half_spread/qty take effect on the NEXT quote, in place
//! (modify, never cancel+resubmit).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use vike_core::{LiveBroker, spawn_core};
use vike_execution::{Command, Engine, ParamsUpdate};
use vike_marketdata::TickQuote;
use vike_model::Venue;
use vike_model::{OrderStatus, QuoteStyle, SpreadMakerParams, Strategy, StrategyParams};
// The shipped maker FILE, compiled by the dev-only strategy-lab crate; vike-core dev-deps it so this
// runtime test mounts the maker end-to-end.
use vike_strategy_lab::makers::spread_maker::SpreadMaker;

use crate::kit::doubles::ModifiableClient;
use crate::kit::engines::binance_mount_config;
use crate::kit::events::binance_quote;
use crate::kit::requests::binance_update_params;
use vike_execution::testing::engine_on;

fn engine() -> Engine<ModifiableClient> {
    engine_on(Venue::Binance, "BTCUSDT", ModifiableClient::default())
}

/// THE gate: a mounted `SpreadMaker` receives an `UpdateParams` mid-session; on the next quote the
/// new half_spread/qty take effect — re-priced IN PLACE (still exactly two Accepted orders, never
/// canceled + resubmitted), i.e. WITHOUT unmounting and without a spurious cancel.
#[test]
fn mounted_spreadmaker_retunes_live_without_unmount_or_cancel() {
    let handle =
        spawn_core(engine(), binance_mount_config(1.0, Box::new(SpreadMaker::new(1.0, 0.5))));
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();

    // rest bid/ask off the first quotes (mid 100.1, half_spread 0.5 → bid 99.6 / ask 100.6, qty 1.0)
    ticks.quote(binance_quote(1)).unwrap(); // place bid + ask (both Accepted)
    ticks.quote(binance_quote(2)).unwrap(); // the same quote: nothing to re-send

    // live re-tune mid-session, on the same ingest lane (lossless, ordered after the quotes above):
    // widen half_spread 0.5 → 1.0 and grow qty 1.0 → 2.0.
    handle.send_command(binance_update_params(StrategyParams::SpreadMaker(SpreadMakerParams {
        qty: 2.0,
        half_spread: 1.0,
        target_inventory: 0.0,
        max_inventory: 1.0,
        skew: 0.0,
        fill_window_ms: 0,
        net_fill_threshold: 0.0,
        suppress_cooldown_ms: 0,
        style: QuoteStyle::Mid,
        depth_levels: 1,
        tick_size: 0.0,
        filter_own: false,
        avellaneda_stoikov: None,
        refresh_tolerance: None,
        ladder: None,
        reward: None,
        toxicity: None,
    })));

    // the FIRST quote after the update: the maker re-prices/-sizes its resting orders in place.
    ticks.quote(binance_quote(3)).unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    assert!(snap.fault.is_none(), "no fault: {:?}", snap.fault);
    // STILL exactly the two resting orders — a cancel+resubmit would show 4 orders and/or Canceled.
    assert_eq!(snap.orders.len(), 2, "re-tuned in place — no cancel + resubmit");
    assert!(
        snap.orders.iter().all(|o| o.status == OrderStatus::Accepted),
        "both sides still resting after the re-tune (no spurious cancel): {:?}",
        snap.orders.iter().map(|o| (o.side, o.status)).collect::<Vec<_>>()
    );
    let bid = snap.orders.iter().find(|o| o.side == 1).expect("resting bid");
    let ask = snap.orders.iter().find(|o| o.side == -1).expect("resting ask");
    // new mid 100.1 ± 1.0, qty 2.0 (same-expression bit compare dodges literal ULP drift)
    let mid = 0.5 * (100.0_f64 + 100.2);
    assert_eq!(
        bid.price.unwrap().to_bits(),
        (mid - 1.0).to_bits(),
        "bid re-priced at the NEW half_spread"
    );
    assert_eq!(
        ask.price.unwrap().to_bits(),
        (mid + 1.0).to_bits(),
        "ask re-priced at the NEW half_spread"
    );
    assert_eq!(bid.qty.to_bits(), 2.0_f64.to_bits(), "bid re-sized to the NEW qty");
    assert_eq!(ask.qty.to_bits(), 2.0_f64.to_bits(), "ask re-sized to the NEW qty");
}

/// A strategy that does NOT consume the hook (uses the default no-op `on_strategy_params`) is
/// UNAFFECTED: an `UpdateParams` targeting its mount neither faults the core nor perturbs its
/// dispatch — quotes before and after are handled identically, and it mints no orders.
#[derive(Default)]
struct QuoteCounter {
    quotes: Arc<AtomicUsize>,
}
impl Strategy<LiveBroker<'_>> for QuoteCounter {
    fn on_tick_quote(&mut self, _broker: &mut LiveBroker, _q: &TickQuote) {
        self.quotes.fetch_add(1, Ordering::Relaxed);
    }
    // deliberately does NOT override on_strategy_params → the default no-op runs
}

#[test]
fn update_params_to_a_non_consuming_strategy_is_harmless() {
    let quotes = Arc::<AtomicUsize>::default();
    let handle = spawn_core(
        engine(),
        binance_mount_config(1.0, Box::new(QuoteCounter { quotes: Arc::clone(&quotes) })),
    );
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();

    ticks.quote(binance_quote(1)).unwrap();
    // an update this strategy ignores — must not fault or disturb the following dispatch
    handle.send_command(binance_update_params(StrategyParams::SpreadMaker(SpreadMakerParams {
        qty: 9.0,
        half_spread: 9.0,
        target_inventory: 0.0,
        max_inventory: 1.0,
        skew: 0.0,
        fill_window_ms: 0,
        net_fill_threshold: 0.0,
        suppress_cooldown_ms: 0,
        style: QuoteStyle::Mid,
        depth_levels: 1,
        tick_size: 0.0,
        filter_own: false,
        avellaneda_stoikov: None,
        refresh_tolerance: None,
        ladder: None,
        reward: None,
        toxicity: None,
    })));
    ticks.quote(binance_quote(2)).unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    assert!(snap.fault.is_none(), "the update must not fault the core: {:?}", snap.fault);
    assert_eq!(quotes.load(Ordering::Relaxed), 2, "both quotes handled — dispatch undisturbed");
    assert!(snap.orders.is_empty(), "a non-consuming strategy mints no orders on a param update");
}

/// A param update targeting a mount that does NOT exist (wrong interval) is a no-op that SAYS so (a
/// recent-events note) — never a fault, never misrouted to the wrong mount.
#[test]
fn update_params_to_an_unknown_mount_is_a_noop_with_a_note() {
    let quotes = Arc::<AtomicUsize>::default();
    let handle = spawn_core(
        engine(),
        binance_mount_config(1.0, Box::new(QuoteCounter { quotes: Arc::clone(&quotes) })),
    );
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();

    ticks.quote(binance_quote(1)).unwrap();
    // interval "5m" — no mount on (binance, BTCUSDT, 5m); the mount is "1m"
    handle.send_command(Command::UpdateParams(Box::new(ParamsUpdate {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("5m"),
        mount_id: None,
        params: StrategyParams::SpreadMaker(SpreadMaker::new(2.0, 2.0).params()),
    })));
    ticks.quote(binance_quote(2)).unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    assert!(snap.fault.is_none(), "unknown-mount update must not fault: {:?}", snap.fault);
    assert_eq!(quotes.load(Ordering::Relaxed), 2, "dispatch to the real mount is undisturbed");
    use vike_core::runtime::NoteCoreStrategyDrive::ParamsNoMountOn;
    let (venue, symbol) = (Venue::Binance, "BTCUSDT".to_string());
    let interval = vike_marketdata::test_support::bar_interval("5m");
    let nothing_on = ParamsNoMountOn { venue, symbol, interval };
    assert_eq!(
        vike_execution::testing::said_notes_in(&snap, &[nothing_on.id().word()]),
        [nothing_on.error_code()],
        "the dropped update leaves a note: {:?}",
        snap.recent_events
    );
}

/// The READ half of the same plane (`Strategy::params` → `MountView::params`): after an
/// `UpdateParams` the published snapshot reports the NEW tunables, not the boot ones. This is the
/// property the whole read exists for — the daemon's process-static mount block is stale the moment
/// the first re-tune lands, so a read-modify-write built on it silently reverts the first writer.
///
/// Asserted through the REAL runtime (the same spawn_core/command-lane harness as the write test
/// above), because the cold-path fill lives in the runtime's `mount_views`, not in the maker.
#[test]
fn a_retuned_mount_publishes_its_new_params_not_its_boot_params() {
    let handle =
        spawn_core(engine(), binance_mount_config(1.0, Box::new(SpreadMaker::new(1.0, 0.5))));
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();

    ticks.quote(binance_quote(1)).unwrap();
    handle.send_command(binance_update_params(StrategyParams::SpreadMaker(SpreadMakerParams {
        qty: 2.0,
        half_spread: 1.0,
        ..SpreadMaker::new(1.0, 0.5).params()
    })));
    ticks.quote(binance_quote(2)).unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    assert!(snap.fault.is_none(), "no fault: {:?}", snap.fault);
    let mount = snap
        .mounts
        .iter()
        .find(|m| m.kind == vike_execution::MountViewKind::Mount)
        .expect("the mounted maker publishes a row");
    let StrategyParams::SpreadMaker(p) = mount.params.clone().expect("the maker publishes params")
    else {
        panic!("a SpreadMaker mount reports its own variant, never another family's");
    };
    // The values the RE-TUNE carried, never the `SpreadMaker::new(1.0, 0.5)` the mount was built
    // with — same-expression bit compares, the file's convention.
    assert_eq!(p.qty.to_bits(), 2.0_f64.to_bits(), "the published qty is the RE-TUNED one");
    assert_eq!(
        p.half_spread.to_bits(),
        1.0_f64.to_bits(),
        "the published half_spread is the RE-TUNED one"
    );
}

/// ...and the twin: a strategy that overrides nothing publishes `None`. `None` is a FIRST-CLASS
/// answer rather than a gap — the mounts that can answer this read are exactly the mounts
/// `Command::UpdateParams` can address, so a strategy with no `StrategyParams` variant is honestly
/// unreadable AND unwritable by this plane. A client that could not tell those apart would offer a
/// tuning surface on a mount no write can reach.
#[test]
fn a_strategy_overriding_nothing_publishes_no_params() {
    let quotes = Arc::<AtomicUsize>::default();
    let handle = spawn_core(
        engine(),
        binance_mount_config(1.0, Box::new(QuoteCounter { quotes: Arc::clone(&quotes) })),
    );
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();

    ticks.quote(binance_quote(1)).unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    assert!(snap.fault.is_none(), "no fault: {:?}", snap.fault);
    let mount = snap
        .mounts
        .iter()
        .find(|m| m.kind == vike_execution::MountViewKind::Mount)
        .expect("the mount publishes a row whether or not it has params");
    assert!(
        mount.params.is_none(),
        "the trait default reports NOTHING rather than a fabricated bag: {:?}",
        mount.params
    );
    // ...and the RESIDUAL row, which describes no mount at all, is `None` for the same reason.
    assert!(
        snap.mounts
            .iter()
            .filter(|m| m.kind == vike_execution::MountViewKind::Residual)
            .all(|m| m.params.is_none()),
        "the account-wide residual row has no strategy to ask"
    );
}

/// A strategy outside the three typed families, live-tunable through the GENERIC arm
/// (`StrategyParams::Params`, the `[strategy.params]` bag): it re-reads its one knob from the bag
/// and reports its current bag back. A foreign typed arm leaves it as it was.
struct BagSized {
    bag: vike_model::params::Params,
}
impl Strategy<LiveBroker<'_>> for BagSized {
    fn on_strategy_params(&mut self, _broker: &mut LiveBroker, params: &StrategyParams) {
        if let StrategyParams::Params(bag) = params {
            self.bag = bag.clone();
        }
    }
    fn params(&self) -> Option<StrategyParams> {
        Some(StrategyParams::Params(self.bag.clone()))
    }
}

/// The plane carries the GENERIC arm end to end (`Command::UpdateParams` →
/// `CoreThread::drive_strategy_params` → `on_strategy_params`, read back by `params()` into the
/// published mount row), and a typed arm the strategy does not read changes nothing.
#[test]
fn the_generic_params_arm_retunes_any_strategy_and_is_read_back() {
    let bag = |size: f64| {
        let mut p = vike_model::params::Params::new();
        p.insert("size", size);
        p
    };
    let handle =
        spawn_core(engine(), binance_mount_config(1.0, Box::new(BagSized { bag: bag(1.0) })));
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();

    ticks.quote(binance_quote(1)).unwrap();
    handle.send_command(binance_update_params(StrategyParams::SpreadMaker(
        SpreadMaker::new(9.0, 9.0).params(),
    )));
    handle.send_command(binance_update_params(StrategyParams::Params(bag(2.0))));
    ticks.quote(binance_quote(2)).unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    assert!(snap.fault.is_none(), "no fault: {:?}", snap.fault);
    let mount = snap
        .mounts
        .iter()
        .find(|m| m.kind == vike_execution::MountViewKind::Mount)
        .expect("the mount publishes a row");
    assert_eq!(
        mount.params,
        Some(StrategyParams::Params(bag(2.0))),
        "the generic bag is the RE-TUNED one, and the foreign SpreadMaker arm changed nothing"
    );
}
