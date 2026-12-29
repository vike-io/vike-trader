//! Every ring line that names an order has a TYPED TWIN, published beside it (`CoreSnapshot::recent_notes`, kept by
//! `cold/ring.rs`'s `note_twin`): the line carries no words (SPEC_NO_TEXT Q4), the twin carries the event's kind, the
//! order's key and the event's error. A line the core says itself (`cold/ring.rs`'s `say`) is its catalog id's word,
//! and its twin says it by id and params, in the same ring and numbering.
//!
//! White-box on a synchronous core, as `denied_orders.rs`: an operator's order goes through `handle` (the per-message
//! door, whose tail rings what was delivered) and meets the gate of a HALTED engine.

use super::*;
use vike_execution::RecentLine;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_model::events::EventKind;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderRequest, RefusalOrderDenial, Venue};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use crate::runtime::test_support::core_of;

vike_errors::error_enum! {
    /// A runtime note only these tests say: the channel reads no family's catalog.
    #[derive(Debug)]
    enum NoteTest with ids NoteTestId {
        Said { peak: f64, mount: usize } => "test.note.said": "a test note: peak={peak:.2} mount {mount}",
    }
}

/// A twin's order lifecycle line: its kind, its key and its error, or `None` for any other shape.
fn order_of(
    n: &vike_execution::RecentNoteView,
) -> Option<(EventKind, OrderIdKey, Option<vike_errors::ErrorCode>)> {
    match &n.line {
        RecentLine::Order { kind, order_client_id, error } => {
            Some((*kind, *order_client_id, error.as_deref().map(vike_errors::KeptError::code)))
        }
        _ => None,
    }
}

/// A core whose one engine is HALTED, so the gate vetoes every opening order, with a ring of `cap` lines.
fn halted(cap: usize) -> CoreThread<RecordingClient<OrderSessions>> {
    let config = CoreConfig { recent_events_cap: cap, ..CoreConfig::default() };
    let mut c = core_of(
        engine_on(Venue::Bybit, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    );
    c.hot.engine.trading_state = TradingState::Halted;
    c
}

/// The operator's opening limit buy under `order_client_id`, through the per-message door.
fn buy(c: &mut CoreThread<RecordingClient<OrderSessions>>, order_client_id: &str) {
    let order = Box::new(OrderRequest {
        order_client_id: key(order_client_id),
        venue: Venue::Bybit,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        price: Some(100.0),
        order_type: vike_model::OrderType::Limit,
        ..Default::default()
    });
    let _ = c.handle(Ingest::Command(Command::Order(OrderIntent::Submit(order))));
}

/// A denial's line names the order and says nothing more; its twin carries the gate's error, numbered from 1; the
/// publish hands the twins on with the order table that puts their keys into text, and a publish with no new twin
/// hands the SAME list again (no copy).
#[test]
fn a_denials_line_has_no_words_and_its_twin_carries_the_error_and_is_published() {
    let mut c = halted(64);

    buy(&mut c, "door-1");

    assert!(c.hot.engine.client.submissions.is_empty(), "premise: nothing reached the venue");
    assert!(c.hot.recent.iter().any(|l| &**l == "OrderDenied door-1"), "{:?}", c.hot.recent);
    let denied: Vec<_> = c
        .cold
        .recent_notes
        .iter()
        .filter_map(order_of)
        .filter(|(kind, ..)| *kind == EventKind::OrderDenied)
        .collect();
    assert_eq!(denied.len(), 1, "{:?}", c.cold.recent_notes);
    assert_eq!(denied[0].1, key("door-1"));
    assert_eq!(denied[0].2, Some(RefusalOrderDenial::Halted.error_code()));
    let numbers: Vec<u64> = c.cold.recent_notes.iter().map(|n| n.sequence).collect();
    assert_eq!(numbers, (1..=numbers.len() as u64).collect::<Vec<_>>(), "numbered from 1");

    c.publish_guarded();
    let first = c.cold.snapshot.load_full().recent_notes.clone().expect("published");
    assert_eq!(first.notes.as_ref(), c.cold.recent_notes.iter().cloned().collect::<Vec<_>>());
    assert_eq!(first.sessions.render(denied[0].1), "door-1");
    c.publish_guarded();
    let again = c.cold.snapshot.load_full().recent_notes.clone().expect("published");
    assert!(Arc::ptr_eq(&first.notes, &again.notes), "no twin since: the same list, no copy");

    buy(&mut c, "door-2");
    c.publish_guarded();
    let after = c.cold.snapshot.load_full().recent_notes.clone().expect("published");
    let newest = after.notes.last().and_then(order_of).expect("an order's twin");
    assert_eq!((newest.0, newest.1), (EventKind::OrderDenied, key("door-2")));
}

/// The twins keep at most the line ring's cap, oldest out first, still numbered on; a ring of cap 0 (a history core)
/// keeps none.
#[test]
fn the_twins_keep_the_rings_cap_and_a_ring_of_none_keeps_none() {
    let mut c = halted(2);
    for i in 0..5 {
        buy(&mut c, &format!("d{i}"));
    }
    assert_eq!(c.cold.recent_notes.len(), 2, "{:?}", c.cold.recent_notes);
    let last = c.cold.recent_notes.back().expect("kept");
    assert_eq!(order_of(last).map(|o| o.1), Some(key("d4")), "{:?}", c.cold.recent_notes);
    assert!(last.sequence >= 5, "numbered on past the cap: {:?}", c.cold.recent_notes);

    let mut off = halted(0);
    buy(&mut off, "d0");
    assert!(off.cold.recent_notes.is_empty(), "{:?}", off.cold.recent_notes);
    off.publish_guarded();
    assert!(off.cold.snapshot.load_full().recent_notes.is_none(), "nothing to publish");
}

/// **A twin keeps its error's words**: a note stays in the ring, and in every snapshot a new observer is sent, long
/// after `TEXT_SLOTS` × 2 newer texts dropped the event's own text from this process's table; the published twin still
/// writes the venue's words, never the evicted placeholder. Alone in its own process: the flood evicts every text a
/// test beside it holds (`crate::scratch::alone_in_a_process`).
#[test]
fn a_twins_error_keeps_its_words_after_the_text_table_dropped_them() {
    const NAME: &str = "a_twins_error_keeps_its_words_after_the_text_table_dropped_them";
    crate::scratch::alone_in_a_process(module_path!(), NAME, || {
        use vike_errors::{ErrorCode, ErrorId, ParamValue, TEXT_SLOTS, TextId};
        const WORDS: &str = "the venue said: -2010 account has insufficient balance";
        let mut c = halted(64);
        let error = ErrorCode::of(ErrorId(1), [ParamValue::text(WORDS), ParamValue::Uint(7)]);
        c.note_event(&vike_model::events::Event::OrderRejected(
            vike_model::events::OrderRejected {
                order_client_id: key("r-1"),
                timestamp: 1,
                cause: None,
                error: Some(vike_errors::NestedError::new(error)),
            },
        ));
        for n in 0..TEXT_SLOTS * 2 + 1 {
            let _ = TextId::new(&format!("a newer text {n}"));
        }
        let gone = serde_json::to_string(&vike_errors::code_serde::Bare(&error)).expect("writes");
        assert!(gone.contains("<evicted>"), "the event's own text is gone: {gone}");
        c.publish_guarded();
        let published = c.cold.snapshot.load_full().recent_notes.clone().expect("published");
        let error = published.notes.iter().find_map(|n| match &n.line {
            RecentLine::Order { order_client_id, error, .. } if *order_client_id == key("r-1") => {
                error.clone()
            }
            _ => None,
        });
        let written = serde_json::to_string(&vike_errors::code_serde::Bare(
            error.as_deref().expect("its twin's error"),
        ))
        .expect("writes");
        assert_eq!(written, format!(r#"{{"id":1,"params":[{{"text":"{WORDS}"}},{{"uint":7}}]}}"#));
    });
}

/// **A line the core says itself is its catalog id's word, and its twin says it**: no words on the line, the twin a
/// `RecentLine::Runtime` carrying the note's id and params by value, numbered on in the SAME ring as the order twins
/// before and after it, and published with them.
#[test]
fn a_runtime_notes_line_is_its_id_word_and_its_twin_says_it_in_the_same_numbering() {
    let mut c = halted(64);
    buy(&mut c, "door-1");
    let note = NoteTest::Said { peak: 12000.0, mount: 3 };

    c.say(note.id().word(), note.error_code());

    assert_eq!(c.hot.recent.back().map(|l| &**l), Some("test.note.said"), "{:?}", c.hot.recent);
    let said: Vec<vike_execution::RecentNoteView> = c
        .cold
        .recent_notes
        .iter()
        .filter(|n| matches!(n.line, RecentLine::Runtime { .. }))
        .cloned()
        .collect();
    assert_eq!(said.len(), 1, "{:?}", c.cold.recent_notes);
    assert_eq!(
        said[0].line,
        RecentLine::Runtime { says: Arc::new(note.error_code().into()) },
        "the twin says the note by id and params"
    );
    let before = c.cold.recent_notes.iter().filter_map(|n| order_of(n).map(|_| n.sequence)).max();
    assert_eq!(before.map(|s| s + 1), Some(said[0].sequence), "numbered on after the order twins");

    buy(&mut c, "door-2");
    let after = c.cold.recent_notes.back().expect("a twin");
    assert_eq!(after.sequence, said[0].sequence + 1, "the order twin after it numbers on");
    c.publish_guarded();
    let published = c.cold.snapshot.load_full().recent_notes.clone().expect("published");
    assert_eq!(published.notes.as_ref(), c.cold.recent_notes.iter().cloned().collect::<Vec<_>>());
}

/// A core that keeps no recent events (`recent_events_cap == 0`, a history core) says no runtime note: no line, no twin.
#[test]
fn a_ring_of_none_keeps_no_runtime_note() {
    let mut off = halted(0);
    let note = NoteTest::Said { peak: 1.0, mount: 0 };
    off.say(note.id().word(), note.error_code());
    assert!(off.hot.recent.is_empty(), "{:?}", off.hot.recent);
    assert!(off.cold.recent_notes.is_empty(), "{:?}", off.cold.recent_notes);
}

/// **Every delivered event's line has its twin, and the twin says that line**: a fill's figures, a modify's, a
/// position's symbol, an account's venue, a funding's amount, each in the ring beside its line, one twin per line, the
/// twin's rendering (`vike_execution::RecentLine::write_to`) the line itself; a salvaged event's too, behind its
/// prefix.
#[test]
fn every_event_line_has_its_twin_and_the_twin_says_it() {
    use vike_model::events::{
        AccountState, Event, FillEvent, FundingEvent, LiquiditySide, OrderModified,
        PositionChanged, PositionSide,
    };
    let mut c = halted(64);
    let fill = FillEvent {
        trade_id: "t1".into(),
        order_client_id: key("f-1"),
        venue: Venue::Bybit,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 0.5,
        last_price: 101.25,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: LiquiditySide::Maker,
        timestamp: 1,
        mark_price: None,
        position_side: PositionSide::Both,
    };
    let events = [
        Event::Fill(fill.clone()),
        Event::OrderModified(OrderModified {
            order_client_id: key("f-1"),
            venue_order_id: None,
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
            timestamp: 1,
        }),
        Event::PositionChanged(PositionChanged {
            venue: Venue::Bybit,
            symbol: "BTCUSDT".into(),
            position_side: PositionSide::Both,
            qty: 2.0,
            average_price: 100.0,
            realized_pnl: 0.0,
            timestamp: 1,
            mark_price: None,
        }),
        Event::AccountState(AccountState {
            venue: Venue::Bybit,
            balances: Vec::new(),
            timestamp: 1,
            route_key: None,
        }),
        Event::Funding(FundingEvent {
            venue: Venue::Bybit,
            symbol: "BTCUSDT".into(),
            position_side: PositionSide::Both,
            funding_rate: 0.0,
            amount: -1.25,
            mark_price: None,
            timestamp: 1,
            route_key: None,
            currency: None,
        }),
    ];
    for event in &events {
        c.note_event(event);
    }
    c.note_lost(&Event::Fill(fill));
    let want = [
        "FillEvent f-1 0.5@101.25",
        "OrderModified f-1 qty=Some(2.0) px=None",
        "PositionChanged BTCUSDT",
        "AccountState bybit",
        "FundingEvent BTCUSDT -1.25",
        "LOST(panic mid-fold) FillEvent f-1 0.5@101.25",
    ];
    let skip = c.hot.recent.len() - want.len();
    let lines: Vec<&str> = c.hot.recent.iter().skip(skip).map(|l| &**l).collect();
    assert_eq!(lines, want);
    assert_eq!(
        c.cold.recent_notes.len(),
        c.hot.recent.len(),
        "one twin per line: {:?}",
        c.cold.recent_notes
    );
    let twins: Vec<_> = c.cold.recent_notes.iter().skip(skip).collect();
    for (twin, line) in twins.iter().zip(want) {
        let mut said = String::new();
        twin.line.write_to(&mut said, c.hot.engine.registry.sessions());
        assert_eq!(said, line, "{twin:?}");
    }
    assert_eq!(
        twins[0].line,
        RecentLine::Fill { order_client_id: key("f-1"), qty: 0.5, price: 101.25 }
    );
}

/// The ring entry is pinned at 56 bytes (its number, then one line's shape: a modify's key and two `Option<f64>`s are
/// the widest, and the enum's tag sits in an `Option`'s niche): a twin stands for EVERY line, so the widest line's
/// figures set it, never more than one cache line; a twin without an error pays nothing for one, and the words of an
/// error or a note live behind the `Arc` (`RecentLine`). Never raised silently.
#[test]
fn a_twin_is_fifty_six_bytes() {
    assert_eq!(std::mem::size_of::<vike_execution::RecentNoteView>(), 56);
}
