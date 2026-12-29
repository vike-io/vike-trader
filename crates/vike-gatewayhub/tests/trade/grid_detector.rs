//! **The grid detector across the daemon** (decision 0337), against the real server and the real clients: while a
//! symbol's new grid waits for the datahub, the dispatch signs an order on it and refuses one off it in words before
//! the adapter; the `grid_changes` class sends every unrecorded difference on every new stream, and the datahub's
//! record ends the symbol's superseded window.
#![cfg(feature = "trade")]

use std::sync::Arc;
use std::time::Duration;

use vike_execution::ExecutionClient;
use vike_gatewayhub::testkit::gateway::TradeKit;
use vike_gatewayhub::testkit::trade::TradeLaneScript;
use vike_gatewayhub::testkit::trade_rig::{
    Rig, open, order, quick_config, rejects, rig_with, start_args,
};
use vike_gatewayhub::trade::adapters::grid_cells::GridCells;
use vike_gatewayhub_client::client::GatewayClient;
use vike_gatewayhub_client::proto::{
    AdapterReply, GridChangeCause, GridChangesDown, GridRecorded, GridStatus,
};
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

/// A rig whose lane lends a grid table over the row above, and the table.
fn grid_rig() -> (Rig, Arc<GridCells>) {
    let cells = Arc::new(GridCells::default());
    cells.kept_from(Arc::new(|_: Venue, _: &str, _: Option<&str>| Some(kept_row())));
    let lane = TradeLaneScript::new(&["binance"]).with_grid_cells(Arc::clone(&cells));
    (rig_with(lane, quick_config(), TradeKit::default()), cells)
}

/// **A coarser tick the venue announced and the datahub has not recorded: an order on it is signed, one off it is
/// refused in words and never reaches the adapter, and the record lifts the refusal.**
#[test]
fn a_superseded_symbol_signs_an_order_on_the_new_grid_and_refuses_one_off_it() {
    let (rig, cells) = grid_rig();
    let (session, mut lane) = open(&rig, "tradehub-1");
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        AdapterReply::Running { .. }
    ));
    let adapter = rig.lane.adapter("binance", None).expect("the adapter was started");
    assert_eq!(
        cells.watched(),
        vec![(Venue::Binance, "BTCUSDT".to_string())],
        "the mount is watched"
    );

    cells.announced(Venue::Binance, "BTCUSDT", |grid| grid.tick_size = 0.5);
    let mut exec = session.execution_client();
    let sessions = table();
    let on = vike_model::OrderRequest { price: Some(100.5), ..order("on-grid") };
    let off = vike_model::OrderRequest { price: Some(100.2), ..order("off-grid") };
    exec.submit(&off, &sessions).expect("written");
    exec.submit(&on, &sessions).expect("written");
    assert!(
        wait_until(WAIT, || adapter
            .submitted()
            .iter()
            .any(|o| o.order_client_id == key("on-grid"))),
        "the order on the announced grid is signed"
    );
    let seen = lane.collect_until(WAIT, 1, |i| i.venue_event().is_some());
    assert_eq!(rejects(&seen).len(), 1, "the off-grid order is refused: {seen:?}");
    assert!(
        !adapter.submitted().iter().any(|o| o.order_client_id == key("off-grid")),
        "nothing of the refused order reached the adapter"
    );

    cells.recorded(&GridRecorded { venue: Venue::Binance, symbol: "BTCUSDT".into(), stamp: 1 });
    let again = vike_model::OrderRequest { price: Some(100.2), ..order("after-record") };
    exec.submit(&again, &sessions).expect("written");
    assert!(
        wait_until(WAIT, || adapter
            .submitted()
            .iter()
            .any(|o| o.order_client_id == key("after-record"))),
        "once the datahub recorded the change, the symbol is no longer superseded"
    );
}

/// **The `grid_changes` class**: a stream is sent every unrecorded difference, a new stream is sent it again, and the
/// datahub's record (read on the stream) ends the symbol's superseded window.
#[test]
fn every_new_stream_is_sent_each_unrecorded_difference_and_a_record_ends_it() {
    let (rig, cells) = grid_rig();
    cells.announced(Venue::Binance, "BTCUSDT", |grid| grid.step_size = 0.01);

    let open_stream = || {
        GatewayClient::connect(&rig.gw.read_link(), Scope::Read)
            .expect("a Read connection")
            .open_grid_changes()
            .expect("the class opens on the datahub's Read key")
    };
    let change = |stream: &mut vike_gatewayhub_client::client::GridChangesStream| loop {
        match stream.read().expect("a frame") {
            GridChangesDown::Change(change) => break *change,
            GridChangesDown::Heartbeat => {}
        }
    };
    let mut first = open_stream();
    let sent = change(&mut first);
    assert_eq!((sent.venue, sent.symbol.as_str()), (Venue::Binance, "BTCUSDT"));
    assert_eq!((sent.status, sent.cause), (GridStatus::Listed, GridChangeCause::Event));
    assert_eq!(sent.properties.step_size, 0.01);
    drop(first);

    let mut second = open_stream();
    assert_eq!(change(&mut second), sent, "an unrecorded difference is sent again on a new stream");
    second
        .recorded(GridRecorded { venue: Venue::Binance, symbol: "BTCUSDT".into(), stamp: 7 })
        .expect("written");
    assert!(
        wait_until(WAIT, || cells.unrecorded(0).is_empty()),
        "the record read on the stream ends the symbol's superseded window"
    );
}
