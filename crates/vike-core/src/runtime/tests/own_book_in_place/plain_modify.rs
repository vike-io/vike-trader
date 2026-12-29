//! **A history core's plain modify** (`CoreThread::modify_by_number`'s first try, `vike_execution::Engine::
//! modify_order_numbered_plain`) against the modify it skips: [`Restate`] holds a long and restates its one exit leg on every bar it holds it (a limit over the close,
//! then a stop under it; a size-only and a price-only modify, two modifies in one hook, a modify of the order that
//! ended before and after the live one's), on a history core whose modifies are made in place, and on the twin that
//! sends each through the book and folds its `OrderModified` back, by the general drain (`CoreCold::answers_by_queue`
//! with `CoreCold::drain_general`). Every hook, every number the strategy heard and the engine's state are the same: on
//! a gate that arms nothing, on one that arms the grid alone (a tick and a lot), and on an armed one, where no modify is
//! made in place.

use super::*;

/// The strategy: a long of 1, then its exit leg restated on every bar it is held (the module doc), every fill and
/// order event it hears noted with every number it read.
struct Restate {
    heard: Arc<Mutex<Vec<String>>>,
    held: f64,
    entering: bool,
    exit: Option<OrderStrategyId>,
    /// The exit leg that filled last: modified once more on each held bar, so its refusal is heard.
    ended: Option<OrderStrategyId>,
    cycle: usize,
    bars: usize,
}

impl Restate {
    fn note(&self, line: String) {
        self.heard.lock().unwrap().push(line);
    }
}

impl Strategy<LiveBroker<'_>> for Restate {
    /// A tactics file's (`vike_tactics::RuleRun`'s `hears`): no tick and no order update, so no mount hears a modify's.
    fn hears(&self) -> vike_model::StrategyHears {
        use vike_model::StrategyHears as H;
        H::ALL.without(
            H::TICKS.with(H::MARKS).with(H::REFERENCE_QUOTES).with(H::FLOW).with(H::ORDER_UPDATES),
        )
    }

    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        self.bars += 1;
        if self.held == 0.0 {
            if !self.entering {
                broker.place(SymbolId::OWN, "entry", 1, 1.0, OrderPlacement::Market, false);
                self.entering = true;
            }
            return;
        }
        // off any tick, so a gate's grid moves each
        let close = bar.close;
        let (placement, price, trigger) = if self.cycle.is_multiple_of(2) {
            let price = close * 1.013 + 0.123;
            (OrderPlacement::Limit { price }, Some(price), None)
        } else {
            let trigger = close * 0.987 - 0.123;
            (OrderPlacement::Stop { trigger }, None, Some(trigger))
        };
        let Some(id) = self.exit else {
            self.exit = Some(broker.place(SymbolId::OWN, "exit", -1, 1.0, placement, true));
            return;
        };
        match self.bars % 5 {
            0 => broker.modify(id, Some(1.0), None, None),
            1 => broker.modify(id, None, price, trigger),
            2 => {
                broker.modify(id, Some(1.0), price.map(|p| p + 1.0), trigger.map(|t| t - 1.0));
                broker.modify(id, Some(1.0), price, trigger);
            }
            3 => {
                if let Some(ended) = self.ended {
                    broker.modify(ended, Some(1.0), price, trigger);
                }
                broker.modify(id, Some(1.0), price, trigger);
            }
            _ => {
                broker.modify(id, Some(1.0), price, trigger);
                if let Some(ended) = self.ended {
                    broker.modify(ended, None, price, trigger);
                }
            }
        }
    }

    fn on_fill(&mut self, broker: &mut LiveBroker, fill: &Fill) {
        self.held += f64::from(fill.side) * fill.size;
        if fill.side > 0 {
            self.entering = false;
        } else if self.held == 0.0 {
            self.ended = self.exit.take();
            self.cycle += 1;
        }
        self.note(format!(
            "fill {} {:#x} {:#x} {} {:?} position {:#x} equity {:#x}",
            fill.side,
            fill.size.to_bits(),
            fill.price.to_bits(),
            fill.timestamp,
            fill.order_strategy_id,
            broker.position_now().0.to_bits(),
            broker.equity.to_bits()
        ));
    }

    fn on_order_event(&mut self, broker: &mut LiveBroker, event: &OrderEvent) {
        let equity = broker.equity.to_bits();
        self.note(format!(
            "event {:?} {:?} equity {equity:#x}",
            event.order_strategy_id, event.kind
        ));
    }
}

/// The modifies this thread's engines made in place so far (`vike_execution`'s
/// `modifies_in_place_on_this_thread`).
#[cfg(debug_assertions)]
fn modifies_in_place_now() -> u64 {
    vike_execution::execution_engine::modifies_in_place_on_this_thread()
}

/// A release build counts none.
#[cfg(not(debug_assertions))]
fn modifies_in_place_now() -> u64 {
    0
}

/// [`Restate`]'s run over 120 bars on a history core's shape whose gate holds `limits`: its modifies made in place
/// (`plain`), or each sent through the book by the general drain. What the strategy heard, the engine's state hash and
/// the modifies made in place.
fn restated(
    limits: &RiskLimits,
    plain: bool,
    order_client_id_session: &str,
) -> (Vec<String>, u64, u64) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let strategy = Box::new(Restate {
        heard: Arc::clone(&heard),
        held: 0.0,
        entering: false,
        exit: None,
        ended: None,
        cycle: 0,
        bars: 0,
    });
    let (mut core, now) =
        session_core(strategy, (true, true, true), !plain, false, order_client_id_session);
    core.cold.drain_general = !plain;
    *core.hot.engine.gate.limits = limits.clone();
    let before = modifies_in_place_now();
    for k in 0..120 {
        now.store(START + (k + 1) * HOUR, Ordering::Relaxed);
        core.dispatch(Ingest::BarClose(BarUpdate {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            interval: vike_marketdata::test_support::bar_interval("1h"),
            bar: bar(k),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        }));
        core.dispatch_applied_fills();
    }
    let made = modifies_in_place_now() - before;
    let hash = vike_order_sessions::test_support::in_table(|| {
        vike_execution::engine_snapshot::state_hash(&[core.hot.engine.snapshot_state()])
    });
    let heard = heard.lock().unwrap().clone();
    (heard, hash, made)
}

/// **A plain modify leaves what the modify it skips leaves** (the module doc): every hook and number and the engine's
/// state, on each gate; a modify is made in place on the two gates that arm the grid alone and on none other.
#[test]
fn a_plain_modify_leaves_what_the_modify_it_skips_leaves() {
    let (fresh, _) = vike_model::orders::client_id::OrderClientIdGenerator::new_v2(None).state();
    let gridded = RiskLimits { tick_size: Some(0.5), lot_size: Some(0.1), ..RiskLimits::new() };
    let armed = RiskLimits { min_qty: Some(0.01), ..gridded.clone() };
    for (limits, in_place) in [(RiskLimits::new(), true), (gridded, true), (armed, false)] {
        let (plain, plain_hash, made) = restated(&limits, true, &fresh);
        let (sent, sent_hash, twin_made) = restated(&limits, false, &fresh);
        let fills = plain.iter().filter(|l| l.starts_with("fill -1")).count();
        assert!(fills >= 4, "the exit filled, a limit and a stop each: {plain:#?}");
        assert!(plain.iter().any(|l| l.contains("ModifyDenied")), "the ended order's: {plain:#?}");
        assert_eq!(plain, sent, "every hook and every number the strategy heard, on {limits:?}");
        assert_eq!(plain_hash, sent_hash, "the engine's state, on {limits:?}");
        assert_eq!(twin_made, 0, "the twin sends every modify");
        if cfg!(debug_assertions) {
            assert_eq!(made > 0, in_place, "modifies made in place on {limits:?}: {made}");
        }
    }
}
