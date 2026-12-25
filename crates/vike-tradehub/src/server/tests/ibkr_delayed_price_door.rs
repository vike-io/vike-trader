//! **An IBKR stock whose stream is only DELAYED is admitted, priced and recorded as delayed** (decision 0140: an
//! order MAY be priced off delayed data, the label is information and never a gate), driven through the
//! production chain into a REAL core: the ibkr feed's `PriceTap::labelled_quotes` behind a `DataClientSinkPriceTap` over the
//! `CoreLaneSink`, read back by the door through the tap's `door_price`, as `lane_twin_pricing` does for a lane
//! twin.
//!
//! The account the owner runs has no real-time stock entitlement, so every stock is delayed (about 15 minutes
//! old). The tap used to REFUSE such a stream by name (`no price feed for ...: ... is delayed ...`), which refused
//! every new stock and offered one cure, a market-data subscription no API buys. What these pin: the stock is
//! admitted and its order reaches the venue; the order's record (the registry's request, hence the published
//! order view the GUI badges) and its `PRE-TRADE` line say delayed; a stream that has stated no label is still no
//! price; and a real-time label, when the venue serves one, is what an order records.
//!
//! DOCS-SHAPED: the ticks are scripted. What the paper gateway really sends for a stock is `vike_ibkr`'s
//! `ibkr_delayed_price_smoke`, run by hand on a lane.

use std::sync::Arc;
use vike_gatewayhub_client::trade::SymbolPropertiesRequestError;

use vike_data::DataClientSink;
use vike_execution::SymbolAdmission;
use vike_model::{AccountTier, StreamDelay, StreamLabel, StreamWord, SymbolGrid};

use super::admits_any_symbol::{Node, limit, production_sink, wait_until};
use crate::feeds::price_tap::PriceTap;
use crate::server::symbol_admission::{AccountReadiness, SymbolAdmitter};
use crate::testutil::quote_of;

const IBKR: &str = "ibkr";
const MSFT: &str = "MSFT";

/// The facts source the production node has for ibkr's stocks, with the gatewayhub's answer scripted (a one-cent
/// grid, whole shares) and the price the REAL tap's `door_price`.
struct TapFacts {
    tap: Arc<PriceTap>,
}

impl SymbolAdmitter for TapFacts {
    fn admission(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        Ok(SymbolAdmission {
            route_key,
            symbol: symbol.into(),
            grid: SymbolGrid {
                tick_size: Some(0.01),
                lot_size: Some(1.0),
                ..SymbolGrid::default()
            },
            contract_value: None,
            initial_mark: None,
            initial_mark_ms: None,
            quote_currency: None,
            quote_rate: None,
            rate_as_of_ms: None,
            initial_margin_requirement: None,
            release: false,
            margin_mode: None,
        })
    }
    fn price(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        let venue = route_key.venue.word();
        self.tap.door_price(venue, symbol)
    }
    /// The door does not hold an order for a first price here: a missing one answers at once, without the hold.
    fn waits(&self) -> bool {
        false
    }
}

impl AccountReadiness for TapFacts {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}

/// The codes of the `PRE-TRADE` notes (`vike_core::runtime::NoteCoreOrderFlow::PricedOffDelayed`) the core published
/// for `order_client_id`, the order each names first.
fn pre_trade_notes(node: &Node, order_client_id: &str) -> Vec<vike_errors::ErrorCode> {
    let id = vike_core::runtime::NoteCoreOrderFlowId::PricedOffDelayed.word();
    let id = vike_errors::ErrorId(vike_utility::fnv::fnv1a64(id.as_bytes()));
    let order = vike_errors::ParamValue::order(order_client_id);
    let snap = node.core.snapshot_cell().load();
    snap.recent_notes
        .iter()
        .flat_map(|twins| twins.notes.iter())
        .filter_map(|n| match &n.line {
            vike_execution::RecentLine::Runtime { says } => Some(says.code()),
            _ => None,
        })
        .filter(|code| code.id == id && code.params().first() == Some(&order))
        .collect()
}

/// **A stock with only delayed ticks is admitted and priced, and the order says delayed.** Before any label the
/// door has no price (fail closed: it is not known what the quote is), then a delayed two-sided quote releases
/// the order, the engine admits the stock, the venue gets the order, and the order's record and its `PRE-TRADE`
/// line carry the label. On the base this is refused `no price feed for `MSFT`: ... is delayed ...`.
#[test]
fn a_stock_with_only_delayed_ticks_is_admitted_priced_and_recorded_delayed() {
    let tap = Arc::new(PriceTap::labelled_quotes());
    let facts = TapFacts { tap: Arc::clone(&tap) };
    let mut node = Node::start(IBKR, "AAPL", AccountTier::Demo);
    let sink = production_sink(&node, &tap);

    // A quote of a stream that has stated no label is no price: the order is refused for want of one.
    sink.quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Ibkr, MSFT),
        quote_of(399.0, 401.0),
    );
    let why = node
        .send(limit("msft-0", IBKR, MSFT, 1.0, 401.0), Some(&facts))
        .expect_err("no label, no price");
    assert!(why.contains("no price on this node yet"), "{why}");
    assert!(node.submitted.lock().unwrap().is_empty(), "a refusal sends the venue nothing");

    // IBKR labels the stream delayed (the label first, then the quote, as the quotes pump sends them).
    sink.data_delay(IBKR, MSFT, StreamWord::Lane(StreamLabel::Quotes), StreamDelay::DELAYED);
    sink.quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Ibkr, MSFT),
        quote_of(399.0, 401.0),
    );
    let order_client_id = node
        .send(limit("msft-1", IBKR, MSFT, 1.0, 401.0), Some(&facts))
        .expect("a delayed price is a price: the stock is admitted and the order goes");
    assert_eq!(order_client_id, "msft-1");
    let seen = node.venue_saw("msft-1");
    assert_eq!(seen.symbol, MSFT);
    assert_eq!(
        seen.data_delay,
        Some(StreamDelay::DELAYED),
        "the order was priced off delayed data"
    );
    wait_until("the admission to publish", || node.blocks().iter().any(|b| b.trades(MSFT)));

    // The record the GUI and the operator read: the published order carries the label, and the core wrote the
    // order's one PRE-TRADE line.
    wait_until("the order to publish", || {
        node.core.snapshot_cell().load().order("msft-1").is_some()
    });
    let snap = node.core.snapshot_cell().load();
    let order = snap.order("msft-1").unwrap();
    assert_eq!(order.data_delay, Some(StreamDelay::DELAYED));
    use vike_core::runtime::NoteCoreOrderFlow::PricedOffDelayed;
    let order = vike_model::OrderClientId::new("msft-1");
    let pre_trade = PricedOffDelayed { order, symbol: MSFT.into(), delay: "delayed" };
    assert_eq!(pre_trade_notes(&node, "msft-1"), [pre_trade.error_code()]);
    node.core.shutdown_and_join();
}

/// **Real-time is what an order records once the venue serves it** (IBKR serves real-time for a class the
/// account IS entitled to, whatever was asked): a stream relabelled real-time makes the next order's record
/// real-time, with no `PRE-TRADE` line; and for a stock not yet admitted, the price noted under the delayed
/// label is not read under the new one (it would be called real-time while a quarter of an hour old).
#[test]
fn a_real_time_label_is_what_the_order_records_when_the_venue_serves_it() {
    let tap = Arc::new(PriceTap::labelled_quotes());
    let facts = TapFacts { tap: Arc::clone(&tap) };
    let mut node = Node::start(IBKR, "AAPL", AccountTier::Demo);
    let sink = production_sink(&node, &tap);

    sink.data_delay(IBKR, MSFT, StreamWord::Lane(StreamLabel::Quotes), StreamDelay::DELAYED);
    sink.quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Ibkr, MSFT),
        quote_of(399.0, 401.0),
    );
    node.send(limit("msft-d", IBKR, MSFT, 1.0, 401.0), Some(&facts)).expect("delayed");
    assert_eq!(node.venue_saw("msft-d").data_delay, Some(StreamDelay::DELAYED));

    sink.data_delay(IBKR, MSFT, StreamWord::Lane(StreamLabel::Quotes), StreamDelay::RealTime);
    sink.quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Ibkr, MSFT),
        quote_of(401.0, 403.0),
    );
    node.send(limit("msft-r", IBKR, MSFT, 1.0, 403.0), Some(&facts)).expect("real-time");
    assert_eq!(node.venue_saw("msft-r").data_delay, Some(StreamDelay::RealTime));
    wait_until("the order to publish", || {
        node.core.snapshot_cell().load().order("msft-r").is_some()
    });
    assert!(pre_trade_notes(&node, "msft-r").is_empty(), "a real-time order writes no line");
    assert_eq!(pre_trade_notes(&node, "msft-d").len(), 1, "the delayed one wrote its line");

    // A stock the door has not admitted: its delayed price does not survive the relabel.
    const NVDA: &str = "NVDA";
    sink.data_delay(IBKR, NVDA, StreamWord::Lane(StreamLabel::Quotes), StreamDelay::DELAYED);
    sink.quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Ibkr, NVDA),
        quote_of(199.0, 201.0),
    );
    sink.data_delay(IBKR, NVDA, StreamWord::Lane(StreamLabel::Quotes), StreamDelay::RealTime);
    let why = node
        .send(limit("nvda-gap", IBKR, NVDA, 1.0, 201.0), Some(&facts))
        .expect_err("the delayed price is not the real-time stream's");
    assert!(why.contains("no price on this node yet"), "{why}");
    node.core.shutdown_and_join();
}
