//! **A datahub that is down keeps the superseded window** (decision 0337, the spec's §7): a difference the datahub
//! read and never acked (it went down before it recorded it) leaves the symbol superseded, so an order off the venue's
//! new grid is still refused in words and one on it signed, and the next stream sends the difference again; only the
//! datahub's `GridRecorded` ends the window.
#![cfg(feature = "trade")]

use std::sync::Arc;
use std::time::Duration;

use vike_execution::ExecutionClient;
use vike_gatewayhub::testkit::gateway::TradeKit;
use vike_gatewayhub::testkit::trade::TradeLaneScript;
use vike_gatewayhub::testkit::trade_rig::{
    open, order, quick_config, rejects, rig_with, start_args,
};
use vike_gatewayhub::trade::adapters::grid_cells::GridCells;
use vike_gatewayhub_client::client::{GatewayClient, GridChangesStream};
use vike_gatewayhub_client::proto::{AdapterReply, GridChangesDown, GridRecorded};
use vike_hub_protocol::auth::Scope;
use vike_log::poll::wait_until;
use vike_model::{Asset, Contract, ContractPerp, Instrument, Margining, SymbolProperties, Venue};
use vike_order_sessions::test_support::{key, table};

const WAIT: Duration = Duration::from_secs(5);

/// The datahub's row of binance `BTCUSDT`: a tick of 0.1, a lot of 0.001.
fn kept_row() -> Instrument {
    let contract = Contract::Perp(ContractPerp {
        margining: Margining::Linear,
        settle: Asset::USDT,
        value_currency: None,
        funding_interval_ms: None,
        settling_ms: None,
    });
    Instrument::new(Venue::Binance, "BTCUSDT", "BTC", "USDT", contract).with_properties(
        SymbolProperties { tick_size: 0.1, step_size: 0.001, ..Default::default() },
    )
}

/// The next difference a stream sends.
fn next_change(stream: &mut GridChangesStream) -> vike_gatewayhub_client::proto::GridChange {
    loop {
        match stream.read().expect("a frame") {
            GridChangesDown::Change(change) => return *change,
            GridChangesDown::Heartbeat => {}
        }
    }
}

#[test]
fn a_datahub_that_went_down_before_its_record_keeps_the_window_and_off_grid_orders_refused() {
    let cells = Arc::new(GridCells::default());
    cells.kept_from(Arc::new(|_: Venue, _: &str, _: Option<&str>| Some(kept_row())));
    let lane = TradeLaneScript::new(&["binance"]).with_grid_cells(Arc::clone(&cells));
    let rig = rig_with(lane, quick_config(), TradeKit::default());
    let (session, mut lane) = open(&rig, "tradehub-1");
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        AdapterReply::Running { .. }
    ));
    let adapter = rig.lane.adapter("binance", None).expect("the adapter was started");
    let open_stream = || {
        GatewayClient::connect(&rig.gw.read_link(), Scope::Read)
            .expect("a Read connection")
            .open_grid_changes()
            .expect("the class opens on the datahub's Read key")
    };

    cells.announced(Venue::Binance, "BTCUSDT", |grid| grid.tick_size = 0.5);
    // The datahub reads the difference and goes down before it records it: no ack.
    let mut first = open_stream();
    let sent = next_change(&mut first);
    drop(first);

    let mut exec = session.execution_client();
    let sessions = table();
    let off = vike_model::OrderRequest { price: Some(100.2), ..order("off-grid") };
    let on = vike_model::OrderRequest { price: Some(100.5), ..order("on-grid") };
    exec.submit(&off, &sessions).expect("written");
    exec.submit(&on, &sessions).expect("written");
    assert!(
        wait_until(WAIT, || adapter
            .submitted()
            .iter()
            .any(|o| o.order_client_id == key("on-grid"))),
        "an order on the venue's new grid is signed while the datahub is away"
    );
    let seen = lane.collect_until(WAIT, 1, |i| i.venue_event().is_some());
    assert_eq!(rejects(&seen).len(), 1, "the off-grid order is refused in words: {seen:?}");
    assert!(!adapter.submitted().iter().any(|o| o.order_client_id == key("off-grid")));
    assert_eq!(cells.unrecorded(0).len(), 1, "the window stays open with nothing recorded");

    // The datahub is back: the difference comes again, and its record ends the window.
    let mut back = open_stream();
    assert_eq!(next_change(&mut back), sent, "sent again on the new stream");
    back.recorded(GridRecorded { venue: Venue::Binance, symbol: "BTCUSDT".into(), stamp: 9 })
        .expect("written");
    assert!(wait_until(WAIT, || cells.unrecorded(0).is_empty()), "the record ends the window");
}
