//! **A key this process's table did not give is never sent** (plan D's N5″-5): binance's own spot and perp clients,
//! carrying the process's table, behind the command loop the family's `run_spot` / `run_perp` build (`run_loop` through
//! the fence, the dispatch ledger and the per-symbol router). The actor's doors refuse such a key before the queue; this
//! pins the bridge's own second line behind them. A submit of a request named by a stranger's key ends in the terminal
//! `OrderRejected` (not sent; the client's own render, `crate::family::execution::signed_rest::unnamed_refusal`), and a
//! cancel in the non-terminal `OrderCancelRejected` advisory (`crate::family::execution::signed_rest::cancel_text`),
//! each naming that key and in `vike_execution::ORDER_KEY_NOT_IN_TABLE`'s words; the venue is asked nothing. An order keyed in the process's own
//! table, queued after them, does reach the wire, so the silence is the key's and not the rig's.

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vike_binance::execution::rest::perp::VenueRestBinancePerp;
use vike_binance::execution::rest::spot::VenueRestBinanceSpot;
use vike_bridge_core::confirm::{DispatchLedger, VenueRestDispatch};
use vike_bridge_core::exec_actor::submit_fence::{SubmitFence, VenueRestOrderSubmitFence};
use vike_bridge_core::exec_actor::{ExecutionClientActorCommand, OrderKeyed, run_loop};
use vike_bridge_core::execution_drive::drain_ready;
use vike_bridge_core::per_symbol::VenueRestPerSymbol;
use vike_bridge_core::refusals::VenueFailure;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::{PreparedRequest, Signer};
use vike_bridge_core::transport::{RestTransport, VenueApiError};
use vike_execution::{ORDER_KEY_NOT_IN_TABLE, event_channel};
use vike_model::events::{Event, OrderRejected, OrderSubmitted};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderCancelIntent, OrderRequest, OrderType, SymbolProperties};
use vike_order_sessions::OrderSessions;

/// The stranger: a foreign id, the first of the table that parses it. The process's table parses none, so that key
/// names nothing there. (Two v1 ids of one session would not do: each table opens the same row for it.)
const STRANGER: &str = "elsewhere";
/// Ours: a v1 id.
const OURS: &str = "0a1b2c3d18";

struct NullSigner;
impl Signer for NullSigner {
    fn prepare(&self, _p: &[(&str, String)], _m: &str, _path: &str) -> PreparedRequest {
        PreparedRequest::default()
    }
}

/// Every request it is handed, as `METHOD host+path`, each answered with an ack.
#[derive(Clone, Default)]
struct Wire(Arc<Mutex<Vec<String>>>);

impl Wire {
    fn asked(&self, method: &str, base: &str, path: &str) -> Result<Value, VenueApiError> {
        self.0.lock().unwrap().push(format!("{method} {base}{path}"));
        Ok(json!({"orderId": 11}))
    }
    fn sent(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl RestTransport for Wire {
    fn signed(
        &self,
        base: &str,
        path: &str,
        method: &str,
        _params: &[(&str, String)],
        _signer: &dyn Signer,
    ) -> Result<Value, VenueApiError> {
        self.asked(method, base, path)
    }
    fn signed_requery(
        &self,
        base: &str,
        path: &str,
        method: &str,
        _params: &[(&str, String)],
        _signer: &dyn Signer,
    ) -> Result<Value, VenueApiError> {
        self.asked(method, base, path)
    }
    fn public(
        &self,
        base: &str,
        path: &str,
        _params: &[(&str, String)],
    ) -> Result<Value, VenueApiError> {
        self.asked("GET", base, path)
    }
}

fn grid() -> SymbolProperties {
    SymbolProperties { tick_size: 0.1, step_size: 0.001, ..Default::default() }
}

fn limit(order_client_id: OrderIdKey, symbol: &str) -> OrderRequest {
    OrderRequest {
        order_client_id,
        venue: vike_model::Venue::Binance,
        symbol: symbol.into(),
        side: 1,
        qty: 0.01,
        order_type: OrderType::Limit,
        price: Some(50_000.0),
        timestamp: 7,
        ..Default::default()
    }
}

/// `rest` (which carries `ours`, the process's table), mounted on `symbol`, behind the family's command loop
/// (`run_spot`'s stack): a submit of [`STRANGER`] keyed in another table, a cancel of it, then a submit of [`OURS`]
/// keyed in the process's own, every command carrying the process's table. What reached the lane, and the stranger's
/// key.
fn serve<R: VenueRest + Send + Sync + 'static>(
    rest: R,
    ours: &Arc<OrderSessions>,
    symbol: &str,
) -> (Vec<Event>, OrderIdKey) {
    let stranger = OrderSessions::new().parse(STRANGER);
    let (tx, rx) = mpsc::channel();
    let ours_key = ours.parse(OURS);
    for command in [
        ExecutionClientActorCommand::Submit(
            Box::new(limit(stranger, symbol)),
            Instant::now(),
            Arc::clone(ours),
        ),
        ExecutionClientActorCommand::Cancel {
            intent: OrderCancelIntent::Unspecified,
            key: OrderKeyed { key: stranger, sessions: Arc::clone(ours) },
        },
        ExecutionClientActorCommand::Submit(
            Box::new(limit(ours_key, symbol)),
            Instant::now(),
            Arc::clone(ours),
        ),
        ExecutionClientActorCommand::Shutdown,
    ] {
        tx.send(command).unwrap();
    }
    let (events, mut lane) = event_channel(64);
    let routed = VenueRestPerSymbol::new(
        symbol,
        rest,
        Box::new(|label: &str| -> Result<R, VenueFailure> {
            Err(VenueFailure::from(VenueApiError {
                code: 0,
                msg: format!("no client for {label}"),
                http_status: None,
            }))
        }),
        Arc::default(),
        |_, _| {},
    );
    let (ledger, fence) = (Arc::new(DispatchLedger::default()), SubmitFence::new(events.clone()));
    run_loop(
        &VenueRestOrderSubmitFence::new(&VenueRestDispatch { rest: routed, ledger }, &fence),
        &events,
        &rx,
        Vec::new,
        Duration::from_secs(5),
    );
    (drain_ready(|| lane.try_recv().ok()), stranger)
}

/// What the stranger's two commands answered: the submit's terminal not-sent refusal, the cancel's advisory.
fn assert_refused_unsent(lane: &[Event], stranger: OrderIdKey) {
    let theirs: Vec<&Event> =
        lane.iter().filter(|event| event.order_client_id() == Some(&stranger)).collect();
    let not_in_table = vike_execution::execution_engine::RefusalExecutionOrder::OrderKeyNotInTable;
    let submitted =
        Event::OrderSubmitted(OrderSubmitted { order_client_id: stranger, timestamp: 7 });
    // The shared door writes the error alone; it renders ORDER_KEY_NOT_IN_TABLE.
    assert_eq!(not_in_table.to_string(), ORDER_KEY_NOT_IN_TABLE);
    let rejected = Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id: stranger,
        timestamp: 7,
        error: not_in_table.checked_error().map(vike_errors::NestedError::new),
    });
    match theirs.as_slice() {
        [s1, r1, Event::OrderCancelRejected(advisory)] => {
            assert_eq!((*s1, *r1), (&submitted, &rejected), "the submit: {lane:?}");
            assert_eq!(advisory.order_client_id, stranger);
            assert_eq!(
                advisory.error.map(vike_errors::NestedError::written),
                not_in_table.checked_error()
            );
        }
        other => panic!("the submit's two events, then the cancel's one advisory: {other:?}"),
    }
}

#[test]
fn a_spot_order_keyed_in_another_table_is_refused_and_never_sent() {
    let (wire, ours) = (Wire::default(), Arc::new(OrderSessions::new()));
    let spot = VenueRestBinanceSpot {
        signer: NullSigner,
        transport: wire.clone(),
        base_url: "https://api.pin".into(),
        symbol: "BTCUSDT".into(),
        properties: grid(),
        base_asset: "BTC".into(),
        link_id: Some("LINK".into()),
        sessions: Arc::clone(&ours),
    };
    let (lane, stranger) = serve(spot, &ours, "BTCUSDT");
    assert_refused_unsent(&lane, stranger);
    assert_eq!(wire.sent(), ["POST https://api.pin/api/v3/order"], "only our own key's order");
}

#[test]
fn a_perp_order_keyed_in_another_table_is_refused_and_never_sent() {
    let (wire, ours) = (Wire::default(), Arc::new(OrderSessions::new()));
    let perp = VenueRestBinancePerp {
        signer: NullSigner,
        transport: wire.clone(),
        base_url: "https://fapi.pin".into(),
        ty: vike_venues::venue_urls::UrlType::Live,
        margining: vike_model::Margining::Linear,
        symbol: "BTCUSDT".into(),
        properties: grid(),
        leverage: 3.0,
        link_id: Some("LINK".into()),
        algo_order_client_ids: Default::default(),
        sessions: Arc::clone(&ours),
    };
    let (lane, stranger) = serve(perp, &ours, "BTCUSDT.P");
    assert_refused_unsent(&lane, stranger);
    assert_eq!(wire.sent(), ["POST https://fapi.pin/fapi/v1/order"], "only our own key's order");
}
