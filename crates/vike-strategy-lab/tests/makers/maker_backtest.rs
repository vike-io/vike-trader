//! A COPY of `crates/vike-simulator/tests/fills/maker_backtest.rs`, the maker being the strategy FILE
//! (`strategies/market_making/spread_maker.rs`) instead of `vike_market_making`'s: every assertion unchanged.
//!
//! Backtesting the `vike-market-making` `SpreadMaker` through the sim engine — the step-3 deliverable:
//! the maker mounts on `OrderBrokerSimulator`'s order seam (`OrderBroker`), and resting TAGGED limit quotes
//! fill on a crossing move by the maker law (`StrategyEngineConfig::quotes_maker`, `StrategyEngine::fill_tagged`). These are
//! BEHAVIORAL / plumbing checks: does the maker rest a
//! two-sided quote, get filled when the market crosses it, capture the spread on a round-trip, skew
//! its sizes with inventory, and pull-then-resume a side under the fill-rate breaker?
//!
//! FILL MODEL — SIMPLE CROSSING (see `engine::StrategyEngine::fill_tagged` for the full contract):
//! a resting bid (buy limit) fills when the market moves at-or-below its price; a resting ask at-or-
//! above. It reuses the golden-gated `order_fill_price` (Bar model) `OrderKind::Limit` branch, so it
//! can never drift from the untagged fill math. It is deliberately NOT queue-position aware: a quote
//! fills the instant price touches it (as if always first in the queue), in full, with a free
//! modify-in-place. That makes sim maker fills/PnL an OPTIMISTIC bound — full L2 queue-position
//! modeling is the R8 follow-up (`FillModelL2Book`). Do not read these PnLs as a fill-rate forecast.
//!
//! The maker is driven off L1 QUOTE ticks (its `on_tick_quote` lane), replayed through `run_ticks`.
//! Commission/slippage are zero (default `StrategyEngineConfig`), so every asserted price/size/PnL is exact.

use super::spread_maker::SpreadMaker;
use vike_analytics::TradingRecord;
use vike_model::test_support::maker::as_test_params;
use vike_model::{OrderKind, OrderResting, QuoteStyle};
use vike_simulator::{StrategyEngine, StrategyEngineConfig, TickEvent};

const SYMBOL: &str = "TOK";

/// One L1 quote at `timestamp` (ms). The maker's `Mid` style quotes off `mid = (bid + ask) / 2`.
fn q(timestamp: i64, bid: f64, ask: f64) -> TickEvent {
    vike_simulator::test_support::quote(SYMBOL, timestamp, bid, ask, 1.0, 1.0)
}

/// The maker's quote on `side` (`"bid"`: its buy, `"ask"`: its sell) while it rests on the book: the one order of that
/// side placed through the seam (`OrderBrokerSimulator::seam_orders_of`; the maker here quotes one order a side). Its
/// label is words, so the side is read off the order.
fn quote<'a>(engine: &'a StrategyEngine<SpreadMaker>, side: &str) -> Option<&'a OrderResting> {
    let buy = side == "bid";
    let orders = engine.core.seam_orders_of(SYMBOL);
    orders.into_iter().find(|(_, o)| (o.side > 0) == buy).map(|(_, o)| o)
}

/// Mount `maker` on a single-symbol sim engine and replay `ticks` through the tick path. Returns the
/// engine (read its resting quotes, [`quote`], + net position back) and the run result
/// (trades/fills). The maker law (`StrategyEngineConfig::quotes_maker`) fills its quotes.
fn run_maker(
    maker: SpreadMaker,
    ticks: Vec<TickEvent>,
    mirror: bool,
) -> (StrategyEngine<SpreadMaker>, TradingRecord) {
    let params = StrategyEngineConfig { mirror, quotes_maker: true, ..Default::default() };
    let mut engine = StrategyEngine::new(vec![(SYMBOL.to_string(), Vec::new())], maker, params);
    let result = engine.run_ticks(&[(SYMBOL.to_string(), ticks)]);
    (engine, result)
}

/// The maker rests a two-sided quote: after one stable quote it has a resting bid at `mid − h` and a
/// resting ask at `mid + h`, each of base size, and no position (nothing has crossed).
#[test]
fn maker_rests_two_sided_quotes() {
    // qty 1, half-spread 0.5; two identical mid=100 quotes (market never moves → no fills).
    let (engine, result) =
        run_maker(SpreadMaker::new(1.0, 0.5), vec![q(1, 99.9, 100.1), q(2, 99.9, 100.1)], false);

    assert_eq!(
        engine.core.pending_of(SYMBOL).len(),
        2,
        "a two-sided maker rests exactly a bid and an ask"
    );

    let bid = quote(&engine, "bid").expect("bid rests");
    assert_eq!(bid.kind, OrderKind::Limit);
    assert_eq!(bid.side, 1);
    assert_eq!(bid.size, 1.0);
    assert_eq!(bid.price, Some(99.5)); // mid 100 − half_spread 0.5

    let ask = quote(&engine, "ask").expect("ask rests");
    assert_eq!(ask.kind, OrderKind::Limit);
    assert_eq!(ask.side, -1);
    assert_eq!(ask.size, 1.0);
    assert_eq!(ask.price, Some(100.5)); // mid 100 + half_spread 0.5

    assert_eq!(engine.core.symbol[0].pos.size, 0.0, "nothing crossed → flat");
    assert!(result.trades.is_empty(), "no round-trips yet");
}

/// A resting bid fills when the market crosses DOWN through it (the maker goes long as a maker), and
/// the offsetting ask then fills on the way back UP — a completed round-trip that captures the
/// spread. Both fills are MAKER fills.
#[test]
fn resting_bid_fills_then_ask_completes_round_trip() {
    // qty 1, half-spread 1.0 → first quote (mid 100) rests bid@99, ask@101.
    let ticks = vec![
        q(1, 99.5, 100.5),  // mid 100 → rest bid@99, ask@101
        q(2, 98.5, 99.5),   // mid 99  → crosses the bid@99 (fill, long +1); ask re-quotes to 100
        q(3, 100.5, 101.5), // mid 101 → crosses the ask@100 (fill, flat) — round-trip closed
    ];
    let (engine, result) = run_maker(SpreadMaker::new(1.0, 1.0), ticks, true);

    // Round-trip closed → flat, and exactly ONE completed trade capturing the 99→101 spread.
    assert_eq!(engine.core.symbol[0].pos.size, 0.0, "round-trip returns to flat");
    assert_eq!(result.trades.len(), 1);
    let trade = &result.trades[0];
    assert_eq!(trade.entry_price, 99.0);
    assert_eq!(trade.exit_price, 101.0);
    assert_eq!(trade.pnl, 2.0, "bought @99 as a maker, sold @101 → +2 gross");
    assert!(trade.is_long, "the maker bought first (long round-trip)");

    // Both legs were MAKER fills (passive resting limits), buy first then sell.
    let fills = engine.core.mirror_fills.as_ref().expect("mirror enabled");
    assert_eq!(fills.len(), 2, "one bid fill + one ask fill");
    assert_eq!(fills[0].side, 1);
    assert_eq!(fills[0].price, 99.0);
    assert!(fills[0].is_maker, "the resting bid fills as a MAKER");
    assert_eq!(fills[1].side, -1);
    assert_eq!(fills[1].price, 101.0);
    assert!(fills[1].is_maker, "the resting ask fills as a MAKER");
}

/// Inventory-skew shapes BOTH quote sizes: with a non-zero `target_inventory` the maker, even while
/// flat, leans toward its target — a bigger bid than ask when the target is above the position
/// (wants to BUY toward it). Pure `skew_multipliers` arithmetic, observed through the resting sizes.
#[test]
fn inventory_skew_shapes_both_quote_sizes() {
    // target +1, band 2, skew 0.5, flat position → imbalance = (0 − 1)/2 = −0.5;
    // bid_multiplier = 1 − 0.5·(−0.5) = 1.25, ask_multiplier = 1 + 0.5·(−0.5) = 0.75.
    let maker = SpreadMaker::new(1.0, 0.5).with_skew(1.0, 2.0, 0.5);
    let (engine, _) = run_maker(maker, vec![q(1, 99.9, 100.1)], false);

    let bid = quote(&engine, "bid").expect("bid rests");
    let ask = quote(&engine, "ask").expect("ask rests");
    assert_eq!(bid.size, 1.25, "bid grows: the maker leans to BUY toward its +1 target");
    assert_eq!(ask.size, 0.75, "ask shrinks symmetrically");
    assert!(bid.size > ask.size, "skew biases toward the target");
    // prices are unaffected by skew (skew shapes SIZES, the style prices)
    assert_eq!(bid.price, Some(99.5));
    assert_eq!(ask.price, Some(100.5));
}

/// Inventory-skew RESPONDS to a real filled position: once a bid fill leaves the maker long, it
/// re-quotes a LARGER offsetting ask (to sell the inventory back down) and a SMALLER new bid. Uses
/// skew target 0 so the long position itself drives the skew.
#[test]
fn inventory_skew_responds_to_filled_position() {
    // qty 1, half-spread 0.5, skew(target 0, band 1, intensity 0.5).
    let maker = SpreadMaker::new(1.0, 0.5).with_skew(0.0, 1.0, 0.5);
    let ticks = vec![
        q(1, 99.9, 100.1), // mid 100 → rest bid@99.5, ask@100.5 (flat → both size 1.0)
        q(2, 99.4, 99.6),  // mid 99.5 → crosses bid@99.5 (long +1); both sides re-quote skewed
    ];
    let (engine, _) = run_maker(maker, ticks, false);

    assert_eq!(engine.core.symbol[0].pos.size, 1.0, "the bid filled → maker is long 1");
    // long +1 with band 1, skew 0.5 → ask_multiplier = 1 + 0.5·1 = 1.5, bid_multiplier = 1 − 0.5·1 = 0.5.
    let ask = quote(&engine, "ask").expect("ask still rests");
    assert_eq!(ask.size, 1.5, "long inventory grows the offsetting ask (lean to sell down)");
    // The filled bid's end (`Filled`) reaches the maker after its fill and before this tick's hook,
    // as a venue sends it live, and the maker frees the side on it (`SpreadMaker::on_order_event`):
    // the side is re-quoted on the same tick, skewed down by the inventory it just bought.
    let bid = quote(&engine, "bid").expect("a filled side is re-quoted, as live re-quotes it");
    assert_eq!(bid.size, 0.5, "long inventory shrinks the new bid");
    assert_eq!(bid.price, Some(99.0), "mid 99.5 − half_spread 0.5");
}

/// The per-side fill-rate breaker RESPONDS: after a one-sided bid fill trips it, the bid is
/// suppressed for the cooldown and then RE-QUOTED once it expires. We contrast a breaker maker with
/// a plain maker on the SAME stream: inside the cooldown only the plain maker has a resting bid (it
/// re-quotes a filled side at once, as live does), and past it the breaker maker has one again,
/// proving the suppress→cooldown→resume cycle actually fired.
#[test]
fn fill_breaker_suppresses_then_resumes_the_hit_side() {
    // Stream: rest (t1), cross the bid (t2 → trips the breaker, arms cooldown to t=3000),
    // stay within cooldown (t2500), then past it (t3500). Market recovers to mid 99.6 so a
    // non-suppressed maker DOES re-bid — isolating the breaker's suppression as the cause.
    let stream = |n: usize| {
        let all = vec![
            q(1000, 99.9, 100.1), // mid 100.0 → rest bid@99.5, ask@100.5
            q(2000, 99.4, 99.6),  // mid 99.5 → cross bid@99.5 (long +1)
            q(2500, 99.5, 99.7),  // mid 99.6, still within cooldown (< 3000)
            q(3500, 99.5, 99.7),  // mid 99.6, cooldown expired (>= 3000)
        ];
        all.into_iter().take(n).collect::<Vec<_>>()
    };

    // window 100_000ms, trip at net 1.0 (a single 1.0 bid fill trips it), cooldown 1000ms.
    let brk = || SpreadMaker::new(1.0, 0.5).with_fill_breaker(100_000, 1.0, 1000);
    let plain = || SpreadMaker::new(1.0, 0.5); // identical, breaker OFF

    // Inside the cooldown (through t2500): the filled bid's end freed the side on both makers; the
    // breaker holds it down, the plain maker re-quoted it on the fill's own tick.
    let (brk_mid, _) = run_maker(brk(), stream(3), false);
    let (plain_mid, _) = run_maker(plain(), stream(3), false);
    assert!(quote(&brk_mid, "bid").is_none(), "the breaker suppresses the hit side");
    assert!(quote(&plain_mid, "bid").is_some(), "a plain maker re-quotes a filled side at once");

    let (brk_engine, _) = run_maker(brk(), stream(4), false);
    let (plain_engine, _) = run_maker(plain(), stream(4), false);

    // Both went long on the bid fill and hold it (the ask never crossed, nor did the new bid).
    assert_eq!(brk_engine.core.symbol[0].pos.size, 1.0);
    assert_eq!(plain_engine.core.symbol[0].pos.size, 1.0);

    // Past the cooldown the breaker maker RE-QUOTED its bid.
    assert!(
        quote(&brk_engine, "bid").is_some(),
        "breaker maker resumes the bid after the suppression cooldown",
    );
    assert!(quote(&plain_engine, "bid").is_some());
    // Both keep quoting the ask throughout (only the bid side was hit / suppressed).
    assert!(quote(&brk_engine, "ask").is_some());
    assert!(quote(&plain_engine, "ask").is_some());
}

/// The bug the owner ruled on 2026-11-12: a filled quote's END reaches the maker on the tick lane, so
/// the maker places a new quote on that side, as live re-quotes it. Before the fix the simulator sent
/// no end, the side stayed "placed" for good, every later modify reached no order, and the side never
/// quoted again: here the second bid fill could not happen.
#[test]
fn a_filled_quote_side_is_requoted_on_the_tick_lane() {
    let ticks = vec![
        q(1, 99.9, 100.1), // mid 100 → rest bid@99.5, ask@100.5
        q(2, 99.4, 99.6),  // mid 99.5 → crosses bid@99.5 (long +1); the side re-quotes at 99.0
        q(3, 98.9, 99.1),  // mid 99.0 → crosses the NEW bid@99.0 (long +2); re-quotes at 98.5
    ];
    let (engine, result) = run_maker(SpreadMaker::new(1.0, 0.5), ticks, true);

    let fills = engine.core.mirror_fills.as_ref().expect("mirror enabled");
    let bids: Vec<f64> = fills.iter().filter(|f| f.side == 1).map(|f| f.price).collect();
    assert_eq!(bids, [99.5, 99.0], "the re-quoted bid filled too: {fills:?}");
    assert_eq!(fills.len(), 2, "the ask (100.5, then 100.0, then 99.5) never crossed: {fills:?}");
    assert_eq!(engine.core.symbol[0].pos.size, 2.0);
    let bid = quote(&engine, "bid").expect("the side quotes again after each fill");
    assert_eq!(bid.price, Some(98.5), "mid 99.0 − half_spread 0.5");
    assert!(result.trades.is_empty(), "nothing sold yet");
}

// ---- Avellaneda–Stoikov pricing layer (audit mm-quote), mounted through the sim engine ----
//
// These drive the A-S maker over synthetic 0–1 (Polymarket-shaped) price ticks and assert the
// pricing PROPERTIES that need no PnL: it quotes around the reservation price, skews with filled
// inventory, and tightens toward the 0/1 walls (the bounded-variance hallmark). A deterministic
// config (`vike_model::test_support::maker::as_test_params`, shared with vike-market-making's pricing tests)
// — PureBernoulli variance (so V = p(1−p), no σ warmup) + a constant horizon (no resolution
// blackout) + a FIXED κ — makes every quoted price exact. `q_scale = 1` so the position IS q_norm.

/// An A-S maker on the 0.01 (Polymarket) grid: `with_quote_style(Mid, 1, 0.01)` sets the L1 tick
/// grid the A-S snap/wall-clamp reads; `Mid`'s `half_spread` is unused once A-S prices.
fn as_maker(gamma: f64) -> SpreadMaker {
    SpreadMaker::new(1.0, 0.5)
        .with_quote_style(QuoteStyle::Mid, 1, 0.01)
        .with_avellaneda_stoikov(as_test_params(gamma))
}

/// The A-S maker rests a two-sided quote SYMMETRIC around the fair mid when flat: a resting bid and
/// ask equidistant from 0.50, both on the 0.01 grid, strictly inside the walls — the reservation
/// price equals the mid at zero inventory, so the only asymmetry (there is none here) would be skew.
#[test]
fn avellaneda_stoikov_maker_quotes_symmetrically_around_the_mid_when_flat() {
    // stable mid 0.50, no crossing → no fills, maker stays flat
    let (engine, result) =
        run_maker(as_maker(0.5), vec![q(1, 0.49, 0.51), q(2, 0.49, 0.51)], false);

    let bid = quote(&engine, "bid").expect("bid rests").price.expect("priced");
    let ask = quote(&engine, "ask").expect("ask rests").price.expect("priced");

    assert!(bid < 0.5 && 0.5 < ask, "quotes straddle the fair mid: {bid}/{ask}");
    // symmetric about 0.50 (flat ⇒ r == s), so bid + ask == 1.0 on this grid
    assert!(((0.5 - bid) - (ask - 0.5)).abs() < 1e-9, "equidistant from the mid: {bid}/{ask}");
    // on the 0.01 grid
    assert!(((bid / 0.01).round() - bid / 0.01).abs() < 1e-6, "bid on grid: {bid}");
    assert!(((ask / 0.01).round() - ask / 0.01).abs() < 1e-6, "ask on grid: {ask}");
    assert_eq!(engine.core.symbol[0].pos.size, 0.0, "nothing crossed → flat");
    assert!(result.trades.is_empty(), "no round-trips");
}

/// Filled inventory SKEWS the quotes: once a resting bid fills and the maker is long, the reservation
/// price drops below the mid, so the resting ask is re-priced LOWER than a FLAT maker's ask at the
/// SAME mid (the maker leans to sell its inventory back down). We compare the long maker's ask at mid
/// 0.41 against a flat maker's ask at mid 0.41, so the ONLY difference is the inventory. (Note the
/// long run is read right after the fill: a further recovery would simply cross that aggressive ask
/// and close the round-trip — the maker working as intended.)
#[test]
fn avellaneda_stoikov_maker_skews_the_ask_down_when_long() {
    // FLAT baseline at mid 0.41: a stable quote, nothing crosses → ask rests at the flat A-S price.
    let (flat_engine, _) = run_maker(as_maker(0.5), vec![q(1, 0.40, 0.42)], false);
    assert_eq!(flat_engine.core.symbol[0].pos.size, 0.0, "baseline stays flat");
    let ask_flat = quote(&flat_engine, "ask").expect("flat ask").price.expect("priced");

    // LONG run: rest at mid 0.50, then a dip to mid 0.41 crosses the resting bid (~0.42) → long +1,
    // and the ask is re-priced at the SAME mid 0.41 but now carrying the inventory skew.
    let long_ticks = vec![
        q(1, 0.49, 0.51), // mid 0.50 → rest the A-S bid (~0.42) / ask
        q(2, 0.40, 0.42), // mid 0.41 crosses the bid → long +1; ask re-quotes skewed at mid 0.41
    ];
    let (long_engine, _) = run_maker(as_maker(0.5), long_ticks, false);
    assert_eq!(
        long_engine.core.symbol[0].pos.size, 1.0,
        "the resting bid filled → maker is long 1"
    );
    let ask_long = quote(&long_engine, "ask").expect("long ask").price.expect("priced");

    // same mid (0.41), differing only in inventory: long ⇒ the ask is pulled DOWN toward the mid.
    assert!(ask_long < ask_flat, "long inventory skews the ask DOWN: {ask_long} !< {ask_flat}");
    assert!(ask_long > 0.41, "but the posted ask never crosses the fair mid (standoff clamp)");
}

/// The Bernoulli-bounded variance TIGHTENS the spread toward the 0/1 walls: a flat maker at mid 0.90
/// (near the upper wall, `V = 0.9·0.1 = 0.09`) quotes a NARROWER spread than at mid 0.50
/// (`V = 0.25`, the peak). This is the 0–1 adaptation's signature — risk (and thus spread) vanishes
/// as the outcome becomes near-certain.
#[test]
fn avellaneda_stoikov_maker_spread_tightens_toward_the_walls() {
    let (mid_engine, _) = run_maker(as_maker(0.5), vec![q(1, 0.49, 0.51), q(2, 0.49, 0.51)], false);
    let price = |e: &StrategyEngine<SpreadMaker>, tag: &str| quote(e, tag).unwrap().price.unwrap();
    let mid_spread = price(&mid_engine, "ask") - price(&mid_engine, "bid");

    let (wall_engine, _) =
        run_maker(as_maker(0.5), vec![q(1, 0.89, 0.91), q(2, 0.89, 0.91)], false);
    let wall_bid = price(&wall_engine, "bid");
    let wall_ask = price(&wall_engine, "ask");
    let wall_spread = wall_ask - wall_bid;

    assert!(wall_bid < 0.9 && 0.9 < wall_ask, "still straddles the mid near the wall");
    assert!(
        wall_spread < mid_spread,
        "spread tighter near the wall: {wall_spread} !< {mid_spread}"
    );
}
