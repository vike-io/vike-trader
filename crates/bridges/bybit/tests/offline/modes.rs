//! The account-mode rule at the ORDER DOOR (offline): `VenueRestPerSymbolBybit::with_mode_check` asks
//! `vike_bybit::account::modes::Modes::ensure` before the first order of a symbol and signs nothing on a refusal.
//! One scripted wire plays the venue for both the mode probe and the order client, so the order of the
//! requests is the proof that the switch comes BEFORE the order that would have been answered
//! `10001 "position idx not match position mode"`. The rule's own branches are `src/account/modes_tests.rs`.

use std::assert_matches;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use vike_bridge_core::execution_drive;
use vike_bridge_core::per_symbol::{ClientFactory, OrderClientIdSymbols};
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::SignerJson;
use vike_bridge_core::transport::VenueApiError;
use vike_bridge_core::transport::json::RestTransportJson;
use vike_bybit::account::modes::Modes;
use vike_bybit::execution::rest::per_symbol::VenueRestPerSymbolBybit;
use vike_bybit::execution::rest::{VenueRestBybit, seed_endpoints};
use vike_bybit::refusals::RefusalBybitOrder;
use vike_bybit::signer::BybitV5Signer;
use vike_errors::ErrorCode;
use vike_model::AccountTier;
use vike_model::events::Event;
use vike_model::{OrderRequest, SymbolProperties};
use vike_order_sessions::test_support::{key, table};
use vike_secrets::credentials::Credentials;

type Call = (String, Vec<(String, Value)>);

/// What the scripted venue holds for EVERY symbol asked about.
#[derive(Clone, Copy)]
struct World {
    hedge: bool,
    /// `size` of the first leg row.
    size: &'static str,
}

#[derive(Clone)]
struct Wire {
    log: Arc<Mutex<Vec<Call>>>,
    world: World,
}

impl Wire {
    fn paths(&self) -> Vec<String> {
        self.log.lock().unwrap().iter().map(|c| c.0.clone()).collect()
    }

    fn calls(&self) -> Vec<Call> {
        self.log.lock().unwrap().clone()
    }
}

fn param(call: &Call, key: &str) -> Option<String> {
    call.1.iter().find(|(k, _)| k == key).and_then(|(_, v)| v.as_str().map(str::to_string))
}

impl RestTransportJson for Wire {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        _method: &str,
        params: &[(&str, Value)],
        _signer: &dyn SignerJson,
    ) -> Result<Value, VenueApiError> {
        let owned: Vec<(String, Value)> =
            params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        let symbol =
            owned.iter().find(|(k, _)| k == "symbol").and_then(|(_, v)| v.as_str()).unwrap_or("");
        let leg = |index: i64, size: &str| json!({"symbol": symbol, "positionIdx": index, "size": size, "tradeMode": 0});
        let result = match path {
            "/v5/position/list" if self.world.hedge => {
                json!({"list": [leg(1, self.world.size), leg(2, "0")]})
            }
            "/v5/position/list" => json!({"list": [leg(0, self.world.size)]}),
            "/v5/account/info" => json!({"marginMode": "REGULAR_MARGIN", "unifiedMarginStatus": 3}),
            "/v5/order/realtime" => json!({"list": []}),
            _ => json!({"orderId": "oid-1", "list": [{"orderId": "oid-1"}, {"orderId": "oid-2"}]}),
        };
        self.log.lock().unwrap().push((path.to_string(), owned));
        Ok(json!({"retCode": 0, "retMsg": "OK", "result": result}))
    }
}

fn creds() -> Credentials {
    Credentials::for_test("k", "s", None)
}

fn client_on(symbol: &str, wire: &Wire, base_url: &str, mainnet: bool) -> VenueRestBybit<Wire> {
    VenueRestBybit {
        sessions: vike_order_sessions::test_support::table(),
        category: vike_bybit::history::Category::Linear,
        signer: BybitV5Signer::new(&creds(), || 0),
        transport: wire.clone(),
        base_url: base_url.to_string(),
        mainnet,
        symbol: symbol.to_string(),
        properties: SymbolProperties { tick_size: 0.01, step_size: 0.01, ..Default::default() },
        leverage: 1.0,
    }
}

/// A router mounted on BTCUSDT whose factory builds an ETHUSDT-style client for any other symbol (or
/// fails with `no grid for <symbol>`), with the mode check wired the way `exec::run` wires it.
fn router(
    world: World,
    grid_fetch_ok: bool,
    fetches: &Arc<AtomicUsize>,
) -> (VenueRestPerSymbolBybit<VenueRestBybit<Wire>>, Wire) {
    router_on(world, grid_fetch_ok, fetches, &demo_rest(), false)
}

/// The demo and the live REST hosts of the release seed's rows.
fn demo_rest() -> String {
    seed_endpoints(AccountTier::Demo).rest
}
fn live_rest() -> String {
    seed_endpoints(AccountTier::Live).rest
}

/// [`router`] on a chosen host and mainnet flag (the rule and every client are built on the same pair, as
/// `exec::run` builds them from one `perp::endpoints` answer).
fn router_on(
    world: World,
    grid_fetch_ok: bool,
    fetches: &Arc<AtomicUsize>,
    base_url: &str,
    mainnet: bool,
) -> (VenueRestPerSymbolBybit<VenueRestBybit<Wire>>, Wire) {
    // The router and the mode rule are handed USER names (decision 0290): the mount `BTCUSDT.P` is the kept row's
    // linear `BTCUSDT`, and the factory builds a client on the venue's name of the order's symbol, as `exec::run`'s does.
    vike_bybit::history::kept_list_for_tests();
    let wire = Wire { log: Arc::default(), world };
    let (factory_wire, fetches, base) = (wire.clone(), fetches.clone(), base_url.to_string());
    let make: ClientFactory<VenueRestBybit<Wire>> = Box::new(move |symbol: &str| {
        fetches.fetch_add(1, Ordering::SeqCst);
        match vike_bybit::instrument::class::venue_symbol(symbol) {
            Ok((venue_name, _)) if grid_fetch_ok => {
                Ok(client_on(&venue_name, &factory_wire, &base, mainnet))
            }
            _ => Err(vike_bridge_core::refusals::VenueFailure::from(VenueApiError {
                code: 0,
                msg: format!("no grid for {symbol}"),
                http_status: None,
            })),
        }
    });
    let modes =
        Arc::new(Modes::new(BybitV5Signer::new(&creds(), || 0), wire.clone(), base_url, mainnet));
    let router = VenueRestPerSymbolBybit::new(
        "BTCUSDT.P",
        client_on("BTCUSDT", &wire, base_url, mainnet),
        make,
        Arc::new(OrderClientIdSymbols::default()),
    )
    .with_mode_check(Box::new(move |symbol| modes.ensure(symbol)));
    (router, wire)
}

fn limit(order_client_id: &str, symbol: &str) -> OrderRequest {
    execution_drive::limit(vike_model::Venue::Bybit, order_client_id, symbol, 1.0, 100.0)
}

const HEDGE_FLAT: World = World { hedge: true, size: "0" };
const HEDGE_HELD: World = World { hedge: true, size: "0.5" };
const ONE_WAY: World = World { hedge: false, size: "0" };

#[test]
fn a_hedge_symbol_is_switched_to_one_way_before_the_first_order_is_signed() {
    let (router, wire) = router(HEDGE_FLAT, true, &Arc::default());
    let events = router.submit_order(&limit("c1", "BTCUSDT.P"), &table());
    assert_matches!(events.last(), Some(Event::OrderAccepted(a)) if a.order_client_id == key("c1"));
    assert_eq!(
        wire.paths(),
        [
            "/v5/position/list",
            "/v5/order/realtime",
            "/v5/position/switch-mode",
            "/v5/account/info",
            "/v5/order/create"
        ]
    );
    let calls = wire.calls();
    assert_eq!(param(&calls[2], "symbol").as_deref(), Some("BTCUSDT"));
    assert_eq!(
        calls[2].1.iter().find(|(k, _)| k == "mode").map(|(_, v)| v.clone()),
        Some(json!(0))
    );
}

#[test]
fn a_second_order_on_the_same_symbol_is_not_probed_again() {
    let (router, wire) = router(HEDGE_FLAT, true, &Arc::default());
    router.submit_order(&limit("c1", "BTCUSDT.P"), &table());
    let before = wire.paths().len();
    router.submit_order(&limit("c2", "btcusdt.p"), &table());
    router.submit_order(&limit("c3", ""), &table());
    assert_eq!(wire.paths().len(), before + 2, "two orders, two creates, no probe");
    assert!(wire.paths()[before..].iter().all(|p| p == "/v5/order/create"));
}

#[test]
fn a_one_way_symbol_costs_two_reads_and_no_write() {
    let (router, wire) = router(ONE_WAY, true, &Arc::default());
    router.submit_order(&limit("c1", "BTCUSDT.P"), &table());
    assert_eq!(wire.paths(), ["/v5/position/list", "/v5/account/info", "/v5/order/create"]);
}

#[test]
fn a_hedge_symbol_that_cannot_be_switched_is_a_terminal_rejection_in_words_and_nothing_is_signed() {
    let (router, wire) = router(HEDGE_HELD, true, &Arc::default());
    let events = router.submit_order(&limit("c1", "BTCUSDT.P"), &table());
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(&events[0], Event::OrderSubmitted(s) if s.order_client_id == key("c1"));
    match &events[1] {
        Event::OrderRejected(reject) => {
            assert_eq!(reject.order_client_id, key("c1"));
            // the mode rule's refusal, its words (the rule's own sentence) read back
            let error = reject.error.map(vike_errors::NestedError::written);
            let why = error.as_ref().map(execution_drive::error_texts).unwrap_or_default().concat();
            assert_eq!(
                error,
                RefusalBybitOrder::ModeRefused { why: why.clone() }.checked_error(),
                "{reject:?}"
            );
            for word in ["BTCUSDT", "HEDGE", "holds an open position"] {
                assert!(why.contains(word), "{word}: {why}");
            }
        }
        other => panic!("expected a terminal OrderRejected, got {other:?}"),
    }
    assert!(!wire.paths().iter().any(|p| p.contains("order/create") || p.contains("switch-mode")));
    // A cancel never asks the mode rule.
    let before = wire.paths().len();
    router.cancel_order(key("c1"), &table()).expect("cancel");
    assert_eq!(wire.paths()[before..], ["/v5/order/cancel"]);
}

#[test]
fn a_foreign_symbol_is_checked_after_its_grid_and_on_its_own_symbol() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let (router, wire) = router(HEDGE_FLAT, true, &fetches);
    let events = router.submit_order(&limit("c1", "ETHUSDT.P"), &table());
    assert_matches!(events.last(), Some(Event::OrderAccepted(_)));
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
    for call in wire.calls() {
        assert_eq!(
            param(&call, "symbol").as_deref().or(Some("ETHUSDT")),
            Some("ETHUSDT"),
            "{}",
            call.0
        );
    }
    assert!(wire.paths().contains(&"/v5/position/switch-mode".to_string()));
}

#[test]
fn an_unknown_symbol_is_refused_for_its_grid_before_any_mode_probe() {
    let (router, wire) = router(HEDGE_FLAT, false, &Arc::default());
    let events = router.submit_order(&limit("c1", "NOPEUSDT.P"), &table());
    match events.last() {
        Some(Event::OrderRejected(reject)) => assert_eq!(
            reject.error.map(vike_errors::NestedError::written),
            RefusalBybitOrder::NoClient { why: "no grid for NOPEUSDT.P".to_string() }
                .checked_error(),
            "{reject:?}"
        ),
        other => panic!("expected a rejection, got {other:?}"),
    }
    assert!(wire.paths().is_empty(), "{:?}", wire.paths());
}

#[test]
fn a_mounted_batch_the_mode_rule_refuses_is_refused_order_by_order() {
    let (router, wire) = router(HEDGE_HELD, true, &Arc::default());
    let events = router.submit_batch(&[limit("c1", "BTCUSDT.P"), limit("c2", "")], &table());
    let rejected: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) => Some(r.order_client_id),
            _ => None,
        })
        .collect();
    assert_eq!(rejected, [key("c1"), key("c2")], "{events:?}");
    assert!(!wire.paths().iter().any(|p| p.contains("create")), "{:?}", wire.paths());

    // The same batch on a one-way symbol takes the native batch.
    let (native, wire) = self::router(ONE_WAY, true, &Arc::default());
    native.submit_batch(&[limit("c1", "BTCUSDT.P"), limit("c2", "")], &table());
    assert_eq!(wire.paths().last().map(String::as_str), Some("/v5/order/create-batch"));
}

/// OWNER RULING 2026-10-26: no exchange write on a live account. A rule flagged mainnet (the account's TYPE),
/// whatever host it names, the demo one included, asks the venue NOTHING: the order goes straight to the
/// venue, as it did before the rule existed, even on a symbol the venue holds in hedge mode.
#[test]
fn a_live_account_is_never_probed_or_written_and_its_order_goes_straight_to_the_venue() {
    for base_url in [live_rest(), demo_rest(), "https://unused.invalid".to_string()] {
        let (router, wire) = router_on(HEDGE_FLAT, true, &Arc::default(), &base_url, true);
        let events = router.submit_order(&limit("c1", "BTCUSDT.P"), &table());
        assert_matches!(events.last(), Some(Event::OrderAccepted(_)), "{base_url}");
        assert_eq!(wire.paths(), ["/v5/order/create"], "{base_url}");

        // An admitted symbol too: its grid is fetched, then its order is signed, and no mode is probed.
        let (router, wire) = router_on(HEDGE_FLAT, true, &Arc::default(), &base_url, true);
        router.submit_order(&limit("c2", "ETHUSDT.P"), &table());
        assert_eq!(wire.paths(), ["/v5/order/create"], "{base_url}");
    }
}

/// **The host decides nothing** (PLAN trap 1 of the `venue_url` work): a DEMO account whose `trade` row names
/// another host (an operator moved it) still has its hedge symbol put in one-way before the first order.
///
/// Base (the host compare `!mainnet && base_url == DEMO_REST`): no probe, no switch, and the order went out on
/// the hedge symbol to be refused `10001`.
#[test]
fn a_demo_account_on_a_moved_host_still_has_its_modes_put_right() {
    let (router, wire) =
        router_on(HEDGE_FLAT, true, &Arc::default(), "https://api-demo-moved.bybit.example", false);
    let events = router.submit_order(&limit("c1", "BTCUSDT.P"), &table());
    assert_matches!(events.last(), Some(Event::OrderAccepted(_)));
    assert!(wire.paths().contains(&"/v5/position/switch-mode".to_string()), "{:?}", wire.paths());
    assert_eq!(wire.paths().last().map(String::as_str), Some("/v5/order/create"));
}

/// A transport that answers every signed request `10001 "position idx not match position mode"`, the
/// venue's refusal of a one-way order on a hedge symbol (measured on the demo host).
struct HedgeRefuses;

impl RestTransportJson for HedgeRefuses {
    fn signed(
        &self,
        _base: &str,
        _path: &str,
        _method: &str,
        _params: &[(&str, Value)],
        _signer: &dyn SignerJson,
    ) -> Result<Value, VenueApiError> {
        Ok(
            json!({"retCode": 10001, "retMsg": "position idx not match position mode", "result": {}}),
        )
    }
}

fn refusing_client(base_url: &str, mainnet: bool) -> VenueRestBybit<HedgeRefuses> {
    VenueRestBybit {
        sessions: vike_order_sessions::test_support::table(),
        category: vike_bybit::history::Category::Linear,
        signer: BybitV5Signer::new(&creds(), || 0),
        transport: HedgeRefuses,
        base_url: base_url.to_string(),
        mainnet,
        symbol: "BTCUSDT".to_string(),
        properties: SymbolProperties { tick_size: 0.01, step_size: 0.01, ..Default::default() },
        leverage: 1.0,
    }
}

fn errors(events: &[Event]) -> Vec<Option<ErrorCode>> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) => Some(r.error.map(vike_errors::NestedError::written)),
            _ => None,
        })
        .collect()
}

/// A hedge symbol's order on a MAINNET account is refused in words that name the mismatch and the hand fix, on
/// the single and the batch path, whatever host its row names; on a demo account the venue's own text follows the
/// request and the code, as every refusal's does (the rule handles it).
#[test]
fn a_live_hedge_reject_names_the_mismatch_and_the_hand_fix() {
    let venue_text = "position idx not match position mode";
    let live = refusing_client(&demo_rest(), true);
    let mut all = live.submit_order(&limit("c1", "BTCUSDT.P"), &table());
    all.extend(live.submit_batch(&[limit("c2", "BTCUSDT.P"), limit("c3", "BTCUSDT.P")]));
    let hedge =
        RefusalBybitOrder::HedgeLive { symbol: "BTCUSDT".to_string(), msg: venue_text.to_string() };
    let w = hedge.to_string();
    for word in
        ["BTCUSDT", "HEDGE", "ONE-WAY", "10001", venue_text, "changes no LIVE account's mode"]
    {
        assert!(w.contains(word), "{word}: {w}");
    }
    assert!(w.contains("One-Way position mode"), "the hand fix: {w}");
    assert_eq!(errors(&all), [hedge.checked_error(); 3], "{all:?}");

    let demo = refusing_client(&live_rest(), false);
    let mut all = demo.submit_order(&limit("c1", "BTCUSDT.P"), &table());
    all.extend(demo.submit_batch(&[limit("c2", "BTCUSDT.P")]));
    let said = |path: &str, order: &str| {
        RefusalBybitOrder::Failed {
            request: format!(
                "bybit POST {path} (category linear, symbol BTCUSDT, orderLinkId {order})"
            ),
            code: 10001,
            msg: venue_text.to_string(),
        }
        .checked_error()
    };
    assert_eq!(
        errors(&all),
        [said("/v5/order/create", "c1"), said("/v5/order/create-batch", "c2")],
        "demo keeps the venue's own words"
    );
}
