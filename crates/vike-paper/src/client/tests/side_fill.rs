//! Paper fills like the real venue, never at the mid (the owner, 2026-11-16): on a bar folded from
//! quotes the book judges every order on its SIDE's path (`vike_fills::fill_model::side_bar`), a buy
//! on the ask's and a sell on the bid's. The owner's four examples, each with its short-side mirror,
//! and beside each what the mid bar alone (every paper fill before the ruling) does.

use super::support::{bar, drain};
use super::*;
use vike_execution::ExecutionClient;
use vike_execution::testing::rejection;
use vike_marketdata::BarSides;
use vike_model::Venue;
use vike_model::events::RejectCause;
use vike_model::{ContractValue, OrderRequest, OrderType, TimeInForce};
use vike_order_sessions::test_support::{key, table};

/// The window's quotes `(bid, ask)`, in order, as the node's tick-to-bar synthesizer folds them: each
/// side's open, high, low and close, stamped as the bar.
fn sides(ts: i64, quotes: &[(f64, f64)]) -> BarSides {
    let path = |px: Vec<f64>| {
        let high = px.iter().copied().fold(f64::MIN, f64::max);
        let low = px.iter().copied().fold(f64::MAX, f64::min);
        bar(ts, px[0], high, low, *px.last().expect("one quote at least"))
    };
    BarSides {
        bid: path(quotes.iter().map(|q| q.0).collect()),
        ask: path(quotes.iter().map(|q| q.1).collect()),
    }
}

fn order(
    order_client_id: &str,
    symbol: &str,
    side: i32,
    qty: f64,
    kind: OrderType,
    price: Option<f64>,
) -> OrderRequest {
    let trigger = kind == OrderType::Stop;
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: if symbol == TOKEN { Venue::Polymarket } else { Venue::Ctrader },
        symbol: symbol.into(),
        side,
        qty,
        order_type: kind,
        price: price.filter(|_| !trigger),
        trigger_price: price.filter(|_| trigger),
        ..Default::default()
    }
}

const TOKEN: &str = "SCRIPT_OUTCOME_TOKEN";

fn book(symbol: &str) -> ExecutionClientPaper {
    let venue = if symbol == TOKEN { Venue::Polymarket } else { Venue::Ctrader };
    ExecutionClientPaper::new(venue, symbol, 0.0, 0.0, 0.0)
}

/// The prices this book filled at.
fn fill_prices(c: &ExecutionClientPaper) -> Vec<f64> {
    c.fills.lock().unwrap().iter().map(|f| f.price).collect()
}

/// Polymarket 0.48 / 0.52: a market buy of 100 costs 52.00 (the mid's 50.00), a sell gets 48.00.
#[test]
fn a_polymarket_market_buy_pays_the_ask_and_a_sell_gets_the_bid() {
    let mid = bar(60_000, 0.50, 0.50, 0.50, 0.50);
    for (side, price, cost) in [(1, 0.52, 52.0), (-1, 0.48, 48.0)] {
        let mut c = book(TOKEN);
        c.submit(&order("m", TOKEN, side, 100.0, OrderType::Market, None), &table()).unwrap();
        c.on_bar_sides(&mid, Some(&sides(60_000, &[(0.48, 0.52)])));
        let fills = c.fills.lock().unwrap().clone();
        assert_eq!(fills.len(), 1, "side {side}");
        assert_eq!((fills[0].price, fills[0].price * fills[0].size), (price, cost), "side {side}");

        let mut before = book(TOKEN);
        before.submit(&order("m", TOKEN, side, 100.0, OrderType::Market, None), &table()).unwrap();
        before.on_bar(&mid);
        assert_eq!(fill_prices(&before), [0.50], "the mid alone, side {side}: 50.00");
    }
}

/// cTrader EURUSD 1.08495 / 1.08505: a market buy of 100 000 fills at 1.08505 (the mid's 1.08500), a
/// sell at 1.08495.
#[test]
fn a_ctrader_market_buy_fills_at_the_ask_and_a_sell_at_the_bid() {
    let mid = bar(60_000, 1.08500, 1.08500, 1.08500, 1.08500);
    for (side, price) in [(1, 1.08505), (-1, 1.08495)] {
        let mut c = book("EURUSD");
        c.submit(&order("m", "EURUSD", side, 100_000.0, OrderType::Market, None), &table())
            .unwrap();
        c.on_bar_sides(&mid, Some(&sides(60_000, &[(1.08495, 1.08505)])));
        assert_eq!(fill_prices(&c), [price], "side {side}");
    }
}

/// A buy limit at 1.08490 does NOT fill while the ask is 1.08495, though the mid touched 1.08490; it
/// fills once the ask reaches it. Its mirror: a sell limit at 1.08510 waits for the BID.
#[test]
fn a_limit_fills_only_once_its_side_reaches_it() {
    let dip_mid = bar(60_000, 1.08500, 1.08500, 1.08490, 1.08490);
    let mut before = book("EURUSD");
    before
        .submit(&order("l", "EURUSD", 1, 100_000.0, OrderType::Limit, Some(1.08490)), &table())
        .unwrap();
    before.on_bar(&dip_mid);
    assert_eq!(fill_prices(&before), [1.08490], "the mid alone fills it");

    let mut c = book("EURUSD");
    c.submit(&order("l", "EURUSD", 1, 100_000.0, OrderType::Limit, Some(1.08490)), &table())
        .unwrap();
    c.on_bar_sides(&dip_mid, Some(&sides(60_000, &[(1.08495, 1.08505), (1.08485, 1.08495)])));
    assert!(fill_prices(&c).is_empty(), "the ask (1.08495) never reached 1.08490");
    let ask_there = sides(120_000, &[(1.08485, 1.08495), (1.08480, 1.08490)]);
    c.on_bar_sides(&bar(120_000, 1.08490, 1.08490, 1.08485, 1.08485), Some(&ask_there));
    assert_eq!(fill_prices(&c), [1.08490], "the ask did");

    let rally_mid = bar(60_000, 1.08500, 1.08510, 1.08500, 1.08510);
    let mut sell = book("EURUSD");
    sell.submit(&order("l", "EURUSD", -1, 100_000.0, OrderType::Limit, Some(1.08510)), &table())
        .unwrap();
    sell.on_bar_sides(&rally_mid, Some(&sides(60_000, &[(1.08495, 1.08505), (1.08505, 1.08515)])));
    assert!(fill_prices(&sell).is_empty(), "the bid (1.08505) never reached 1.08510");
}

/// A sell stop at 1.08480 fires when the BID reaches 1.08480 (the mid is then 1.08485, and the mid
/// alone fires nothing yet); its mirror, a buy stop at 1.08520, fires when the ASK reaches it.
#[test]
fn a_stop_triggers_on_its_side() {
    let cases = [
        (
            -1,
            1.08480,
            [(1.08495, 1.08505), (1.08480, 1.08490)],
            [1.08500, 1.08500, 1.08485, 1.08485],
        ),
        (
            1,
            1.08520,
            [(1.08495, 1.08505), (1.08510, 1.08520)],
            [1.08500, 1.08515, 1.08500, 1.08515],
        ),
    ];
    for (side, stop, quotes, [o, h, l, cl]) in cases {
        let mid = bar(60_000, o, h, l, cl);
        let mut before = book("EURUSD");
        before
            .submit(&order("s", "EURUSD", side, 100_000.0, OrderType::Stop, Some(stop)), &table())
            .unwrap();
        before.on_bar(&mid);
        assert!(fill_prices(&before).is_empty(), "side {side}: the mid alone is half a pip late");

        let mut c = book("EURUSD");
        c.submit(&order("s", "EURUSD", side, 100_000.0, OrderType::Stop, Some(stop)), &table())
            .unwrap();
        c.on_bar_sides(&mid, Some(&sides(60_000, &quotes)));
        assert_eq!(fill_prices(&c), [stop], "side {side}");
    }
}

/// A trailing sell submitted after a quoted bar trails from the BID's close, as its stop is judged
/// on the bid: from 1.08495 by 0.0010 it sits at 1.08395, where the mid's close would put it at
/// 1.08400 and fire it half a pip early.
#[test]
fn a_trailing_sell_trails_from_the_bid() {
    let mut c = book("EURUSD");
    let mid = bar(60_000, 1.08500, 1.08500, 1.08500, 1.08500);
    c.on_bar_sides(&mid, Some(&sides(60_000, &[(1.08495, 1.08505)])));
    c.submit(
        &OrderRequest {
            trail: Some(0.0010),
            ..order("t", "EURUSD", -1, 100_000.0, OrderType::Trailing, None)
        },
        &table(),
    )
    .unwrap();
    let near = [(1.08495, 1.08505), (1.08398, 1.08408)];
    c.on_bar_sides(&bar(120_000, 1.085, 1.085, 1.08403, 1.08403), Some(&sides(120_000, &near)));
    assert!(fill_prices(&c).is_empty(), "the bid 1.08398 is above its stop 1.08395");
    let through = [(1.08398, 1.08408), (1.08390, 1.08400)];
    c.on_bar_sides(
        &bar(180_000, 1.08403, 1.08403, 1.08395, 1.08395),
        Some(&sides(180_000, &through)),
    );
    assert_eq!(fill_prices(&c), [1.08495 - 0.0010]);
}

/// A post-only order is judged against its side: after a quoted bar of 0.48 / 0.52 a post-only buy
/// at 0.51 rests below the ask (the mid's 0.50 would refuse it), and one at the ask is refused.
#[test]
fn a_post_only_order_is_judged_against_its_side() {
    let post_only = |id: &str, price| OrderRequest {
        time_in_force: TimeInForce::PostOnly,
        ..order(id, TOKEN, 1, 10.0, OrderType::Limit, Some(price))
    };
    let mid = bar(60_000, 0.50, 0.50, 0.50, 0.50);
    let mut c = book(TOKEN);
    c.on_bar_sides(&mid, Some(&sides(60_000, &[(0.48, 0.52)])));
    c.submit(&post_only("rests", 0.51), &table()).unwrap();
    assert_eq!(rejection(&drain(&mut c)), None, "below the ask: it rests");
    c.submit(&post_only("lifts", 0.52), &table()).unwrap();
    let events = drain(&mut c);
    assert!(
        events.iter().any(|e| matches!(e, Event::OrderRejected(r)
            if r.cause == Some(RejectCause::PostOnlyWouldCross))),
        "at the ask: refused, {events:?}"
    );

    let mut before = book(TOKEN);
    before.on_bar(&mid);
    before.submit(&post_only("rests", 0.51), &table()).unwrap();
    assert!(rejection(&drain(&mut before)).is_some(), "the mid alone refused it");
}

/// A combo's legs each trade on their own side: buying a NEAR / FAR spread lifts NEAR's ask and hits
/// FAR's bid, the quotes that stood at the leg bars' close, never the legs' mid bars (which is what
/// the legs' marks were before).
#[test]
fn a_combo_buys_its_bought_leg_at_the_ask_and_sells_its_sold_leg_at_the_bid() {
    use vike_model::{OrderCombo, OrderComboLeg, build_combo};
    let spread = OrderCombo {
        venue: vike_model::Venue::Deribit,
        side: 1,
        qty: 1.0,
        legs: vec![
            OrderComboLeg { symbol: "NEAR".into(), ratio: 1, limit: None },
            OrderComboLeg { symbol: "FAR".into(), ratio: -1, limit: None },
        ],
        net_limit: Some(10.0),
        time_in_force: TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };
    let leg =
        |symbol: &str, mid: f64| Bar { symbol: Some(symbol.into()), ..bar(1, mid, mid, mid, mid) };
    let mut c = ExecutionClientPaper::new(Venue::Deribit, "COMBO", 0.0, 0.0, 0.0);
    c.submit(&build_combo(&spread, key("cb")).expect("a valid combo"), &table()).unwrap();
    c.on_bar_sides(&leg("NEAR", 99.5), Some(&sides(1, &[(99.0, 100.0)])));
    c.on_bar_sides(&leg("FAR", 94.5), Some(&sides(1, &[(94.0, 95.0)])));
    let fills: Vec<(i32, f64)> =
        c.fills.lock().unwrap().iter().map(|f| (f.side, f.price)).collect();
    assert_eq!(fills, [(1, 100.0), (-1, 94.0)], "NEAR at its ask, FAR at its bid");

    let mut before = ExecutionClientPaper::new(Venue::Deribit, "COMBO", 0.0, 0.0, 0.0);
    before.submit(&build_combo(&spread, key("cb")).expect("a valid combo"), &table()).unwrap();
    before.on_bar(&leg("NEAR", 99.5));
    before.on_bar(&leg("FAR", 94.5));
    let mids: Vec<f64> = before.fills.lock().unwrap().iter().map(|f| f.price).collect();
    assert_eq!(mids, [99.5, 94.5], "the mid bars alone: each leg at its mid");
}

/// **An IG paper market buy fills at the ASK, at the epic's contract size** (the owner's ruling of 2026-11-16).
/// Until the engine states the size (`ExecutionClient::on_contract_value`, read over ig's demo login) the book
/// refuses the epic in the owner's words; once stated it takes the order, fills it on the quote's ask and charges
/// its commission on `qty x price x contractSize`. A symbol its NAME values keeps the name's unit whatever is stated.
#[test]
fn an_ig_paper_market_buy_fills_at_the_ask_once_the_epics_size_is_stated() {
    const EPIC: &str = "CS.D.EURUSD.MINI.IP";
    let buy = OrderRequest {
        order_client_id: key("m"),
        venue: vike_model::Venue::Ig,
        symbol: EPIC.into(),
        side: 1,
        qty: 2.0,
        order_type: OrderType::Market,
        ..Default::default()
    };
    let mid = bar(60_000, 1.08500, 1.08500, 1.08500, 1.08500);
    let quoted = sides(60_000, &[(1.08495, 1.08505)]);

    let mut unstated = ExecutionClientPaper::new(Venue::Ig, EPIC, 0.0, 0.0, 0.0);
    unstated.submit(&buy, &table()).unwrap();
    let refused = rejection(&drain(&mut unstated)).expect("refused before the size is stated");
    assert!(refused.starts_with("no price: no demo login for ig"), "{refused}");

    let mut c = ExecutionClientPaper::new(Venue::Ig, EPIC, 0.0, 0.0, 0.0001);
    c.on_contract_value(Symbol::new(EPIC), ContractValue::linear(10_000.0));
    c.submit(&buy, &table()).unwrap();
    assert_eq!(rejection(&drain(&mut c)), None, "taken once the size is stated");
    c.on_bar_sides(&mid, Some(&quoted));
    let fills = c.fills.lock().unwrap().clone();
    assert_eq!(fills.len(), 1);
    assert_eq!((fills[0].side, fills[0].size, fills[0].price), (1, 2.0, 1.08505), "the ask");
    let commission = 0.0001 * 2.0 * 1.08505 * 10_000.0;
    assert!(
        (fills[0].commission - commission).abs() < 1e-9,
        "the commission scales by the size: {}",
        fills[0].commission
    );

    let mut fx = ExecutionClientPaper::new(Venue::Ctrader, "EURUSD", 0.0, 0.0, 0.0);
    fx.on_contract_value(Symbol::new("EURUSD"), ContractValue::linear(10_000.0));
    assert_eq!(
        fx.unit(Symbol::new("EURUSD")),
        Ok(ContractValue::default()),
        "the name's unit stands"
    );
}

/// **A refusal of the book's own symbol is never kept** (`OwnFacts`, the facts a submit reads once): the
/// book that refused the epic before its size was stated takes the next order once it is.
#[test]
fn the_book_that_refused_an_epic_takes_it_once_its_size_is_stated() {
    const EPIC: &str = "CS.D.EURUSD.MINI.IP";
    let buy = |order_client_id: &str| OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Ig,
        symbol: EPIC.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Market,
        ..Default::default()
    };
    let mut c = ExecutionClientPaper::new(Venue::Ig, EPIC, 0.0, 0.0, 0.0);
    c.submit(&buy("a"), &table()).unwrap();
    assert!(rejection(&drain(&mut c)).is_some(), "refused before the size is stated");
    c.on_contract_value(Symbol::new(EPIC), ContractValue::linear(10_000.0));
    c.submit(&buy("b"), &table()).unwrap();
    assert_eq!(rejection(&drain(&mut c)), None, "taken once stated, by the book that refused it");
}

/// **A book keeps the unit stated for its OWN symbol, as a field** (`stated_unit`, read by a fill with no lookup):
/// a statement naming another symbol is not kept, so it neither values this book's epic nor its commissions; the book's own
/// statement is, and a second one replaces it.
#[test]
fn only_the_books_own_stated_unit_is_kept() {
    const EPIC: &str = "CS.D.EURUSD.MINI.IP";
    let mut c = ExecutionClientPaper::new(Venue::Ig, EPIC, 0.0, 0.0, 0.0);
    c.on_contract_value(Symbol::new("CS.D.GBPUSD.MINI.IP"), ContractValue::linear(10_000.0));
    assert_eq!(c.stated_unit, None, "another epic's statement is not this book's");
    let epic = Symbol::new(EPIC);
    assert!(c.unit(epic).is_err(), "the book's own epic is still refused");
    c.on_contract_value(Symbol::new(EPIC), ContractValue::linear(10_000.0));
    assert_eq!(c.unit(epic), Ok(ContractValue::linear(10_000.0)));
    c.on_contract_value(Symbol::new(EPIC), ContractValue::linear(1_000.0));
    assert_eq!(c.unit(epic), Ok(ContractValue::linear(1_000.0)), "a second statement replaces it");
    assert!(c.unit(Symbol::new("CS.D.GBPUSD.MINI.IP")).is_err(), "no other epic is valued by it");
}

/// A book without its fill capture (`ExecutionClientPaper::without_fill_capture`, a history driver's) fills, and
/// says so, exactly as one with it: only the capture is empty.
#[test]
fn a_book_without_its_fill_capture_fills_the_same_and_keeps_none() {
    let mid = bar(60_000, 1.08500, 1.08500, 1.08490, 1.08500);
    let run = |mut c: ExecutionClientPaper| {
        c.submit(&order("m", "EURUSD", 1, 100_000.0, OrderType::Market, None), &table()).unwrap();
        c.submit(&order("l", "EURUSD", -1, 100_000.0, OrderType::Limit, Some(1.08500)), &table())
            .unwrap();
        c.on_bar(&mid);
        let events = format!("{:?}", drain(&mut c));
        let kept = c.fills.lock().unwrap().len();
        (events, kept)
    };
    let (with, kept) = run(book("EURUSD"));
    let (without, none) = run(book("EURUSD").without_fill_capture());
    assert_eq!(kept, 2, "both orders filled, and the book kept both: {with}");
    assert_eq!(none, 0, "a book without its capture keeps none");
    assert_eq!(without, with, "every event, every number");
}

/// A book's fill count (`ExecutionClientPaper::fills_made`, what a reader of its capture asks before it takes the
/// capture's lock) moves with every fill the capture keeps, an event book's and a typed book's numbered fill alike,
/// and stays where it was over a bar that fills nothing.
#[test]
fn a_books_fill_count_moves_with_every_fill_its_capture_keeps() {
    let (mid, quiet) = (
        bar(60_000, 1.08500, 1.08500, 1.08490, 1.08500),
        bar(120_000, 1.08500, 1.08500, 1.08490, 1.08500),
    );
    let mut slab = vike_execution::OrderSlab::default();
    let number = slab.insert(());
    let numbered = order("n", "EURUSD", 1, 1.0, OrderType::Market, None);
    for (typed, mut c) in [(false, book("EURUSD")), (true, book("EURUSD").answering_typed())] {
        assert_eq!(c.fills_made(), 0, "a new book made none");
        c.submit(&order("m", "EURUSD", 1, 100_000.0, OrderType::Market, None), &table()).unwrap();
        c.submit(&order("l", "EURUSD", -1, 100_000.0, OrderType::Limit, Some(1.08500)), &table())
            .unwrap();
        if typed {
            let symbol = Symbol::new("EURUSD");
            c.submit_numbered(&numbered, &table(), Some(number), symbol).unwrap();
        }
        c.on_bar(&mid);
        let kept = c.fills.lock().unwrap().len() as u64;
        assert_eq!(kept, 2 + u64::from(typed), "every order filled (typed {typed})");
        assert_eq!(c.fills_made(), kept, "one count a fill kept (typed {typed})");
        c.on_bar(&quiet);
        assert_eq!(c.fills_made(), kept, "a bar that fills nothing moves nothing (typed {typed})");
    }
}

/// A typed book (`ExecutionClientPaper::answering_typed`, decision 0310) answers a numbered submit's `Submitted` and
/// `Accepted` typed, by the order's number and the request's time, and every other answer, an un-numbered submit's
/// among them, in the events an event book queues.
#[test]
fn a_typed_book_answers_a_numbered_submit_typed_and_the_rest_in_events() {
    use vike_execution::{BookEvent, BookEventKind, Polled};
    let mut slab = vike_execution::OrderSlab::default();
    let number = slab.insert(());
    let numbered =
        OrderRequest { timestamp: 7, ..order("n", "EURUSD", 1, 1.0, OrderType::Market, None) };
    let plain = order("p", "EURUSD", 1, 1.0, OrderType::Market, None);
    let mut c = book("EURUSD").answering_typed();
    c.submit_numbered(&numbered, &table(), Some(number), vike_marketdata::Symbol::new("EURUSD"))
        .unwrap();
    let answer = |kind| Some(Polled::Book(BookEvent { order: number, at: 7, kind }));
    assert_eq!(c.poll_numbered(), answer(BookEventKind::Submitted));
    assert_eq!(c.poll_numbered(), answer(BookEventKind::Accepted));
    assert_eq!(c.poll_numbered(), None);
    let mut events = book("EURUSD");
    c.submit(&plain, &table()).unwrap();
    events.submit(&plain, &table()).unwrap();
    let typed: Vec<_> = std::iter::from_fn(|| c.poll_numbered()).collect();
    let plain: Vec<_> = std::iter::from_fn(|| events.poll_numbered()).collect();
    assert_eq!(typed, plain, "an order no core numbered: its events");
    assert!(typed.iter().all(|p| matches!(p, Polled::Event(..))), "{typed:?}");
}

/// The plain door (`ExecutionClient::submit_born_plain`: the submit's copy that holds no kind arm,
/// `ExecutionClientPaper::submit_as`) answers a plain order as the full door (`submit_born`) does: the step by
/// return, every polled answer in its order, the fills and the book's state (`pass_state`). On a typed book and an
/// event book, each new, after a bar, behind closed bars, at a standing quote of two sides and of one, and held for a
/// close; the orders a market and a limit each way, one with no size and one of another symbol, and three reduce-only
/// ones by the plain door for one (`submit_born_plain_reduce_only`, the copy that keeps the reduce-only arm): a market
/// sell past the position the book's fills leave, a market buy, and a limit buy, so the reduce-only law caps, ends and
/// fills alike by both doors.
#[test]
fn the_plain_door_answers_a_plain_order_as_the_full_door_does() {
    use vike_marketdata::Symbol;
    type Scene = fn(&mut ExecutionClientPaper);
    fn first_bar(c: &mut ExecutionClientPaper) {
        c.on_bar(&bar(60_000, 1.10, 1.12, 1.08, 1.10));
    }
    fn quoted(c: &mut ExecutionClientPaper, ask: f64) {
        c.on_tick_quote_key(Symbol::new("EURUSD"), 1.09, ask, 70_000);
    }
    let scenes: [(&str, Scene); 6] = [
        ("a new book", |_: &mut ExecutionClientPaper| {}),
        ("after a bar", first_bar),
        ("behind closed bars", |c: &mut ExecutionClientPaper| {
            first_bar(c);
            c.bars_closed(120_000);
        }),
        ("at a standing quote", |c: &mut ExecutionClientPaper| quoted(c, 1.11)),
        ("at a quote with no ask", |c: &mut ExecutionClientPaper| quoted(c, f64::NAN)),
        ("held for a close", |c: &mut ExecutionClientPaper| {
            quoted(c, 1.11);
            c.hold_for_close(true);
        }),
    ];
    let orders = [
        order("m+", "EURUSD", 1, 1.0, OrderType::Market, None),
        order("m-", "EURUSD", -1, 2.0, OrderType::Market, None),
        order("l+", "EURUSD", 1, 1.0, OrderType::Limit, Some(1.12)),
        order("l-", "EURUSD", -1, 1.0, OrderType::Limit, Some(1.20)),
        order("nan", "EURUSD", 1, f64::NAN, OrderType::Market, None),
        order("other", "GBPUSD", 1, 1.0, OrderType::Market, None),
        OrderRequest {
            reduce_only: true,
            ..order("r-", "EURUSD", -1, 3.0, OrderType::Market, None)
        },
        OrderRequest {
            reduce_only: true,
            ..order("r+", "EURUSD", 1, 1.0, OrderType::Market, None)
        },
        OrderRequest {
            reduce_only: true,
            ..order("rl+", "EURUSD", 1, 1.0, OrderType::Limit, Some(1.12))
        },
    ];
    // each is held plain by the one writer, which leaves an order built plain as it was built
    for request in &orders {
        let mut written = request.clone();
        let held = vike_model::OrderRequestPlain::write(&mut written, request.price)
            .expect("a market or a limit at a finite price");
        assert_eq!(
            format!("{:?}", *held),
            format!("{request:?}"),
            "the writer changes nothing of it"
        );
    }
    let mut slab = vike_execution::OrderSlab::default();
    let numbers: Vec<_> = orders.iter().map(|_| slab.insert(())).collect();
    // the answers as text: an order with no size is refused with its NaN, which equals nothing
    let run = |typed: bool, scene: Scene, plain: bool| {
        let mut c = if typed { book("EURUSD").answering_typed() } else { book("EURUSD") };
        scene(&mut c);
        let mut heard = Vec::new();
        for (request, &number) in orders.iter().zip(&numbers) {
            let mut written = request.clone();
            let held = vike_model::OrderRequestPlain::write(&mut written, request.price)
                .expect("a market or a limit at a finite price");
            let born = if plain && held.reduce_only {
                c.submit_born_plain_reduce_only(held.lent(), &table(), number, held.symbol)
            } else if plain {
                c.submit_born_plain(held.lent(), &table(), number, held.symbol)
            } else {
                c.submit_born(&held, &table(), number, held.symbol)
            };
            heard.push(format!("{born:?}"));
            heard.extend(std::iter::from_fn(|| c.poll_numbered()).map(|p| format!("{p:?}")));
        }
        for ts in [180_000, 240_000] {
            c.on_bar(&bar(ts, 1.10, 1.25, 1.05, 1.10));
            heard.extend(std::iter::from_fn(|| c.poll_numbered()).map(|p| format!("{p:?}")));
        }
        (heard, fill_prices(&c), c.pass_state())
    };
    for typed in [false, true] {
        for (name, scene) in scenes {
            let full = run(typed, scene, false);
            assert!(!full.1.is_empty(), "{name}: the scene fills something");
            assert!(full.0.iter().any(|h| h.contains("OrderRejected")), "{name}: and refuses one");
            assert_eq!(run(typed, scene, true), full, "{name}, typed {typed}");
        }
    }
}

/// **A limit the gate's grid snaps off the finite numbers takes the plain door as it takes the full one**: on a 0.01
/// tick a buy limit at `f64::MAX` goes out at an infinity and a sell at a NaN (`vike_model::sent_on_grid`), the engine
/// writes that price into the order, and the book's plain door (`ExecutionClientPaper::submit_as`, reached by
/// `vike_execution::Engine::submit_order_owned_plain`) rests it as the full door does, in a debug build too, where it
/// stopped at its own assert before (it asks `vike_model::OrderRequest::is_plain_sent` now). The answer, the outbox,
/// every polled event, the fills of two bars and the book's state are the same.
#[test]
fn a_limit_the_grid_snaps_off_the_numbers_takes_the_plain_door_as_the_full_one() {
    let run = |plain: bool, side: i32| {
        let limits =
            vike_model::RiskLimits { tick_size: Some(0.01), ..vike_model::RiskLimits::new() };
        let account = vike_execution::Account::new(
            10_000.0,
            Venue::Ctrader,
            None,
            vike_execution::BalanceMode::Delta,
        );
        let gate = vike_risk::RiskGate::new(limits);
        let mut e =
            vike_execution::Engine::new(account, gate, book("EURUSD"), Venue::Ctrader, "EURUSD");
        e.share_sessions(table());
        let mut outbox = vike_execution::EventBusOutbox::default();
        let number = Some(vike_execution::OrderSlab::default().insert(()));
        let far = Box::new(order("far", "EURUSD", side, 1.0, OrderType::Limit, Some(f64::MAX)));
        let names = Some((far.venue, far.symbol));
        let answer = if plain {
            let held = vike_model::OrderRequestPlain::write(far, Some(f64::MAX))
                .expect("a limit at a finite price");
            e.submit_order_owned_plain::<false>(held, number, names, None, true, 1, &mut outbox)
        } else {
            e.submit_order_owned(far, number, names, None, true, 1, &mut outbox)
        };
        assert!(answer.is_ok(), "side {side}, plain {plain}: the gate admits it: {answer:?}");
        let rested: Vec<Option<f64>> = e.client.pending.iter().map(|o| o.price).collect();
        assert!(
            rested.len() == 1 && rested[0].is_some_and(|p| !p.is_finite()),
            "side {side}, plain {plain}: it rests at no finite price: {rested:?}"
        );
        let mut heard = vec![format!("{answer:?}"), format!("{:?}", outbox.0)];
        for ts in [60_000, 120_000] {
            heard.extend(std::iter::from_fn(|| e.client.poll_numbered()).map(|p| format!("{p:?}")));
            e.client.on_bar(&bar(ts, 1.10, 1.12, 1.08, 1.10));
        }
        heard.extend(std::iter::from_fn(|| e.client.poll_numbered()).map(|p| format!("{p:?}")));
        (heard, format!("{:?}", fill_prices(&e.client)), e.client.pass_state())
    };
    for side in [1, -1] {
        assert_eq!(run(true, side), run(false, side), "side {side}");
    }
}
