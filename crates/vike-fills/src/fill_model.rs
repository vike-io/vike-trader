//! Pluggable fill-price models, selected by available data (tiered fill engine).
//!
//! - [`FillModelBar`] (no ticks): delegate to `order_fill_price` — the pre-tick behavior.
//! - [`FillModelTick`] (L1 quotes): market orders cross the real spread (buy@ask / sell@bid)
//!   when the event carries a quote (handed beside its bar: a [`Bar`] carries prices only, decision
//!   0328); a single-quote-tick bar (high == low) triggers resting orders off the quote side; a
//!   consolidated bar delegates.
//! - [`FillModelL2Book`] (L1 + L2 book): a taker is priced by CONSUMING the resting book, not
//!   by reading one tick price.
//! - [`trailing_path_fill`] (a trailing order with an ACTIVATION level, on a bar): the bar walked
//!   as a path, the one walk the simulator, the paper book and the live core's emulator share; a caller sends such an order
//!   there instead of to its tier, and on a tick only activates it ([`trailing_activation_reached`]).
//!   Where such an order STARTS when it is placed is [`trailing_seed`], one law for the live core and the paper book.
//! - [`side_bar`] (a bar carrying the [`BarSides`] the venue's quotes drew over its window): which
//!   path an order is judged on, a buy the ask's and a sell the bid's, so the bar laws above fill it
//!   like the venue, never at the mid or a print (the paper book's live bars; owner 2026-11-16).
//! - A fill at a bar's close (`vike_model::FillMode::Close`; the owner's ruling of 2026-11-30, S8) is stamped at the
//!   bar's END, `vike_marketdata::interval::bar_close`, on both books (the paper book's `fill_at_close`, the
//!   simulator's close passes): only the stamp moves; its price, gates, grid and impact window still read the bar.
//!
//! All tiers return a RAW price; the engine still applies `adverse_fill_price` slippage and
//! routes the fill through `compute_fill` (parity preserved).
//!
//! # Why the L2 tier exists (and why it is not one strategy's bug)
//!
//! Every tier above it prices a taker at a price NOBODY WAS OFFERING: [`FillModelTick`] fills a
//! market buy at the quote's ask (the top of book, at any size), and on a quote-less trade tape
//! `order_fill_price` fills at the PRINT, where somebody else already took the liquidity. A
//! taker can obtain neither. The error always favours the strategy and scales with size, because
//! top-of-book is the cheapest share on the ladder.
//!
//! Measured on the Polymarket `btc-updown-5m` tape over 835 entries (`cheap_np_depth`, PR #650):
//! the tape print averaged **0.2683** while the resting best ask at the same instant averaged
//! **0.3063**, and in 738 of 835 cases there was NO resting ask at the printed price at all. That
//! is a ~4 cent per-share error on a strategy whose whole edge bar is 5.5 cents — and it is not
//! specific to that strategy. Any strategy that takes liquidity on the tick path is mispriced the
//! same way. Hence the fix lives HERE, in the engine, and not in a strategy.
//!
//! [`FillModelL2Book`] is ADDITIVE: it is reached only via `FillModelKind::L2Book`, which nothing
//! selects by default, so every existing model, test and published number is byte-identical.

// Both laws live in vike-model and are named there, never re-exported here: `order_fill_price` is
// the fill-trigger oracle (shared with the vike-core OrderEmulationBook emulator), and
// `vike_marketdata::book_taker_price` is THE taker-price law — a property of an order book, not of a
// simulation, that the live path needs too (pre-trade sizing, checking realised fills).
use vike_marketdata::{Bar, BarSides, L2Book};
use vike_model::{
    ContractValue, OrderKind, OrderResting, limit_part, order_fill_price,
    trailing_activation_reached,
};

pub trait FillModel {
    fn fill_price(&self, order: &mut OrderResting, bar: &Bar) -> Option<f64>;

    /// The BOOK-AWARE fill price. Defaults to [`FillModel::fill_price`], so a tier with no use for
    /// depth is unchanged; only [`FillModelL2Book`] overrides it.
    fn fill_price_book(
        &self,
        order: &mut OrderResting,
        bar: &Bar,
        book: Option<&L2Book>,
    ) -> Option<f64> {
        let _ = book;
        self.fill_price(order, bar)
    }
}

/// Bar-level fills (no tick data) — identical to the pre-tick engine.
#[derive(Debug, Default, Clone, Copy)]
pub struct FillModelBar;

impl FillModel for FillModelBar {
    fn fill_price(&self, order: &mut OrderResting, bar: &Bar) -> Option<f64> {
        order_fill_price(order, bar)
    }
}

/// L1 spread-crossing fill model. Not a [`FillModel`]: it reads the event's QUOTE beside its bar.
#[derive(Debug, Default, Clone, Copy)]
pub struct FillModelTick;

impl FillModelTick {
    /// The fill price of `order` on `bar`, the event whose best bid and ask are `quote` (`(bid, ask)`: a quote
    /// tick's; `None` on a print or a bar, where this tier is the bar law).
    pub fn fill_price(
        &self,
        order: &mut OrderResting,
        bar: &Bar,
        quote: Option<(f64, f64)>,
    ) -> Option<f64> {
        let buy = order.side > 0;
        let kind = order.kind;
        // Slice-1 preserved: a MARKET order crosses the real spread whenever quotes are
        // present, for ANY bar shape (consolidated multi-tick bar or single tick). A
        // market-to-limit is that market order on its first event: an L1 quote has no depth, so it
        // fills whole there.
        if let Some((bid, ask)) = quote
            && matches!(kind, OrderKind::Market | OrderKind::MarketToLimit)
        {
            return Some(if buy { ask } else { bid });
        }
        // Slice-2: quote-side triggering for resting orders + market_close, ONLY for a SINGLE
        // quote tick (high == low). A consolidated bar (high != low) delegates.
        if let Some((bid, ask)) = quote
            && bar.high == bar.low
        {
            let quote = if buy { ask } else { bid };
            match kind {
                OrderKind::MarketClose => return Some(quote),
                // a discretionary limit is judged at its discretion (`order_fill_price`'s law)
                OrderKind::Limit | OrderKind::LimitClose => {
                    let price = order.discretion_limit(order.price.expect("limit requires price"));
                    return if buy {
                        if ask <= price { Some(quote) } else { None }
                    } else if bid >= price {
                        Some(quote)
                    } else {
                        None
                    };
                }
                // a stop the quote does not fire is adjusted when the quote reached its level
                OrderKind::Stop => {
                    let price = order.price.expect("stop requires price");
                    let fill = vike_model::stop_trigger_reached(order.side, quote, quote, price)
                        .then_some(quote);
                    if fill.is_none() {
                        vike_model::apply_stop_adjust(order, quote, quote);
                    }
                    return fill;
                }
                OrderKind::Trailing => {
                    return quote_trailing_fire(order, bid, ask)
                        .map(|_| if order.side < 0 { bid } else { ask });
                }
                // `order_fill_price`'s trailing-limit law on the quote: it fires as the trailing
                // stop above does, its limit is set off the stop it fired at, and the limit part
                // fills at the quote within L, else the order rests as the Limit at L.
                OrderKind::TrailingLimit => {
                    let stop = quote_trailing_fire(order, bid, ask)?;
                    let limit = order.trailing_limit_at(stop);
                    order.limit = Some(limit);
                    if (buy && quote <= limit) || (!buy && quote >= limit) {
                        return Some(quote);
                    }
                    order.rest_as_limit();
                    return None;
                }
                // `order_fill_price`'s trailing take-profit law on the quote: the mirror of the
                // trailing stop's (a sell trails the lowest bid and fires on a bid at or above T, a
                // buy the highest ask); with an offset, the limit part as the trailing limit's.
                OrderKind::TrailingTakeProfit => {
                    let trigger = quote_trailing_touch(order, bid, ask)?;
                    if order.limit_offset.is_none() {
                        return Some(quote);
                    }
                    let limit = order.trailing_limit_at(trigger);
                    order.limit = Some(limit);
                    if (buy && quote <= limit) || (!buy && quote >= limit) {
                        return Some(quote);
                    }
                    order.rest_as_limit();
                    return None;
                }
                // `order_fill_price`'s stop-limit / if-touched law on the quote: the stop-limit
                // triggers as the stop above does, the take-profit as the limit does; then a
                // take-profit with no limit fills at the quote, and the limit part fills at the
                // quote when it is within L, else the order rests as the Limit at L.
                OrderKind::StopLimit | OrderKind::TakeProfit => {
                    let trigger = order.price.expect("a trigger kind requires price");
                    // a take-profit buy fires on a quote at or below T, a sell at or above it
                    let fired = if kind == OrderKind::StopLimit {
                        vike_model::stop_trigger_reached(order.side, quote, quote, trigger)
                    } else if buy {
                        quote <= trigger
                    } else {
                        quote >= trigger
                    };
                    if !fired {
                        vike_model::apply_stop_adjust(order, quote, quote);
                        return None;
                    }
                    if kind == OrderKind::TakeProfit && order.limit.is_none() {
                        return Some(quote);
                    }
                    let limit = order.limit.expect("stop_limit requires limit");
                    if (buy && quote <= limit) || (!buy && quote >= limit) {
                        return Some(quote);
                    }
                    order.rest_as_limit();
                    return None;
                }
                // unreachable: handled above when there is a quote
                OrderKind::Market | OrderKind::MarketToLimit => {}
                // an auction clears at ONE price, the traded open or close: no side of the quote
                // is crossed, so the bar law below prices it
                OrderKind::AuctionOpen
                | OrderKind::AuctionClose
                | OrderKind::AuctionOpenToLimit => {}
            }
        }
        order_fill_price(order, bar)
    }
}

/// The trailing law on ONE quote tick, for `Trailing` and `TrailingLimit`: `Some(stop)` when the
/// quote reaches the stop the extreme implies, else the extreme ratchets with the quote and `None`.
fn quote_trailing_fire(order: &mut OrderResting, bid: f64, ask: f64) -> Option<f64> {
    // side<0 protects a long (sell-stop trailing the bid);
    // side>0 protects a short (buy-stop trailing the ask).
    let extreme = order.extreme.expect("trailing requires extreme");
    let trail = order.trail_distance(extreme);
    if order.side < 0 {
        let trigger = extreme - trail;
        if bid <= trigger {
            return Some(trigger);
        }
        order.extreme = Some(extreme.max(bid));
        return None;
    }
    let trigger = extreme + trail;
    if ask >= trigger {
        return Some(trigger);
    }
    order.extreme = Some(extreme.min(ask));
    None
}

/// The trailing take-profit law on ONE quote tick: `Some(trigger)` when the quote reaches, from the
/// favourable side, the trigger the extreme implies (a sell's bid at or above low + trail, a buy's ask
/// at or below high − trail), else the extreme ratchets with the quote and `None`.
fn quote_trailing_touch(order: &mut OrderResting, bid: f64, ask: f64) -> Option<f64> {
    let extreme = order.extreme.expect("trailing_take_profit requires extreme");
    let trail = order.trail_distance(extreme);
    if order.side < 0 {
        let trigger = extreme + trail;
        if bid >= trigger {
            return Some(trigger);
        }
        order.extreme = Some(extreme.min(bid));
        return None;
    }
    let trigger = extreme - trail;
    if ask <= trigger {
        return Some(trigger);
    }
    order.extreme = Some(extreme.max(ask));
    None
}

/// **The trailing PATH walk**: one bar of a `Trailing` or `TrailingLimit` order that has an
/// activation level. ONE walk for the simulator, the paper book and the live core's emulator
/// (`vike_core::ConditionalArms`), so none of the three can disagree.
///
/// **Inputs**, all on `o` but the bar:
/// - `bar`, the path: open, the nearer extreme, the farther one, close (an exact tie goes low first;
///   unmeasured: no measured exit depends on it);
/// - `o.side`: a sell (`< 0`) trails the high and fires on the way down, a buy the low, on the way up;
/// - `o.trail`: the distance in price, required unless `o.trail_percent` states it as a percent of the
///   extreme ([`OrderResting::trail_distance`]);
/// - `o.activation`: the level, REQUIRED (an order with none is not this walk's: it takes
///   `vike_model::order_fill_price`'s plain law); [`trailing_activation_reached`] judges each point;
/// - `o.extreme`: `None` until the level is reached (set at the first point that reaches it), the
///   best price since then;
/// - `o.limit_offset`: a `TrailingLimit`'s offset, required there.
///
/// **Output**: `Some(price)` when the order fires on this bar and fills, else `None`. Each point
/// moves the extreme only after the stop P it implies (`extreme - trail` for a sell, `extreme +
/// trail` for a buy) has been tested; P fires at its own level, or at the point before it when a gap
/// already carried the price past it (only an open can do that): the fire price A. A `Trailing`
/// fills at A. A `TrailingLimit` sets `o.limit` to L ([`OrderResting::trailing_limit_at`] of P) and
/// takes the stop-limit's limit part with that A ([`limit_part`], decision 0257): the better of L
/// and A when the bar reaches L, else `None` and the order RESTS, in place, as the plain `Limit` at
/// L ([`OrderResting::rest_as_limit`]). A is a price the path traded and L is no better than P, so on
/// one bar only an open gapped past L rests it; finer data (a sub-bar, a tick) can show a hole
/// anywhere. Mutates `o.extreme`, and a fired `TrailingLimit`'s `limit` (and kind, when it rests).
///
/// ⚠ **A caller walks it on EVERY bar the order lives, not only the one that activates it.** The
/// plain arm of `vike_model::order_fill_price` tests the PRIOR bar's extreme and ratchets afterwards,
/// so it cannot stop on a high made inside the same bar. Measured against one reference list of 579
/// trailing exits: 579 exact with this walk, 441 with the plain arm after activation. A tick has no
/// path: there a caller only activates the order on its quote and hands it to its tier's own law.
pub fn trailing_path_fill(o: &mut OrderResting, bar: &Bar) -> Option<f64> {
    let level = o.activation.expect("the trailing path walk requires an activation");
    let (stop, fired) = path_fire(o, level, bar)?;
    if o.kind != OrderKind::TrailingLimit {
        return Some(fired);
    }
    o.limit = Some(o.trailing_limit_at(stop));
    limit_part(o, bar, fired)
}

/// **The extreme a trailing order of `side` starts from when it is placed** (the live core's form): with no
/// `activation` level it trails from `mark` now, and with no mark above 0 (`None`, or at or under 0) it has nothing to trail from:
/// `None`, which the caller REFUSES (a NaN mark is kept, as the core's `<= 0.0` test keeps it); with a level it trails
/// from `mark` only when that is above 0 and has already reached the level ([`trailing_activation_reached`]), else
/// `None` and it waits, unarmed, for the price that reaches it. Where the price comes from is the caller's: the live
/// core's `arm_conditional_as` reads its side's price, the paper book's `submit` and `rest_journaled` the standing
/// quote's side or the last close's (R22), and `vike_simulator`'s `OrderBrokerSimulator::seed_trailing` its mark, or the
/// close of the bar whose own order pass hands it a fill (the core's book's last close then), for an order with a level (one with none
/// trails from its mark there, a mark of 0 too).
#[inline]
pub fn trailing_seed(side: i32, mark: Option<f64>, activation: Option<f64>) -> Option<f64> {
    let mark = mark.unwrap_or(0.0);
    match activation {
        None if mark <= 0.0 => None,
        None => Some(mark),
        Some(level) => {
            (mark > 0.0 && trailing_activation_reached(side, mark, level)).then_some(mark)
        }
    }
}

/// **Which of several triggered legs of ONE order list fills first inside one bar**: the indices of
/// `prices` in the order the bar's path (the one [`trailing_path_fill`] walks) first reaches each,
/// a tie keeping the given order. `prices[i]` is where leg `i` fills on this bar: its level the
/// path crosses, or the open it gapped past (reached at once). ONE rule for the simulator and the
/// paper book (two entries of a straddle in one bar: the first to fill is the one its OCO or OUO
/// link resolves first), and an ASSUMPTION, as any order inside one bar is.
#[must_use]
pub fn path_order(bar: &Bar, prices: &[f64]) -> Vec<usize> {
    let [open, near, _, _] = bar.path_points();
    // the distance the path travels before it first prints `px`
    let reach = |px: f64| {
        if (px - open) * (near - open) >= 0.0 && (px - open).abs() <= (near - open).abs() {
            (px - open).abs()
        } else {
            (near - open).abs() + (px - near).abs()
        }
    };
    let mut order: Vec<usize> = (0..prices.len()).collect();
    order.sort_by(|&a, &b| reach(prices[a]).total_cmp(&reach(prices[b])));
    order
}

/// [`trailing_path_fill`]'s walk: `Some((stop P, fire price A))` on the point that fires it.
fn path_fire(o: &mut OrderResting, level: f64, bar: &Bar) -> Option<(f64, f64)> {
    let mut previous = bar.open;
    for point in bar.path_points() {
        match o.extreme {
            None if trailing_activation_reached(o.side, point, level) => {
                o.extreme = Some(point);
            }
            None => {}
            Some(extreme) if o.side < 0 => {
                // a percent trail's distance moves with the extreme (`OrderResting::trail_distance`)
                let trigger = extreme - o.trail_distance(extreme);
                if point <= trigger {
                    return Some((trigger, trigger.min(previous)));
                }
                o.extreme = Some(extreme.max(point));
            }
            Some(extreme) => {
                let trigger = extreme + o.trail_distance(extreme);
                if point >= trigger {
                    return Some((trigger, trigger.max(previous)));
                }
                o.extreme = Some(extreme.min(point));
            }
        }
        previous = point;
    }
    None
}

/// L1 + **L2** fills: the trigger law of [`FillModelTick`], the PRICE from walking the book.
///
/// * **WHEN** an order fills is unchanged — [`FillModelTick`] decides it, including the stop /
///   trailing trigger arithmetic and its `extreme` bookkeeping.
/// * **WHAT PRICE** it fills at is re-derived by `vike_marketdata::book_taker_price`: the VWAP of
///   consuming the resting book for the order's OWN SIZE, best level outward (harmonic on an
///   inverse contract, [`FillModelL2Book::fill_price_book_valued`]). A resting LIMIT also caps the
///   walk at its own price, so only liquidity it would genuinely have crossed can fill it.
///
/// **No book, no change.** With `book == None` this tier IS [`FillModelTick`], byte for byte, so
/// mixing a book-carrying symbol and a bookless one in a single run is well-defined.
///
/// **Insufficient depth does not fill.** When the displayed book cannot cover the order's size
/// (within its limit, if any) the order stays resting and waits for liquidity — the one
/// behavioural difference a strategy will notice, and the honest one: the alternative fills size
/// the market never showed. It is also the venue semantics this tier was built for: an order
/// marketable when the strategy decides but not when the matching engine looks **rests on the
/// book** rather than filling or vanishing. Composed with `crate::latency::LatencyModelKind`, the
/// "decide at `T`, match at `T + Δ`" rule falls out — see
/// `crate::latency::LatencyModelKind::venue_hold_ms`.
#[derive(Debug, Default, Clone, Copy)]
pub struct FillModelL2Book;

impl FillModelL2Book {
    /// The book-aware fill price of an order on a contract worth `value` a unit: every walk is
    /// [`ContractValue::taker_price`], `book_taker_price` itself on a linear contract (bit for bit)
    /// and the walked levels' HARMONIC average on an inverse one, whose cost is the coin each level
    /// takes (`ContractValue::average_price`). `quote` is the event's best bid and ask, as [`FillModelTick`] reads it.
    pub fn fill_price_book_valued(
        &self,
        order: &mut OrderResting,
        bar: &Bar,
        quote: Option<(f64, f64)>,
        book: Option<&L2Book>,
        value: ContractValue,
    ) -> Option<f64> {
        let Some(book) = book else { return FillModelTick.fill_price(order, bar, quote) };
        match order.kind {
            // A market taker crosses whatever is resting, uncapped, for its own size.
            OrderKind::Market | OrderKind::MarketClose => {
                value.taker_price(book, order.side, order.size, None)
            }
            // A marketable limit crosses only up to its own price; one the book has moved away from
            // gets `None` (the within-limit depth cannot cover it) and therefore RESTS.
            OrderKind::Limit | OrderKind::LimitClose => {
                // a discretionary limit crosses up to its discretion
                let price = order.discretion_limit(order.price?);
                value.taker_price(book, order.side, order.size, Some(price))
            }
            // Stops and trailing stops keep the L1 TRIGGER law verbatim (it owns the `extreme`
            // mutation), then are priced as the takers they are; size the book cannot cover leaves
            // the stop armed for the next event, like every other kind here.
            OrderKind::Stop | OrderKind::Trailing => {
                FillModelTick.fill_price(order, bar, quote)?;
                value.taker_price(book, order.side, order.size, None)
            }
            // A stop-limit, if-touched, trailing-limit or trailing take-profit order keeps the L1 law
            // for its trigger (and for its limit at the quote), then walks the book capped at its
            // limit: depth the limit cannot cover rests it as the `Limit` at L. With no limit it walks
            // uncapped and, like a stop, stays armed for the next event when the book cannot cover it.
            OrderKind::StopLimit
            | OrderKind::TakeProfit
            | OrderKind::TrailingLimit
            | OrderKind::TrailingTakeProfit => {
                FillModelTick.fill_price(order, bar, quote)?;
                let px = value.taker_price(book, order.side, order.size, order.limit);
                if px.is_none() && order.limit.is_some() {
                    order.rest_as_limit();
                }
                px
            }
            // A market-to-limit takes ONLY the best opposite level, at its price, and its limit is
            // that price. This tier fills whole or not at all, so a best level that cannot cover the
            // size rests the WHOLE order as the `Limit` there (no partial fill to keep). An empty
            // side leaves it a market-to-limit for the next event.
            OrderKind::MarketToLimit => {
                let best = if order.side > 0 { book.best_ask() } else { book.best_bid() }?;
                order.limit = Some(best.price);
                let px = value.taker_price(book, order.side, order.size, order.limit);
                if px.is_none() {
                    order.rest_as_limit();
                }
                px
            }
            // An auction clears at one price, not by walking the book that stood before it.
            OrderKind::AuctionOpen | OrderKind::AuctionClose | OrderKind::AuctionOpenToLimit => {
                FillModelTick.fill_price(order, bar, quote)
            }
        }
    }
}

/// **The post-only law**: would a LIMIT order at `limit_px` TAKE liquidity against `taker_px`, the
/// price the other side of the book is offering right now (the ask for a buy, the bid for a sell)?
/// A post-only order that would is REFUSED when it arrives — it never executes, at the limit or at
/// the better price, and it never rests (a venue answers a crossing post-only order with a
/// rejection or a cancel, never a taker fill). Touching the price counts as crossing: a buy at the
/// ask lifts it. `side` is the workspace sign (+1 buy / -1 sell); a non-finite price, or a side
/// that is neither, crosses nothing (`false`: the caller's own price checks refuse those).
///
/// ONE law for the simulator (`vike_simulator`'s `OrderBrokerSimulator::submit_limit_post_only`) and the paper
/// exchange (`vike_paper`'s `submit`), so backtest == paper holds for a maker-only order too.
#[must_use]
pub fn post_only_would_cross(side: i32, limit_px: f64, taker_px: f64) -> bool {
    match side.signum() {
        1 => limit_px >= taker_px,
        -1 => limit_px <= taker_px,
        _ => false,
    }
}

/// The taker price a post-only check reads off a bar: with the quote `sides` the venue drew over its
/// window, the ask's close (buy) or the bid's (sell), what that side offered last; else the bar's close
/// (the last price traded is the only reference a quote-less bar has). `side` as in
/// [`post_only_would_cross`].
#[must_use]
pub fn post_only_reference(side: i32, bar: &Bar, sides: Option<&BarSides>) -> f64 {
    match sides {
        Some(s) if side > 0 => s.ask.close,
        Some(s) => s.bid.close,
        None => bar.close,
    }
}

/// **The quote-side law** (owner, 2026-11-16: "paper fills like the real venue, never at the mid"):
/// the path an order of `side` and `kind` is judged on, when its bar carries the [`BarSides`] the
/// venue's quotes drew over its window (a mid bar, a candle of trades or of mids alike). A BUY meets
/// the ASK's path and a SELL the BID's, for every kind, so a
/// market buy fills at the ask, a buy limit only once the ask reaches it, a sell stop triggers on
/// the bid, and the bar laws ([`order_fill_price`], [`trailing_path_fill`]) run unchanged on that
/// side's prices. On a window of ONE quote this is [`FillModelTick`]'s quote rule exactly (the tick
/// tier the simulator fills quote ticks with). An auction clears at one traded price and crosses no
/// side ([`FillModelTick`]'s rule): it keeps `bar`. No sides (every stored bar a backtest replays, a
/// bar no quote came beside): `bar` itself, so nothing changes.
#[must_use]
pub fn side_bar<'a>(
    side: i32,
    kind: OrderKind,
    bar: &'a Bar,
    sides: Option<&'a BarSides>,
) -> &'a Bar {
    match sides {
        None => bar,
        Some(_)
            if matches!(
                kind,
                OrderKind::AuctionOpen | OrderKind::AuctionClose | OrderKind::AuctionOpenToLimit
            ) =>
        {
            bar
        }
        Some(sides) if side > 0 => &sides.ask,
        Some(sides) => &sides.bid,
    }
}

#[path = "fill_model_tests.rs"]
#[cfg(test)]
mod fill_model_tests;
