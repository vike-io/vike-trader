//! Attribution of a strategy's OWN orders that do not lower through a plain `Submit`: the stop a
//! mount armed and the combo a mount built. Both used to carry no mount, so their fill and their
//! refusal reached whichever mount happened to be FIRST on the pair (bug B's two leftover paths).
//!
//! A child of `multi_mount.rs` on purpose: it reuses that file's private `Listener`, `Heard` and
//! `order_client_id_fill`, and the parent is already near the crate's 1,000-line file cap.

use super::*;
use crate::runtime::test_support::{core_of, said_notes};
use vike_execution::testing::engine_on;
use vike_model::SymbolId;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

/// The `hook`s heard by every mount, in delivery order, as `(label, hook)` pairs.
fn heard_of(heard: &Heard, hook: &str) -> Vec<&'static str> {
    heard.lock().unwrap().iter().filter(|(_, h)| *h == hook).map(|(l, _)| *l).collect()
}

/// A [`Listener`] mount under its own `controller_id` that arms one sell stop at `stop_price`.
fn stopper_mount(
    label: &'static str,
    controller_id: &str,
    stop_price: f64,
    heard: &Heard,
) -> Mount {
    Mount {
        strategy: Box::new(Listener {
            label,
            quote_on_bar: false,
            stop_price: Some(stop_price),
            heard: Arc::clone(heard),
        })
        .into(),
        ..listener_mount(label, "1m", controller_id, false, heard)
    }
}

/// **A STOP FIRES FOR THE MOUNT THAT ARMED IT.** Two mounts share one pair; B arms a protective stop
/// and A arms nothing. When the stop fires and fills, B's `on_fill` hears it and B's ledger moves; A
/// hears nothing.
///
/// Pre-fix the fire minted its order with no owner (`submit_fired` never wrote `order_client_id_mount`), so the
/// fill was attributed to NO ledger and `mount_for_order` missed, so the first-mount fallback handed
/// B's stop fill to A.
#[test]
fn a_fired_stop_fill_reaches_the_mount_that_armed_it() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let mut core = listener_core(vec![
        listener_mount("A", "1m", "maker-a", false, &heard),
        stopper_mount("B", "maker-b", 90.0, &heard),
    ]);
    core.hot.engine.collect_applied_fills = true;

    core.drive_strategy_feed_status(
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        FeedStatus::Disconnected,
    );
    assert_eq!(core.cold.emulated.cond_engine.len(), 1, "B's stop is armed");
    // a bar whose low takes out the sell stop at 90
    let crash = Bar { low: 89.0, close: 89.0, ..close_bar_ohlc(100.0) };
    core.fire_conditionals_bar("sim", "BTCUSDT", &crash);
    let order_client_id = core.hot.engine.client.submissions[0].order_client_id;

    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(
            vike_order_sessions::test_support::name(order_client_id).as_str(),
            -1,
            1.0,
            90.0,
        )),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();

    assert_eq!(heard_of(&heard, "fill"), vec!["B"], "only the arming mount hears its stop's fill");
    assert_eq!(
        core.hot.mount_attribution[1].size.to_bits(),
        (-1.0_f64).to_bits(),
        "B's ledger moved"
    );
    assert_eq!(
        core.hot.mount_attribution[0].size.to_bits(),
        0.0_f64.to_bits(),
        "A's ledger did not"
    );
}

/// **A COMMISSION CORRECTION OF A MOUNT'S FILL MOVES THAT MOUNT'S COMMISSIONS, AND NOTHING ELSE** (`Event::CommissionCorrection`). The fill of
/// B's stop paid 0.5; the venue then states the execution's commission as 0.5 + 1.25. The engine books the change into the
/// account, and `dispatch_applied_fills` hands the fee-only entry to B's ledger: its `commissions_paid` follows, its size does not
/// move, and no mount hears a second `on_fill` (there was no second execution). The same event again changes nothing.
#[test]
fn a_commission_correction_of_a_mounts_fill_moves_its_ledgers_commissions_and_no_position() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let mut core = listener_core(vec![
        listener_mount("A", "1m", "maker-a", false, &heard),
        stopper_mount("B", "maker-b", 90.0, &heard),
    ]);
    core.hot.engine.collect_applied_fills = true;
    core.drive_strategy_feed_status(
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        FeedStatus::Disconnected,
    );
    let crash = Bar { low: 89.0, close: 89.0, ..close_bar_ohlc(100.0) };
    core.fire_conditionals_bar("sim", "BTCUSDT", &crash);
    let order_client_id = core.hot.engine.client.submissions[0].order_client_id;
    let fill = order_client_id_fill_commission(
        vike_order_sessions::test_support::name(order_client_id).as_str(),
        -1,
        1.0,
        90.0,
        0.5,
    );
    let trade_id = fill.trade_id.clone();
    core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
    core.dispatch_applied_fills();
    assert_eq!(
        core.hot.mount_attribution[1].commissions_paid.to_bits(),
        0.5_f64.to_bits(),
        "the fill's own commission"
    );

    let correction = |extra: f64| {
        Event::CommissionCorrection(vike_model::events::CommissionCorrectionEvent {
            trade_id: trade_id.clone(),
            order_client_id,
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            last_price: 90.0,
            extra_commission: extra,
            commission_asset: None,
            timestamp: 1,
        })
    };
    core.hot.bus.publish(correction(1.25), &mut core.hot.engine);
    core.dispatch_applied_fills();
    assert_eq!(
        core.hot.mount_attribution[1].commissions_paid.to_bits(),
        1.75_f64.to_bits(),
        "B's commissions follow the account's"
    );
    assert_eq!(
        core.hot.engine.account.commissions_paid.to_bits(),
        1.75_f64.to_bits(),
        "the account booked the same change"
    );
    assert_eq!(
        core.hot.mount_attribution[1].size.to_bits(),
        (-1.0_f64).to_bits(),
        "no position moved"
    );
    assert_eq!(
        core.hot.mount_attribution[0].commissions_paid.to_bits(),
        0.0_f64.to_bits(),
        "A's commissions did not"
    );
    assert_eq!(
        heard_of(&heard, "fill"),
        vec!["B"],
        "no second on_fill: a correction is no execution"
    );

    core.hot.bus.publish(correction(1.25), &mut core.hot.engine);
    core.dispatch_applied_fills();
    assert_eq!(
        core.hot.mount_attribution[1].commissions_paid.to_bits(),
        1.75_f64.to_bits(),
        "the same correction books nothing"
    );
    assert_eq!(heard_of(&heard, "fill"), vec!["B"]);
}

/// **A mount's row holds its position on its engine's lot, as the account does** (the owner's ruling of 2026-12-22):
/// B's stop sold in fills of 0.1 and 0.2 on a 0.1 lot is -0.3 in B's row and in the account, never the raw
/// `-0.30000000000000004`; a lot stated after the assembly is the row's once the core restates its grids
/// (`RARE_ROW_AFTER_FOLD`), and with no lot both keep the raw sum.
#[test]
fn a_mounts_row_holds_its_position_on_its_engines_lot_as_the_account_does() {
    let run = |lot: Option<f64>| {
        let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
        let mut core = listener_core(vec![
            listener_mount("A", "1m", "maker-a", false, &heard),
            stopper_mount("B", "maker-b", 90.0, &heard),
        ]);
        core.hot.engine.collect_applied_fills = true;
        core.hot.engine.gate.limits.lot_size = lot;
        core.rebuild_leg_values();
        core.drive_strategy_feed_status(Venue::Sim, "BTCUSDT".into(), FeedStatus::Disconnected);
        let crash = Bar { low: 89.0, close: 89.0, ..close_bar_ohlc(100.0) };
        core.fire_conditionals_bar("sim", "BTCUSDT", &crash);
        let name = vike_order_sessions::test_support::name(
            core.hot.engine.client.submissions[0].order_client_id,
        );
        for (qty, px) in [(0.1, 90.0), (0.2, 89.5)] {
            let fill = order_client_id_fill(name.as_str(), -1, qty, px);
            core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
            core.dispatch_applied_fills();
        }
        let account = core.hot.engine.position_size_of_key(
            vike_marketdata::Symbol::from("BTCUSDT"),
            vike_model::events::PositionSide::Both,
        );
        (core.hot.mount_attribution[1].size.to_bits(), account.to_bits())
    };
    let raw = (-0.1_f64 - 0.2).to_bits();
    assert_ne!(raw, (-0.3_f64).to_bits(), "the dust under test");
    assert_eq!(run(Some(0.1)), ((-0.3_f64).to_bits(), (-0.3_f64).to_bits()), "on the lot");
    assert_eq!(run(None), (raw, raw), "no lot: the raw sum");
}

/// **A FORCED CLOSE MOVES EACH HOLDER'S SHARE, OLDEST MOUNT FIRST** (`closed_trades.rs`'s "What is booked"): A long 2,
/// then B long 1, on one engine and symbol; the venue liquidates 2 of the 3. A, the older mount, takes the whole
/// liquidation and is flat, B keeps its 1, as their closed trades split it.
#[test]
fn a_forced_close_folds_two_mounts_shares_oldest_first() {
    let (step_a, step_b) =
        (Arc::new(TestMutex::new(Step::Idle)), Arc::new(TestMutex::new(Step::Idle)));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(two_quoter_mounts(&step_a, &step_b, &fills));
    core.hot.engine.collect_applied_fills = true;
    // A rests two bids of 1, then B one
    for (a, b) in [(Step::Quote, Step::Idle), (Step::Quote, Step::Idle), (Step::Idle, Step::Quote)]
    {
        *step_a.lock().unwrap() = a;
        *step_b.lock().unwrap() = b;
        core.drive_strategy_feed_status(Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    }
    let sent: Vec<_> = (core.hot.engine.client.submissions.iter())
        .map(|s| vike_order_sessions::test_support::name(s.order_client_id))
        .collect();
    assert_eq!(sent.len(), 3, "A's two bids and B's one");
    for order in &sent {
        let fill = order_client_id_fill(order.as_str(), 1, 1.0, 100.0);
        core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
        core.dispatch_applied_fills();
    }
    let shares = |core: &CoreThread<RecordingClient<OrderSessions>>| {
        (core.hot.mount_attribution[0].size, core.hot.mount_attribution[1].size)
    };
    assert_eq!(shares(&core), (2.0, 1.0), "A long 2, B long 1");
    let liquidated = vike_model::events::PositionLiquidated {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        position_side: vike_model::events::PositionSide::Both,
        qty: 2.0,
        liquidation_price: 90.0,
        fee: 0.0,
        timestamp: 1,
        trade_id: Some("liq-1".into()),
        route_key: None,
        fee_currency: None,
    };
    core.dispatch(Ingest::Event(Event::PositionLiquidated(liquidated)));
    assert_eq!(shares(&core), (0.0, 1.0), "A, the older, takes the whole liquidation");
}

/// **THE HOLDERS OF A FORCED CLOSE TOGETHER PAY THE COMMISSION THE ACCOUNT BOOKED**: A, B and C hold 0.3, 0.5 and 0.7 of
/// one position (1.5 in the account) and the venue liquidates it whole for a commission of 0.9. Every holder but the
/// last takes `commission * qty / whole`; the last takes what is left of the commission, so nothing of it is lost to
/// the three divisions (taken each on its own they add to 0.8999999999999999).
///
/// What is asserted, with no tolerance: A's and B's commissions are that quotient to the bit, and the three shares'
/// commissions added in mount order are the account's 0.9 to the bit. The equality is arithmetic for these numbers, not
/// luck: A's and B's parts (0.18 + 0.3) are over half the commission, so the subtraction that makes C's part rounds
/// nothing, and adding it back gives the commission exactly. (The fills pay no commission, so a share's commissions are
/// its part alone.)
#[test]
fn a_forced_closes_holders_together_pay_the_commission_the_account_booked() {
    const HELD: [f64; 3] = [0.3, 0.5, 0.7];
    const COMMISSION: f64 = 0.9;
    let steps: [_; 3] = std::array::from_fn(|_| Arc::new(TestMutex::new(Step::Quote)));
    let fills = Arc::new(TestMutex::new(Vec::new()));
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(quoter_mount("A", "BTCUSDT", Some("maker-a"), &steps[0], &fills)),
        extra_mounts: vec![
            quoter_mount("B", "BTCUSDT", Some("maker-b"), &steps[1], &fills),
            quoter_mount("C", "BTCUSDT", Some("maker-c"), &steps[2], &fills),
        ],
        ..CoreConfig::default()
    });
    core.hot.engine.collect_applied_fills = true;
    // each mount rests its bid of 1, in mount order, and the venue fills a part of each
    core.drive_strategy_feed_status(Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let sent: Vec<_> = (core.hot.engine.client.submissions.iter())
        .map(|s| vike_order_sessions::test_support::name(s.order_client_id))
        .collect();
    assert_eq!(sent.len(), 3, "one bid a mount");
    for (order, qty) in sent.iter().zip(HELD) {
        let fill = order_client_id_fill(order.as_str(), 1, qty, 100.0);
        core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
        core.dispatch_applied_fills();
    }
    let sizes = |core: &CoreThread<RecordingClient<OrderSessions>>| -> [f64; 3] {
        std::array::from_fn(|i| core.hot.mount_attribution[i].size)
    };
    assert_eq!(sizes(&core), HELD, "A, B and C hold their parts");
    let liquidated = vike_model::events::PositionLiquidated {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        position_side: vike_model::events::PositionSide::Both,
        qty: 0.0,
        liquidation_price: 90.0,
        fee: COMMISSION,
        timestamp: 1,
        trade_id: Some("liq-1".into()),
        route_key: None,
        fee_currency: None,
    };
    core.dispatch(Ingest::Event(Event::PositionLiquidated(liquidated)));
    assert_eq!(sizes(&core), [0.0; 3], "every holder is flat");
    let account = core.hot.engine.account.commissions_paid;
    assert_eq!(account.to_bits(), COMMISSION.to_bits(), "the account booked {account}");
    let paid: [f64; 3] = std::array::from_fn(|i| core.hot.mount_attribution[i].commissions_paid);
    for (part, held) in paid.iter().zip(HELD).take(2) {
        assert_eq!(
            part.to_bits(),
            (COMMISSION * held / 1.5).to_bits(),
            "a holder before the last takes commission * qty / whole: {paid:?}"
        );
    }
    let together = (paid[0] + paid[1]) + paid[2];
    assert_eq!(
        together.to_bits(),
        account.to_bits(),
        "the shares booked {paid:?}, {together} together, the account {account}"
    );
}

/// A flat bar at `px`, the base of the crash bar above.
fn close_bar_ohlc(px: f64) -> Bar {
    Bar { timestamp: 1, open: px, high: px, low: px, close: px, volume: 1.0, symbol: None }
}

/// **A DENIED COMBO REACHES THE MOUNT THAT BUILT IT.** `lower_submit`'s RiskGate refusal returns the
/// order client id it minted so the choke point attributes it; `lower_combo`'s returned nothing, so the
/// `OrderDenied` found its owner only through the first-mount fallback.
///
/// On deribit, the one venue whose caps row takes a combo. Both mounts sit on the combo's first leg,
/// so the fallback would pick A; the combo is built by B.
#[test]
fn a_denied_combo_reaches_the_mount_that_built_it() {
    const LEG: &str = "BTC-27MAR26-100000-C";
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let on_deribit = |label, id: &str| Mount {
        venue: vike_model::Venue::Deribit,
        symbol: LEG.into(),
        ..listener_mount(label, "1m", id, false, &heard)
    };
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(on_deribit("A", "maker-a")),
        extra_mounts: vec![on_deribit("B", "maker-b")],
        ..CoreConfig::default()
    };
    let mut core = core_of(
        engine_on(Venue::Deribit, LEG, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    );
    core.hot.engine.collect_applied_fills = true;
    core.hot.engine.trading_state = vike_model::TradingState::Halted; // the gate's kill switch denies it
    let spec = vike_model::OrderCombo {
        venue: vike_model::Venue::Deribit,
        side: 1,
        qty: 1.0,
        legs: vec![
            vike_model::OrderComboLeg { symbol: LEG.into(), ratio: 1, limit: None },
            vike_model::OrderComboLeg {
                symbol: "BTC-27MAR26-120000-C".into(),
                ratio: -1,
                limit: None,
            },
        ],
        net_limit: Some(-0.0125),
        time_in_force: vike_model::TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };

    // mount B's combo, lowered through the one choke point a strategy's intents take, under B's id 1 (an order is
    // heard by its strategy only under an id: decision 0313)
    let order_client_ids = combo_of_b(&mut core, spec);
    assert_eq!(order_client_ids.len(), 1, "the refusal names the order it refused");
    assert_eq!(core.mount_of_name(&order_client_ids[0]), Some(1), "...and it is attributed to B");
    core.dispatch_applied_fills();

    assert_eq!(heard_of(&heard, "order_event"), vec!["B"], "only the builder hears the denial");
}

/// Lower `spec` as mount B's (slot 1) through the strategy choke point, filed under B's id 1.
fn combo_of_b<C: ExecutionClient>(
    core: &mut CoreThread<C>,
    spec: vike_model::OrderCombo,
) -> Vec<OrderClientId> {
    let id = vike_model::OrderStrategyId::new(1).expect("an id is above zero");
    core.apply_strategy_intent_with_cancel_intent(
        OrderIntent::Combo(Box::new(spec)),
        5,
        1,
        vike_model::OrderCancelIntent::Unspecified,
        &[(id, "")],
    )
}

/// **A COMBO ON A VENUE WITH NO COMBO SUPPORT IS REJECTED TO ITS BUILDER.** `lower_combo` registers the
/// order and publishes `OrderSubmitted` + `OrderRejected`, so the rejection is an event for an order a
/// mount minted; the capability reject of `lower_submit` names its order client id and so must this. The registry's
/// copy of a combo has an empty symbol, so the old first-mount fallback never matched it either: pre-fix
/// NOBODY heard the rejection.
#[test]
fn an_unsupported_venue_combo_rejection_reaches_the_mount_that_built_it() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let mut core = listener_core(vec![
        listener_mount("A", "1m", "maker-a", false, &heard),
        listener_mount("B", "1m", "maker-b", false, &heard),
    ]);
    core.hot.engine.collect_applied_fills = true;
    let spec = vike_model::OrderCombo {
        venue: vike_model::Venue::Sim, // the sim venue's caps row takes no combo
        side: 1,
        qty: 1.0,
        legs: vec![
            vike_model::OrderComboLeg { symbol: "BTCUSDT".into(), ratio: 1, limit: None },
            vike_model::OrderComboLeg { symbol: "ETHUSDT".into(), ratio: -1, limit: None },
        ],
        net_limit: Some(1.0),
        time_in_force: vike_model::TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };

    let order_client_ids = combo_of_b(&mut core, spec);
    assert_eq!(order_client_ids.len(), 1, "the reject names the order it rejected");
    core.dispatch_applied_fills();

    assert_eq!(heard_of(&heard, "order_event"), vec!["B"], "only the builder hears the rejection");
}

// ---- an event NO mount minted reaches NO mount (decision 0116) --------------------------------

/// Records `broker.position("BTCUSDT")` on every closed bar, so a test can prove what a strategy's broker read
/// answers: its own share, never a move from outside it.
struct PositionReader {
    seen: Arc<TestMutex<Vec<f64>>>,
}

impl Strategy<LiveBroker<'_>> for PositionReader {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        let own = vike_model::OrderBroker::symbol(&*broker, "BTCUSDT").expect("the mount's own");
        self.seen.lock().unwrap().push(vike_model::OrderBroker::position(&*broker, own));
    }
}

/// **A FILL NO MOUNT MINTED REACHES NO MOUNT.** An operator ticket, a reconcile-synthesised `EXT-*`
/// fill, a settlement: the order client id is not any mount's, so no `on_fill` hears it and no ledger takes it
/// (it is the residual row's). The ACCOUNT moves, and a strategy's `broker.position` on its next hook still reads its
/// own share, which holds none of it (decision 0116 as amended 2026-12-28: a strategy sees only its own share).
///
/// Pre-fix the fill fell back to the FIRST mount on `(venue, symbol)`: mount A heard a fill its own
/// orders never caused (and, across accounts, a fill of another account's).
#[test]
fn an_unminted_fill_reaches_no_mount() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let seen = Arc::new(TestMutex::new(Vec::new()));
    let reader = Mount {
        strategy: Box::new(PositionReader { seen: Arc::clone(&seen) }).into(),
        ..listener_mount("B", "1m", "maker-b", false, &heard)
    };
    // the Listener is FIRST on the pair, so the old fallback would have picked it
    let mut core = listener_core(vec![listener_mount("A", "1m", "maker-a", false, &heard), reader]);
    core.hot.engine.collect_applied_fills = true;

    core.hot.bus.publish(
        Event::Fill(order_client_id_fill("manual-ticket", 1, 2.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();

    assert!(heard_of(&heard, "fill").is_empty(), "no mount hears a fill it did not cause");
    assert_eq!(
        core.hot.mount_attribution[0].size.to_bits(),
        0.0_f64.to_bits(),
        "attributed to NO ledger"
    );
    assert_eq!(core.hot.mount_attribution[1].size.to_bits(), 0.0_f64.to_bits());
    assert_eq!(
        core.hot
            .engine
            .position_size_of_key("BTCUSDT".into(), vike_model::events::PositionSide::Both),
        2.0,
        "the ACCOUNT still moved"
    );
    // by the order's id, where the line printed its key's `Debug`
    let (symbol, order) = ("BTCUSDT".into(), oid("manual-ticket"));
    let unrouted =
        NoteCoreOrderFlow::UnroutedFill { side: 1, qty: 2.0, symbol, price: 100.0, order };
    assert_eq!(
        said_notes(&core, &[unrouted.id().word()]),
        [unrouted.error_code()],
        "...and recent-events says so: {:?}",
        core.hot.recent
    );

    close_bar(&mut core, "BTCUSDT", "1m", 60_000);
    assert_eq!(*seen.lock().unwrap(), vec![0.0], "...and the strategy's share holds none of it");
}

/// **A mount's broker position is its own SHARE, not its account's** (the strategy-sees-own-share spec's §1, the
/// addendum's pin inverted). Two mounts on one account and one symbol; A's buy of 1 fills. B's next hook reads
/// `position(OWN)` 0.0, its own share (`mount_attribution[B]`), never A's fill in the account.
#[test]
fn a_mounts_broker_position_is_its_share_not_its_accounts() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let seen = Arc::new(TestMutex::new(Vec::new()));
    let reader = Mount {
        strategy: Box::new(PositionReader { seen: Arc::clone(&seen) }).into(),
        ..listener_mount("B", "1m", "maker-b", false, &heard)
    };
    let mut core = listener_core(vec![listener_mount("A", "1m", "maker-a", true, &heard), reader]);
    core.hot.engine.collect_applied_fills = true;
    close_bar(&mut core, "BTCUSDT", "1m", 60_000); // A quotes; B reads a flat account
    let order_client_id = order_client_id_of(&core, 0);

    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id.as_str(), 1, 1.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    assert_eq!(core.hot.mount_attribution[0].size, 1.0, "PREMISE: A's share holds its buy");
    close_bar(&mut core, "BTCUSDT", "1m", 120_000);

    assert_eq!(*seen.lock().unwrap(), vec![0.0, 0.0], "B's broker reads its own share");
    assert_eq!(core.hot.mount_attribution[1].size, 0.0, "which holds nothing");
}

/// **AN ORDER EVENT NO MOUNT MINTED REACHES NO MOUNT.** An operator order the RiskGate denies is
/// nobody's: pre-fix it reached the first mount on the pair as an `on_order_event` for an order that
/// mount never submitted (a `ControllerHarness` resubmits on exactly that event).
#[test]
fn an_unminted_order_event_reaches_no_mount() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let mut core = listener_core(vec![
        listener_mount("A", "1m", "maker-a", false, &heard),
        listener_mount("B", "1m", "maker-b", false, &heard),
    ]);
    core.hot.engine.collect_applied_fills = true;
    core.hot.engine.trading_state = vike_model::TradingState::Halted; // the gate denies every order

    let ticket = OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        timestamp: 1,
        ..Default::default()
    };
    core.apply_intent(OrderIntent::Submit(Box::new(ticket)), 1);
    assert_eq!(core.hot.engine.order_events.len(), 1, "precondition: the denial was captured");
    let order = core.name_of_key(core.hot.engine.order_events[0].order_client_id);
    core.dispatch_applied_fills();

    assert!(heard_of(&heard, "order_event").is_empty(), "no mount minted it, so none hears it");
    // its kind by its word and its order by its id, where the line printed both as their `Debug`
    let (venue, symbol) = (vike_model::Venue::Sim, "BTCUSDT".into());
    let unrouted = NoteCoreOrderFlow::UnroutedEvent { kind: "Denied", order, venue, symbol };
    assert_eq!(
        said_notes(&core, &[unrouted.id().word()]),
        [unrouted.error_code()],
        "recent-events says so: {:?}",
        core.hot.recent
    );
}

/// **A STRAGGLER AFTER UNMOUNT REACHES NO SIBLING.** Mount A rests an order and is unmounted; its
/// fill then arrives. `order_client_id_mount` still names A, whose slot is a tombstone, so `mount_for_order`
/// misses. Pre-fix the miss fell through to the first LIVE mount on the pair, B, which heard a fill
/// for an order that was never its own.
#[test]
fn an_unmounted_mounts_straggler_fill_reaches_no_sibling() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let mut core = listener_core(vec![
        listener_mount("A", "1m", "maker-a", true, &heard),
        listener_mount("B", "1m", "maker-b", false, &heard),
    ]);
    core.hot.engine.collect_applied_fills = true;
    close_bar(&mut core, "BTCUSDT", "1m", 60_000); // A rests a bid
    let order_client_id_a = order_client_id_of(&core, 0);
    core.unmount_strategy_runtime("maker-a", vike_model::UnmountPosition::Keep);
    assert!(core.hot.mounts[0].is_none(), "precondition: A is unmounted");

    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id_a.as_str(), 1, 1.0, 100.0)),
        &mut core.hot.engine,
    );
    // precondition: the fill really was applied and captured, so the silence below is a routing verdict
    assert_eq!(core.hot.engine.applied_fills.len(), 1, "the straggler fill was captured");
    core.dispatch_applied_fills();

    assert!(heard_of(&heard, "fill").is_empty(), "the straggler reaches no sibling mount");
    assert_eq!(
        core.hot
            .engine
            .position_size_of_key("BTCUSDT".into(), vike_model::events::PositionSide::Both),
        1.0,
        "...and the account took it"
    );
}

/// The recent-events note is for what used to reach a strategy: an ACCEPTED event (not terminal) for an
/// operator's order leaves the 64-line ring alone, however many mounts sit on the pair.
#[test]
fn an_unminted_accepted_event_leaves_no_note() {
    let heard: Heard = Arc::new(TestMutex::new(Vec::new()));
    let mut core = listener_core(vec![
        listener_mount("A", "1m", "maker-a", false, &heard),
        listener_mount("B", "1m", "maker-b", false, &heard),
    ]);
    core.hot.engine.collect_applied_fills = true;
    let ticket = OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        timestamp: 1,
        ..Default::default()
    };
    core.apply_intent(OrderIntent::Submit(Box::new(ticket)), 1);
    let order_client_id = core.hot.engine.client.submissions[0].order_client_id;
    core.hot.bus.publish(
        Event::OrderSubmitted(vike_model::events::OrderSubmitted { order_client_id, timestamp: 1 }),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id,
            venue_order_id: None,
            timestamp: 2,
        }),
        &mut core.hot.engine,
    );
    assert!(!core.hot.engine.order_events.is_empty(), "precondition: the acceptance was captured");
    core.dispatch_applied_fills();

    assert!(heard_of(&heard, "order_event").is_empty(), "no mount minted it, so none hears it");
    let unrouted =
        [NoteCoreOrderFlowId::UnroutedEvent.word(), NoteCoreOrderFlowId::UnroutedFill.word()];
    assert!(
        said_notes(&core, &unrouted).is_empty(),
        "a non-terminal event is silent: {:?}",
        core.hot.recent
    );
}

/// Places, on its first feed status, one order of each kind a mount mints an id for: a limit through the seam, a
/// bracket, an OCO list and a core-held protective stop (minted at its fire).
struct Placer;

impl Strategy<LiveBroker<'_>> for Placer {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        let limit = vike_model::OrderPlacement::Limit { price: 99.0 };
        vike_model::OrderBroker::place(broker, SymbolId::OWN, "bid", 1, 1.0, limit, false);
        broker.submit_bracket(1, 1.0, Some(98.0), 90.0, 110.0);
        let leg = |order_type, price, trigger_price| vike_model::OrderListLeg {
            side: -1,
            qty: 1.0,
            order_type,
            price,
            trigger_price,
            trail: None,
            reduce_only: false,
            time_in_force: vike_model::TimeInForce::Gtc,
            parent: None,
            contingency: None,
            linked: Vec::new(),
            order_client_id: None,
        };
        broker.submit_oco(
            leg(vike_model::OrderType::Limit, Some(120.0), None),
            leg(vike_model::OrderType::Stop, None, Some(80.0)),
        );
        broker.submit_stop(-1, 1.0, 90.0);
    }
}

/// **C.1a's property: the strategy code names the mount the live map names, for every order.** Two coded mounts
/// on one pair place a limit, a bracket, an OCO list and a protective stop each, and the stops fire. Every
/// report of an order the live map (`order_client_id_mount`) holds names THAT mount, read from the id's code and
/// no table; a late fill on a cancel-then-new replacement (`R1`, the stem kept) names its predecessor's mount,
/// though nothing ever placed or mapped it.
#[test]
fn the_code_and_the_live_map_name_the_same_mount_for_every_order() {
    let dir = crate::scratch::Scratch::reserved("mount-attribution-property");
    let placer = |code: &str, controller: &str| Mount {
        order_client_id_code: vike_model::orders::client_id::OrderClientIdStrategyCode::parse(code),
        controller_id: Some(controller.into()),
        ..crate::testkit::mount_of(vike_model::Venue::Sim, "BTCUSDT", "1m", Box::new(Placer))
    };
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        order_client_id_session: Some(("W00000000abcd".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(crate::runtime::JournalConfig::at(dir.to_path_buf())),
        strategy: Some(placer("0001", "maker-a")),
        extra_mounts: vec![placer("0002", "maker-b")],
        ..CoreConfig::default()
    });
    core.drive_strategy_feed_status(
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        FeedStatus::Disconnected,
    );
    let crash = Bar { low: 89.0, close: 89.0, ..close_bar_ohlc(100.0) };
    core.fire_conditionals_bar("sim", "BTCUSDT", &crash);
    let mapped: Vec<(String, usize)> = core
        .mounted_names()
        .into_iter()
        .filter_map(|id| core.mount_of_name(&oid(&id)).map(|slot| (id, slot)))
        .collect();
    for slot in [0, 1] {
        let (first, _) = mapped.iter().find(|(_, s)| *s == slot).expect("each mount placed");
        let replacement = vike_order_sessions::test_support::key(first)
            .next_generation(9)
            .map(vike_order_sessions::test_support::name)
            .expect("v2");
        core.dispatch(Ingest::Event(Event::Fill(order_client_id_fill(
            replacement.as_str(),
            1,
            1.0,
            99.0,
        ))));
    }
    crate::testkit::waiting_out_stalls(|| core.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");
    let reports: Vec<vike_model::orders::ExecutionReport> =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table())
            .expect("readable")
            .into_iter()
            .filter_map(|r| match r {
                vike_journal::JournalRecord::ExecutionReport { report, .. } => Some(report),
                _ => None,
            })
            .collect();

    for (id, slot) in &mapped {
        for r in reports.iter().filter(|r| {
            vike_order_sessions::test_support::name(r.order_client_id).as_str() == id.as_str()
        }) {
            assert_eq!(
                r.mount_id.map(|m| m.name()),
                Some(core.hot.mount_ids.slot_name(*slot)),
                "{id}: {r:?}"
            );
        }
    }
    let reported: std::collections::BTreeSet<String> = reports
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id).to_string())
        .collect();
    assert!(reported.len() >= 8, "both mounts' orders and stops are reported: {reported:?}");
    let unmapped: Vec<&String> =
        reported.iter().filter(|id| !mapped.iter().any(|(m, _)| m == *id)).collect();
    assert_eq!(
        unmapped.len(),
        2,
        "every reported order but the two replacements is mapped: {unmapped:?}"
    );
    for slot in [0, 1] {
        let (first, _) = mapped.iter().find(|(_, s)| *s == slot).expect("each mount placed");
        let replacement = vike_order_sessions::test_support::key(first)
            .next_generation(9)
            .map(vike_order_sessions::test_support::name)
            .expect("v2");
        let late = reports
            .iter()
            .find(|r| {
                r.order_client_id == vike_order_sessions::test_support::key(replacement.as_str())
            })
            .expect("reported");
        assert_eq!(
            late.mount_id.map(|m| m.name()),
            Some(core.hot.mount_ids.slot_name(slot)),
            "{replacement}"
        );
        assert_eq!(late.ownership, vike_model::orders::ExecutionOwnership::Ours);
    }
}
