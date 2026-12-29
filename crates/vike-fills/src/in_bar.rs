//! **The in-bar rules' laws** (`vike_model::InBarRules`, decision 0269 item 5, decision 0327): where in the resting
//! book an order stands and which levels a bar's walk is cut at, so the walk meets the book in the order the rules
//! say. Pure functions over the book a caller holds (`OrderResting`s in book order), ONE body for the paper book
//! (`vike_paper::ExecutionClientPaper::with_in_bar`, the book a backtest on the core fills through) and, after its
//! switch, the simulator, whose copies wait for it: `crates/vike-simulator/src/engine/sim_broker/in_bar.rs`'s
//! `queue_by_price`, `level`, `cut_walk`, `queue_at`, the tail of `file_exit_leg` and `commit_gapped`, and
//! `crates/vike-simulator/src/engine/sim_broker/intake.rs`'s first arm of `seed_trailing`.
//!
//! An exit is named by the caller's own value `E` (the paper book's `vike_model::InBarExit`), read through `exit_of`
//! by an order's `qid`; `is_quote` says which orders are the maker law's quotes, which no rule reads (each book keeps
//! its own). Levels compare exactly (`f64::total_cmp`, no epsilon), as the simulator's do. The cut itself is
//! `crate::bar_walk::cut_at`. Each function is asked once per bar arrival or per submit of a book that armed its rule,
//! never on a book that armed none.

use vike_model::{OrderKind, OrderResting};

/// The level the price order ranks `o` by: its price, else its activation, else its extreme, else 0.
#[must_use]
pub fn level(o: &OrderResting) -> f64 {
    o.price.or(o.activation).or(o.extreme).unwrap_or(0.0)
}

/// **`InBarRules::price_order`'s book**: the order `book` is put in at a bar's arrival, as indices into it. Market
/// orders first as they came, then entries (not reduce-only), then exits (reduce-only), each by its [`level`] from the
/// lowest, the legs of one exit together at their lowest level with its stop first, then its limit, then the rest, a
/// reduce-only order of no exit after the exits' legs of its level; the maker law's quotes last, as they came. With
/// `ties` (`InBarRules::ties_in_placement_order`) each leg ranks at its own level instead, keeping its place in the
/// book. A stable sort, so equal keys keep their order; a NaN level sorts last instead of stopping the run.
pub fn price_order<E: Copy + Eq>(
    book: &[OrderResting],
    exit_of: impl Fn(u64) -> Option<E>,
    is_quote: impl Fn(u64) -> bool,
    ties: bool,
) -> Vec<usize> {
    let keys: Vec<(u8, f64, usize, u8)> = book
        .iter()
        .enumerate()
        .map(|(i, o)| {
            if is_quote(o.qid) {
                return (3, 0.0, i, 0);
            }
            if o.kind == OrderKind::Market {
                return (0, 0.0, i, 0);
            }
            if !o.reduce_only {
                return (1, level(o), i, 0);
            }
            if ties {
                return (2, level(o), i, 0);
            }
            let Some(exit) = exit_of(o.qid) else { return (2, level(o), i, 3) };
            let legs = book.iter().enumerate().filter(|(_, p)| exit_of(p.qid) == Some(exit));
            let (first, lowest) =
                legs.fold((i, f64::INFINITY), |(f, l), (j, p)| (f.min(j), l.min(level(p))));
            let rank = match o.kind {
                OrderKind::Stop => 0,
                OrderKind::Limit => 1,
                _ => 2,
            };
            (2, lowest, first, rank)
        })
        .collect();
    let mut order: Vec<usize> = (0..book.len()).collect();
    order.sort_by(|&a, &b| {
        let (x, y) = (keys[a], keys[b]);
        x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)).then(x.2.cmp(&y.2)).then(x.3.cmp(&y.3))
    });
    order
}

/// **`InBarRules::price_order`'s cuts**: every level resting in `book` a bar's walk is cut at, sorted and distinct (a
/// stop's, a limit's, a stop-limit's and an if-touched order's trigger, an unactivated trailing order's activation, a
/// stop-limit's limit), the maker law's quotes cutting nothing. A level that is no number cuts nothing
/// (`crate::bar_walk::cut_at` cuts only strictly inside a stretch).
pub fn cut_levels(book: &[OrderResting], is_quote: impl Fn(u64) -> bool) -> Vec<f64> {
    let mut levels: Vec<f64> = book
        .iter()
        .filter(|o| !is_quote(o.qid))
        .flat_map(|o| {
            let trigger = match o.kind {
                OrderKind::Stop
                | OrderKind::Limit
                | OrderKind::StopLimit
                | OrderKind::TakeProfit => o.price,
                OrderKind::Trailing | OrderKind::TrailingLimit if o.extreme.is_none() => {
                    o.activation
                }
                _ => None,
            };
            trigger.into_iter().chain(o.limit.filter(|_| o.kind == OrderKind::StopLimit))
        })
        .collect();
    levels.sort_by(f64::total_cmp);
    levels.dedup();
    levels
}

/// **`InBarRules::queue_order`**: where the new order `o` joins `book` (the book without it): a market order after
/// the market orders resting and ahead of everything else, a buy ahead of the first resting sell that is no market
/// order, anything else last; a reduce-only stop or limit placed while a fill at `delivering` is delivered, which
/// that price is already past, ahead of the whole book. The maker law's quotes are passed over (no order queues by
/// one); the caller puts a quote itself last.
pub fn queue_at(
    book: &[OrderResting],
    o: &OrderResting,
    delivering: Option<f64>,
    is_quote: impl Fn(u64) -> bool,
) -> usize {
    if let Some(price) = delivering
        && o.reduce_only
        && let (OrderKind::Stop | OrderKind::Limit, Some(level)) = (o.kind, o.price)
    {
        let side = f64::from(o.side);
        let past = if o.kind == OrderKind::Stop {
            side * (price - level) >= 0.0
        } else {
            side * (level - price) >= 0.0
        };
        if past {
            return 0;
        }
    }
    let market = o.kind == OrderKind::Market;
    let buy = o.side > 0;
    book.iter()
        .position(|r| {
            r.kind != OrderKind::Market && (market || (buy && r.side < 0)) && !is_quote(r.qid)
        })
        .unwrap_or(book.len())
}

/// **`InBarRules::queue_order` on an exit's legs**: where the leg at `at` of `book`, a leg of `exit`, goes instead,
/// when it is an if-touched leg (`OrderKind::TakeProfit`): ahead of the first resting limit of its exit before it.
/// `None`: it stays.
pub fn exit_leg_ahead<E: Copy + Eq>(
    book: &[OrderResting],
    at: usize,
    exit: E,
    exit_of: impl Fn(u64) -> Option<E>,
) -> Option<usize> {
    if book.get(at)?.kind != OrderKind::TakeProfit {
        return None;
    }
    book[..at].iter().position(|o| o.kind == OrderKind::Limit && exit_of(o.qid) == Some(exit))
}

/// **`InBarRules::committed_stops`**: the `qid`s of the stops of `book` the bar's `open` commits, each to stop being
/// reduce-only: an exit's stop the open gaps through (`(open − level) · side ≥ 0`) when no other leg of its exit gaps
/// at that open (a limit or an if-touched leg at `(open − level) · side ≤ 0`). None with a market order in the book.
pub fn committed_stops<E: Copy + Eq>(
    book: &[OrderResting],
    open: f64,
    exit_of: impl Fn(u64) -> Option<E>,
) -> Vec<u64> {
    if book.iter().any(|o| o.kind == OrderKind::Market) {
        return Vec::new();
    }
    let gapped = |o: &OrderResting| match (o.kind, o.price) {
        (OrderKind::Stop, Some(level)) => (open - level) * f64::from(o.side) >= 0.0,
        (OrderKind::Limit | OrderKind::TakeProfit, Some(level)) => {
            (open - level) * f64::from(o.side) <= 0.0
        }
        _ => false,
    };
    book.iter()
        .filter(|o| o.kind == OrderKind::Stop && gapped(o))
        .filter_map(|o| {
            let exit = exit_of(o.qid)?;
            let mates = book.iter().filter(|m| exit_of(m.qid) == Some(exit) && gapped(m));
            (mates.count() == 1).then_some(o.qid)
        })
        .collect()
}

/// **`InBarRules::trail_from_fill`**: whether a trailing order with an `activation` level, placed while a fill at
/// `delivering` is delivered, waits unarmed (no extreme) for the next price to reach that level, instead of being
/// armed by the last close (`crate::fill_model::trailing_seed`).
#[must_use]
pub fn trail_from_fill(activation: Option<f64>, delivering: Option<f64>) -> bool {
    activation.is_some() && delivering.is_some()
}

#[path = "in_bar_tests.rs"]
#[cfg(test)]
mod in_bar_tests;
