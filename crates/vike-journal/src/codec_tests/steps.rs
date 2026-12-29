//! B8, a moment timeout's series and inputs, and B6b, an engine snapshot's stand-in (format 40), typed.

use vike_marketdata::interval::BarInterval;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{InstrumentKey, MountId, SeriesKey, Venue};

use super::super::dictionary::SegmentDictionary;
use super::super::fields::{I, List, Ty, V};
use super::super::records::{apply_dictionary_frame, decode_record};
use super::super::wire::{CodecResult, Dec, Enc};
use super::{hex, round_trip, unhex, write};
use crate::record::{JournalRecord, MomentTimeoutCause};

// ---- B8: a moment timeout's series and inputs, typed -----------------------------------------------------------------

/// The `MomentTimeout` golden row BEFORE B8 (format 39 as written until 2026-12-12): its dictionary frame (the Name
/// word `binance:BTCUSDT.P:1m`, id 1) and its payload (`bybit`, close 2, `missing` that one word, cause superseded).
const MOMENT_BEFORE_B8: (&str, &str) =
    ("c1ff0105011462696e616e63653a425443555344542e503a316d", "c10c030207040f0204010101");

/// **B8: a `MomentTimeout` a build before it wrote reads into the typed lists, and a build before it reads the new
/// row.** Each word of `missing` that `SeriesKey`'s text door reads, split at its first and its last `:` (a lane's
/// symbol holds one), is a series; any other (an input's name, a word naming an unknown venue or interval) is an input
/// with the empty mount. The new row writes `missing` absent, so an older reader skips positions 4 and 5 and reads
/// the list empty.
#[test]
fn a_moment_timeout_from_before_b8_reads_its_words_into_series_and_inputs() {
    use super::fields::N;
    use super::wire::{get_row, put_row};
    let series = |venue, symbol: &str, interval| SeriesKey {
        instrument: InstrumentKey::new(venue, symbol),
        interval: BarInterval::from_word(interval).expect("an interval word"),
    };
    let names = |inputs: &[(MountId, compact_str::CompactString)]| -> Vec<(String, String)> {
        inputs.iter().map(|(m, n)| (m.name().to_owned(), n.to_string())).collect()
    };

    // the pinned row
    let mut dict = SegmentDictionary::default();
    apply_dictionary_frame(&unhex(MOMENT_BEFORE_B8.0), &mut dict).expect("the frame applies");
    let JournalRecord::MomentTimeout { venue, close_ms, series: s, inputs, cause, .. } =
        decode_record(&unhex(MOMENT_BEFORE_B8.1), &dict, crate::codec::wire::DecKeys::Refused)
            .expect("the old row reads")
    else {
        panic!("a moment timeout")
    };
    assert_eq!((venue, close_ms, cause), (Venue::Bybit, 2, MomentTimeoutCause::Superseded));
    assert_eq!(s, [series(Venue::Binance, "BTCUSDT.P", "1m")]);
    assert!(inputs.is_empty());

    // every kind of word an older build wrote there
    let words: Vec<String> = [
        "sim:user-mine:USDT-USD:1h",
        "vix",
        "nosuchvenue:X:1m",
        "sim:BTCUSDT:nosuch",
        "sim:BTCUSDT:4h",
    ]
    .map(String::from)
    .to_vec();
    let (mut payload, mut dict) = (vec![0xc1, 12, 5, 0], SegmentDictionary::default());
    let old_row = |w: &mut Enc<'_>| -> CodecResult<()> {
        put_row!(w;
            V => &Venue::Sim, I => &3_600_000i64, List<N> => &words, Ty => &MomentTimeoutCause::Deadline,
        );
        Ok(())
    };
    old_row(&mut Enc { out: &mut payload, dict: &mut dict, sessions: None }).expect("encodes");
    let JournalRecord::MomentTimeout { series: s, inputs, .. } =
        decode_record(&payload, &dict, crate::codec::wire::DecKeys::Refused)
            .expect("the old row reads")
    else {
        panic!("a moment timeout")
    };
    assert_eq!(
        s,
        [series(Venue::Sim, "user-mine:USDT-USD", "1h"), series(Venue::Sim, "BTCUSDT", "4h")]
    );
    let empty = |n: &str| (String::new(), n.to_owned());
    assert_eq!(
        names(&inputs),
        [empty("vix"), empty("nosuchvenue:X:1m"), empty("sim:BTCUSDT:nosuch")]
    );

    // the new row: `missing` absent; a build before B8 reads the list empty and skips the rest
    let record = JournalRecord::MomentTimeout {
        sequence: 5,
        now_ms: 0,
        venue: Venue::Sim,
        close_ms: 3_600_000,
        series: vec![series(Venue::Sim, "BTCUSDT", "4h")],
        inputs: vec![(MountId::new("reads"), "vix".into())],
        cause: MomentTimeoutCause::Deadline,
    };
    let mut dict = SegmentDictionary::default();
    let (_, payload) = write(&record, &mut dict);
    let row = &payload[4..];
    let old_reader =
        |r: &mut Dec<'_>| -> CodecResult<(String, i64, Vec<String>, MomentTimeoutCause)> {
            Ok(get_row!(r; V, I, List<N>, Ty))
        };
    let mut r = Dec::new(row, &dict);
    let read = old_reader(&mut r).expect("an older build reads the new row");
    assert_eq!(read, ("sim".to_owned(), 3_600_000, Vec::new(), MomentTimeoutCause::Deadline));
    assert_eq!(r.at, row.len(), "it skips the positions it does not know");
}

// ---- B6b: an engine snapshot's stand-in, typed (format 40) ----------------------------------------------------------

/// A `Snapshot` as format 39 wrote it until 2026-12-12 (taken from that build; a `Snapshot` carries its own dictionary,
/// so it has no dictionary frame). Its five engines are the ones `vike_execution`'s
/// `a_stand_in_hashes_as_the_word_a_build_before_format_40_wrote` pins: the no-account placeholder (on `user`, symbol
/// empty), sim's default account, `sim#ALT`, `sim#ALT` stopped and binance's default account stopped. Each stand-in's
/// account is its WORD at position 18 (`0` and a Name word: `no-account#stopped`, `sim#ALT#stopped`,
/// `binance#stopped`), each row's `n` is 30, and its hash is the five's `state_hash` then.
const SNAPSHOT_STAND_INS_39: &str = concat!(
    "c101298080dfc5db6607020104555344540502126e6f2d6163636f756e742373746f70706564010307425443555344540304",
    "03414c5405050f73696d23414c542373746f7070656405060f62696e616e63652373746f7070656405070864656164626565",
    "66b601110f000105201e65020400fe01010004150000000f12610000fe01000000000000f03f0000021f1e67020000ff0103",
    "010004150000000f12610000ff01000000000000f03f00221e67020400ff0103010004150000000f12610000ff0100000000",
    "0000f03f00ff0104211e67020400ff0103010004150000000f12610000ff01000000000000f03f0000051f1e670204000103",
    "010004150000000e1261000001000000000000f03f000006070900497e1198ad3e9bbd",
);

/// [`SNAPSHOT_STAND_INS_39`] as this build writes it again (format 40): each stand-in's account TYPED at position 18
/// (venue code and label, as every other engine's), its flag at the new position 30 (a bitmap bit, no byte), every
/// row's `n` 31; the three Name words left the record's dictionary (285 bytes before, 230 now). The `Snapshot` row's
/// own `n` is 20 since the account rules' peaks took position 17, a flatten's takes position 18 (format 48) and the
/// cancel-first modifies position 19 (all absent here: no byte, the bitmap's size unmoved).
/// Every engine row's `n` is 32 since journal format 49 (position 31, the modify-chain members, absent here), and each
/// engine's account row's `n` is 21 since what its venue balance paid for took position 18 (absent at 0.0), what
/// the venue holds less of a paid long took position 19 (absent while empty) and each held coin's collateral rate
/// took position 20 (absent while empty).
const SNAPSHOT_STAND_INS_40: &str = concat!(
    "c101298080dfc5db66040201045553445401020742544355534454030303414c540504086465616462656566b801140f0001",
    "05212065020440fe01010004150000000f15610000fe01000000000000f03f00fe01001f2067020000ff0102010004150000",
    "000f15610000ff01000000000000f03f00222067020400ff0102010004150000000f15610000ff01000000000000f03f00ff",
    "0103222067020440ff0102010004150000000f15610000ff01000000000000f03f00ff01031f206702044001020100041500",
    "00000e1561000001000000000000f03f000100040900497e1198ad3e9bbd",
);

/// **B6b: a `Snapshot` from before format 40 reads each stand-in's WORD into its account and the flag, and the hash it
/// recorded still fences it**: the engines read back re-hash to that hash. Written again, the record is
/// [`SNAPSHOT_STAND_INS_40`] and reads back the same engines.
#[test]
fn a_snapshot_from_before_format_40_reads_its_stand_ins_and_its_hash_fences() {
    let record = decode_record(
        &unhex(SNAPSHOT_STAND_INS_39),
        &SegmentDictionary::default(),
        crate::codec::wire::DecKeys::Refused,
    )
    .expect("the format 39 record reads");
    let JournalRecord::Snapshot { engines, hash, mount_pnl_peaks, takes, modifies, .. } = &record
    else {
        panic!("a Snapshot")
    };
    // a row of 17 positions, from before the account rules' peaks (position 17): it reads no peak, and no modify
    assert!(mount_pnl_peaks.is_empty(), "a Snapshot from before the field reads no peak");
    assert!(takes.is_empty(), "nor a flatten's take (position 18, format 48)");
    assert!(modifies.is_empty(), "a Snapshot from before the field reads no modify");
    let user = AccountRef::sole_account_of(Venue::User);
    let alt = AccountRef::from_word("sim#ALT").expect("a key");
    let binance = AccountRef::sole_account_of(Venue::Binance);
    let read: Vec<_> = engines.iter().map(|e| (e.venue, e.route_key, e.stand_in)).collect();
    assert_eq!(
        read,
        [
            (Venue::User, Some(user), true),
            (Venue::Sim, None, false),
            (Venue::Sim, Some(alt), false),
            (Venue::Sim, Some(alt), true),
            (Venue::Binance, Some(binance), true),
        ]
    );
    let words: Vec<_> = engines.iter().map(|e| e.route_word()).collect();
    let words: Vec<_> = words.iter().map(Option::as_deref).collect();
    assert_eq!(
        words,
        [
            Some("no-account#stopped"),
            None,
            Some("sim#ALT"),
            Some("sim#ALT#stopped"),
            Some("binance#stopped")
        ]
    );
    assert_eq!(*hash, 13_662_582_809_860_079_177, "the hash format 39 recorded");
    // in that build's words for a trade's charge (journal format 50): the replay of such a journal fences on it
    let before = vike_execution::state_hash_before_commission_names(engines);
    assert_eq!(before, *hash, "it fences the engines read back");
    assert_ne!(vike_execution::state_hash(engines), *hash, "this build's words hash another value");

    let (frame, payload) = write(&record, &mut SegmentDictionary::default());
    assert!(frame.is_empty());
    assert_eq!(hex(&payload), SNAPSHOT_STAND_INS_40, "format 40's bytes of the same record");
    assert!(!payload.windows(8).any(|w| w == b"#stopped"), "no stand-in is a word any more");
    round_trip(&record);
}
