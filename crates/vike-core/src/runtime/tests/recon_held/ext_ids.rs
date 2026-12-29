//! **A venue order we never sent is keyed from its TYPED parts** (decision 0317's end state, the fence's P6): a
//! reconcile pass's `EXT-` ids (a coid-less row's, a venue position's legs) and an operator confirm's drop are made by
//! the table from the venue and the venue's own id, or from the leg's numbers; the core builds and parses no text. A
//! key is the FOREIGN key of the text it always was, so the journal (format 50 writes a foreign key as its text) and a
//! snapshot's JSON (a key's serde is its text through the table) keep their bytes, pinned here.

use super::*;
use vike_execution::Ingest;
use vike_model::events::Event;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{in_table, name, table};

/// The local 0.5 BTC the venue stopped reporting, as an operator's confirm of its `OrphanLocalPosition` row hands it
/// to the drop (`operator_confirm.rs`'s `confirming_an_orphan_local_position_drops_it_and_books_nothing`).
fn orphan_of(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
) -> vike_execution::recon::ReconcileOrphanPosition {
    hold(c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let (&id, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(id);
    assert_eq!(held_quantity(c, SYMBOL), 0.5, "PREMISE: local holds it");
    hold(c, pass(vec![position("ETHUSDT", 3.0, 1_000 + PASS_MS)]));
    c.cold
        .reconcile_alerts
        .values()
        .find(|h| h.kind == ReconcileDivergenceKind::OrphanLocalPosition)
        .and_then(|h| h.orphan_position.clone())
        .expect("PREMISE: the local BTC position is orphaned")
}

/// The drop's `EXT-` key is made from its parts (the engine's venue, the row's symbol and side, the pass clock): the
/// core builds no `DROP-` text and parses none. Base: one parse (the core built the text, `key_of_external` parsed it).
/// (Debug builds count parses: `vike_order_sessions::parses_on_this_thread`.)
#[cfg(debug_assertions)]
#[test]
fn a_confirms_drop_is_keyed_from_its_parts_and_parses_nothing() {
    let mut c = core();
    let orphan = orphan_of(&mut c);
    c.hot.engine.now_ms = 7_000;
    let before = vike_order_sessions::parses_on_this_thread();
    let dropped = c.drop_orphan_position(0, &orphan);
    assert_eq!(
        vike_order_sessions::parses_on_this_thread() - before,
        0,
        "the drop's key is made from its parts: no text parsed"
    );
    assert!(
        matches!(dropped, Ok(crate::runtime::NoteCoreReconOutcome::Dropped { .. })),
        "PREMISE: the phantom is dropped"
    );
}

/// **The `EXT-` keys keep their bytes** (a "does not move" pin, captured on the base): a held coid-less missed fill's
/// accept and fill and a venue-only position's leg, by their texts, as the journal writes each event (a `Command`
/// record, its dictionary frame before it; the segment's header, which names the format, left out) and as a snapshot's
/// JSON writes them; and the drop's key, by its text.
#[test]
fn the_ext_keys_keep_their_journal_and_snapshot_bytes() {
    let mut missed = core();
    hold(&mut missed, ReconcileReports { fills: vec![missed_fill("t1")], ..pass(Vec::new()) });
    let mut external = core();
    hold(&mut external, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let events: Vec<Event> = [&missed, &external]
        .iter()
        .flat_map(|c| c.cold.reconcile_alerts.values())
        .flat_map(|h| h.proposed_events.clone())
        .collect();
    let names: Vec<String> = events
        .iter()
        .map(|e| match e {
            Event::OrderAccepted(a) => name(a.order_client_id).to_string(),
            Event::Fill(f) => name(f.order_client_id).to_string(),
            other => panic!("a synthesized event names its order: {other:?}"),
        })
        .collect();
    assert_eq!(names, ["EXT-bybit-v9", "EXT-bybit-v9", "EXT-bybit-POS-BTCUSDT.P-1000-0"]);

    let mut c = core();
    let orphan = orphan_of(&mut c);
    c.hot.engine.now_ms = 7_000;
    assert!(c.drop_orphan_position(0, &orphan).is_ok(), "PREMISE: the phantom is dropped");
    assert!(
        table().lookup("EXT-bybit-DROP-BTCUSDT.P-BOTH-7000").is_some(),
        "the drop's key is its `EXT-` text, byte for byte"
    );

    let records: Vec<vike_journal::JournalRecord> = events
        .iter()
        .zip(0u64..)
        .map(|(e, sequence)| vike_journal::JournalRecord::Command {
            sequence,
            now_ms: 0,
            message: Ingest::Event(e.clone()),
        })
        .collect();
    let header = vike_journal::typed_segment_bytes(0, &[], 0, &table()).len();
    let bytes = vike_journal::typed_segment_bytes(0, &records, 0, &table());
    let hex: String = bytes[header..].iter().map(|b| format!("{b:02x}")).collect();
    let json = in_table(|| serde_json::to_string(&events)).expect("the events serialize");
    assert_eq!(
        (hex.as_str(), json.as_str()),
        (
            "1e00000002bc9fdbc10000001901010002140307020c4558542d62796269742d76390276390a16000000694cf62ac1ff02\
             010109425443555344542e50020204555344543600000069ea7618c100010031010100002c0d7f1701027431020c4558\
             542d62796269742d7639020102000000000000f03f000000000000594002010a0064000000fee5d87bc10002005f0101\
             00005a0d7f16011e4558542d504f532d62796269742d425443555344542e502d313030302d30021e4558542d62796269\
             742d504f532d425443555344542e502d313030302d30020102000000000000e03f000000000000594002d00f00",
            concat!(
                r#"[{"type":"OrderAccepted","order_client_id":"EXT-bybit-v9","venue_order_id":"v9","timestamp":5},"#,
                r#"{"type":"FillEvent","trade_id":"t1","order_client_id":"EXT-bybit-v9","venue":"bybit","#,
                r#""symbol":"BTCUSDT.P","side":1,"last_qty":1.0,"last_price":100.0,"commission":0.0,"#,
                r#""commission_asset":"USDT","liquidity_side":"taker","timestamp":5,"mark_price":null,"#,
                r#""position_side":"BOTH"},"#,
                r#"{"type":"FillEvent","trade_id":"EXT-POS-bybit-BTCUSDT.P-1000-0","#,
                r#""order_client_id":"EXT-bybit-POS-BTCUSDT.P-1000-0","venue":"bybit","symbol":"BTCUSDT.P","#,
                r#""side":1,"last_qty":0.5,"last_price":100.0,"commission":0.0,"liquidity_side":"","#,
                r#""timestamp":1000,"mark_price":null,"position_side":"BOTH"}]"#,
            ),
        ),
        "the journal's bytes and a snapshot's JSON of the `EXT-` keys"
    );
}
