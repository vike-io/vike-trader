//! Multi-mount correctness tests (bugs A/B/D + gap C) — the regression gates for the four ways two
//! strategies mounted over ONE account used to interfere with each other:
//!
//! - **bug A, cross-mount address collision**: the strategy's order address (then a tag, keyed
//!   `{venue}|{symbol}|{tag}`) was strategy-LOCAL (the spread maker emitted the literals `"bid"`/`"ask"`), so
//!   mount B's submit OVERWROTE mount A's order client id and A's next cancel canceled B's resting order.
//!   Today an order is named by its `OrderStrategyId` (decision 0313), which every mount mints from 1, so the
//!   core's index is keyed by `(mount slot, id)`: two mounts' id 1 are two orders.
//! - **bug B, fill/order-event misrouting**: `on_fill`/`on_order_event` picked the mount by FIRST
//!   MATCH on `(venue, symbol)`, so with two mounts on one symbol only the first ever heard
//!   anything — including about its sibling's orders.
//! - **gap C, mount identity**: `mount_id_of` derives `{venue}__{symbol}__{interval}`, which two
//!   mounts on one triple SHARE (one state sidecar, one journal identity, one budget key).
//! - **bug D, bar/tick misrouting**: `drive_strategy` (bars) and `drive_strategy_tick` (quote,
//!   trade, book) picked the mount by FIRST MATCH, so with two mounts on one series only the first
//!   ever ran `on_bar`/`on_tick_quote`/`on_tick_trade`/`on_l2_book` — the market-data twin of
//!   bug B.
//!
//! White-box, in-crate: these assert on the runtime's private order facts (its id index and its
//! `order_client_id_mount`) and `mount_ids` state, which is exactly where bugs A, B and gap C lived; bug D lived in the two
//! lane lookups, so its tests assert on a hook log. `use super::*` re-exports the runtime
//! module's items (the sibling-test-module idiom of
//! `crates/vike-core/src/runtime/tests/safe_state.rs`).

use super::*;
use std::sync::Mutex as TestMutex;
use vike_execution::testing::RecordingClient;
use vike_marketdata::{TickQuote, TickTrade};
use vike_model::MountLossAction::{CancelOnly, Flatten};
use vike_model::StrategyParams;
use vike_model::events::{FillEvent, TradeId};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

// The runtime's shared white-box builders: a synchronous `CoreThread<RecordingClient>` over a
// caller-supplied config, and the order client id a mount's strategy submit was minted under.
use crate::runtime::test_support::{core_with, order_client_id_of};
use vike_model::SymbolId;

/// The id a mount's first placing verb returns: every mount mints its own ids from 1 (decision 0313).
fn first_id() -> vike_model::OrderStrategyId {
    vike_model::OrderStrategyId::new(1).expect("an id is above zero")
}

/// What one mount's strategy does on the next `on_feed_status` dispatch — the per-mount script that
/// lets ONE driver call (`drive_strategy_feed_status` fans out to EVERY mount on the pair, each
/// with its own index) exercise two mounts independently.
#[derive(Clone, Copy)]
enum Step {
    /// place a limit labelled `"bid"` (the spread maker's own label), keeping the id `place` returns
    Quote,
    /// pull that quote by its id — the verb bug A corrupted
    Pull,
    /// do nothing (leave any resting quote alone)
    Idle,
}

/// A two-mount test strategy: quotes / pulls / idles per its OWN `step` cell, and records every
/// `on_fill` it receives under its own label so a test can prove WHICH mount heard a fill.
struct Quoter {
    label: &'static str,
    step: Arc<TestMutex<Step>>,
    fills: Arc<TestMutex<Vec<(&'static str, f64)>>>,
    /// The id its quote's `place` returned (decision 0313): what its pull names.
    quote: Option<vike_model::OrderStrategyId>,
}

impl Strategy<LiveBroker<'_>> for Quoter {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        match *self.step.lock().unwrap() {
            Step::Quote => {
                let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
                self.quote =
                    Some(OrderBroker::place(broker, SymbolId::OWN, "bid", 1, 1.0, limit, false));
            }
            Step::Pull => {
                if let Some(quote) = self.quote {
                    OrderBroker::cancel(broker, quote);
                }
            }
            Step::Idle => {}
        }
    }

    fn on_fill(&mut self, _broker: &mut LiveBroker, fill: &Fill) {
        self.fills.lock().unwrap().push((self.label, fill.size));
    }
}

/// One mount on `(sim, <symbol>, 1m)` carrying its OWN `controller_id` — most tests here pass the
/// SAME triple for both mounts, which is what makes `controller_id` load-bearing (gap C) and what
/// reproduces bugs A and B.
fn quoter_mount(
    label: &'static str,
    symbol: &str,
    controller_id: Option<&str>,
    step: &Arc<TestMutex<Step>>,
    fills: &Arc<TestMutex<Vec<(&'static str, f64)>>>,
) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: controller_id.map(str::to_string),
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        interval: "1m".into(),
        strategy: Box::new(Quoter {
            label,
            step: Arc::clone(step),
            fills: Arc::clone(fills),
            quote: None,
        })
        .into(),
    }
}

/// Two mounts on ONE `(venue, symbol, interval)`, distinguished by each mount's own
/// `controller_id`, each driven by its own [`Step`] cell and both quoting under the label `"bid"` and the
/// id 1 (each mount mints its own ids from 1).
fn two_quoter_mounts(
    step_a: &Arc<TestMutex<Step>>,
    step_b: &Arc<TestMutex<Step>>,
    fills: &Arc<TestMutex<Vec<(&'static str, f64)>>>,
) -> CoreConfig {
    CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(quoter_mount("A", "BTCUSDT", Some("maker-a"), step_a, fills)),
        extra_mounts: vec![quoter_mount("B", "BTCUSDT", Some("maker-b"), step_b, fills)],
        ..CoreConfig::default()
    }
}

/// A fill for `order_client_id` on (sim, BTCUSDT). Distinct `trade_id` per order_client_id/side/px so the account's
/// per-trade dedup never collapses two injected fills.
fn order_client_id_fill(order_client_id: &str, side: i32, qty: f64, px: f64) -> FillEvent {
    order_client_id_fill_commission(order_client_id, side, qty, px, 0.0)
}

/// [`order_client_id_fill`] with an explicit commission — the residual invariant is stated NET of commissions, so it
/// needs a fill that actually pays some.
fn order_client_id_fill_commission(
    order_client_id: &str,
    side: i32,
    qty: f64,
    px: f64,
    commission: f64,
) -> FillEvent {
    FillEvent {
        // minted by this helper — same `t-<order client id>-<side>-<px>` bytes as the `format!` it replaced
        trade_id: TradeId::prefixed("t-", format_args!("{order_client_id}-{side}-{px}")),
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side,
        last_qty: qty,
        last_price: px,
        commission,
        commission_asset: None,
        liquidity_side: "taker".to_string().into(),
        timestamp: 0,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }
}

/// **BUG A regression.** Two mounts on one (venue, symbol) both rest a quote, each under ITS id 1;
/// mount A then pulls its id 1 while B idles. A's OWN order must be canceled and B's must be left
/// RESTING.
///
/// Pre-fix, a shared address key (then `sim|BTCUSDT|bid`) meant B's submit overwrote A's order client id, so
/// A's pull canceled B's resting order — one strategy cancelling another strategy's live quote. The id index is
/// keyed by the mount slot first (`CoreOrders::id_order`).
#[test]
fn two_mounts_same_symbol_ids_do_not_collide() {
    let step_a = Arc::new(TestMutex::new(Step::Quote));
    let step_b = Arc::new(TestMutex::new(Step::Quote));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(two_quoter_mounts(&step_a, &step_b, &fills));

    // both mounts quote (one driver call fans out to every mount on the pair)
    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id_a = order_client_id_of(&core, 0);
    let order_client_id_b = order_client_id_of(&core, 1);
    assert_ne!(order_client_id_a, order_client_id_b, "each mount minted its own resting order");
    assert_eq!(
        core.ids_count(),
        2,
        "one id entry PER MOUNT, not one shared entry: {:?}",
        core.hot.orders.names_where(|f| f.strategy_id.is_some())
    );
    assert_eq!(core.id_named(0, first_id()).as_deref(), Some(order_client_id_a.as_str()));
    assert_eq!(core.id_named(1, first_id()).as_deref(), Some(order_client_id_b.as_str()));

    // A pulls its quote; B idles (its quote must stay resting).
    *step_a.lock().unwrap() = Step::Pull;
    *step_b.lock().unwrap() = Step::Idle;
    core.drive_strategy_feed_status(
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        FeedStatus::Disconnected,
    );

    assert!(
        core.hot.engine.client.cancels.iter().any(|c| *c == order_client_id_a),
        "mount A's pull must cancel A's OWN order: {:?}",
        core.hot.engine.client.cancels
    );
    assert!(
        !core.hot.engine.client.cancels.iter().any(|c| *c == order_client_id_b),
        "mount B's resting quote must be untouched by A's pull: {:?}",
        core.hot.engine.client.cancels
    );
}

/// **BUG B regression.** A fill for each mount's own order client id reaches THAT mount's `on_fill`. Pre-fix
/// the first-match-on-(venue, symbol) routing delivered BOTH fills to mount A, and mount B never
/// heard about its own execution.
#[test]
fn two_mounts_same_symbol_both_receive_fills() {
    let step_a = Arc::new(TestMutex::new(Step::Quote));
    let step_b = Arc::new(TestMutex::new(Step::Quote));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(two_quoter_mounts(&step_a, &step_b, &fills));
    core.hot.engine.collect_applied_fills = true;

    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id_a = order_client_id_of(&core, 0);
    let order_client_id_b = order_client_id_of(&core, 1);
    // no re-quoting from the on_fill drain — keep the assertion about deliveries only
    *step_a.lock().unwrap() = Step::Idle;
    *step_b.lock().unwrap() = Step::Idle;

    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id_a.as_str(), 1, 3.0, 100.0)),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id_b.as_str(), 1, 7.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();

    let got = fills.lock().unwrap().clone();
    assert_eq!(
        got,
        vec![("A", 3.0), ("B", 7.0)],
        "each mount heard exactly its OWN fill, in fold order: {got:?}"
    );
    // ...and the attribution ledger agrees with the callback routing (they share the order client id key)
    assert_eq!(core.hot.mount_attribution[0].size.to_bits(), 3.0_f64.to_bits());
    assert_eq!(core.hot.mount_attribution[1].size.to_bits(), 7.0_f64.to_bits());
}

/// **GAP C.** Two mounts that would derive the SAME `mount_id` are a configuration fault: assembly
/// panics at mount time rather than silently sharing one state sidecar / journal identity / budget
/// key. Distinct `controller_id`s are the cure (every other test in this file relies on that).
#[test]
#[should_panic(expected = "duplicate strategy-mount id")]
fn duplicate_controller_id_fails_mount_assembly() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        // the SAME id on both mounts — exactly what the assert exists to catch (an ABSENT id would
        // collide the same way here, since both mounts sit on one (venue, symbol, interval))
        strategy: Some(quoter_mount("A", "BTCUSDT", Some("maker"), &step, &fills)),
        extra_mounts: vec![quoter_mount("B", "BTCUSDT", Some("maker"), &step, &fills)],
        ..CoreConfig::default()
    };
    let _ = core_with(config);
}

/// The byte-identical guarantee: a mount with NO controller id derives exactly today's
/// `{venue}__{symbol}__{interval}` id — the id its state sidecar, its journal `mount_id` provenance
/// and its budget keys have always been written under.
#[test]
fn absent_controller_id_derives_legacy_mount_id() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(quoter_mount("A", "BTCUSDT", None, &step, &fills)),
        ..CoreConfig::default()
    };
    let core = core_with(config);
    assert_eq!(
        core.hot.mount_ids.names(),
        vec![vike_model::mount_id_with(None, "sim", "BTCUSDT", "1m")],
        "no controller id ⇒ the legacy derivation, unchanged"
    );

    // ...and naming only SOME mounts leaves every un-named one derived (the mixed config).
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(quoter_mount("A", "BTCUSDT", Some("maker-a"), &step, &fills)),
        extra_mounts: vec![quoter_mount("B", "ETHUSDT", None, &step, &fills)],
        ..CoreConfig::default()
    };
    let core = core_with(config);
    assert_eq!(
        core.hot.mount_ids.names(),
        vec!["maker_a".to_string(), vike_model::mount_id_with(None, "sim", "ETHUSDT", "1m")],
        "an un-named mount keeps the derived id"
    );
}

/// **THE REASON `controller_id` LIVES ON THE MOUNT.** A mount id is BOTH a state-sidecar FILENAME
/// and the journal attribution key, so it must travel WITH the mount. Assemble three named mounts,
/// then assemble the same three with `extra_mounts` in the OPPOSITE order: each mount must keep
/// ITS OWN id, i.e. the (symbol -> mount_id) pairing is invariant under reordering.
///
/// The predecessor shape — a POSITIONAL `CoreConfig::controller_ids` vec indexed by assembly order —
/// fails this: run 2 would hand the `SOLUSDT` mount `maker_b` and the `ETHUSDT` mount `maker_c`, so
/// on the next start each strategy would load its SIBLING's durable state out of the other's
/// sidecar file. Silently.
#[test]
fn reordering_extra_mounts_preserves_each_mount_id() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));

    // (symbol, mount_id) for every assembled mount — the pairing that must not drift.
    let pairs = |core: &CoreThread<RecordingClient<OrderSessions>>| -> Vec<(String, String)> {
        core.hot
            .mounts
            .iter()
            .flatten()
            .map(|m| m.symbol.clone())
            .zip(core.hot.mount_ids.names().into_iter().map(str::to_owned))
            .collect()
    };

    let core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(quoter_mount("A", "BTCUSDT", Some("maker-a"), &step, &fills)),
        extra_mounts: vec![
            quoter_mount("B", "ETHUSDT", Some("maker-b"), &step, &fills),
            quoter_mount("C", "SOLUSDT", Some("maker-c"), &step, &fills),
        ],
        ..CoreConfig::default()
    });
    assert_eq!(
        pairs(&core),
        vec![
            ("BTCUSDT".to_string(), "maker_a".to_string()),
            ("ETHUSDT".to_string(), "maker_b".to_string()),
            ("SOLUSDT".to_string(), "maker_c".to_string()),
        ],
    );

    // the SAME three mounts, `extra_mounts` reversed
    let core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(quoter_mount("A", "BTCUSDT", Some("maker-a"), &step, &fills)),
        extra_mounts: vec![
            quoter_mount("C", "SOLUSDT", Some("maker-c"), &step, &fills),
            quoter_mount("B", "ETHUSDT", Some("maker-b"), &step, &fills),
        ],
        ..CoreConfig::default()
    });
    assert_eq!(
        pairs(&core),
        vec![
            ("BTCUSDT".to_string(), "maker_a".to_string()),
            ("SOLUSDT".to_string(), "maker_c".to_string()),
            ("ETHUSDT".to_string(), "maker_b".to_string()),
        ],
        "each mount kept ITS OWN id — the id travels with the mount, not with the slot index"
    );
}

/// **GAP E.** The published ledger CLOSES: `Σ (mount rows) + residual == account realized, net of
/// commissions` — including a deliberately UNATTRIBUTED round trip (an operator ticket / liquidation /
/// adopted order), which is the entire reason the residual row exists.
///
/// Pre-fix, that unattributed PnL was simply absent from every mount row with nothing to catch it,
/// so `Σ MountView.realized_pnl != Account.realized_pnl` systematically and silently.
#[test]
fn residual_equals_account_minus_mounts() {
    let step_a = Arc::new(TestMutex::new(Step::Quote));
    let step_b = Arc::new(TestMutex::new(Step::Quote));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(two_quoter_mounts(&step_a, &step_b, &fills));
    core.hot.engine.collect_applied_fills = true;

    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id_a = order_client_id_of(&core, 0);
    *step_a.lock().unwrap() = Step::Idle;
    *step_b.lock().unwrap() = Step::Idle;

    // mount A round-trips 3 @ 100 -> 110 (+30 realized, attributed)...
    core.set_mount_of_name(&oid("cA-close"), 0);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id_a.as_str(), 1, 3.0, 100.0)),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill("cA-close", -1, 3.0, 110.0)),
        &mut core.hot.engine,
    );
    // ...and an OPERATOR ticket round-trips 1 @ 100 -> 120 (+20 realized, 2.0 of commissions), attributed
    // to no mount at all: its order client ids were never minted by one.
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill_commission("manual-1", 1, 1.0, 100.0, 1.0)),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill_commission("manual-2", -1, 1.0, 120.0, 1.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();

    let views = core.mount_views();
    let residual = views.last().expect("a mount exists, so the residual row is published");
    assert_eq!(
        residual.kind,
        vike_execution::MountViewKind::Residual,
        "the residual row is LAST: {views:?}"
    );
    let mount_rows: Vec<_> =
        views.iter().filter(|v| v.kind == vike_execution::MountViewKind::Mount).collect();
    assert_eq!(mount_rows.len(), 2, "one row per mount, then the residual");

    let account_net =
        core.hot.engine.account.realized_pnl - core.hot.engine.account.commissions_paid;
    let attributed: f64 = mount_rows.iter().map(|v| v.realized_pnl).sum();
    assert!(
        (attributed + residual.realized_pnl - account_net).abs() < 1e-9,
        "THE INVARIANT: mounts {attributed} + residual {} != account {account_net}",
        residual.realized_pnl
    );
    // the concrete numbers, so a sign/commission slip cannot hide behind the invariant
    assert!((attributed - 30.0).abs() < 1e-9, "mount A's +30 is the only attributed PnL");
    assert!(
        (residual.realized_pnl - 18.0).abs() < 1e-9,
        "the unattributed +20 net of its 2.0 commissions: {}",
        residual.realized_pnl
    );
    // the residual is account-wide, not a series, and carries no position/budget
    assert!(residual.venue.is_none() && residual.symbol.is_empty());
    assert_eq!(residual.position.to_bits(), 0.0_f64.to_bits());
    assert!(residual.budget.is_none() && !residual.latched);
}

/// A mount-FREE core publishes an EMPTY `mounts` vec, exactly as before — the residual row appears
/// only where there are mounts to reconcile against.
#[test]
fn no_mounts_publishes_no_residual_row() {
    let core = core_with(CoreConfig { seed_cash: 10_000.0, ..CoreConfig::default() });
    assert!(core.mount_views().is_empty(), "no mounts ⇒ no rows at all, residual included");
}

/// The three GATED latency harnesses run with no mount, and a publish builds `mount_views` on every
/// idle transition, so the mount-free build must not allocate: the `Vec` it returns has capacity
/// `0` (a reserved-but-unused row is 680 bytes malloc'd and freed per publish, on the gated hop).
#[test]
fn a_mountless_core_builds_its_mount_views_without_allocating() {
    let core = core_with(CoreConfig { seed_cash: 10_000.0, ..CoreConfig::default() });
    let views = core.mount_views();
    assert!(views.is_empty());
    assert_eq!(views.capacity(), 0, "a mount-free core must not reserve a row it never fills");
}

// ---- order_client_id_mount is BOUNDED: a terminal order's entry retires after the linger ----

/// Drive `order_client_id` to a TERMINAL FSM state through a real venue event. `OrderRejected` is the one
/// terminal the FSM accepts straight from `Initialized` — `RecordingClient` never emits the
/// `OrderSubmitted`/`OrderAccepted` a live adapter would, so a cancel would be an invalid
/// transition here. It reaches `dispatch_order_events` as `OrderEventKind::Rejected`, which is what
/// the prune queue keys off.
fn terminalize(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    order_client_id: &OrderClientId,
) {
    core.hot.bus.publish(
        Event::OrderRejected(vike_model::events::OrderRejected {
            cause: None,
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 0,
            error: None,
        }),
        &mut core.hot.engine,
    );
}

/// **THE BOUND.** `order_client_id_mount` is written once per mount-minted order and used to be erased NEVER,
/// so a maker re-quoting a few times a second grew it for the life of the process — and a restart
/// made it worse, since `vike_journal::fold::fold_order_client_id_mounts` rebuilds the map across the WHOLE readable record
/// set rather than just the tail.
///
/// A terminal order's entry now RETIRES — but only after [`ORDER_CLIENT_ID_PRUNE_LINGER_MS`], never on the
/// terminal itself (see `note_terminal_order_client_id`). A sibling mount's still-live order is untouched.
#[test]
fn a_terminal_orders_attribution_entry_is_pruned_after_the_linger() {
    let step_a = Arc::new(TestMutex::new(Step::Quote));
    let step_b = Arc::new(TestMutex::new(Step::Quote));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(two_quoter_mounts(&step_a, &step_b, &fills));
    core.hot.engine.collect_applied_fills = true;

    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id_a = order_client_id_of(&core, 0);
    let order_client_id_b = order_client_id_of(&core, 1);
    *step_a.lock().unwrap() = Step::Idle;
    *step_b.lock().unwrap() = Step::Idle;

    // A's order goes terminal. The entry must SURVIVE its own terminal — a late fill is still
    // possible, and an unattributed fill silently books into the residual row.
    terminalize(&mut core, &order_client_id_a);
    core.dispatch_applied_fills();
    assert!(
        core.mount_of_name(&order_client_id_a).is_some(),
        "the entry must outlive the terminal itself — that window is what protects a late fill"
    );
    assert_eq!(core.hot.order_client_id_terminal.len(), 1, "queued for retirement, not erased");

    // ...still there just INSIDE the window (non-vacuity: the window really is a window)...
    core.hot.engine.now_ms = ORDER_CLIENT_ID_PRUNE_LINGER_MS - 1;
    core.dispatch_applied_fills();
    assert!(
        core.mount_of_name(&order_client_id_a).is_some(),
        "one millisecond short must not retire it"
    );

    // ...and gone once it has aged out.
    core.hot.engine.now_ms = ORDER_CLIENT_ID_PRUNE_LINGER_MS;
    core.dispatch_applied_fills();
    assert!(core.mount_of_name(&order_client_id_a).is_none(), "the aged-out entry is retired");
    assert!(core.hot.order_client_id_terminal.is_empty(), "and its queue slot with it");
    assert!(
        core.mount_of_name(&order_client_id_b).is_some(),
        "a SIBLING mount's still-live order keeps its attribution: {:?}",
        core.mounted_names()
    );
}

/// **WHY THE LINGER EXISTS.** `Event::Fill` and the FSM terminal that accompanies it are separate
/// events with no ordering contract, and `Account` folds a fill regardless of FSM state — so a
/// partial fill racing its own cancel ack, or a reconnect re-delivering executions, arrives AFTER
/// the order is terminal. Pruning eagerly would make that fill ownerless, and an ownerless fill
/// books into the RESIDUAL row instead of the mount that traded it.
///
/// Terminalize, let the clock run to one millisecond INSIDE the window, then fill: it still books to
/// the mount.
#[test]
fn a_fill_arriving_after_the_terminal_is_still_attributed() {
    let step_a = Arc::new(TestMutex::new(Step::Quote));
    let step_b = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(two_quoter_mounts(&step_a, &step_b, &fills));
    core.hot.engine.collect_applied_fills = true;

    core.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id_a = order_client_id_of(&core, 0);
    *step_a.lock().unwrap() = Step::Idle;

    terminalize(&mut core, &order_client_id_a);
    core.dispatch_applied_fills();
    core.hot.engine.now_ms = ORDER_CLIENT_ID_PRUNE_LINGER_MS - 1; // still inside the window

    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id_a.as_str(), 1, 4.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();

    assert_eq!(
        core.hot.mount_attribution[0].size.to_bits(),
        4.0_f64.to_bits(),
        "a fill landing after its order's terminal still folds into the ORIGINATING mount's ledger"
    );
    assert_eq!(
        fills.lock().unwrap().clone(),
        vec![("A", 4.0)],
        "...and still reaches that mount's on_fill"
    );
}

// ---- budgets key on the MOUNT ID, so a same-triple pair can be given two ----

/// **THE RE-KEY.** Two mounts on ONE `(venue, symbol, interval)` — the exact configuration
/// `controller_id` exists to legitimize — get INDEPENDENT budgets.
///
/// Keyed on the triple (as `mount_budgets` used to be), both mounts resolved the SAME entry: each
/// latched on its own attributed loss, but against a cap neither could be given independently, and
/// giving one mount a budget silently gave it to the other. There was no spelling of "mount A caps
/// at 100, mount B is unbudgeted" at all.
#[test]
fn two_mounts_on_one_triple_get_independent_budgets() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let mut budgets = std::collections::HashMap::new();
    // NB the SANITIZED ids — `mount_id_with` turns `maker-a` into `maker_a`.
    let a = MountBudget {
        max_loss: Some(100.0),
        max_notional: None,
        loss_action: CancelOnly,
        max_leverage: None,
    };
    let b = MountBudget { max_loss: None, max_notional: Some(7.0), loss_action: Flatten, ..a };
    budgets.insert(vike_model::MountId::new("maker_a"), a);
    budgets.insert(vike_model::MountId::new("maker_b"), b);
    let core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(quoter_mount("A", "BTCUSDT", Some("maker-a"), &step, &fills)),
        extra_mounts: vec![quoter_mount("B", "BTCUSDT", Some("maker-b"), &step, &fills)],
        mount_budgets: budgets,
        ..CoreConfig::default()
    });

    assert_eq!(core.cold.mount_budget[0], Some(a), "mount A resolved ITS OWN budget");
    assert_eq!(
        core.cold.mount_budget[1],
        Some(b),
        "mount B resolved a DIFFERENT budget — under the old triple key both read the same entry"
    );
}

/// The half of the re-key that a same-entry map cannot even express: budget ONE of two same-triple
/// mounts. The other must come back unbudgeted, not silently inherit its sibling's cap.
#[test]
fn budgeting_one_of_two_same_triple_mounts_leaves_the_other_free() {
    let step = Arc::new(TestMutex::new(Step::Idle));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let mut budgets = std::collections::HashMap::new();
    budgets.insert(
        vike_model::MountId::new("maker_a"),
        MountBudget {
            max_loss: Some(50.0),
            max_notional: None,
            loss_action: CancelOnly,
            max_leverage: None,
        },
    );
    let core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(quoter_mount("A", "BTCUSDT", Some("maker-a"), &step, &fills)),
        extra_mounts: vec![quoter_mount("B", "BTCUSDT", Some("maker-b"), &step, &fills)],
        mount_budgets: budgets,
        ..CoreConfig::default()
    });
    assert!(core.cold.mount_budget[0].is_some(), "the budgeted mount");
    assert_eq!(core.cold.mount_budget[1], None, "its same-triple sibling must NOT inherit the cap");
}

// ---- bug D: bar / tick fan-out ------------------------------------------------------------------

/// What every [`Listener`] heard, in delivery order: `(mount label, hook)`.
type Heard = Arc<TestMutex<Vec<(&'static str, &'static str)>>>;

/// A mount that records each MARKET hook it is handed under its own label — and, when
/// `quote_on_bar` is set, rests one limit labelled `"bid"` per bar, so a test can see each mount's
/// orders drain under its OWN mount index.
struct Listener {
    label: &'static str,
    quote_on_bar: bool,
    /// Arms one protective sell stop at this price on the next `on_feed_status`.
    stop_price: Option<f64>,
    heard: Heard,
}

impl Strategy<LiveBroker<'_>> for Listener {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        self.heard.lock().unwrap().push((self.label, "bar"));
        if self.quote_on_bar {
            let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
            OrderBroker::place(broker, SymbolId::OWN, "bid", 1, 1.0, limit, false);
        }
    }

    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        if let Some(px) = self.stop_price {
            broker.submit_stop(-1, 1.0, px);
        }
    }

    fn on_fill(&mut self, _broker: &mut LiveBroker, _fill: &Fill) {
        self.heard.lock().unwrap().push((self.label, "fill"));
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, _event: &vike_model::OrderEvent) {
        self.heard.lock().unwrap().push((self.label, "order_event"));
    }

    fn on_tick_quote(&mut self, _broker: &mut LiveBroker, _q: &TickQuote) {
        self.heard.lock().unwrap().push((self.label, "quote"));
    }

    fn on_tick_trade(&mut self, _broker: &mut LiveBroker, _t: &TickTrade) {
        self.heard.lock().unwrap().push((self.label, "trade"));
    }

    fn on_strategy_params(&mut self, _broker: &mut LiveBroker, _params: &StrategyParams) {
        self.heard.lock().unwrap().push((self.label, "params"));
    }
}

/// A [`Listener`] mount on `(sim, BTCUSDT, <interval>)` under its own `controller_id` — two mounts
/// on one triple need distinct ids, or `assemble_core` panics on the duplicate.
fn listener_mount(
    label: &'static str,
    interval: &str,
    controller_id: &str,
    quote_on_bar: bool,
    heard: &Heard,
) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some(controller_id.to_string()),
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: interval.into(),
        strategy: Box::new(Listener {
            label,
            quote_on_bar,
            stop_price: None,
            heard: Arc::clone(heard),
        })
        .into(),
    }
}

#[path = "multi_mount/attribution.rs"]
#[cfg(test)]
mod attribution;

#[path = "multi_mount/params.rs"]
#[cfg(test)]
mod params;

#[path = "multi_mount/own_grid.rs"]
#[cfg(test)]
mod own_grid;

#[path = "multi_mount/share_reads.rs"]
#[cfg(test)]
mod share_reads;

/// A core over `mounts`, in order: the first is `CoreConfig::strategy`, the rest `extra_mounts`.
fn listener_core(mut mounts: Vec<Mount>) -> CoreThread<RecordingClient<OrderSessions>> {
    let first = mounts.remove(0);
    core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(first),
        extra_mounts: mounts,
        ..CoreConfig::default()
    })
}

/// One closed `(sim, <symbol>, <interval>)` bar at `ts`, through the real `Ingest::BarClose` arm.
fn close_bar(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    symbol: &str,
    interval: &str,
    ts: i64,
) {
    core.dispatch(Ingest::BarClose(BarUpdate {
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        interval: vike_marketdata::test_support::bar_interval(interval),
        bar: Bar {
            timestamp: ts,
            open: 100.0,
            high: 100.0,
            low: 100.0,
            close: 100.0,
            volume: 1.0,
            symbol: None,
        },
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    }));
}

/// One quote, then one trade, on `(sim, <symbol>)` at `ts`, through the real tick arms (the book arm
/// reaches the same `drive_strategy_tick`, so these two cover it).
fn quote_and_trade(core: &mut CoreThread<RecordingClient<OrderSessions>>, symbol: &str, ts: i64) {
    core.dispatch(Ingest::Quote(QuoteUpdate {
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        quote: TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid: 99.0,
            ask: 101.0,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    }));
    core.dispatch(Ingest::Trade(TradeUpdate {
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        trade: TickTrade {
            timestamp: ts,
            local_timestamp: 0,
            price: 100.0,
            size: 1.0,
            is_buyer_maker: false,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    }));
}

/// **BUG D regression.** Two mounts on ONE `(venue, symbol, interval)` both hear every closed bar
/// and every tick, in mount order. Pre-fix the bar and tick lanes picked the FIRST match, so mount
/// B's `on_bar`/`on_tick_quote`/`on_tick_trade` never ran.
#[test]
fn two_mounts_same_series_both_hear_every_bar_and_tick() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let mut core = listener_core(vec![
        listener_mount("A", "1m", "maker-a", false, &heard),
        listener_mount("B", "1m", "maker-b", false, &heard),
    ]);

    close_bar(&mut core, "BTCUSDT", "1m", 60_000);
    quote_and_trade(&mut core, "BTCUSDT", 60_500);

    let got = heard.lock().unwrap().clone();
    assert_eq!(
        got,
        vec![
            ("A", "bar"),
            ("B", "bar"),
            ("A", "quote"),
            ("B", "quote"),
            ("A", "trade"),
            ("B", "trade")
        ],
        "every mount on the series hears every bar and tick, in mount order: {got:?}"
    );
}

/// Same SYMBOL, different INTERVALS: a 1m bar reaches only the 1m mount (the bar lane keys on the
/// interval), while a tick — which belongs to no interval — reaches both.
#[test]
fn a_bar_reaches_only_its_interval_and_a_tick_reaches_every_interval() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let mut core = listener_core(vec![
        listener_mount("A", "1m", "maker-a", false, &heard),
        listener_mount("B", "5m", "maker-b", false, &heard),
    ]);

    close_bar(&mut core, "BTCUSDT", "1m", 60_000);
    quote_and_trade(&mut core, "BTCUSDT", 60_500);

    let got = heard.lock().unwrap().clone();
    assert_eq!(
        got,
        vec![("A", "bar"), ("A", "quote"), ("B", "quote"), ("A", "trade"), ("B", "trade")],
        "the 1m bar is the 1m mount's alone; ticks reach both intervals: {got:?}"
    );
}

/// Each mount's orders from ONE bar drain under its OWN mount index: two mounts on one series that
/// both rest a `"bid"` on the same bar hold two order client ids under two id keys, each mount's id 1 (the
/// bar-lane twin of [`two_mounts_same_symbol_ids_do_not_collide`]).
#[test]
fn one_bar_drains_each_mounts_orders_under_its_own_index() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let mut core = listener_core(vec![
        listener_mount("A", "1m", "maker-a", true, &heard),
        listener_mount("B", "1m", "maker-b", true, &heard),
    ]);

    close_bar(&mut core, "BTCUSDT", "1m", 60_000);

    // pre-fix `order_client_id_of(&core, 1)` panics: mount B never ran, so it submitted nothing
    let order_client_id_a = order_client_id_of(&core, 0);
    let order_client_id_b = order_client_id_of(&core, 1);
    assert_ne!(order_client_id_a, order_client_id_b, "each mount minted its own resting order");
    assert_eq!(core.id_named(0, first_id()).as_deref(), Some(order_client_id_a.as_str()));
    assert_eq!(core.id_named(1, first_id()).as_deref(), Some(order_client_id_b.as_str()));
}

/// An UNMOUNTED slot between two live mounts is skipped, and the mount after it still hears.
#[test]
fn an_unmounted_slot_is_skipped_and_the_next_mount_still_hears() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let mut core = listener_core(vec![
        listener_mount("A", "1m", "maker-a", false, &heard),
        listener_mount("B", "1m", "maker-b", false, &heard),
        listener_mount("C", "1m", "maker-c", true, &heard),
    ]);
    core.unmount_strategy_runtime("maker-b", vike_model::UnmountPosition::Keep);
    assert!(core.hot.mounts[1].is_none(), "the unmount took effect: slot 1 is a tombstone");

    close_bar(&mut core, "BTCUSDT", "1m", 60_000);
    quote_and_trade(&mut core, "BTCUSDT", 60_500);

    let got = heard.lock().unwrap().clone();
    assert_eq!(
        got,
        vec![
            ("A", "bar"),
            ("C", "bar"),
            ("A", "quote"),
            ("C", "quote"),
            ("A", "trade"),
            ("C", "trade")
        ],
        "B's tombstoned slot is skipped and C still hears: {got:?}"
    );
    // …and C's order is recorded under C's OWN slot (2), never the tombstoned slot 1, whose
    // ledger would keep absorbing its fills
    let order_client_id_c = order_client_id_of(&core, 2);
    assert_eq!(core.id_named(2, first_id()).as_deref(), Some(order_client_id_c.as_str()));
}

/// A DECLARED-leg mount and a PLAIN mount sharing one series both hear it. Mount A sits on BTCUSDT
/// and declares ETHUSDT as a same-venue leg; mount B sits on ETHUSDT itself. An ETHUSDT bar and
/// tick reach A through the declared arm and B through its own symbol, in mount order — under the
/// old first-match lookup the earlier declared mount hid the plain one (bug D's declared-leg face).
#[test]
fn a_declared_leg_and_a_plain_mount_on_one_series_both_hear_it() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let mut core = listener_core(vec![
        Mount {
            symbols: vec![MountLeg::same_venue("ETHUSDT")],
            ..listener_mount("A", "1m", "leg-a", false, &heard)
        },
        Mount { symbol: "ETHUSDT".into(), ..listener_mount("B", "1m", "plain-b", false, &heard) },
    ]);
    // the engine must accept the leg's symbol, or the bar lane returns before any mount runs
    core.hot.engine.set_extra_symbols(vec!["ETHUSDT".into()]);

    // mount A decides only with every bar of its set, its own BTCUSDT's too (decision 0307 as amended 2026-12-13):
    // both close at one instant, one moment, A stepping on its own bar first, then both on ETHUSDT's
    close_bar(&mut core, "ETHUSDT", "1m", 60_000);
    close_bar(&mut core, "BTCUSDT", "1m", 60_000);
    quote_and_trade(&mut core, "ETHUSDT", 60_500);

    let got = heard.lock().unwrap().clone();
    assert_eq!(
        got,
        vec![
            ("A", "bar"),
            ("A", "bar"),
            ("B", "bar"),
            ("A", "quote"),
            ("B", "quote"),
            ("A", "trade"),
            ("B", "trade")
        ],
        "the declared leg and the plain mount both hear the shared series, in mount order: {got:?}"
    );
}
