//! A release statement, the commission-correction event, `contingency_type` and a release price's venue.

use super::*;

// ---------------------------------------------------------------------------------------
// `SymbolAdmission::release` — an engine GIVES an admitted symbol back (decision 0205). NOT a format step
// (`VERSION` stays 21): the statement is an `AdmitSymbol` record with one more key, and the proof that a
// build from before the key restores the journal without an error is below, not a promise.
// ---------------------------------------------------------------------------------------

/// **BYTE IDENTITY, and the key really travels.** An admission writes the bytes it always wrote (a LITERAL),
/// a release writes the one new key, both round-trip verbatim through a `Command` record.
#[test]
fn a_release_statement_round_trips_and_an_admission_keeps_its_bytes() {
    let dir = tmp_dir("release-statement-cmd");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    let release = vike_execution::SymbolAdmission::releasing(
        vike_execution::testing::account_key("binance#ALT"),
        "ETHUSDT",
    );
    j.append_command(
        1_000,
        &Ingest::Command(vike_execution::Command::AdmitSymbol(Box::new(release.clone()))),
    )
    .unwrap();
    drop(j);
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Command {
            message: Ingest::Command(vike_execution::Command::AdmitSymbol(a)),
            ..
        } => {
            assert_eq!(*a, release, "the statement the replay needs came back verbatim");
            assert!(a.release);
        }
        other => panic!("expected an AdmitSymbol Command, got {other:?}"),
    }
    let bytes = |a: &vike_execution::SymbolAdmission| {
        serde_json::to_string(&Ingest::Command(vike_execution::Command::AdmitSymbol(Box::new(
            a.clone(),
        ))))
        .unwrap()
    };
    assert_eq!(
        bytes(&release),
        r#"{"Command":{"AdmitSymbol":{"route_key":"binance#ALT","symbol":"ETHUSDT","grid":{},"release":true}}}"#
    );
    let admission = vike_execution::SymbolAdmission {
        grid: vike_model::SymbolGrid {
            tick_size: Some(0.01),
            lot_size: Some(0.0001),
            ..vike_model::SymbolGrid::default()
        },
        release: false,
        ..release
    };
    assert_eq!(
        bytes(&admission),
        r#"{"Command":{"AdmitSymbol":{"route_key":"binance#ALT","symbol":"ETHUSDT","grid":{"tick_size":0.01,"lot_size":0.0001}}}}"#,
        "an admission has no `release` key"
    );
}

/// **THE OLD READER IGNORES THE KEY: how this was proved.** v0.1.97 reads a frame with
/// `serde_json::from_slice::<JournalRecord>` (`crates/vike-journal/src/frame.rs`'s walk) and neither
/// `SymbolAdmission` nor `JournalRecord` takes `deny_unknown_fields`, so serde skips the key it does not
/// know. These are the v0.1.97 shapes COPIED VERBATIM (the struct before the field existed), asked to read
/// what THIS build writes for a release. They parse it, find an EMPTY grid, and the engine of that build
/// refuses the record (`grid-incomplete`): the symbol stays admitted there, which is all that build ever did.
/// A new `Command` variant would instead be `JournalCorruptCause::ParseFailed`, and the boot restore then restores
/// NOTHING from the directory (`crates/vike-core/src/replay/boot.rs`): the reason there is no such variant.
#[test]
fn a_build_from_before_the_key_reads_a_release_as_an_admission_with_no_grid() {
    /// `SymbolAdmission` exactly as v0.1.97 declared it.
    #[derive(Debug, serde::Deserialize)]
    struct V0197SymbolAdmission {
        route_key: String,
        symbol: String,
        grid: vike_model::SymbolGrid,
        #[serde(default)]
        contract_value: Option<vike_model::ContractValue>,
        #[serde(default)]
        initial_mark: Option<f64>,
        #[serde(default)]
        quote_currency: Option<String>,
        #[serde(default)]
        quote_rate: Option<f64>,
        #[serde(default)]
        rate_as_of_ms: Option<i64>,
        #[serde(default)]
        initial_margin_requirement: Option<f64>,
    }
    /// The one `Command` variant this test reads, as v0.1.97 declared it.
    #[derive(Debug, serde::Deserialize)]
    enum V0197Command {
        AdmitSymbol(Box<V0197SymbolAdmission>),
    }
    #[derive(Debug, serde::Deserialize)]
    enum V0197Ingest {
        Command(V0197Command),
    }
    #[derive(Debug, serde::Deserialize)]
    enum V0197Record {
        Command { sequence: u64, now_ms: i64, message: V0197Ingest },
    }

    let record = serde_json::to_vec(&JournalRecord::Command {
        sequence: 7,
        now_ms: 1_000,
        message: Ingest::Command(vike_execution::Command::AdmitSymbol(Box::new(
            vike_execution::SymbolAdmission::releasing(
                vike_execution::testing::account_key("binance#ALT"),
                "ETHUSDT",
            ),
        ))),
    })
    .unwrap();
    assert!(String::from_utf8_lossy(&record).contains(r#""release":true"#), "the key is there");
    let V0197Record::Command { sequence: seq, now_ms, message: msg } =
        serde_json::from_slice(&record).expect("the old reader must not refuse a release");
    assert_eq!((seq, now_ms), (7, 1_000));
    let V0197Ingest::Command(V0197Command::AdmitSymbol(a)) = msg;
    assert_eq!((a.route_key.as_str(), a.symbol.as_str()), ("binance#ALT", "ETHUSDT"));
    assert!(
        a.grid.tick_size.is_none() && a.grid.lot_size.is_none(),
        "an incomplete grid: refused there"
    );
    assert!(
        a.contract_value.is_none()
            && a.initial_mark.is_none()
            && a.quote_currency.is_none()
            && a.quote_rate.is_none()
            && a.rate_as_of_ms.is_none()
            && a.initial_margin_requirement.is_none(),
        "and nothing else that build could fold"
    );
}

// ---------------------------------------------------------------------------------------
// `Event::CommissionCorrection` — a later commission correction of a folded fill (decision 0238): a new EVENT
// tag, carried by the existing `Command` record, so no new record kind and no format step
// ---------------------------------------------------------------------------------------

fn commission_correction_ingest() -> Ingest {
    Ingest::Event(vike_model::events::Event::CommissionCorrection(
        vike_model::events::CommissionCorrectionEvent {
            trade_id: "0001f4e8.6540b5a1.01.01".into(),
            order_client_id: key("c1"),
            venue: Venue::Ibkr,
            symbol: "AAPL.SMART.USD".into(),
            last_price: 190.0,
            extra_commission: 1.25,
            commission_asset: vike_model::Asset::from_word("USD"),
            timestamp: 9,
        },
    ))
}

/// **An adjustment is ONE `Command` record and reads back verbatim**, so the boot replay re-folds it: the same ingest
/// the live core journaled. The header it is written under is NOT raised: the format version stays what the segment
/// was stamped (no lazy step is owed, see the next test for what an older build does with it).
#[test]
fn a_commission_correction_round_trips_as_one_command_record_and_stamps_no_step() {
    let dir = tmp_dir("fee-adjustment-cmd");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_command(1_000, &commission_correction_ingest()).unwrap();
    drop(j);
    assert_eq!(
        Journal::latest_segment_version(&dir).unwrap(),
        Some(crate::format::BINARY_VERSION),
        "no step stamped: the segment keeps the version it was opened at"
    );
    match Journal::read_all(&dir, &table()).unwrap().remove(0) {
        JournalRecord::Command { message: msg, now_ms: 1_000, .. } => assert_eq!(
            vike_order_sessions::test_support::in_table(|| serde_json::to_string(&msg)).unwrap(),
            vike_order_sessions::test_support::in_table(|| serde_json::to_string(
                &commission_correction_ingest()
            ))
            .unwrap(),
            "the same ingest the core journaled"
        ),
        other => panic!("expected a Command, got {other:?}"),
    }
    let written = framed_payloads(&dir);
    assert!(written[0].contains(r#""type":"CommissionCorrectionEvent""#), "{written:?}");
}

/// **A journal that never carried an adjustment is read and written exactly as before**: a fill, the event beside it,
/// keeps its bytes (no key of the new event appears in it), and a pre-event segment replays unchanged.
#[test]
fn a_journal_without_an_adjustment_writes_and_reads_what_it_always_did() {
    let dir = tmp_dir("fee-adjustment-absent");
    let mut j = Journal::open_named(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    j.append_command(1_000, &account_state_ingest(None)).unwrap();
    drop(j);
    let written = framed_payloads(&dir);
    assert!(
        !written[0].contains("CommissionCorrection") && !written[0].contains("extra_commission"),
        "{written:?}"
    );
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 1);
}

/// **A build from before the event refuses a record that carries one, the way it refuses every unknown tag.** The old
/// build's `Event` has no `CommissionCorrectionEvent` tag, so serde reports an unknown variant for the frame, `walk_frames` ends the
/// segment as `JournalCorruptCause::ParseFailed`, and the boot restore sets the directory aside (a rollback past the first
/// adjustment moves the journal aside first, `crates/vike-journal/CLAUDE.md`). Modelled by the tag any build with a
/// shorter list would not know: the SAME refusal, read through the current `Event`.
#[test]
fn a_build_that_does_not_know_the_tag_refuses_the_frame_as_an_unknown_variant() {
    vike_order_sessions::test_support::in_table(|| {
        let record = serde_json::to_string(&JournalRecord::Command {
            sequence: 3,
            now_ms: 1_000,
            message: commission_correction_ingest(),
        })
        .unwrap();
        assert!(record.contains(r#""type":"CommissionCorrectionEvent""#));
        serde_json::from_str::<JournalRecord>(&record).expect("this build reads its own tag");
        let from_the_future = record.replace(
            r#""type":"CommissionCorrectionEvent""#,
            r#""type":"CommissionCorrectionFromAnOlderBuild""#,
        );
        let err = serde_json::from_str::<JournalRecord>(&from_the_future)
            .expect_err("an unknown event tag must not parse");
        assert!(err.to_string().contains("unknown variant"), "{err}");
    });
}

// ---------------------------------------------------------------------------------------
// `JournalSnapshotContingency::contingency_type` (wave 4 of the order kinds): a FORMAT STEP, stamped lazily. A
// bracket leg writes no key, so its `Snapshot` keeps its bytes and its stamp; an OUO leg writes one, which
// an older build would ignore (below), so a `Snapshot` holding one is stamped `ORDER_LIST_VERSION`
// (`format_tests.rs`'s `the_header_rises_to_22_only_for_an_order_list_or_an_ouo_leg`).
// ---------------------------------------------------------------------------------------

/// A leg whose shape gives its type writes the pre-key bytes, and those read back `None`; an OUO leg
/// writes its type, and a build from before the key (its `JournalSnapshotContingency`, copied verbatim) reads
/// that leg back WITHOUT it: as OCO, the misfold the format step's stamp exists to refuse.
#[test]
fn a_build_from_before_the_key_reads_an_ouo_leg_as_oco() {
    /// `JournalSnapshotContingency` exactly as it was declared before the key.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct PreKeySnapContingency {
        order_client_id: String,
        parent: Option<String>,
        linked: Vec<String>,
        active: bool,
        #[serde(default)]
        held_request: Option<vike_model::OrderRequest>,
    }
    let leg = |contingency_type| JournalSnapshotContingency {
        order_client_id: key("stop"),
        parent: Some(key("entry")),
        linked: vec![key("t1")],
        active: true,
        held_request: None,
        contingency_type,
    };
    // a key's serde is its text through the table in scope
    with_order_table(&table(), || {
        let bracket = serde_json::to_string(&leg(None)).unwrap();
        assert_eq!(
            bracket,
            r#"{"order_client_id":"stop","parent":"entry","linked":["t1"],"active":true}"#
        );
        assert_eq!(
            serde_json::from_str::<JournalSnapshotContingency>(&bracket).unwrap(),
            leg(None)
        );

        let ouo = serde_json::to_string(&leg(Some(vike_model::ContingencyType::Ouo))).unwrap();
        assert!(ouo.ends_with(r#","contingency_type":"OUO"}"#), "{ouo}");
        let old: PreKeySnapContingency =
            serde_json::from_str(&ouo).expect("the old reader must not refuse");
        assert_eq!(
            old,
            PreKeySnapContingency {
                order_client_id: "stop".into(),
                parent: Some("entry".into()),
                linked: vec!["t1".into()],
                active: true,
                held_request: None,
            }
        );
    });
}

// ---------------------------------------------------------------------------------------
// `OrderReleasePrice::venue` (the attributes wave, decision 0267's 2.13): a FORMAT STEP, stamped lazily.
// A release read on the order's own venue writes no key, so its records keep their bytes and their
// stamp; one naming a venue writes it, which a v23 build cannot PARSE (below), so a journal carrying
// one is stamped `RELEASE_VENUE_VERSION` (`format_tests.rs`'s
// `the_header_rises_to_24_only_for_a_release_read_on_another_venue`).
// ---------------------------------------------------------------------------------------

/// **A v23 build REFUSES a journal holding a release read on another venue, and reads one without it
/// as it always did.** The shapes below are the v23 build's `OrderRelease` and `OrderReleasePrice`, COPIED
/// VERBATIM (both `deny_unknown_fields`), and its `check_version` (`MIN_READABLE_VERSION..=23`). A
/// journal whose held release reads the order's own venue (a write-ahead `Submit` and a `Snapshot`'s held
/// order) keeps `BASE_VERSION` and the v23 bytes, which that build reads. One naming a venue is stamped
/// 24, which that build's header check refuses first; past it, the frame itself would not parse (an
/// unknown field of a `deny_unknown_fields` struct fails the whole record: `JournalCorruptCause::ParseFailed`,
/// a boot restore that restores NOTHING), which is why the step is a stamp and not a silent key.
#[test]
fn a_v23_build_refuses_a_release_read_on_another_venue_and_reads_one_on_its_own_venue() {
    /// `OrderRelease` exactly as the v23 build declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct V23Release {
        at: i64,
        #[serde(default)]
        price: Option<V23PriceCondition>,
    }
    /// `OrderReleasePrice` exactly as the v23 build declared it.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct V23PriceCondition {
        symbol: String,
        level: f64,
        side: vike_model::OrderReleasePriceSide,
    }
    // The v23 build's own range (its floor was 4); since format 30 it refuses every journal this build writes.
    let v23_build_reads = |v: u32| (4..=crate::format::LEG_LIMIT_EXERCISE_VERSION).contains(&v);
    let req = |venue: Option<&str>| vike_model::OrderRequest {
        order_client_id: key("c1"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL.SMART.USD.STK".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1.0),
        release: Some(vike_model::OrderRelease {
            at: 5_000,
            price: Some(vike_model::OrderReleasePrice {
                symbol: "BTCUSDT".into(),
                level: 100.0,
                side: vike_model::OrderReleasePriceSide::Below,
                venue: venue.map(|w| vike_model::Venue::from_word(w).expect("a roster word")),
            }),
        }),
        ..Default::default()
    };
    // A journal of one write-ahead submit and one `Snapshot` holding it: its stamp, its two frames and the
    // `release` of each.
    let journal = |tag: &str, venue: Option<&str>| {
        let dir = tmp_dir(tag);
        let mut j = Journal::open_named(&dir, small_config()).unwrap();
        j.share_order_sessions(table());
        let submit = vike_model::OrderIntent::Submit(Box::new(req(venue)));
        j.append_command(1_000, &Ingest::Command(vike_execution::Command::Order(submit))).unwrap();
        let held = [OrderHeldRelease {
            route_key: vike_execution::testing::account_key("ibkr"),
            request: req(venue),
        }];
        let books =
            JournalSnapshotParts { held_releases: &held, ..JournalSnapshotParts::default() };
        j.append_snap(2_000, &snap_engines(), "sess", 0, 0, books, 1).unwrap();
        drop(j);
        assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 2, "this build reads it back");
        let seg = std::fs::read(segment_files(&dir).remove(0)).unwrap();
        let stamp = u32::from_le_bytes(seg[4..8].try_into().unwrap());
        let frames = framed_payloads(&dir);
        let cmd: serde_json::Value = serde_json::from_str(&frames[0]).unwrap();
        let snap: serde_json::Value = serde_json::from_str(&frames[1]).unwrap();
        let releases = [
            cmd["Command"]["message"]["Command"]["Order"]["Submit"]["release"].clone(),
            snap["Snapshot"]["held_releases"][0]["request"]["release"].clone(),
        ];
        (stamp, frames, releases)
    };

    let (stamp, frames, releases) = journal("release-venue-own", None);
    assert_eq!(stamp, crate::format::BINARY_VERSION, "no venue, no step past the floor");
    assert!(!v23_build_reads(stamp), "format 30: a v23 build refuses the header of every journal");
    let v23_bytes = concat!(
        r#""release":{"at":5000,"#,
        r#""price":{"symbol":"BTCUSDT","level":100.0,"side":"below"}}"#
    );
    for (frame, release) in frames.iter().zip(releases) {
        assert!(frame.contains(v23_bytes), "the v23 bytes: {frame}");
        let old: V23Release = serde_json::from_value(release).expect("a v23 build reads it");
        let condition = V23PriceCondition {
            symbol: "BTCUSDT".into(),
            level: 100.0,
            side: vike_model::OrderReleasePriceSide::Below,
        };
        assert_eq!(old, V23Release { at: 5_000, price: Some(condition) });
    }

    let (stamp, frames, releases) = journal("release-venue-binance", Some("binance"));
    assert_eq!(stamp, crate::format::BINARY_VERSION, "the release door (24) is below the floor");
    assert!(!v23_build_reads(stamp), "a v23 build refuses the header");
    for (frame, release) in frames.iter().zip(releases) {
        assert!(frame.contains(r#""side":"below","venue":"binance"}"#), "{frame}");
        let err = serde_json::from_value::<V23Release>(release)
            .expect_err("past the header, a v23 build could not parse the frame either");
        assert!(err.to_string().contains("unknown field `venue`"), "{err}");
    }
}

/// A combo leg priced by the net writes the pre-key bytes; a leg with its own limit writes it, and a
/// build from before the key (its `OrderComboLeg`, copied verbatim) reads that leg back WITHOUT it, so its
/// `build_combo` lowers the spec as a combo MARKET order: the misfold format 23's stamp exists to refuse.
#[test]
fn a_build_from_before_the_key_reads_a_leg_limit_as_no_limit() {
    /// `OrderComboLeg` exactly as it was declared before the key.
    #[derive(Debug, PartialEq, serde::Deserialize)]
    struct PreKeyComboLeg {
        symbol: String,
        ratio: i32,
    }
    let leg = |limit| vike_model::OrderComboLeg { symbol: "A".into(), ratio: 1, limit };
    let by_net = serde_json::to_string(&leg(None)).unwrap();
    assert_eq!(by_net, r#"{"symbol":"A","ratio":1}"#);
    assert_eq!(serde_json::from_str::<vike_model::OrderComboLeg>(&by_net).unwrap(), leg(None));

    let by_leg = serde_json::to_string(&leg(Some(0.03))).unwrap();
    assert_eq!(by_leg, r#"{"symbol":"A","ratio":1,"limit":0.03}"#);
    let old: PreKeyComboLeg =
        serde_json::from_str(&by_leg).expect("the old reader must not refuse");
    assert_eq!(old, PreKeyComboLeg { symbol: "A".into(), ratio: 1 });
}

/// **A combo leg is STRICT (the owner's ruling 14, 2026-11-11):** a record carrying a leg key this build does not know
/// fails to parse, so `walk_frames` ends the segment as `JournalCorruptCause::ParseFailed` and the boot restore sets the directory
/// aside, where the combo would otherwise replay without the key. Every key a build ever wrote into a leg reads.
#[test]
fn a_combo_leg_key_this_build_does_not_know_refuses_the_record() {
    let combo = vike_model::OrderIntent::Combo(Box::new(vike_model::OrderCombo {
        venue: vike_model::Venue::Deribit,
        side: 1,
        qty: 1.0,
        legs: vec![
            vike_model::OrderComboLeg { symbol: "A".into(), ratio: 1, limit: Some(0.03) },
            vike_model::OrderComboLeg { symbol: "B".into(), ratio: -1, limit: Some(0.01) },
        ],
        net_limit: None,
        time_in_force: vike_model::TimeInForce::Gtc,
        account: None,
        order_client_id: Some(key("c1")),
    }));
    with_order_table(&table(), || {
        let record = serde_json::to_string(&JournalRecord::Command {
            sequence: 3,
            now_ms: 1_000,
            message: Ingest::Command(vike_execution::Command::Order(combo)),
        })
        .unwrap();
        serde_json::from_str::<JournalRecord>(&record)
            .expect("every leg key a build ever wrote reads");
        let leg = r#"{"symbol":"A","ratio":1,"limit":0.03}"#;
        assert!(record.contains(leg), "{record}");
        let from_the_future =
            record.replace(leg, r#"{"symbol":"A","ratio":1,"limit":0.03,"weight":2}"#);
        let err = serde_json::from_str::<JournalRecord>(&from_the_future)
            .expect_err("an unknown leg key must stop the read, never be dropped");
        assert!(err.to_string().contains("unknown field `weight`"), "{err}");
    });
}
