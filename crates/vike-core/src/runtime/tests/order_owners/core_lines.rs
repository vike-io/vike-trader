//! The lines the CORE writes into the ownership file, byte for byte (decision 0113): `own`, `venue_id`, `ledger`,
//! `forget` and `unmount` as the core's own sites send them, read back from the file a dropped core drained. Pinned
//! before the writer left vike-core for vike-tradehub-core (block 4's a2), so the move is seen to keep every byte.

use super::*;
use crate::runtime::runtime_mount_tests::{
    ShareOrders, place, share_orders, sharer_factory, trade,
};

/// The ownership file's text in `dir`.
fn file_text(dir: &Scratch) -> String {
    std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap()
}

/// A runtime mount QUOTES (`own`), the venue rests the quote under its own id (`venue_id`), the operator stops the
/// flat mount with the quote resting (its share's `ledger` line, parked) and the quote's cancel lands: nothing of the
/// mount is left (`unmount`).
#[test]
fn the_lines_of_a_quote_its_ack_and_its_mounts_stop_are_these_bytes() {
    let dir = Scratch::reserved("vco-owners-core-lines-stop");
    let step = Arc::new(TestMutex::new(Step::Quote));
    let heard: Heard = heard();
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut config = config_on(&dir, Vec::new());
    config.strategy_factory = Some(quoter_factory("RT", &step, &heard, None, &loaded));
    let mut core = assembled(config);
    core.dispatch(mount_command(spec("rt-b")));
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id =
        core.hot.engine.client.submissions.last().expect("quoted").order_client_id;
    let name = vike_order_sessions::test_support::name(order_client_id);
    core.dispatch(Ingest::Event(Event::OrderSubmitted(OrderSubmitted {
        order_client_id,
        timestamp: 0,
    })));
    core.dispatch(Ingest::Event(Event::OrderAccepted(OrderAccepted {
        order_client_id,
        venue_order_id: Some("v-rt-b".to_string().into()),
        timestamp: 0,
    })));
    core.dispatch(unmount_command("rt-b"));
    core.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id,
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    core.dispatch_applied_fills();
    drop(core);

    // the base build's bytes (`738a60c49f`, before the writer moved), the order client id put in
    let expected = concat!(
        r#"{"kind":"own","order_client_id":"<id>","mount_id":"rt_b","ts":1700000000000,"venue":"sim","symbol":"BTCUSDT","tag":"bid","order_type":"limit","price":100.0,"time_in_force":"GTC","qty":1.0,"oid":1}"#,
        "\n",
        r#"{"kind":"ledger","mount_id":"rt_b","size":0.0,"avg_px":0.0,"realized_pnl":0.0,"commissions_paid":0.0,"ts":1700000000000,"own_venue":"sim","own_symbol":"BTCUSDT","parked":true}"#,
        "\n",
        r#"{"kind":"venue_id","order_client_id":"<id>","venue_id":"v-rt-b"}"#,
        "\n",
        r#"{"kind":"unmount","mount_id":"rt_b"}"#,
        "\n",
    )
    .replace("<id>", name.as_str());
    assert_eq!(file_text(&dir), expected);
}

/// A runtime mount BUYS 2 at 100 (its `own` and its share's `ledger` line) and rests a buy of 1 (`own`); the operator
/// stops it (the parked share's `ledger` line). The next process cancels the resting order its pass finds, and once
/// the cancel lands the order is forgotten (`forget`).
#[test]
fn the_lines_of_a_fill_a_stop_and_a_forgotten_order_are_these_bytes() {
    let dir = Scratch::reserved("vco-owners-core-lines-forget");
    let orders: ShareOrders = share_orders();
    let config = |dir: &Scratch| CoreConfig {
        strategy_factory: Some(sharer_factory(&orders)),
        ..config_on(dir, Vec::new())
    };
    let open = crate::runtime::restore_tests::open;
    let mut first = assembled(open(config(&dir)));
    first.dispatch(mount_command(spec("rt-a")));
    let bought = trade(&mut first, &orders, 1, 2.0, 100.0);
    let resting = place(&mut first, &orders, 1, 1.0);
    first.dispatch(unmount_command("rt-a"));
    drop(first);

    let mut second = assembled(open(config(&dir)));
    let report = crate::runtime::restore_tests::report(&resting, OrderStatus::Accepted);
    crate::runtime::restore_tests::run(&mut second, vec![report], Vec::new());
    second.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id: vike_order_sessions::test_support::key(resting.as_str()),
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    drop(second);

    // the base build's bytes (`738a60c49f`, before the writer moved), the order client ids put in
    let expected = concat!(
        r#"{"kind":"own","order_client_id":"<bought>","mount_id":"rt_a","ts":1700000000000,"venue":"sim","symbol":"BTCUSDT","tag":"share","order_type":"limit","price":100.0,"time_in_force":"GTC","qty":2.0,"oid":1}"#,
        "\n",
        r#"{"kind":"ledger","mount_id":"rt_a","size":2.0,"avg_px":100.0,"realized_pnl":0.0,"commissions_paid":0.0,"ts":1700000000000,"own_venue":"sim","own_symbol":"BTCUSDT"}"#,
        "\n",
        r#"{"kind":"own","order_client_id":"<resting>","mount_id":"rt_a","ts":1700000000000,"venue":"sim","symbol":"BTCUSDT","tag":"share","order_type":"limit","price":100.0,"time_in_force":"GTC","qty":1.0,"oid":2}"#,
        "\n",
        r#"{"kind":"ledger","mount_id":"rt_a","size":2.0,"avg_px":100.0,"realized_pnl":0.0,"commissions_paid":0.0,"ts":1700000000000,"own_venue":"sim","own_symbol":"BTCUSDT","parked":true}"#,
        "\n",
        r#"{"kind":"forget","order_client_id":"<resting>"}"#,
        "\n",
    )
    .replace("<bought>", bought.as_str())
    .replace("<resting>", resting.as_str());
    assert_eq!(file_text(&dir), expected);
}
