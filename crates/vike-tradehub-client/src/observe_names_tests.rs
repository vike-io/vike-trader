//! The numbered observe form (the module): a snapshot naming every kind of value, written by a [`NamesOut`] over a FRESH
//! node table and read by an [`ObserveReceiver`] into the reader's one table, through each session form, against the very
//! `CoreSnapshotWire` its words give; what each frame declares and when; and every violation that ends the link.

use std::sync::Arc;

use serde::Deserialize;
use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
use vike_model::accounts::account_keys::{AccountLabel, AccountNamed};
use vike_model::orders::client_id::{OrderClientIdAccountCode, with_order_table};
use vike_model::{ArmingBlock, Asset};
use vike_order_sessions::OrderSessions;

use super::*;
use crate::observe_patch;
use crate::observe_stream::{ObserveReceiver, Received};
use crate::proto::{Response, SnapshotPatchWire};
use crate::test_support::observe_frame::full_wire_snapshot;
use crate::wire::{
    ArmingNotRunningViewWire, BalanceWithheldWire, ContractValueWire, HubIdentityWire,
    OrderEmulationStopViewWire, OrderEmulationViewWire, OrderPegViewWire, OrderReleaseViewWire,
    PositionViewWire, PriceLinkDownWire, QuoteRateViewWire, ReconcileAlertViewWire,
    TradeLinkDownWire, VenueLinkDownWire,
};

/// The process every writer here speaks for.
const PROCESS: u32 = 0x5eed;

/// A snapshot naming every kind of value the numbered form numbers, each order id a key of `sessions` (a node's own
/// table): one of our ids (a session row), an arm id, foreign ids; a venue and an account this build cannot name; our
/// words known and unknown; the decision-0270 code; and the twinned texts, said by their twins and not.
fn rich(sessions: &OrderSessions) -> CoreSnapshotWire {
    let key = |text: &str| sessions.parse(text);
    assert!(key("deadbeef17").is_ours() && key("deadbeefa42").is_ours(), "a session row each");
    let mut wire = full_wire_snapshot();
    wire.orders[0].order_client_id = key("deadbeef17");
    wire.orders[0].account = Some(AccountLabel::parse("ALT").expect("a label"));
    wire.orders[0].status = "SOMETHING_NEWER".into();
    wire.orders[0].data_delay = Some("delayed".into());
    wire.orders[0].release = Some(OrderReleaseViewWire {
        at: 1_700_000_000_000,
        price: None,
        symbol: Some("ETHUSDT".into()),
    });
    let mut second = wire.orders[0].clone();
    second.order_client_id = key("c-1");
    second.account = None;
    second.status = "ACCEPTED".into();
    second.release = None;
    wire.orders.push(second);
    wire.held_exits[0].order_client_id = key("c-2");
    wire.held_exits[0].parent_order_id = Some(key("deadbeef17"));
    wire.held_exits[0].order_type = vike_model::OrderType::Unrecognized("iceberg_plus".into());
    wire.held_exits[0].release_venue = Some("bybit".into());
    wire.held_exits[0].account = Some(AccountLabel::parse("ALT").expect("a label"));
    // A twin of each event shape: a fill's figures, a position's symbol, an account's venue (one this build lacks, one
    // it knows), a salvaged fill's kind on `lost`, and a kind a newer node wrote.
    let twin = |sequence: u64| crate::wire::RecentNoteWire { sequence, ..Default::default() };
    let fill = crate::wire::RecentNoteWire {
        kind: Some(vike_model::events::EventKind::Fill.into()),
        order_client_id: Some(key("c-1")),
        qty: Some(0.5),
        price: Some(101.25),
        ..twin(6)
    };
    wire.recent_notes = Some(vec![
        crate::wire::RecentNoteWire {
            order_client_id: Some(key("c-2")),
            ..crate::test_support::observe_frame::recent_note()
        },
        fill.clone(),
        crate::wire::RecentNoteWire {
            kind: Some(vike_model::events::EventKind::PositionChanged.into()),
            symbol: Some("RAIN-NYC".into()),
            ..twin(7)
        },
        crate::wire::RecentNoteWire {
            kind: Some(vike_model::events::EventKind::AccountState.into()),
            venue: Some(vike_model::Named::from_word("kalshi")),
            ..twin(8)
        },
        crate::wire::RecentNoteWire {
            kind: Some(vike_model::events::EventKind::AccountState.into()),
            venue: Some(vike_model::Venue::Bybit.into()),
            ..twin(9)
        },
        crate::wire::RecentNoteWire { sequence: 10, kind: None, lost: fill.kind, ..fill.clone() },
        crate::wire::RecentNoteWire {
            kind: Some(vike_model::Named::from_word("SomeEventFromANewerNode")),
            order_client_id: Some(key("c-1")),
            ..twin(11)
        },
    ]);
    wire.positions.push(PositionViewWire {
        venue: "kalshi".into(),
        symbol: "RAIN-NYC".into(),
        position_side: "LONG".into(),
        mark_source: Some("mark".into()),
        ..wire.positions[0].clone()
    });
    let block = &mut wire.venues[1];
    block.account = Some(AccountLabel::parse("DEMO").expect("a label"));
    block.route_key = Some(AccountNamed::from_word("bybit#DEMO"));
    block.symbols = vec!["BTCUSDT".into(), "ETHUSDT".into()];
    block.tier = Some("someday".into());
    block.contract_values =
        vec![ContractValueWire { symbol: "BTCUSD".into(), kind: "inverse".into(), per_unit: 1.0 }];
    block.quote_rates = vec![QuoteRateViewWire {
        currency: Asset::from_word("JPY").expect("an asset"),
        rate: 0.0067,
        as_of_ms: 1,
        stale: false,
        held: false,
    }];
    block.quote_rates_in = Asset::from_word("USD");
    block.ledger_currency = Asset::from_word("EUR");
    block.account_code = OrderClientIdAccountCode::parse("0Z");
    wire.venues[0].tier = Some("live".into());
    // Each block's status: `Active` on no route, and an account that does not run, with its route and its block.
    wire.venues[0].trading_status =
        Some(vike_model::TradingStatus::active(None, 1_700_000_000_000));
    wire.venues[1].trading_status = Some(vike_model::TradingStatus::caused(
        vike_model::accounts::account_keys::AccountRef::from_word("bybit#DEMO").ok(),
        vike_model::TradingStatusCause::of_arming(ArmingBlock::NoCredentials)
            .expect("a block the account does not run under"),
        1_700_000_000_000,
    ));
    // The group notes: a group refused whole with a leg of ours among foreign ones, and a held leg.
    let notes = wire.group_notes.get_or_insert_default();
    notes[0].legs.push("deadbeef17".into());
    notes.push(vike_model::OrderGroupNote {
        sequence: 4,
        group: vike_model::OrderGroupKind::OrderList,
        verdict: vike_model::OrderGroupVerdict::LegHeld,
        venue: vike_model::Venue::Binance,
        legs: vec!["deadbeef17".into()],
    });
    wire.primary_currency = Asset::from_word("EUR");
    // The fault as it travels (an id this build's table lacks reads `error #7`).
    wire.error = Some(said(7, None));
    let not_running = |error: Option<vike_errors::KeptError>, block: Option<ArmingBlock>| {
        ArmingNotRunningViewWire {
            venue: "bybit".into(),
            account: Some(AccountLabel::parse("ALT").expect("a label")),
            route_key: AccountNamed::from_word("bybit#ALT"),
            tier: Some("demo".into()),
            block_word: block,
            error,
            detail_error: None,
        }
    };
    wire.not_running = vec![
        not_running(None, Some(ArmingBlock::AccountInactive)),
        not_running(
            Some(said(8, Some("FX market closed: login at Sunday 22:00"))),
            Some(ArmingBlock::FxMarketClosed),
        ),
        not_running(Some(said(9, None)), None),
    ];
    wire.key_changed =
        vec![AccountNamed::from_word("bybit#ALT"), AccountNamed::from_word("kalshi#X")];
    wire.venue_path_up = vec![AccountNamed::from_word("binance")];
    wire.balance_withheld = vec![BalanceWithheldWire {
        route_key: AccountNamed::from_word("bybit#DEMO"),
        says: Some(said(10, None)),
    }];
    wire.venue_link_down = vec![VenueLinkDownWire {
        route_key: AccountNamed::from_word("binance"),
        failed_restarts: 1,
        retry_in_ms: 0,
        no_adapter: false,
        why_says: Some(said(11, Some("the stream ended"))),
        effect_says: None,
    }];
    wire.trade_link_down = vec![TradeLinkDownWire {
        route_key: AccountNamed::from_word("bybit#DEMO"),
        down_ms: 5,
        closed: false,
        why_says: None,
    }];
    wire.price_link_down =
        vec![PriceLinkDownWire { venue: "bybit".into(), down_ms: 9, of: 2, why_says: None }];
    wire.reconcile = vec![ReconcileAlertViewWire {
        id: 11,
        account: AccountNamed::from_word("bybit#DEMO"),
        kind: "a_kind_from_later".into(),
        proposed_event_count: 1,
        detail_says: Some(said(12, Some("a fill nobody saw"))),
    }];
    wire.core_held_stops = vec![OrderEmulationStopViewWire {
        arm_id: key("deadbeefa42"),
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        account: AccountNamed::from_word("binance"),
        side: -1,
        qty: 0.5,
        trigger_price: 50_000.0,
        held: false,
        rearms: 0,
        order_client_id: Some(key("op-1")),
    }];
    wire.emulated_orders = vec![OrderEmulationViewWire {
        id: key("chase-1"),
        venue: "binance".into(),
        account: None,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        kind: "chase".into(),
        reduce_only: false,
        trigger: None,
        price: None,
        trail: None,
        peg: Some(OrderPegViewWire { anchor: "mid".into(), offset: 0.5 }),
        display_quantity: None,
        filled: 0.0,
        average_price: 0.0,
        child: Some(key("c-1")),
        waiting_says: Some(said(13, None)),
        rearms: 0,
        held: false,
        order_client_id: None,
        mount: None,
    }];
    wire.identity = Some(HubIdentityWire {
        name: "the build runner".into(),
        strategy: "spread_maker".into(),
        params: "qty=1".into(),
        live: true,
        build: "test-build".into(),
        advertise_addr: String::new(),
        priced_venues: Some(vec!["binance".into(), "kalshi".into()]),
    });
    wire
}

/// `wire`, its keys of `sessions`, as a reader of its WORDS decodes it: framed in the node's table, read into the
/// reader's.
fn by_words(wire: &CoreSnapshotWire, sessions: &Arc<OrderSessions>) -> CoreSnapshotWire {
    let tree = with_order_table(sessions, || serde_json::to_value(wire)).expect("a tree");
    with_order_table(&crate::observe_decode::reader_sessions(), || {
        CoreSnapshotWire::deserialize(&tree)
    })
    .expect("the words decode")
}

/// The frame a numbered writer sends for `wire` (the whole tree, or the diff on `sent` as frame `frame - 1`), its
/// declaration inside it when one is due.
fn frames(
    out: &mut NamesOut,
    sessions: &Arc<OrderSessions>,
    frame: u64,
    sent: Option<&CoreSnapshotWire>,
    wire: &CoreSnapshotWire,
) -> Vec<Response> {
    let (patch, names) = out.write(sessions, || match sent {
        None => observe_patch::whole(wire),
        Some(sent) => observe_patch::diff_snapshots(sent, wire)
            .map(|patch| patch.unwrap_or_else(|| serde_json::json!({}))),
    });
    vec![Response::SnapshotPatch(Box::new(SnapshotPatchWire {
        frame,
        base: sent.map(|_| frame - 1),
        patch: patch.expect("a tree"),
        names: names.map(Box::new),
    }))]
}

/// The declaration the patch among `frames` carries.
fn names_of(frames: &[Response]) -> Option<&ObserveNamesWire> {
    frames.iter().find_map(|frame| match frame {
        Response::SnapshotPatch(patch) => patch.names.as_deref(),
        _ => None,
    })
}

/// Each of `frames` through `codec` and into `receiver`; what the last gave.
fn receive(receiver: &mut ObserveReceiver, frames: Vec<Response>, codec: BodyCodec) -> Received {
    let mut last = Received::Nothing;
    for frame in frames {
        let body = encode_frame(codec, &frame).expect("encodes")[4..].to_vec();
        last = receiver.receive(decode_body(&body).expect("decodes"));
    }
    last
}

/// The tree of the patch among `frames`.
fn patch_of(frames: &[Response]) -> &serde_json::Value {
    frames
        .iter()
        .find_map(|frame| match frame {
            Response::SnapshotPatch(patch) => Some(&patch.patch),
            _ => None,
        })
        .expect("a patch frame")
}

/// **A numbered stream reads back to the very snapshot its words give, in each session form**, every key translated
/// out of the node's table into the reader's: the whole frame, then a patch that adds a symbol, an order and a venue
/// no frame named before. The tree carries numbers where the words were (a venue its code, a word its number, an
/// account a pair, a key the lease's five numbers), a venue and an account this build cannot name as their words, and
/// the twinned texts their twins say are not in it.
#[test]
fn a_numbered_stream_reads_back_to_the_very_snapshot_its_words_give() {
    let sessions = Arc::new(OrderSessions::new());
    let first = rich(&sessions);
    let mut later = first.clone();
    later.sequence += 1;
    later.symbol = "SOLUSDT".into();
    let mut third = later.orders[1].clone();
    third.order_client_id = sessions.parse("c-3");
    third.venue = "okx".into();
    later.orders.push(third);
    for codec in [BodyCodec::Json, BodyCodec::Msgpack] {
        let mut out = NamesOut::new(PROCESS, Arc::default());
        let mut receiver = ObserveReceiver::default();
        let whole = frames(&mut out, &sessions, 1, None, &first);
        let tree = patch_of(&whole).clone();
        assert_eq!(tree["venue"], 1, "binance is its code");
        assert!(tree["symbol"].is_u64(), "a word is its number: {}", tree["symbol"]);
        assert!(tree["orders"][0]["status"].is_u64(), "an unknown status too");
        assert_eq!(tree["orders"][0]["order_client_id"].as_array().map(Vec::len), Some(5));
        assert_eq!(tree["orders"][1]["order_client_id"], "c-1", "a foreign id is its text");
        assert_eq!(
            tree["venues"][0]["route_key"],
            serde_json::json!([1, 0]),
            "the default account"
        );
        assert_eq!(tree["venues"][1]["account_code"], 35, "the code's base36 value");
        assert_eq!(
            tree["positions"][1]["venue"], "kalshi",
            "a venue this build lacks stays its word"
        );
        assert_eq!(tree["key_changed"][1], "kalshi#X", "an account it cannot name too");
        assert!(tree.get("fault").is_none(), "no fault's words cross, its error alone");
        let twins = &tree["recent_notes"];
        assert!(twins[1]["kind"].is_u64(), "a kind is its word's number: {twins}");
        assert!(twins[2]["symbol"].is_u64(), "a position's symbol is its number: {twins}");
        assert_eq!(twins[3]["venue"], "kalshi", "a venue this build lacks stays its word");
        assert_eq!(twins[4]["venue"], 2, "bybit is its code");
        assert!(twins[5]["lost"].is_u64(), "a salvaged kind is its word's number: {twins}");
        assert!(twins[5].get("kind").is_none(), "and never a `kind`: {twins}");
        assert!(
            twins[6]["kind"].is_u64(),
            "a newer node's kind is kept, declared as its word: {twins}"
        );
        assert!(tree["not_running"][0].get("reason").is_none(), "no reason's words cross");
        assert!(tree["not_running"][0]["block_word"].is_u64(), "a block is its key's number");
        assert!(tree["not_running"][1]["error"]["id"].is_u64(), "the FX login's twin: {tree}");
        // Protocol 9: a status and a group note carry no word of ours.
        let status = &tree["venues"][1]["trading_status"];
        assert_eq!(status["route"][0], 2, "a status's route is its account's numbers: {status}");
        assert!(status["route"][1].is_u64() && status["state"].is_u64(), "{status}");
        assert_eq!(status["cause"], 12, "the cause is its place: {status}");
        assert_eq!(status["not_running"], 0, "and so is why the account does not run: {status}");
        assert!(status["block"].is_u64(), "an arming's block is its key's number: {status}");
        let active = &tree["venues"][0]["trading_status"];
        assert!(active.get("cause").is_none() && active.get("route").is_none(), "{active}");
        let notes = &tree["group_notes"];
        assert_eq!(notes[0]["group"], 0, "a bracket: {notes}");
        assert_eq!(notes[0]["verdict"], 0, "refused whole: {notes}");
        assert_eq!(notes[0]["refusal"][0], 6, "its refusal's place, then its params: {notes}");
        assert_eq!(notes[0]["venue"], 6, "ig is its code: {notes}");
        assert_eq!(notes[0]["legs"][0], "e1", "a foreign leg is its text: {notes}");
        assert_eq!(
            notes[0]["legs"][3].as_array().map(Vec::len),
            Some(5),
            "a leg of ours is its key: {notes}"
        );
        assert_eq!(notes[1]["group"], 1, "an order list: {notes}");
        assert_eq!(notes[1]["verdict"], 1, "a held leg: {notes}");
        assert!(notes[1].get("refusal").is_none(), "which names no refusal: {notes}");
        let Received::Snapshot(read) = receive(&mut receiver, whole, codec) else {
            panic!("{codec:?}: the whole frame rebuilt no state")
        };
        assert_eq!(*read, by_words(&first, &sessions), "{codec:?}: the whole frame");
        let patch = frames(&mut out, &sessions, 2, Some(&first), &later);
        let Received::Snapshot(read) = receive(&mut receiver, patch, codec) else {
            panic!("{codec:?}: the patch rebuilt no state")
        };
        assert_eq!(*read, by_words(&later, &sessions), "{codec:?}: the patch");
    }
}

/// **Each name is declared once, in the first frame that uses it, and only the whole frame says the process.** The
/// whole frame declares every venue, word, row and foreign id it names; the same state again declares nothing; a later
/// state declares only what is new, with no process. A frame stripped of its declaration is never read.
#[test]
fn each_name_is_declared_once_and_before_its_first_use() {
    let sessions = Arc::new(OrderSessions::new());
    let first = rich(&sessions);
    let mut out = NamesOut::new(PROCESS, Arc::default());
    let whole = frames(&mut out, &sessions, 1, None, &first);
    let Some(names) = names_of(&whole) else {
        panic!("the first frame carries its declaration: {whole:?}")
    };
    assert_eq!(names.process, Some(PROCESS));
    let words: Vec<&str> = names.words.iter().map(|(_, word)| word.as_str()).collect();
    for word in [
        "BTCUSDT",
        "ETHUSDT",
        "SOMETHING_NEWER",
        "ACCEPTED",
        "reducing",
        "account_inactive",
        "ALT",
        "DEMO",
        "JPY",
        "EUR",
        "1m",
        "RAIN-NYC",
        "FillEvent",
    ] {
        assert_eq!(words.iter().filter(|w| **w == word).count(), 1, "{word} once in {words:?}");
    }
    let venues: Vec<u8> = names.venues.iter().map(|(code, _)| *code).collect();
    assert!(venues.contains(&1) && venues.contains(&2), "binance and bybit: {venues:?}");
    assert!(!names.orders.rows.is_empty(), "our ids' session rows: {:?}", names.orders);
    assert!(
        names.orders.foreign.is_empty(),
        "a foreign id crosses as its text: {:?}",
        names.orders
    );

    let again = frames(&mut out, &sessions, 2, Some(&first), &first);
    assert!(names_of(&again).is_none(), "the same state declares nothing: {again:?}");
    let mut later = first.clone();
    later.symbol = "SOLUSDT".into();
    let next = frames(&mut out, &sessions, 3, Some(&first), &later);
    let Some(names) = names_of(&next) else {
        panic!("a new word is declared in its frame: {next:?}")
    };
    assert_eq!(names.process, None, "a later patch says no process");
    assert_eq!(names.words.len(), 1, "only the new word: {names:?}");
    assert_eq!(names.words[0].1, "SOLUSDT");
    assert!(names.venues.is_empty() && names.orders.is_empty(), "{names:?}");

    // A reader that was never told the names: the tree alone is not words, and is never read as them (protocol 6: a
    // whole frame without its declaration is a violation, never a frame of words).
    let mut untold = ObserveReceiver::default();
    let mut alone = whole;
    if let Some(Response::SnapshotPatch(patch)) = alone.first_mut() {
        patch.names = None;
    }
    assert!(
        matches!(receive(&mut untold, alone, BodyCodec::Json), Received::Violation(_)),
        "a whole frame without its declaration"
    );
    // ...and a later declaration with no process before it is a violation.
    assert!(
        matches!(
            receive(&mut ObserveReceiver::default(), next, BodyCodec::Json),
            Received::Violation(_)
        ),
        "a declaration before the process ends the link"
    );
}

/// **A number never declared and a declaration of another process each end the link**, as does a declared word past the
/// bound or numbered 0. A word number a lenient field reads, and an order key whose row
/// was never declared, are violations too, never a silently dropped value.
#[test]
fn a_number_never_declared_or_another_process_ends_the_link() {
    let sessions = Arc::new(OrderSessions::new());
    let first = rich(&sessions);
    let told = || {
        let mut out = NamesOut::new(PROCESS, Arc::default());
        let whole = frames(&mut out, &sessions, 1, None, &first);
        let mut receiver = ObserveReceiver::default();
        assert!(matches!(receive(&mut receiver, whole, BodyCodec::Json), Received::Snapshot(_)));
        receiver
    };
    let patched_naming = |patch: serde_json::Value, names: Option<ObserveNamesWire>| {
        vec![Response::SnapshotPatch(Box::new(SnapshotPatchWire {
            frame: 2,
            base: Some(1),
            patch,
            names: names.map(Box::new),
        }))]
    };
    let patched = |patch| patched_naming(patch, None);
    let violation = |receiver: &mut ObserveReceiver, frames: Vec<Response>| {
        matches!(receive(receiver, frames, BodyCodec::Json), Received::Violation(_))
    };
    let set = |field: serde_json::Value| serde_json::json!({ "fields": field });
    assert!(
        violation(&mut told(), patched(set(serde_json::json!({"symbol": {"value": 99_999}})))),
        "an undeclared word"
    );
    assert!(
        violation(&mut told(), patched(set(serde_json::json!({"venue": {"value": 7}})))),
        "an undeclared venue code"
    );
    let lenient = set(serde_json::json!({
        "venues": {"keep": 2, "edits": {"0": {"fields": {"tier": {"value": 99_999}}}}}
    }));
    assert!(violation(&mut told(), patched(lenient)), "a lenient field's word");
    let key = set(serde_json::json!({
        "orders": {"keep": 2, "edits": {"0": {"fields": {"order_client_id": {"value": [77, 1, 0, 0, 0]}}}}}
    }));
    assert!(violation(&mut told(), patched(key)), "an undeclared order row");
    // Four numbers or six are no key at all: the frame does not read (a resync), before any row is asked for.
    for numbers in [serde_json::json!([77, 1, 0, 0]), serde_json::json!([77, 1, 0, 0, 0, 0])] {
        let key = set(serde_json::json!({
            "orders": {"keep": 2, "edits": {"0": {"fields": {"order_client_id": {"value": numbers}}}}}
        }));
        let read = receive(&mut told(), patched(key), BodyCodec::Json);
        assert!(matches!(read, Received::Resync), "{numbers}: a key's shape");
    }
    let other = ObserveNamesWire {
        process: Some(PROCESS + 1),
        venues: Vec::new(),
        words: Vec::new(),
        orders: Default::default(),
    };
    assert!(
        violation(&mut told(), patched_naming(serde_json::json!({}), Some(other))),
        "another process's declaration"
    );
    let declared = |words: Vec<(u32, String)>| {
        let mut names = NamesIn::default();
        names.take(ObserveNamesWire {
            process: Some(PROCESS),
            venues: Vec::new(),
            words,
            orders: Default::default(),
        })
    };
    assert!(declared(vec![(0, "x".into())]).is_err(), "a word numbered 0");
    assert!(
        declared(vec![(1, "x".repeat(MAX_DECLARED_WORD_BYTES + 1))]).is_err(),
        "a word past the bound"
    );
    assert!(declared(vec![(u32::MAX, "x".into())]).is_err(), "a number past the bound");
    assert!(declared(vec![(1, "x".into())]).is_ok());
}

/// **A writer that forgets declares its next whole frame whole again** (a resync): a FRESH reader told only that frame
/// reads it, and its declaration says the process and names every entry the first one did.
#[test]
fn a_resync_declares_every_name_its_whole_frame_uses_again() {
    let sessions = Arc::new(OrderSessions::new());
    let first = rich(&sessions);
    let mut out = NamesOut::new(PROCESS, Arc::default());
    let before = frames(&mut out, &sessions, 1, None, &first);
    out.forget();
    let after = frames(&mut out, &sessions, 2, None, &first);
    let names = |frames: &[Response]| names_of(frames).cloned().expect("a declaration");
    assert_eq!(names(&after), names(&before), "every entry again, with the same numbers");
    let mut fresh = ObserveReceiver::default();
    let Received::Snapshot(read) = receive(&mut fresh, after, BodyCodec::Msgpack) else {
        panic!("a fresh reader told the resync's declaration rebuilt no state")
    };
    assert_eq!(*read, by_words(&first, &sessions));
}

/// **Outside a numbered scope every field writes its words**: the whole tree is the snapshot's own, byte for byte, and
/// the numbered codecs read a frame of words as the plain ones do.
#[test]
fn outside_a_numbered_scope_the_tree_is_the_words() {
    let sessions = Arc::new(OrderSessions::new());
    let wire = rich(&sessions);
    let plain = with_order_table(&sessions, || serde_json::to_value(&wire)).expect("a tree");
    let whole = with_order_table(&sessions, || observe_patch::whole(&wire)).expect("a tree");
    assert_eq!(whole, plain);
    assert_eq!(plain["trading_state"], "Reducing", "our words are words at an edge");
    assert_eq!(plain["venues"][1]["route_key"], "bybit#DEMO");
    // The two rows protocol 9 numbers on the wire are still the model types' words at an edge.
    assert_eq!(
        plain["venues"][1]["trading_status"],
        serde_json::json!({
            "route": "bybit#DEMO",
            "state": "Halted",
            "cause": {"AccountNotRunning": {"Arming": "no_credentials"}},
            "since_ms": 1_700_000_000_000_i64,
        })
    );
    assert_eq!(
        plain["group_notes"][1],
        serde_json::json!({
            "sequence": 4,
            "group": "OrderList",
            "verdict": "LegHeld",
            "venue": "binance",
            "legs": ["deadbeef17"],
        })
    );
    assert!(!writing() && !reading());
}

/// **A self-contained reply reads back by itself** (`Response::SnapshotFrame`, `Response::StrategyStatus`, protocol 6's
/// one-shot reads): a snapshot and a strategy status, each with its own names and no connection, read by a fresh reader
/// to the very value its words give, every identity and word a number the reply declares; a refused mount's params stay
/// empty beside its error, and a reply whose names do not cover its tree is never read.
#[test]
fn a_numbered_reply_reads_back_by_itself() {
    let sessions = Arc::new(OrderSessions::new());
    let wire = rich(&sessions);
    let reply = with_order_table(&sessions, || {
        serde_json::to_value(Response::SnapshotFrame(Box::new(wire.clone())))
    })
    .expect("a tree");
    assert!(reply["SnapshotFrame"]["frame"]["symbol"].is_u64(), "a word is its number");
    let back: Response = serde_json::from_value(reply.clone()).expect("read back");
    assert_eq!(back, Response::SnapshotFrame(Box::new(by_words(&wire, &sessions))));
    let mut uncovered = reply;
    uncovered["SnapshotFrame"]["names"]["words"] = serde_json::json!([]);
    assert!(
        serde_json::from_value::<Response>(uncovered).is_err(),
        "a tree its names do not cover"
    );

    let mut status = crate::test_support::strategy_node::canned_status();
    status.mounts[0].error = Some(said(7, None));
    status.mounts[0].params = String::new();
    let tree =
        serde_json::to_value(Response::StrategyStatus(Box::new(status.clone()))).expect("a tree");
    let mount = &tree["StrategyStatus"]["status"]["mounts"][0];
    assert!(
        mount.get("params").is_none(),
        "a refused mount's params are empty, its error says why: {tree}"
    );
    assert!(
        tree["StrategyStatus"]["status"]["identity"]["strategy"].is_u64(),
        "a word is its number"
    );
    let back: Response = serde_json::from_value(tree).expect("read back");
    assert_eq!(back, Response::StrategyStatus(Box::new(status)));
}

/// A twin under the made-up id `id`, its words a `Text` param when it has any.
fn said(id: u64, words: Option<&str>) -> vike_errors::KeptError {
    let id = vike_errors::ErrorId(id);
    match words {
        Some(words) => {
            vike_errors::ErrorCode::of(id, [vike_errors::ParamValue::text(words)]).into()
        }
        None => vike_errors::ErrorCode::of(id, []).into(),
    }
}

/// One state of the reader's measurement node: `orders` orders over 16 symbols (a third filled, one more every fifth
/// step), 16 series of 300 closed bars and a forming one that moves each step.
fn measured_state(sessions: &OrderSessions, step: u64, orders: usize) -> CoreSnapshotWire {
    let template = full_wire_snapshot();
    let mut wire = template.clone();
    wire.sequence = step;
    wire.error = None;
    wire.orders = (0..orders + step as usize / 5)
        .map(|n| crate::wire::OrderViewWire {
            order_client_id: sessions.parse(&format!("order-{n}")),
            symbol: format!("SYMBOL{}USDT", n % 16).as_str().into(),
            status: if n % 3 == 0 { "FILLED" } else { "ACCEPTED" }.into(),
            venue_order_id: Some(format!("venue-{n}").into()),
            ..template.orders[0].clone()
        })
        .collect();
    wire.held_exits = Vec::new();
    wire.recent_notes = None;
    let series = &template.bars[0];
    wire.bars = (0..16)
        .map(|s| crate::wire::BarSeriesWire {
            symbol: format!("SYMBOL{s}USDT").as_str().into(),
            closed: (0..300)
                .map(|i| crate::wire::BarWire { timestamp: i * 60_000, ..series.closed[0].clone() })
                .collect(),
            forming: series
                .forming
                .clone()
                .map(|bar| crate::wire::BarWire { c: bar.c + step as f64 * 0.5, ..bar }),
            ..series.clone()
        })
        .collect();
    wire
}

/// **The reader's cost** (a lane's, `--release --ignored --nocapture`): 201 states framed as the msgpack stream (a whole
/// frame, then 200 patches, in numbers: protocol 6's one form; PR 4 measured the words beside them), each read by a
/// fresh `ObserveReceiver` as the handle reads it (`decode_response`, then the patch applied and the whole state decoded
/// into a `CoreSnapshotWire`). Each frame's best of five passes; the whole frame alone, the median patch frame, and the
/// bytes.
#[test]
#[ignore = "a measurement: run on a lane with --release --ignored --nocapture"]
fn measure_reader_words_against_numbers() {
    use std::time::{Duration, Instant};
    for orders in [100usize, 500, 2_000] {
        let sessions = Arc::new(OrderSessions::new());
        let states: Vec<CoreSnapshotWire> =
            (0..201).map(|step| measured_state(&sessions, step, orders)).collect();
        let patch_of = |n: usize| -> serde_json::Result<serde_json::Value> {
            match n {
                0 => observe_patch::whole(&states[0]),
                _ => observe_patch::diff_snapshots(&states[n - 1], &states[n])
                    .map(|patch| patch.unwrap_or_else(|| serde_json::json!({}))),
            }
        };
        let body = |n: usize, patch: serde_json::Value, names: Option<ObserveNamesWire>| {
            let frame = Response::SnapshotPatch(Box::new(SnapshotPatchWire {
                frame: n as u64 + 1,
                base: (n > 0).then_some(n as u64),
                patch,
                names: names.map(Box::new),
            }));
            encode_frame(BodyCodec::Msgpack, &frame).expect("encodes")[4..].to_vec()
        };
        let mut out = NamesOut::new(PROCESS, Arc::default());
        let numbers: Vec<Vec<u8>> = (0..states.len())
            .map(|n| {
                let (patch, names) = out.write(&sessions, || patch_of(n));
                body(n, patch.expect("a tree"), names)
            })
            .collect();
        let median = |mut runs: Vec<Duration>| {
            runs.sort();
            runs[runs.len() / 2].as_secs_f64() * 1e6
        };
        println!(
            "reader, msgpack: {orders}+ orders, 16 series x 300 bars; µs (whole frame, median patch frame), bytes"
        );
        // Each frame's best of five passes, the two forms taking turns: a busy box's spike lands in one pass, not a form.
        let forms = [("numbers", &numbers)];
        let mut best: [Vec<Duration>; 1] = Default::default();
        for _ in 0..5 {
            for ((form, frames), best) in forms.iter().zip(&mut best) {
                let mut receiver = ObserveReceiver::default();
                let runs = frames.iter().map(|frame| {
                    let started = Instant::now();
                    let response =
                        crate::observe_stream::decode_response(frame, BodyCodec::Msgpack)
                            .expect("decodes");
                    assert!(matches!(receiver.receive(response), Received::Snapshot(_)), "{form}");
                    started.elapsed()
                });
                *best = if best.is_empty() {
                    runs.collect()
                } else {
                    best.iter().zip(runs).map(|(was, now)| (*was).min(now)).collect()
                };
            }
        }
        for ((form, frames), mut runs) in forms.into_iter().zip(best) {
            let whole = runs.remove(0).as_secs_f64() * 1e6;
            let bytes: usize = frames[1..].iter().map(Vec::len).sum::<usize>() / (frames.len() - 1);
            println!(
                "{form:<8} | whole {whole:>9.1} µs ({:>8} B) | patch {:>9.1} µs ({bytes:>6} B mean)",
                frames[0].len(),
                median(runs)
            );
        }
    }
}
