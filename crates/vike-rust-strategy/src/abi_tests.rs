use super::*;
use vike_order_sessions::OrderSessions;

/// The two types a strategy file reads in place (`ABI_VERSION` 14) are what [`layout`] hashes: `Bar` 104
/// bytes and `TradeClosedRow` 120, both 8-aligned, every field at an ascending offset in declaration order
/// (`repr(C)`), so a reorder or a new field moves the hash and refuses a stale file at load. The hash is
/// not 0, the answer a file's export gives after a caught panic.
#[test]
fn the_in_place_layouts_are_what_layout_hashes() {
    use std::mem::{align_of, offset_of, size_of};
    use vike_marketdata::Bar;
    use vike_model::TradeClosedRow;
    // 56: six eight-byte fields and the symbol, an `Option<vike_marketdata::Symbol>`, one pointer (104 with the
    // `funding`, `bid` and `ask` sdk-15 removed).
    assert_eq!((size_of::<Bar>(), align_of::<Bar>()), (56, 8));
    // 120: the symbol is a `Symbol` and the tag a `CompactString`, one pointer and 24 bytes (136 with two `String`s).
    assert_eq!((size_of::<TradeClosedRow>(), align_of::<TradeClosedRow>()), (120, 8));
    let bar = [
        offset_of!(Bar, timestamp),
        offset_of!(Bar, open),
        offset_of!(Bar, high),
        offset_of!(Bar, low),
        offset_of!(Bar, close),
        offset_of!(Bar, volume),
        offset_of!(Bar, symbol),
    ];
    let row = [
        offset_of!(TradeClosedRow, symbol),
        offset_of!(TradeClosedRow, tag),
        offset_of!(TradeClosedRow, side),
        offset_of!(TradeClosedRow, entry_timestamp),
        offset_of!(TradeClosedRow, entry_bar),
        offset_of!(TradeClosedRow, entry_price),
        offset_of!(TradeClosedRow, exit_timestamp),
        offset_of!(TradeClosedRow, exit_bar),
        offset_of!(TradeClosedRow, exit_price),
        offset_of!(TradeClosedRow, qty),
        offset_of!(TradeClosedRow, pnl),
        offset_of!(TradeClosedRow, commission),
        offset_of!(TradeClosedRow, net),
    ];
    assert!(bar.is_sorted() && bar[0] == 0, "Bar's fields in declaration order: {bar:?}");
    assert!(
        row.is_sorted() && row[0] == 0,
        "TradeClosedRow's fields in declaration order: {row:?}"
    );
    // `ABI_VERSION` 15: the tick hooks lend the host's own tick, so the two tick types are `repr(C)` too.
    use vike_marketdata::{TickQuote, TickTrade};
    let quote = [
        offset_of!(TickQuote, timestamp),
        offset_of!(TickQuote, local_timestamp),
        offset_of!(TickQuote, bid),
        offset_of!(TickQuote, ask),
        offset_of!(TickQuote, bid_size),
        offset_of!(TickQuote, ask_size),
        offset_of!(TickQuote, symbol),
    ];
    let trade = [
        offset_of!(TickTrade, timestamp),
        offset_of!(TickTrade, local_timestamp),
        offset_of!(TickTrade, price),
        offset_of!(TickTrade, size),
        offset_of!(TickTrade, is_buyer_maker),
        offset_of!(TickTrade, symbol),
    ];
    assert!(
        quote.is_sorted() && quote[0] == 0,
        "TickQuote's fields in declaration order: {quote:?}"
    );
    // `ABI_VERSION` 21: `on_tick_mark` lends the host's own mark: its symbol a `Symbol` (one pointer), its two numbers.
    use vike_model::TickMark;
    assert_eq!((size_of::<TickMark>(), align_of::<TickMark>()), (24, 8));
    let mark = [
        offset_of!(TickMark, symbol),
        offset_of!(TickMark, price),
        offset_of!(TickMark, timestamp),
    ];
    assert_eq!(mark, [0, 8, 16], "TickMark's fields in declaration order");
    // The research study file's by-value boundary (`crate::study`): a pointer and a word each, so a field
    // added, removed or reordered moves the layout the study loader checks.
    use crate::study::{BytesAbi, SinkAbi, StudyHostAbi};
    let word = size_of::<usize>();
    for (name, size, align, offsets) in [
        (
            "BytesAbi",
            size_of::<BytesAbi>(),
            align_of::<BytesAbi>(),
            [offset_of!(BytesAbi, ptr), offset_of!(BytesAbi, len)],
        ),
        (
            "SinkAbi",
            size_of::<SinkAbi>(),
            align_of::<SinkAbi>(),
            [offset_of!(SinkAbi, sink), offset_of!(SinkAbi, write)],
        ),
        (
            "StudyHostAbi",
            size_of::<StudyHostAbi>(),
            align_of::<StudyHostAbi>(),
            [offset_of!(StudyHostAbi, host), offset_of!(StudyHostAbi, call)],
        ),
    ] {
        assert_eq!((size, align, offsets), (2 * word, word, [0, word]), "{name}");
    }
    assert!(
        trade.is_sorted() && trade[0] == 0,
        "TickTrade's fields in declaration order: {trade:?}"
    );
    // `ABI_VERSION` 15: the rows a file lends to `place_group`, `repr(C)` in declaration order.
    let leg = [
        offset_of!(OrderListLegAbi, label),
        offset_of!(OrderListLegAbi, side),
        offset_of!(OrderListLegAbi, qty),
        offset_of!(OrderListLegAbi, order_type),
        offset_of!(OrderListLegAbi, price),
        offset_of!(OrderListLegAbi, trigger_price),
        offset_of!(OrderListLegAbi, trail),
        offset_of!(OrderListLegAbi, reduce_only),
        offset_of!(OrderListLegAbi, time_in_force),
        offset_of!(OrderListLegAbi, parent),
        offset_of!(OrderListLegAbi, contingency),
        offset_of!(OrderListLegAbi, linked),
    ];
    assert!(
        leg.is_sorted() && leg[0] == 0,
        "OrderListLegAbi's fields in declaration order: {leg:?}"
    );
    // 136: no kind's word crosses since `ABI_VERSION` 21 (152 with `order_type_word`).
    assert_eq!((size_of::<OrderListLegAbi>(), align_of::<OrderListLegAbi>()), (136, 8));
    assert_ne!(layout(), 0, "0 is a caught panic's answer");
}

// `abi_version_is_nonzero` used to live here as a `#[test]` asserting `ABI_VERSION > 0`.
// `clippy::assertions_on_constants` (a `-D warnings` merge-gate lint) correctly flags an
// `assert!` whose condition is knowable at compile time — the same claim now lives as a
// `const _: () = assert!(..)` beside `ABI_VERSION`'s own declaration, which is CHECKED ON
// EVERY BUILD rather than only under `cargo test`, so nothing was lost by deleting the test.

// ---- ABI_VERSION 3: the tier-2 mirrors ----

/// Every field of every tier-2 mirror must survive the round trip. One test over all three
/// rather than near-identical ones: the failure they guard against is a field FORGOTTEN
/// in `of` or in `to_*`, and a forgotten field is equally invisible in whichever mirror it
/// sits in. Every value below is distinct and non-default, so a field left at `Default` or
/// copied from its neighbour fails rather than passing on a coincidence. The two tick mirrors
/// went at `ABI_VERSION` 15: the tick hooks lend the host's own tick; the mark's at 21, as the ticks'.
#[test]
fn the_tier_two_mirrors_round_trip_every_field() {
    let f = vike_model::Fill {
        side: -1,
        size: 2.5,
        price: 101.75,
        commission: 0.0625,
        timestamp: 1_700_000_000_006,
        is_maker: true,
        symbol: "SOLUSDT".into(),
        mode: vike_model::FillMode::Close,
        order_strategy_id: vike_model::OrderStrategyId::new(3),
        rebalance_strategy_id: vike_model::OrderStrategyId::new(u64::MAX),
    };
    assert_eq!(FillAbi::of(&f).to_fill(), Some(f.clone()));
    // `ABI_VERSION` 18: no order of the strategy's (a liquidation) and no rebalance cross as 0 and read back `None`
    let orphan =
        vike_model::Fill { order_strategy_id: None, rebalance_strategy_id: None, ..f.clone() };
    assert_eq!(FillAbi::of(&orphan).to_fill(), Some(orphan), "no order stays no order");
    // every mode crosses as itself, and a code this side does not know delivers nothing (the hook's `BadParams`)
    use vike_model::FillMode::{Close, NextOpen, Tick, Venue};
    for mode in [NextOpen, Close, Tick, Venue] {
        let crossed = FillAbi::of(&vike_model::Fill { mode, ..f.clone() }).to_fill();
        assert_eq!(crossed.map(|f| f.mode), Some(mode));
    }
    assert_eq!(
        FillAbi { mode: 4, ..FillAbi::of(&f) }.to_fill(),
        None,
        "an unknown mode is refused"
    );

    let fl = vike_model::FlowToxicity { bid: 0.25, ask: 0.75, timestamp: 1_700_000_000_007 };
    assert_eq!(FlowToxicityAbi::of(fl).to_flow(), fl);
}

/// An EMPTY symbol must come back empty, not as a panic and not as a fabricated value. A fill's
/// `symbol` may be empty, and "" is the documented single-symbol-path value — so this is the
/// ordinary case on those paths, not an edge one. A fill carries the host's handle (`ABI_VERSION` 24), so it
/// crosses as itself; the empty TEXT a string mirror lends is [`read_borrowed_str`]'s zero-length early
/// return, the branch that keeps a null pointer from ever reaching `from_raw_parts`, read here directly.
#[test]
fn an_empty_symbol_crosses_as_empty_rather_than_panicking() {
    let f = vike_model::Fill {
        side: 1,
        size: 1.0,
        price: 2.0,
        commission: 0.0,
        timestamp: 1,
        is_maker: false,
        symbol: Default::default(),
        mode: vike_model::FillMode::Venue,
        order_strategy_id: None,
        rebalance_strategy_id: None,
    };
    assert_eq!(FillAbi::of(&f).to_fill().expect("a known mode").symbol, "");
    assert_eq!(read_borrowed_str(std::ptr::null(), 0, "symbol"), "");
}

/// Both former copies' panic text, byte for byte (`expect`'s `"{msg}: {err:?}"` shape): this side
/// says "borrowed string", the host's `read_str` says "symbol". A valid pair reads back unchanged.
#[test]
fn read_borrowed_str_reads_valid_bytes_and_names_what_it_refused() {
    let s = "BTCUSDT";
    assert_eq!(read_borrowed_str(s.as_ptr(), s.len(), "symbol"), "BTCUSDT");
    let bad = [0xffu8, 0xfe];
    let utf8_err = String::from_utf8(bad.to_vec()).unwrap_err().utf8_error();
    for what in ["borrowed string", "symbol"] {
        let payload = std::panic::catch_unwind(|| read_borrowed_str(bad.as_ptr(), bad.len(), what))
            .expect_err("invalid UTF-8 must panic");
        assert_eq!(
            payload.downcast_ref::<String>().expect("a formatted panic"),
            &format!(
                "strategy file ABI contract violated: {what} bytes are not valid UTF-8: {utf8_err:?}"
            )
        );
    }
}

// ---- ABI_VERSION 3: the integer mappings ----

/// Every `FeedStatus` variant must survive its code, and an unknown code must be REFUSED
/// rather than defaulted — a fabricated `Disconnected` would make a strategy pull quotes that
/// were never in danger.
#[test]
fn every_feed_status_round_trips_and_an_unknown_code_is_refused() {
    for s in [
        vike_model::FeedStatus::Disconnected,
        vike_model::FeedStatus::Stale,
        vike_model::FeedStatus::Live,
    ] {
        assert_eq!(feed_status_from_code(feed_status_code(s)), Some(s));
    }
    assert_eq!(feed_status_from_code(3), None);
    assert_eq!(feed_status_from_code(u32::MAX), None);
}

/// A refusal's error carrying another, a venue, a text, a float and both integers: what crosses an order event and
/// `deny` (`ABI_VERSION` 21).
fn nested_error() -> vike_errors::ErrorCode {
    use vike_errors::{ErrorCode, ErrorId, ParamValue};
    let inner =
        ErrorCode::new(ErrorId(7), &[ParamValue::text("venue said no"), ParamValue::Int(-3)])
            .expect("two params");
    let params = [
        ParamValue::error(inner),
        ParamValue::Venue(vike_model::Venue::Binance.code()),
        ParamValue::float(1.5),
        ParamValue::Uint(u64::MAX),
    ];
    ErrorCode::new(ErrorId(42), &params).expect("four params")
}

/// `event` through the mirror and back, its error lent for the read as the host lends it.
fn crossed(event: &vike_model::OrderEvent) -> Option<vike_model::OrderEvent> {
    let lent = LentError::of(order_event_error(&event.kind).as_ref());
    OrderEventAbi::of(event, &lent).to_order_lifecycle()
}

/// Every `OrderEventKind` variant survives the mirror with its TYPED payload (`ABI_VERSION` 21): its error (a carried
/// one included), every cancel cause by its code, both reject causes and none, the denial
/// by its number; one code per kind. A `Canceled` invented from a code this host does not know would make a live
/// order look dead and free a slot that is still occupied, so an unknown kind is refused
/// ([`an_unknown_lifecycle_kind_refuses_the_whole_event`]).
#[test]
fn every_order_event_kind_round_trips_with_its_typed_payload() {
    use vike_model::OrderEventKind as K;
    use vike_model::events::{CancelCause, RejectCause};
    let error = || vike_errors::NestedError::new(nested_error());
    let halted = vike_model::RefusalOrderDenial::Halted;
    let mut kinds = vec![
        K::Accepted,
        K::Rejected { error: error(), cause: None },
        K::Rejected { error: error(), cause: Some(RejectCause::NothingToReduce) },
        K::Rejected { error: error(), cause: Some(RejectCause::PostOnlyWouldCross) },
        K::Denied { error: error(), denial: halted },
        K::Canceled { cause: CancelCause::Refused, error: Some(error()) },
        K::Expired,
        K::Filled,
        K::ModifyDenied { error: error(), denial: halted },
        K::ModifyRejected { error: error() },
    ];
    let codes: std::collections::HashSet<u32> = kinds.iter().map(order_event_code).collect();
    assert_eq!(codes.len(), 8, "one code per kind");
    kinds.extend(
        (1..=27).map(|code| K::Canceled { cause: CancelCause::of_code(code), error: None }),
    );
    for kind in kinds {
        let id = vike_model::OrderStrategyId::new(3);
        let event =
            vike_model::OrderEvent { order_strategy_id: id, rebalance_strategy_id: None, kind };
        assert_eq!(crossed(&event), Some(event));
    }
}

/// What a newer host or a host that lends no error hands a strategy (`ABI_VERSION` 21): a denial number this side
/// does not know reads `Unstated` (the terminal `Denied` and the `ModifyDenied` are delivered, never dropped: B1), a
/// refusal with no rows reads error id 0, and a reject or cancel cause this side does not know reads as none and as
/// the cause's unstated reading.
#[test]
fn a_newer_hosts_payload_reads_as_unstated_never_dropped() {
    use vike_model::OrderEventKind as K;
    let later = |kind, denial, reject_cause, cancel_cause| {
        let event = OrderEventAbi {
            order_strategy_id: 1,
            rebalance_strategy_id: 0,
            kind,
            cancel_cause,
            denial,
            reject_cause,
            errors: SliceAbi::empty(),
        };
        event.to_order_lifecycle().expect("a known kind").kind
    };
    let (unstated, none) = (
        vike_model::RefusalOrderDenial::Unstated,
        vike_errors::NestedError::new(vike_errors::ErrorCode::UNSTATED),
    );
    assert_eq!(
        later(ORDER_EVENT_DENIED, 0xfeed, 0, 0),
        K::Denied { error: none, denial: unstated }
    );
    assert_eq!(
        later(ORDER_EVENT_MODIFY_DENIED, 0xfeed, 0, 0),
        K::ModifyDenied { error: none, denial: unstated }
    );
    assert_eq!(later(ORDER_EVENT_REJECTED, 0, 99, 0), K::Rejected { error: none, cause: None });
    let K::Canceled { cause, error: None } = later(ORDER_EVENT_CANCELED, 0, 0, 999) else {
        panic!("a later cause still cancels, with no error lent");
    };
    assert!(cause.is_unstated(), "{cause:?}");
}

/// A hostile or broken lender cannot make the read loop or nest without end (`ABI_VERSION` 21): a carried error's
/// index that is not past its own row, or past the rows, reads as id 0; a param kind this side does not know reads
/// as its text; no rows read as no error.
#[test]
fn a_lent_error_that_points_back_or_out_reads_id_0_there() {
    use vike_errors::{ErrorCode, ErrorId, ParamValue};
    let param = |kind, bits, text| ParamAbi { kind, bits, text: StrAbi::of(text) };
    let params =
        [param(PARAM_ERROR, 0, ""), param(PARAM_ERROR, 9, ""), param(77, 0, "a later kind")];
    let rows = [ErrorAbi { id: 5, params: SliceAbi::of(&params) }];
    let unstated = ParamValue::error(ErrorCode::UNSTATED);
    let want = ErrorCode::new(ErrorId(5), &[unstated, unstated, ParamValue::text("a later kind")]);
    assert_eq!(read_lent_error(SliceAbi::of(&rows)), want);
    assert_eq!(read_lent_error(SliceAbi::empty()), None);
}

/// The list param kind crosses whole ([`PARAM_LIST`], kind 6, which joined `ABI_VERSION` 21 with no bump): its items
/// in order, each kind but a list, sub-note items, `more`, no items and [`vike_errors::MAX_LIST_ITEMS`] of them, and a
/// list inside a carried error, lent by [`LentError`] and read back by [`read_lent_error`] as the value lent.
#[test]
fn a_lent_list_round_trips_with_its_items_and_more() {
    use vike_errors::{ErrorCode, ErrorId, MAX_LIST_ITEMS, ParamValue};
    const _: () =
        assert!(ABI_VERSION >= 21, "the list kind joined 21 and bumped no interface version");
    let list = |items: &[ParamValue], more| ParamValue::list(items, more).expect("a list");
    let row = |n| ErrorCode::new(ErrorId(77), &[ParamValue::Uint(n)]).expect("one param");
    let scalars = [
        ParamValue::Int(i64::MIN),
        ParamValue::Uint(u64::MAX),
        ParamValue::float(-0.0),
        ParamValue::float(f64::NAN),
        ParamValue::Venue(vike_model::Venue::Bybit.code()),
        ParamValue::text("ä ✓"),
        ParamValue::symbol("BTCUSDT"),
        ParamValue::Enum(vike_errors::EnumCode(2, 5)),
    ];
    let full: Vec<ParamValue> = (0..MAX_LIST_ITEMS as u64).map(ParamValue::Uint).collect();
    let carrying = ErrorCode::new(ErrorId(5), &[list(&scalars, true)]).expect("a list");
    let code = ErrorCode::new(
        ErrorId(123),
        &[
            list(&[ParamValue::error(row(7)), ParamValue::error(row(9))], false),
            list(&[], false),
            list(&full, true),
            ParamValue::error(carrying),
        ],
    )
    .expect("four params");
    let lent = LentError::of(Some(&code));
    assert_eq!(read_lent_error(lent.rows()), Some(code));
}

/// **Every typed param kind crosses as itself** (kinds 7..=11 and a venue by its code, `PARAM_*`): a symbol, an
/// account, a mount, an order, an enum value and a venue read back as the value lent, each with its words in `text`
/// too, so a side whose kit has no such kind reads them unchanged. A venue a peer lent as its word alone
/// (`bits` 0) reads as its code, and a word off the roster as its text.
#[test]
fn every_typed_param_kind_crosses_as_itself_with_its_words() {
    use vike_errors::{EnumCode, ErrorCode, ErrorId, ParamValue};
    let bybit = vike_model::Venue::Bybit.code();
    let code = ErrorCode::new(
        ErrorId(9),
        &[
            ParamValue::symbol("BTCUSDT.P"),
            ParamValue::account("bybit#DEMO"),
            ParamValue::mount("m-1"),
            ParamValue::order("c-1"),
            ParamValue::Enum(EnumCode(1, 3)),
            ParamValue::Venue(bybit),
        ],
    )
    .expect("six params");
    let lent = LentError::of(Some(&code));
    assert_eq!(read_lent_error(lent.rows()), Some(code));
    let row = read_borrowed_slice(lent.rows().ptr, lent.rows().len, "rows")[0];
    let params = read_borrowed_slice(row.params.ptr, row.params.len, "params");
    let lent_kinds: Vec<(u32, &str)> = params
        .iter()
        .map(|p| (p.kind, read_borrowed_str(p.text.ptr, p.text.len, "text")))
        .collect();
    assert_eq!(
        lent_kinds,
        [
            (PARAM_SYMBOL, "BTCUSDT.P"),
            (PARAM_ACCOUNT, "bybit#DEMO"),
            (PARAM_MOUNT, "m-1"),
            (PARAM_ORDER, "c-1"),
            (PARAM_ENUM, "stop_limit"),
            (PARAM_VENUE, "bybit"),
        ]
    );
    assert_eq!((params[4].bits, params[5].bits), ((1 << 16) | 3, u64::from(bybit)));
    assert_eq!(lent_venue(0, "bybit"), ParamValue::Venue(bybit), "a word lent alone");
    assert_eq!(lent_venue(0, "nosuchvenue"), ParamValue::text("nosuchvenue"));
}

/// A hostile or broken lender's list reads as an empty text, never a loop or a panic: an items row that is not past
/// its own row's, or past the rows, more than [`vike_errors::MAX_LIST_ITEMS`] items, and a list among the items
/// (`vike_errors::ParamValue::list` refuses both).
#[test]
fn a_lent_list_that_points_back_out_or_overflows_reads_as_an_empty_text() {
    use vike_errors::{ErrorCode, ErrorId, MAX_LIST_ITEMS, ParamValue};
    let param = |kind, bits| ParamAbi { kind, bits, text: StrAbi::empty() };
    let top =
        [param(PARAM_LIST, 0), param(PARAM_LIST, 9), param(PARAM_LIST, 1), param(PARAM_LIST, 2)];
    let many: Vec<ParamAbi> = (0..=MAX_LIST_ITEMS as u64).map(|n| param(PARAM_UINT, n)).collect();
    let (nested, one) = ([param(PARAM_LIST, 3)], [param(PARAM_UINT, 1)]);
    let rows = [
        ErrorAbi { id: 5, params: SliceAbi::of(&top) },
        ErrorAbi { id: 0, params: SliceAbi::of(&many) },
        ErrorAbi { id: 0, params: SliceAbi::of(&nested) },
        ErrorAbi { id: 0, params: SliceAbi::of(&one) },
    ];
    let empty = ParamValue::text("");
    assert_eq!(read_lent_error(SliceAbi::of(&rows)), ErrorCode::new(ErrorId(5), &[empty; 4]));
}

/// A chain of carried errors deeper than `vike_errors::MAX_ERROR_DEPTH` is cut there, on either side: the reader
/// never builds a deeper error than a wire reader would read, and an error exactly that deep crosses whole.
#[test]
fn a_lent_error_is_never_deeper_than_max_error_depth() {
    use vike_errors::{ErrorCode, ErrorId, MAX_ERROR_DEPTH, ParamValue};
    let chain: Vec<[ParamAbi; 1]> = (1..=20u64)
        .map(|next| [ParamAbi { kind: PARAM_ERROR, bits: next, text: StrAbi::empty() }])
        .collect();
    let rows: Vec<ErrorAbi> = (0..20u64)
        .zip(&chain)
        .map(|(id, p)| ErrorAbi { id: id + 1, params: SliceAbi::of(p) })
        .collect();
    let read = read_lent_error(SliceAbi::of(&rows)).expect("rows");
    assert_eq!(read.id, ErrorId(1));
    assert!(read.depth() <= MAX_ERROR_DEPTH, "depth {}", read.depth());

    let mut deepest = ErrorCode::new(ErrorId(1), &[]).expect("no params");
    for id in 2..=u64::try_from(MAX_ERROR_DEPTH).expect("small") {
        deepest = ErrorCode::new(ErrorId(id), &[ParamValue::error(deepest)]).expect("one param");
    }
    assert_eq!(deepest.depth(), MAX_ERROR_DEPTH);
    let lent = LentError::of(Some(&deepest));
    assert_eq!(read_lent_error(lent.rows()), Some(deepest));
}

/// ...and the whole `OrderEvent`, through the mirror (`ABI_VERSION` 18): its order's id, the rebalance it is a child
/// of and neither, the largest id included, every one read back as itself and 0 as `None`.
#[test]
fn an_order_lifecycle_round_trips_with_its_ids() {
    let id = vike_model::OrderStrategyId::new;
    let child = vike_model::OrderEvent {
        order_strategy_id: id(12),
        rebalance_strategy_id: id(9),
        kind: vike_model::OrderEventKind::Canceled {
            cause: vike_model::events::CancelCause::User,
            error: None,
        },
    };
    assert_eq!(crossed(&child), Some(child));

    let plain = vike_model::OrderEvent {
        order_strategy_id: id(u64::MAX),
        rebalance_strategy_id: None,
        kind: vike_model::OrderEventKind::Accepted,
    };
    assert_eq!(crossed(&plain), Some(plain));

    let unstamped = vike_model::OrderEvent {
        order_strategy_id: None,
        rebalance_strategy_id: None,
        kind: vike_model::OrderEventKind::Filled,
    };
    let crossed_abi = OrderEventAbi::of(&unstamped, &LentError::of(None));
    let ids = (crossed_abi.order_strategy_id, crossed_abi.rebalance_strategy_id);
    assert_eq!(ids, (0, 0), "0 is none");
    assert_eq!(crossed_abi.to_order_lifecycle(), Some(unstamped));
}

/// A `OrderEventAbi` carrying a kind code this host does not know is refused whole, rather
/// than delivered with a guessed kind.
#[test]
fn an_unknown_lifecycle_kind_refuses_the_whole_event() {
    let event = OrderEventAbi {
        order_strategy_id: 1,
        rebalance_strategy_id: 0,
        kind: 99,
        cancel_cause: 0,
        denial: 0,
        reject_cause: REJECT_CAUSE_NONE,
        errors: SliceAbi::empty(),
    };
    assert!(event.to_order_lifecycle().is_none());
}

// ---- ABI_VERSION 4: the contract value ----

/// Both kinds and `None` survive the mirror, and an unknown kind code is `None`, never a guessed
/// linear (an inverse contract read as linear is wrong by the price).
#[test]
fn a_contract_value_round_trips_and_an_unknown_kind_is_refused() {
    use vike_model::ContractValue;
    for v in [None, Some(ContractValue::linear(50.0)), Some(ContractValue::inverse(100.0))] {
        assert_eq!(Option::<ContractValue>::from(ContractValueOptionAbi::from(v)), v);
    }
    let unknown = ContractValueOptionAbi { kind: 2, per_unit: 1.0, present: true };
    assert_eq!(Option::<ContractValue>::from(unknown), None);
}

// ---- ABI_VERSION 5: the order seam's mirrors ----

/// `None`, an empty grid and a full one survive the mirror field by field.
#[test]
fn an_instrument_grid_round_trips_including_none() {
    use vike_model::Grid;
    let full = Grid {
        tick_size: Some(0.05),
        lot_size: Some(0.001),
        min_notional: Some(5.0),
        min_qty: Some(0.002),
    };
    let empty = Grid { tick_size: None, lot_size: None, min_notional: None, min_qty: None };
    for v in [None, Some(empty), Some(full), Some(Grid { lot_size: None, ..full })] {
        assert_eq!(Option::<Grid>::from(GridOptionAbi::from(v)), v);
    }
}

/// Every `OrderPlacement` kind survives the mirror with its prices and its optionals; an unknown code
/// and a stop-limit with no limit are refused, never read as some other order.
#[test]
fn every_tagged_order_round_trips_and_an_undecodable_one_is_refused() {
    use vike_model::OrderPlacement as T;
    for o in [
        T::Market,
        T::Limit { price: 100.25 },
        T::Stop { trigger: 99.5 },
        T::StopLimit { trigger: 99.5, limit: 99.25 },
        T::TakeProfit { trigger: 101.0, limit: None },
        T::TakeProfit { trigger: 101.0, limit: Some(101.5) },
        T::Trailing { trail: 0.5, activation: None },
        T::Trailing { trail: 0.75, activation: Some(102.0) },
        T::Iceberg { price: 100.25, display: 0.5 },
    ]
    .into_iter()
    .chain(
        vike_model::OrderPegAnchor::ALL
            .map(|anchor| T::Pegged { peg: vike_model::OrderPeg { anchor, offset: -0.25 } }),
    ) {
        assert_eq!(OrderPlacementAbi::of(o).to_tagged_order(), Some(o));
    }
    let unknown = OrderPlacementAbi { kind: 99, ..OrderPlacementAbi::of(T::Market) };
    assert_eq!(unknown.to_tagged_order(), None);
    let peg = vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Mid, offset: 0.0 };
    let no_anchor = OrderPlacementAbi { anchor: 4, ..OrderPlacementAbi::of(T::Pegged { peg }) };
    assert_eq!(no_anchor.to_tagged_order(), None, "an anchor past OrderPegAnchor::ALL is refused");
    let stop_limit = OrderPlacementAbi::of(T::StopLimit { trigger: 99.5, limit: 99.25 });
    let no_limit = OrderPlacementAbi { limit: None.into(), ..stop_limit };
    assert_eq!(no_limit.to_tagged_order(), None);
}

/// Every leg an order list can hold crosses the lent rows as itself (`ABI_VERSION` 15): every order type
/// (an unrecognized word verbatim), every lifetime and contingency, a parent and none, links, and every float by
/// its BITS (a NaN's payload, a negative zero, the infinities),
/// so the host refuses a NaN price in the words a native order meets. A code this side does not know is
/// refused naming its field, never guessed.
#[test]
fn an_order_list_crosses_its_lent_rows_bit_for_bit() {
    use vike_model::{ContingencyType, OrderListLeg, OrderType, TimeInForce};
    let odd_nan = f64::from_bits(0x7ff8_0000_dead_beef);
    let base = OrderListLeg {
        side: -1,
        qty: odd_nan,
        order_type: OrderType::Limit,
        price: Some(f64::NAN),
        trigger_price: Some(f64::INFINITY),
        trail: Some(f64::NEG_INFINITY),
        reduce_only: true,
        time_in_force: TimeInForce::Gtc,
        parent: None,
        contingency: None,
        linked: vec![],
        order_client_id: None,
    };
    let mut legs: Vec<(String, OrderListLeg)> = Vec::new();
    for (i, order_type) in OrderType::KNOWN.iter().cloned().enumerate() {
        legs.push((format!("k#{i}"), OrderListLeg { order_type, qty: -0.0, ..base.clone() }));
    }
    for (i, time_in_force) in TimeInForce::ALL.iter().copied().enumerate() {
        legs.push((format!("t#{i}"), OrderListLeg { time_in_force, price: None, ..base.clone() }));
    }
    for (i, contingency) in
        [ContingencyType::Oto, ContingencyType::Oco, ContingencyType::Ouo].into_iter().enumerate()
    {
        let linked = vec![0, i, usize::MAX];
        let leg = OrderListLeg {
            contingency: Some(contingency),
            parent: Some(i),
            linked,
            ..base.clone()
        };
        legs.push((String::new(), leg));
    }
    let rows: Vec<OrderListLegAbi> = legs
        .iter()
        .map(|(label, leg)| OrderListLegAbi::of(label, leg).expect("a kind the platform knows"))
        .collect();
    let back = order_list_of(SliceAbi::of(&rows)).expect("its own rows decode");
    let bits = |l: &OrderListLeg| {
        let opt = |x: Option<f64>| x.map(f64::to_bits);
        (l.qty.to_bits(), opt(l.price), opt(l.trigger_price), opt(l.trail))
    };
    assert_eq!(format!("{back:?}"), format!("{legs:?}"));
    for ((label, leg), (want_label, want)) in back.iter().zip(&legs) {
        assert_eq!((label, bits(leg)), (want_label, bits(want)));
        assert_eq!(
            (&leg.order_type, leg.time_in_force, leg.parent, leg.contingency, &leg.linked),
            (&want.order_type, want.time_in_force, want.parent, want.contingency, &want.linked)
        );
    }
    // A leg's own id does not cross (`ABI_VERSION` 19, plan D's O1): its host mints each leg's.
    let named =
        OrderListLeg { order_client_id: Some(OrderSessions::new().parse("id-1")), ..base.clone() };
    let row = [OrderListLegAbi::of("", &named).expect("a kind the platform knows")];
    let crossed = order_list_of(SliceAbi::of(&row)).expect("its own row decodes");
    assert_eq!(
        crossed[0].1.order_client_id, None,
        "a strategy's leg names no id across the boundary"
    );
    // No kind's word crosses (`ABI_VERSION` 21): a leg of a kind the platform does not know builds no row.
    let unknown =
        OrderListLeg { order_type: OrderType::Unrecognized("lmt".to_string()), ..base.clone() };
    assert!(OrderListLegAbi::of("", &unknown).is_none(), "an unknown kind's leg does not cross");
    assert_eq!(order_list_of(SliceAbi::empty()).expect("no legs"), Vec::new());
    let words = vike_model::order_terms_refusal(
        &OrderType::Limit,
        back[1].1.price,
        None,
        None,
        None,
        None,
        None,
    );
    assert_eq!(
        words.map(|w| w.to_string()).as_deref(),
        Some("the price NaN is not a finite number")
    );

    let row = OrderListLegAbi::of("z#1", &base).expect("a kind the platform knows");
    for (bad, field) in [
        (OrderListLegAbi { order_type: 10, ..row }, "order type code 10"),
        (OrderListLegAbi { time_in_force: 8, ..row }, "time-in-force code 8"),
        (OrderListLegAbi { contingency: OptionAbi::new(Some(3), 0), ..row }, "contingency code 3"),
    ] {
        let refused = order_list_of(SliceAbi::of(&[row, bad])).expect_err("refused");
        assert!(refused.starts_with("leg 1: ") && refused.contains(field), "{refused}");
    }
}

// ---- ABI_VERSION 16: the trading status ----

/// Every cause at every step it stands at, and every reason an account does not run, crosses and comes back as
/// itself; an unknown code or block word, and a shape no status has, is `None`, never a guessed `Active`.
#[test]
fn every_trading_status_round_trips_and_an_inconsistent_shape_is_refused() {
    use vike_model::accounts::account_keys::AccountLabel;
    use vike_model::{
        ArmingBlock, NotRunningBlock, NotRunningReason as R, TradingState, TradingStatus,
        TradingStatusCause as C,
    };
    let route = vike_model::accounts::account_keys::AccountRef::from_word("bybit#HEDGE").ok();
    assert!(route.is_some(), "a labelled account's key");
    let arming = R::Arming(NotRunningBlock::try_from(ArmingBlock::NoCredentials).unwrap());
    let reasons = [
        arming,
        R::RestartRequired,
        R::Restarting,
        R::LaneTwinGone,
        R::RestoredWithoutAccount,
        R::Unknown,
    ];
    let mut causes = vec![
        C::Operator,
        C::OperatorAccount,
        C::AccountHold,
        C::Restored,
        C::SilenceDeadman,
        C::LinkDeadman,
        C::Fault,
        C::JournalFence,
        C::DrawdownLatch,
        C::HaltFile,
        C::GatewayLinkDown,
        C::VenueLinkDown,
        C::OrdersHeld,
        C::AccountStopped,
        C::MountBudgetLatch,
        C::AwaitingFirstBalance,
        C::AwaitingReconcile,
        C::Unknown,
    ];
    causes.extend(reasons.map(C::AccountNotRunning));
    let (mut codes, mut crossed) = (std::collections::HashSet::new(), 0);
    for &cause in &causes {
        for state in [TradingState::Reducing, TradingState::Halted] {
            let Some(status) = TradingStatus::new(route, state, cause, 42) else { continue };
            let abi = TradingStatusAbi::of(&status);
            codes.insert((abi.cause, abi.not_running));
            assert_eq!(abi.to_status(), Some(status), "{cause:?} at {state:?}");
            crossed += 1;
        }
    }
    assert_eq!(codes.len(), causes.len(), "one code per cause, one per not-running reason");
    assert_eq!(
        crossed,
        causes.len() + 3,
        "every cause at its step; the operator's two and `Unknown` at both"
    );
    let active = TradingStatus::default();
    let abi = TradingStatusAbi::of(&active);
    assert_eq!((abi.state, abi.cause), (TRADING_STATE_ACTIVE, TRADING_CAUSE_NONE));
    assert_eq!(abi.to_status(), Some(active));
    assert_eq!(TradingStatusAbi { state: 9, ..abi }.to_status(), None);
    assert_eq!(TradingStatusAbi { cause: 99, ..abi }.to_status(), None);
    // `ABI_VERSION` 21: the route crosses as its venue's code and its label's handle (the host's own), 0 and the
    // empty handle for no route; a venue code this side does not read is no route, the status itself still read.
    assert_eq!((abi.route_venue, abi.route_label.as_str()), (0, ""), "no route");
    let hedged = TradingStatusAbi::of(&TradingStatus::active(route, 3));
    assert_eq!((hedged.route_venue, hedged.route_label.as_str()), (2, "HEDGE"));
    let Some(AccountLabel::Named(host_label)) = route.map(|r| r.label) else {
        panic!("a labelled route")
    };
    assert!(std::ptr::eq(hedged.route_label.as_str(), host_label.as_str()), "the host's handle");
    let newer = TradingStatusAbi { route_venue: 200, ..hedged }.to_status();
    assert_eq!(
        newer,
        Some(TradingStatus::active(None, 3)),
        "a newer host's venue reads as no route"
    );
    // an Active state with a cause, a cause off its step, a non-Active state with none
    let halted = TradingStatusAbi::of(&TradingStatus::caused(route, C::HaltFile, 1));
    assert_eq!(TradingStatusAbi { state: TRADING_STATE_ACTIVE, ..halted }.to_status(), None);
    assert_eq!(TradingStatusAbi { state: TRADING_STATE_REDUCING, ..halted }.to_status(), None);
    assert_eq!(TradingStatusAbi { state: TRADING_STATE_HALTED, ..abi }.to_status(), None);
    // a reason or a block beside a cause that carries none
    assert_eq!(
        TradingStatusAbi { not_running: TRADING_NOT_RUNNING_RESTARTING, ..halted }.to_status(),
        None
    );
    assert_eq!(
        TradingStatusAbi { block: StrAbi::of("no_credentials"), ..halted }.to_status(),
        None
    );
    let not_running =
        TradingStatusAbi::of(&TradingStatus::caused(route, C::AccountNotRunning(arming), 1));
    assert_eq!(
        TradingStatusAbi { not_running: TRADING_NOT_RUNNING_NONE, ..not_running }.to_status(),
        None
    );
    // a newer host's reason code or arming block word: still not running at `Halted`, never dropped, never `Active`
    let unknown = Some(TradingStatus::caused(route, C::AccountNotRunning(R::Unknown), 1));
    assert_eq!(TradingStatusAbi { not_running: 99, ..not_running }.to_status(), unknown);
    let later = TradingStatusAbi { block: StrAbi::of("some-later-block"), ..not_running };
    assert_eq!(later.to_status(), unknown);
    // a block the account RUNS under is no reason it does not run
    assert_eq!(
        TradingStatusAbi { block: StrAbi::of("paper_tier"), ..not_running }.to_status(),
        None
    );
    let restarting =
        TradingStatusAbi::of(&TradingStatus::caused(route, C::AccountNotRunning(R::Restarting), 1));
    assert_eq!(
        TradingStatusAbi { block: StrAbi::of("no_credentials"), ..restarting }.to_status(),
        None
    );
}

/// `ABI_VERSION` 21: the status crosses by value as 56 bytes, its label one pointer (the host's `Symbol`,
/// `repr(transparent)`); the host's answer after a panic is a constant equal to the strict status mapped; and
/// `Symbol`'s `repr(transparent)` moved no lent row: [`layout`] is the value it had at 21 before.
#[test]
fn the_status_row_is_pinned_and_its_fallback_is_the_strict_status() {
    use std::mem::{align_of, offset_of, size_of};
    assert_eq!((size_of::<TradingStatusAbi>(), align_of::<TradingStatusAbi>()), (56, 8));
    let offsets = [
        offset_of!(TradingStatusAbi, route_venue),
        offset_of!(TradingStatusAbi, route_label),
        offset_of!(TradingStatusAbi, state),
        offset_of!(TradingStatusAbi, cause),
        offset_of!(TradingStatusAbi, not_running),
        offset_of!(TradingStatusAbi, block),
        offset_of!(TradingStatusAbi, since_ms),
    ];
    assert_eq!(offsets, [0, 8, 16, 20, 24, 32, 48], "the label is one pointer");
    let strict =
        vike_model::TradingStatus::caused(None, vike_model::TradingStatusCause::Unknown, 0);
    let codes = |a: TradingStatusAbi| {
        (a.route_venue, a.route_label, a.state, a.cause, a.not_running, a.block.len, a.since_ms)
    };
    let fallback = TradingStatusAbi::UNKNOWN_AT_HALTED;
    assert_eq!(codes(fallback), codes(TradingStatusAbi::of(&strict)));
    assert_eq!(fallback.to_status(), Some(strict), "`Unknown` at `Halted`, never `Active`");
    assert_eq!(layout(), LAYOUT_AT_22, "no lent row moved");
}

/// [`layout`] at `ABI_VERSION` 22: sdk-15's lean `Bar` ([`LentBarAbi`] 104 to 56 bytes) and the perp-metrics row
/// joining the lent rows (decision 0328); `0xe2c6_1204_49c8_bc63` at 21 (origin/main `ace93328c8`, before `Symbol`
/// was `repr(transparent)`).
const LAYOUT_AT_22: u64 = 0x28bc_6905_8f22_f243;
