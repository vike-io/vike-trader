//! Decision 0319: an error's row, and the law ends that carry one.

use vike_execution::rebalance::RebalanceEnd;
use vike_execution::{EmulatedEnd, PositionEntry, RebalanceVerb};
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::events::{CancelCause, LiquiditySide, OrderCanceled, PositionSide, TradeId};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::orders::{ExecutionOwnership, ExecutionReport, ExecutionReportFill};
use vike_model::{AccountVenuePosition, Asset, EventRingCursor, Venue};
use vike_order_sessions::test_support::{key, table};

use super::super::dictionary::SegmentDictionary;
use super::super::fields::{
    A, AssetStated, F, Get, I, JournalCodec, List, O, Opt, Put, R, S, T, Ty, V,
};
use super::super::wire::{CodecResult, Dec, Enc};
use super::{hex, unhex};
use crate::record::{JournalDeniedRepeat, JournalPositionSnapshotAccount};

// ---- decision 0319: an error's row, and the law ends that carry one ------------------------------------------------

/// An error of every param kind, one of them a carried error.
pub(super) fn error_0319() -> vike_errors::ErrorCode {
    use vike_errors::{ErrorCode, ErrorId, ParamValue};
    ErrorCode::of(
        ErrorId(1),
        [
            ParamValue::Int(-5),
            ParamValue::Uint(7),
            ParamValue::Float(1.5),
            ParamValue::Venue(vike_model::Venue::Binance.code()),
            ParamValue::text("x"),
            ParamValue::error(ErrorCode::of(ErrorId(2), [])),
        ],
    )
}

/// **The law ends of format 41 read the bytes before them** (SPEC_NO_TEXT §3.4, the owner's Q1 of 2026-12-12): the
/// bytes format 39 wrote for an end in WORDS (`EmulatedEnd` code 1 and its text; a rebalance End row's position 0)
/// read canceled with the cause a record from before the field states (code 0) and no error; `Filled` writes the bytes
/// it wrote; a canceled end writes its cause (pinned) and error and reads back; an unknown cause code reads as code 0;
/// and the End row's reader before 41 reads a canceled rebalance as FILLED (it skips positions 1 and 2), which is why
/// such an end stamps 41.
#[test]
fn a_law_end_writes_its_cause_and_reads_the_words_before_it_with_none() {
    use super::fields::Txt;
    use super::wire::get_row;
    let dict = SegmentDictionary::default();
    let encode = |put: &dyn Fn(&mut Enc<'_>) -> CodecResult<()>| {
        let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
        put(&mut Enc { out: &mut out, dict: &mut dict, sessions: None }).expect("encodes");
        hex(&out)
    };
    let emulated = |bytes: &str| {
        let bytes = unhex(bytes);
        let mut r = Dec::new(&bytes, &dict);
        let end = EmulatedEnd::get_coded(&mut r).expect("reads");
        assert_eq!(r.at, bytes.len(), "the read ends where the end does");
        end
    };
    let rebalance = |bytes: &str| {
        let bytes = unhex(bytes);
        let mut r = Dec::new(&bytes, &dict);
        let RebalanceVerb::End(end) = RebalanceVerb::get_coded(&mut r).expect("reads") else {
            panic!("an end")
        };
        assert_eq!(r.at, bytes.len(), "the read ends where the end does");
        end
    };
    let before = || CancelCause::of_code(0);
    let user = || CancelCause::User;

    // an emulated end: 0 Filled; 1 its words (format 39, read only); 2 `row(cause, ?error)`
    assert_eq!(encode(&|w| EmulatedEnd::Filled.put_coded(w)), "00");
    assert_eq!(emulated("00"), EmulatedEnd::Filled);
    assert_eq!(
        emulated("01026e6f"),
        EmulatedEnd::Canceled { cause: before(), error: None },
        "words"
    );
    let canceled = EmulatedEnd::Canceled { cause: user(), error: None };
    assert_eq!(encode(&|w| canceled.put_coded(w)), "0203020101", "code 2, the cause at position 0");
    assert_eq!(emulated("0203020101"), canceled);
    assert_eq!(
        emulated("0203020163"),
        EmulatedEnd::Canceled { cause: before(), error: None },
        "code 99"
    );
    let node = EmulatedEnd::Canceled {
        cause: CancelCause::Node,
        error: Some(vike_errors::NestedError::new(error_0319())),
    };
    let bytes = encode(&|w| node.put_coded(w));
    assert_eq!(emulated(&bytes), node, "round trip");

    // a rebalance's end: the End row `[0 why (format 39, read only), 1 cause, 2 error]`
    let end = |e: RebalanceEnd| encode(&|w| RebalanceVerb::End(e.clone()).put_coded(w));
    assert_eq!(end(RebalanceEnd::Filled), "02020100", "Filled: the one-position row it wrote");
    assert_eq!(rebalance("02020100"), RebalanceEnd::Filled);
    assert_eq!(
        rebalance("02050101026e6f"),
        RebalanceEnd::Canceled { cause: before(), error: None },
        "words"
    );
    let canceled = RebalanceEnd::Canceled { cause: user(), error: None };
    assert_eq!(end(canceled.clone()), "0203030201", "the cause's code at position 1");
    assert_eq!(rebalance("0203030201"), canceled);
    let unstated = RebalanceEnd::Canceled { cause: before(), error: None };
    assert_eq!(end(unstated.clone()), "0203030200", "code 0 is written, so it never reads Filled");
    assert_eq!(rebalance("0203030200"), unstated);
    assert_eq!(rebalance("0203030263"), unstated, "code 99");
    let node = RebalanceEnd::Canceled {
        cause: CancelCause::Node,
        error: Some(vike_errors::NestedError::new(error_0319())),
    };
    let bytes = end(node.clone());
    assert_eq!(rebalance(&bytes), node, "round trip");
    // the reader before 41 (`row(?why)`): a canceled end reads as Filled
    for bytes in ["0203030201", bytes.as_str()] {
        let bytes = unhex(bytes);
        let mut r = Dec::new(&bytes, &dict);
        assert_eq!(r.u(), Ok(2));
        let old = |r: &mut Dec<'_>| -> CodecResult<Option<String>> {
            let (why,) = get_row!(r; Opt<Txt>);
            Ok(why)
        };
        assert_eq!(
            (old(&mut r), r.at),
            (Ok(None), bytes.len()),
            "it skips the cause and the error"
        );
    }
}

/// **Format 41's step typed four records' words, and their rows did not move** (SPEC_NO_TEXT's addendum): a
/// `DeniedRepeat`'s venue and symbol, a `PositionSnapshot` account's venue and label and its positions' venue and
/// symbol, a `Snapshot`'s gateway cursor keys and an engine snapshot account's mark keys write, typed, the row their
/// `String`s wrote (the text codecs, still
/// this crate's) for every word a producer writes: a roster venue's code, a symbol's and a label's id (`DEFAULT` id 0),
/// an account. That row reads back typed. A word no producer writes (off the roster, or the empty placeholder) wrote
/// `0` and a Name word, or nothing, and the typed read refuses it: such a journal is the owner's Q1's to set aside.
#[test]
fn the_addendum_fields_write_the_rows_their_words_wrote() {
    use super::fields::{M, N, OptRef, Pair, Txt, U};
    use super::wire::put_row;
    use vike_model::events::PositionSide;
    let keys = table();
    let encode = |put: &dyn Fn(&mut Enc<'_>) -> CodecResult<()>| {
        let (mut out, mut dict) = (Vec::new(), SegmentDictionary::default());
        put(&mut Enc { out: &mut out, dict: &mut dict, sessions: Some(&*keys) }).expect("encodes");
        (out, dict)
    };
    fn read<X>(
        (bytes, dict): &(Vec<u8>, SegmentDictionary),
        get: impl Fn(&mut Dec<'_>) -> CodecResult<X>,
    ) -> CodecResult<X> {
        let mut r = Dec::new(bytes, dict);
        let back = get(&mut r)?;
        assert_eq!(r.at, bytes.len(), "the read ends where the row does");
        Ok(back)
    }

    let repeat = JournalDeniedRepeat {
        mount_id: "m1".into(),
        venue: Venue::Bybit,
        symbol: "ETHUSDT".into(),
        side: 1,
        count: 3,
        first_ms: 1,
        last_ms: 2,
        order_client_id_session: "deadbeef".into(),
        reserved_from: 4,
        reserved_to: 8,
        error: None,
    };
    let repeat_in = |venue: &str, symbol: &str| {
        encode(&|w| {
            put_row!(w;
                M => &repeat.mount_id, V => venue, S => symbol, I => &repeat.side, OptRef<N> => &None::<&str>,
                Txt => "", U => &repeat.count, I => &repeat.first_ms, I => &repeat.last_ms,
                N => &repeat.order_client_id_session, U => &repeat.reserved_from, U => &repeat.reserved_to,
                Opt<Ty> => &repeat.error,
            );
            Ok(())
        })
    };
    let worded = repeat_in("bybit", "ETHUSDT");
    assert_eq!(hex(&encode(&|w| repeat.put_coded(w)).0), hex(&worded.0), "DeniedRepeat");
    assert_eq!(read(&worded, JournalDeniedRepeat::get_coded), Ok(repeat.clone()));
    assert!(read(&repeat_in("nosuchvenue", "ETHUSDT"), JournalDeniedRepeat::get_coded).is_err());

    let position = AccountVenuePosition {
        venue: Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        position_side: PositionSide::Long,
        size: 0.5,
        average_price: 60_000.0,
    };
    let worded = encode(&|w| {
        put_row!(w;
            V => "binance", S => "BTCUSDT.P", Ty => &position.position_side, F => &position.size,
            F => &position.average_price,
        );
        Ok(())
    });
    assert_eq!(hex(&encode(&|w| position.put_coded(w)).0), hex(&worded.0), "a position");
    assert_eq!(read(&worded, AccountVenuePosition::get_coded), Ok(position.clone()));

    for (label, word) in
        [(AccountLabel::Default, "DEFAULT"), (AccountLabel::parse("ALT").expect("a label"), "ALT")]
    {
        let account = JournalPositionSnapshotAccount {
            venue: Venue::Binance,
            account: label,
            positions: vec![position.clone()],
            unknown: None,
        };
        let account_in = |venue: &str, word: &str| {
            encode(&|w| {
                // format 44's row: the words position (3) beside the cause (4), both absent for a known account
                put_row!(w;
                    V => venue, A => &word.to_string(), List<Ty> => &account.positions,
                    Opt<Txt> => &None::<String>, Opt<Ty> => &account.unknown,
                );
                Ok(())
            })
        };
        let worded = account_in("binance", word);
        assert_eq!(hex(&encode(&|w| account.put_coded(w)).0), hex(&worded.0), "{word}");
        assert_eq!(read(&worded, JournalPositionSnapshotAccount::get_coded), Ok(account.clone()));
        for (venue, word) in [("nosuchvenue", word), ("binance", "")] {
            let refused = read(&account_in(venue, word), JournalPositionSnapshotAccount::get_coded);
            assert!(refused.is_err(), "{venue:?} {word:?}");
        }
    }

    let cursor = EventRingCursor { gateway_epoch: 9, sequence: 4, timestamp_ms: 40 };
    let cursor_of = |key: &str| {
        encode(&|w| {
            <Pair<R, Ty> as Put<(String, EventRingCursor)>>::put(&(key.to_owned(), cursor), w)
        })
    };
    for key in ["binance", "bybit#ALT"] {
        let typed = (AccountRef::from_word(key).expect("a key"), cursor);
        let worded = cursor_of(key);
        let mine = encode(&|w| <Pair<R, Ty> as Put<(AccountRef, EventRingCursor)>>::put(&typed, w));
        assert_eq!(hex(&mine.0), hex(&worded.0), "{key}");
        assert_eq!(
            read(&worded, <Pair<R, Ty> as Get<(AccountRef, EventRingCursor)>>::get),
            Ok(typed)
        );
    }
    for key in ["nosuchvenue", "", "binance#lower"] {
        let refused =
            read(&cursor_of(key), <Pair<R, Ty> as Get<(AccountRef, EventRingCursor)>>::get);
        assert!(refused.is_err(), "{key:?}");
    }

    // an engine snapshot account's MARK key (C9's find): `(venue, symbol)`, its venue a word before the step
    let mark_of = |venue: &str| {
        encode(&|w| {
            <Pair<Pair<V, S>, F> as Put<((Symbol, Symbol), f64)>>::put(
                &((Symbol::new(venue), Symbol::new("BTCUSDT")), 101.5),
                w,
            )
        })
    };
    for venue in [Venue::Binance, Venue::Sim, Venue::User] {
        let typed = ((venue, Symbol::new("BTCUSDT")), 101.5);
        let worded = mark_of(venue.word());
        let mine =
            encode(&|w| <Pair<Pair<V, S>, F> as Put<((Venue, Symbol), f64)>>::put(&typed, w));
        assert_eq!(hex(&mine.0), hex(&worded.0), "{venue:?}'s mark");
        assert_eq!(
            read(&worded, <Pair<Pair<V, S>, F> as Get<((Venue, Symbol), f64)>>::get),
            Ok(typed)
        );
    }
    for venue in ["nosuchvenue", ""] {
        let refused =
            read(&mark_of(venue), <Pair<Pair<V, S>, F> as Get<((Venue, Symbol), f64)>>::get);
        assert!(refused.is_err(), "{venue:?}'s mark");
    }

    // ...and its POSITION key, `(venue, symbol, side)`, the same way
    type Row = Pair<super::fields::Tup3<V, S, Ty>, Ty>;
    type Worded = ((Symbol, Symbol, PositionSide), PositionEntry);
    type Typed = ((Venue, Symbol, PositionSide), PositionEntry);
    let entry = PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() };
    let position_of = |venue: &str| {
        let row: Worded = ((Symbol::new(venue), Symbol::new("BTCUSDT"), PositionSide::Long), entry);
        encode(&|w| <Row as Put<Worded>>::put(&row, w))
    };
    for venue in [Venue::Binance, Venue::Sim, Venue::User] {
        let typed: Typed = ((venue, Symbol::new("BTCUSDT"), PositionSide::Long), entry);
        let worded = position_of(venue.word());
        let mine = encode(&|w| <Row as Put<Typed>>::put(&typed, w));
        assert_eq!(hex(&mine.0), hex(&worded.0), "{venue:?}'s position");
        assert_eq!(read(&worded, <Row as Get<Typed>>::get), Ok(typed));
    }
    for venue in ["nosuchvenue", ""] {
        assert!(
            read(&position_of(venue), <Row as Get<Typed>>::get).is_err(),
            "{venue:?}'s position"
        );
    }
}

/// One row K1 widened with a trailing cancel cause (SPEC_NO_TEXT §1), `at(cause)` its value (`None`: the row without
/// one, `Unstated` for a cancel), `pinned` each cause's bytes in it:
/// - each writes its pinned bytes (the cause its code alone, `VenueUnknown`'s too: its words are in a WARN line alone)
///   and reads back;
/// - a code this build does not know (`99`, a later build's) reads as `unknown`.
fn cause_widened<X: JournalCodec + PartialEq + std::fmt::Debug>(
    label: &str,
    at: impl Fn(Option<CancelCause>) -> X,
    pinned: &[(CancelCause, &str)],
    unknown: X,
) {
    let keys = table();
    let read = |bytes: &[u8], dict: &SegmentDictionary| {
        let mut r =
            Dec { keys: crate::codec::wire::DecKeys::Table(&*keys), ..Dec::new(bytes, dict) };
        let back = X::get_coded(&mut r).unwrap_or_else(|e| panic!("{label}: {e:?}"));
        assert_eq!(r.at, bytes.len(), "{label}: the read ends where the row does");
        back
    };
    for (cause, pin) in pinned {
        let value = at(Some(*cause));
        let (mut bytes, mut dict) = (Vec::new(), SegmentDictionary::default());
        value
            .put_coded(&mut Enc { out: &mut bytes, dict: &mut dict, sessions: Some(&*keys) })
            .expect("encodes");
        assert_eq!(hex(&bytes), *pin, "{label}: {cause:?}'s bytes");
        assert_eq!(read(&bytes, &dict), value, "{label}: {cause:?}'s round trip");
        // the cause is the row's last byte: a later build's code in its place
        *bytes.last_mut().expect("a byte") = 99;
        assert_eq!(read(&bytes, &dict), unknown, "{label}: a later code");
    }
}

/// **A cancel's cause, K1's trailing position, reads both ways** ([`cause_widened`]): `OrderCanceled`'s position 6,
/// written absent while `Unstated`, and `ExecutionReport`'s position 15, absent on every report that is not a
/// cancel's. A cause is one byte: `n` one up, the bitmap's bit, `len` one up and the code. No cancel journals words
/// (format 42's step, SPEC_NO_TEXT §5): `reason`'s bit is clear on each.
#[test]
fn a_cancel_cause_reads_both_ways() {
    let oci = key("MyLimit-3");
    let canceled = |cause: Option<CancelCause>| OrderCanceled {
        order_client_id: oci,
        timestamp: 7,
        error: None,
        cause: cause.unwrap_or(CancelCause::Unstated),
        filled_qty: None,
    };
    cause_widened(
        "OrderCanceled",
        canceled,
        &[
            (CancelCause::User, "0f074502094d794c696d69742d330e01"),
            (CancelCause::Node, "0f074502094d794c696d69742d330e17"),
            (CancelCause::VenueUnknown, "0f074502094d794c696d69742d330e18"),
        ],
        canceled(None),
    );

    let report = |cancel_cause| ExecutionReport {
        caused_by_sequence: 41,
        at_ms: 7,
        ownership: ExecutionOwnership::Foreign,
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
        error: None,
        cancel_cause,
    };
    cause_widened(
        "ExecutionReport",
        report,
        &[
            (CancelCause::User, "1b10ff81290e0100010102094d794c696d69742d3304353030320201"),
            (CancelCause::VenueUnknown, "1b10ff81290e0100010102094d794c696d69742d3304353030320218"),
        ],
        report(Some(CancelCause::Unstated)),
    );
}

/// **A cancel's venue-stated filled quantity, format 47's position 7, reads both ways** (`crate::format`'s
/// `CANCEL_FILLED_VERSION`): a cancel stating none writes the v46 row byte for byte (the pin above), which reads back
/// stating none; one stating `5` round-trips, and a reader of the v46 row (seven positions) reads it to its end with
/// every other field as written, the count skipped.
#[test]
fn a_cancel_stating_its_filled_quantity_reads_both_ways() {
    let keys = table();
    let cancel = |filled_qty| OrderCanceled {
        order_client_id: key("MyLimit-3"),
        timestamp: 7,
        error: None,
        cause: CancelCause::User,
        filled_qty,
    };
    let write = |value: &OrderCanceled| {
        let (mut bytes, mut dict) = (Vec::new(), SegmentDictionary::default());
        value
            .put_coded(&mut Enc { out: &mut bytes, dict: &mut dict, sessions: Some(&*keys) })
            .expect("encodes");
        (bytes, dict)
    };
    let (v46, dict) = write(&cancel(None));
    assert_eq!(hex(&v46), "0f074502094d794c696d69742d330e01", "a cancel stating none: the v46 row");
    let mut r = Dec { keys: crate::codec::wire::DecKeys::Table(&*keys), ..Dec::new(&v46, &dict) };
    assert_eq!(OrderCanceled::get_coded(&mut r).expect("reads"), cancel(None));

    let (v47, dict) = write(&cancel(Some(5.0)));
    let mut r = Dec { keys: crate::codec::wire::DecKeys::Table(&*keys), ..Dec::new(&v47, &dict) };
    assert_eq!(OrderCanceled::get_coded(&mut r).expect("reads"), cancel(Some(5.0)));
    assert_eq!(r.at, v47.len(), "the read ends where the row does");

    // the v46 build's read of the same row: its seven positions, the eighth skipped to the row's end
    use super::fields::{B, N, Txt};
    use super::tables::Cause;
    use super::wire::get_row;
    type V46 = (
        OrderIdKey,
        compact_str::CompactString,
        i64,
        bool,
        Option<compact_str::CompactString>,
        Option<vike_errors::NestedError>,
        CancelCause,
    );
    let v46_read = |r: &mut Dec<'_>| -> CodecResult<V46> {
        Ok(get_row!(r; O, Txt, I, B, Opt<N>, Opt<Ty>, Cause))
    };
    let mut r = Dec { keys: crate::codec::wire::DecKeys::Table(&*keys), ..Dec::new(&v47, &dict) };
    let (order_client_id, _, timestamp, _, _, error, cause) =
        v46_read(&mut r).expect("a v46 reader reads it");
    assert_eq!(r.at, v47.len(), "and ends where the row does");
    assert_eq!(
        OrderCanceled { order_client_id, timestamp, error, cause, filled_qty: None },
        cancel(None),
        "every field as written"
    );
}

/// **A report fill states its booked rate (decision 0243 item 6) only when stamped, and an unstamped one keeps its
/// bytes**: an unstamped fill writes exactly the nine-position row the first typed format wrote (`n` 9, built here as
/// that row's `put_row!`), a stamped one writes positions 9 and 10 and round-trips, and a reader of the nine positions
/// reads the stamped row to its end with every other field as written, the stamp skipped, so no format steps (an
/// `ExecutionReport`'s append stamps `crate::format`'s `EXECUTION_REPORT_VERSION`, below the base, as before).
#[test]
fn a_report_fill_states_its_booked_rate_only_when_stamped() {
    use super::wire::{get_row, put_row};
    let keys = table();
    let jpy = Asset::from_word("JPY");
    let fill = |rate: Option<f64>| ExecutionReportFill {
        trade_id: TradeId::new("t-1").expect("an id"),
        side: 1,
        qty: 2.0,
        price: 150.25,
        commission: 30.0,
        commission_asset: jpy,
        liquidity_side: LiquiditySide::Taker,
        mark_price: None,
        position_side: PositionSide::Both,
        quote_currency: rate.and(jpy),
        account_per_quote: rate,
    };
    let write = |put: &dyn Fn(&mut Enc<'_>) -> CodecResult<()>| {
        let (mut bytes, mut dict) = (Vec::new(), SegmentDictionary::default());
        put(&mut Enc { out: &mut bytes, dict: &mut dict, sessions: Some(&*keys) })
            .expect("encodes");
        (bytes, dict)
    };
    let unstamped = fill(None);
    let (now, _) = write(&|w| unstamped.put_coded(w));
    let (before, _) = write(&|w| {
        let f = &unstamped;
        put_row!(w; T => &f.trade_id, I => &f.side, F => &f.qty, F => &f.price, F => &f.commission,
            AssetStated => &f.commission_asset, Ty => &f.liquidity_side, Opt<F> => &f.mark_price,
            Ty => &f.position_side);
        Ok(())
    });
    assert_eq!(hex(&now), hex(&before), "an unstamped fill: the nine-position row, byte for byte");

    let stamped = fill(Some(1.0 / 150.0));
    let (bytes, dict) = write(&|w| stamped.put_coded(w));
    let mut r = Dec { keys: crate::codec::wire::DecKeys::Table(&*keys), ..Dec::new(&bytes, &dict) };
    assert_eq!(ExecutionReportFill::get_coded(&mut r).expect("reads"), stamped);
    assert_eq!(r.at, bytes.len(), "the read ends where the row does");

    // a build before the stamp: its nine positions, the last two skipped to the row's end
    let mut r = Dec { keys: crate::codec::wire::DecKeys::Table(&*keys), ..Dec::new(&bytes, &dict) };
    type Nine =
        (TradeId, i32, f64, f64, f64, Option<Asset>, LiquiditySide, Option<f64>, PositionSide);
    let nine = |r: &mut Dec<'_>| -> CodecResult<Nine> {
        Ok(get_row!(r; T, I, F, F, F, AssetStated, Ty, Opt<F>, Ty))
    };
    let (
        trade_id,
        side,
        qty,
        price,
        commission,
        commission_asset,
        liquidity_side,
        mark_price,
        position_side,
    ) = nine(&mut r).expect("a reader of nine positions reads it");
    assert_eq!(r.at, bytes.len(), "and ends where the row does");
    assert_eq!(
        ExecutionReportFill {
            trade_id,
            side,
            qty,
            price,
            commission,
            commission_asset,
            liquidity_side,
            mark_price,
            position_side,
            quote_currency: None,
            account_per_quote: None,
        },
        unstamped,
        "every field as written"
    );
}
