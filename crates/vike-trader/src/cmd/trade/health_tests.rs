use std::io;

use super::*;
use vike_client::health::{DatahubAnswer, RESTARTED_RECENTLY_MS, Reads, span, unknown};
use vike_client::hubkeys::DEVICE_KEY_WORDS;
use vike_datahub_client::gateway_status::GatewayStatusReply;
use vike_hub_protocol::call::HubCallError;
use vike_model::TradingState;
use vike_tradehub_client::node_words::running_tiers;
use vike_tradehub_client::proto::{FEATURE_HUB_LINKS, FEATURE_RECONCILE_VERBS};
use vike_tradehub_client::refusals::RefusalTradehub;
use vike_tradehub_client::wire::{
    AccountDirectoryAccountWire, AccountDirectoryWire, ArmingNotRunningViewWire,
    BalanceWithheldWire, CoreCountersWire, CoreSnapshotWire, HubIdentityWire, JournalWire,
    KEY_CHANGED_WARNING, MountViewWire, OrderEmulationStopViewWire, OrderEmulationViewWire,
    OrderViewWire, PositionViewWire, PriceLinkDownWire, ReconcileAlertViewWire, TradeLinkDownWire,
    VenueBlockWire, VenueLinkDownWire, route_key,
};

const NODE: &str = "<host>:7879";

/// The snapshot read's error from a node still starting, as the client returns it: NOT NOW, under the node's
/// refusal id, in its words, and the refusal's `error`, which carries the progress.
fn starting_snapshot_error(progress: &str) -> HubCallError {
    let starting = RefusalTradehub::Starting { progress: progress.to_string() };
    HubCallError::NotNow {
        id: Some(starting.id().word().to_string()),
        text: format!("tradehub snapshot error: {starting}"),
        error: starting.checked_error().map(Box::new),
    }
}

/// A read that got no answer: the dial was refused, nothing sent.
fn unanswered(why: &str) -> HubCallError {
    HubCallError::NotSent(io::Error::new(io::ErrorKind::ConnectionRefused, why.to_string()))
}

fn parsed(args: &[&str]) -> Result<Args, args::Stop> {
    parse(args.iter().map(|s| s.to_string()))
}

// ---- synthetic nodes ----

/// An engine block: `venue` plus an optional label, at `tier`, in `state`.
fn block(venue: &str, label: Option<&str>, tier: &str, state: TradingState) -> VenueBlockWire {
    VenueBlockWire {
        account_code: None,
        order_client_id_shape: None,
        trading_status: None,
        venue: venue.into(),
        balance: 1000.0,
        realized_pnl: 0.0,
        commissions_paid: 0.0,
        funding_paid: 0.0,
        equity: 1000.0,
        unrealized: 0.0,
        missing_prices: 0,
        margin_used: 0.0,
        free_buying_power: 1000.0,
        trading_state: state,
        positions: Vec::new(),
        account: label.map(|l| vike_tradehub_client::wire::account_label(Some(l))),
        route_key: Some(route_key(venue, label).as_str().into()),
        symbols: vec!["BTCUSDT".into()],
        tier: Some(tier.into()),
        contract_values: Vec::new(),
        admits_symbols: false,
        quote_rates: Vec::new(),
        quote_rates_in: None,
        ledger_currency: None,
        currency_assumed: false,
        balance_is_own_book: false,
    }
}

fn position(symbol: &str, size: f64) -> PositionViewWire {
    PositionViewWire {
        venue: "bybit".into(),
        symbol: symbol.into(),
        position_side: "BOTH".into(),
        size,
        average_price: 2414.0,
        unrealized: 12.5,
        leverage: 2.0,
        liquidation_price: 0.0,
        mark_source: None,
        shares: Vec::new(),
        lot: None,
    }
}

fn order(order_client_id: &str, status: &str) -> OrderViewWire {
    OrderViewWire {
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        venue: "bybit".into(),
        account: Some(vike_tradehub_client::wire::account_label(Some("DEMO"))),
        symbol: "ETHUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::from_stored("limit"),
        price: Some(2000.0),
        trigger_price: None,
        status: status.into(),
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        data_delay: None,
        age_ms: None,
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

/// A resting order the node has known for `age_ms`.
fn aged(order_client_id: &str, status: &str, age_ms: u64) -> OrderViewWire {
    OrderViewWire { age_ms: Some(age_ms), ..order(order_client_id, status) }
}

fn reconcile_row(id: u64, kind: &str) -> ReconcileAlertViewWire {
    ReconcileAlertViewWire {
        id,
        account: "bybit#DEMO".into(),
        kind: kind.into(),
        detail_says: said(&format!("detail of {id}\nsecond line")),
        proposed_event_count: 1,
    }
}

/// A NOT RUNNING row stopped by the block whose badge is `badge` (`ArmingBlock::as_str`): the key the node writes.
fn not_running(
    venue: &str,
    label: Option<&str>,
    tier: Option<&str>,
    badge: &str,
) -> ArmingNotRunningViewWire {
    let block = vike_model::ArmingBlock::ALL.into_iter().find(|block| block.as_str() == badge);
    ArmingNotRunningViewWire {
        venue: venue.into(),
        account: label.map(|l| vike_tradehub_client::wire::account_label(Some(l))),
        route_key: route_key(venue, label).as_str().into(),
        tier: tier.map(Into::into),
        detail_error: None,
        block_word: Some(block.unwrap_or_else(|| panic!("{badge:?} is no block's badge"))),
        error: None,
    }
}

/// A phrase as protocol 6 carries it, its twin alone: the node's own link note with `words` its one param
/// (`vike_tradehub::link_notes::NoteTradehubLink::Said`), which a reader says back as those very words.
fn said(words: &str) -> Option<vike_errors::KeptError> {
    vike_tradehub::link_notes::NoteTradehubLink::Said { words: words.into() }
        .checked_error()
        .map(Into::into)
}

/// A held balance's reason as protocol 6 carries it (`vike_tradehub::refusals::NoteTradehubBalanceHold::Said`).
fn held_for(words: &str) -> Option<vike_errors::KeptError> {
    vike_tradehub::refusals::NoteTradehubBalanceHold::Said { words: words.into() }
        .checked_error()
        .map(Into::into)
}

/// What lies behind a refused start, in the gatewayhub's words, as the node keeps it
/// (`vike_tradehub::refusals::RefusalTradehubAdapterStart::RequestFailed`).
fn start_cause(words: &str) -> Option<vike_errors::KeptError> {
    vike_tradehub::refusals::RefusalTradehubAdapterStart::RequestFailed { error: words.into() }
        .checked_error()
        .map(Into::into)
}

/// A current node that folded: up a day, no HALT sentinel, no counter moved, two accounts, both Active, and nothing
/// wrong. [`older`] is the same node as a build that predates the frame's newer fields.
fn healthy() -> CoreSnapshotWire {
    let mut s = CoreSnapshotWire::empty();
    s.sequence = 41;
    s.uptime_ms = Some(DAY_MS);
    s.halt_sentinel = Some(false);
    s.counters = Some(CoreCountersWire::default());
    s.log_lines = Some(Vec::new());
    s.alert_deliveries_failed = Some(0);
    s.journal = Some(JOURNAL_UNDER);
    s.identity = Some(HubIdentityWire {
        name: "node-a".to_string(),
        strategy: "spread_maker".into(),
        params: String::new(),
        live: true,
        build: "vike-tradehub 0.1.72 (abc1234, clean)".into(),
        advertise_addr: String::new(),
        priced_venues: None,
    });
    s.venues = vec![
        block("binance", None, "demo", TradingState::Active),
        block("bybit", Some("DEMO"), "demo", TradingState::Active),
    ];
    s
}

const HOUR_MS: u64 = 60 * 60 * 1000;
const DAY_MS: u64 = 24 * HOUR_MS;
const MIB: u64 = 1024 * 1024;

/// [`healthy`]'s journal: two 64 MiB segments, one of them added in the last hour.
const JOURNAL_UNDER: JournalWire = JournalWire {
    total_bytes: 128 * MIB,
    segments: 2,
    bytes_per_hour: Some(64 * MIB),
    over: false,
};

/// [`healthy`] as a node that predates `uptime_ms`, `halt_sentinel`, `counters`, `log_lines`, `alert_deliveries_failed`,
/// `journal` and `age_ms` sent it.
fn older() -> CoreSnapshotWire {
    CoreSnapshotWire {
        uptime_ms: None,
        halt_sentinel: None,
        counters: None,
        log_lines: None,
        alert_deliveries_failed: None,
        journal: None,
        ..healthy()
    }
}

/// The directory that agrees with [`healthy`].
fn directory() -> AccountDirectoryWire {
    let row = |id: i64, venue: &str, label: Option<&str>, tier: &str| AccountDirectoryAccountWire {
        id,
        venue: venue.to_string(),
        label: label.map(str::to_string),
        tier: tier.to_string(),
        venue_account_id: None,
    };
    AccountDirectoryWire {
        venues: Vec::new(),
        accounts: vec![row(1, "binance", None, "demo"), row(2, "bybit", Some("DEMO"), "demo")],
    }
}

/// Every read answered: the capabilities advertise `recon-verbs`, the directory agrees.
fn reads(snap: CoreSnapshotWire) -> Reads {
    Reads {
        snap: Ok(snap),
        features: Some(Ok(vec![FEATURE_RECONCILE_VERBS.to_string()])),
        directory: Some(Ok(directory())),
        mounts: Some(Vec::new()),
        hubs: None,
    }
}

fn judged(snap: CoreSnapshotWire) -> Vec<Check> {
    judge(NODE, &reads(snap))
}

fn rows<'a>(checks: &'a [Check], name: &str) -> Vec<&'a Check> {
    checks.iter().filter(|c| c.name == name).collect()
}

/// The ONE row of `name`.
fn only<'a>(checks: &'a [Check], name: &str) -> &'a Check {
    let found = rows(checks, name);
    assert_eq!(found.len(), 1, "exactly one `{name}` row expected in {checks:#?}");
    found[0]
}

fn words(checks: &[Check]) -> Vec<&'static str> {
    checks.iter().map(|c| c.status.word()).collect()
}

fn engine_row<'a>(checks: &'a [Check], key: &str) -> &'a Check {
    checks
        .iter()
        .find(|c| c.name == "engine" && c.scope == key)
        .unwrap_or_else(|| panic!("no engine row for {key} in {checks:#?}"))
}

#[path = "health_tests/engines.rs"]
#[cfg(test)]
mod engines;
#[path = "health_tests/hops.rs"]
#[cfg(test)]
mod hops;
#[path = "health_tests/output.rs"]
#[cfg(test)]
mod output;
#[path = "health_tests/readings.rs"]
#[cfg(test)]
mod readings;
