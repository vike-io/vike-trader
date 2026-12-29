//! The paper book's slippage-table terms (`client/slippage.rs`): a book given none is the flat
//! fraction, byte for byte, and keeps no bar and no print; a book given the impact model charges a fill
//! by the one per-fill law (`vike_fills::market_impact::fill_slippage`) over the bars that closed before a
//! bar fill, or over the trade prints before a quote fill, from windows it keeps bounded: a maker on a bar
//! the flat fraction alone, a maker on a quote what a taker pays. The bit-for-bit identity with the
//! simulator is `crates/vike-simulator/tests/r7_gate.rs`'s
//! `a_slippage_table_charges_the_same_on_paper_and_in_the_engine` (bars) and
//! `crates/vike-simulator/tests/fills/impact_lanes.rs`'s `a_paper_quote_fill_charges_what_the_tick_lane_charges`
//! (prints).

use super::*;
use vike_execution::ExecutionClient;
use vike_fills::market_impact::{
    ImpactCharge, ImpactInputs, ImpactLane, ImpactModel, ImpactModelAlmgrenChriss,
    ImpactModelTickWindow, ImpactTerms, ProfileEngineSlippageTerms, window_stats_before,
};
use vike_model::{ContractValue, FillMode, OrderKind, OrderResting, Venue};

const SYMBOL: &str = "BTCUSDT";
const FLAT: f64 = 0.0002;

/// A buy of 5 at 100, no limit bounding it, on `lane`, a maker or a taker.
fn fill(lane: ImpactLane, is_maker: bool) -> ImpactCharge {
    ImpactCharge { lane, is_maker, side: 1, size: 5.0, price: 100.0, coin: None, limit: None }
}

/// Bar `i` of a zig-zag series with a varying volume, stamped one minute apart.
fn bar_at(i: usize) -> Bar {
    let close = 100.0 + if i.is_multiple_of(2) { 1.0 } else { -1.5 } * (1.0 + i as f64 / 10.0);
    Bar {
        timestamp: i as i64 * 60_000,
        open: close,
        high: close,
        low: close,
        close,
        volume: 10.0 + (i % 3) as f64 * 4.0,
        symbol: None,
    }
}

fn impact_book(window: usize) -> (ExecutionClientPaper, Arc<dyn ImpactModel>) {
    let model: Arc<dyn ImpactModel> = Arc::new(ImpactModelAlmgrenChriss::default());
    let terms = ProfileEngineSlippageTerms {
        fraction: FLAT,
        amount: 0.0,
        impact: Some((Arc::clone(&model), window)),
    };
    let book =
        ExecutionClientPaper::new(Venue::Sim, SYMBOL, 0.0, 0.0, 0.0).with_slippage_terms(terms);
    (book, model)
}

/// No terms: the `slippage` field itself for every fill, on a bar or a quote, and no bar or print kept.
#[test]
fn a_book_given_no_terms_is_the_flat_fraction_and_keeps_no_bar() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, SYMBOL, FLAT, 0.0, 0.0);
    for i in 0..30 {
        c.on_bar(&bar_at(i));
        let (px, size) = print_at(i);
        c.on_tick_trade_key(Symbol::new(SYMBOL), px, size, i as i64);
    }
    assert!(c.terms.is_none(), "a book given no terms arms no model");
    let ts = 30 * 60_000;
    let on = Symbol::new(SYMBOL);
    assert_eq!(c.slippage_for(on, ts, &fill(ImpactLane::Bar, false)).to_bits(), FLAT.to_bits());
    assert_eq!(c.slippage_for(on, ts, &fill(ImpactLane::Bar, true)).to_bits(), FLAT.to_bits());
    assert_eq!(c.slippage_for(on, ts, &fill(ImpactLane::Quote, false)).to_bits(), FLAT.to_bits());
    assert!(c.terms.is_none(), "a print arms nothing either");
}

/// A taker pays the flat fraction plus the model over the last `window` bars that closed before the
/// fill, measured from the bounded window the book kept; a maker pays the flat fraction alone; too
/// few bars charge the flat fraction alone.
#[test]
fn a_taker_pays_the_model_over_the_closed_bars_and_a_maker_does_not() {
    let window = 4;
    let (mut c, model) = impact_book(window);
    let series: Vec<Bar> = (0..40).map(bar_at).collect();
    let (on, taker, maker) =
        (Symbol::new(SYMBOL), fill(ImpactLane::Bar, false), fill(ImpactLane::Bar, true));
    c.on_bar(&series[0]);
    c.on_bar(&series[1]);
    // two bars, the second the one a fill at its open falls inside: one closed bar, no return
    assert_eq!(c.slippage_for(on, series[1].timestamp, &taker).to_bits(), FLAT.to_bits());
    for b in &series[2..] {
        c.on_bar(b);
    }
    let last = series.last().expect("bars");
    let stats = window_stats_before(&series, last.timestamp, window).expect("measurable");
    let want = FLAT
        + model.impact_fraction_for(
            &ImpactInputs { qty: 5.0, average_volume: stats.average_volume, sigma: stats.sigma },
            ImpactTerms::Both,
        );
    assert!(want > FLAT, "the fixture must produce a real charge");
    assert_eq!(c.slippage_for(on, last.timestamp, &taker).to_bits(), want.to_bits());
    assert_eq!(c.slippage_for(on, last.timestamp, &maker).to_bits(), FLAT.to_bits());
    // another symbol's fill reads that symbol's bars, of which this book holds none
    let other = Symbol::new("ETHUSDT");
    assert_eq!(c.slippage_for(other, last.timestamp, &taker).to_bits(), FLAT.to_bits());
}

/// Print `i` of a zig-zag tape with a varying size (a sell print's size is signed, and kept unsigned).
fn print_at(i: usize) -> (f64, f64) {
    let price = 200.0 + if i.is_multiple_of(3) { 0.5 } else { -0.25 } * (1.0 + i as f64 / 7.0);
    let size = (2.0 + (i % 4) as f64) * if i.is_multiple_of(2) { 1.0 } else { -1.0 };
    (price, size)
}

/// A taker filled on a QUOTE pays the model over the last `window` trade prints, the simulator's tick-lane
/// window (`ImpactModelTickWindow`), and a taker filled on a BAR still pays it over the closed bars, bit for bit
/// what it paid before the prints existed. With no print yet a quote fill pays the flat fraction alone, however
/// many bars are measurable: the tick lane never falls back to bars. A maker on a quote crossed the spread and
/// pays what the taker pays, as the simulator's tick lane charges it.
#[test]
fn a_quote_fill_reads_the_prints_and_a_bar_fill_the_bars() {
    let window = 5;
    let (mut c, model) = impact_book(window);
    let series: Vec<Bar> = (0..40).map(bar_at).collect();
    for b in &series {
        c.on_bar(b);
    }
    let on = Symbol::new(SYMBOL);
    let last = series.last().expect("bars").timestamp;
    let on_bars = c.slippage_for(on, last, &fill(ImpactLane::Bar, false));
    assert!(on_bars > FLAT, "the bars are measurable");
    assert_eq!(
        c.slippage_for(on, last, &fill(ImpactLane::Quote, false)).to_bits(),
        FLAT.to_bits(),
        "no print yet: a quote fill measures nothing, and never the bars"
    );

    let mut want_window = ImpactModelTickWindow::with_capacity(window);
    for i in 0..12 {
        let (px, size) = print_at(i);
        c.on_tick_trade_key(Symbol::new(SYMBOL), px, size, last + i as i64);
        want_window.push(px, size.abs());
    }
    // another symbol's print is not this book's
    c.on_tick_trade_key(Symbol::new("ETHUSDT"), 1.0, 1e9, last + 99);
    let stats = want_window.stats().expect("measurable");
    let want = FLAT
        + model.impact_fraction_for(
            &ImpactInputs { qty: 5.0, average_volume: stats.average_volume, sigma: stats.sigma },
            ImpactTerms::Both,
        );
    let on_quote = c.slippage_for(on, last + 100, &fill(ImpactLane::Quote, false));
    assert_eq!(on_quote.to_bits(), want.to_bits(), "the last {window} prints, unsigned");
    assert_ne!(
        on_quote.to_bits(),
        on_bars.to_bits(),
        "the fixture must tell the two contexts apart"
    );
    assert_eq!(
        c.slippage_for(on, last, &fill(ImpactLane::Bar, false)).to_bits(),
        on_bars.to_bits(),
        "a bar fill reads the bars, the prints moved nothing there"
    );
    assert_eq!(
        c.slippage_for(on, last + 100, &fill(ImpactLane::Quote, true)).to_bits(),
        want.to_bits(),
        "a maker on a quote crossed the spread: it pays what the taker pays"
    );
    println!(
        "quote fill of 5 over the prints {on_quote}, over the closed bars {on_bars}, flat {FLAT}"
    );
}

/// **The lane is the book's**: a fill on a bar is the bar lane, a fill on a quote the quote lane, and the
/// book-walk lane once the walk is on AND a book was handed (with none yet the walk is the L1 quote rule).
/// The charge reads the order's limit (`OrderResting::fill_limit`) and its maker flag as given.
#[test]
fn the_impact_charge_names_the_lane_the_book_priced_the_fill_on() {
    let (c, _) = impact_book(5);
    let limit = OrderResting { price: Some(103.0), ..OrderResting::new(OrderKind::Limit, 1, 7.0) };
    let on_bar = c.impact_charge(&limit, (102.0, FillMode::NextOpen), true, None);
    let want = ImpactCharge {
        lane: ImpactLane::Bar,
        is_maker: true,
        side: 1,
        size: 7.0,
        price: 102.0,
        coin: None,
        limit: Some(103.0),
    };
    assert_eq!(on_bar, want);
    let on_quote = c.impact_charge(&limit, (102.0, FillMode::Tick), true, None);
    assert_eq!(on_quote.lane, ImpactLane::Quote);

    let mut walking = impact_book(5).0.with_book_walk();
    let unwalked = walking.impact_charge(&limit, (102.0, FillMode::Tick), true, None);
    assert_eq!(unwalked.lane, ImpactLane::Quote, "no book handed yet: the L1 quote rule");
    let mut book = vike_marketdata::L2Book::new(0.25);
    book.apply_snapshot(
        1,
        &[vike_marketdata::L2BookLevel::new(101.0, 10.0)],
        &[vike_marketdata::L2BookLevel::new(102.0, 10.0)],
    );
    walking.on_l2_book(Symbol::new(SYMBOL), &Arc::new(book));
    let walked = walking.impact_charge(&limit, (102.0, FillMode::Tick), true, None);
    assert_eq!(walked.lane, ImpactLane::BookWalk);
    let on_bar = walking.impact_charge(&limit, (102.0, FillMode::Close), true, None);
    assert_eq!(on_bar.lane, ImpactLane::Bar, "a bar fill walks nothing");
}

/// **An inverse order on a coin-counted series is compared in the coin**: on the bar lane of a venue whose
/// inverse candles count the settle coin (deribit's), the charge carries the contract's value, so the law
/// compares the order's coin worth (`settle_coin_quantity`); a quote's prints, a linear contract and a
/// venue whose candles count contracts compare the size itself.
#[test]
fn an_inverse_order_on_coin_counted_candles_is_compared_in_the_coin() {
    let inverse = Some(ContractValue::inverse(10.0));
    let deribit = ExecutionClientPaper::new(Venue::Deribit, "BTC-PERPETUAL", 0.0, 0.0, 0.0);
    assert_eq!(deribit.coin_counted(ImpactLane::Bar, inverse), inverse);
    assert_eq!(deribit.coin_counted(ImpactLane::Quote, inverse), None, "a print counts dollars");
    assert_eq!(deribit.coin_counted(ImpactLane::Bar, None), None, "a linear contract");
    let bybit = ExecutionClientPaper::new(Venue::Bybit, "BTCUSD", 0.0, 0.0, 0.0);
    assert_eq!(bybit.coin_counted(ImpactLane::Bar, inverse), None, "its candles count contracts");
}

/// **A booked inverse fill on coin-counted bars pays the coin charge** (`client/fill.rs`'s `booked_price` hands
/// the book's own inverse unit to the charge): a deribit market buy of 1,000 dollars books the price the law gives
/// with the contract's value, not the one comparing the dollars with the coin the bars count.
#[test]
fn a_booked_inverse_fill_on_coin_counted_bars_pays_the_coin_charge() {
    let (symbol, window, qty) = ("BTCUSD.P", 4, 1_000.0);
    let unit = paper_contract_value(Venue::Deribit, Symbol::new(symbol)).expect("its face");
    assert_eq!(unit.kind, vike_model::NotionalKind::Inverse);
    let model: Arc<dyn ImpactModel> = Arc::new(ImpactModelAlmgrenChriss::default());
    let impact = Some((Arc::clone(&model), window));
    let terms = ProfileEngineSlippageTerms { fraction: FLAT, amount: 0.0, impact };
    let mut c =
        ExecutionClientPaper::new(Venue::Deribit, symbol, 0.0, 0.0, 0.0).with_slippage_terms(terms);
    let series: Vec<Bar> = (0..40).map(bar_at).collect();
    for b in &series[..39] {
        c.on_bar(b);
    }
    let buy = vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("m"),
        venue: Venue::Deribit,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    c.submit(&buy, &vike_order_sessions::test_support::table()).unwrap();
    let last = &series[39];
    c.on_bar(last);
    let stats = || window_stats_before(&series, last.timestamp, window);
    let price = |coin| {
        let charge = ImpactCharge {
            lane: ImpactLane::Bar,
            is_maker: false,
            side: 1,
            size: qty,
            price: last.open,
            coin,
            limit: None,
        };
        let slip = vike_fills::market_impact::fill_slippage(FLAT, &*model, &charge, stats).0;
        vike_fills::broker_sim::adverse_fill_price(last.open, 1, slip)
    };
    let booked: Vec<f64> = c.fills.lock().unwrap().iter().map(|f| f.price).collect();
    assert_eq!(booked.len(), 1, "the market buy filled once");
    assert_eq!(booked[0].to_bits(), price(Some(unit)).to_bits(), "compared in the coin");
    assert_ne!(booked[0].to_bits(), price(None).to_bits(), "the fixture tells the two apart");
}
