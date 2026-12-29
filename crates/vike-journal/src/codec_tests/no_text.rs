//! SPEC_NO_TEXT §3 (G1–G7) and §5 (format 42): no words on a refusal record.

use vike_execution::Ingest;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::{
    CancelCause, Event, OrderCancelRejected, OrderCanceled, OrderDenied, OrderModifyRejected,
    OrderRejected, RejectCause,
};
use vike_model::orders::{ExecutionOwnership, ExecutionReport};
use vike_model::{RefusalOrderDenial, Venue};
use vike_order_sessions::test_support::{key, table};

use super::super::dictionary::SegmentDictionary;
use super::super::fields::{A, I, JournalCodec, List, O, Opt, S, Ty, V};
use super::super::wire::{CodecError, CodecResult, Dec, Enc};
use super::errors::error_0319;
use super::{coded, hex, round_trip, row_bytes, varint, write};
use crate::record::{JournalDeniedRepeat, JournalRecord};

// ---- SPEC_NO_TEXT §3 (G1–G7) and §5 (format 42): no words on a refusal record ---------------------------------------

/// G1–G7's bytes, one row per example of SPEC_NO_TEXT §3.2: `(label, the row a build before G wrote, the row this
/// build writes)`. ⚠ A change here is a FORMAT change. The `before` row is what a journal written until G holds: this
/// build READS it (offline; the boot refuses a journal before format 42) with its words dropped ([`no_text_row`]).
const NO_TEXT_ROWS: &[(&str, &str, &str)] = &[
    // NO-TEXT-TABLE
    // G1: a plain denial is its oci, its timestamp and its denial's code (`15`: positions 0, 2 and 4), 35 bytes → 16
    (
        "G1 plain denial",
        "22063f02094d794c696d69742d330668616c7465640e01010a0201e04f52cc2c759f62",
        "0f061502094d794c696d69742d330e01",
    ),
    // its error kept (two floats, `35`: positions 0, 2, 4 and 5); the `len` one byte again, 141 bytes → 46
    (
        "G1 cash oversell",
        "8b01063f02094d794c696d69742d335c612073706f74206163636f756e742063616e6e6f742073656c6c206d6f7265207468616e20697420686f6c64733a2069742068617320302e352c20746869732073656c6c7320312e32353b206e6f7468696e67207761732073656e740e011a1d02033e0467c48d3efb1c0202000000000000e03f02000000000000f43f",
        "2d063502094d794c696d69742d330e1a1d02033e0467c48d3efb1c0202000000000000e03f02000000000000f43f",
    ),
    // a denial written with words and no error reads with its denial's code: the plain denial's row
    (
        "G1 denial with no error reads its denial's code",
        "17061f02094d794c696d69742d330668616c7465640e0101",
        "0f061502094d794c696d69742d330e01",
    ),
    (
        "G2 plain modify denial",
        "27063f02094d794c696d69742d330b7265647563652d6f6e6c790e01030a02017337018e27404b49",
        "0f061502094d794c696d69742d330e03",
    ),
    (
        "G3 cancel refused",
        "45051f02094d794c696d69742d332a7468652076656e7565207265667573656420746865206f726465723a20756e6b6e6f776e206f726465720e010a020111c411e86e76fc19",
        "19051502094d794c696d69742d330e0a020111c411e86e76fc19",
    ),
    (
        "G4 venue refusal",
        "5e063702094d794c696d69742d33437468652076656e7565207265667573656420746865206f726465723a202d32303130204163636f756e742068617320696e73756666696369656e742062616c616e63650e010a020111c411e86e76fc19",
        "19062502094d794c696d69742d330e0a020111c411e86e76fc19",
    ),
    // G5: `Refused` (`16`) and its error, no words and no id
    (
        "G5 refused after taking",
        "54077702094d794c696d69742d33387468652076656e7565207265667573656420746865206f726465723a2072656a6563746564206166746572206974207761732074616b656e0e010a020111c411e86e76fc1916",
        "1a076502094d794c696d69742d330e0a020111c411e86e76fc1916",
    ),
    (
        "G5 post-only",
        "35074f02094d794c696d69742d3325706f73742d6f6e6c793a20776f756c6420686176652074616b656e206c69717569646974790e08",
        "0f074502094d794c696d69742d330e08",
    ),
    (
        "G5 user",
        "1c074702094d794c696d69742d330c43616e63656c4279557365720e01",
        "0f074502094d794c696d69742d330e01",
    ),
    // the venue said nothing: the same bytes as before G
    (
        "G5 venue said nothing",
        "0f074502094d794c696d69742d330e03",
        "0f074502094d794c696d69742d330e03",
    ),
    // words this build does not map: its cause alone (format 42), the words in a WARN line
    (
        "G5 venue words",
        "1b074702094d794c696d69742d330b43616e63656c427958797a0e18",
        "0f074502094d794c696d69742d330e18",
    ),
    // G6: positions 4 and 5 cleared (`ff` → `cf`)
    (
        "G6 denied repeat",
        "200dff1f01010201030668616c746564030a120401040a0201e04f52cc2c759f62",
        "180dcf1f01010201030a120301040a0201e04f52cc2c759f62",
    ),
    // G7: position 13 cleared (`a1` → `81`, `61` → `41`)
    (
        "G7 user cancel report",
        "2810ffa1290e0000010102094d794c696d69742d330435303032020c43616e63656c42795573657201",
        "1b10ff81290e0000010102094d794c696d69742d3304353030320201",
    ),
    (
        "G7 refusal report",
        "5010ff61290e0000010102094d794c696d69742d330435303032022a7468652076656e7565207265667573656420746865206f726465723a20756e6b6e6f776e206f726465720a020111c411e86e76fc19",
        "2510ff41290e0000010102094d794c696d69742d330435303032020a020111c411e86e76fc19",
    ),
];

/// One row of [`NO_TEXT_ROWS`]: `value` as this build holds it (no words), and `old_put` the row's writer before G,
/// handed `value` and the words (`reason`, `refusal_id`) its producer then wrote beside it:
/// - `old_put` writes the pinned `before` row, and this build reads it back as `value` (an old record still reads,
///   offline, its words dropped);
/// - this build writes the pinned `after` row, which reads back as `value`.
///
/// Returns the drift as table lines, empty when both rows are as pinned.
fn no_text_row<X: JournalCodec + PartialEq + std::fmt::Debug>(
    label: &str,
    value: &X,
    (reason, refusal_id): (&str, Option<&str>),
    old_put: impl Fn(&X, &str, &Option<&str>, &mut Enc<'_>) -> CodecResult<()>,
) -> Vec<String> {
    let keys = table();
    let write = |put: &dyn Fn(&mut Enc<'_>) -> CodecResult<()>| {
        let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
        put(&mut Enc { out: &mut out, dict: &mut dict, sessions: Some(&*keys) })
            .unwrap_or_else(|e| panic!("{label}: {e:?}"));
        (out, dict)
    };
    let read = |bytes: &[u8], dict: &SegmentDictionary| {
        let mut r =
            Dec { keys: crate::codec::wire::DecKeys::Table(&*keys), ..Dec::new(bytes, dict) };
        let back = X::get_coded(&mut r).unwrap_or_else(|e| panic!("{label}: {e:?}"));
        assert_eq!(r.at, bytes.len(), "{label}: the read ends where the row does");
        back
    };
    let (before, before_dict) = write(&|w| old_put(value, reason, &refusal_id, w));
    assert_eq!(
        &read(&before, &before_dict),
        value,
        "{label}: the row before G reads, its words dropped"
    );
    let (after, after_dict) = write(&|w| value.put_coded(w));
    assert_eq!(&read(&after, &after_dict), value, "{label}: this build's row reads back");
    let pinned = NO_TEXT_ROWS.iter().find(|(l, _, _)| *l == label);
    if pinned.is_some_and(|(_, b, a)| *b == hex(&before) && *a == hex(&after)) {
        return Vec::new();
    }
    vec![format!("    (\"{label}\", \"{}\", \"{}\"),", hex(&before), hex(&after))]
}

/// **A refusal record journals no words** (SPEC_NO_TEXT §3, G1–G7, and §5, format 42): `reason`, `refusal_id` and a
/// cancel's `post_only_would_cross` are gone, their positions written absent; a plain denial's error, its denial's own
/// code, is absent too and read back from the denial (the owner's Q6), as is a denial's written with no error. Every
/// row a build before G wrote reads back with its words dropped (the owner's Q1). No position moved.
#[test]
fn a_refusal_record_journals_no_words() {
    use super::fields::{B, C4, M, N, OptRef, Txt, U};
    use super::tables::{Cause, Lenient};
    use super::wire::put_row;
    use vike_model::RefusalOrder;
    use vike_risk::RefusalExecutionRisk;
    let oci = key("MyLimit-3");
    let plain =
        |denial: RefusalOrderDenial| Some(vike_errors::NestedError::new(denial.error_code()));
    let refused = || Some(vike_errors::NestedError::new(RefusalOrder::VenueRefused.error_code()));
    let mut drift = Vec::new();

    // G1, G2: the gate's denials, `[0 oci, 1 reason, 2 ts, 3 refusal_id, 4 denial, 5 error]`
    let old_denied =
        |v: &OrderDenied, reason: &str, id: &Option<&str>, w: &mut Enc<'_>| -> CodecResult<()> {
            put_row!(w;
                O => &v.order_client_id, Txt => reason, I => &v.timestamp, OptRef<N> => id,
                Lenient<RefusalOrderDenial> => &v.denial, Opt<Ty> => &v.error,
            );
            Ok(())
        };
    let denied = |denial, error| OrderDenied {
        order_client_id: oci,
        timestamp: 7,
        denial: Some(denial),
        error,
    };
    let halted = RefusalOrderDenial::Halted;
    drift.extend(no_text_row(
        "G1 plain denial",
        &denied(halted, plain(halted)),
        ("halted", Some("order.risk.halted")),
        old_denied,
    ));
    let oversell = RefusalExecutionRisk::CashOversell { free: 0.5, qty: 1.25 };
    let oversold = || Some(vike_errors::NestedError::new(oversell.code()));
    drift.extend(no_text_row(
        "G1 cash oversell",
        &denied(RefusalOrderDenial::CashOversell, oversold()),
        (oversell.to_string().as_str(), Some("execution.risk.cash_oversell")),
        old_denied,
    ));
    // a row before G with words and no error: it reads with its denial's code
    let old_denied_no_error = |v: &OrderDenied,
                               reason: &str,
                               id: &Option<&str>,
                               w: &mut Enc<'_>|
     -> CodecResult<()> {
        put_row!(w;
            O => &v.order_client_id, Txt => reason, I => &v.timestamp, OptRef<N> => id,
            Lenient<RefusalOrderDenial> => &v.denial, Opt<Ty> => &None::<vike_errors::NestedError>,
        );
        Ok(())
    };
    drift.extend(no_text_row(
        "G1 denial with no error reads its denial's code",
        &denied(halted, plain(halted)),
        ("halted", Some("order.risk.halted")),
        old_denied_no_error,
    ));
    let modify = OrderModifyRejected {
        order_client_id: oci,
        timestamp: 7,
        denial: Some(RefusalOrderDenial::ReduceOnly),
        error: plain(RefusalOrderDenial::ReduceOnly),
    };
    drift.extend(no_text_row(
        "G2 plain modify denial",
        &modify,
        ("reduce-only", Some("order.risk.reduce_only")),
        |v: &OrderModifyRejected,
         reason: &str,
         id: &Option<&str>,
         w: &mut Enc<'_>|
         -> CodecResult<()> {
            put_row!(w;
                O => &v.order_client_id, Txt => reason, I => &v.timestamp, OptRef<N> => id,
                Lenient<RefusalOrderDenial> => &v.denial, Opt<Ty> => &v.error,
            );
            Ok(())
        },
    ));

    // G3, G4: the venue's refusals
    drift.extend(no_text_row(
        "G3 cancel refused",
        &OrderCancelRejected { order_client_id: oci, timestamp: 7, error: refused() },
        ("the venue refused the order: unknown order", Some("order.venue_refused")),
        |v: &OrderCancelRejected,
         reason: &str,
         id: &Option<&str>,
         w: &mut Enc<'_>|
         -> CodecResult<()> {
            put_row!(w;
                O => &v.order_client_id, Txt => reason, I => &v.timestamp, OptRef<N> => id,
                Opt<Ty> => &v.error,
            );
            Ok(())
        },
    ));
    drift.extend(no_text_row(
        "G4 venue refusal",
        &OrderRejected { order_client_id: oci, timestamp: 7, cause: None, error: refused() },
        (
            "the venue refused the order: -2010 Account has insufficient balance",
            Some("order.venue_refused"),
        ),
        |v: &OrderRejected, reason: &str, id: &Option<&str>, w: &mut Enc<'_>| -> CodecResult<()> {
            put_row!(w;
                O => &v.order_client_id, Txt => reason, I => &v.timestamp, Lenient<RejectCause> => &v.cause,
                OptRef<N> => id, Opt<Ty> => &v.error,
            );
            Ok(())
        },
    ));

    // G5: the cancels, `[0 oci, 1 reason, 2 ts, 3 post_only_would_cross, 4 refusal_id, 5 error, 6 cause]`; a post-only
    // cancel wrote its flag
    let old_canceled =
        |v: &OrderCanceled, reason: &str, id: &Option<&str>, w: &mut Enc<'_>| -> CodecResult<()> {
            put_row!(w;
                O => &v.order_client_id, Txt => reason, I => &v.timestamp,
                B => &(v.cause == CancelCause::PostOnly), OptRef<N> => id, Opt<Ty> => &v.error,
                Cause => &v.cause,
            );
            Ok(())
        };
    let canceled = |error, cause| OrderCanceled {
        order_client_id: oci,
        timestamp: 7,
        error,
        cause,
        filled_qty: None,
    };
    drift.extend(no_text_row(
        "G5 refused after taking",
        &canceled(refused(), CancelCause::Refused),
        ("the venue refused the order: rejected after it was taken", Some("order.venue_refused")),
        old_canceled,
    ));
    drift.extend(no_text_row(
        "G5 post-only",
        &canceled(None, CancelCause::PostOnly),
        ("post-only: would have taken liquidity", None),
        old_canceled,
    ));
    drift.extend(no_text_row(
        "G5 user",
        &canceled(None, CancelCause::User),
        ("CancelByUser", None),
        old_canceled,
    ));
    drift.extend(no_text_row(
        "G5 venue said nothing",
        &canceled(None, CancelCause::Venue),
        ("", None),
        old_canceled,
    ));
    drift.extend(no_text_row(
        "G5 venue words",
        &canceled(None, CancelCause::VenueUnknown),
        ("CancelByXyz", None),
        old_canceled,
    ));

    // G6: a streak of denials, `refusal_id` 4 and `reason` 5 beside `error` 12
    drift.extend(no_text_row(
        "G6 denied repeat",
        &JournalDeniedRepeat {
            mount_id: "m1".into(),
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: -1,
            count: 3,
            first_ms: 5,
            last_ms: 9,
            order_client_id_session: "deadbeef".into(),
            reserved_from: 1,
            reserved_to: 4,
            error: plain(halted),
        },
        ("halted", Some("order.risk.halted")),
        |v: &JournalDeniedRepeat,
         reason: &str,
         id: &Option<&str>,
         w: &mut Enc<'_>|
         -> CodecResult<()> {
            put_row!(w;
                M => &v.mount_id, V => &v.venue, S => &v.symbol, I => &v.side, OptRef<N> => id,
                Txt => reason, U => &v.count, I => &v.first_ms, I => &v.last_ms,
                N => &v.order_client_id_session, U => &v.reserved_from, U => &v.reserved_to,
                Opt<Ty> => &v.error,
            );
            Ok(())
        },
    ));

    // G7: the execution report, `reason` 13 beside `error` 14 and `cancel_cause` 15
    let report = |error, cancel_cause| ExecutionReport {
        caused_by_sequence: 41,
        at_ms: 7,
        ownership: ExecutionOwnership::Ours,
        account: Some(AccountLabel::Default),
        venue: Some(Venue::Binance),
        symbol: "BTCUSDT".into(),
        order_client_id: oci,
        venue_order_id: Some("5002".into()),
        mount_id: Some("m1".into()),
        strategy_code: None,
        order: None,
        fill: None,
        commission_correction: None,
        error,
        cancel_cause,
    };
    let old_report = |v: &ExecutionReport,
                      reason: &str,
                      _: &Option<&str>,
                      w: &mut Enc<'_>|
     -> CodecResult<()> {
        put_row!(w;
            U => &v.caused_by_sequence, I => &v.at_ms, Ty => &v.ownership, Opt<A> => &v.account,
            Opt<V> => &v.venue, S => &v.symbol, O => &v.order_client_id, Opt<Txt> => &v.venue_order_id,
            Opt<M> => &v.mount_id, Opt<C4> => &v.strategy_code, Opt<Ty> => &v.order, Opt<Ty> => &v.fill,
            Opt<Ty> => &v.commission_correction, OptRef<Txt> => &Some(reason), Opt<Ty> => &v.error,
            Opt<Cause> => &v.cancel_cause,
        );
        Ok(())
    };
    drift.extend(no_text_row(
        "G7 user cancel report",
        &report(None, Some(CancelCause::User)),
        ("CancelByUser", None),
        old_report,
    ));
    drift.extend(no_text_row(
        "G7 refusal report",
        &report(refused(), None),
        ("the venue refused the order: unknown order", None),
        old_report,
    ));
    assert!(drift.is_empty(), "the rows moved; the table they are now:\n{}", drift.join("\n"));
}

/// **An error's bytes are pinned**: its row `{ id: H8, params: List<Ty> }`, each param its code (0 int, 1 uint, 2
/// float, 3 venue, 4 text, 5 a carried error's row) and its value, a roster venue its code. ⚠ A change here is a
/// FORMAT change; a seventh kind needs a format step (an older build stops on a code it does not know).
#[test]
fn an_error_writes_these_bytes_and_reads_back() {
    let code = error_0319();
    let bytes = coded(&code);
    let pinned = [
        "290203",
        "0100000000000000",
        "06",
        "0009",
        "0107",
        "02000000000000f83f",
        "0301",
        "040178",
        "05",
        "0a0201",
        "0200000000000000",
    ];
    assert_eq!(hex(&bytes), pinned.concat());
    let empty = SegmentDictionary::default();
    let mut r = Dec::new(&bytes, &empty);
    assert_eq!(vike_errors::ErrorCode::get_coded(&mut r), Ok(code));
    assert_eq!(r.at, bytes.len());
}

/// **An error's typed kinds are codes 7..=11, format 45** (`crate::format`'s `TYPED_PARAM_VERSION`, lazy), each
/// written as the journal writes that identity elsewhere: 7 a symbol id `S`, 8 an account `R` (its venue's code and its
/// label id), 9 a mount id `M`, 10 an order `O`, 11 an enum value, its vocabulary number then its code (bytes pinned);
/// a venue keeps code 3 and its code (pinned, the bytes format 39 wrote for a roster venue's word). No name is in the
/// record's payload: each is in the segment's dictionary frame, once. The record reads back equal, and its words
/// render as the text they replace (`vike-errors`' renderer, the vocabularies `vike-model` teaches).
#[test]
fn an_errors_typed_kinds_write_numbers_and_read_back() {
    use vike_errors::{EnumCode, ErrorCode, ErrorId, ParamValue};
    assert_eq!(hex(&coded(&ParamValue::Enum(EnumCode(3, 1)))), "0b0301");
    assert_eq!(hex(&coded(&ParamValue::Venue(vike_model::Venue::Bybit.code()))), "0302");
    let typed = ErrorCode::of(
        ErrorId(1),
        [
            ParamValue::symbol("BTCUSDT.P"),
            ParamValue::account("bybit#DEMO"),
            ParamValue::mount("mount-one"),
            ParamValue::order("c1"),
            ParamValue::Enum(EnumCode(1, 3)),
            ParamValue::Venue(vike_model::Venue::Bybit.code()),
        ],
    );
    let record = JournalRecord::Command {
        sequence: 1,
        now_ms: 2,
        message: Ingest::Event(Event::OrderRejected(vike_model::events::OrderRejected {
            order_client_id: key("c1"),
            timestamp: 3,
            cause: None,
            error: Some(vike_errors::NestedError::new(typed)),
        })),
    };
    round_trip(&record);
    let (frame, payload) = write(&record, &mut SegmentDictionary::default());
    let holds = |bytes: &[u8], word: &str| bytes.windows(word.len()).any(|w| w == word.as_bytes());
    for word in ["BTCUSDT.P", "DEMO", "mount-one"] {
        assert!(!holds(&payload, word), "{word} is not in the payload");
        assert!(holds(&frame, word), "{word} is in the dictionary frame");
    }
    vike_model::teach_param_vocabularies();
    let names = ["symbol", "account", "mount", "order", "order_type", "venue"];
    assert_eq!(
        vike_errors::render_template(
            "{symbol} {account} {mount} {order:?} {order_type} {venue}",
            &names,
            typed.params()
        )
        .as_deref(),
        Some("BTCUSDT.P bybit#DEMO mount-one \"c1\" stop_limit bybit")
    );
}

/// A param written as raw bytes: what no writer of this build writes inside a list (a list), for the reader's refusal.
struct RawParam(Vec<u8>);

impl JournalCodec for RawParam {
    fn put_coded(&self, w: &mut Enc<'_>) -> CodecResult<()> {
        w.raw(&self.0);
        Ok(())
    }
    fn get_coded(_: &mut Dec<'_>) -> CodecResult<Self> {
        Err(CodecError::Refused)
    }
}

/// **An error's list param is code 6, format 43** (`crate::format`'s `LIST_VERSION`, lazy): the row `[0 items
/// List<Ty>, 1 more B]`, each item a param of codes 0..5, the bytes pinned; it reads back, a sub-note item holding a
/// list of its own included; the reader refuses a list of `MAX_LIST_ITEMS` + 1 items, and a list item before it reads
/// it. ⚠ A change here is a FORMAT change. A build of format 42 knows codes 0..5 alone and reads code 6 as
/// `UnknownCode`, which ends the segment at that frame: hence the stamp.
#[test]
fn a_list_param_writes_these_bytes_and_a_reader_refuses_its_abuse() {
    use super::fields::B;
    use super::wire::put_row;
    use vike_errors::{ErrorCode, ErrorId, MAX_LIST_ITEMS, ParamValue};
    let list = |items: &[ParamValue], more| ParamValue::list(items, more).expect("a list");
    let code =
        ErrorCode::of(ErrorId(1), [list(&[ParamValue::Uint(7), ParamValue::text("x")], true)]);
    let bytes = coded(&code);
    let pinned = ["150203", "0100000000000000", "01", "06", "080203", "02", "0107", "040178"];
    assert_eq!(hex(&bytes), pinned.concat());
    let empty = SegmentDictionary::default();
    let mut r = Dec::new(&bytes, &empty);
    assert_eq!(ErrorCode::get_coded(&mut r), Ok(code));
    assert_eq!(r.at, bytes.len());
    let param = coded(&code.params()[0]);
    assert_eq!(param[0], 6, "code 6: past the 0..=5 a build of format 42 reads");

    let note = ErrorCode::of(ErrorId(2), [list(&[ParamValue::Int(-3)], false)]);
    let nested =
        ErrorCode::of(ErrorId(1), [list(&[ParamValue::error(note)], false), list(&[], false)]);
    let bytes = coded(&nested);
    assert_eq!(
        ErrorCode::get_coded(&mut Dec::new(&bytes, &empty)),
        Ok(nested),
        "a list in a sub-note"
    );

    let read_param = |bytes: &[u8]| ParamValue::get_coded(&mut Dec::new(bytes, &empty));
    let past = [ParamValue::Uint(1); MAX_LIST_ITEMS + 1];
    let mut too_many = varint(6);
    too_many.extend(row_bytes(|w| {
        put_row!(w; List<Ty> => &past[..], B => &false);
        Ok(())
    }));
    assert_eq!(read_param(&too_many), Err(CodecError::Refused), "MAX_LIST_ITEMS + 1 items");
    let inner = RawParam(coded(&list(&[ParamValue::Uint(1)], false)));
    let mut list_in_list = varint(6);
    list_in_list.extend(row_bytes(|w| {
        put_row!(w; List<Ty> => std::slice::from_ref(&inner), B => &false);
        Ok(())
    }));
    assert_eq!(read_param(&list_in_list), Err(CodecError::Refused), "a list item");
}

/// **An error nested past `MAX_ERROR_DEPTH` is refused both ways**: the writer refuses it, and a payload that holds
/// one (written here around a code the writer takes) is refused before the read recurses further.
#[test]
fn an_error_nested_past_its_depth_is_refused_both_ways() {
    use super::fields::H8;
    use vike_errors::{ErrorCode, ErrorId, MAX_ERROR_DEPTH, ParamValue};
    let nested = |levels: usize| {
        (1..levels).fold(ErrorCode::of(ErrorId(1), []), |inner, _| {
            ErrorCode::of(ErrorId(1), [ParamValue::error(inner)])
        })
    };
    let deepest = nested(MAX_ERROR_DEPTH);
    assert_eq!(deepest.depth(), MAX_ERROR_DEPTH);
    let bytes = coded(&deepest);
    let empty = SegmentDictionary::default();
    let read = vike_errors::ErrorCode::get_coded(&mut Dec::new(&bytes, &empty));
    assert_eq!(read, Ok(deepest));

    let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
    let refused = nested(MAX_ERROR_DEPTH + 1).put_coded(&mut Enc {
        out: &mut out,
        dict: &mut dict,
        sessions: None,
    });
    assert_eq!(refused.err(), Some(CodecError::Refused), "the writer");

    let params = vec![ParamValue::error(deepest)];
    let too_deep = row_bytes(|w| {
        super::wire::put_row!(w; H8 => &1u64, List<Ty> => &params);
        Ok(())
    });
    let read = vike_errors::ErrorCode::get_coded(&mut Dec::new(&too_deep, &empty));
    assert_eq!(read.err(), Some(CodecError::Refused), "the reader");
}
