//! Core-held arms, no format step: `reduce_only`, `kind_terms` and the attributes wave's arms.

use super::*;

// ---------------------------------------------------------------------------------------
// `OrderEmulationRecord::reduce_only` — an operator's CORE-HELD reduce-only stop. NOT a format step
// (`VERSION` stays 21, the rollback door stays open): the proof is below, not a promise.
// ---------------------------------------------------------------------------------------

/// A stop arm with the given flag, on a venue with no native stop.
fn core_held_stop(reduce_only: bool) -> OrderEmulationRecord {
    OrderEmulationRecord {
        venue: Venue::Fxcm,
        symbol: "EUR/USD".into(),
        side: -1,
        qty: 2.0,
        price: Some(1.05),
        trail: None,
        extreme: None,
        trigger_by: None,
        reduce_only,
        kind_terms: None,
        order_client_id: None,
    }
}

/// **BYTE IDENTITY, and the flag really travels.** A plain arm writes the bytes it always wrote (a
/// LITERAL, not derived from the type, so the type and the expectation cannot move together), a
/// reduce-only arm writes the one new key, and both read back equal to what was written.
#[test]
fn a_plain_arm_writes_no_reduce_only_key_and_a_reduce_only_arm_round_trips_it() {
    let dir = tmp_dir("conditional-reduce-only-bytes");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_conditional_armed(1_000, key("s0a0"), &core_held_stop(false)).unwrap();
    j.append_conditional_armed(1_001, key("s0a1"), &core_held_stop(true)).unwrap();
    drop(j);

    let written = framed_payloads(&dir);
    assert_eq!(
        written[0],
        concat!(
            r#"{"OrderEmulationArmed":{"sequence":0,"now_ms":1000,"arm_id":"s0a0","resolved":{"#,
            r#""venue":"fxcm","symbol":"EUR/USD","side":-1,"qty":2.0,"price":1.05,"#,
            r#""trail":null,"extreme":null}}}"#
        ),
        "a plain arm keeps its pre-field bytes"
    );
    assert!(written[1].ends_with(r#""extreme":null,"reduce_only":true}}}"#), "{}", written[1]);

    let back = Journal::read_all(&dir, &table()).unwrap();
    match (&back[0], &back[1]) {
        (
            JournalRecord::OrderEmulationArmed { resolved: plain, .. },
            JournalRecord::OrderEmulationArmed { resolved: flagged, .. },
        ) => {
            assert_eq!(plain, &core_held_stop(false));
            assert_eq!(flagged, &core_held_stop(true), "the flag survives the frame");
        }
        other => panic!("expected two OrderEmulationArmed records, got {other:?}"),
    }
}

/// A frame written BEFORE the field (no key at all) reads back as a plain arm.
#[test]
fn a_pre_field_conditional_frame_reads_back_as_a_plain_arm() {
    let frame = serde_json::json!({
        "OrderEmulationArmed": {
            "sequence": 4, "now_ms": 1_000, "arm_id": "s0a0",
            "resolved": { "venue": "fxcm", "symbol": "EUR/USD", "side": -1, "qty": 2.0,
                          "price": 1.05, "trail": null, "extreme": null }
        }
    });
    // the arm id is read as a key, through the table in scope
    let read = with_order_table(&table(), || serde_json::from_value::<JournalRecord>(frame));
    match read.expect("an old frame is a valid new one") {
        JournalRecord::OrderEmulationArmed { resolved, .. } => {
            assert!(!resolved.reduce_only, "an absent key is a plain arm");
            assert_eq!(resolved.order_client_id, None, "…known by its arm id alone");
        }
        other => panic!("expected OrderEmulationArmed, got {other:?}"),
    }
}

/// **The operator's explicit id beside a core-held stop's arm is one more additive key** (decision 0207's amendment
/// of 2026-11-26): an arm with none keeps the bytes above, an arm with one writes it last and reads it back whole.
#[test]
fn an_arms_operator_id_is_an_additive_key_and_round_trips() {
    let dir = tmp_dir("conditional-operator-id");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let named =
        OrderEmulationRecord { order_client_id: Some(key("opstop1")), ..core_held_stop(true) };
    j.append_conditional_armed(1_000, key("s0a0"), &named).unwrap();
    drop(j);

    let written = framed_payloads(&dir);
    assert!(
        written[0].ends_with(r#""extreme":null,"reduce_only":true,"order_client_id":"opstop1"}}}"#),
        "{}",
        written[0]
    );
    match &Journal::read_all(&dir, &table()).unwrap()[0] {
        JournalRecord::OrderEmulationArmed { resolved, .. } => assert_eq!(resolved, &named),
        other => panic!("expected OrderEmulationArmed, got {other:?}"),
    }
}

/// **THE OLD READER IGNORES THE KEY: how this was proved.** v0.1.91 reads a frame with
/// `serde_json::from_slice::<JournalRecord>` (`crates/vike-journal/src/frame.rs`'s walk) and neither
/// `OrderEmulationRecord` nor `JournalSnapshotOrderEmulationArm` nor `JournalRecord` takes `deny_unknown_fields`, so
/// serde skips a key it does not know. These are the v0.1.91 shapes COPIED VERBATIM (the struct
/// before the field existed), and they are asked to read what THIS build writes for a reduce-only
/// arm, in both homes: the `OrderEmulationArmed` record and a `JournalSnapshotOrderEmulationArm` of a `Snapshot`.
/// The cost of a rollback is what the field's doc says: the old build restores a plain stop. The arm carries the
/// operator's explicit id too (`OrderEmulationRecord::order_client_id`, decision 0207's amendment of 2026-11-26), so
/// the old shapes are proved to skip that key as well: an old build knows the arm by its arm id alone.
#[test]
fn a_build_from_before_the_field_reads_a_reduce_only_arm_as_a_plain_stop() {
    /// `OrderEmulationRecord` exactly as v0.1.91 declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct V0191ConditionalRecord {
        venue: String,
        symbol: String,
        side: i32,
        qty: f64,
        price: Option<f64>,
        trail: Option<f64>,
        extreme: Option<f64>,
        #[serde(default)]
        trigger_by: Option<vike_model::TriggerBy>,
    }
    /// `JournalSnapshotOrderEmulationArm` exactly as v0.1.91 declared it.
    #[derive(Debug, serde::Deserialize)]
    struct V0191SnapConditional {
        arm_id: String,
        terms: V0191ConditionalRecord,
        #[serde(default)]
        route_key: Option<String>,
    }
    /// The one `JournalRecord` variant this test reads, as v0.1.91 declared it.
    #[derive(Debug, serde::Deserialize)]
    enum V0191Record {
        OrderEmulationArmed {
            sequence: u64,
            now_ms: i64,
            arm_id: String,
            resolved: V0191ConditionalRecord,
        },
    }

    let named =
        OrderEmulationRecord { order_client_id: Some(key("opstop1")), ..core_held_stop(true) };
    let armed = with_order_table(&table(), || {
        serde_json::to_vec(&JournalRecord::OrderEmulationArmed {
            sequence: 7,
            now_ms: 1_000,
            arm_id: key("s0a0"),
            resolved: named.clone(),
        })
    })
    .unwrap();
    assert!(String::from_utf8_lossy(&armed).contains(r#""reduce_only":true"#), "the key is there");
    assert!(
        String::from_utf8_lossy(&armed).contains(r#""order_client_id":"opstop1""#),
        "…and the operator's id"
    );
    let want = V0191ConditionalRecord {
        venue: "fxcm".into(),
        symbol: "EUR/USD".into(),
        side: -1,
        qty: 2.0,
        price: Some(1.05),
        trail: None,
        extreme: None,
        trigger_by: None,
    };
    match serde_json::from_slice::<V0191Record>(&armed).expect("the old reader must not refuse") {
        V0191Record::OrderEmulationArmed { sequence: seq, now_ms, arm_id, resolved } => {
            assert_eq!((seq, now_ms, arm_id.as_str()), (7, 1_000, "s0a0"));
            assert_eq!(resolved, want, "…and reads the terms of a plain stop");
        }
    }

    let snap = with_order_table(&table(), || {
        serde_json::to_vec(&JournalSnapshotOrderEmulationArm {
            arm_id: key("s0a0"),
            terms: named,
            route_key: None,
            mount_id: None,
        })
    })
    .unwrap();
    assert!(String::from_utf8_lossy(&snap).contains(r#""reduce_only":true"#));
    assert!(String::from_utf8_lossy(&snap).contains(r#""order_client_id":"opstop1""#));
    let old: V0191SnapConditional = serde_json::from_slice(&snap)
        .expect("the old reader must not refuse a Snapshot entry either");
    assert_eq!((old.arm_id.as_str(), old.terms, old.route_key), ("s0a0", want, None));
}

// ---------------------------------------------------------------------------------------
// `OrderEmulationRecord::kind_terms` / `ConditionalIntent::kind_terms` (wave 3 of the order kinds): an
// arm the legacy stop/trailing shape cannot state. NOT a format step (`VERSION` unchanged); an older
// build must SKIP such an arm, never arm it as a plain stop. The proof is below.
// ---------------------------------------------------------------------------------------

/// The arms the emulator rests, legacy and new: `(arm_id, order)`. A sell, at a market near 100.
fn kind_arms() -> Vec<(&'static str, vike_model::OrderResting)> {
    use vike_model::{OrderKind, OrderResting};
    fn arm(kind: OrderKind, f: impl Fn(&mut OrderResting)) -> OrderResting {
        let mut o = OrderResting::new(kind, -1, 2.0);
        f(&mut o);
        o
    }
    vec![
        ("s0a0", arm(OrderKind::Stop, |o| o.price = Some(95.0))),
        ("s0a1", arm(OrderKind::StopLimit, |o| (o.price, o.limit) = (Some(95.0), Some(94.5)))),
        // A take-profit sell ABOVE the market: as a plain stop it would fire at the first check.
        ("s0a2", arm(OrderKind::TakeProfit, |o| o.price = Some(110.0))),
        // Armed before its activation: no extreme yet.
        (
            "s0a3",
            arm(OrderKind::TrailingLimit, |o| {
                (o.trail, o.activation, o.limit_offset) = (Some(2.0), Some(105.0), Some(0.5));
            }),
        ),
        // A trailing stop that has activated past its activation level.
        (
            "s0a4",
            arm(OrderKind::Trailing, |o| {
                (o.trail, o.activation, o.extreme) = (Some(2.0), Some(105.0), Some(107.0));
            }),
        ),
        ("s0a5", arm(OrderKind::Trailing, |o| (o.trail, o.extreme) = (Some(2.0), Some(101.0)))),
    ]
}

fn kind_record(order: &vike_model::OrderResting) -> OrderEmulationRecord {
    OrderEmulationRecord::of_arm(Venue::Sim, "BTCUSDT".into(), order, None, false)
}

/// **BYTE IDENTITY for the legacy arms, and the new ones round-trip whole.** A plain stop and a plain
/// trailing stop write the bytes they always did (LITERALS) and no `kind_terms`; every other arm
/// writes its terms ONLY under `kind_terms`, and both homes (the `OrderEmulationArmed` record, a `Snapshot`'s
/// `JournalSnapshotOrderEmulationArm`) read back what was written. `working_order` gives back the very order, so an arm
/// armed before its activation restores with its activation and no extreme.
#[test]
fn a_legacy_arm_keeps_its_bytes_and_a_new_kind_arm_round_trips_under_kind_terms() {
    let arms = kind_arms();
    let dir = tmp_dir("conditional-kind-terms");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    for (i, (arm_id, o)) in arms.iter().enumerate() {
        j.append_conditional_armed(1_000 + i as i64, key(arm_id), &kind_record(o)).unwrap();
    }
    let books: Vec<JournalSnapshotOrderEmulationArm> = arms
        .iter()
        .map(|(arm_id, o)| JournalSnapshotOrderEmulationArm {
            arm_id: key(arm_id),
            terms: kind_record(o),
            route_key: None,
            mount_id: None,
        })
        .collect();
    j.append_snap(
        2_000,
        &snap_engines(),
        "s0",
        0,
        6,
        JournalSnapshotParts { order_emulation_arms: &books, ..JournalSnapshotParts::default() },
        0xABCD,
    )
    .unwrap();
    drop(j);

    let written = framed_payloads(&dir);
    assert_eq!(
        written[0],
        concat!(
            r#"{"OrderEmulationArmed":{"sequence":0,"now_ms":1000,"arm_id":"s0a0","resolved":{"#,
            r#""venue":"sim","symbol":"BTCUSDT","side":-1,"qty":2.0,"price":95.0,"#,
            r#""trail":null,"extreme":null}}}"#
        ),
        "a plain stop keeps its pre-field bytes"
    );
    assert_eq!(
        written[5],
        concat!(
            r#"{"OrderEmulationArmed":{"sequence":5,"now_ms":1005,"arm_id":"s0a5","resolved":{"#,
            r#""venue":"sim","symbol":"BTCUSDT","side":-1,"qty":2.0,"price":null,"#,
            r#""trail":2.0,"extreme":101.0}}}"#
        ),
        "a plain trailing stop keeps its pre-field bytes"
    );
    assert!(
        written[1].contains(concat!(
            r#""price":null,"trail":null,"extreme":null,"#,
            r#""kind_terms":{"kind":"stop_limit","price":95.0,"limit":94.5}"#
        )),
        "a stop-limit's terms live ONLY under kind_terms: {}",
        written[1]
    );
    assert!(
        written[3].contains(concat!(
            r#""kind_terms":{"kind":"trailing_limit","trail":2.0,"#,
            r#""limit_offset":0.5,"activation":105.0}"#
        )),
        "an unactivated trailing-limit writes its activation and no extreme: {}",
        written[3]
    );

    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(back.len(), arms.len() + 1);
    for (rec, (arm_id, o)) in back.iter().zip(&arms) {
        match rec {
            JournalRecord::OrderEmulationArmed { arm_id: id, resolved, .. } => {
                assert_eq!((*id, resolved), (key(arm_id), &kind_record(o)));
            }
            other => panic!("expected OrderEmulationArmed, got {other:?}"),
        }
    }
    match back.last().unwrap() {
        JournalRecord::Snapshot { order_emulation_arms: conditionals, .. } => {
            assert_eq!(conditionals, &books)
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
    for (arm_id, o) in &arms {
        let r = kind_record(o);
        match &r.kind_terms {
            None => assert!(matches!(*arm_id, "s0a0" | "s0a5"), "{arm_id} is a legacy arm"),
            Some(t) => assert_eq!(t.working_order(o.side, o.size).as_ref(), Some(o), "{arm_id}"),
        }
    }
    let unactivated = kind_record(&arms[3].1).kind_terms.unwrap().working_order(-1, 2.0).unwrap();
    assert_eq!((unactivated.activation, unactivated.extreme), (Some(105.0), None));
}

/// A frame written BEFORE the key (none at all) reads back with no `kind_terms`, in all three homes:
/// the `OrderEmulationArmed` record, a `Snapshot` entry and the write-ahead `ArmConditional` intent.
#[test]
fn a_frame_from_before_kind_terms_reads_back_as_a_legacy_arm() {
    let terms = serde_json::json!({ "venue": "sim", "symbol": "BTCUSDT", "side": -1, "qty": 2.0,
                                    "price": 95.0, "trail": null, "extreme": null });
    let armed = serde_json::json!({ "OrderEmulationArmed": {
        "sequence": 4, "now_ms": 1_000, "arm_id": "s0a0", "resolved": terms.clone() } });
    // the arm id is read as a key, through the table in scope
    let read = with_order_table(&table(), || serde_json::from_value::<JournalRecord>(armed));
    match read.expect("an old frame is a valid new one") {
        JournalRecord::OrderEmulationArmed { resolved, .. } => {
            assert_eq!(resolved.kind_terms, None)
        }
        other => panic!("expected OrderEmulationArmed, got {other:?}"),
    }
    let snap: JournalSnapshotOrderEmulationArm = with_order_table(&table(), || {
        serde_json::from_value(serde_json::json!({ "arm_id": "s0a0", "terms": terms }))
    })
    .unwrap();
    assert_eq!(snap.terms.kind_terms, None);
    let cmd = serde_json::json!({ "Command": { "sequence": 5, "now_ms": 1_000, "message": { "Command": { "Order": {
        "ArmConditional": { "venue": "sim", "symbol": "BTCUSDT", "side": -1, "qty": 2.0,
                            "price": 95.0, "trail": null } } } } } });
    match serde_json::from_value::<JournalRecord>(cmd).expect("an old intent is a valid new one") {
        JournalRecord::Command {
            message:
                Ingest::Command(vike_execution::Command::Order(
                    vike_model::OrderIntent::ArmConditional(c),
                )),
            ..
        } => assert!(c.kind_terms.is_none() && c.price == Some(95.0)),
        other => panic!("expected an ArmConditional Command, got {other:?}"),
    }
}

/// **AN OLDER BUILD RESTORES NO NEW-KIND ARM, and still every legacy one: how this was proved.** The
/// shapes below are the build before the key, COPIED VERBATIM (no struct takes `deny_unknown_fields`,
/// so serde skips `kind_terms`), and they read what THIS build wrote. `older_restore` is that build's
/// `restore_conditional_books` decision (`crates/vike-core/src/runtime/cold/assemble.rs`, frozen in the
/// build it describes): a trailing stop from `trail` + `extreme`, else a stop from `price`, else the arm
/// is SKIPPED with a warning. `older_arm` is its `arm_conditional_as` for the write-ahead intent: a
/// trailing stop from `trail`, else a stop from `price`, else "neither price nor trail set — ignored".
/// So a take-profit or a stop-limit is never armed as a plain stop by a rollback: it is dropped, loudly,
/// and the rollback line (mass-cancel first, 0199's) covers it.
#[test]
fn a_build_from_before_kind_terms_restores_no_new_kind_arm_and_every_legacy_one() {
    /// `OrderEmulationRecord` exactly as the build before the key declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct OlderConditionalRecord {
        venue: String,
        symbol: String,
        side: i32,
        qty: f64,
        price: Option<f64>,
        trail: Option<f64>,
        extreme: Option<f64>,
        #[serde(default)]
        trigger_by: Option<vike_model::TriggerBy>,
        #[serde(default)]
        reduce_only: bool,
    }
    /// `JournalSnapshotOrderEmulationArm` exactly as that build declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct OlderSnapConditional {
        arm_id: String,
        terms: OlderConditionalRecord,
        #[serde(default)]
        route_key: Option<String>,
    }
    /// `ConditionalIntent` exactly as that build declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct OlderConditionalIntent {
        venue: String,
        symbol: String,
        side: i32,
        qty: f64,
        price: Option<f64>,
        trail: Option<f64>,
        #[serde(default)]
        trigger_by: Option<vike_model::TriggerBy>,
    }
    /// The one `JournalRecord` variant this test reads as a record, as that build declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    enum OlderRecord {
        OrderEmulationArmed {
            sequence: u64,
            now_ms: i64,
            arm_id: String,
            resolved: OlderConditionalRecord,
        },
    }
    fn older_restore(t: &OlderConditionalRecord) -> Option<&'static str> {
        match (t.trail, t.extreme, t.price) {
            (Some(_), Some(_), _) => Some("trailing"),
            (_, _, Some(_)) => Some("stop"),
            _ => None,
        }
    }
    fn older_arm(c: &OlderConditionalIntent) -> Option<&'static str> {
        match (c.trail, c.price) {
            (Some(_), _) => Some("trailing"),
            (None, Some(_)) => Some("stop"),
            (None, None) => None,
        }
    }
    // stop, stop_limit, take_profit, trailing_limit (unactivated), trailing (activation), trailing.
    let want = [Some("stop"), None, None, None, None, Some("trailing")];

    let arms = kind_arms();
    let dir = tmp_dir("conditional-kind-terms-older");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    for (arm_id, o) in &arms {
        j.append_conditional_armed(1_000, key(arm_id), &kind_record(o)).unwrap();
    }
    let books: Vec<JournalSnapshotOrderEmulationArm> = arms
        .iter()
        .map(|(arm_id, o)| JournalSnapshotOrderEmulationArm {
            arm_id: key(arm_id),
            terms: kind_record(o),
            route_key: None,
            mount_id: None,
        })
        .collect();
    j.append_snap(
        2_000,
        &snap_engines(),
        "s0",
        0,
        6,
        JournalSnapshotParts { order_emulation_arms: &books, ..JournalSnapshotParts::default() },
        0xABCD,
    )
    .unwrap();
    for (_, o) in &arms {
        let r = kind_record(o);
        let intent = vike_model::ConditionalIntent {
            venue: vike_model::Venue::Sim,
            symbol: r.symbol,
            side: r.side,
            qty: r.qty,
            price: r.price,
            trail: r.trail,
            trigger_by: None,
            kind_terms: r.kind_terms.map(Box::new),
            account: None,
        };
        let msg = Ingest::Command(vike_execution::Command::Order(
            vike_model::OrderIntent::ArmConditional(intent),
        ));
        j.append_command(3_000, &msg).unwrap();
    }
    drop(j);

    let written = framed_payloads(&dir);
    let n = arms.len();
    for (i, frame) in written[..n].iter().enumerate() {
        let OlderRecord::OrderEmulationArmed { arm_id, resolved, .. } =
            serde_json::from_str(frame).expect("the older reader must not refuse the record");
        assert_eq!((arm_id.as_str(), older_restore(&resolved)), (arms[i].0, want[i]), "{frame}");
    }
    let snap: serde_json::Value = serde_json::from_str(&written[n]).unwrap();
    let older: Vec<OlderSnapConditional> =
        serde_json::from_value(snap["Snapshot"]["order_emulation_arms"].clone())
            .expect("the older reader must not refuse a Snapshot entry either");
    let restored: Vec<_> =
        older.iter().map(|c| (c.arm_id.as_str(), older_restore(&c.terms))).collect();
    let expected: Vec<_> = arms.iter().map(|(id, _)| *id).zip(want).collect();
    assert_eq!(restored, expected, "the Snapshot restores the legacy arms and skips the rest");
    for (i, frame) in written[n + 1..].iter().enumerate() {
        let v: serde_json::Value = serde_json::from_str(frame).unwrap();
        let c: OlderConditionalIntent = serde_json::from_value(
            v["Command"]["message"]["Command"]["Order"]["ArmConditional"].clone(),
        )
        .expect("the older reader must not refuse the intent");
        assert_eq!(older_arm(&c), want[i], "{frame}");
    }
}

/// The attributes wave's arms (decision 0267, question 3): a trailing take-profit, a percent trail and
/// three adjustable stops, the auto trailing stop among them. A sell, at a market near 100.
fn attribute_arms() -> Vec<(&'static str, vike_model::OrderResting)> {
    use vike_model::{OrderKind, OrderResting, OrderStopAdjust, OrderStopAdjustTo};
    fn arm(kind: OrderKind, f: impl Fn(&mut OrderResting)) -> OrderResting {
        let mut o = OrderResting::new(kind, -1, 2.0);
        f(&mut o);
        o
    }
    let adjust = |at, to| Some(Box::new(OrderStopAdjust { at, to }));
    vec![
        // Trails the LOWEST price; a limit offset makes it IB's `TRAIL LIT`.
        (
            "s0a6",
            arm(OrderKind::TrailingTakeProfit, |o| {
                (o.trail, o.extreme, o.limit_offset) = (Some(2.0), Some(99.0), Some(0.5));
            }),
        ),
        // A percent trail with no activation: the shape the legacy keys took for a price trail.
        (
            "s0a7",
            arm(OrderKind::Trailing, |o| (o.trail_percent, o.extreme) = (Some(1.5), Some(101.0))),
        ),
        (
            "s0a8",
            arm(OrderKind::TrailingLimit, |o| {
                (o.trail_percent, o.activation, o.limit_offset) =
                    (Some(1.5), Some(105.0), Some(0.5));
            }),
        ),
        (
            "s0a9",
            arm(OrderKind::Stop, |o| {
                (o.price, o.adjust) =
                    (Some(95.0), adjust(105.0, OrderStopAdjustTo::Stop { stop: 100.0 }));
            }),
        ),
        (
            "s0a10",
            arm(OrderKind::StopLimit, |o| {
                let to = OrderStopAdjustTo::StopLimit { stop: 100.0, limit: 99.5 };
                (o.price, o.limit, o.adjust) = (Some(95.0), Some(94.5), adjust(105.0, to));
            }),
        ),
        // The auto trailing stop: it turns into a percent trailing stop at the profit level.
        (
            "s0a11",
            arm(OrderKind::Stop, |o| {
                let to = OrderStopAdjustTo::Trailing {
                    stop: 100.0,
                    trail: None,
                    trail_percent: Some(2.0),
                };
                (o.price, o.adjust) = (Some(95.0), adjust(108.0, to));
            }),
        ),
    ]
}

/// **Every attributes-wave arm states its terms ONLY under `kind_terms`, and round-trips whole.** The
/// legacy `price`/`trail`/`extreme` are `None` on each; a percent trail writes no `trail`; an adjustable
/// stop's own trigger and limit live inside `adjust`, never in `kind_terms`' `price`/`limit`. Both
/// homes read back what was written, and `working_order` gives back the very order.
#[test]
fn an_attributes_arm_writes_its_terms_only_under_kind_terms_and_round_trips() {
    let arms = attribute_arms();
    let dir = tmp_dir("conditional-attr-terms");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    for (arm_id, o) in &arms {
        j.append_conditional_armed(1_000, key(arm_id), &kind_record(o)).unwrap();
    }
    let books: Vec<JournalSnapshotOrderEmulationArm> = arms
        .iter()
        .map(|(arm_id, o)| JournalSnapshotOrderEmulationArm {
            arm_id: key(arm_id),
            terms: kind_record(o),
            route_key: None,
            mount_id: None,
        })
        .collect();
    let books_ref =
        JournalSnapshotParts { order_emulation_arms: &books, ..JournalSnapshotParts::default() };
    j.append_snap(2_000, &snap_engines(), "s0", 0, 12, books_ref, 0xABCD).unwrap();
    drop(j);

    let written = framed_payloads(&dir);
    let terms = [
        concat!(
            r#"{"kind":"trailing_take_profit","trail":2.0,"extreme":99.0,"#,
            r#""limit_offset":0.5}"#
        ),
        r#"{"kind":"trailing","extreme":101.0,"trail_percent":1.5}"#,
        r#"{"kind":"trailing_limit","limit_offset":0.5,"activation":105.0,"trail_percent":1.5}"#,
        r#"{"kind":"stop","adjust":{"price":95.0,"at":105.0,"to":{"stop":{"stop":100.0}}}}"#,
        concat!(
            r#"{"kind":"stop_limit","adjust":{"price":95.0,"limit":94.5,"at":105.0,"#,
            r#""to":{"stop_limit":{"stop":100.0,"limit":99.5}}}}"#
        ),
        concat!(
            r#"{"kind":"stop","adjust":{"price":95.0,"at":108.0,"#,
            r#""to":{"trailing":{"stop":100.0,"trail_percent":2.0}}}}"#
        ),
    ];
    for (frame, want) in written.iter().zip(terms) {
        let legacy = r#""price":null,"trail":null,"extreme":null,"kind_terms":"#;
        assert!(frame.contains(&format!("{legacy}{want}")), "{frame}");
    }

    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(back.len(), arms.len() + 1);
    for (rec, (arm_id, o)) in back.iter().zip(&arms) {
        match rec {
            JournalRecord::OrderEmulationArmed { arm_id: id, resolved, .. } => {
                assert_eq!((*id, resolved), (key(arm_id), &kind_record(o)));
            }
            other => panic!("expected OrderEmulationArmed, got {other:?}"),
        }
    }
    match back.last().unwrap() {
        JournalRecord::Snapshot { order_emulation_arms: conditionals, .. } => {
            assert_eq!(conditionals, &books)
        }
        other => panic!("expected Snapshot, got {other:?}"),
    }
    for (arm_id, o) in &arms {
        let t = kind_record(o).kind_terms.unwrap_or_else(|| panic!("{arm_id} has kind terms"));
        assert_eq!(t.working_order(o.side, o.size).as_ref(), Some(o), "{arm_id}");
    }
}

/// **A BUILD FROM BEFORE THE ATTRIBUTES WAVE RESTORES NONE OF ITS ARMS, and still every older one.**
/// The shapes below are that build's (`ConditionalKindTerms` with its seven terms), COPIED VERBATIM;
/// `kind` is read as the word, since that build's `OrderType` reads a word it does not know as
/// `Unrecognized`, which its `working_order` arms nothing of. `holds` is that build's `working_order`
/// and its emulator's `is_holdable` as one verdict (`crates/vike-core/src/emulator.rs`, frozen in the
/// build it describes); `pre_wave_restore` its `from_record` (the `Snapshot` and the `OrderEmulationArmed`);
/// `pre_wave_arm` its `arm_conditional_as` for the write-ahead intent, which seeds a trailing arm's
/// extreme from the mark when it has a trail and neither an extreme nor an activation. So a trailing
/// take-profit, a percent trail and an adjustable stop are never armed as a plain stop or as a trail of
/// no distance by a rollback: each is dropped with that build's warning, and the rollback line
/// (mass-cancel first, 0199's and 0261's) covers it. The build before `kind_terms` reads none of the
/// three legacy keys on any of them, so it skips them too.
#[test]
fn a_build_from_before_the_attributes_wave_restores_none_of_its_arms_and_every_older_one() {
    /// `ConditionalKindTerms` exactly as that build declared it.
    #[derive(Debug, Clone, PartialEq, serde::Deserialize)]
    struct PreWaveKindTerms {
        kind: String,
        #[serde(default)]
        price: Option<f64>,
        #[serde(default)]
        trail: Option<f64>,
        #[serde(default)]
        extreme: Option<f64>,
        #[serde(default)]
        limit: Option<f64>,
        #[serde(default)]
        limit_offset: Option<f64>,
        #[serde(default)]
        activation: Option<f64>,
    }
    /// `OrderEmulationRecord` exactly as that build declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct PreWaveConditionalRecord {
        venue: String,
        symbol: String,
        side: i32,
        qty: f64,
        price: Option<f64>,
        trail: Option<f64>,
        extreme: Option<f64>,
        #[serde(default)]
        trigger_by: Option<vike_model::TriggerBy>,
        #[serde(default)]
        reduce_only: bool,
        #[serde(default)]
        kind_terms: Option<PreWaveKindTerms>,
    }
    /// `JournalSnapshotOrderEmulationArm` exactly as that build declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct PreWaveSnapConditional {
        arm_id: String,
        terms: PreWaveConditionalRecord,
        #[serde(default)]
        route_key: Option<String>,
    }
    /// `ConditionalIntent` exactly as that build declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct PreWaveConditionalIntent {
        venue: String,
        symbol: String,
        side: i32,
        qty: f64,
        price: Option<f64>,
        trail: Option<f64>,
        #[serde(default)]
        trigger_by: Option<vike_model::TriggerBy>,
        #[serde(default)]
        kind_terms: Option<Box<PreWaveKindTerms>>,
    }
    /// The one `JournalRecord` variant this test reads as a record, as that build declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    enum PreWaveRecord {
        OrderEmulationArmed {
            sequence: u64,
            now_ms: i64,
            arm_id: String,
            resolved: PreWaveConditionalRecord,
        },
    }
    fn holds(t: &PreWaveKindTerms) -> bool {
        let trails = t.trail.is_some() && (t.extreme.is_some() || t.activation.is_some());
        match t.kind.as_str() {
            "stop" | "take_profit" => t.price.is_some(),
            "stop_limit" => t.price.is_some() && t.limit.is_some(),
            "trailing" => trails,
            "trailing_limit" => trails && t.limit_offset.is_some(),
            _ => false,
        }
    }
    fn pre_wave_restore(r: &PreWaveConditionalRecord) -> Option<String> {
        match (&r.kind_terms, r.trail, r.extreme, r.price) {
            (Some(t), ..) => holds(t).then(|| t.kind.clone()),
            (None, Some(_), Some(_), _) => Some("trailing".into()),
            (None, _, _, Some(_)) => Some("stop".into()),
            (None, ..) => None,
        }
    }
    fn pre_wave_arm(c: &PreWaveConditionalIntent) -> Option<String> {
        match (&c.kind_terms, c.trail, c.price) {
            (Some(t), ..) => {
                let seeds = t.trail.is_some() && t.extreme.is_none() && t.activation.is_none();
                let t = PreWaveKindTerms {
                    extreme: t.extreme.or(seeds.then_some(100.0)),
                    ..(**t).clone()
                };
                holds(&t).then(|| t.kind.clone())
            }
            (None, Some(_), _) => Some("trailing".into()),
            (None, None, Some(_)) => Some("stop".into()),
            (None, None, None) => None,
        }
    }
    let mut arms = kind_arms();
    let older = arms.len();
    arms.extend(attribute_arms());
    // Every older arm restores as its own kind; every attributes-wave arm is skipped.
    let want: Vec<Option<String>> = ["stop", "stop_limit", "take_profit", "trailing_limit"]
        .into_iter()
        .chain(["trailing", "trailing"])
        .map(|k| Some(k.to_string()))
        .chain(std::iter::repeat_n(None, arms.len() - older))
        .collect();

    let dir = tmp_dir("conditional-attr-terms-pre-wave");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    for (arm_id, o) in &arms {
        j.append_conditional_armed(1_000, key(arm_id), &kind_record(o)).unwrap();
    }
    let books: Vec<JournalSnapshotOrderEmulationArm> = arms
        .iter()
        .map(|(arm_id, o)| JournalSnapshotOrderEmulationArm {
            arm_id: key(arm_id),
            terms: kind_record(o),
            route_key: None,
            mount_id: None,
        })
        .collect();
    let books_ref =
        JournalSnapshotParts { order_emulation_arms: &books, ..JournalSnapshotParts::default() };
    j.append_snap(2_000, &snap_engines(), "s0", 0, 12, books_ref, 0xABCD).unwrap();
    for (_, o) in &arms {
        let r = kind_record(o);
        let intent = vike_model::ConditionalIntent {
            venue: vike_model::Venue::Sim,
            symbol: r.symbol,
            side: r.side,
            qty: r.qty,
            price: r.price,
            trail: r.trail,
            trigger_by: None,
            kind_terms: r.kind_terms.map(Box::new),
            account: None,
        };
        let msg = Ingest::Command(vike_execution::Command::Order(
            vike_model::OrderIntent::ArmConditional(intent),
        ));
        j.append_command(3_000, &msg).unwrap();
    }
    drop(j);

    let written = framed_payloads(&dir);
    let n = arms.len();
    for (i, frame) in written[..n].iter().enumerate() {
        let PreWaveRecord::OrderEmulationArmed { arm_id, resolved, .. } =
            serde_json::from_str(frame).expect("the older reader must not refuse the record");
        assert_eq!((arm_id.as_str(), pre_wave_restore(&resolved)), (arms[i].0, want[i].clone()));
        if i >= older {
            let legacy = (resolved.price, resolved.trail, resolved.extreme);
            assert_eq!(legacy, (None, None, None), "the build before kind_terms skips it: {frame}");
        }
    }
    let snap: serde_json::Value = serde_json::from_str(&written[n]).unwrap();
    let entries: Vec<PreWaveSnapConditional> =
        serde_json::from_value(snap["Snapshot"]["order_emulation_arms"].clone())
            .expect("the older reader must not refuse a Snapshot entry either");
    let restored: Vec<_> =
        entries.iter().map(|c| (c.arm_id.as_str(), pre_wave_restore(&c.terms))).collect();
    let expected: Vec<_> = arms.iter().map(|(id, _)| *id).zip(want.clone()).collect();
    assert_eq!(restored, expected, "the Snapshot restores the older arms and skips the wave's");
    for (i, frame) in written[n + 1..].iter().enumerate() {
        let v: serde_json::Value = serde_json::from_str(frame).unwrap();
        let c: PreWaveConditionalIntent = serde_json::from_value(
            v["Command"]["message"]["Command"]["Order"]["ArmConditional"].clone(),
        )
        .expect("the older reader must not refuse the intent");
        assert_eq!(pre_wave_arm(&c), want[i], "{frame}");
    }
}
