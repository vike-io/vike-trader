//! Tests of `crate::feed`: the judgement of one Offers row, the reader's frozen-quote backstop, and the lane on the one
//! market-data engine (its poll's pace, cap, idle release and fail-closed rules). The session is SCRIPTED (docs-shaped
//! rows of the shape `forex_connect_offers` writes; nothing here has met a ForexConnect session). The engine's own poll
//! mechanics are `crates/vike-bridge-core/src/data_client/bus/engine_tests.rs`'s.

use super::*;
use crate::refusals::{RefusalFxcmPriceId, RefusalFxcmSymbol, RefusalFxcmSymbolId};
use crate::test_support::{PanicsFirst, engine_over, offer, quick_row};
use std::sync::atomic::{AtomicUsize, Ordering};
use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_data::market_data_limits::{MarketDataLimits, MarketDataPoll};
use vike_data::{DataClient, DataClientError, DataClientSink, RecordingSink};
use vike_log::poll::wait_for;
use vike_marketdata::Symbol;

/// `asked_ms` for the pure tests: any moment, the stamp is `asked - age`.
const ASKED: i64 = 1_800_000_000_000;

fn aged(mut o: Offer, age_ms: i64) -> Offer {
    o.quote_age_ms = Some(age_ms);
    o
}

fn table() -> Vec<Offer> {
    vec![
        offer("EUR/USD", 1.0998, 1.1002),
        offer("USD/JPY", 150.08, 150.12),
        offer("GBP/USD", 1.3498, 1.3502),
        offer("EUR/JPY", 164.98, 165.02),
    ]
}

// ---- the judgement of one row ------------------------------------------------------------------------

/// The first price: both sides as the venue states them, stamped with the quote's OWN moment.
#[test]
fn a_live_row_is_a_two_sided_tick_stamped_with_its_own_moment() {
    let rows = vec![aged(offer("USD/JPY", 150.08, 150.12), 750)];
    let tick = judge("USDJPY", &rows, ASKED).expect("a live quote");
    assert_eq!(
        tick,
        PriceTick { symbol: "USDJPY".into(), bid: 150.08, ask: 150.12, timestamp: ASKED - 750 }
    );
}

/// The facts' own refusal a price refusal carries ([`RefusalFxcmPrice::Row`]).
fn row_refusal(refusal: &RefusalFxcmPrice) -> RefusalFxcmSymbolId {
    let RefusalFxcmPrice::Row { why } = refusal else { panic!("not the row's refusal: {refusal}") };
    why.id()
}

/// A quote at the limit is a price; one millisecond past it is not (the limit is the conversion rate's: 120 s).
#[test]
fn a_quote_older_than_two_minutes_by_its_own_time_is_no_price() {
    let at_limit = vec![aged(offer("EUR/USD", 1.0998, 1.1002), 120_000)];
    assert!(judge("EURUSD", &at_limit, ASKED).is_ok());
    let past = vec![aged(offer("EUR/USD", 1.0998, 1.1002), 120_001)];
    let why = judge("EURUSD", &past, ASKED).expect_err("a stale quote");
    assert_eq!(row_refusal(&why), RefusalFxcmSymbolId::QuoteStale, "{why}");
}

/// A row with no time of its own cannot be told from a frozen one: refused, in words.
#[test]
fn a_row_with_no_time_is_no_price() {
    let mut row = offer("EUR/USD", 1.0998, 1.1002);
    row.quote_age_ms = None;
    let why = judge("EURUSD", &[row], ASKED).expect_err("no time");
    assert_eq!(row_refusal(&why), RefusalFxcmSymbolId::QuoteUntimed, "{why}");
}

/// A little ahead of the server clock is jitter (age 0); more than five seconds ahead is a time frame nobody can
/// trust.
#[test]
fn a_quote_from_the_future_is_clamped_within_jitter_and_refused_beyond_it() {
    let jitter = vec![aged(offer("EUR/USD", 1.0998, 1.1002), -5_000)];
    assert_eq!(
        judge("EURUSD", &jitter, ASKED).expect("jitter").timestamp,
        ASKED,
        "never newer than the ask"
    );
    let ahead = vec![aged(offer("EUR/USD", 1.0998, 1.1002), -5_001)];
    let why = judge("EURUSD", &ahead, ASKED).expect_err("ahead");
    assert_eq!(row_refusal(&why), RefusalFxcmSymbolId::QuoteAhead, "{why}");
}

/// A closed market states no live price, whatever the row's bid and ask still say.
#[test]
fn a_closed_market_is_no_price() {
    let mut row = offer("EUR/USD", 1.0998, 1.1002);
    row.trading_status = "C".to_string();
    let why = judge("EURUSD", &[row], ASKED).expect_err("closed");
    let closed = RefusalFxcmSymbol::MarketNotOpen {
        instrument: "EUR/USD".to_string(),
        status: "C".to_string(),
    };
    assert_eq!(why, RefusalFxcmPrice::Row { why: closed });
}

/// A symbol the table does not list, an instrument the login is not subscribed to, a side that is not tradable
/// and a quote that is crossed or one-sided each give no price, each in its own words.
#[test]
fn a_missing_unsubscribed_untradable_or_malformed_row_is_no_price() {
    let why = judge("AUDNZD", &table(), ASKED).expect_err("missing");
    assert_eq!(why, RefusalFxcmPrice::NotListed { symbol: "AUDNZD".to_string() });
    let why = judge("EUR/USD", &table(), ASKED).expect_err("the venue's spelling is no user name");
    assert_eq!(why, RefusalFxcmPrice::NotListed { symbol: "EUR/USD".to_string() });

    let mut view_only = offer("EUR/USD", 1.0998, 1.1002);
    view_only.subscription = "V".to_string();
    let why = judge("EURUSD", &[view_only], ASKED).expect_err("not subscribed");
    assert_eq!(why.id(), RefusalFxcmPriceId::NotSubscribed, "{why}");

    let mut untradable = offer("EUR/USD", 1.0998, 1.1002);
    untradable.ask_tradable = "N".to_string();
    let why = judge("EURUSD", &[untradable], ASKED).expect_err("untradable");
    assert_eq!(row_refusal(&why), RefusalFxcmSymbolId::SideNotTradable);

    let why = judge("EURUSD", &[offer("EUR/USD", 1.1002, 1.0998)], ASKED).expect_err("crossed");
    assert_eq!(row_refusal(&why), RefusalFxcmSymbolId::Crossed);
    let why = judge("EURUSD", &[offer("EUR/USD", 0.0, 1.1002)], ASKED).expect_err("one sided");
    assert_eq!(row_refusal(&why), RefusalFxcmSymbolId::NotTwoSided);
}

/// A row whose subscription reads disabled (`D`) or a letter the lane does not know has no price, and the refusal
/// carries the letter as the venue wrote it (`V` is the test above's).
#[test]
fn a_disabled_or_unknown_subscription_letter_is_no_price() {
    for letter in ["D", "X", "", "t"] {
        let mut row = offer("EUR/USD", 1.0998, 1.1002);
        row.subscription = letter.to_string();
        let why = judge("EURUSD", &[row], ASKED).expect_err(letter);
        let not_subscribed = RefusalFxcmPrice::NotSubscribed {
            name: "EUR/USD".to_string(),
            subscription: letter.to_string(),
        };
        assert_eq!(why, not_subscribed, "{letter:?}");
    }
}

/// The poll's "is this market closed" reads every `trading_status` but `O` as closed, a letter nobody knows
/// included, and a symbol the table does not list as not closed.
#[test]
fn any_trading_status_but_open_reads_as_a_closed_market() {
    let reading = |letter: &str| {
        let mut row = offer("EUR/USD", 1.0998, 1.1002);
        row.trading_status = letter.to_string();
        [row]
    };
    assert!(!market_closed("EURUSD", &reading("O")));
    for letter in ["C", "X", "", "o", "OPEN"] {
        assert!(market_closed("EURUSD", &reading(letter)), "{letter:?}");
    }
    assert!(!market_closed("AUDNZD", &reading("C")), "no row is no closed market");
}

/// The lane prices every class the SDK names (the same two tradable sides of the same row), found by its USER name
/// (decision 0290: a metal `XAUUSD`, a CFD `<base>.CFD`, the row's case not the name's); a type the SDK does not name has
/// no user name and no price.
#[test]
fn a_row_of_any_class_the_sdk_names_is_a_price_and_an_unnamed_type_is_not() {
    let row_of = |name: &str, kind: i32| {
        let mut row = offer(name, 2000.0, 2000.5);
        row.instrument_type = kind;
        if kind != 1 {
            row.contract_currency = "USD".to_string(); // a CFD is quoted in its ContractCurrency
        }
        row
    };
    for (name, kind, symbol) in [
        ("XAU/USD", 5, "XAUUSD"),
        ("BTC/USD", 9, "BTCUSD.CFD"),
        ("US30", 2, "US30.CFD"),
        ("USOil", 3, "USOIL.CFD"),
        ("NVDA.ext", 8, "NVDA.EXT.CFD"),
        ("EUR/USD", 1, "EURUSD"),
    ] {
        let tick = judge(symbol, &[row_of(name, kind)], ASKED).expect(name);
        assert_eq!((tick.symbol.as_str(), tick.bid, tick.ask), (symbol, 2000.0, 2000.5));
    }
    for kind in [0, 10, 99] {
        let why = judge("XAUUSD", &[row_of("XAU/USD", kind)], ASKED).expect_err("an unnamed type");
        let missing = RefusalFxcmPrice::NotListed { symbol: "XAUUSD".to_string() };
        assert_eq!(why, missing, "type {kind}");
    }
}

/// An INDICATIVE side (`I`), an empty flag or an unknown one is not a tradable quote.
#[test]
fn an_indicative_or_unflagged_side_is_no_price() {
    for flag in ["I", "", "X"] {
        let mut bid_side = offer("EUR/USD", 1.0998, 1.1002);
        bid_side.bid_tradable = flag.to_string();
        let why = judge("EURUSD", &[bid_side], ASKED).expect_err(flag);
        assert_eq!(row_refusal(&why), RefusalFxcmSymbolId::SideNotTradable, "bid {flag:?}");
        let mut ask_side = offer("EUR/USD", 1.0998, 1.1002);
        ask_side.ask_tradable = flag.to_string();
        assert!(judge("EURUSD", &[ask_side], ASKED).is_err(), "ask {flag:?}");
    }
}

/// **A poll's frame carries its quote bit for bit** (the reader and the request meet on a text frame): the bid, the ask
/// and the stamp come back as they were judged, under the pair's own wire name.
#[test]
fn a_polls_frame_carries_its_quote_bit_for_bit() {
    let tick = PriceTick {
        symbol: "EURUSD".into(),
        bid: 0.1 + 0.2,
        ask: 1.100_200_000_000_1,
        timestamp: 42,
    };
    let frame = frame_of(&tick);
    let prices = FxcmPrices::over(Scripted::up(table()));
    assert!(
        matches!(prices.frame_stream(&frame), DataClientBusFrame::Stream(name) if name == "EURUSD"),
        "{frame}"
    );
    let quote = quote_of(&frame).expect("a quote");
    assert_eq!(
        (quote.bid.to_bits(), quote.ask.to_bits(), quote.timestamp),
        (tick.bid.to_bits(), tick.ask.to_bits(), 42)
    );
}

// ---- the lane on the one engine ----------------------------------------------------------------------

/// The session, scripted: the table it answers (or its failure), a count of the requests made of it, and whether
/// it exists at all.
struct Scripted {
    answer: Mutex<Result<Vec<Offer>, RefusalFxcmPrice>>,
    asked: AtomicUsize,
    ready: Mutex<Result<(), RefusalFxcmPrice>>,
}

impl Scripted {
    fn up(rows: Vec<Offer>) -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(Ok(rows)),
            asked: AtomicUsize::new(0),
            ready: Mutex::new(Ok(())),
        })
    }

    fn set(&self, answer: Result<Vec<Offer>, RefusalFxcmPrice>) {
        *self.answer.lock().unwrap() = answer;
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

impl OffersSource for Scripted {
    fn ready(&self) -> Result<(), RefusalFxcmPrice> {
        self.ready.lock().unwrap().clone()
    }

    fn offers(&self) -> Result<Vec<Offer>, RefusalFxcmPrice> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.answer.lock().unwrap().clone()
    }
}

/// An engine over `source` at a few milliseconds' pace (production's is two seconds), a failed read retried after
/// 20 ms, a quote frozen after `frozen_after_ms` and the slow wait `closed_every_ms`.
fn tuned(
    source: Arc<dyn OffersSource>,
    closed_every_ms: u64,
    frozen_after_ms: u64,
) -> Arc<DataClientBusEngine<FxcmPrices>> {
    let row = quick_row(Duration::from_millis(closed_every_ms));
    engine_over(source, row, Duration::from_millis(20), Duration::from_millis(frozen_after_ms))
}

/// An engine over `session` at a few milliseconds' pace, production's frozen-quote limit.
fn engine(session: &Arc<Scripted>) -> Arc<DataClientBusEngine<FxcmPrices>> {
    tuned(Arc::clone(session) as Arc<dyn OffersSource>, 5, 120_000)
}

/// A session's price stream on `engine`, delivering into a recording sink.
fn stream_on(
    engine: &Arc<DataClientBusEngine<FxcmPrices>>,
) -> (DataClientBusClient<FxcmPrices>, Arc<RecordingSink>) {
    let sink = Arc::new(RecordingSink::default());
    (
        DataClientBusClient::new(
            Arc::clone(engine),
            Arc::clone(&sink) as Arc<dyn DataClientSink>,
            || {},
        ),
        sink,
    )
}

fn quotes_of(sink: &RecordingSink, symbol: &str) -> usize {
    sink.quotes().iter().filter(|q| q.1 == symbol).count()
}

/// How long a wait in this file allows before `vike_log::poll::wait_for` fails it.
const WAIT_FOR: Duration = Duration::from_secs(10);

/// **The first price**: holding a pair starts the poll, and the quote reaches the holder with both sides. Only the
/// HELD pairs are looked up in the table the read returned, never the whole of it.
#[test]
fn a_held_pair_is_priced_from_the_table_and_the_rest_of_it_is_left_alone() {
    let session = Scripted::up(table());
    let engine = engine(&session);
    let (mut stream, sink) = stream_on(&engine);
    assert_eq!(session.asked(), 0, "building asks the venue nothing");
    stream.subscribe_quotes(Symbol::new("USDJPY")).expect("held");
    wait_for(WAIT_FOR, "the first quote", || !sink.quotes().is_empty());
    let first = sink.quotes().remove(0);
    assert_eq!((first.1.as_str(), first.2.bid, first.2.ask), ("USDJPY", 150.08, 150.12));
    assert_eq!(quotes_of(&sink, "USDJPY"), sink.quotes().len(), "nothing else is priced");
}

/// A quote is priced while it is live by its OWN time and not a moment past the limit: a row that stops moving
/// while the market still says open is delivered at every poll until its age passes 120 s, then no more (the poll
/// that fetched it does not make it fresh).
#[test]
fn a_quote_is_priced_until_its_own_time_is_two_minutes_old_and_no_longer() {
    let session = Scripted::up(vec![aged(offer("EUR/USD", 1.0998, 1.1002), 119_000)]);
    let engine = engine(&session);
    let (mut stream, sink) = stream_on(&engine);
    stream.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    wait_for(WAIT_FOR, "the renewed quotes", || sink.quotes().len() >= 3);
    // the same row, a few seconds on: it now reads 121 s old
    session.set(Ok(vec![aged(offer("EUR/USD", 1.0998, 1.1002), 121_000)]));
    // a request already out when the table changed may still answer with the old one: let it pass
    let polled = session.asked();
    wait_for(WAIT_FOR, "the changed table to be read", || session.asked() >= polled + 2);
    let (after, polled) = (sink.quotes().len(), session.asked());
    wait_for(WAIT_FOR, "three more requests", || session.asked() >= polled + 3);
    assert_eq!(sink.quotes().len(), after, "a quote past its limit was priced: {:?}", sink.calls());
}

/// A closed market, a stale quote and a missing symbol give no quote; the price returns when the quote is live.
#[test]
fn no_quote_while_the_market_is_closed_the_quote_is_stale_or_the_symbol_is_missing() {
    let mut closed = offer("EUR/USD", 1.0998, 1.1002);
    closed.trading_status = "C".to_string();
    let session = Scripted::up(vec![closed, aged(offer("GBP/USD", 1.3498, 1.3502), 300_000)]);
    let engine = engine(&session);
    let (mut stream, sink) = stream_on(&engine);
    for symbol in ["EURUSD", "GBPUSD", "AUDNZD"] {
        stream.subscribe_quotes(Symbol::new(symbol)).expect("a hold is not a price");
    }
    let polled = session.asked();
    wait_for(WAIT_FOR, "several requests", || session.asked() >= polled + 4);
    assert!(
        sink.quotes().is_empty(),
        "no price for a closed, stale or missing pair: {:?}",
        sink.calls()
    );

    session.set(Ok(table()));
    wait_for(WAIT_FOR, "the reopened prices", || {
        quotes_of(&sink, "EURUSD") > 0 && quotes_of(&sink, "GBPUSD") > 0
    });
    assert_eq!(quotes_of(&sink, "AUDNZD"), 0, "the missing pair stays unpriced");
}

/// **The cap is the engine's, at the row's number**: the 17th pair is refused as a cap naming it (the one-connection
/// venue's `bridge.market_data.symbols_full`), a pair already held costs no place, and a place let go is free at once.
#[test]
fn the_cap_refuses_as_a_cap_and_a_released_place_is_free() {
    let session = Scripted::up(table());
    let engine = engine(&session);
    let (mut stream, _sink) = stream_on(&engine);
    let pairs: Vec<String> = ('A'..='Q').map(|c| format!("EUR{c}{c}{c}")).collect();
    let cap = vike_gatewayhub_client::credentialed_limits::FXCM.max_streams;
    assert_eq!(pairs.len(), cap + 1);
    let mut ids = Vec::new();
    for pair in &pairs[..cap] {
        ids.push(
            stream.subscribe_quotes(Symbol::new(pair)).unwrap_or_else(|e| panic!("{pair}: {e}")),
        );
    }
    stream.subscribe_quotes(Symbol::new(&pairs[0])).expect("a pair already held costs no place");
    let refused = stream.subscribe_quotes(Symbol::new(&pairs[cap])).expect_err("past the cap");
    let DataClientError::Cap(why) = refused else { panic!("a cap: {refused:?}") };
    assert!(why.text().contains(&format!("({cap})")), "{why}");
    assert!(why.text().contains(&pairs[cap]), "{why}");
    stream.unsubscribe(ids[3]);
    stream.subscribe_quotes(Symbol::new(&pairs[cap])).expect("the released place is free");
}

/// **Idle release**: when nothing is held any more the poll ends and the venue is not asked again; a later hold starts
/// it afresh.
#[test]
fn letting_go_of_the_last_pair_stops_the_requests() {
    let session = Scripted::up(table());
    let engine = engine(&session);
    let (mut stream, _sink) = stream_on(&engine);
    let id = stream.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    wait_for(WAIT_FOR, "the poll to run", || session.asked() >= 2);
    stream.unsubscribe(id);
    wait_for(WAIT_FOR, "the poll to end", || engine.connections().is_empty());
    let settled = session.asked();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(session.asked(), settled, "the venue is asked nothing while nothing is held");
    stream.subscribe_quotes(Symbol::new("GBPUSD")).unwrap();
    wait_for(WAIT_FOR, "the poll to start again", || session.asked() > settled);
    stream.shutdown();
    wait_for(WAIT_FOR, "the poll to end with its holder", || engine.connections().is_empty());
}

/// The lane's load is bounded by its pace, whatever the number of pairs: one request per pace at most.
#[test]
fn requests_are_paced_whatever_the_number_of_pairs() {
    let session = Scripted::up(table());
    let row = MarketDataLimits {
        poll: Some(MarketDataPoll {
            every: Duration::from_millis(100),
            closed_every: Duration::from_millis(100),
        }),
        ..quick_row(Duration::from_millis(100))
    };
    let source = Arc::clone(&session) as Arc<dyn OffersSource>;
    let engine = engine_over(source, row, Duration::from_millis(100), FROZEN_AFTER);
    let (mut stream, _sink) = stream_on(&engine);
    for symbol in ["EURUSD", "GBPUSD", "USDJPY", "EURJPY"] {
        stream.subscribe_quotes(Symbol::new(symbol)).unwrap();
    }
    std::thread::sleep(Duration::from_millis(250));
    let asked = session.asked();
    assert!((1..=4).contains(&asked), "four pairs, ~250 ms at a 100 ms pace: {asked} requests");
}

/// **No session, no price**: a hold says why, in words, and nothing is asked; a name no instrument has is refused
/// before anything is asked; a failing read is backed off, and the price recovers when the session answers.
#[test]
fn no_session_refuses_in_words_and_a_failing_read_is_backed_off_then_recovers() {
    let session = Scripted::up(table());
    *session.ready.lock().unwrap() = Err(RefusalFxcmPrice::NoSession);
    let engine = engine(&session);
    let (mut stream, sink) = stream_on(&engine);
    let why = stream.subscribe_quotes(Symbol::new("EURUSD")).expect_err("no session");
    // What the stream wire carries is unchanged by the source's typed refusal: this id, over the source's own words.
    let carried =
        RefusalFxcmPrice::SourceNotReady { why: RefusalFxcmPrice::NoSession.to_string() }.carried();
    assert_eq!(why.refusal(), Some(&carried), "{why}");
    assert_eq!(session.asked(), 0);
    // a name the engine could not have spelled (a space, an operator) is refused before anything is asked
    let why = stream.subscribe_quotes(Symbol::new("EUR USD")).expect_err("not a name").to_string();
    let refused = RefusalFxcmPrice::NotAUserName { symbol: "EUR USD".to_string() };
    assert!(why.contains(&refused.to_string()), "{why}");
    assert_eq!(session.asked(), 0);

    *session.ready.lock().unwrap() = Ok(());
    let why = "the shim this process opened exports no `forex_connect_offers`".to_string();
    session.set(Err(RefusalFxcmPrice::Row { why: RefusalFxcmSymbol::OffersUnread { why } }));
    stream.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    wait_for(WAIT_FOR, "two failed reads", || session.asked() >= 2);
    assert!(sink.quotes().is_empty());
    session.set(Ok(table()));
    wait_for(WAIT_FOR, "the recovered price", || !sink.quotes().is_empty());
}

/// **The frozen-quote backstop**: the row's age rests on two UNMEASURED clocks. A quote whose bid and ask are
/// bit-identical at every poll for longer than the limit while the market reads open is refused as frozen, whatever its
/// age says (the scripted age is 0 throughout: only the backstop can catch it), and the price returns as soon as either
/// side moves. The limit is 1.5 s, so the first quotes have room to arrive before it on a loaded box.
#[test]
fn a_quote_that_stands_still_past_the_limit_is_refused_as_frozen_until_it_moves() {
    let session = Scripted::up(vec![offer("EUR/USD", 1.0998, 1.1002)]);
    let engine = tuned(Arc::clone(&session) as Arc<dyn OffersSource>, 5, 1_500);
    let (mut stream, sink) = stream_on(&engine);
    stream.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    wait_for(WAIT_FOR, "the first quotes", || sink.quotes().len() >= 3);
    // past the limit the quotes stop: let the freeze set in, then watch that nothing more arrives
    std::thread::sleep(Duration::from_millis(2_000));
    let frozen_at = sink.quotes().len();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(sink.quotes().len(), frozen_at, "a frozen quote was still delivered");
    // one quote per 5 ms poll at most: 300 inside the limit
    assert!(frozen_at < 800, "the freeze took far longer than its limit: {frozen_at} quotes");
    assert!(
        engine.venue().judging().refused.contains_key("EURUSD"),
        "the freeze is said (it is a refusal like any other)"
    );
    // either side moving restarts the clock and the price
    session.set(Ok(vec![offer("EUR/USD", 1.0998, 1.1003)]));
    wait_for(WAIT_FOR, "the price to return", || sink.quotes().len() > frozen_at);
    assert!(engine.venue().judging().refused.is_empty(), "priced again, so nothing is refused");
}

/// A closed market restarts the frozen clock: a quote that reopens at the price it closed at is a new quote, not a
/// frozen one.
#[test]
fn a_reopened_market_at_the_same_prices_is_not_a_frozen_quote() {
    let open = vec![offer("EUR/USD", 1.0998, 1.1002)];
    let mut closed_row = offer("EUR/USD", 1.0998, 1.1002);
    closed_row.trading_status = "C".to_string();
    let session = Scripted::up(open.clone());
    // a 2 s limit: the quotes waited for on each side of the closing have room before it
    let engine = tuned(Arc::clone(&session) as Arc<dyn OffersSource>, 5, 2_000);
    let (mut stream, sink) = stream_on(&engine);
    stream.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    wait_for(WAIT_FOR, "the first quotes", || sink.quotes().len() >= 2);
    // closed for longer than the limit, then reopened at the very same prices
    session.set(Ok(vec![closed_row]));
    std::thread::sleep(Duration::from_millis(2_150));
    let before = sink.quotes().len();
    session.set(Ok(open));
    wait_for(WAIT_FOR, "the reopened price", || sink.quotes().len() > before + 2);
}

/// A table that shows every held pair's market closed is asked rarely (a weekend is not a poll every two seconds), the
/// closing is said once (no line per poll), a newly held pair ends the wait, and the price returns with the market.
#[test]
fn a_closed_market_slows_the_poll_and_a_new_pair_ends_the_slow_wait() {
    let closed = |name: &str| {
        let mut row = offer(name, 1.0, 1.1);
        row.trading_status = "C".to_string();
        row
    };
    let session = Scripted::up(vec![closed("EUR/USD"), closed("GBP/USD")]);
    // the slow wait is 3 s, so the second ask is far past the 300 ms looked at
    let engine = tuned(Arc::clone(&session) as Arc<dyn OffersSource>, 3_000, 120_000);
    let (mut stream, sink) = stream_on(&engine);
    stream.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    wait_for(WAIT_FOR, "the first read", || session.asked() >= 1);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(session.asked(), 1, "a closed market is asked three seconds apart, not every 5 ms");
    assert!(engine.venue().judging().refused.get("EURUSD").is_some_and(|said| said.closed));

    let before = session.asked();
    stream.subscribe_quotes(Symbol::new("GBPUSD")).unwrap();
    // the engine notices a new stream at its next read tick (the session's read poll), far inside the slow wait
    wait_for(WAIT_FOR, "the new pair's read", || session.asked() > before);
    // the market opens: the next poll prices both
    session.set(Ok(table()));
    wait_for(WAIT_FOR, "the reopened prices", || {
        quotes_of(&sink, "EURUSD") > 0 && quotes_of(&sink, "GBPUSD") > 0
    });
    assert!(engine.venue().judging().refused.is_empty());
}

/// **A read that panics (a bug in the session read) is asked again after the backoff, with no new hold**: the poll's
/// end is its session's, so the restart is the engine's reconnect (production order flow never re-sends a hold, so
/// waiting for one would leave every held pair silent until a restart).
#[test]
fn a_read_that_panics_is_asked_again_after_the_backoff_with_no_new_hold() {
    let source = PanicsFirst::first(2, Scripted::up(table()));
    let engine = tuned(Arc::clone(&source) as Arc<dyn OffersSource>, 5, 120_000);
    let (mut stream, sink) = stream_on(&engine);
    stream.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    wait_for(WAIT_FOR, "the price after two panics", || !sink.quotes().is_empty());
    assert!(source.spent(), "both reads did panic");
}

/// **The reading `crates/vike-datahub/src/feeds/venues.rs`'s `EXPLICIT_SHARING` row of fxcm rests on** (decisions
/// 0092 and 0193): `unsubscribe` lets the one pair go. The poll goes on, the pair left behind keeps its quotes, and the
/// stream carries quotes alone, so no other key of the same symbol exists for a release to disturb.
#[test]
fn releasing_one_quote_key_stops_exactly_that_pair_and_no_other() {
    let session = Scripted::up(table());
    let engine = engine(&session);
    let (mut stream, sink) = stream_on(&engine);
    let eurusd = stream.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    stream.subscribe_quotes(Symbol::new("USDJPY")).unwrap();
    wait_for(WAIT_FOR, "both pairs' quotes", || {
        quotes_of(&sink, "EURUSD") > 0 && quotes_of(&sink, "USDJPY") > 0
    });

    stream.unsubscribe(eurusd);

    let held = engine.connections();
    assert_eq!(held.len(), 1, "one poll: {held:?}");
    assert_eq!(held[0].streams, ["USDJPY"]);
    // The read out when the pair was released has ended once the one after it has begun.
    let polled = session.asked();
    wait_for(WAIT_FOR, "a read begun after the release", || session.asked() >= polled + 2);
    let (released, kept) = (quotes_of(&sink, "EURUSD"), quotes_of(&sink, "USDJPY"));
    wait_for(WAIT_FOR, "the pair left behind to go on", || quotes_of(&sink, "USDJPY") > kept);
    assert_eq!(quotes_of(&sink, "EURUSD"), released, "the released pair is not delivered");

    for other in [
        stream.subscribe_bars(
            vike_marketdata::Symbol::new("EURUSD"),
            vike_marketdata::interval::BarInterval::from_word("1m").expect("an interval"),
        ),
        stream.subscribe_trades(Symbol::new("EURUSD")),
        stream.subscribe_book(Symbol::new("EURUSD")),
        stream.subscribe_depth(Symbol::new("EURUSD")),
    ] {
        assert!(matches!(other, Err(DataClientError::Unsupported(_))), "{other:?}");
    }
}

/// **A session that goes away under a held key (the account turned off, the reconcile login lost) is silence.** The
/// key stands, no quote is made up, the retry is held to the failure's pace, a NEW pair is refused in the same words,
/// and the price returns with the session with nothing asked again: no second label, because nothing above the engine
/// was told anything (the lane discloses no link state).
#[test]
fn a_session_that_goes_away_under_a_held_key_is_silence_and_the_key_stands() {
    const BACKOFF_MS: u128 = 50;
    let session = Scripted::up(table());
    let source = Arc::clone(&session) as Arc<dyn OffersSource>;
    let row = quick_row(Duration::from_millis(5));
    let engine = engine_over(source, row, Duration::from_millis(50), FROZEN_AFTER);
    let (mut stream, sink) = stream_on(&engine);
    stream.subscribe_quotes(Symbol::new("EURUSD")).unwrap();
    wait_for(WAIT_FOR, "the first quote", || quotes_of(&sink, "EURUSD") > 0);

    let gone = RefusalFxcmPrice::NoSession;
    *session.ready.lock().unwrap() = Err(gone.clone());
    session.set(Err(gone.clone()));
    let polled = session.asked();
    wait_for(WAIT_FOR, "the failing read", || session.asked() > polled + 1);
    let quotes = quotes_of(&sink, "EURUSD");

    let (started, reads) = (Instant::now(), session.asked());
    wait_for(WAIT_FOR, "three retries", || session.asked() >= reads + 3);
    let retries = u128::try_from(session.asked() - reads).expect("a small count");
    assert!(retries <= started.elapsed().as_millis() / BACKOFF_MS + 1, "{retries} retries");
    assert_eq!(quotes_of(&sink, "EURUSD"), quotes, "silence: nothing is made up");
    assert!(sink.stream_statuses().is_empty(), "no link state: {:?}", sink.calls());
    assert_eq!(engine.connections()[0].streams, ["EURUSD"], "the held key stands");

    let why = stream.subscribe_quotes(Symbol::new("GBPUSD")).expect_err("no session").to_string();
    assert!(why.contains(&gone.to_string()), "{why}");

    *session.ready.lock().unwrap() = Ok(());
    session.set(Ok(table()));
    wait_for(WAIT_FOR, "the price's return", || quotes_of(&sink, "EURUSD") > quotes);
    assert_eq!(sink.data_delays().len(), 1, "labelled once: nothing above the engine saw a gap");
}

/// A session behind the REAL registry ([`crate::account::reads`]): how often it was read, and its one row's bid.
struct Registered {
    bid: f64,
    reads: AtomicUsize,
}

impl Registered {
    fn with_bid(bid: f64) -> Arc<Self> {
        Arc::new(Self { bid, reads: AtomicUsize::new(0) })
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl crate::account::reads::SessionReads for Registered {
    fn system_properties(&self) -> crate::account::quote_rate::PropertiesRead {
        crate::account::quote_rate::PropertiesRead::Json("{}".to_string())
    }

    fn offers(&self) -> Result<String, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(serde_json::json!([{
            "instrument": "EUR/USD", "bid": self.bid, "ask": self.bid + 0.0004, "digits": 5,
            "instrument_type": 1, "contract_currency": "EUR", "contract_multiplier": 1.0,
            "subscription": "T", "trading_status": "O", "bid_tradable": "T", "ask_tradable": "T",
            "base_unit": 1000, "quote_age_ms": 0
        }])
        .to_string())
    }
}

/// **The retries cost the venue nothing**, over the production source and the real registry: with the session
/// unregistered the poll is a lookup that finds nothing, so the session that went away is asked nothing more, a new
/// pair is refused in the operator's words, and the next login is found by the next poll.
#[test]
fn the_real_source_asks_a_session_that_went_away_nothing_and_finds_the_next_login_by_itself() {
    let first = Registered::with_bid(1.0998);
    let entry = crate::account::reads::register(
        PRICED_ACCOUNT,
        Arc::clone(&first) as Arc<dyn crate::account::reads::SessionReads>,
    );
    let row = quick_row(Duration::from_millis(5));
    let engine =
        engine_over(Arc::new(OffersSourceSession), row, Duration::from_millis(20), FROZEN_AFTER);
    let (mut stream, sink) = stream_on(&engine);
    stream.subscribe_quotes(Symbol::new("EURUSD")).expect("a session is registered");
    wait_for(WAIT_FOR, "the first quote", || !sink.quotes().is_empty());

    crate::account::reads::unregister(PRICED_ACCOUNT, &entry);
    let why = stream.subscribe_quotes(Symbol::new("GBPUSD")).expect_err("no session").to_string();
    assert!(why.contains(&RefusalFxcmPrice::NoSession.to_string()), "{why}");
    // a read already out when the session went away lands before the reads stop
    std::thread::sleep(Duration::from_millis(50));
    let (read, quotes) = (first.reads(), sink.quotes().len());
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(first.reads(), read, "a session that went away is asked nothing");
    assert_eq!(sink.quotes().len(), quotes, "silence");
    assert_eq!(engine.connections()[0].streams, ["EURUSD"], "the held key stands");

    let second = Registered::with_bid(1.0999);
    let entry = crate::account::reads::register(
        PRICED_ACCOUNT,
        Arc::clone(&second) as Arc<dyn crate::account::reads::SessionReads>,
    );
    wait_for(WAIT_FOR, "the next login's quote", || {
        sink.quotes().last().is_some_and(|q| (q.2.bid - 1.0999).abs() < 1e-9)
    });
    assert_eq!(first.reads(), read, "and it stays unasked");
    crate::account::reads::unregister(PRICED_ACCOUNT, &entry);
}

/// **Every row of the measured Offers table (497 rows) is priced under a key the store accepts**: its USER name
/// (decision 0290: `EURUSD`, `DOGEUSD.CFD`, `NVDA.EXT.CFD`), which the lane's own spelling keeps as it is, and that
/// name is the stream's and so the series' (`kind=quote/venue=fxcm/symbol=<name>`).
#[test]
fn every_measured_name_is_a_canonical_key_the_store_accepts() {
    let mut names = 0;
    for table in [
        include_str!("../tests/fixtures/eur_demo_offers.json"),
        include_str!("../tests/fixtures/offers_classes.json"),
    ] {
        let fixture: serde_json::Value = serde_json::from_str(table).expect("the fixture is JSON");
        let offers = crate::account::quote_rate::parse_offers(&fixture["offers"].to_string())
            .expect("the shim's shape");
        for row in offers {
            let user = crate::instrument::names::user_name_of_offer(&row)
                .unwrap_or_else(|| panic!("{}: no user name", row.instrument));
            let key = canonical(&user).unwrap_or_else(|why| panic!("{why}"));
            assert_eq!(key, user, "the lane keys a user name as it is");
            vike_paths::store_path::refuse_a_path_hostile_symbol(&key)
                .unwrap_or_else(|why| panic!("{}: {why}", row.instrument));
            names += 1;
        }
    }
    assert_eq!(names, 497, "the whole table was read");
}

/// **A quote is asked and keyed by its USER name** (decision 0290): a coin CFD the venue spells `DOGE/USD` is priced
/// under `DOGEUSD.CFD`, and the venue's own spelling is refused in words. The quote never carries a slash, so the store
/// is never handed one.
#[test]
fn a_quote_is_keyed_by_its_user_name_and_the_venues_spelling_is_refused() {
    let mut doge = offer("DOGE/USD", 0.1, 0.2);
    doge.instrument_type = 9;
    doge.contract_currency = "USD".to_string();
    let session = Scripted::up(vec![doge]);
    let engine = engine(&session);
    let (mut stream, sink) = stream_on(&engine);
    let why =
        stream.subscribe_quotes(Symbol::new("DOGE/USD")).expect_err("no user name").to_string();
    let refused = RefusalFxcmPrice::NotAUserName { symbol: "DOGE/USD".to_string() };
    assert!(why.contains(&refused.to_string()), "{why}");
    stream.subscribe_quotes(Symbol::new("DOGEUSD.CFD")).expect("held under its user name");
    wait_for(WAIT_FOR, "the quote", || !sink.quotes().is_empty());
    assert_eq!(sink.quotes()[0].1, "DOGEUSD.CFD");
}

// ---- the grid an offer states (decision 0337's instant path) -----------------------------------------

/// **A pair's grid is told at its first poll and again only when it moves**; a pair no longer held is forgotten, and a
/// row with no usable precision states no grid.
#[test]
fn a_pair_is_told_its_grid_at_first_sight_and_when_it_moves() {
    let wanted = vec!["EURUSD".to_string()];
    let mut grids = BTreeMap::new();
    let first = grid_moves(&mut grids, &wanted, &table());
    assert_eq!(first.len(), 1, "first sight: {first:?}");
    assert_eq!(first[0].1, crate::account::quote_rate::grid_of(&offer("EUR/USD", 1.0998, 1.1002)));
    assert!(grid_moves(&mut grids, &wanted, &table()).is_empty(), "standing: told nothing");
    let mut coarser = table();
    coarser[0].digits = 4;
    let moved = grid_moves(&mut grids, &wanted, &coarser);
    assert_eq!(moved.len(), 1, "a coarser tick is told");
    assert!(moved[0].1.tick_size > first[0].1.tick_size);
    let mut broken = table();
    broken[0].digits = 9;
    assert!(grid_moves(&mut grids, &wanted, &broken).is_empty(), "no usable precision, no grid");
    assert!(grid_moves(&mut grids, &[], &table()).is_empty());
    assert!(grids.is_empty(), "a pair no longer held is forgotten");
}

/// **The poll tells the grid detector** (`vike_bridge_core::grid_events`) what the Offers row states, with no read of
/// its own: once while the grid stands, again when it moves.
#[test]
fn a_poll_tells_the_grid_detector_an_offer_whose_grid_moved() {
    static TOLD: Mutex<Vec<(String, SymbolProperties)>> = Mutex::new(Vec::new());
    vike_bridge_core::grid_events::install(Box::new(|venue, symbol, grid| {
        if venue == vike_model::Venue::Fxcm {
            TOLD.lock().unwrap().push((symbol.to_string(), grid));
        }
    }));
    let told = || -> Vec<f64> {
        TOLD.lock()
            .unwrap()
            .iter()
            .filter(|(s, _)| s == "NZDCHF")
            .map(|(_, g)| g.tick_size)
            .collect()
    };
    let row = offer("NZD/CHF", 0.5, 0.5002);
    let source = Scripted::up(vec![row.clone()]);
    let prices = FxcmPrices::over(source.clone());
    for _ in 0..2 {
        prices.poll("offers", &["NZDCHF"], ASKED).expect("polled");
    }
    let tick = crate::account::quote_rate::grid_of(&row).tick_size;
    assert_eq!(told(), [tick], "told once while it stands");
    let mut coarser = row;
    coarser.digits = 4;
    let coarse_tick = crate::account::quote_rate::grid_of(&coarser).tick_size;
    source.set(Ok(vec![coarser]));
    prices.poll("offers", &["NZDCHF"], ASKED).expect("polled");
    assert_eq!(told(), [tick, coarse_tick], "a moved grid is told again");
    assert_eq!(source.asked(), 3, "one table read a poll, none for the grid");
}
