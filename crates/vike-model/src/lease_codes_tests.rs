use std::sync::Arc;

use serde_json::json;
use vike_marketdata::{OptionKind, OptionUnderlyingKind};

use super::{first_misread_place, serialize_coded};
use crate::events::RejectCause;
use crate::lease_names::{LeaseIn, LeaseOut, LeaseState};
use crate::order_sessions_table::OrderSessions;
use crate::orders::client_id::with_order_lease_naming;
use crate::{
    AccountTier, AssetClass, CommissionSchedule, ContingencyType, Contract, ContractCfdExpiry,
    ContractCfdProduct, ContractCfdUnderlying, ContractComboKind, ContractFutureDelivery,
    ContractFutureFamily, ContractFutureTenor, ContractOptionExerciseStyle, HaltAdmit,
    InstrumentNaming, MarginMode, Margining, NotionalKind, OrderCancelIntent, OrderPegAnchor,
    OrderReleasePriceSide, OrderStatus, OrderStopAdjustTo, StreamDelay, TriggerBy, VenueRead,
    VenueReadKind, Withhold,
};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(remote = "Self")]
enum Sample {
    Unit,
    New(u32),
    Pair(u8, u8),
    Named { a: u32 },
}

crate::lease_coded_enum!(Sample);

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Holder {
    sample: Sample,
    #[serde(with = "super::coded_result")]
    answer: Result<Sample, String>,
}

fn samples() -> Vec<Holder> {
    vec![
        Holder { sample: Sample::Unit, answer: Ok(Sample::New(5)) },
        Holder { sample: Sample::Pair(1, 2), answer: Err("no".into()) },
        Holder { sample: Sample::Named { a: 7 }, answer: Ok(Sample::Unit) },
    ]
}

/// **An enum of our vocabulary crosses a numbering scope as its place**, `[place, payload]` when it carries data, in
/// JSON and msgpack alike, and reads back as itself; everywhere else it is its derived words.
#[test]
fn a_coded_enum_is_its_place_in_a_numbering_scope_and_its_word_elsewhere() {
    let sessions = Arc::new(OrderSessions::new());
    let mut writer = Some(LeaseState::Out(Box::<LeaseOut>::default()));
    let mut reader = Some(LeaseState::In(Box::<LeaseIn>::default()));
    let coded: Vec<serde_json::Value> = samples()
        .iter()
        .map(|h| with_order_lease_naming(&sessions, &mut writer, || serde_json::to_value(h)))
        .collect::<Result<_, _>>()
        .expect("encodes");
    assert_eq!(coded[0], json!({"sample": 0, "answer": [0, [1, 5]]}));
    assert_eq!(coded[1], json!({"sample": [2, [1, 2]], "answer": [1, "no"]}));
    assert_eq!(coded[2], json!({"sample": [3, {"a": 7}], "answer": [0, 0]}));
    for (value, held) in coded.iter().zip(samples()) {
        let read: Holder = with_order_lease_naming(&sessions, &mut reader, || {
            serde_json::from_value(value.clone())
        })
        .expect("decodes");
        assert_eq!(read, held);
        let packed =
            with_order_lease_naming(&sessions, &mut writer, || rmp_serde::to_vec_named(&held))
                .expect("packs");
        let unpacked: Holder =
            with_order_lease_naming(&sessions, &mut reader, || rmp_serde::from_slice(&packed))
                .expect("unpacks");
        assert_eq!(unpacked, held);
    }
    let plain = serde_json::to_value(&samples()[0]).expect("encodes");
    assert_eq!(plain, json!({"sample": "Unit", "answer": {"Ok": {"New": 5}}}));
    let unknown = json!({"sample": 9, "answer": [0, 0]});
    let refused = with_order_lease_naming(&sessions, &mut reader, || {
        serde_json::from_value::<Holder>(unknown)
    });
    assert!(refused.is_err(), "a place this build does not declare is refused");
}

/// **`Sample`'s every variant, data ones too**, is written as its DECLARATION index and reads back as itself, in JSON
/// and msgpack. [`first_misread_place`] (below) is the guard of every coded enum; this is the one round trip that
/// also reaches a data variant, which a bare place cannot.
#[test]
fn every_variant_of_the_sample_is_written_at_its_index_and_reads_back_from_it() {
    // No `_` arm: a variant added to `Sample` does not compile here until its place is stated.
    fn declared_place(sample: &Sample) -> u64 {
        match sample {
            Sample::Unit => 0,
            Sample::New(_) => 1,
            Sample::Pair(..) => 2,
            Sample::Named { .. } => 3,
        }
    }
    let sessions = Arc::new(OrderSessions::new());
    let mut writer = Some(LeaseState::Out(Box::<LeaseOut>::default()));
    let mut reader = Some(LeaseState::In(Box::<LeaseIn>::default()));
    let every = [Sample::Unit, Sample::New(5), Sample::Pair(1, 2), Sample::Named { a: 7 }];
    for sample in every {
        let written =
            with_order_lease_naming(&sessions, &mut writer, || serde_json::to_value(&sample))
                .expect("encodes");
        let place = match &written {
            serde_json::Value::Array(pair) => pair[0].as_u64(),
            unit => unit.as_u64(),
        };
        assert_eq!(place, Some(declared_place(&sample)), "{sample:?} written as {written}");
        let read: Sample =
            with_order_lease_naming(&sessions, &mut reader, || serde_json::from_value(written))
                .expect("decodes");
        assert_eq!(read, sample, "JSON");
        let packed =
            with_order_lease_naming(&sessions, &mut writer, || rmp_serde::to_vec_named(&sample))
                .expect("packs");
        let unpacked: Sample =
            with_order_lease_naming(&sessions, &mut reader, || rmp_serde::from_slice(&packed))
                .expect("unpacks");
        assert_eq!(unpacked, sample, "msgpack");
    }
}

/// ⚠ **THE GUARD for a variant attribute that moves a place, over every coded enum of this crate** (a new
/// `lease_coded_enum!` or `binary_coded_enum!` invocation, or a hand-written `LeaseCoded` impl, is added to this list;
/// `vike-gatewayhub-client`'s `proto_tests` lists its own). The reader resolves a place through the derive's variant
/// list, which gains one entry per `#[serde(alias)]` and loses one per `skip_deserializing`, so either shifts every
/// later place onto another variant while the writer's index never moves: the two ends disagree silently. An enum
/// that takes either attribute has to fix the reader first.
///
/// **NOT guarded**: a bare place reads only a unit variant, so a data variant is seen only through the unit variants
/// after it. An enum with no unit variant is listed and checked for nothing, and so is every data variant with no unit
/// variant after it (`Contract`'s tail from `Fx` to `PredictionOutcome`).
#[test]
fn every_coded_enum_reads_each_place_as_the_variant_written_there() {
    macro_rules! agree {
        ($($t:ty),+ $(,)?) => {$(
            assert_eq!(first_misread_place::<$t>(), None, "{}", stringify!($t));
        )+};
    }
    agree!(
        Sample,
        AccountTier,
        RejectCause,
        NotionalKind,
        CommissionSchedule,
        MarginMode,
        OrderCancelIntent,
        HaltAdmit,
        TriggerBy,
        OrderReleasePriceSide,
        OrderStopAdjustTo,
        OrderPegAnchor,
        ContingencyType,
        StreamDelay,
        Withhold,
        VenueReadKind,
        VenueRead,
        AssetClass,
        Margining,
        Contract,
        ContractFutureTenor,
        ContractFutureDelivery,
        ContractFutureFamily,
        ContractOptionExerciseStyle,
        ContractComboKind,
        ContractCfdUnderlying,
        ContractCfdProduct,
        ContractCfdExpiry,
        InstrumentNaming,
        // Coded by hand-written impls, not the macros: `OrderStatus` rides every order event on the lease.
        OrderStatus,
        OptionKind,
        // The gatewayhub's option chain (protocol 8): an underlying's kind, by its field's codec.
        OptionUnderlyingKind,
        // The gatewayhub wire's (protocol 7): two by the macro, the presence by its field's codec.
        crate::GridSource,
        crate::ClockRisk,
        crate::CredentialPresence,
        // A result's label of which engine made it (a sweep's and a walk-forward's report and their wire twins).
        crate::run_request::engine::RunEngine,
    );
}

/// **The places the gatewayhub's frames carry for this crate's enums, pinned** (protocol 7): a place is the variant's
/// index in its declaration and is FORMAT, so a variant inserted or moved fails here, and a new one is appended to its
/// row. A known arming block is its place in `ArmingBlock::ALL` in a binary body, as on a lease, and a clock
/// declaration its code; a word this build does not know crosses as the text it is.
#[test]
fn the_gatewayhub_wires_places_are_pinned() {
    use crate::{ArmingBlock, ArmingBlockWire, ClockDeclarationKind, ClockRisk, GridSource};
    fn bytes<T: serde::Serialize>(value: &T) -> Vec<u8> {
        rmp_serde::to_vec_named(value).expect("encodes")
    }
    for (at, source) in
        [GridSource::InHand, GridSource::PerSymbolFetch, GridSource::NoGrid].into_iter().enumerate()
    {
        assert_eq!(bytes(&source), [at as u8], "{source:?}");
        assert_eq!(rmp_serde::from_slice::<GridSource>(&[at as u8]).expect("reads"), source);
    }
    for (at, risk) in [ClockRisk::SignedTimestamp, ClockRisk::NonceWindow, ClockRisk::NoTimestamp]
        .into_iter()
        .enumerate()
    {
        assert_eq!(bytes(&risk), [at as u8], "{risk:?}");
        assert_eq!(rmp_serde::from_slice::<ClockRisk>(&[at as u8]).expect("reads"), risk);
    }
    // JSON keeps the name, and a binary reader takes the name an older writer put there
    assert_eq!(serde_json::to_string(&GridSource::NoGrid).expect("encodes"), "\"NoGrid\"");
    assert_eq!(
        rmp_serde::from_slice::<ClockRisk>(&bytes(&"NonceWindow")).expect("reads"),
        ClockRisk::NonceWindow
    );
    // a place no variant holds is a decode error, never a default
    assert!(rmp_serde::from_slice::<GridSource>(&[3]).is_err());
    assert!(rmp_serde::from_slice::<ClockRisk>(&[3]).is_err());

    for (at, block) in ArmingBlock::ALL.into_iter().enumerate() {
        let wire = ArmingBlockWire::Known(block);
        assert_eq!(bytes(&wire), [at as u8], "{block:?}");
        assert_eq!(rmp_serde::from_slice::<ArmingBlockWire>(&[at as u8]).expect("reads"), wire);
        // the word an older writer put in a binary body still reads
        assert_eq!(
            rmp_serde::from_slice::<ArmingBlockWire>(&bytes(&block.word())).expect("reads"),
            wire
        );
    }
    let later = ArmingBlockWire::Unknown("a_later_block".to_string());
    assert_eq!(bytes(&later), bytes(&"a_later_block"), "an unknown word crosses as text");
    assert_eq!(rmp_serde::from_slice::<ArmingBlockWire>(&bytes(&later)).expect("reads"), later);

    for (code, kind) in
        [ClockDeclarationKind::Wired, ClockDeclarationKind::NotWired, ClockDeclarationKind::Absent]
            .into_iter()
            .enumerate()
    {
        assert_eq!(bytes(&kind), [code as u8], "{kind:?}");
        assert_eq!(
            rmp_serde::from_slice::<ClockDeclarationKind>(&[code as u8]).expect("reads"),
            kind
        );
        assert_eq!(
            serde_json::to_string(&kind).expect("encodes"),
            format!("{:?}", kind.word()),
            "JSON keeps the word"
        );
    }
    let measured = ClockDeclarationKind::Unknown("measured".to_string());
    assert_eq!(bytes(&measured), bytes(&"measured"), "an unknown word crosses as text");
    assert_eq!(
        rmp_serde::from_slice::<ClockDeclarationKind>(&bytes(&measured)).expect("reads"),
        measured
    );
    // a code of a newer peer reads as unknown, never as `Wired` and never an error of the arming table
    assert_eq!(
        rmp_serde::from_slice::<ClockDeclarationKind>(&[9]).expect("reads"),
        ClockDeclarationKind::Unknown("#9".to_string())
    );
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(remote = "Self")]
enum Aliased {
    A,
    #[serde(alias = "b")]
    B,
    C,
}

crate::lease_coded_enum!(Aliased);

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(remote = "Self")]
enum Skipped {
    A,
    #[serde(skip_deserializing)]
    B,
    C,
}

crate::lease_coded_enum!(Skipped);

/// The guard finds what it guards against: an alias puts a name where the next variant's place was, a skipped
/// variant takes its place away, and the writer still writes `B` at its declaration index.
#[test]
fn the_guard_finds_an_alias_and_a_skipped_variant() {
    assert_eq!(
        first_misread_place::<Aliased>(),
        Some(2),
        "`b` at place 2 reads as B, written at 1"
    );
    assert_eq!(first_misread_place::<Skipped>(), Some(1), "place 1 reads as C, written at 2");
    let written = serialize_coded(&Skipped::B, serde_json::value::Serializer).expect("encodes");
    assert_eq!(written, json!(1));
}
