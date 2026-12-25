//! ExecutionClientPaperMulti gate: per-symbol book routing behind one ExecutionClient —
//! submits by request.symbol, bars by bar.symbol, cancels broadcast, route misses
//! synthesize the terminal OrderRejected (dead-path rule).

use std::assert_matches;
use vike_execution::ExecutionClient;
use vike_marketdata::{Bar, Symbol};
use vike_model::OrderRequest;
use vike_model::Venue;
use vike_model::events::Event;
use vike_model::test_support::{key, table};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};

fn bar(symbol: Option<&str>, ts: i64, o: f64, h: f64, l: f64, c: f64) -> Bar {
    Bar {
        timestamp: ts,
        open: o,
        high: h,
        low: l,
        close: c,
        volume: 1.0,
        symbol: symbol.map(Into::into),
    }
}

fn market(order_client_id: &str, symbol: &str, side: i32, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Binance,
        symbol: symbol.into(),
        order_type: vike_model::OrderType::Market,
        side,
        qty,
        timestamp: 0,
        ..Default::default()
    }
}

fn drain(c: &mut ExecutionClientPaperMulti) -> Vec<Event> {
    let mut out = Vec::new();
    while let Some(event) = c.poll_events() {
        out.push(event);
    }
    out
}

#[test]
fn bars_route_by_symbol_and_fill_only_their_book() {
    let mut c = ExecutionClientPaperMulti::new();
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "BTCUSDT", 0.0, 0.0, 0.0));
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "ETHUSDT", 0.0, 0.0, 0.0));
    c.submit(&market("b1", "BTCUSDT", 1, 1.0), &table()).unwrap();
    c.submit(&market("e1", "ETHUSDT", 1, 3.0), &table()).unwrap();
    let _ = drain(&mut c); // Submitted+Accepted pairs

    // an ETH bar fills ONLY the ETH book (market fills at next bar open)
    c.on_bar(&bar(Some("ETHUSDT"), 60_000, 50.0, 51.0, 49.0, 50.5));
    let evs = drain(&mut c);
    let fills: Vec<_> = evs
        .iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some(f),
            _ => None,
        })
        .collect();
    assert_eq!(fills.len(), 1, "only the ETH book fills: {evs:?}");
    assert_eq!(fills[0].symbol, "ETHUSDT");
    assert_eq!(fills[0].last_price, 50.0); // next-open discipline

    // the BTC order is still resting; its own bar fills it
    c.on_bar(&bar(Some("BTCUSDT"), 60_000, 100.0, 101.0, 99.0, 100.5));
    let evs = drain(&mut c);
    assert!(
        evs.iter()
            .any(|e| matches!(e, Event::Fill(f) if f.symbol == "BTCUSDT" && f.last_price == 100.0))
    );
}

/// **Two books' fills never share a trade id.** Each book counts its own fills from one, and the
/// books sit on ONE engine's account, which refuses a fill under a trade id it already folded: the
/// second book's first fill vanished from the account while its order stayed `Accepted` (measured by
/// the two-leg paper rehearsal, one broker plan step 12). Each id names its order.
#[test]
fn two_books_fills_never_share_a_trade_id() {
    let mut c = ExecutionClientPaperMulti::new();
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "BTCUSDT", 0.0, 0.0, 0.0));
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "ETHUSDT", 0.0, 0.0, 0.0));
    c.submit(&market("b1", "BTCUSDT", 1, 1.0), &table()).unwrap();
    c.submit(&market("e1", "ETHUSDT", 1, 3.0), &table()).unwrap();
    c.on_bar(&bar(Some("BTCUSDT"), 60_000, 100.0, 101.0, 99.0, 100.5));
    c.on_bar(&bar(Some("ETHUSDT"), 60_000, 50.0, 51.0, 49.0, 50.5));
    let ids: Vec<String> = drain(&mut c)
        .into_iter()
        .filter_map(|e| match e {
            // a paper trade id is its order's key: said as text under the book's table, the test table
            Event::Fill(f) => Some(vike_model::test_support::in_table(|| f.trade_id.to_string())),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["paper-b1-1", "paper-e1-1"], "one id per book's fill");
}

/// **Books answer in registration order, in whatever order they came to hold an answer**: the core folds a client's
/// answers as it polls them, so which book answers next is the order of a run's events.
#[test]
fn books_answer_in_registration_order_whatever_order_they_were_fed_in() {
    let mut c = ExecutionClientPaperMulti::new();
    for symbol in ["BTCUSDT", "ETHUSDT", "SOLUSDT"] {
        c.add_book(ExecutionClientPaper::new(Venue::Binance, symbol, 0.0, 0.0, 0.0));
    }
    for (id, symbol) in [("s1", "SOLUSDT"), ("b1", "BTCUSDT"), ("e1", "ETHUSDT")] {
        c.submit(&market(id, symbol, 1, 1.0), &table()).unwrap();
    }
    let submitted: Vec<_> = drain(&mut c)
        .into_iter()
        .filter_map(|e| match e {
            Event::OrderSubmitted(s) => Some(s.order_client_id),
            _ => None,
        })
        .collect();
    assert_eq!(submitted, [key("b1"), key("e1"), key("s1")]);
}

/// **`has_events` says exactly what a poll would find**, for one book and for the wrapper over several: `false` before
/// anything happened, after a drain and after a bar with nothing resting; `true` while a submit's answers or a fill wait.
/// The core's pump skips a client that says `false` (`vike_core`'s `CoreThread::pump_client`), so a `false` with an
/// event queued would strand it.
#[test]
fn has_events_answers_what_a_poll_would_find() {
    let mut book = ExecutionClientPaper::new(Venue::Binance, "BTCUSDT", 0.0, 0.0, 0.0);
    assert!(!book.has_events(), "a fresh book holds nothing");
    book.on_bar(&bar(None, 0, 100.0, 101.0, 99.0, 100.5));
    assert!(!book.has_events(), "a bar over an empty book emits nothing");
    book.submit(&market("b1", "BTCUSDT", 1, 1.0), &table()).unwrap();
    assert!(book.has_events(), "the submit's answers wait");
    while book.has_events() {
        assert!(book.poll_events().is_some(), "a true answer polls an event");
    }
    assert!(book.poll_events().is_none(), "a false answer polls none");
    book.on_bar(&bar(None, 60_000, 100.0, 101.0, 99.0, 100.5));
    assert!(book.has_events(), "the fill waits");

    let mut c = ExecutionClientPaperMulti::new();
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "BTCUSDT", 0.0, 0.0, 0.0));
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "ETHUSDT", 0.0, 0.0, 0.0));
    assert!(!c.has_events(), "fresh books hold nothing");
    c.submit(&market("e1", "ETHUSDT", 1, 1.0), &table()).unwrap();
    assert!(c.has_events(), "the second book's answers wait");
    let _ = drain(&mut c);
    assert!(!c.has_events(), "drained");
    c.on_bar(&bar(Some("BTCUSDT"), 60_000, 100.0, 101.0, 99.0, 100.5));
    assert!(!c.has_events(), "a bar over the empty book emits nothing");
    c.on_bar(&bar(Some("ETHUSDT"), 60_000, 50.0, 51.0, 49.0, 50.5));
    assert!(c.has_events(), "the second book's fill waits");
    assert!(!drain(&mut c).is_empty());
    c.submit(&market("x1", "XRPUSDT", 1, 1.0), &table()).unwrap();
    assert!(c.has_events(), "a route miss's own rejection waits");
}

#[test]
fn symbolless_bar_reaches_every_book() {
    let mut c = ExecutionClientPaperMulti::new();
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "BTCUSDT", 0.0, 0.0, 0.0));
    c.submit(&market("b1", "BTCUSDT", 1, 1.0), &table()).unwrap();
    let _ = drain(&mut c);
    c.on_bar(&bar(None, 60_000, 100.0, 101.0, 99.0, 100.5)); // single-book compat case
    assert!(drain(&mut c).iter().any(|e| matches!(e, Event::Fill(f) if f.symbol == "BTCUSDT")));
}

#[test]
fn route_miss_synthesizes_terminal_rejected() {
    let mut c = ExecutionClientPaperMulti::new();
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "BTCUSDT", 0.0, 0.0, 0.0));
    c.submit(&market("x1", "SOLUSDT", 1, 1.0), &table()).unwrap(); // no SOL book
    let evs = drain(&mut c);
    assert_matches!(&evs[0], Event::OrderSubmitted(s) if s.order_client_id == key("x1"), "{evs:?}");
    assert_matches!(
        &evs[1], Event::OrderRejected(r) if r.order_client_id == key("x1")
        && vike_execution::testing::said(r.error.map(vike_errors::NestedError::written).as_ref(), "").contains("no paper book"),
        "no order silently vanishes: {evs:?}"
    );
}

#[test]
fn cancel_broadcast_is_silent_on_nonholders() {
    let mut c = ExecutionClientPaperMulti::new();
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "BTCUSDT", 0.0, 0.0, 0.0));
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "ETHUSDT", 0.0, 0.0, 0.0));
    let mut limit = market("b1", "BTCUSDT", 1, 1.0);
    limit.order_type = vike_model::OrderType::Limit;
    limit.price = Some(90.0);
    c.submit(&limit, &table()).unwrap();
    let _ = drain(&mut c);
    c.cancel(key("b1"), &table(), vike_model::OrderCancelIntent::Unspecified).unwrap();
    let evs = drain(&mut c);
    // exactly ONE OrderCanceled — the ETH book stayed silent
    assert_eq!(evs.iter().filter(|e| matches!(e, Event::OrderCanceled(_))).count(), 1, "{evs:?}");
}

/// **An account-wide paper account makes a token's book as the token comes** (`with_book_maker`, decision 0285's
/// amendment of 2026-11-16): a market buy of a token no book holds rests on a new book of that token, its quote fills
/// it at the ask, and the empty symbol (a combo's) still gets no book: it is terminally rejected, as ever.
#[test]
fn a_book_maker_opens_a_tokens_book_and_its_quote_fills_at_the_ask() {
    let mut c = ExecutionClientPaperMulti::new().with_book_maker(|token: Symbol| {
        ExecutionClientPaper::new(Venue::Polymarket, token.as_str(), 0.0, 0.0, 0.0)
    });
    let mut buy = market("t1", "TOKEN_A", 1, 100.0);
    buy.venue = vike_model::Venue::Polymarket;
    c.submit(&buy, &table()).unwrap();
    let _ = drain(&mut c);
    c.on_tick_quote_key(Symbol::new("TOKEN_A"), 0.48, 0.52, 1_000);
    let fills: Vec<(String, f64)> = drain(&mut c)
        .into_iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some((f.symbol.to_string(), f.last_price)),
            _ => None,
        })
        .collect();
    assert_eq!(fills, [("TOKEN_A".to_string(), 0.52)], "the ask, never the mid");

    c.submit(&market("x1", "", 1, 1.0), &table()).unwrap();
    assert!(
        drain(&mut c)
            .iter()
            .any(|e| matches!(e, Event::OrderRejected(r) if r.order_client_id == key("x1"))),
        "no book for the empty symbol"
    );
}

/// The fills `c` holds, as `(symbol, price)`.
fn fills(c: &mut ExecutionClientPaperMulti) -> Vec<(String, f64)> {
    drain(c)
        .into_iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some((f.symbol.to_string(), f.last_price)),
            _ => None,
        })
        .collect()
}

/// **A bar handed a book POSITION reaches its own symbol's book, whatever the position** (`book_index` and
/// `on_bar_sides_at`, which the core's moment plan asks once and hands per bar, decision 0308): a book answers its
/// registration place, and keeps it when re-added; at its own position a bar fills its book, and at another book's,
/// past the end or at none (`usize::MAX`) it is routed by its symbol, so the other book never fills; a book the maker
/// opens after a position was planned as none is found by the bar's symbol.
#[test]
fn a_bar_handed_a_book_position_reaches_its_own_symbols_book_whatever_the_position() {
    let mut c = ExecutionClientPaperMulti::new().with_book_maker(|symbol: Symbol| {
        ExecutionClientPaper::new(Venue::Binance, symbol.as_str(), 0.0, 0.0, 0.0)
    });
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "BTCUSDT", 0.0, 0.0, 0.0));
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "ETHUSDT", 0.0, 0.0, 0.0));
    c.add_book(ExecutionClientPaper::new(Venue::Binance, "ETHUSDT", 0.0, 0.0, 0.0));
    let (btc, eth, sol) = (Symbol::new("BTCUSDT"), Symbol::new("ETHUSDT"), Symbol::new("SOLUSDT"));
    assert_eq!((c.book_index(btc), c.book_index(eth), c.book_index(sol)), (Some(0), Some(1), None));
    c.submit(&market("b1", "BTCUSDT", 1, 1.0), &table()).unwrap();
    let mut ts = 0;
    for (at, open) in [(1, 50.0), (0, 51.0), (9, 52.0), (usize::MAX, 53.0)] {
        ts += 60_000;
        c.submit(&market(&format!("e{ts}"), "ETHUSDT", 1, 1.0), &table()).unwrap();
        let _ = drain(&mut c);
        c.on_bar_sides_at(at, &bar(Some("ETHUSDT"), ts, open, open, open, open), None);
        assert_eq!(
            fills(&mut c),
            [("ETHUSDT".to_string(), open)],
            "position {at}: ETHUSDT's book alone"
        );
    }
    c.submit(&market("s1", "SOLUSDT", 1, 1.0), &table()).unwrap();
    let _ = drain(&mut c);
    assert_eq!(c.book_index(sol), Some(2), "the maker's book takes the next place");
    ts += 60_000;
    c.on_bar_sides_at(usize::MAX, &bar(Some("SOLUSDT"), ts, 7.0, 7.0, 7.0, 7.0), None);
    assert_eq!(fills(&mut c), [("SOLUSDT".to_string(), 7.0)], "found by its symbol");
    c.on_bar_sides_at(0, &bar(Some("BTCUSDT"), ts, 100.0, 100.0, 100.0, 100.0), None);
    assert_eq!(
        fills(&mut c),
        [("BTCUSDT".to_string(), 100.0)],
        "BTCUSDT's order rested through it all"
    );
}
