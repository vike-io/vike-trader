//! **One lane at a time** (double-judgement audit path A): a book's arms are judged by the best tick lane that spoke in
//! the last five seconds, the venue's LEAD lane first (the one its tick backtest replays: prints on a venue whose store
//! holds no quotes, quotes elsewhere), then the other of quotes and prints, then a book's top. So a price of another lane,
//! which may be older than the one the arm was just judged on, neither fires nor ratchets it. Each test arms a plain sell
//! stop at 105 under the profile's knob over a long of 1, on a core whose dispatch clock the test sets.

use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
use vike_order_sessions::OrderSessions;

/// A core on `venue`'s `X` holding a long of 1 and a plain sell stop at 105, judged on ticks, and its dispatch clock.
fn armed_stop(venue: Venue) -> (CoreThread<RecordingClient<OrderSessions>>, Arc<AtomicI64>) {
    let clock = Arc::new(AtomicI64::new(0));
    let read = Arc::clone(&clock);
    let mut c = held_core(venue, 1.0, true);
    c.hot.config.clock = Box::new(move || read.load(SeqCst));
    c.apply_intent(
        OrderIntent::ArmConditional(ConditionalIntent {
            venue,
            symbol: "X".into(),
            side: -1,
            qty: 1.0,
            price: Some(105.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        0,
    );
    assert_eq!(armed_count(&c), 1, "precondition: the stop rests: {:?}", c.hot.recent);
    (c, clock)
}

/// `msg` dispatched at `at` on the core's clock.
fn at(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    clock: &AtomicI64,
    at: i64,
    msg: vike_execution::Ingest,
) {
    clock.store(at, SeqCst);
    c.dispatch(msg);
}

fn quote(venue: Venue, bid: f64, ask: f64, ts: i64) -> vike_execution::Ingest {
    vike_execution::Ingest::Quote(vike_execution::QuoteUpdate {
        venue,
        symbol: "X".into(),
        quote: vike_marketdata::TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid,
            ask,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    })
}

fn print(venue: Venue, price: f64, ts: i64) -> vike_execution::Ingest {
    vike_execution::Ingest::Trade(vike_execution::TradeUpdate {
        venue,
        symbol: "X".into(),
        trade: vike_marketdata::TickTrade {
            timestamp: ts,
            local_timestamp: 0,
            price,
            size: 1.0,
            is_buyer_maker: true,
            symbol: "X".into(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    })
}

fn book_top(venue: Venue, bid: f64, ask: f64) -> vike_execution::Ingest {
    let mut book = vike_marketdata::L2Book::new(0.1);
    book.apply_snapshot(
        1,
        &[vike_marketdata::L2BookLevel { price: bid, qty: 1.0 }],
        &[vike_marketdata::L2BookLevel { price: ask, qty: 1.0 }],
    );
    vike_execution::Ingest::Book(Box::new(vike_execution::BookUpdate {
        venue,
        symbol: "X".into(),
        book: Arc::new(book),
        lane: vike_execution::TickLaneNo::NONE,
    }))
}

/// The sells the stop sent.
fn sent(c: &CoreThread<RecordingClient<OrderSessions>>) -> usize {
    c.hot.engine.client.submissions.iter().filter(|r| r.side < 0).count()
}

/// **A book top that lands after a quote fires no arm while the quotes speak.** Binance: the `@depth@100ms` batch's top
/// (bid 104, its window closed before the quote) reaches the core after the `@bookTicker` of bid 110. Judged, the stale
/// 104 fired the stop at 105 although the market stood at 110. The next quote that reaches 104 fires it, once.
#[test]
fn a_book_top_after_a_quote_fires_no_arm_while_the_quotes_speak() {
    let (mut c, clock) = armed_stop(Venue::Binance);
    at(&mut c, &clock, 0, quote(Venue::Binance, 110.0, 110.1, 0));
    at(&mut c, &clock, 40, book_top(Venue::Binance, 104.0, 104.1));
    assert_eq!(sent(&c), 0, "the book top judged the stop while the quotes spoke");
    at(&mut c, &clock, 80, quote(Venue::Binance, 104.0, 104.1, 80));
    assert_eq!((sent(&c), armed_count(&c)), (1, 0), "the quote at 104 fired the stop once");
}

/// **A print fires no arm of a quote-led venue while its quotes speak.** Deribit (its tick backtest's tape is the default,
/// quotes first) carries prints on their own socket, batched 100 ms: a print of 104 lands after the quote of 110 / 110.4.
#[test]
fn a_print_fires_no_arm_of_a_quote_led_venue_while_its_quotes_speak() {
    let (mut c, clock) = armed_stop(Venue::Deribit);
    at(&mut c, &clock, 0, quote(Venue::Deribit, 110.0, 110.4, 0));
    at(&mut c, &clock, 30, print(Venue::Deribit, 104.0, 30));
    assert_eq!(sent(&c), 0, "the print judged the stop while the quotes spoke");
    at(&mut c, &clock, 60, quote(Venue::Deribit, 104.0, 104.4, 60));
    assert_eq!((sent(&c), armed_count(&c)), (1, 0), "the quote at 104 fired the stop once");
}

/// **A quote fires no arm of a print-led venue while its prints speak** (backtest = live). A tick backtest of hyperliquid
/// or binance replays prints, the only tick tape their store holds, and never fires a stop on a quote; live judges the
/// prints the same way. The next print that reaches 104 fires it, once.
#[test]
fn a_quote_fires_no_arm_of_a_print_led_venue_while_its_prints_speak() {
    for venue in [Venue::Hyperliquid, Venue::Binance] {
        let (mut c, clock) = armed_stop(venue);
        at(&mut c, &clock, 0, print(venue, 110.0, 0));
        at(&mut c, &clock, 30, quote(venue, 104.0, 104.5, 30));
        assert_eq!(sent(&c), 0, "{venue}: the quote judged the stop while the prints spoke");
        at(&mut c, &clock, 60, print(venue, 104.0, 60));
        assert_eq!(
            (sent(&c), armed_count(&c)),
            (1, 0),
            "{venue}: the print at 104 fired the stop once"
        );
    }
}

/// **A lower lane judges once the lead has been silent five seconds** (decision 0245's figure), so an arm whose quote
/// lane died is still protected: a book top 1 ms short of it is refused, one at five seconds fires.
#[test]
fn a_lower_lane_judges_once_the_top_lane_is_silent_five_seconds() {
    let (mut c, clock) = armed_stop(Venue::Deribit);
    at(&mut c, &clock, 0, quote(Venue::Deribit, 110.0, 110.4, 0));
    at(&mut c, &clock, 4_999, book_top(Venue::Deribit, 104.0, 104.1));
    assert_eq!(sent(&c), 0, "the quotes spoke 4 999 ms ago");
    at(&mut c, &clock, 5_000, book_top(Venue::Deribit, 104.0, 104.1));
    assert_eq!((sent(&c), armed_count(&c)), (1, 0), "five seconds of silence: the book judged");
}

/// **A key with no quotes is judged by its prints, and by its book only once the prints are silent.** Polymarket: a book
/// top alone fires the stop (the held-stop latency harness's path); after a print, a book top waits five seconds.
#[test]
fn a_key_with_no_quotes_is_judged_by_its_prints_and_by_its_book_once_the_prints_are_silent() {
    let (mut c, clock) = armed_stop(Venue::Polymarket);
    at(&mut c, &clock, 0, book_top(Venue::Polymarket, 104.0, 104.1));
    assert_eq!((sent(&c), armed_count(&c)), (1, 0), "a book alone judges");

    let (mut c, clock) = armed_stop(Venue::Polymarket);
    at(&mut c, &clock, 0, print(Venue::Polymarket, 110.0, 0));
    at(&mut c, &clock, 1_000, book_top(Venue::Polymarket, 104.0, 104.1));
    assert_eq!(sent(&c), 0, "the book judged the stop while the prints spoke");
    at(&mut c, &clock, 5_000, book_top(Venue::Polymarket, 104.0, 104.1));
    assert_eq!(
        (sent(&c), armed_count(&c)),
        (1, 0),
        "five seconds without a print: the book judged"
    );
}
