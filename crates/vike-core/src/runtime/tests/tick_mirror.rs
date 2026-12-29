//! The mirror of a tick onto a venue's other accounts at their kept cells (`CoreThread::mirror_tick_price`) moves every
//! account exactly as the mirror by key does (`CoreThread::mirror_venue_price`, what the tick lane called before): two
//! cores built alike take the same quotes and prints, one mirroring at its kept cells and its twin by key
//! (`CoreCold::tick_mirror_by_key`), and after every message each account's published marks (their order, prices and
//! provenance), its board cells and its equity are the same to the bit. A sibling's cell forgotten (the board's layout
//! moved) and a venue mark landing between ticks are taken the same way too.

use super::*;
use std::sync::atomic::{AtomicI64, Ordering};
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, PositionEntry};
use vike_model::events::PositionSide;
use vike_model::{InstrumentKey, RiskLimits, Venue};
use vike_order_sessions::OrderSessions;
use vike_risk::RiskGate;

use crate::runtime::test_support::core_of;

const VENUE: Venue = Venue::Binance;
const BTC: &str = "BTCUSDT";
const ETH: &str = "ETHUSDT";
const SEED: f64 = 10_000.0;

fn engine(route_key: &str, symbol: &str) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = Engine::new(
        Account::new(SEED, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        symbol,
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.route_key = vike_execution::testing::account_key(route_key);
    e
}

fn hold(
    e: &mut Engine<RecordingClient<OrderSessions>>,
    symbol: &str,
    side: PositionSide,
    size: f64,
    at: f64,
) {
    let entry = PositionEntry { size, average_price: at, ..Default::default() };
    e.account.positions.insert((InstrumentKey::new(VENUE, symbol), side), entry);
    e.sync_valuation_slots();
}

/// The venue's default account (taking both symbols) and three labelled ones: on BTC holding a long, on ETH holding a
/// short, on BTC holding nothing; on `clock`. `by_key`: the twin that mirrors by key.
fn core(by_key: bool, clock: &Arc<AtomicI64>) -> CoreThread<RecordingClient<OrderSessions>> {
    let read = Arc::clone(clock);
    let mut default = engine("binance", BTC);
    default.set_extra_symbols(vec![ETH.into()]);
    let mut long = engine("binance#ALTA", BTC);
    hold(&mut long, BTC, PositionSide::Long, 0.5, 30_000.0);
    let mut short = engine("binance#ALTB", ETH);
    hold(&mut short, ETH, PositionSide::Short, 2.0, 2_000.0);
    let flat = engine("binance#ALTC", BTC);
    let mut core = core_of(
        default,
        vec![(SEED, long), (SEED, short), (SEED, flat)],
        CoreConfig {
            seed_cash: SEED,
            clock: Box::new(move || read.load(Ordering::Relaxed)),
            ..CoreConfig::default()
        },
    );
    assert!(core.rare & RARE_MULTI_ACCOUNT != 0, "PREMISE: four accounts of one venue");
    core.cold.tick_mirror_by_key = by_key;
    core
}

/// Message `k` of the session: a quote or a print of BTC or ETH.
fn message(k: i64) -> Ingest {
    let symbol = if k % 3 == 0 { ETH } else { BTC };
    let base = if symbol == BTC { 30_000.0 } else { 2_000.0 };
    let px = base + ((k % 23) as f64 - 11.0) * 1.25;
    let ts = 1_000 + k;
    if k % 4 == 3 {
        return Ingest::Trade(vike_execution::TradeUpdate {
            venue: VENUE,
            symbol: symbol.into(),
            trade: vike_marketdata::TickTrade {
                timestamp: ts,
                local_timestamp: ts,
                price: px,
                size: 0.1,
                is_buyer_maker: k % 2 == 0,
                symbol: symbol.into(),
            },
            lane: vike_execution::TickLaneNo::NONE,
        });
    }
    Ingest::Quote(vike_execution::QuoteUpdate {
        venue: VENUE,
        symbol: symbol.into(),
        quote: vike_marketdata::TickQuote {
            timestamp: ts,
            local_timestamp: ts,
            bid: px - 0.5,
            ask: px + 0.5,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: symbol.into(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    })
}

/// What every account of `core` shows: its published marks in order (each price's bits and provenance), its board
/// cells of both symbols, and its equity's bits.
fn shown(core: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<String> {
    (0..=core.hot.extra_engines.len())
        .map(|i| {
            let e = core.engine(i);
            let marks: Vec<_> = e
                .account_marks()
                .map(|(k, px)| (k, px.to_bits(), e.account_mark_provenance(k)))
                .collect();
            let cells = [BTC, ETH]
                .map(|s| format!("{:?}", e.price_board.cell(InstrumentKey::new(VENUE, s))));
            let equity = e.resolved_equity(SEED, &core.hot.config.price_config).to_bits();
            let sizing = e.sizing_equity(SEED, &core.hot.config.price_config).to_bits();
            format!("engine {i}: {marks:?} {cells:?} {equity:#x} {sizing:#x}")
        })
        .collect()
}

/// **The kept-cell mirror and the by-key mirror leave every account the same, message by message.**
#[test]
fn the_kept_cell_mirror_moves_every_account_as_the_mirror_by_key() {
    let (clock_a, clock_b) = (Arc::new(AtomicI64::new(1_000)), Arc::new(AtomicI64::new(1_000)));
    let (mut kept, mut by_key) = (core(false, &clock_a), core(true, &clock_b));
    for k in 0..240_i64 {
        // a core clock that mostly steps on and sometimes back (a last price keeps the latest stamp it saw)
        let now = 1_000 + k * 7 - if k % 11 == 5 { 20 } else { 0 };
        clock_a.store(now, Ordering::Relaxed);
        clock_b.store(now, Ordering::Relaxed);
        if k == 90 {
            // the board's layout moves under a kept cell: the flat sibling forgets BTC
            for c in [&mut kept, &mut by_key] {
                let e = c.engine_mut(3);
                e.price_board.forget(InstrumentKey::new(VENUE, BTC));
                e.sync_valuation_slots();
            }
        }
        if k == 150 {
            // a venue mark lands on the long sibling between two ticks
            for c in [&mut kept, &mut by_key] {
                assert!(c.engine_mut(1).write_venue_mark(
                    InstrumentKey::new(VENUE, BTC),
                    29_990.0,
                    MarkSource::VenueMark,
                    now
                ));
            }
        }
        kept.dispatch(message(k));
        by_key.dispatch(message(k));
        assert_eq!(shown(&kept), shown(&by_key), "after message {k}");
    }
    // PREMISE: the siblings were priced by the mirror, and the kept core kept a mirror row per pair
    let flat = kept.engine(3);
    assert!(
        flat.account_mark(InstrumentKey::new(VENUE, BTC)).is_some(),
        "the flat sibling is priced"
    );
    assert!(
        flat.account_mark(InstrumentKey::new(VENUE, ETH)).is_some(),
        "on a symbol it does not trade too"
    );
    assert_eq!(kept.cold.tick_mirrors.iter().flatten().count(), 2, "one mirror row per pair");
    assert!(by_key.cold.tick_mirrors.is_empty(), "the twin mirrored by key");
}
