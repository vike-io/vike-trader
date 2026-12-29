//! **A key this process's table did not give is never sent** (plan D's N5″-4): aster's own spot and perp clients behind
//! the command loop the family's `run_spot` / `run_perp` build for aster (`run_loop` through the fence,
//! the dispatch ledger and the per-symbol router). The actor's doors refuse such a key before the queue; this pins the
//! bridge's own second line behind them. A submit queued with a stranger's key ends in the terminal `OrderRejected`
//! (not sent) and a cancel in the non-terminal `OrderCancelRejected` advisory, each WITH that key and in
//! `vike_execution::ORDER_KEY_NOT_IN_TABLE`'s words; the venue is asked nothing. An
//! order keyed in the process's own table, queued after them, does reach the wire, so the silence is the key's and not
//! the rig's. Offline: a recording transport, no network (aster is mainnet).

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vike_aster::execution::rest::perp::VenueRestAsterPerp;
use vike_aster::execution::rest::spot::VenueRestAsterSpot;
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
use vike_order_sessions::test_support::key;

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

fn builder() -> Option<(String, String)> {
    Some(("0xbuilder".to_string(), "0".to_string()))
}

fn limit(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Aster,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 0.01,
        order_type: OrderType::Limit,
        price: Some(50_000.0),
        timestamp: 7,
        ..Default::default()
    }
}

/// `rest` (its order table `ours`, the process's), mounted on `BTCUSDT`, behind the family's command loop (`run_spot`'s
/// stack): a submit and a cancel of [`STRANGER`] keyed in another table, then a submit of [`OURS`] keyed in the
/// process's own. What reached the lane, and the stranger's key.
fn serve<R: VenueRest + Send + Sync + 'static>(
    rest: R,
    ours: &Arc<OrderSessions>,
) -> (Vec<Event>, OrderIdKey) {
    let stranger = OrderSessions::new().parse(STRANGER);
    let ours_key = ours.parse(OURS);
    let (tx, rx) = mpsc::channel();
    for command in [
        ExecutionClientActorCommand::Submit(
            Box::new(OrderRequest { order_client_id: stranger, ..limit(STRANGER) }),
            Instant::now(),
            Arc::clone(ours),
        ),
        ExecutionClientActorCommand::Cancel {
            intent: OrderCancelIntent::Unspecified,
            key: OrderKeyed { key: stranger, sessions: Arc::clone(ours) },
        },
        ExecutionClientActorCommand::Submit(
            Box::new(OrderRequest { order_client_id: ours_key, ..limit(OURS) }),
            Instant::now(),
            Arc::clone(ours),
        ),
        ExecutionClientActorCommand::Shutdown,
    ] {
        tx.send(command).unwrap();
    }
    let (events, mut lane) = event_channel(64);
    let routed = VenueRestPerSymbol::new(
        "BTCUSDT",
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

/// What the stranger's two commands answered: the submit's terminal not-sent refusal, the cancel's advisory; and every
/// answer that names an order names it by its key (the stranger's or ours).
fn assert_refused_unsent(lane: &[Event], stranger: OrderIdKey, ours: &OrderSessions) {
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
        [s, r, Event::OrderCancelRejected(advisory)] => {
            assert_eq!((*s, *r), (&submitted, &rejected), "the submit: {lane:?}");
            assert_eq!(advisory.order_client_id, stranger);
            assert_eq!(
                advisory.error.map(vike_errors::NestedError::written),
                not_in_table.checked_error()
            );
        }
        other => panic!("the submit's two events, then the cancel's one advisory: {other:?}"),
    }
    let ours_key = ours.parse(OURS);
    assert!(
        lane.iter().filter_map(Event::order_client_id).all(|k| *k == stranger || *k == ours_key),
        "every answer names its order's key: {lane:?}"
    );
}

#[test]
fn a_spot_order_keyed_in_another_table_is_refused_and_never_sent() {
    let wire = Wire::default();
    let spot = VenueRestAsterSpot {
        signer: NullSigner,
        transport: wire.clone(),
        base_url: "https://sapi.pin".into(),
        symbol: "BTCUSDT".into(),
        properties: grid(),
        base_asset: "BTC".into(),
        builder: builder(),
        sessions: Arc::new(OrderSessions::new()),
    };
    let ours = Arc::clone(&spot.sessions);
    let (lane, stranger) = serve(spot, &ours);
    assert_refused_unsent(&lane, stranger, &ours);
    assert_eq!(wire.sent(), ["POST https://sapi.pin/api/v3/order"], "only our own key's order");
}

#[test]
fn a_perp_order_keyed_in_another_table_is_refused_and_never_sent() {
    let wire = Wire::default();
    let perp = VenueRestAsterPerp {
        signer: NullSigner,
        transport: wire.clone(),
        base_url: "https://fapi.pin".into(),
        symbol: "BTCUSDT".into(),
        properties: grid(),
        leverage: 3.0,
        builder: builder(),
        sessions: Arc::new(OrderSessions::new()),
    };
    let ours = Arc::clone(&perp.sessions);
    let (lane, stranger) = serve(perp, &ours);
    assert_refused_unsent(&lane, stranger, &ours);
    assert_eq!(wire.sent(), ["POST https://fapi.pin/fapi/v3/order"], "only our own key's order");
}
