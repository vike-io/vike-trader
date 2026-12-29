//! [`targets`] and [`readmit`]: a restart re-tells each engine the symbols it holds beyond its own,
//! before the first reconcile pass, and a venue that cannot answer costs an error line, not a start.

use super::*;
use crate::server::symbol_admission::AccountReadiness;
use crate::testutil::{account_three, admission};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};
use tracing::Level;
use vike_execution::RETIRED_ROUTE_KEY_SUFFIX;
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, BalanceMode, Engine, EventBusOutbox, SymbolAdmission};
use vike_gatewayhub_client::proto::{SymbolPropertiesRefusal, SymbolPropertiesRefusalCode};
use vike_log::capture::CapturedEvent;
use vike_model::Venue;
use vike_model::{OrderRequest, RiskLimits};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_risk::RiskGate;

fn limit(order_client_id: &str, symbol: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Bybit,
        symbol: symbol.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        timestamp: 1,
        ..Default::default()
    }
}

/// What the journal restores after a run that traded ETHUSDT on a BTCUSDT bybit engine: the REAL
/// `snapshot_state`, with nothing edited. It lists the admitted symbol in `extra_symbols` and carries
/// its `on_demand` grid row, which is exactly why a symbol listed there is not thereby "known".
fn restored() -> vike_execution::EngineSnapshot {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Bybit,
        "BTCUSDT",
    );
    // the engine keys its orders in the test table, the one `limit`'s ids are parsed into
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.admit_symbol(&admission(vike_execution::testing::account_key("bybit"), "ETHUSDT"));
    // An admitted symbol with no mark takes no opening order: the door seeds one; the fixture does it.
    engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        100.0,
        1,
    );
    let mut outbox = EventBusOutbox::default();
    engine.submit_order(&limit("own", "BTCUSDT"), 1_000, &mut outbox);
    engine.submit_order(&limit("foreign", "ETHUSDT"), 1_000, &mut outbox);
    let snap = engine.snapshot_state();
    assert_eq!(snap.extra_symbols, vec!["ETHUSDT".to_string()], "the real snapshot lists ETH");
    snap
}

fn target(route_key: &str, symbol: &str) -> ReadmitTarget {
    ReadmitTarget {
        route_key: vike_execution::testing::account_key(route_key),
        symbol: symbol.into(),
        flat: false,
    }
}

struct Facts;

impl SymbolAdmitter for Facts {
    fn admission(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        let venue = route_key.venue.word();
        if symbol == "ETHUSDT" {
            Ok(admission(route_key, symbol))
        } else {
            Err(SymbolPropertiesRequestError::Daemon(SymbolPropertiesRefusal {
                code: SymbolPropertiesRefusalCode::NoInstrument,
                reason: format!("{venue}: no instrument {symbol} in the venue's instrument list"),
                refusal_id: None,
            }))
        }
    }

    fn price(
        &self,
        _: vike_model::accounts::account_keys::AccountRef,
        _: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        Ok(Some(100.0))
    }
}

impl AccountReadiness for Facts {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}

fn restored_engine() -> Engine<RecordingClient<OrderSessions>> {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Bybit,
        "BTCUSDT",
    );
    engine.admit_symbol(&admission(vike_execution::testing::account_key("bybit"), "ETHUSDT"));
    // An admitted symbol with no mark takes no opening order: the door seeds one; the fixture does it.
    engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Bybit, "ETHUSDT"),
        100.0,
        1,
    );
    let mut outbox = EventBusOutbox::default();
    engine.submit_order(&limit("foreign", "ETHUSDT"), 1_000, &mut outbox);
    engine
}

/// Wednesday 2026-11-11 12:00 UTC: the FX week is open (`vike_venues::session::paper_waits_for_open` holds nothing back).
const WEDNESDAY_NOON: i64 = 1_794_398_400_000;

/// Saturday 2026-11-14 12:00 UTC: the FX week is closed until Sunday 2026-11-15 21:00 UTC.
const SATURDAY_NOON: i64 = WEDNESDAY_NOON + 3 * 86_400_000;

fn missed(symbol: &str, told: bool, generation: u64) -> ReadmitMiss {
    ReadmitMiss { target: target("bybit", symbol), told, generation }
}

fn far() -> Instant {
    Instant::now() + Duration::from_secs(3600)
}

fn at(events: &[CapturedEvent], level: Level) -> Vec<&CapturedEvent> {
    events.iter().filter(|e| e.level == level).collect()
}

/// A source that answers every symbol and records `(route key, symbol)` of each look and each price ask.
#[derive(Default)]
struct Asked {
    looked: std::sync::Mutex<Vec<(String, String)>>,
    priced: std::sync::Mutex<Vec<(String, String)>>,
}

impl SymbolAdmitter for Asked {
    fn admission(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        self.looked.lock().unwrap().push((route_key.word(), symbol.into()));
        Ok(admission(route_key, symbol))
    }
    fn price(
        &self,
        route_key: vike_model::accounts::account_keys::AccountRef,
        symbol: &str,
        _: bool,
    ) -> Result<Option<f64>, String> {
        self.priced.lock().unwrap().push((route_key.word(), symbol.into()));
        Ok(Some(100.0))
    }
}

impl AccountReadiness for Asked {
    fn generation(&self, _: vike_model::accounts::account_keys::AccountRef) -> u64 {
        0
    }
}

fn own(route_key: &str, symbol: &str) -> ReadmitTarget {
    ReadmitTarget {
        route_key: vike_execution::testing::account_key(route_key),
        symbol: symbol.into(),
        flat: false,
    }
}

fn position(symbol: &str, size: f64) -> vike_execution::PositionView {
    vike_execution::PositionView {
        venue: "bybit".into(),
        symbol: symbol.into(),
        position_side: vike_model::events::PositionSide::Both,
        size,
        average_price: 100.0,
        unrealized: 0.0,
        mark_source: None,
        leverage: 0.0,
        liquidation_price: 0.0,
        margin_mode: vike_model::MarginMode::Cross,
        isolated_margin: None,
        shares: Vec::new(),
        lot: None,
    }
}

fn block(
    route_key: &str,
    symbol: &str,
    tier: Option<AccountTier>,
    positions: Vec<vike_execution::PositionView>,
) -> vike_execution::VenueBlock {
    vike_execution::VenueBlock {
        venue: vike_execution::testing::account_key(route_key).venue,
        route_key: vike_execution::testing::account_key(route_key),
        symbol: symbol.into(),
        tier,
        positions,
        ..Default::default()
    }
}

fn order(
    account: Option<&str>,
    symbol: &str,
    status: vike_model::OrderStatus,
) -> vike_execution::OrderView {
    vike_execution::OrderView {
        data_delay: None,
        order_client_id: key("o"),
        venue: Venue::Bybit.into(),
        account: account.map(|a| AccountLabel::parse(a).expect("a legal label")),
        symbol: symbol.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1.0),
        trigger_price: None,
        status,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    }
}

#[path = "readmit_tests/give_back.rs"]
#[cfg(test)]
mod give_back;

#[path = "readmit_tests/targets.rs"]
#[cfg(test)]
mod targets;

#[path = "readmit_tests/re_admission.rs"]
#[cfg(test)]
mod re_admission;

#[path = "readmit_tests/retry.rs"]
#[cfg(test)]
mod retry;

#[path = "readmit_tests/hyperliquid.rs"]
#[cfg(test)]
mod hyperliquid;

#[path = "readmit_tests/budget.rs"]
#[cfg(test)]
mod budget;

#[path = "readmit_tests/tombstone.rs"]
#[cfg(test)]
mod tombstone;

#[path = "readmit_tests/margin_rate.rs"]
#[cfg(test)]
mod margin_rate;

#[path = "readmit_tests/foreign_currency.rs"]
#[cfg(test)]
mod foreign_currency;

#[path = "readmit_tests/lane_twin.rs"]
#[cfg(test)]
mod lane_twin;

#[path = "readmit_tests/not_rebuilt.rs"]
#[cfg(test)]
mod not_rebuilt;

#[path = "readmit_tests/own_symbol.rs"]
#[cfg(test)]
mod own_symbol;

#[path = "readmit_tests/published_lanes.rs"]
#[cfg(test)]
mod published_lanes;

#[path = "readmit_tests/paper_open.rs"]
#[cfg(test)]
mod paper_open;
