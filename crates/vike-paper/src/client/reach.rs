//! **Where a quote can move the resting book** (`ExecutionClientPaper::reach`): per side, the prices a quote must reach
//! before any resting order fires, triggers or changes, so `quote_now` judges the book only on a quote that reaches
//! one. Every quote is still asked on its own (a quote that crosses a limit for one tick fills it, paper = live); only
//! the pass over the book is skipped, for a quote it would leave exactly as it was.
//!
//! The levels are the bar law's own on a quote's one-price bar (`vike_model::order_fill_price`, on the side
//! `vike_fills::fill_model::side_bar` gives the order: a buy the ask, any other order the bid). A quote at P moves
//! - a buy `Limit` at L (its discretion's, `OrderResting::discretion_limit`), a buy `LimitClose` at L and a buy
//!   `TakeProfit` at T when P <= the level, a buy `Stop` or `StopLimit` at T when P >= T;
//! - a sell the mirror: a limit, a limit-on-close or a take-profit when P >= the level, a stop or stop-limit when P <= T;
//! - a stop's or stop-limit's adjustment (`vike_model::apply_stop_adjust`) at its `at`: P <= it for a buy, P >= it for
//!   a sell (that law's own side test, `side < 0`).
//!
//! Any quote may move every other order, so its book's reach is EVERY price ([`QuoteReach::ALL`]): a market kind and a
//! market-on-close (they fill at once), an auction kind (judged on the mid), a trailing kind (it ratchets its extreme
//! on a quote that does not fire it), an order missing the level its law `expect`s (the pass then fails as it did),
//! and any book holding a post-only order back for its release (judged once, at the release, against the quote before
//! it). An order its release or its OTO parent holds keeps its levels in the reach: judged while held it moves
//! nothing, and released it moves only where they are crossed. A pegged order never rests here (`submit` refuses it).
//!
//! **Exact as the book changes**: the reach is read again ([`QuoteReach::of`]) at the first quote after any change of
//! what it reads, `pending` and `post_only_at_release`. Both change only through `Watched::edit`, and every edit marks
//! the idle word's `BUSY_REACH` (`client/watched.rs`): an order arriving, modified, filled, cancelled, expired or
//! changed by a pass (a stop adjusted, a stop-limit rested as its limit). A book with a timed order or opt-in terms
//! takes `quote_now`'s cold door, which judges every quote as before.

use vike_model::{OrderKind, OrderResting};

use super::ExecutionClientPaper;
use super::watched::BUSY_REACH;

/// [`ExecutionClientPaper::reach`]: a two-sided quote moves the book when its ask is at or below `buy.0` or at or above
/// `buy.1`, or its bid is at or below `sell.0` or at or above `sell.1` (the module doc). Never NaN: every level is
/// folded in by `f64::max`/`f64::min` from an infinite start, so a NaN level (which no quote reaches by the law) drops
/// out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct QuoteReach {
    buy: (f64, f64),
    sell: (f64, f64),
}

impl QuoteReach {
    /// Nothing resting: no quote moves the book.
    pub(super) const NONE: Self = QuoteReach {
        buy: (f64::NEG_INFINITY, f64::INFINITY),
        sell: (f64::NEG_INFINITY, f64::INFINITY),
    };

    /// Any quote may move the book.
    const ALL: Self = QuoteReach {
        buy: (f64::INFINITY, f64::NEG_INFINITY),
        sell: (f64::INFINITY, f64::NEG_INFINITY),
    };

    /// The reach of the resting `orders`, every price while `post_only_held` (a post-only order waits for its release).
    fn of(orders: &[OrderResting], post_only_held: bool) -> Self {
        if post_only_held {
            return Self::ALL;
        }
        let mut reach = Self::NONE;
        for o in orders {
            // the side's path the order is judged on (`side_bar`): a buy meets the ask, any other order the bid
            let buy = o.side > 0;
            // the level at or below which (`low`) and at or above which (`high`) this order moves
            let (mut low, mut high) = (f64::NEG_INFINITY, f64::INFINITY);
            match o.kind {
                OrderKind::Limit | OrderKind::LimitClose | OrderKind::TakeProfit => {
                    let Some(price) = o.price else { return Self::ALL };
                    let level =
                        if o.kind == OrderKind::Limit { o.discretion_limit(price) } else { price };
                    if buy { low = level } else { high = level }
                }
                OrderKind::Stop | OrderKind::StopLimit => {
                    let Some(trigger) = o.price else { return Self::ALL };
                    if buy {
                        high = trigger
                    } else {
                        low = trigger
                    }
                    if let Some(adjust) = o.adjust.as_deref() {
                        if o.side < 0 {
                            high = high.min(adjust.at);
                        } else {
                            low = low.max(adjust.at);
                        }
                    }
                }
                OrderKind::Market
                | OrderKind::MarketClose
                | OrderKind::MarketToLimit
                | OrderKind::AuctionOpen
                | OrderKind::AuctionClose
                | OrderKind::AuctionOpenToLimit
                | OrderKind::Trailing
                | OrderKind::TrailingLimit
                | OrderKind::TrailingTakeProfit => return Self::ALL,
            }
            let side = if buy { &mut reach.buy } else { &mut reach.sell };
            side.0 = side.0.max(low);
            side.1 = side.1.min(high);
        }
        reach
    }

    /// Whether the quote `bid`/`ask` (each a finite price above zero) reaches a level of this reach.
    #[inline]
    fn moves(&self, bid: f64, ask: f64) -> bool {
        ask <= self.buy.0 || ask >= self.buy.1 || bid <= self.sell.0 || bid >= self.sell.1
    }
}

impl ExecutionClientPaper {
    /// Whether the two-sided quote `bid`/`ask` can move the resting book ([`QuoteReach`]): `false` when the pass over
    /// the book would leave every order, event and state as it was. The reach is read again first when a change
    /// marked it (`BUSY_REACH`).
    #[inline]
    pub(super) fn quote_moves(&mut self, bid: f64, ask: f64) -> bool {
        if self.busy & BUSY_REACH != 0 {
            self.read_reach();
        }
        debug_assert!(
            self.every_quote
                || self.reach
                    == QuoteReach::of(&self.pending, !self.post_only_at_release.is_empty()),
            "the quote reach was not read again after the book changed"
        );
        self.reach.moves(bid, ask)
    }

    /// [`Self::quote_moves`]' read of the reach, every price on a book judging every quote
    /// ([`Self::judging_every_quote`]). Out of line: it runs on the first quote after a change only.
    #[inline(never)]
    fn read_reach(&mut self) {
        self.busy &= !BUSY_REACH;
        self.reach = if self.every_quote {
            QuoteReach::ALL
        } else {
            QuoteReach::of(&self.pending, !self.post_only_at_release.is_empty())
        };
    }
}
