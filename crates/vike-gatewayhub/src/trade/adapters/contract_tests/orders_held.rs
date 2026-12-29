//! A held arm (`ArmingHeldBelowLive::OrdersHeld`): it binds its tier and sends nothing.
use super::*;
use std::sync::Arc;
use vike_execution::ExecutionClient;
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, keys, table};

/// What the planted held venue's client was asked to do — only what passed the hold reaches it.
static SUBMITS: AtomicUsize = AtomicUsize::new(0);
static MODIFIES: AtomicUsize = AtomicUsize::new(0);
static CANCELS: AtomicUsize = AtomicUsize::new(0);

/// The bound client of the planted held venue: it COUNTS, so a test can see an order reach it.
/// It refuses nothing itself — the forgetful bridge the start's hold exists for.
struct CountingClient;

impl ExecutionClient for CountingClient {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        _request: &vike_model::OrderRequest,
        _sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        SUBMITS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn modify(
        &mut self,
        _order: &vike_model::OrderRequest,
        _sessions: &Arc<OrderSessions>,
        _q: Option<f64>,
        _p: Option<f64>,
    ) -> Result<(), &'static str> {
        MODIFIES.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: OrderIdKey,
        _sessions: &Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        CANCELS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// A venue whose probe answers `Armed` at LIVE with every order held, and whose `start` binds live
/// and hands back a client that would send whatever it is given.
struct HeldRow;

const HELD_LIVE: ArmingResolution = ArmingResolution::Armed {
    tier: AccountTier::Live,
    held_below_live: Some(ArmingHeldBelowLive::OrdersHeld),
};

impl VenueAdapter for HeldRow {
    fn venue(&self) -> vike_model::Venue {
        vike_model::Venue::Okx
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        VenueAdapterDeclaration { grid_source: GridSource::InHand, ..PLANTED_DECLARATION }
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        HELD_LIVE
    }
    fn start(&self, _req: AdapterRequest<'_>) -> AdapterOutcome {
        AdapterOutcome {
            exec: VenueAdapterExecutionOutcome::Running(VenueAdapterExecutionRunning {
                client: Box::new(CountingClient),
                bound_tier: AccountTier::Live,
                grid: Some(grid(0.5)),
                contract_value: None,
                margin_mode: None,
                leg_grids: Vec::new(),
            }),
            reconcile: Some(Box::new(EmptyReconcile)),
            identity: None,
        }
    }
}

static HELD: HeldRow = HeldRow;
static HELD_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&HELD)];

fn order(order_client_id: &str) -> vike_model::OrderRequest {
    vike_model::OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Okx,
        symbol: "BTC-USDT-SWAP".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        timestamp: 7,
        ..Default::default()
    }
}

/// The fold: a held arm is a row AT the bridge's tier with `OrdersHeld` — at live and at demo —
/// and the no-downgrade rule still beats it (a held DEMO arming under a `live` tier does not run).
#[test]
fn the_fold_honours_a_held_arm_at_its_own_tier() {
    use crate::trade::adapters::contract::resolution_to_arming as fold;
    let held = Some(ArmingHeldBelowLive::OrdersHeld);
    assert_eq!(
        fold(HELD_LIVE, AccountTier::Live),
        (Some(AccountTier::Live), ArmingBlock::OrdersHeld)
    );
    let held_demo = ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: held };
    assert_eq!(
        fold(held_demo, AccountTier::Demo),
        (Some(AccountTier::Demo), ArmingBlock::OrdersHeld)
    );
    assert_eq!(
        fold(held_demo, AccountTier::Live),
        (None, ArmingBlock::LiveCredentialsAbsent),
        "a live account never trades demo, held or not"
    );
    let vars = HashMap::new();
    assert_eq!(
        crate::trade::adapters::arming::venue_arming_under(
            &HELD_REG,
            "okx",
            &vars,
            &vike_config::Flags::default(),
            no_credentials(),
            AccountTier::Live
        ),
        (Some(AccountTier::Live), ArmingBlock::OrdersHeld),
        "the projection says the same"
    );
}

/// **A held live arm BINDS LIVE and SENDS NOTHING.** Started through the real fold, it is a live
/// engine (in the live set, at the `Live` tier, its reconcile client kept); every submit and modify
/// is answered on the event lane — a terminal `OrderRejected`, a non-terminal
/// `OrderModifyRejected` — and NONE reaches the bridge's client, which would have sent it; a cancel
/// passes, because a hold never traps an operator in an order. Without a live risk budget it is
/// refused like any live start.
#[test]
fn a_held_live_arm_binds_live_and_sends_nothing() {
    let (tx, mut rx) = vike_execution::event_channel(16);
    let mut live = HashSet::new();
    let armed = policy("okx", AccountTier::Live);
    let risk = budget();
    let mounted = {
        let vars = HashMap::new();
        let rig = rig(&HELD_REG, &vars, Some(&armed));
        let mut env = rig.env(&tx, &mut live);
        env.reconcile_enabled = true;
        env.risk_profile = Some(&risk);
        env.policy = Some(&armed);
        vike_tradehub_core::make_engine(&mut env, "okx", "BTC-USDT-SWAP")
    };
    let (mut engine, recon) = mounted.expect("a budgeted held arm mounts");
    assert!(
        live.contains(&vike_execution::testing::account_key("okx")),
        "the held arm is recorded live"
    );
    assert_eq!(engine.tier, AccountTier::Live, "it binds the LIVE tier");
    assert!(recon.is_some(), "its reconcile client is kept: data and reconcile run");

    let rows =
        crate::trade::adapters::testutil::rows_of(&HELD_REG, "okx", &HashMap::new(), Some(&armed));
    assert_eq!(
        (rows[0].tier, rows[0].effective, rows[0].block),
        (Some(AccountTier::Live), Some(AccountTier::Live), ArmingBlock::OrdersHeld),
        "the arming screen shows the hold"
    );

    let (submits, modifies, cancels) = (
        SUBMITS.load(Ordering::SeqCst),
        MODIFIES.load(Ordering::SeqCst),
        CANCELS.load(Ordering::SeqCst),
    );
    let sessions = table();
    let intent = vike_model::OrderCancelIntent::Unspecified;
    assert_eq!(engine.client.submit(&order("held-1"), &sessions), Ok(()));
    assert_eq!(engine.client.submit_batch(&[order("held-2"), order("held-3")], &sessions), Ok(()));
    assert_eq!(engine.client.modify(&order("held-1"), &sessions, Some(2.0), None), Ok(()));
    assert_eq!(engine.client.cancel(key("held-1"), &sessions, intent), Ok(()));
    assert_eq!(SUBMITS.load(Ordering::SeqCst), submits, "no submit reached the venue client");
    assert_eq!(MODIFIES.load(Ordering::SeqCst), modifies, "no modify reached the venue client");
    assert_eq!(CANCELS.load(Ordering::SeqCst), cancels + 1, "a cancel passes the hold");

    let mut rejected = Vec::new();
    let mut modify_rejected = Vec::new();
    // A keyed send (plan D's N5″-3) is read as its event, so a keyed answer is never missed.
    while let Ok(ingest) = rx.try_recv() {
        match ingest.into_venue_event() {
            Some(Event::OrderRejected(r)) => {
                // Its `error` is the refusal (SPEC_NO_TEXT §5), and renders back to the held words.
                let held = vike_gatewayhub_client::refusals::RefusalGatewayhubTrade::OrdersHeld;
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    held.checked_error(),
                    "the held order carries its error"
                );
                rejected.push(r.order_client_id);
            }
            Some(Event::OrderModifyRejected(r)) => {
                modify_rejected.push(r.order_client_id);
            }
            _ => {}
        }
    }
    assert_eq!(rejected, keys(&["held-1", "held-2", "held-3"]), "every order gets its terminal");
    assert_eq!(modify_rejected, keys(&["held-1"]), "the modify is refused, non-terminally");

    // …and the hold does not exempt it from the live budget rule.
    let mut live = HashSet::new();
    assert!(
        start_one(&HELD_REG, "okx", "BTC-USDT-SWAP", &tx, &mut live, None, Some(&armed)).is_err(),
        "a held live arm still needs a live risk budget"
    );
}

/// The default account with nothing stored — the planted venues here read no credential.
fn no_credentials() -> vike_secrets::account_credentials::AccountCredentials<'static> {
    vike_secrets::account_credentials::AccountCredentials::none()
}
