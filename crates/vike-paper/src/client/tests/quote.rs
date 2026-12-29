//! A paper book is ONE dollar ledger with no rate source (decision 0183 item 7/13): an order on a
//! symbol whose NAME says it is quoted in another fiat currency is refused in words, never booked at
//! par (USDJPY at 150 books 150x too much, EURGBP 1.35x too little). The one symbol a book takes past that law is
//! its OWN, as an own-mark pair of the account currency its mount told it (decision 0243 item 5).

use super::support::drain;
use super::*;
use vike_execution::ExecutionClient;
use vike_execution::testing::rejection;
use vike_model::OrderRequest;
use vike_model::Venue;
use vike_order_sessions::test_support::{key, table};

fn market(symbol: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key("o1"),
        venue: vike_model::Venue::Oanda,
        symbol: symbol.into(),
        side: 1,
        qty: 100_000.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    }
}

/// The events one market order on `symbol` produces on a book mounted on that symbol.
fn events_for(symbol: &str) -> Vec<Event> {
    events_on(Venue::Oanda, symbol)
}

/// [`events_for`] on a book of `venue`.
fn events_on(venue: Venue, symbol: &str) -> Vec<Event> {
    let mut c = ExecutionClientPaper::new(venue, symbol, 0.0, 0.0, 0.0);
    c.submit(&OrderRequest { venue, ..market(symbol) }, &table()).unwrap();
    drain(&mut c)
}

#[test]
fn a_foreign_quoted_symbol_is_refused_in_words_not_booked_at_par() {
    for (symbol, currency) in [
        ("USDJPY", "JPY"),
        ("EURGBP", "GBP"),
        ("EUR_GBP", "GBP"),
        ("eurgbp", "GBP"),
        ("DE30_EUR", "EUR"),
        ("CS.D.GBPJPY.CFD.IP", "JPY"),
    ] {
        let events = events_for(symbol);
        let why = rejection(&events).unwrap_or_else(|| panic!("{symbol} was accepted: {events:?}"));
        assert!(why.contains(currency), "{symbol}: the words name the currency {currency}: {why}");
        assert!(why.contains("USD"), "{symbol}: and the ledger it would be booked in: {why}");
        assert!(
            !events.iter().any(|e| matches!(e, Event::OrderAccepted(_))),
            "{symbol}: a refused order is never accepted: {events:?}"
        );
    }
}

/// **The plain door refuses it in the same words** (`ExecutionClient::submit_born_plain`,
/// `ExecutionClientPaper::submit_as`'s copy with no kind arm: what this one-dollar book cannot price is the BOOK's
/// rule, `unpriced_refused`, so it stands in both copies). A market order on a yen pair, held plain: refused naming
/// the yen and the dollar ledger, never accepted, and the full door (`submit_born`) answers the same.
///
/// ⚠ Mutation proof: put `submit_as`'s `unpriced_refused` test behind `!PLAIN` and the plain door accepts the order.
#[test]
fn the_plain_door_refuses_a_foreign_quoted_symbol_in_the_full_doors_words() {
    let number = vike_execution::OrderSlab::default().insert(());
    let heard = |plain: bool| {
        let mut c = ExecutionClientPaper::new(Venue::Oanda, "USDJPY", 0.0, 0.0, 0.0);
        let mut request = market("USDJPY");
        let held =
            vike_model::OrderRequestPlain::write(&mut request, None).expect("a market order");
        let born = if plain {
            c.submit_born_plain(held.lent(), &table(), number, held.symbol)
        } else {
            c.submit_born(&held, &table(), number, held.symbol)
        };
        (born, drain(&mut c))
    };
    let (born, events) = heard(true);
    let why = rejection(&events).unwrap_or_else(|| panic!("the plain door took it: {events:?}"));
    assert!(why.contains("JPY") && why.contains("USD"), "{why}");
    assert!(!events.iter().any(|e| matches!(e, Event::OrderAccepted(_))), "{events:?}");
    assert_eq!(
        format!("{:?}", (born, events)),
        format!("{:?}", heard(false)),
        "both doors, one answer"
    );
}

/// **IBKR-1: an ibkr instrument quoted in yen or euros is never booked in dollars** (decision 0290): its quote is its
/// KEPT row's (`vike_catalog::kept_fiat_quote` over the operator's row), so the euro stock `SAP`, whose user name says
/// nothing of its money, is refused like the pair `USDJPY`; the dollar stock `AAPL` is booked as before.
#[test]
fn an_ibkr_instrument_is_quoted_in_the_money_its_kept_row_states() {
    super::support::hold_ibkr_rows();
    for (symbol, currency) in [("USDJPY", "JPY"), ("SAP", "EUR")] {
        let reason =
            foreign_quote_refusal(Venue::Ibkr, Symbol::new(symbol)).expect("refused").to_string();
        assert!(reason.contains(&format!("quoted in {currency}")), "{symbol}: {reason}");
    }
    assert_eq!(foreign_quote_refusal(Venue::Ibkr, Symbol::new("AAPL")), None);
}

/// Every symbol the old book took and that the new one must keep taking, byte for byte: dollar-quoted
/// pairs and CFDs, crypto, equities, and a name that says nothing about its quote.
#[test]
fn a_dollar_quoted_or_unnamed_quote_symbol_is_accepted_as_before() {
    for (venue, symbol) in [
        (Venue::Oanda, "EURUSD"),
        (Venue::Oanda, "EUR_USD"),
        (Venue::Oanda, "SPX500_USD"),
        (Venue::Oanda, "XAU_USD"),
        (Venue::Binance, "BTCUSDT"),
        (Venue::Binance, "BTCUSDC"),
        (Venue::Okx, "BTC-USD"),
        (Venue::Alpaca, "AAPL"),
        (Venue::Hyperliquid, "BTC"),
    ] {
        let events = events_on(venue, symbol);
        assert_eq!(rejection(&events), None, "{symbol}: {events:?}");
        assert!(
            events.iter().any(|e| matches!(e, Event::OrderAccepted(_))),
            "{symbol}: {events:?}"
        );
    }
}

/// **IG-1: on a broker's book a symbol whose currency is not known is refused, never booked at par**: an IG index
/// epic and an FX broker's name that names no currency (no kept row states one on a test's box). ibkr's name is one
/// the operator's held rows lack: this binary holds those rows, so `AAPL` there is a dollar stock.
#[test]
fn a_brokers_symbol_of_no_known_currency_is_refused() {
    super::support::hold_ibkr_rows();
    for (venue, symbol) in
        [(Venue::Ig, "IX.D.DAX.IFD.IP"), (Venue::Oanda, "AAPL"), (Venue::Ibkr, "MSFT")]
    {
        let events = events_on(venue, symbol);
        let why = rejection(&events).unwrap_or_else(|| panic!("{venue} {symbol}: {events:?}"));
        assert!(why.starts_with("paper-quote-currency") && why.contains("not known"), "{why}");
        assert!(!events.iter().any(|e| matches!(e, Event::OrderAccepted(_))), "{events:?}");
    }
}

/// **An IG paper `EURUSD` market order fills at the ask, quoted in the currency its KEPT row states** (the CI box's
/// 2026-11-17 regression: IG's list rows stated no quote, so a broker's row of no currency refused the pair the deploy
/// before had filled). The rows are IG's list rows as `crates/bridges/ig/src/catalog.rs`'s `row_of` writes them now
/// (`CS.D.EURUSD.CFD.IP` states base `EUR`, quote `USD`) and as it wrote them before (`GBPUSD` stating none): a row of
/// no quote on a broker is refused in words, never booked at par, whatever its name says.
#[test]
fn an_ig_paper_eurusd_market_order_fills_at_the_ask_quoted_as_its_kept_row_states() {
    use vike_model::{Contract, ContractFx, Instrument, InstrumentNaming};
    let row = |epic: &str, user: &str, base: &str, quote: &str| {
        let fx = Contract::Fx(ContractFx::default());
        let mut row = Instrument::new(vike_model::Venue::Ig, epic, base, quote, fx);
        row.naming = Some(InstrumentNaming::User(user.into()));
        row
    };
    // Every test of this binary that holds ig's list holds THESE rows (one list per process).
    vike_catalog::hold_kept_list(
        "ig",
        vec![
            row("CS.D.EURUSD.CFD.IP", "EURUSD", "EUR", "USD"),
            row("CS.D.GBPUSD.CFD.IP", "GBPUSD", "", ""),
        ],
    );
    assert_eq!(
        foreign_quote_refusal(Venue::Ig, Symbol::new("EURUSD")),
        None,
        "the row's USD is the ledger's"
    );
    let mut c = ExecutionClientPaper::new(Venue::Ig, "EURUSD", 0.0, 0.0, 0.0);
    c.on_contract_value(Symbol::new("EURUSD"), vike_model::ContractValue::linear(100_000.0));
    c.on_tick_quote_key(Symbol::new("EURUSD"), 1.08495, 1.08505, 60_000);
    c.submit(
        &OrderRequest { venue: vike_model::Venue::Ig, qty: 1.0, ..market("EURUSD") },
        &table(),
    )
    .unwrap();
    assert_eq!(rejection(&drain(&mut c)), None, "taken");
    let fills: Vec<(i32, f64)> =
        c.fills.lock().unwrap().iter().map(|f| (f.side, f.price)).collect();
    assert_eq!(fills, [(1, 1.08505)], "a market buy fills at the ask at once");

    let why = foreign_quote_refusal(Venue::Ig, Symbol::new("GBPUSD"))
        .expect("a broker's row of no quote")
        .to_string();
    assert!(why.starts_with("paper-quote-currency") && why.contains("not known"), "{why}");
    let refused = events_on(Venue::Ig, "GBPUSD");
    assert!(rejection(&refused).is_some_and(|r| r == why), "{refused:?}");
}

/// The order's own symbol decides when it names one (a multi-symbol router hands each book its own),
/// and an order with no symbol is the book's.
#[test]
fn the_orders_symbol_decides_and_an_empty_one_is_the_books() {
    let mut c = ExecutionClientPaper::new(Venue::Oanda, "EURUSD", 0.0, 0.0, 0.0);
    c.submit(&market("USDJPY"), &table()).unwrap();
    assert!(rejection(&drain(&mut c)).is_some(), "the order names a yen-quoted symbol");

    let mut c = ExecutionClientPaper::new(Venue::Oanda, "USDJPY", 0.0, 0.0, 0.0);
    c.submit(&OrderRequest { symbol: Default::default(), ..market("USDJPY") }, &table()).unwrap();
    assert!(rejection(&drain(&mut c)).is_some(), "an unnamed symbol is the book's own");
}

/// One fill as the tests below read it: its price, its commission and the currency it states its commission in.
type QuotedFill = (f64, f64, Option<vike_model::Asset>);

/// The fills one market buy of `own` produces on `c`, a book of oanda's with a two-sided quote of `own`, with every
/// event of it.
fn quoted_fill(mut c: ExecutionClientPaper, own: &str) -> (Vec<QuotedFill>, Vec<Event>) {
    c.on_tick_quote_key(Symbol::new(own), 149.99, 150.01, 60_000);
    c.submit(&market(own), &table()).unwrap();
    let events = drain(&mut c);
    let fills = events
        .iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some((f.last_price, f.commission, f.commission_asset)),
            _ => None,
        })
        .collect();
    (fills, events)
}

/// **A book told its account's currency takes its OWN own-mark pair and states each fill's commission in the quote**
/// (decision 0243 item 5; `ExecutionClientPaper::with_account_currency`). Without it a USD account's paper `USDJPY`
/// stays refused, or a yen commission is booked as dollars by the engine, which reads an unstated one as ledger money.
#[test]
fn a_book_told_its_account_currency_takes_its_own_mark_pair_and_states_the_quote() {
    use vike_model::Asset;
    let (jpy, chf) = (Asset::from_word("JPY").unwrap(), Asset::from_word("CHF").unwrap());
    for (own, quote) in [("USDJPY", jpy), ("USD_JPY", jpy), ("USDCHF", chf)] {
        let book = ExecutionClientPaper::new(Venue::Oanda, own, 0.0, 0.0, 0.001)
            .with_account_currency(Asset::USD);
        let (fills, events) = quoted_fill(book, own);
        assert_eq!(rejection(&events), None, "{own}: {events:?}");
        // the price and the commission are the pair's own numbers, in its quote: nothing is converted here
        let [(price, commission, stated)] = fills[..] else { panic!("{own}: one fill: {fills:?}") };
        assert_eq!((price, stated), (150.01, Some(quote)), "{own}");
        assert!((commission - 0.001 * 100_000.0 * 150.01).abs() < 1e-6, "{own}: {commission} yen");
    }
    // ...and typed, as the node's cores hear it (decision 0310)
    use vike_execution::{BookEventKind, Polled};
    let mut slab = vike_execution::OrderSlab::default();
    let number = slab.insert(());
    let mut c = ExecutionClientPaper::new(Venue::Oanda, "USDJPY", 0.0, 0.0, 0.001)
        .with_account_currency(Asset::USD)
        .answering_typed();
    c.on_tick_quote_key(Symbol::new("USDJPY"), 149.99, 150.01, 60_000);
    c.submit_numbered(&market("USDJPY"), &table(), Some(number), Symbol::new("USDJPY")).unwrap();
    let stated: Vec<Option<Asset>> = std::iter::from_fn(|| c.poll_numbered())
        .filter_map(|answer| match answer {
            Polled::Book(event) => match event.kind {
                BookEventKind::Fill(fill) => Some(fill.commission_asset),
                _ => None,
            },
            Polled::Event(..) => None,
        })
        .collect();
    assert_eq!(stated, [Some(jpy)], "the typed fill states the quote too");
}

/// **A book told its commission is the account's money states the ACCOUNT's currency where it stated the quote, and
/// changes nothing else** (`ExecutionClientPaper::with_commission_in_account_currency`): an own-mark book charged
/// one dollar an order, and a converted one (`ExecutionClientPaper::with_converted_quote`), states `USD` and `1.0`
/// on its FIRST fill, so the engine books it as stated; a plain dollar
/// book told the same states no currency, as ever, and a foreign-quoted symbol stays refused.
#[test]
fn a_book_told_its_commission_is_the_accounts_money_states_the_account_currency() {
    use vike_model::{Asset, CommissionSchedule};
    let per_order =
        CommissionSchedule::PerShareWithFloor { per_share: 0.0, min: 1.0, max_percent: 0.0 };
    let book = |own: &str| {
        ExecutionClientPaper::with_commission_schedule(Venue::Oanda, own, 0.0, per_order)
            .with_commission_in_account_currency(Asset::USD)
    };
    let (fills, events) = quoted_fill(book("USDJPY").with_account_currency(Asset::USD), "USDJPY");
    assert_eq!(rejection(&events), None, "{events:?}");
    assert_eq!(fills, [(150.01, 1.0, Some(Asset::USD))], "one dollar, stated in dollars");

    // a book told its own symbol is converted (a run on the core): the same, on a cross too
    let jpy = Asset::from_word("JPY").unwrap();
    let (fills, events) = quoted_fill(book("EURJPY").with_converted_quote(jpy), "EURJPY");
    assert_eq!(rejection(&events), None, "{events:?}");
    assert_eq!(fills, [(150.01, 1.0, Some(Asset::USD))], "a converted book states dollars too");

    // told this alone: the dollar book it was, and no symbol it refused is accepted
    let (fills, events) = quoted_fill(book("EURUSD"), "EURUSD");
    assert_eq!(rejection(&events), None, "{events:?}");
    assert_eq!(fills, [(150.01, 1.0, None)], "no currency stated, as ever");
    let mut c = book("USDJPY");
    c.submit(&market("USDJPY"), &table()).unwrap();
    let refused = drain(&mut c);
    let why = rejection(&refused).unwrap_or_else(|| panic!("USDJPY was accepted: {refused:?}"));
    assert!(why.starts_with("paper-quote-currency"), "{why}");
}

/// **What a book told its account's currency still refuses, and what it leaves as it was**: a cross, a pair the
/// account's currency is not first in, a name that is no pair of the two codes, a currency nothing states, and any
/// symbol that is not the book's own; a dollar-quoted pair fills with no stated currency, as every paper fill did.
#[test]
fn a_book_told_its_account_currency_still_refuses_everything_but_its_own_mark_pair() {
    use vike_model::Asset;
    let told = |venue, own: &str, currency| {
        ExecutionClientPaper::new(venue, own, 0.0, 0.0, 0.001).with_account_currency(currency)
    };
    let eur = Asset::from_word("EUR").unwrap();
    for (venue, own, currency) in [
        (Venue::Oanda, "EURJPY", Asset::USD),
        (Venue::Oanda, "EURGBP", Asset::USD),
        (Venue::Oanda, "CS.D.GBPJPY.CFD.IP", Asset::USD),
        (Venue::Oanda, "DE30_EUR", Asset::USD),
        (Venue::Ig, "IX.D.DAX.IFD.IP", Asset::USD),
        // the account's currency is not the pair's first code
        (Venue::Oanda, "USDJPY", eur),
        (Venue::Oanda, "EURGBP", Asset::from_word("GBP").unwrap()),
    ] {
        let mut c = told(venue, own, currency);
        c.submit(&OrderRequest { venue, ..market(own) }, &table()).unwrap();
        let events = drain(&mut c);
        let why = rejection(&events).unwrap_or_else(|| panic!("{own} was accepted: {events:?}"));
        assert!(why.starts_with("paper-quote-currency"), "{own}: {why}");
    }
    // not the book's own symbol: the own-mark pair of ANOTHER book
    let mut c = told(Venue::Oanda, "EURUSD", Asset::USD);
    c.submit(&market("USDJPY"), &table()).unwrap();
    assert!(rejection(&drain(&mut c)).is_some(), "a symbol that is not the book's own");
    // a dollar-quoted pair is the paper fill it always was
    let (fills, events) = quoted_fill(told(Venue::Oanda, "EURUSD", Asset::USD), "EURUSD");
    assert_eq!(rejection(&events), None, "{events:?}");
    let [(price, commission, stated)] = fills[..] else { panic!("one fill: {fills:?}") };
    assert_eq!((price, stated), (150.01, None), "no currency stated, as ever");
    assert!((commission - 0.001 * 100_000.0 * 150.01).abs() < 1e-6, "{commission}");
}

/// **A book told its own symbol is converted takes it, a cross too, and states each fill's commission in the quote**
/// (decision 0243 phase 3; `ExecutionClientPaper::with_converted_quote`, a run on the core): the engine books the fill
/// through its history core's rate. Any symbol that is not the book's own stays refused.
#[test]
fn a_book_told_its_own_symbol_is_converted_takes_it_and_states_the_quote() {
    use vike_model::Asset;
    let jpy = Asset::from_word("JPY").unwrap();
    for own in ["EURJPY", "USDJPY"] {
        let book =
            ExecutionClientPaper::new(Venue::Oanda, own, 0.0, 0.0, 0.001).with_converted_quote(jpy);
        let (fills, events) = quoted_fill(book, own);
        assert_eq!(rejection(&events), None, "{own}: {events:?}");
        let [(price, commission, stated)] = fills[..] else { panic!("{own}: one fill: {fills:?}") };
        assert_eq!(
            (price, stated),
            (150.01, Some(jpy)),
            "{own}: in its quote, nothing converted here"
        );
        assert!((commission - 0.001 * 100_000.0 * 150.01).abs() < 1e-6, "{own}: {commission} yen");
    }
    let mut c = ExecutionClientPaper::new(Venue::Oanda, "EURUSD", 0.0, 0.0, 0.001)
        .with_converted_quote(jpy);
    c.submit(&market("EURJPY"), &table()).unwrap();
    assert!(rejection(&drain(&mut c)).is_some(), "a symbol that is not the book's own");
}

/// **A row whose MONEY AMOUNT is the account's is written in the quote at each rate the engine states** (the owner's
/// word of 2026-12-27, «usd»; `ExecutionClientPaper::with_commission_in_account_currency`, the same door). A rate
/// beside an amount (ibkr's FX row: 0.2 bps with a minimum of 2.00 dollars) is no bare amount, so the book keeps
/// stating the QUOTE and prices its fill by the fill law, unchanged; the minimum it prices by is the stated two
/// dollars in yen at the last rate of its OWN symbol it heard (`ExecutionClient::on_quote_rate`), 300 at `1/150`,
/// which the engine books back through that rate as two dollars. Always from the row as stated, never from the
/// last writing; a rate that is none keeps the last; before any rate (the engine denies an opening until its first)
/// it is the row as stated.
#[test]
fn a_book_told_its_rows_amount_is_the_accounts_money_writes_it_in_the_quote_at_each_rate() {
    use vike_model::{Asset, CommissionSchedule};
    let jpy = Asset::from_word("JPY").unwrap();
    let row = CommissionSchedule::BpsWithFloor { bps: 0.2, min: 2.0 };
    // 1,000 at 150.01 is 150,010 yen, and 0.2 bps of it 3 yen: under the 300 yen two dollars are (the minimum
    // is the charge), over the 2 yen the row reads as stated (its rate term is)
    let charged = |rates: &[(&str, f64)]| {
        let mut c =
            ExecutionClientPaper::with_commission_schedule(Venue::Oanda, "USDJPY", 0.0, row)
                .with_converted_quote(jpy)
                .with_commission_in_account_currency(Asset::USD);
        for (symbol, rate) in rates {
            c.on_quote_rate(Symbol::new(symbol), *rate);
        }
        c.on_tick_quote_key(Symbol::new("USDJPY"), 149.99, 150.01, 60_000);
        c.submit(&OrderRequest { qty: 1_000.0, ..market("USDJPY") }, &table()).unwrap();
        let events = drain(&mut c);
        assert_eq!(rejection(&events), None, "{events:?}");
        let fill = events.iter().find_map(|e| match e {
            Event::Fill(f) => Some((f.commission, f.commission_asset)),
            _ => None,
        });
        fill.unwrap_or_else(|| panic!("a fill: {events:?}"))
    };
    let (at_150, at_160): (f64, f64) = (1.0 / 150.0, 1.0 / 160.0);
    assert!((2.0 / at_150 - 300.0).abs() < 1e-9, "two dollars are 300 yen at 150");
    assert_eq!(charged(&[("USDJPY", at_150)]), (2.0 / at_150, Some(jpy)), "in yen, stated in yen");
    assert_eq!(
        charged(&[("USDJPY", at_150), ("USDJPY", at_160)]),
        (2.0 / at_160, Some(jpy)),
        "each rate writes the row as STATED, never the last writing"
    );
    assert_eq!(
        charged(&[("USDJPY", at_150), ("USDJPY", f64::NAN), ("USDJPY", 0.0)]),
        (2.0 / at_150, Some(jpy)),
        "a rate that is none keeps the last"
    );
    let as_stated = charged(&[]);
    assert!((as_stated.0 - 3.0002).abs() < 1e-9, "no rate heard, the row as stated: {as_stated:?}");
    assert_eq!(as_stated.1, Some(jpy), "stated in yen");
    assert_eq!(charged(&[("EURJPY", at_150)]), as_stated, "another symbol's rate is not its own");

    // a multi-symbol book hands the rate to its symbol's book and to no other
    // (`ExecutionClientPaperMulti::on_quote_rate`: a wrapper that dropped it would leave the minimum in yen)
    let book = |own: &str| {
        ExecutionClientPaper::with_commission_schedule(Venue::Oanda, own, 0.0, row)
            .with_converted_quote(jpy)
            .with_commission_in_account_currency(Asset::USD)
    };
    let (usdjpy, eurjpy) = (Symbol::new("USDJPY"), Symbol::new("EURJPY"));
    let mut multi = crate::ExecutionClientPaperMulti::new();
    multi.add_book(book("USDJPY"));
    multi.add_book(book("EURJPY"));
    multi.on_quote_rate(usdjpy, at_150);
    let schedule_of = |symbol| multi.book(symbol).and_then(|book| book.commission_schedule);
    assert_eq!(
        schedule_of(usdjpy),
        Some(CommissionSchedule::BpsWithFloor { bps: 0.2, min: 2.0 / at_150 })
    );
    assert_eq!(schedule_of(eurjpy), Some(row), "another symbol's book is not told");
}
