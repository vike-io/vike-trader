//! **The quote reach moves nothing** (`crates/vike-paper/src/client/reach.rs`): a book that skips the pass over its
//! resting orders on a quote reaching none of their levels gives the SAME events, fills and pass state
//! (`ExecutionClientPaper::pass_state`) as a book judging the whole book on every quote
//! (`ExecutionClientPaper::judging_every_quote`), step for step, over random books under random quote paths.
//!
//! The books hold every kind this book rests: market and on-close orders, limits (discretionary, all-or-none,
//! post-only, post-only with a release), stops with and without an adjustment, stop-limits, take-profits with and
//! without a limit, the three trailing kinds (price and percent trails, with and without an activation), time and price
//! releases, the moment's release (`bars_closed`), GTD and DAY deadlines and reduce-only orders. Pegged orders are
//! offered too (refused at the submit by both books). Between the quotes (two-sided, one-sided, locked, on the levels
//! themselves: every price is on a quarter grid) come bars, cancels, modifies, trigger modifies and close fills.
//!
//! ⚠ The failure seeds are this file's neighbour, `quote_reach.proptest-regressions`, where proptest reads them for an
//! integration test (the root `CLAUDE.md`'s rule): its cases were recorded against deliberately broken reaches and
//! pass on the real one.

use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;
use vike_execution::ExecutionClient;
use vike_marketdata::{Bar, Symbol};
use vike_model::{
    OrderAttributes, OrderCancelIntent, OrderPeg, OrderPegAnchor, OrderRelease, OrderReleasePrice,
    OrderReleasePriceSide, OrderRequest, OrderStopAdjust, OrderStopAdjustTo, OrderType,
    TimeInForce, Venue,
};
use vike_order_sessions::test_support::{key, table};
use vike_paper::ExecutionClientPaper;

const SYMBOL: &str = "BTCUSDT";
/// Three seconds before a UTC midnight: a run of a hundred steps of 100 ms crosses it, so a DAY order expires.
const START: i64 = 86_400_000 - 3_000;
const STEP_MS: i64 = 100;

/// One order a step places, its prices as offsets from the mid at the time (quarters, so a quote meets a level exactly).
#[derive(Clone, Debug)]
struct Placed {
    /// 0 market, 1-2 limit, 3 post-only limit, 4 stop, 5 stop-limit, 6 take-profit, 7 limit-if-touched, 8 trailing,
    /// 9 trailing limit, 10 trailing take-profit, 11 pegged
    kind: u8,
    side: i32,
    qty: u8,
    /// the price or trigger, from the mid
    at: f64,
    /// a limit from `at`, a trailing limit's offset, a take-profit's limit
    limit: f64,
    /// 0-5 GTC, 6 GTD, 7 DAY, 8 IOC, 9 FOK
    tif: u8,
    /// 0-5 none, 6 time, 7 time and price; with its delay and its level from the mid
    release: (u8, i64, f64),
    on_close: bool,
    discretion: Option<f64>,
    all_or_none: bool,
    /// a stop's adjustment: its level from the trigger (on the protected side), the target's move, the target kind
    adjust: Option<(f64, f64, u8)>,
    /// a trail (a percent when `true`) and an activation from the mid
    trail: (f64, bool, Option<f64>),
    reduce_only: bool,
}

#[derive(Clone, Debug)]
enum Step {
    Place(Box<Placed>),
    /// the quote the mid moved to, its spread, and 0-7 two-sided, 8 the bid alone, 9 the ask alone
    Quote {
        moved: f64,
        spread: f64,
        sides: u8,
    },
    /// a bar from the mid to the mid moved, widened by `range`
    Bar {
        moved: f64,
        range: f64,
    },
    Cancel(usize),
    Modify {
        which: usize,
        qty: Option<u8>,
        at: Option<f64>,
    },
    ModifyTrigger {
        which: usize,
        at: f64,
    },
    CloseFill(usize),
    Moment,
}

fn quarters(range: std::ops::RangeInclusive<i32>) -> impl Strategy<Value = f64> {
    range.prop_map(|q| f64::from(q) * 0.25)
}

fn placed() -> impl Strategy<Value = Placed> {
    let order = (
        0u8..12,
        prop_oneof![Just(1), Just(-1)],
        1u8..4,
        quarters(-24..=24),
        quarters(-12..=12),
        0u8..10,
        (0u8..8, 0i64..1_500, quarters(-12..=12)),
    );
    let terms = (
        any::<bool>(),
        prop::option::weighted(0.15, quarters(1..=4)),
        prop::bool::weighted(0.1),
        prop::option::weighted(0.4, (quarters(1..=16), quarters(-8..=8), 0u8..3)),
        (quarters(2..=12), any::<bool>(), prop::option::weighted(0.3, quarters(-16..=16))),
        prop::bool::weighted(0.1),
    );
    (order, terms).prop_map(
        |(
            (kind, side, qty, at, limit, tif, release),
            (on_close, discretion, all_or_none, adjust, trail, reduce_only),
        )| Placed {
            kind,
            side,
            qty,
            at,
            limit,
            tif,
            release,
            on_close,
            discretion,
            all_or_none,
            adjust,
            trail,
            reduce_only,
        },
    )
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        30 => placed().prop_map(|p| Step::Place(Box::new(p))),
        45 => (quarters(-8..=8), quarters(0..=4), 0u8..10)
            .prop_map(|(moved, spread, sides)| Step::Quote { moved, spread, sides }),
        8 => (quarters(-8..=8), quarters(0..=8)).prop_map(|(moved, range)| Step::Bar { moved, range }),
        5 => any::<usize>().prop_map(Step::Cancel),
        5 => (any::<usize>(), prop::option::of(1u8..4), prop::option::of(quarters(-24..=24)))
            .prop_map(|(which, qty, at)| Step::Modify { which, qty, at }),
        2 => (any::<usize>(), quarters(-24..=24)).prop_map(|(which, at)| Step::ModifyTrigger { which, at }),
        3 => any::<usize>().prop_map(Step::CloseFill),
        2 => Just(Step::Moment),
    ]
}

/// The request `p` places as the `n`th order at `mid` and `now`.
fn request(p: &Placed, n: usize, mid: f64, now: i64) -> OrderRequest {
    let s = f64::from(p.side);
    let px = mid + p.at;
    let mut r = OrderRequest {
        order_client_id: key(&format!("o{n}")),
        venue: Venue::Binance,
        symbol: SYMBOL.into(),
        side: p.side,
        qty: f64::from(p.qty),
        timestamp: now,
        reduce_only: p.reduce_only,
        ..Default::default()
    };
    match p.kind {
        0 => r.order_type = OrderType::Market,
        1..=3 => {
            r.order_type = OrderType::Limit;
            r.price = Some(px);
            if p.discretion.is_some() || p.all_or_none {
                r.attributes = Some(OrderAttributes {
                    all_or_none: p.all_or_none,
                    sweep_to_fill: false,
                    discretionary_amount: p.discretion,
                });
            }
        }
        4 | 5 => {
            r.order_type = if p.kind == 4 { OrderType::Stop } else { OrderType::StopLimit };
            r.trigger_price = Some(px);
            if p.kind == 5 {
                r.price = Some(px + p.limit);
            }
            if let Some((above, moved, target)) = p.adjust {
                // the level on the protected side: above a sell stop, below a buy stop
                let at = px - s * above;
                let stop = px + moved;
                let to = match target {
                    0 => OrderStopAdjustTo::Stop { stop },
                    1 => OrderStopAdjustTo::StopLimit { stop, limit: stop - s * 0.5 },
                    _ => {
                        OrderStopAdjustTo::Trailing { stop, trail: Some(1.0), trail_percent: None }
                    }
                };
                r.adjust = Some(OrderStopAdjust { at, to });
            }
        }
        6 | 7 => {
            r.order_type = OrderType::TakeProfit;
            r.trigger_price = Some(px);
            if p.kind == 7 {
                r.price = Some(px + p.limit);
            }
        }
        8..=10 => {
            r.order_type = match p.kind {
                8 => OrderType::Trailing,
                9 => OrderType::TrailingLimit,
                _ => OrderType::TrailingTakeProfit,
            };
            let (trail, percent, activation) = p.trail;
            if percent {
                r.trail_percent = Some(trail / 4.0);
            } else {
                r.trail = Some(trail);
            }
            r.trigger_price = activation.map(|a| mid + a);
            if p.kind == 9 || (p.kind == 10 && p.limit > 0.0) {
                r.limit_offset = Some(p.limit.abs());
            }
        }
        _ => {
            r.order_type = OrderType::Pegged;
            r.peg = Some(OrderPeg { anchor: OrderPegAnchor::Mid, offset: p.at });
        }
    }
    r.on_close = p.on_close && p.kind <= 1;
    r.time_in_force = match (p.kind, p.tif) {
        (3, _) => TimeInForce::PostOnly,
        (_, 6) => TimeInForce::Gtd,
        (_, 7) => TimeInForce::Day,
        (_, 8) => TimeInForce::Ioc,
        (_, 9) => TimeInForce::Fok,
        _ => TimeInForce::Gtc,
    };
    if r.time_in_force == TimeInForce::Gtd {
        r.gtd_expiry = Some(now + p.release.1);
    }
    let (release, delay, level) = p.release;
    if release >= 6 {
        let price = (release == 7).then(|| OrderReleasePrice {
            symbol: SYMBOL.into(),
            level: mid + level,
            side: if level > 0.0 {
                OrderReleasePriceSide::Above
            } else {
                OrderReleasePriceSide::Below
            },
            venue: None,
        });
        r.release = Some(OrderRelease { at: now + delay, price });
    }
    r
}

/// The order a step names by `i`, of those placed so far.
fn pick(placed: &[OrderRequest], i: usize) -> Option<OrderRequest> {
    (!placed.is_empty()).then(|| placed[i % placed.len()].clone())
}

/// `steps` on `book`: after each, its events and (with `states`) its pass state, then every fill.
fn transcript(mut book: ExecutionClientPaper, steps: &[Step], states: bool) -> Vec<String> {
    let sessions = table();
    let symbol = Symbol::new(SYMBOL);
    let mut placed: Vec<OrderRequest> = Vec::new();
    let mut mid = 100.0;
    let mut now = START;
    let mut out = Vec::new();
    // a first bar, so a trailing order has a price to trail from
    book.on_bar(&Bar::ohlcv(now, mid, mid + 1.0, mid - 1.0, mid, 1.0));
    for step in steps {
        now += STEP_MS;
        match step {
            Step::Place(p) => {
                let r = request(p, placed.len(), mid, now);
                let sent = book.submit(&r, &sessions);
                out.push(format!("submit {sent:?}"));
                placed.push(r);
            }
            Step::Quote { moved, spread, sides } => {
                mid = (mid + moved).clamp(20.0, 180.0);
                let (mut bid, mut ask) = (mid - spread / 2.0, mid + spread / 2.0);
                match sides {
                    8 => ask = 0.0,
                    9 => bid = f64::NAN,
                    _ => {}
                }
                book.on_tick_quote_key(symbol, bid, ask, now);
            }
            Step::Bar { moved, range } => {
                let close = (mid + moved).clamp(20.0, 180.0);
                let bar = Bar::ohlcv(
                    now,
                    mid,
                    mid.max(close) + range,
                    mid.min(close) - range,
                    close,
                    1.0,
                );
                book.on_bar(&bar);
                mid = close;
            }
            Step::Cancel(i) => {
                if let Some(r) = pick(&placed, *i) {
                    let sent =
                        book.cancel(r.order_client_id, &sessions, OrderCancelIntent::Unspecified);
                    out.push(format!("cancel {sent:?}"));
                }
            }
            Step::Modify { which, qty, at } => {
                if let Some(r) = pick(&placed, *which) {
                    let (qty, price) = (qty.map(f64::from), at.map(|a| mid + a));
                    out.push(format!("modify {:?}", book.modify(&r, &sessions, qty, price)));
                }
            }
            Step::ModifyTrigger { which, at } => {
                if let Some(r) = pick(&placed, *which) {
                    let sent = book.modify_trigger(&r, &sessions, None, None, mid + at);
                    out.push(format!("modify trigger {sent:?}"));
                }
            }
            Step::CloseFill(i) => {
                if let Some(r) = pick(&placed, *i) {
                    book.fill_at_close(&[r.order_client_id], 60_000);
                }
            }
            Step::Moment => book.bars_closed(now),
        }
        let events: Vec<_> = std::iter::from_fn(|| book.poll_events()).collect();
        out.push(format!("{events:?}"));
        if states {
            out.push(book.pass_state());
        }
    }
    out.push(format!("{:?}", book.fills.lock().expect("the fills").as_slice()));
    out
}

fn book() -> ExecutionClientPaper {
    ExecutionClientPaper::new(Venue::Binance, SYMBOL, 0.0, 0.0002, 0.0005)
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 512,
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("proptest-regressions"))),
        ..ProptestConfig::default()
    })]

    /// Every step of a random run gives the same events and state, and the run the same fills, with the quote reach
    /// as with every quote judged.
    #[test]
    fn the_reach_moves_the_book_as_judging_every_quote_does(steps in prop::collection::vec(step(), 1..120)) {
        let reached = transcript(book(), &steps, true);
        let judged = transcript(book().judging_every_quote(), &steps, true);
        prop_assert_eq!(reached.len(), judged.len());
        for (at, (reached, judged)) in reached.iter().zip(&judged).enumerate() {
            prop_assert_eq!(reached, judged, "line {} of the transcript", at);
        }
    }
}

/// The proof is not vacuous: the random books fill, trigger, adjust, expire and cancel on quotes. Read on one long
/// run of the deterministic seed, so it reads the same every time.
#[test]
fn the_random_books_fill_on_quotes() {
    use proptest::strategy::ValueTree;
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let steps = prop::collection::vec(step(), 2_000..=2_000)
        .new_tree(&mut runner)
        .expect("a run")
        .current();
    let lines = transcript(book(), &steps, false).join("\n");
    for word in ["Fill(", "OrderTriggered(", "OrderModified(", "OrderExpired(", "OrderCanceled("] {
        assert!(lines.contains(word), "a long random run says {word}");
    }
}
