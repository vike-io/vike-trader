//! Golden bytes: one record of every kind pinned, and the positions a later build added to a row.

use vike_execution::rebalance::{RebalanceEnd, RebalanceEnded};
use vike_execution::{
    Command, EmulatedEnd, EmulatedStep, EmulatedVerb, EngineSnapshotAccount, Ingest, RebalanceStep,
    RebalanceVerb,
};
use vike_marketdata::Symbol;
use vike_model::events::CancelCause;
use vike_model::test_support::{key, table};
use vike_model::{OrderBracket, OrderCombo, OrderIntent, OrderStrategyId, Venue};

use super::super::dictionary::SegmentDictionary;
use super::super::fields::{Ty, V};
use super::super::records::decode_frame;
use super::super::wire::{CodecResult, Dec};
use super::record_values::{engine, record_of};
use super::values::{event_of, ingest_of, intent_of};
use super::{Gen, RECORD_CODES, hex, round_trip, through, unhex, write};
use crate::record::{
    JournalOrderTakeClose, JournalRecord, JournalSnapshotBarClock, JournalSnapshotClosedTrades,
};

// ---- golden bytes ----------------------------------------------------------------------------------------------------

/// One record of every kind, built from [`Gen::fixed`] into a fresh segment: `(code, its dictionary frame, its
/// payload)`. ⚠ A change here is a FORMAT change: these bytes are what format 39 is.
///
/// `record 4` and `record 5` moved with their SAMPLE, not their format, when their venue fields became `Venue`: the
/// draw's off-roster `nosuchvenue` (a `0` and a `Name` word) is `Venue::User` now (its code), so the word left the
/// frame and the ids after it moved down one. What the codec writes for a typed field is `TYPED_FIELD_PINS`'.
///
/// `record 1` moved with format 40 (B6b) and with its sample: its engine row's `n` is 31 (position 30, the stand-in
/// flag), and the draw's route word `nosuchvenue`, no account key, is a stand-in on `Venue::User`'s default account now
/// (its code at position 18, the flag's bitmap bit set), so the word left the record's dictionary and the ids after it
/// moved down one.
///
/// `record 1` moved again with journal format 41's typed accounts, and with its sample only: the draw's empty account
/// word is not a label, so it draws `AccountLabel::Default` now, the null word (id 0); the `""` entry left the
/// record's dictionary and `ALT` after it moved down one. A label writes the bytes its word wrote
/// (`the_addendum_fields_write_the_rows_their_words_wrote`).
///
/// `record 1` (its engine's deferred `OrderRejected`), `record 15` (the `ExecutionReport`), `record 18` (the
/// `DeniedRepeat`) and `command gateway event` moved with journal format 42 (SPEC_NO_TEXT §5): a refusal record writes
/// no words, so its words left the dictionary and the draws after them moved (`a_refusal_record_journals_no_words`
/// pins one row of each, before and after).
///
/// `record 1`, `record 16` and `record 17` moved with journal format 44 (`codec_format_44_tests`): a `Snapshot`'s
/// emulated and rebalance rows have one more trailing position (their law's row, absent for these documents), the
/// unverified window writes its causes and no words (its sample draws the words as a cause), and an unknown account
/// writes its cause beside the words a build before the step reads.
///
/// `record 1` and `snapshot count clock` moved with journal format 48 (D6) by one byte: a `Snapshot` row has one more
/// trailing position (`takes`, 18, absent for these documents then), so its count is `13` where it was `12`.
/// `record 19` is the `OrderTakeClose` a flatten's take writes; its take row's count is `0f` since the row's trailing
/// `owner` (12), `kept_stops` (13) and `watched` (14), all absent here, joined it. `record 1`'s take (its `Snapshot`'s
/// 18) moved by that count byte alone when `watched` joined: not a format step.
/// `record 1` moved with journal format 49: its engine row's `n` is 32 (position 31, the modify-chain members, absent
/// here: no byte, the bitmap's size unmoved), one byte.
/// `record 1` and every typed `Snapshot` pin moved with #4668's `modifies` (position 19, after D6's 18): the row's
/// count is `14`; `record 1`'s sample draws both lists now, a take at 18 and a modify at 19 (bitmap `ffab0f`), so its
/// `takes` is no longer absent; the pins' documents hold neither (their count byte alone moved).
///
/// `record 1` moved by its engine account row's `n` byte alone (19) when what a venue balance paid for took position
/// 18 (`EngineSnapshotAccount::paid_at_balance_sync`, absent at 0.0: no byte, the bitmap's size unmoved). Not a format
/// step: a build before it skips the trailing position, and a row without it reads 0.0. It moved by that byte alone
/// again (20) when what the venue holds less of a paid long took position 19 (`EngineSnapshotAccount::paid_shortfall`,
/// absent while empty), likewise. A different row from the `Snapshot`'s own 18 and 19 above: the two moves are each
/// one byte of their own row and touch no byte of the other's.
const GOLDEN: &[(&str, &str, &str)] = &[
    // GOLDEN-TABLE
    ("record 0", "", "c10003020301010b"),
    (
        "record 1",
        "",
        "c10107040f01010645555255534402020475736474010308ceb22d6c6162656c05040d77657374566465616462656566050507453030303030300506024f4c010705616c706861010832307861316232633364346535663630373138323933613462356336643765386639306131623263336434653566363037313802090455534443020a03425443050b086465616462656566030c024232040d08736d2d6274632d31030e03414c54040f0a7472656e642e72732332851114ffab0f018a0520efef7f6f0e010201900115b7ff1b0000000000000240000000000000f83f00000000000002400000000000000080000000000000594000000000000002400704000000000000594000000000000002400103000000000000024000000000000059400000000000000080120203000000000000f83f000000000000008001011a051b00000000000059400000000000000080000000000000f83f020805010104007b00da010adf01a20121bfeb55ff0101050cd8d1d1c9fdb6d0dd2406020108000000000000594007000000000000f83f0708010104007b000208ceb22d6c6162656c020000000000000240000000000000008001000102010000000000000002400302010e00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f0208ceb22d6c6162656c000000000000f83f0000000000000080010311060d020b646561646265656630313704010104007b00bf0114f7f70102010700000000000059400101000000000000594001010100000000000000800101ff010801130407000000000000f83f000000000000008001000000000000f83f0100000000000002400000000000005940010207000000000000008000000000000002400000000000005940020900000000000002400a000000000000f83f0200020b6465616462656566303137020000000000005940000000000000000080010676656e7565340000000000000080000000000000005940010108ceb22d6c6162656c010105616c70686101010676656e75653403000000000000008004fe0100020115051f030e000000000000008000000000000059400203010702040307040b0107028b01040b01050cd8d1d1c9fdb6d0dd24067a0bdf06020108000000000000f83f000000000000024000000000000000800153096f0101000000000000008000000000000059400000000000000080000000000000f83f000000000000024026040e0000000000005940000000000000f83f01120203000000000000024000000000000059400205616c706861007b040f0208ceb22d6c6162656c6b0baf030e0104000000000000f83f0000000000005940005309b501040000000000000080000000000000f83f000000000000024000000000000000802e040f000000000000f83f000000000000024000000000000059400112020300000000000000800000000000000240080c0d01c10106170104007b000205616c706861010208ceb22d6c6162656ca601217fbf57ff010104007b00fe01070e0000000000000240030000000000000240030e040208ceb22d6c6162656c010205616c706861010000000000000240000000000000f83f000000000000024001000102010000000000000059400302010e000000000000f83f0b02030300000000000059400a0306000000000000f83f00000000000002401e0203000000000000f83f021203050000000000000240000000000000008001490ddf1e0d000000000000008000000000000002400000000000005940000000000000f83f000000000000024003003030303316030512433a5c55736572735c6d655c732e726861690301020e0c03070200000000000000040501a8010203080ca20121bfeb55ff0101050cd8d1d1c9fdb6d0dd2406020108000000000000594007000000000000f83f0708010104007b000208ceb22d6c6162656c020000000000000240000000000000008001000102010000000000000002400302010e00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f0201050cd8d1d1c9fdb6d0dd2406020104007b0008018001051e0201420dff1f0708ceb22d6c6162656c04080300000000000059400e0200000000000002400000000000005940000000000000f83f00000000000000800000000000000240013109ff010305616c70686104080300000000000002400000000000005940000000000000f83f0b02030000000000000002400504070e0208010104007b00000140060e08ceb22d6c6162656c033384a56368696c64a8ceb22d6c6162656ca870726f6772657373cb3fe0000000000000a4736c6f7407a573746570739301fea17803000000000000000100000000000000008001d9020fef0f020705020e0000000000005940000000000000f83f010104007b00010205616c70686100000000000059400201050cd8d1d1c9fdb6d0dd2406020b6465616462656566303137028b01040b01050cd8d1d1c9fdb6d0dd24067a0bdf06020108000000000000f83f000000000000024000000000000000800153096f0101000000000000008000000000000059400000000000000080000000000000f83f000000000000024026040e0000000000005940000000000000f83f01120203000000000000024000000000000059400205616c706861007b040f0208ceb22d6c6162656c6b0baf030e0104000000000000f83f0000000000005940005309b501040000000000000080000000000000f83f000000000000024000000000000000802e040f000000000000f83f000000000000024000000000000059400112020300000000000000800000000000000240080c0d010104007b0001cb01077f040e0f01050cd8d1d1c9fdb6d0dd2406020b6465616462656566303137a10121ffeb55ff010205616c7068610e0104000000000000008001000000000000008000000000000059400708010104007b000205616c706861020000000000000080000000000000f83f01000102010000000000000000800302010e00000000000002400b02030300000000000000800a03060000000000000240000000000000f83f1e0203000000000000024002120305000000000000f83f0000000000005940040000000000000080",
    ),
    (
        "record 2",
        "c1ff03050107453030303030300502024f4c0303024232",
        "c10203021203060201010cd8d1d1c9fdb6d0dd24020803",
    ),
    (
        "record 3",
        "c1ff0205010d77657374566465616462656566010208ceb22d6c6162656c",
        "c1030302b1010305a601217fbf57ff010101007b00fe01020e0000000000000080030000000000000080030e040205616c706861010208ceb22d6c6162656c0100000000000000800000000000005940000000000000008001000102010000000000000002400302010e00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f0205616c706861",
    ),
    (
        "record 4",
        "c1ff010101323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138",
        "c10403025901015603070e021c040ffe0100000000000002400000000000005940000000000000f83f1c040fff0100000000000002400000000000005940000000000000f83f0116051fff01010100000000000002400000000000005940",
    ),
    (
        "record 5",
        "c1ff0205010d77657374566465616462656566010208ceb22d6c6162656c",
        "c10503027c02030101007b00740bbf03fe01020e000000000000008000000000000059400000000000000080005309b5010400000000000059400000000000000240000000000000f83f00000000000059402e040f0000000000000240000000000000f83f0000000000000080011202030000000000005940000000000000f83f",
    ),
    (
        "record 6",
        "c1ff0205010d77657374566465616462656566010205616c706861",
        "c1060302c60104070101007b000000000000000080b50121ffdaeff6010208ceb22d6c6162656c020205000000000000f83f02000000000000f83f000000000000024004020208ceb22d6c6162656c0101007b0000000000000000f83f0000000000000240000000000000f83f000000000000024001040303020e0001000000000000000080000000000000f83f0b02030300000000000059400a0306000000000000f83f00000000000002401e0203000000000000f83f0212030500000000000002400000000000000080",
    ),
    ("record 7", "c1ff0105010d77657374566465616462656566", "c10703020701010101007b00"),
    (
        "record 8",
        "c1ff0305010d77657374566465616462656566010208ceb22d6c6162656c030303414c54",
        "c1080302ac010305a601217fbf57ff010101007b00fe01020e0000000000000080030000000000000080030e040205616c706861010208ceb22d6c6162656c0100000000000000800000000000005940000000000000008001000102010000000000000002400302010e00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f0403",
    ),
    ("record 9", "c1ff0105010d77657374566465616462656566", "c10903020802030101007b0004"),
    ("record 10", "", "c10a030208020205616c706861"),
    // B8 (spec B, 2026-12-12): `n` 6, position 2 (`missing`) absent, 4 the series `hyperliquid:EURUSD:60t` (`0e 01
    // 02`: a code, a Symbol id, a Name id), 5 the input `(sm-btc-1, vix)` (`03 04`: a Mount id, a Name id); the row
    // before it is `MOMENT_BEFORE_B8`
    (
        "record 12",
        "c1ff04010106455552555344050203363074040308736d2d6274632d31050403766978",
        "c10c03020c063b020401010e0102010304",
    ),
    ("record 13", "", "c10d03020e02020b030201074e4f542d484558"),
    (
        "record 14",
        "c1ff010101323078613162326333643465356636303731383239336134623563366437653866393061316232633364346535663630373138",
        "c10e03021b040eff0101150307000000000000e83fc0a907000000000000e03f",
    ),
    (
        "record 15",
        "c1ff04010106455552555344050207453030303030300503024f4c02040475736474",
        "c10f03026f01016c10f796070400020101020cd8d1d1c9fdb6d0dd240308ceb22d6c6162656c303030332d08ff0e00000000000059400301000000000000f83f00000000000002400000000000005940000000000000f83f1a040f0105616c706861000000000000008004000000000000f83f18",
    ),
    (
        "record 16",
        "c1ff02050107453030303030300502024f4c",
        "c11003025608b70120303132333435363738394142434445463031323334353637383941424344454602040e0201010cd8d1d1c9fdb6d0dd2402020b646561646265656630313701120203fc946adeaeff08d5010405616c706861",
    ),
    (
        "record 17",
        "",
        "c1110302530101014f051bff0100366e6f74206b6e6f776e3a2061206e65776572206275696c64206a6f75726e616c656420776879206173206120636175736520636f646512020343456f6e05eb91f6010405616c706861",
    ),
    (
        "record 18",
        "c1ff02010132307861316232633364346535663630373138323933613462356336643765386639306131623263336434653566363037313805020d576b33783971326d3764317034",
        "c11203021001010d0dce0fff010102070408020107",
    ),
    (
        "record 19",
        "c1ff08010108ceb22d6c6162656c030203414c5405030d77657374566465616462656566050407453030303030300505024f4c0106064555525553440307024232040808736d2d6274632d31",
        "c1130302e0020101dc020fef0f020105020200000000000002400000000000005940010103007b00010208ceb22d6c6162656c00000000000002400201040cd8d1d1c9fdb6d0dd2405020b6465616462656566303137028e01040b01040cd8d1d1c9fdb6d0dd24057d0bdf0602060800000000000059400000000000000080000000000000f83f0153096f0101000000000000f83f0000000000000240000000000000f83f0000000000005940000000000000008026040e0000000000000240000000000000594001120203000000000000008000000000000002400208ceb22d6c6162656c0078040f0205616c7068616b0baf030e060400000000000059400000000000000240005309b50104000000000000f83f00000000000059400000000000000080000000000000f83f2e040f00000000000059400000000000000080000000000000024001120203000000000000f83f0000000000000080080708010103007b00",
    ),
    (
        "command fill",
        "c1ff04050107453030303030300502024f4c01030645555255534402040475736474",
        "c100298080dfc5db664b01010000460dff1f00020b64656164626565663031370201010cd8d1d1c9fdb6d0dd24020203080000000000005940000000000000f83f0000000000000080040002000000000000594001",
    ),
    (
        "command gateway event",
        "c1ff01030103414c54",
        "c100298080dfc5db66280101012403070311060d020b6465616462656566303137040102010c030702000000000000000405",
    ),
    (
        "command submit",
        "c1ff02010108ceb22d6c6162656c05020d77657374566465616462656566",
        "c100298080dfc5db66b6010101040000af0121ffdaeff6010205616c7068610201050000000000005940020000000000005940000000000000008004020205616c7068610102007b0000000000000000594000000000000000800000000000005940000000000000008001040303010e000100000000000000f83f00000000000059400b02030300000000000002400a0306000000000000594000000000000000801e02030000000000005940021203050000000000000080000000000000f83f",
    ),
    // `bar_clock`'s position 3 (the owner's «да», 2026-12-02): `07 04 0b c427 01 8425` is the clock row, n 4, bitmap
    // positions 0, 1 and 3 (`bar_ms` 0 is absent), the width 2 370 last
    (
        "snapshot count clock",
        "",
        "c101298080dfc5db660205010864656164626565660402016d1c140e0801010900010b05110207040bc4270184250700000000000000",
    ),
    // an arm id as numbers (§5.6.1, the owner's «A да» of 2026-12-02): `Wk3x9q2m7d1p4a42` is the name word
    // `Wk3x9q2m7d1p4a` (id 1, defined once per segment) and `01 01 00 2a 00` (ours, prefix 1, decimal, 42, no suffix),
    // where its text was `02 10` and 16 bytes
    ("arm id", "c1ff0105010e576b33783971326d376431703461", "c107298080dfc5db660701010101002a00"),
    // every intent naming an order by its id, pinned from the build whose ids were TEXT; a key writes
    // these same bytes (a foreign id as its text, ours as numbers), so they hold across the type change
    ("intent cancel", "", "c100298080dfc5db660c010104000202054558542d39"),
    (
        "intent cancel batch",
        "c1ff0105010e576b33783971326d376431703461",
        "c100298080dfc5db661201010400030202054558542d390101002a00",
    ),
    (
        "intent modify",
        "c1ff0105010e576b33783971326d376431703461",
        "c100298080dfc5db661d010104000417040b0101002a0000000000000000400000000000e05740",
    ),
    ("intent confirm", "", "c100298080dfc5db660c010104000502054558542d39"),
    (
        "intent disarm",
        "c1ff0105010e576b33783971326d376431703461",
        "c100298080dfc5db660d010104000b0701010101002a00",
    ),
    (
        "intent bracket stem",
        "c1ff0101010742544355534454",
        "c100298080dfc5db663b010104000935097f01ff010102000000000000004000000000000059400000000000c057400000000000805b40020c627261636b65742d7374656d",
    ),
    (
        "intent order list",
        "c1ff020101074254435553445405020e576b33783971326d376431703461",
        "c100298080dfc5db666c010104000d660407ff0101031d0c8f080200000000000000400100000000000059400002054558542d391f0cd70f010000000000000040020000000000c0574000000201020102002a00210ccf0f010000000000000040010000000000405a40000002010102056c65672d32",
    ),
    (
        "intent combo",
        "c1ff020101014101020142",
        "c100298080dfc5db662f010104000c2908bf0402000000000000f03f02040303010204030302017b14ae47e17a843f0002076331636f6d626f",
    ),
    // format 41's law ends (SPEC_NO_TEXT §3.4): an emulated end's code 2 and its row (the cause's code, no error), and
    // a rebalance End row's positions 1 and 2 (the cause's code, the error's id and its two text params), 0 absent
    (
        "command emulated end",
        "c1ff0205010e576b33783971326d376431703461040208736d2d6274632d31",
        "c100298080dfc5db6613010104020e03070101002a0002010203020101",
    ),
    (
        "command rebalance end",
        "c1ff01040108736d2d6274632d31",
        "c100298080dfc5db664c0101040347040f01027262023e0306173a02035fdf49948795ae6f020410726562616c616e636520372028726229041b726573746172743a20696e63726561736573206e6f742073656e7407",
    ),
];

/// The pinned records: one of every kind by its code, and a `Command` of each venue-event door and of an order.
fn golden_samples() -> Vec<(String, JournalRecord)> {
    let mut samples: Vec<(String, JournalRecord)> = RECORD_CODES
        .iter()
        .map(|&code| (format!("record {code}"), record_of(&mut Gen::fixed(), code)))
        .collect();
    let command =
        |message| JournalRecord::Command { sequence: 41, now_ms: 1_764_633_600_000, message };
    samples.push(("command fill".into(), command(Ingest::Event(event_of(&mut Gen::fixed(), 0)))));
    samples.push(("command gateway event".into(), command(ingest_of(&mut Gen::fixed(), 1))));
    samples.push((
        "command submit".into(),
        command(Ingest::Command(Command::Order(intent_of(&mut Gen::fixed(), 0)))),
    ));
    samples.push(("snapshot count clock".into(), count_clock_snapshot()));
    for (label, command) in law_end_samples() {
        samples.push((
            label.into(),
            JournalRecord::Command {
                sequence: 41,
                now_ms: 1_764_633_600_000,
                message: Ingest::Command(command),
            },
        ));
    }
    samples.push((
        "arm id".into(),
        JournalRecord::OrderEmulationDisarmed {
            sequence: 41,
            now_ms: 1_764_633_600_000,
            arm_id: key("Wk3x9q2m7d1p4a42"),
        },
    ));
    samples.extend(id_samples());
    samples
}

/// One intent of each kind that names an order by its id, as a `Command` record: a foreign id and one of
/// ours (written as numbers), a batch of both, an arm, a bracket's stem, a list's legs and a combo's. Their bytes were
/// pinned while the ids were text (`OrderClientId`, `String`): a key writes the bytes its text wrote.
fn id_samples() -> Vec<(String, JournalRecord)> {
    let id = key;
    let (foreign, ours) = ("EXT-9", "Wk3x9q2m7d1p4a42");
    let command = |intent| JournalRecord::Command {
        sequence: 41,
        now_ms: 1_764_633_600_000,
        message: Ingest::Command(Command::Order(intent)),
    };
    let mut list = vike_model::build_ladder(&vike_model::LadderSpec {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        targets: vec![vike_model::LadderTarget { price: 105.0, qty: 2.0 }],
        account: None,
    })
    .expect("a ladder");
    for (leg, text) in list.legs.iter_mut().zip([foreign, ours, "leg-2"]) {
        leg.order_client_id = Some(id(text));
    }
    let bracket = OrderBracket {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: Some(id("bracket-stem")),
    };
    let combo_leg = |symbol: &str, ratio| vike_model::OrderComboLeg {
        symbol: symbol.into(),
        ratio,
        limit: None,
    };
    let combo = OrderCombo {
        venue: vike_model::Venue::Deribit,
        side: 1,
        qty: 1.0,
        legs: vec![combo_leg("A", 1), combo_leg("B", -1)],
        net_limit: Some(0.01),
        time_in_force: vike_model::TimeInForce::Gtc,
        account: None,
        order_client_id: Some(id("c1combo")),
    };
    let modify = OrderIntent::Modify {
        order_client_id: id(ours),
        new_qty: Some(2.0),
        new_price: None,
        new_trigger_price: Some(95.5),
    };
    [
        ("intent cancel", OrderIntent::Cancel(id(foreign))),
        ("intent cancel batch", OrderIntent::CancelBatch(vec![id(foreign), id(ours)])),
        ("intent modify", modify),
        ("intent confirm", OrderIntent::Confirm(id(foreign))),
        ("intent disarm", OrderIntent::DisarmConditional { arm_id: id(ours) }),
        ("intent bracket stem", OrderIntent::Bracket(Box::new(bracket))),
        ("intent order list", OrderIntent::OrderList(Box::new(list))),
        ("intent combo", OrderIntent::Combo(Box::new(combo))),
    ]
    .into_iter()
    .map(|(label, intent)| (label.to_string(), command(intent)))
    .collect()
}

/// Format 41's law ends (SPEC_NO_TEXT §3.4), canceled: an emulated parent's by its user (code 2, the cause alone) and a
/// rebalance's by the node with its error (the End row's positions 1 and 2), each under its own id.
fn law_end_samples() -> Vec<(&'static str, Command)> {
    let ended = RebalanceEnded::Stopped {
        name: "rebalance 7 (rb)".into(),
        why: "restart: increases not sent".into(),
    };
    vec![
        (
            "command emulated end",
            Command::Emulated(Box::new(EmulatedStep {
                parent: key("Wk3x9q2m7d1p4a42"),
                mount_id: Some("sm-btc-1".into()),
                verb: EmulatedVerb::End(EmulatedEnd::Canceled {
                    cause: CancelCause::User,
                    error: None,
                }),
            })),
        ),
        (
            "command rebalance end",
            Command::Rebalance(Box::new(RebalanceStep {
                mount_id: "sm-btc-1".into(),
                label: "rb".into(),
                verb: RebalanceVerb::End(RebalanceEnd::by_node(&ended)),
                id: OrderStrategyId::new(7),
            })),
        ),
    ]
}

/// A `Snapshot` holding one trade-count mount's ledger whose clock states its last bar's width: `bar_clock`'s position
/// 3 (`last_bar_width_ms`, the owner's «да» of 2026-12-02), pinned on its own.
pub(super) fn count_clock_snapshot() -> JournalRecord {
    let clock = JournalSnapshotBarClock {
        timestamp: 2_530,
        index: 1,
        bar_ms: 0,
        last_bar_width_ms: Some(2_370),
    };
    JournalRecord::Snapshot {
        sequence: 41,
        now_ms: 1_764_633_600_000,
        engines: Vec::new(),
        order_client_id_session: "deadbeef".into(),
        order_client_id_sequence: 9,
        arm_sequence: Some(0),
        order_emulation_arms: Vec::new(),
        contingencies: Vec::new(),
        mount_attribution: Vec::new(),
        gateway_cursors: Vec::new(),
        held_releases: Vec::new(),
        recent_order_client_ids: Vec::new(),
        emulated: Vec::new(),
        closed_trades: vec![JournalSnapshotClosedTrades {
            mount_id: "m".into(),
            bar_clock: Some(clock),
            ..Default::default()
        }],
        awaiting_engines: Vec::new(),
        order_client_id_mounts: Vec::new(),
        order_client_id_past_sessions: Vec::new(),
        rebalances: Vec::new(),
        mount_pnl_peaks: Vec::new(),
        takes: Vec::new(),
        modifies: Vec::new(),
        hash: 7,
    }
}

/// `EngineSnapshotAccount::paid_at_balance_sync`, the account row's position 18 (what a venue balance paid for), reads
/// back as written; a record without it (every golden one: `0.0` is absent) reads `0.0`.
#[test]
fn a_snapshots_paid_cost_round_trips_at_position_18() {
    let mut engine = engine(&mut Gen::fixed());
    engine.account.paid_at_balance_sync = 9_250.5;
    let record = JournalRecord::Snapshot {
        sequence: 41,
        now_ms: 1_764_633_600_000,
        engines: vec![engine],
        order_client_id_session: "deadbeef".into(),
        order_client_id_sequence: 9,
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
        hash: 7,
    };
    round_trip(&record);
}

/// **Position 18 is the account row's last, and a build before it skips it** (the typed half of `record_compat_tests`'
/// `an_account_writes_its_paid_cost_only_when_it_paid_and_an_older_record_reads_zero`): written only when not zero, as the row's last bytes, so a reader of fewer
/// positions (a build before it reads 18) skips it to the row's `len` (`RowR::end`), and a row without it reads 0.0.
#[test]
fn an_engine_account_rows_paid_cost_is_its_last_position_and_a_shorter_reader_skips_it() {
    use super::wire::get_row;
    let mut account = engine(&mut Gen::fixed()).account;
    account.paid_at_balance_sync = 9_250.5;
    let (paid, back) = through::<Ty, EngineSnapshotAccount>(&account);
    assert_eq!(back.paid_at_balance_sync.to_bits(), 9_250.5_f64.to_bits());
    assert!(paid.ends_with(&9_250.5_f64.to_le_bytes()), "position 18 is the row's last bytes");
    let dict = SegmentDictionary::default();
    let shorter = |r: &mut Dec<'_>| -> CodecResult<(Venue,)> { Ok(get_row!(r; V)) };
    let mut r = Dec::new(&paid, &dict);
    assert_eq!(shorter(&mut r), Ok((account.venue,)));
    assert_eq!(
        r.at,
        paid.len(),
        "a reader of fewer positions skips the rest, position 18 with them"
    );
    account.paid_at_balance_sync = 0.0;
    let (unpaid, back) = through::<Ty, EngineSnapshotAccount>(&account);
    assert_eq!(back.paid_at_balance_sync.to_bits(), 0.0_f64.to_bits());
    assert!(unpaid.len() < paid.len(), "a row without position 18 writes none of its bytes");
}

/// `EngineSnapshotAccount::paid_shortfall`, the account row's position 19 (what the venue holds less of a paid long than
/// the book), reads back as written, after position 18; a row without it (every golden one: empty is absent) reads none
/// and writes none of its bytes (the typed half of `record_compat_tests`'
/// `an_account_writes_its_paid_shortfall_only_when_one_is_found_and_an_older_record_reads_none`).
#[test]
fn a_snapshots_paid_shortfall_round_trips_at_position_19() {
    let mut account = engine(&mut Gen::fixed()).account;
    account.paid_at_balance_sync = 9_250.5;
    let (without, _) = through::<Ty, EngineSnapshotAccount>(&account);
    account.paid_shortfall = vec![(Symbol::new("BTCUSDT"), 0.1), (Symbol::new("ETHUSDT"), -0.25)];
    let (with, back) = through::<Ty, EngineSnapshotAccount>(&account);
    let read: Vec<(String, u64)> =
        back.paid_shortfall.iter().map(|(s, q)| (s.to_string(), q.to_bits())).collect();
    assert_eq!(
        read,
        [("BTCUSDT".to_owned(), 0.1_f64.to_bits()), ("ETHUSDT".to_owned(), (-0.25_f64).to_bits())]
    );
    assert_eq!(back.paid_at_balance_sync.to_bits(), 9_250.5_f64.to_bits(), "position 18 unmoved");
    assert!(with.len() > without.len(), "an empty position 19 writes none of its bytes");
}

#[test]
fn golden_bytes_pin_one_record_of_every_kind() {
    let mut drift = Vec::new();
    for (label, record) in golden_samples() {
        let mut dict = SegmentDictionary::default();
        let (frame, payload) = write(&record, &mut dict);
        let pinned = GOLDEN.iter().find(|(l, _, _)| *l == label);
        if pinned.is_none_or(|(_, f, p)| *f != hex(&frame) || *p != hex(&payload)) {
            drift.push(format!("    (\"{label}\", \"{}\", \"{}\"),", hex(&frame), hex(&payload)));
        }
        round_trip(&record);
    }
    assert!(
        drift.is_empty(),
        "format 39's bytes moved; the table they are now:\n{}",
        drift.join("\n")
    );
}

/// **A take row's `kept_stops` is a trailing position** (D6, round 7): the row written before it (`record 19` with its
/// take row's count `0d`) reads it 0, and a take that kept a stop writes it and reads it back. A build before it
/// skips the position, as `a_row_a_later_build_widened_reads_its_known_positions` reads any widened row.
#[test]
fn a_take_row_from_before_kept_stops_reads_it_zero_and_a_kept_stop_round_trips() {
    let (_, frame, payload) =
        GOLDEN.iter().find(|(l, _, _)| *l == "record 19").expect("record 19 is pinned");
    let before = payload.replacen("dc020fef0f", "dc020def0f", 1);
    assert_ne!(before, *payload, "PREMISE: the take row's count");
    let mut reader = SegmentDictionary::default();
    assert!(matches!(decode_frame(&unhex(frame), &mut reader, &table()), Ok(None)));
    let back = decode_frame(&unhex(&before), &mut reader, &table()).expect("it reads");
    let Some(JournalRecord::OrderTakeClose { sequence, now_ms, take }) = back else {
        panic!("a take: {back:?}")
    };
    assert_eq!(take.kept_stops, 0.0);
    let take = JournalOrderTakeClose { kept_stops: 4.0, ..take };
    round_trip(&JournalRecord::OrderTakeClose { sequence, now_ms, take });
}

/// **A take row's `watched` is a trailing position** (S3's 4c): the row written before it (`record 19` with its take
/// row's count `0e`) reads it empty, and a take watching a kept move of each kind writes it and reads it back: a
/// cancel-first move's old order whose replacement is still to place (`(old, old)`) and a replace-first pair (`(old,
/// new)`). A build before it skips the position, as `a_row_a_later_build_widened_reads_its_known_positions` reads any
/// widened row.
#[test]
fn a_take_row_from_before_watched_reads_it_empty_and_a_watched_pair_round_trips() {
    let (_, frame, payload) =
        GOLDEN.iter().find(|(l, _, _)| *l == "record 19").expect("record 19 is pinned");
    let before = payload.replacen("dc020fef0f", "dc020eef0f", 1);
    assert_ne!(before, *payload, "PREMISE: the take row's count");
    let mut reader = SegmentDictionary::default();
    assert!(matches!(decode_frame(&unhex(frame), &mut reader, &table()), Ok(None)));
    let back = decode_frame(&unhex(&before), &mut reader, &table()).expect("it reads");
    let Some(JournalRecord::OrderTakeClose { sequence, now_ms, take }) = back else {
        panic!("a take: {back:?}")
    };
    assert!(take.watched.is_empty(), "{:?}", take.watched);
    let key = vike_model::test_support::key;
    let watched = vec![(key("c8"), key("c8")), (key("c9"), key("c10"))];
    let take = JournalOrderTakeClose { watched, ..take };
    round_trip(&JournalRecord::OrderTakeClose { sequence, now_ms, take });
}
