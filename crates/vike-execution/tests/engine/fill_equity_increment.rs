//! **A fill's equity inside a fill scope is the full valuation's, bit for bit** (`Engine::open_fill_scope`; the rule is
//! the module doc of `crates/vike-execution/src/execution_engine/valuation/increment.rs`). Two engines fold the same
//! bars and fills over a book of many symbols; one opens a fill scope around each step's fills and folds them through
//! the scoped entry (`Engine::fold_fill_scoped`), so every fill after a step's first is moved from the base by its own
//! position alone, the other folds the event (`Engine::fold_numbered`) and values every fill in full. Each
//! `AppliedFill::equity_after` must carry the same bits: opens, adds, reductions, flips, closes to flat, commissions, a fill
//! that writes a venue mark, a second fill on one symbol inside one scope.

use vike_execution::price_board::BarCloseSlots;
use vike_execution::testing::{EngineBuilder, RecordingClient};
use vike_execution::{Engine, EventBusOutbox, EventHandler};
use vike_model::events::{Event, FillEvent, LiquiditySide, PositionSide, TradeId};
use vike_model::{InstrumentKey, Venue};
use vike_order_sessions::OrderSessions;

const VENUE: Venue = Venue::Binance;
const SYMBOLS: usize = 40;
const STEPS: usize = 300;
const FILLS_PER_STEP: usize = 12;
const HOUR: i64 = 3_600_000;

fn symbol(i: usize) -> String {
    format!("S{i}USDT")
}

fn engine() -> Engine<RecordingClient<OrderSessions>> {
    let mut e = EngineBuilder {
        venue: VENUE,
        symbol: symbol(0),
        extra_symbols: (1..SYMBOLS).map(symbol).collect(),
        ..Default::default()
    }
    .build();
    e.collect_applied_fills = true;
    e.equity_seed = 1_000_000.0;
    e
}

/// A deterministic LCG: the same draws on every run.
struct Draws(u64);

impl Draws {
    fn next(&mut self) -> u64 {
        self.0 =
            self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    /// A draw in `[0, 1)`.
    fn unit(&mut self) -> f64 {
        (self.next() % 1_000_000) as f64 / 1_000_000.0
    }
}

fn fill(
    n: usize,
    symbol: &str,
    side: i32,
    qty: f64,
    px: f64,
    at: i64,
    mark: Option<f64>,
) -> FillEvent {
    FillEvent {
        trade_id: TradeId::new(format!("t{n}")).expect("a non-empty trade id"),
        order_client_id: Default::default(),
        venue: VENUE,
        symbol: symbol.into(),
        side,
        last_qty: qty,
        last_price: px,
        // a taker commission on the notional, in the quote: cash moves by every fill
        commission: (qty * px * 0.000_4 * 1e8).round() / 1e8,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: at,
        mark_price: mark,
        position_side: PositionSide::Both,
    }
}

fn fold(e: &mut Engine<RecordingClient<OrderSessions>>, f: &FillEvent) {
    let _ = e.on_event(&Event::Fill(f.clone()), &mut EventBusOutbox::default());
}

fn fold_scoped(e: &mut Engine<RecordingClient<OrderSessions>>, f: &FillEvent) {
    let _ = e.fold_fill_scoped(f, None);
}

#[test]
fn a_fill_scope_answers_every_fill_equity_the_full_valuation_answers_bit_for_bit() {
    let (mut scoped, mut full) = (engine(), engine());
    let mut draws = Draws(0x5eed);
    let mut closes: Vec<f64> = (0..SYMBOLS).map(|i| 100.0 + 37.0 * i as f64).collect();
    let mut slots_scoped = vec![BarCloseSlots::default(); SYMBOLS];
    let mut slots_full = vec![BarCloseSlots::default(); SYMBOLS];
    let (mut n, mut compared, mut incremented) = (0usize, 0usize, 0usize);
    for step in 0..STEPS {
        let now = (step as i64 + 1) * HOUR;
        // the step's closes: the marks every fill of the step is valued at
        for (i, close) in closes.iter_mut().enumerate() {
            *close = ((*close * (1.0 + (draws.unit() - 0.5) * 0.04)) * 100.0).round() / 100.0;
            let key = InstrumentKey::new(VENUE, &symbol(i));
            for (e, slots) in [(&mut scoped, &mut slots_scoped), (&mut full, &mut slots_full)] {
                e.now_ms = now;
                e.write_bar_close(key, &mut slots[i], *close, now - HOUR, now);
            }
        }
        scoped.open_fill_scope();
        for k in 0..FILLS_PER_STEP {
            n += 1;
            let i = (draws.next() as usize) % SYMBOLS;
            let side = if draws.next().is_multiple_of(2) { 1 } else { -1 };
            // whole lots of 0.001, now and then a large one (a flip, a close to flat and over)
            let most = if draws.next().is_multiple_of(5) { 20_000 } else { 2_000 };
            let qty = (1 + draws.next() % most) as f64 / 1_000.0;
            let px = ((closes[i] * (1.0 + (draws.unit() - 0.5) * 0.002)) * 100.0).round() / 100.0;
            // one fill in a step's eleventh writes a venue mark: the scope's base must not survive it
            let mark = (k == 10).then_some(closes[i]);
            let f = fill(n, &symbol(i), side, qty, px, now, mark);
            let stood = scoped.fill_equity_base_stands();
            fold_scoped(&mut scoped, &f);
            fold(&mut full, &f);
            if stood {
                incremented += 1;
            }
        }
        scoped.close_fill_scope();
        assert!(!scoped.fill_equity_base_stands(), "a closed scope keeps no base");
        assert_eq!(
            scoped.applied_fills.len(),
            full.applied_fills.len(),
            "step {step}: both folded every fill"
        );
        for (a, b) in scoped.applied_fills.iter().zip(&full.applied_fills) {
            assert_eq!(
                a.equity_after.to_bits(),
                b.equity_after.to_bits(),
                "step {step}, fill {}: the scope answered {} where the full valuation answered {}",
                a.fill.trade_id,
                a.equity_after,
                b.equity_after
            );
            compared += 1;
        }
        scoped.applied_fills.clear();
        full.applied_fills.clear();
    }
    assert_eq!(compared, STEPS * FILLS_PER_STEP);
    // PREMISE: most fills were moved from a base (every one but a step's first and the one after a mark)
    assert!(
        incremented >= STEPS * (FILLS_PER_STEP - 3),
        "only {incremented} fills were incremented"
    );
    assert_eq!(scoped.account.positions.len(), SYMBOLS, "PREMISE: every symbol was traded");
}

/// Outside a scope no base is kept: a fill is valued in full, whatever came before, the scoped entry's too; and an
/// unscoped fill inside a scope folds as ever, its account write making the next scoped fill value in full again.
#[test]
fn no_base_stands_outside_a_fill_scope() {
    let mut e = engine();
    let key = InstrumentKey::new(VENUE, &symbol(1));
    e.write_bar_close(key, &mut BarCloseSlots::default(), 100.0, 0, HOUR);
    fold(&mut e, &fill(1, &symbol(1), 1, 1.0, 100.0, HOUR, None));
    fold_scoped(&mut e, &fill(2, &symbol(1), 1, 1.0, 100.0, HOUR, None));
    assert!(!e.fill_equity_base_stands(), "the scoped entry keeps no base while no scope is open");
    e.open_fill_scope();
    fold_scoped(&mut e, &fill(3, &symbol(1), 1, 1.0, 100.0, HOUR, None));
    assert!(e.fill_equity_base_stands(), "a scope's first fill leaves its base");
    fold(&mut e, &fill(4, &symbol(1), 1, 1.0, 100.0, HOUR, None));
    let full = e.applied_fills.last().map(|a| a.equity_after.to_bits());
    fold_scoped(&mut e, &fill(5, &symbol(1), -1, 1.0, 100.5, HOUR, None));
    assert!(
        full.is_some() && e.fill_equity_base_stands(),
        "the unscoped fill's write re-based the next"
    );
    e.close_fill_scope();
    fold_scoped(&mut e, &fill(6, &symbol(1), 1, 1.0, 100.0, HOUR, None));
    assert!(!e.fill_equity_base_stands());
}
