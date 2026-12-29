//! The fallbacks, a dictionary that disagrees is refused, and the set the core journals (a row a later build widened).

use vike_execution::{Command, Ingest, MarginUpdate};
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::events::{CancelCause, TradeId};
use vike_model::orders::client_id::OrderIdKeyParts;
use vike_model::{
    ExerciseSpec, OrderAttributes, OrderBracket, OrderClientId, OrderCombo, OrderComboLeg,
    OrderList, OrderListLeg, OrderReleasePrice, OrderReleasePriceSide, OrderStopAdjust, OrderType,
    TimeInForce, Venue,
};
use vike_order_sessions::test_support::{key, table};

use super::super::dictionary::{DictKind, SegmentDictionary};
use super::super::fields::{A, F, Get, I, JournalCodec, List, O, Opt, Put, R, S, T, Ty, V};
use super::super::records::{
    apply_dictionary_frame, decode_record, encode_dictionary_frame, encode_record,
};
use super::super::wire::{CodecError, Dec, Enc};
use super::values::{COMMAND_CODES, INGEST_CODES, command_of, ingest_of};
use super::{CANCEL_CAUSE, Gen, coded, row_bytes, through, varint, write};
use crate::record::{JournalRecord, JournalStrategyFile};

// ---- the fallbacks ---------------------------------------------------------------------------------------------------

/// Every cancel cause through the journal's `Cause` position writes its code's bytes and reads back as itself, the
/// codes after `VenueUnknown`'s 24 too (`golden_code_tables` pins each code's bytes); a code this build does not know
/// reads `Unstated`.
#[test]
fn every_cancel_cause_reads_back_through_its_code() {
    use super::tables::Cause;
    let venue_unknown = (CancelCause::VenueUnknown, 24);
    for (cause, code) in CANCEL_CAUSE.iter().chain([&venue_unknown]) {
        let (bytes, back) = through::<Cause, CancelCause>(cause);
        assert_eq!((bytes, back), (varint(*code), *cause), "{cause:?}");
    }
    let (later, dict) = (varint(28), SegmentDictionary::default());
    let read = <Cause as Get<CancelCause>>::get(&mut Dec::new(&later, &dict)).expect("decodes");
    assert!(read.is_unstated(), "a later code: {read:?}");
}

#[test]
fn a_venue_off_the_roster_is_its_word_and_a_roster_venue_its_code() {
    assert_eq!(through::<V, String>(&"binance".into()), (vec![1], "binance".to_owned()));
    assert_eq!(
        through::<V, String>(&"sim".into()),
        (vec![0xff, 0x01], "sim".to_owned()),
        "code 255, the shared table's (`vike_model::Venue::code`)"
    );
    assert_eq!(through::<V, String>(&"nosuchvenue".into()), (vec![0, 1], "nosuchvenue".to_owned()));
    assert_eq!(
        through::<V, String>(&"Bybit".into()),
        (vec![0, 1], "Bybit".to_owned()),
        "the lookup is exact"
    );
    assert_eq!(through::<V, Venue>(&Venue::Hyperliquid), (vec![14], Venue::Hyperliquid));
}

/// **A command whose venue was text, written with a word off the roster, no longer reads** (t2-exec2): its field is a
/// typed `Venue` now, so the record is refused and the walk ends there, as a typed `OrderRequest` or `FillEvent` venue
/// already was. While the field was text such a record read and went nowhere (`RECON skipped`, `PARAMS REFUSED`).
/// the CI box's journals held no such word when the fields were typed (every venue word a roster word), and no writer
/// can write one now.
#[test]
fn a_command_whose_venue_word_is_off_the_roster_is_refused() {
    let (mut out, mut dict, keys) = (Vec::new(), SegmentDictionary::default(), table());
    let mut w = Enc { out: &mut out, dict: &mut dict, sessions: Some(&keys) };
    // `MarginUpdate`'s row as a build that held the venue as text wrote it: the word, then the symbol and the rate
    let mut row = w.begin_row(3);
    row.put::<V, String>(&mut w, &"nosuchvenue".to_owned()).expect("the text's bytes");
    row.put::<super::fields::S, Symbol>(&mut w, &Symbol::new("BTCUSDT")).expect("a symbol");
    row.put::<super::fields::F, f64>(&mut w, &0.1).expect("a rate");
    w.end_row(row);
    let mut r = Dec { keys: crate::codec::wire::DecKeys::Table(&*keys), ..Dec::new(&out, &dict) };
    assert_eq!(MarginUpdate::get_coded(&mut r).err(), Some(CodecError::UnknownCode));
}

/// **A typed order group writes the bytes its text form wrote**: the venue and the symbol of a bracket, an order
/// list, a combo and an exercise, a combo leg's symbol and a release's price venue, each a roster word, against the
/// same row put from the text fields these types held before they were typed.
#[test]
fn a_typed_order_group_writes_the_bytes_its_text_form_wrote() {
    let (no_account, no_id, no_price) = (None::<AccountLabel>, None::<OrderClientId>, None::<f64>);
    let bracket = OrderBracket {
        venue: Venue::Bybit,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        entry_price: None,
        stop_loss: 90.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let text = row_bytes(|w| {
        super::wire::put_row!(w;
            V => "bybit", S => "BTCUSDT", I => &1i32, F => &1.0, Opt<F> => &no_price, F => &90.0, F => &110.0,
            Opt<A> => &no_account, Opt<O> => &no_id,
        );
        Ok(())
    });
    assert_eq!(coded(&bracket), text, "a bracket");

    let list = OrderList {
        venue: Venue::Binance,
        symbol: "ETHUSDT".into(),
        legs: Vec::new(),
        account: None,
    };
    let text = row_bytes(|w| {
        super::wire::put_row!(w;
            V => "binance", S => "ETHUSDT", List<Ty> => &Vec::<OrderListLeg>::new(), Opt<A> => &no_account,
        );
        Ok(())
    });
    assert_eq!(coded(&list), text, "an order list");

    let exercise = ExerciseSpec {
        venue: Venue::Deribit,
        symbol: "BTC-27DEC24-100000-C".into(),
        qty: 2.0,
        account: None,
    };
    let text = row_bytes(|w| {
        super::wire::put_row!(w;
            V => "deribit", S => "BTC-27DEC24-100000-C", F => &2.0, Opt<A> => &no_account,
        );
        Ok(())
    });
    assert_eq!(coded(&exercise), text, "an exercise");

    let leg = |symbol: &str, ratio| OrderComboLeg { symbol: symbol.into(), ratio, limit: None };
    let text = row_bytes(|w| {
        super::wire::put_row!(w; S => "SPY", I => &1i32, Opt<F> => &no_price);
        Ok(())
    });
    assert_eq!(coded(&leg("SPY", 1)), text, "a combo leg");
    let legs = vec![leg("SPY", 1), leg("QQQ", -1)];
    let combo = OrderCombo {
        venue: Venue::Ibkr,
        side: 1,
        qty: 3.0,
        legs: legs.clone(),
        net_limit: Some(0.25),
        time_in_force: TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };
    let text = row_bytes(|w| {
        super::wire::put_row!(w;
            V => "ibkr", I => &1i32, F => &3.0, List<Ty> => &legs, Opt<F> => &Some(0.25),
            Ty => &TimeInForce::Gtc, Opt<A> => &no_account, Opt<O> => &no_id,
        );
        Ok(())
    });
    assert_eq!(coded(&combo), text, "a combo");

    let price = OrderReleasePrice {
        symbol: "BTCUSDT".into(),
        level: 100.0,
        side: OrderReleasePriceSide::Below,
        venue: Some(Venue::Binance),
    };
    let text = row_bytes(|w| {
        super::wire::put_row!(w;
            S => "BTCUSDT", F => &100.0, Ty => &OrderReleasePriceSide::Below,
            Opt<V> => &Some("binance".to_owned()),
        );
        Ok(())
    });
    assert_eq!(coded(&price), text, "a release's price read on another venue");
}

#[test]
fn a_route_word_that_does_not_re_render_is_kept_as_its_word() {
    assert_eq!(through::<R, String>(&"binance".into()), (vec![1, 0], "binance".to_owned()));
    assert_eq!(through::<R, String>(&"bybit#ALT".into()), (vec![2, 1], "bybit#ALT".to_owned()));
    for odd in ["binance#lower", "sim#DEFAULT", "nosuchvenue", "binance#"] {
        assert_eq!(through::<R, String>(&odd.into()), (vec![0, 1], odd.to_owned()), "{odd}");
    }
    let account =
        AccountRef { venue: Venue::Okx, label: AccountLabel::parse("B2").expect("label") };
    assert_eq!(through::<R, AccountRef>(&account), (vec![3, 1], account));
}

#[test]
fn both_trade_id_shapes_read_back_exact() {
    let paper = TradeId::paper(key("deadbeef17"), 3);
    let (bytes, back) = through::<T, TradeId>(&paper);
    assert_eq!((bytes[0], bytes[1]), (0, 1), "a paper id: its order as numbers, then its count");
    assert_eq!(back, paper);
    let venue = TradeId::new("8812-x").expect("text");
    assert_eq!(through::<T, TradeId>(&venue), ([&[1u8, 6][..], b"8812-x"].concat(), venue));
    assert_eq!(through::<T, String>(&"paper-deadbeef17-3".into()).1, "paper-deadbeef17-3");
    assert_eq!(
        through::<T, String>(&String::new()),
        (vec![1, 0], String::new()),
        "an empty text field"
    );
}

#[test]
fn a_digest_that_is_not_lowercase_hex_is_kept_as_its_text() {
    let sha = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    let (bytes, back) = through::<super::fields::Hex32, String>(&sha.into());
    assert_eq!((bytes.len(), bytes[0], back.as_str()), (33, 0, sha));
    for odd in
        ["NOT-HEX", "9F86D081884C7D659A2FEAA0C55AD015A3BF4F1B2B0B822CD15D6C15B0F00A08", "abc"]
    {
        let (bytes, back) = through::<super::fields::Hex32, String>(&odd.into());
        assert_eq!((bytes[0], back.as_str()), (1, odd));
    }
    let id = "0123456789abcdef0123456789abcdef";
    assert_eq!(through::<super::fields::Hex16, String>(&id.into()).0.len(), 17);
}

#[test]
fn an_order_type_this_build_does_not_know_is_its_word() {
    let odd = OrderType::Unrecognized("iceberg_v9".into());
    assert_eq!(through::<Ty, OrderType>(&odd).1, odd);
}

#[test]
fn our_order_client_ids_are_numbers_and_every_other_id_its_bytes() {
    // v1: the session and the sequence
    let (bytes, back) = through::<O, OrderClientId>(&OrderClientId::new("deadbeef17"));
    assert_eq!((bytes, back.as_str()), (vec![1, 1, 0, 17, 0], "deadbeef17"));
    let (bytes, _) = through::<O, OrderClientId>(&OrderClientId::new("westVdeadbeef123"));
    assert_eq!(bytes, [1, 1, 0, 123, 0], "an instance origin rides its session");
    // v2: the labels around the base36 number
    for (id, prefix) in [("E000000k3x9q2m7d1p4OL", "E000000"), ("E000007k3x9q2m7d1p5OL", "E000007")]
    {
        let parts = OrderIdKeyParts::split(id).expect("a v2 id splits");
        assert_eq!((parts.prefix, parts.form, parts.suffix), (prefix, 12, "OL"));
        let (bytes, back) = through::<O, OrderClientId>(&OrderClientId::new(id));
        assert_eq!((bytes[0], back.as_str()), (1, id));
    }
    // a core's arm id, under a v2 session too (whose prefix no key holds inline): numbers all the same
    let (bytes, back) = through::<O, OrderClientId>(&OrderClientId::new("Wk3x9q2m7d1p4a42"));
    assert_eq!((bytes, back.as_str()), (vec![1, 1, 0, 42, 0], "Wk3x9q2m7d1p4a42"));
    // every id we did not mint, and every id the split misreads, is its bytes
    for id in [
        "0x3fa9c1d2e3f40516",
        "EXT-ORD-12",
        "deadbeef017",
        "deadbeef",
        "sess1234",
        "ünïcode-id",
        "deadbeefa042",
    ] {
        let (bytes, back) = through::<O, OrderClientId>(&OrderClientId::new(id));
        assert_eq!((bytes[0], back.as_str()), (2, id), "{id}");
    }
    assert_eq!(
        through::<O, OrderClientId>(&OrderClientId::new("")),
        (vec![0], OrderClientId::new(""))
    );
}

// ---- a dictionary that disagrees is refused ------------------------------------------------------------------------

/// A dictionary frame of `(kind, id, word)` entries, as raw bytes.
fn dictionary_frame(entries: &[(u8, u64, &str)]) -> Vec<u8> {
    let mut out = vec![0xc1, 0xff];
    let mut w = Enc { out: &mut out, dict: &mut SegmentDictionary::default(), sessions: None };
    w.u(entries.len() as u64);
    for (kind, id, word) in entries {
        w.byte(*kind);
        w.u(*id);
        w.bytes(word.as_bytes());
    }
    out
}

/// The table over ONE word buffer: a word has one id per kind, a word another kind holds is another entry, and
/// `truncate` forgets the words past it (their ids and their text) so the next word takes the next id again.
#[test]
fn a_table_gives_a_word_one_id_and_truncate_forgets_the_words_past_it() {
    let mut dict = SegmentDictionary::default();
    assert_eq!(dict.id_for(DictKind::Symbol, ""), 0, "the null word");
    assert_eq!(dict.id_for(DictKind::Symbol, "BTCUSDT.P"), 1);
    assert_eq!(dict.id_for(DictKind::Mount, "BTCUSDT.P"), 2, "another kind, another entry");
    assert_eq!(dict.id_for(DictKind::Symbol, "BTCUSDT.P"), 1);
    assert_eq!(dict.id_for(DictKind::Name, "ab"), 3);
    assert_eq!(dict.word(DictKind::Mount, 2), Ok("BTCUSDT.P"));
    assert_eq!(dict.word(DictKind::Name, 3), Ok("ab"));
    assert_eq!(dict.word(DictKind::Symbol, 2), Err(CodecError::WrongKind));
    dict.truncate(1);
    assert_eq!(dict.len(), 1);
    assert_eq!(dict.word(DictKind::Mount, 2), Err(CodecError::UndefinedId));
    assert_eq!(dict.id_for(DictKind::Name, "c"), 2, "the next id again");
    assert_eq!(dict.id_for(DictKind::Mount, "BTCUSDT.P"), 3, "a forgotten word is defined anew");
    assert_eq!(dict.word(DictKind::Name, 2), Ok("c"));
    assert_eq!(dict.word(DictKind::Symbol, 1), Ok("BTCUSDT.P"));
    dict.truncate(5);
    assert_eq!(dict.len(), 3, "past the end forgets nothing");
    // a reader's table keeps the first id of a word it meets twice
    let mut read = SegmentDictionary::default();
    apply_dictionary_frame(&dictionary_frame(&[(5, 1, "x"), (5, 2, "x")]), &mut read)
        .expect("dense");
    assert_eq!(read.id_for(DictKind::Name, "x"), 1);
    assert_eq!(read.word(DictKind::Name, 2), Ok("x"));
}

#[test]
fn a_dictionary_entry_out_of_order_or_bound_twice_is_refused() {
    let mut dict = SegmentDictionary::default();
    let rebind = dictionary_frame(&[(1, 1, "BTCUSDT.P"), (1, 1, "BTCUSDT.P")]);
    assert_eq!(
        apply_dictionary_frame(&rebind, &mut dict),
        Err(CodecError::NotDense),
        "an id bound twice"
    );
    let mut dict = SegmentDictionary::default();
    assert_eq!(
        apply_dictionary_frame(&dictionary_frame(&[(1, 2, "ETH")]), &mut dict),
        Err(CodecError::NotDense)
    );
    let mut dict = SegmentDictionary::default();
    apply_dictionary_frame(&dictionary_frame(&[(1, 1, "BTC")]), &mut dict).expect("dense");
    assert_eq!(
        apply_dictionary_frame(&dictionary_frame(&[(1, 1, "ETH")]), &mut dict),
        Err(CodecError::NotDense),
        "a later frame cannot rebind an id either"
    );
    assert_eq!(
        apply_dictionary_frame(&dictionary_frame(&[(9, 2, "x")]), &mut dict),
        Err(CodecError::UnknownCode)
    );
}

/// A `Command` naming one symbol, written into a table that defines it.
fn symbol_command(symbol: &str) -> (Vec<u8>, Vec<u8>) {
    let record = JournalRecord::Command {
        sequence: 1,
        now_ms: 2,
        message: Ingest::Command(Command::SetMargin(Box::new(MarginUpdate {
            venue: Venue::Bybit,
            symbol: symbol.into(),
            initial_margin_requirement: 0.1,
        }))),
    };
    write(&record, &mut SegmentDictionary::default())
}

#[test]
fn a_reference_the_scope_never_defined_or_of_another_kind_is_refused() {
    let (frame, payload) = symbol_command("BTCUSDT.P");
    assert_eq!(
        decode_record(
            &payload,
            &SegmentDictionary::default(),
            crate::codec::wire::DecKeys::Refused
        )
        .err(),
        Some(CodecError::UndefinedId)
    );
    let mut wrong_kind = SegmentDictionary::default();
    apply_dictionary_frame(&dictionary_frame(&[(4, 1, "BTCUSDT.P")]), &mut wrong_kind)
        .expect("dense");
    assert_eq!(
        decode_record(&payload, &wrong_kind, crate::codec::wire::DecKeys::Refused).err(),
        Some(CodecError::WrongKind),
        "a mount is no symbol"
    );
    let mut right = SegmentDictionary::default();
    apply_dictionary_frame(&frame, &mut right).expect("dense");
    let back =
        decode_record(&payload, &right, crate::codec::wire::DecKeys::Refused).expect("decodes");
    assert!(format!("{back:?}").contains("BTCUSDT.P"));
}

/// The stale-id case at the codec: a record written against one table, read against another that binds the same
/// id to ANOTHER instrument, reads the other instrument only when the tables are mixed up, which is exactly what one
/// table per segment rules out (the readers' half is `crate::read`'s cross-segment test); against a table that never
/// defined it, it is refused.
#[test]
fn an_id_resolves_only_in_the_scope_that_defined_it() {
    let (frame_btc, payload_btc) = symbol_command("BTCUSDT.P");
    let (frame_eth, _) = symbol_command("ETHUSDT.P");
    assert_eq!(frame_btc.len(), frame_eth.len(), "both define id 1");
    let mut eth = SegmentDictionary::default();
    apply_dictionary_frame(&frame_eth, &mut eth).expect("dense");
    let misread = decode_record(&payload_btc, &eth, crate::codec::wire::DecKeys::Refused)
        .expect("id 1 exists in the other table");
    assert!(
        format!("{misread:?}").contains("ETHUSDT.P"),
        "which is why a table never crosses a segment"
    );
}

#[test]
fn a_snapshot_resolves_through_its_own_entries_never_the_segments() {
    // a `Snapshot` whose `order_client_id_session` (position 1, a Name) names id 3, while it defines two entries
    let snapshot = |reference: u8| {
        let mut payload = vec![0xc1, 0x01, 7, 0, 2, 5, 1, 1, b'a', 5, 2, 1, b'b'];
        payload.extend_from_slice(&[5, 17, 0b10, 0, 0, reference]);
        payload
    };
    let mut segment = SegmentDictionary::default();
    apply_dictionary_frame(
        &dictionary_frame(&[(5, 1, "x"), (5, 2, "y"), (5, 3, "z")]),
        &mut segment,
    )
    .expect("dense");
    assert_eq!(
        decode_record(&snapshot(3), &segment, crate::codec::wire::DecKeys::Refused).err(),
        Some(CodecError::UndefinedId),
        "id 3 is the segment's"
    );
    let JournalRecord::Snapshot { order_client_id_session, .. } =
        decode_record(&snapshot(2), &segment, crate::codec::wire::DecKeys::Refused)
            .expect("id 2 is its own")
    else {
        panic!("a snapshot")
    };
    assert_eq!(order_client_id_session, "b", "its own entry, never the segment's `y`");
    // and its own words never land in the segment's table
    let mut writer = SegmentDictionary::default();
    let (frame, _) = write(&snapshot_with_session("deadbeef"), &mut writer);
    assert!(frame.is_empty(), "a Snapshot defines nothing in the segment");
    assert!(super::records::is_snapshot(&snapshot(2)), "a Snapshot is told by its first two bytes");
    assert!(!super::records::is_snapshot(&symbol_command("BTC").1), "and no other record is");
}

fn snapshot_with_session(session: &str) -> JournalRecord {
    JournalRecord::Snapshot {
        sequence: 1,
        now_ms: 2,
        engines: Vec::new(),
        order_client_id_session: session.into(),
        order_client_id_sequence: 0,
        arm_sequence: Some(0),
        order_emulation_arms: Vec::new(),
        contingencies: Vec::new(),
        mount_attribution: Vec::new(),
        gateway_cursors: Vec::new(),
        held_releases: Vec::new(),
        recent_order_client_ids: Vec::new(),
        emulated: Vec::new(),
        closed_trades: Vec::new(),
        awaiting_engines: Vec::new(),
        order_client_id_mounts: Vec::new(),
        order_client_id_past_sessions: Vec::new(),
        rebalances: Vec::new(),
        mount_pnl_peaks: Vec::new(),
        takes: Vec::new(),
        modifies: Vec::new(),
        hash: 9,
    }
}

// ---- the set the core journals, and a row a later build widened ----------------------------------------------------

/// The codec refuses exactly what the core never journals: every `Ingest` but the four it journals, and every `Command`
/// `Command::journaled_never` names; it writes every other `Command`. Every `Command` variant is drawn: the match in
/// [`command_variant`] stops this file compiling when one is added, and this test fails until it draws it.
#[test]
fn the_codec_refuses_what_the_core_never_journals() {
    let encoded = |message: Ingest| {
        let record = JournalRecord::Command { sequence: 1, now_ms: 2, message };
        let mut out = Vec::new();
        let mut dict = SegmentDictionary::default();
        let refusal = encode_record(&mut out, &record.as_record_ref(), &mut dict, Some(&table()));
        if refusal.is_err() {
            assert!(out.is_empty() && dict.len() == 0, "a refused record leaves nothing behind");
        }
        refusal
    };
    let refused = |message: Ingest| encoded(message) == Err(CodecError::Refused);
    use vike_execution::{MountSpec, TradingStatusFact};
    assert!(refused(Ingest::Market));
    assert!(refused(Ingest::TradingStatusFact(TradingStatusFact::HaltFile { engaged: true })));
    for code in INGEST_CODES {
        assert!(!refused(ingest_of(&mut Gen::fixed(), code)), "Ingest code {code} is written");
    }
    let never = [
        Command::ResumeVenue { venue: Venue::Bybit, force: false },
        Command::CancelReconcileOrder(1),
        Command::UnmountStrategy {
            controller_id: "c".into(),
            position: vike_model::UnmountPosition::Keep,
        },
        Command::UnlatchMount { mount_id: "m".into() },
        Command::ResumeMount { mount_id: "m".into() },
        Command::MountStrategy(Box::new(MountSpec {
            venue: Venue::Bybit,
            symbol: "BTCUSDT.P".into(),
            interval: BarInterval::from_word("1m").expect("an interval word"),
            account: None,
            controller_id: None,
            file: None,
            name: None,
            rhai: None,
            params: Default::default(),
            order_client_id_code: None,
        })),
    ];
    let written = COMMAND_CODES.map(|code| command_of(&mut Gen::fixed(), code));
    let mut drawn = [false; COMMAND_VARIANTS];
    for command in written.into_iter().chain(never) {
        let (variant, journaled_never) = (command_variant(&command), command.journaled_never());
        drawn[variant] = true;
        let want = if journaled_never { Err(CodecError::Refused) } else { Ok(()) };
        assert_eq!(
            encoded(Ingest::Command(command)),
            want,
            "`Command` variant {variant}: refused exactly when no build journals it, else written"
        );
    }
    assert_eq!(drawn, [true; COMMAND_VARIANTS], "every `Command` variant is drawn");
}

/// How many variants `Command` has: [`command_variant`]'s range.
const COMMAND_VARIANTS: usize = 19;

/// The index of `command`'s variant in its declaration order, below [`COMMAND_VARIANTS`]. EXHAUSTIVE: a variant added to
/// `Command` stops this file compiling until it has an index here, and a value in
/// `the_codec_refuses_what_the_core_never_journals`.
fn command_variant(command: &Command) -> usize {
    match command {
        Command::Order(_) => 0,
        Command::OrderOn(_) => 1,
        Command::Emulated(_) => 2,
        Command::Rebalance(_) => 3,
        Command::UpdateParams(_) => 4,
        Command::SetTradingState(_) => 5,
        Command::SetAccountTradingState { .. } => 6,
        Command::HoldAccount { .. } => 7,
        Command::ResumeVenue { .. } => 8,
        Command::SetMargin(_) => 9,
        Command::AdmitSymbol(_) => 10,
        Command::ReconcileReports(_) => 11,
        Command::ConfirmReconcile(_) => 12,
        Command::CancelReconcileOrder(_) => 13,
        Command::MountStrategy(_) => 14,
        Command::UnmountStrategy { .. } => 15,
        Command::UnlatchMount { .. } => 16,
        Command::ResumeMount { .. } => 17,
        Command::Shutdown => 18,
    }
}

/// A widened `JournalStrategyFile` row: what a later build that added a fourth position writes.
struct WidenedStrategyFile;
impl Put<JournalStrategyFile> for WidenedStrategyFile {
    fn is_empty(_: &JournalStrategyFile) -> bool {
        false
    }
    fn put(v: &JournalStrategyFile, w: &mut Enc<'_>) -> Result<(), CodecError> {
        let mut row = w.begin_row(4);
        row.put::<super::fields::Txt, _>(w, &v.path)?;
        row.put::<super::fields::Hex32, _>(w, &v.sha256)?;
        row.put::<super::fields::Opt<super::fields::U>, _>(w, &v.sdk)?;
        row.put::<super::fields::Txt, String>(w, &"a field this build does not know".into())?;
        w.end_row(row);
        Ok(())
    }
}

#[test]
fn a_row_a_later_build_widened_reads_its_known_positions() {
    let file = JournalStrategyFile { path: "s.rs".into(), sha256: "NOT-HEX".into(), sdk: Some(7) };
    let mut payload = vec![0xc1, 13, 5, 0];
    let mut dict = SegmentDictionary::default();
    let w = &mut Enc { out: &mut payload, dict: &mut dict, sessions: None };
    let mut row = w.begin_row(2);
    row.put::<super::fields::M, String>(w, &"m1".into()).expect("mount");
    row.put::<WidenedStrategyFile, _>(w, &file).expect("file");
    w.end_row(row);
    let mut frame = Vec::new();
    encode_dictionary_frame(&mut frame, &mut dict);
    let mut reader = SegmentDictionary::default();
    apply_dictionary_frame(&frame, &mut reader).expect("dense");
    let JournalRecord::StrategyFileMounted { mount_id, strategy_file, .. } =
        decode_record(&payload, &reader, crate::codec::wire::DecKeys::Refused)
            .expect("the known positions read")
    else {
        panic!("a strategy file record")
    };
    assert_eq!((mount_id.name(), strategy_file), ("m1", file));
}

#[test]
fn a_position_absent_from_an_older_row_reads_as_its_empty_value() {
    // `OrderAttributes` as a build that knew only its first position wrote it: n = 1, all_or_none set
    let bytes = [2u8, 1, 0b1];
    let empty = SegmentDictionary::default();
    let mut r = Dec::new(&bytes, &empty);
    let back = OrderAttributes::get_coded(&mut r).expect("an older row reads");
    assert_eq!(
        back,
        OrderAttributes { all_or_none: true, sweep_to_fill: false, discretionary_amount: None }
    );
    // a struct position is never empty: absent, it is refused (`OrderStopAdjust::to`, past this row's n)
    let older = [2u8, 1, 0];
    let mut r = Dec::new(&older, &empty);
    assert_eq!(OrderStopAdjust::get_coded(&mut r).err(), Some(CodecError::Missing));
}
