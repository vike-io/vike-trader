//! The budget's leverage arm: a pre-trade refusal at the drain, never a latch, and the ceiling a strategy reads.

use super::*;

/// Places every `(side, qty)` queued in `orders` at market on a quote tick, each labelled on its own (the label is
/// words: its refusal is heard under the id its place returned, decision 0313), and keeps the denial of every order the
/// core refused it.
struct QueuedOrders {
    orders: std::sync::Arc<std::sync::Mutex<Vec<(i32, f64)>>>,
    denied: std::sync::Arc<std::sync::Mutex<Vec<vike_model::RefusalOrderDenial>>>,
    placed: usize,
}
impl Strategy<LiveBroker<'_>> for QueuedOrders {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        for (side, qty) in self.orders.lock().unwrap().drain(..) {
            self.placed += 1;
            broker.place(
                SymbolId::OWN,
                &format!("q{}", self.placed),
                side,
                qty,
                OrderPlacement::Market,
                false,
            );
        }
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        // the strategy hears the denial and its error, never words (SPEC_NO_TEXT §2)
        if let vike_model::OrderEventKind::Denied { denial, .. } = &event.kind {
            self.denied.lock().unwrap().push(*denial);
        }
    }
}

/// BUDGET (max_leverage arm): a PRE-trade refusal at the drain, never a latch. An OPENING order that
/// takes the mount's gross notional past `max_leverage` times its engine's sizing equity is refused
/// by name and heard by its strategy, one landing exactly at the cap passes, a covered reduce passes,
/// and the arm alone arms no sweep and latches nothing.
#[test]
fn mount_leverage_cap_refuses_an_opening_order_past_it_and_never_latches() {
    let orders = std::sync::Arc::new(std::sync::Mutex::new(vec![(1, 199.0)]));
    let denied = std::sync::Arc::default();
    let strategy = QueuedOrders {
        orders: std::sync::Arc::clone(&orders),
        denied: std::sync::Arc::clone(&denied),
        placed: 0,
    };
    let budget = MountBudget {
        max_loss: None,
        max_notional: None,
        loss_action: vike_model::MountLossAction::CancelOnly,
        max_leverage: Some(2.0),
    };
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(Mount { strategy: Box::new(strategy).into(), ..budget_mount("BTCUSDT") }),
        mount_budgets: one_budget("BTCUSDT", budget),
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;
    assert!(core.rare & RARE_MOUNT_BUDGET == 0, "the leverage arm alone arms no sweep");
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        100.0,
        0,
    );

    // The first buy of 199 fills whole at 100: the mount holds 19,900 against a sizing equity of 10,000, and nothing of
    // it rests (a resting order counts against the cap: decision 0249's amendment of 2026-12-19).
    core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id = order_client_id_of(&core, 0);
    let occ = core.hot.engine.client.submissions.last().expect("the buy went out").order_client_id;
    let fill = order_client_id_fill(order_client_id.as_str(), "BTCUSDT", 1, 199.0, 100.0);
    let events = [
        Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: occ,
            timestamp: 0,
        }),
        Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: occ,
            venue_order_id: Some("v-1".into()),
            timestamp: 0,
        }),
        Event::Fill(fill.clone()),
        Event::OrderFilled(vike_model::events::OrderFilled {
            order_client_id: occ,
            fill,
            timestamp: 0,
        }),
    ];
    for event in events {
        core.dispatch(Ingest::Event(event));
    }
    core.dispatch_applied_fills();
    assert_eq!(core.hot.mount_attribution[0].size, 199.0, "PREMISE: the mount holds the fill");

    // A buy of 1 lands exactly at 2 x 10,000, a buy of 2 goes past it, a sell of 5 is a covered reduce.
    orders.lock().unwrap().extend([(1, 1.0), (1, 2.0), (-1, 5.0)]);
    core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 1, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    core.dispatch_applied_fills();
    let sent: Vec<(i32, f64)> =
        core.hot.engine.client.submissions.iter().map(|r| (r.side, r.qty)).collect();
    assert_eq!(
        sent,
        vec![(1, 199.0), (1, 1.0), (-1, 5.0)],
        "only the buy past the cap stayed home"
    );
    let held: Vec<vike_model::RefusalOrderDenial> = denied.lock().unwrap().clone();
    assert_eq!(held.len(), 1, "the refused buy is heard by its strategy: {held:?}");
    assert_eq!(held[0], vike_model::RefusalOrderDenial::OverMountLeverage, "{held:?}");

    core.sweep_mount_budgets(2);
    assert!(!core.hot.mount_latched[0], "the leverage arm never latches");
}

/// Records every leverage ceiling its strategy reads (`OrderBroker::leverage_ceiling`), by lane, and places one
/// market order on its first quote tick.
struct ReadsCeiling(
    std::sync::Arc<std::sync::Mutex<Vec<(&'static str, vike_model::LeverageCeiling)>>>,
);
impl Strategy<LiveBroker<'_>> for ReadsCeiling {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        let mut seen = self.0.lock().unwrap();
        if seen.is_empty() {
            broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
        }
        seen.push(("tick", broker.leverage_ceiling()));
    }
    fn on_fill(&mut self, broker: &mut LiveBroker, _fill: &vike_model::Fill) {
        self.0.lock().unwrap().push(("fill", broker.leverage_ceiling()));
    }
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        self.0.lock().unwrap().push(("bar", broker.leverage_ceiling()));
    }
}

/// READ ONLY, on every lane: a mount's strategy reads its own cap as the drain's judge holds it
/// (`MountBudget::max_leverage`) and the leverage its engine margins at (one over the gate's engine-wide initial
/// margin rate), on the tick lane (a lent spare), a fill's delivery and a BAR STEP (the slot's own broker, whose
/// account half is read off the step's engine) alike; a cap the judge reads as off is none.
#[test]
fn a_mounts_strategy_reads_its_leverage_ceiling_on_every_lane() {
    for (max_leverage, mount) in [(Some(3.0), Some(3.0)), (Some(0.5), None), (None, None)] {
        let seen = std::sync::Arc::default();
        let budget = MountBudget {
            max_loss: None,
            max_notional: None,
            loss_action: vike_model::MountLossAction::CancelOnly,
            max_leverage,
        };
        let strategy = Box::new(ReadsCeiling(std::sync::Arc::clone(&seen)));
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(Mount { strategy: strategy.into(), ..budget_mount("BTCUSDT") }),
            mount_budgets: one_budget("BTCUSDT", budget),
            ..CoreConfig::default()
        };
        let mut core = core_with(config);
        core.hot.engine.collect_applied_fills = true;
        core.hot.engine.gate.limits.initial_margin_requirement = Some(0.25);
        core.hot.engine.price_board.set_mark(
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
            100.0,
            0,
        );

        core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 0, |s, ctx| {
            s.on_tick_quote(ctx, &quote_tick())
        });
        let order_client_id = order_client_id_of(&core, 0);
        core.hot.bus.publish(
            Event::Fill(order_client_id_fill(order_client_id.as_str(), "BTCUSDT", 1, 1.0, 100.0)),
            &mut core.hot.engine,
        );
        core.dispatch_applied_fills();
        core.dispatch(Ingest::BarClose(BarUpdate {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: vike_marketdata::test_support::bar_interval("1m"),
            bar: flat_bar_unit_volume(60_000, 100.0),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        }));

        let want = vike_model::LeverageCeiling { mount, account: Some(4.0) };
        let lanes: Vec<_> = seen.lock().unwrap().clone();
        assert_eq!(lanes, vec![("tick", want), ("fill", want), ("bar", want)], "{max_leverage:?}");
    }
}
