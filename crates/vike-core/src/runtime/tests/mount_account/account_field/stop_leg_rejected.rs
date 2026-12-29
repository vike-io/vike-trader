//! A stop leg the venue rejects at release is said loudly, and a naked bracket position raises `POSITION WITHOUT STOP`.

use super::*;
use crate::runtime::test_support::{dead_exit_notes, said_notes};
use vike_order_sessions::OrderSessions;

// ---------------------------------------------------------------------------------------------
// **A STOP LEG THE VENUE REJECTS AT RELEASE** — the venue risk is Binance's perp STOP leg (unverified);
// whatever the cause, the core's side must be fail-safe and LOUD. The exits are held until the entry
// fills, so a stop the venue refuses is found out only then, with the position already open.
// ---------------------------------------------------------------------------------------------

/// A venue that REJECTS every stop order it is sent and accepts the rest, the way an adapter does: the
/// `[OrderSubmitted, OrderRejected | OrderAccepted]` pair comes back through `poll_events` right after the
/// submit (a cancel is answered with `OrderCanceled`). `rest_stops` makes it TAKE stops, and
/// `reject_exit_limits` makes it refuse a reduce-only limit (a bracket's take-profit) instead.
#[derive(Default)]
struct StopRejectingClient {
    submissions: Vec<vike_model::OrderRequest>,
    cancels: Vec<OrderClientId>,
    pending: std::collections::VecDeque<vike_model::events::Event>,
    rest_stops: bool,
    /// Reject the reduce-only LIMIT (a bracket's take-profit) instead of the stop.
    reject_exit_limits: bool,
}

impl ExecutionClient for StopRejectingClient {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        use vike_model::events::{Event, OrderAccepted, OrderRejected, OrderSubmitted};
        let order_client_id = request.order_client_id;
        self.submissions.push(request.clone());
        self.pending
            .push_back(Event::OrderSubmitted(OrderSubmitted { order_client_id, timestamp: 0 }));
        // `reject_exit_limits` refuses the reduce-only limit INSTEAD of the stop: that mode takes stops.
        let refused = match request.order_type {
            vike_model::OrderType::Stop => !self.rest_stops && !self.reject_exit_limits,
            vike_model::OrderType::Limit => self.reject_exit_limits && request.reduce_only,
            _ => false,
        };
        self.pending.push_back(if refused {
            Event::OrderRejected(OrderRejected {
                cause: None,
                order_client_id,
                timestamp: 0,
                error: vike_model::RefusalOrder::VenueRefused
                    .checked_error()
                    .map(vike_errors::NestedError::new),
            })
        } else {
            Event::OrderAccepted(OrderAccepted {
                venue_order_id: Some(
                    format!("v-{}", vike_order_sessions::test_support::name(order_client_id))
                        .into(),
                ),
                order_client_id,
                timestamp: 0,
            })
        });
        Ok(())
    }
    fn cancel(
        &mut self,
        key: vike_model::orders::client_id::OrderIdKey,
        sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        use vike_model::events::{CancelCause, Event, OrderCanceled};
        self.cancels.push(sessions.render(key));
        self.pending.push_back(Event::OrderCanceled(OrderCanceled {
            order_client_id: key,
            timestamp: 0,
            error: None,
            cause: CancelCause::User,
            filled_qty: None,
        }));
        Ok(())
    }
    fn poll_events(&mut self) -> Option<vike_model::events::Event> {
        self.pending.pop_front()
    }
}

/// The two-account venue of [`ticket_core`] over [`StopRejectingClient`]s.
fn stop_rejecting_core(config: CoreConfig) -> CoreThread<StopRejectingClient> {
    rejecting_core(config, false)
}

/// [`stop_rejecting_core`], or (`reject_exit_limits`) the venue that rejects the take-profit and takes the stop.
fn rejecting_core(config: CoreConfig, reject_exit_limits: bool) -> CoreThread<StopRejectingClient> {
    let engine = |route_key: &str, seed: f64| {
        let mut e = Engine::new(
            Account::new(seed, CANON, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::new()),
            StopRejectingClient { reject_exit_limits, ..StopRejectingClient::default() },
            CANON,
            SYMBOL,
        );
        e.share_sessions(vike_order_sessions::test_support::table());
        e.route_key = vike_execution::testing::account_key(route_key);
        e.collect_applied_fills = true;
        e
    };
    core_of(engine(CANON.word(), 1_000.0), vec![(2_000.0, engine("binance#ALT", 2_000.0))], config)
}

/// The order-client-ids engine `index`'s [`StopRejectingClient`] was handed.
fn sent_to_stop_rejecting(
    core: &CoreThread<StopRejectingClient>,
    index: usize,
) -> Vec<OrderClientId> {
    core.engine(index)
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id))
        .collect()
}

/// Place a bracket naming `ALT` on `core`, fill its entry, and return the `(entry, stop-loss, take-profit)` order client
/// ids.
/// The double has accepted the entry by then (its `poll_events` pair is drained by the submit's pump), so
/// only the fill is fed.
fn fill_the_alt_entry(
    core: &mut CoreThread<StopRejectingClient>,
) -> (OrderClientId, OrderClientId, OrderClientId) {
    use vike_model::events::{Event, FillEvent, OrderFilled, PositionSide, TradeId};
    let before = core.engine(1).client.submissions.len();
    let order_client_ids =
        core.apply_intent(OrderIntent::Bracket(Box::new(bracket_for(Some(alt())))), 1);
    assert_eq!(order_client_ids.len(), 3, "{order_client_ids:?}");
    assert_eq!(
        core.engine(1).client.submissions.len(),
        before + 1,
        "only the entry is live pre-fill"
    );
    let entry = order_client_ids[0].clone();
    let fill = FillEvent {
        trade_id: TradeId::prefixed("t-", &entry),
        order_client_id: vike_order_sessions::test_support::key(entry.as_str()),
        venue: CANON,
        symbol: SYMBOL.into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 0,
        mark_price: Some(100.0),
        position_side: PositionSide::Both,
    };
    core.dispatch(Ingest::Event(Event::Fill(fill.clone())));
    core.dispatch(Ingest::Event(Event::OrderFilled(OrderFilled {
        order_client_id: vike_order_sessions::test_support::key(entry.as_str()),
        fill,
        timestamp: 0,
    })));
    (entry, order_client_ids[1].clone(), order_client_ids[2].clone())
}

/// ⚠ **A stop-loss the venue REJECTS when it is released is surfaced, and the take-profit is KEPT by default.**
/// The trace: the entry's fill releases both exits (`drive_contingency_on_fill` → `submit_resolved`); the venue
/// answers the stop with `OrderRejected`; that terminal is a dead PROTECTIVE exit
/// (`drive_contingency_on_terminal`): its own book entry is cleaned, a `warn!` and a recent-events note say
/// "protective exit … died unfilled … surviving OCO sibling KEPT" (the rejection itself is folded into the
/// registry, not printed on the ring). The position keeps the take-profit (a naked position is the worse default, see
/// `CoreConfig::oco_cancel_sibling_on_dead_exit`) and the operator is told its downside is unprotected. Nothing
/// is cancelled, flattened or retried on its own.
#[test]
fn a_stop_leg_the_venue_rejects_at_release_is_said_loudly_and_the_take_profit_is_kept() {
    let mut core = stop_rejecting_core(CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() });
    let (entry, stop_loss, take_profit) = fill_the_alt_entry(&mut core);

    let sent = sent_to_stop_rejecting(&core, 1);
    assert!(
        sent.contains(&stop_loss) && sent.contains(&take_profit),
        "both exits were released to ALT: {sent:?}"
    );
    assert_eq!(core.engine(0).client.submissions.len(), 0, "and nothing to the default account");
    assert!(
        core.engine(1)
            .registry
            .get(&vike_order_sessions::test_support::key(stop_loss.as_str()))
            .is_some_and(|o| o.status.is_terminal()),
        "the stop leg is REJECTED, a terminal state in the registry (not a vanished order)"
    );
    // The dead protective leg is SAID, and it does not claim a protection the position does not have: the survivor
    // is a TAKE-PROFIT.
    let dead_exit = dead_exit_notes();
    let siblings = vike_errors::List::texts([&take_profit]);
    let (exit, parent) = (stop_loss.clone(), entry);
    let kept = NoteCoreContingency::DeadExitKeptNotStop { exit, parent, siblings };
    assert_eq!(
        said_notes(&core, &dead_exit),
        [kept.error_code()],
        "the line names the take-profit as no protection: {:?}",
        core.hot.recent
    );
    assert!(
        said_notes(&core, &[NoteCoreContingencyId::DeadExitStopKept.word()]).is_empty(),
        "the keep-protection line is for a surviving STOP only: {:?}",
        core.hot.recent
    );
    assert!(!core.book_named(&stop_loss), "the dead exit's own book entry is cleaned");
    assert!(core.book_named(&take_profit), "the surviving take-profit stays in the book");
    assert!(core.engine(1).client.cancels.is_empty(), "the take-profit is NOT auto-cancelled");
    assert!(
        core.engine(1)
            .registry
            .get(&vike_order_sessions::test_support::key(take_profit.as_str()))
            .is_some_and(|o| !o.status.is_terminal()),
        "and it is still working at the venue"
    );
}

/// The mirror: the venue rejects the TAKE-PROFIT and takes the stop, so the survivor IS protection and the line keeps
/// saying the position keeps its remaining one (a stop that is the only exit left is exactly that).
#[test]
fn a_take_profit_the_venue_rejects_leaves_the_stop_and_the_line_says_it_is_kept() {
    let mut core = rejecting_core(CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() }, true);
    let (entry, stop_loss, take_profit) = fill_the_alt_entry(&mut core);

    assert!(
        core.engine(1)
            .registry
            .get(&vike_order_sessions::test_support::key(take_profit.as_str()))
            .is_some_and(|o| o.status.is_terminal()),
        "the take-profit is the rejected leg"
    );
    let kept = NoteCoreContingency::DeadExitStopKept { exit: take_profit.clone(), parent: entry };
    let dead_exit = dead_exit_notes();
    assert_eq!(said_notes(&core, &dead_exit), [kept.error_code()], "{:?}", core.hot.recent);
    let no_stop = [
        NoteCoreContingencyId::DeadExitKeptNotStop.word(),
        NoteCoreContingencyId::DeadExitNoSibling.word(),
    ];
    assert!(
        said_notes(&core, &no_stop).is_empty(),
        "a surviving stop is protection: {:?}",
        core.hot.recent
    );
    assert!(core.book_named(&stop_loss), "the stop stays in the book");
}

/// …and with the opt-in knob ON the surviving take-profit is CANCELLED and the note says so (the fully-flat
/// book choice): the position is then unprotected on both sides, which the line states.
#[test]
fn a_stop_leg_the_venue_rejects_cancels_the_take_profit_when_the_knob_is_on_and_says_so() {
    let mut core = stop_rejecting_core(CoreConfig {
        seed_cash: 1_000.0,
        oco_cancel_sibling_on_dead_exit: true,
        ..CoreConfig::default()
    });
    let (entry, stop_loss, take_profit) = fill_the_alt_entry(&mut core);

    assert_eq!(
        core.engine(1).client.cancels,
        vec![take_profit.clone()],
        "the take-profit is cancelled at ALT"
    );
    let (sibling, exit) = (take_profit.clone(), stop_loss.clone());
    let canceled = [
        NoteCoreContingency::DeadExitSiblingCanceled { sibling, exit: exit.clone() }.error_code(),
        NoteCoreContingency::DeadExitSiblingsCanceled { exit, parent: entry }.error_code(),
    ];
    let dead_exit = dead_exit_notes();
    assert_eq!(said_notes(&core, &dead_exit), canceled, "{:?}", core.hot.recent);
    assert!(!core.book_named(&stop_loss) && !core.book_named(&take_profit));
}

/// The `POSITION WITHOUT STOP` notes the ring carries (`NoteCoreRecon`'s `StopCover*`), oldest first.
fn naked_notes(core: &CoreThread<StopRejectingClient>) -> Vec<vike_errors::ErrorCode> {
    let cover: Vec<&str> = crate::runtime::NoteCoreReconId::ALL
        .iter()
        .map(|id| id.word())
        .filter(|word| word.starts_with("core.recon.stop_cover."))
        .collect();
    crate::runtime::test_support::said_notes(core, &cover)
}

/// The first `POSITION WITHOUT STOP` note of a bracket's dead stop, if the ring carries one.
fn naked_note(core: &CoreThread<StopRejectingClient>) -> Option<vike_errors::ErrorCode> {
    naked_notes(core).into_iter().next()
}

/// ⚠ **A bracket whose STOP dies after its entry filled says `POSITION WITHOUT STOP`, at once, and does
/// nothing else** (known-limitations, "every venue, for a BRACKET"). The venue refuses the released stop,
/// the position is long 1 on `ALT` and the take-profit that is left is not cover. The line names the dead
/// stop, its entry, the account, the symbol and the size, and the flatten command (the venue's refusal is the dead
/// stop's row: its `error`, which a screen renders), and says the node does not flatten: the double saw the three
/// bracket orders and no cancel.
#[test]
fn a_bracket_stop_that_dies_after_the_entry_filled_raises_position_without_stop() {
    let mut core = stop_rejecting_core(CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() });
    let (_, stop_loss, take_profit) = fill_the_alt_entry(&mut core);

    use crate::runtime::test_support::{said_times, text_at};
    use crate::runtime::{NoteCoreRecon, NoteCoreReconGap, NoteCoreReconHeld, NoteCoreReconId};
    let note = naked_note(&core).unwrap_or_else(|| panic!("no alert: {:?}", core.hot.recent));
    let entry = text_at(&note, 1).expect("the bracket entry's id");
    let symbol = vike_marketdata::Symbol::new(SYMBOL);
    let want = NoteCoreRecon::StopCoverBracketStopDied {
        exit: stop_loss.clone(),
        entry: entry.as_str().into(),
        account: vike_model::accounts::account_keys::AccountRef::from_word("binance#ALT")
            .expect("an account word"),
        venue: CANON,
        gap: NoteCoreReconGap::Bare {
            symbol,
            held: NoteCoreReconHeld::Long,
            size: vike_errors::TrimmedFloat(1.0),
        },
        book: "binance/ALT".to_string(),
        symbol,
    };
    assert_eq!(said_times(&core, want.error_code()), 1, "{:?}", core.hot.recent);
    let words = NoteCoreReconId::StopCoverBracketStopDied.template();
    assert!(words.contains("the stop {exit} of bracket entry {entry}"), "{words}");
    assert!(words.contains("ended unfilled after the entry filled"), "{words}");
    assert_eq!(
        core.engine(1)
            .rejection(&vike_order_sessions::test_support::key(stop_loss.as_str()))
            .map(vike_errors::KeptError::code),
        vike_model::RefusalOrder::VenueRefused.checked_error(),
        "the venue's refusal is the dead stop's row"
    );
    let line = want.to_string();
    assert!(
        line.contains(&format!("binance#ALT binance: {SYMBOL} long 1 has no full stop")),
        "{line}"
    );
    assert!(line.contains("vike-trader trade position flatten binance/ALT BTCUSDT"), "{line}");
    assert!(words.contains("This node does not flatten it"), "{words}");
    assert_eq!(
        core.engine(1).client.submissions.len(),
        3,
        "entry, stop, take-profit and nothing else"
    );
    assert!(core.engine(1).client.cancels.is_empty(), "nothing is cancelled for the operator");
    assert!(
        core.engine(1)
            .registry
            .get(&vike_order_sessions::test_support::key(take_profit.as_str()))
            .is_some_and(|o| !o.status.is_terminal())
    );
    assert_eq!(naked_notes(&core).len(), 1, "one line per death: {:?}", core.hot.recent);
}

/// …and with the opt-in sibling-cancel knob ON the position is naked all the same, so the line is said too.
#[test]
fn the_sibling_cancel_knob_does_not_silence_the_naked_bracket_line() {
    let mut core = stop_rejecting_core(CoreConfig {
        seed_cash: 1_000.0,
        oco_cancel_sibling_on_dead_exit: true,
        ..CoreConfig::default()
    });
    let (_, stop_loss, _take_profit) = fill_the_alt_entry(&mut core);
    let note = naked_note(&core).unwrap_or_else(|| panic!("no alert: {:?}", core.hot.recent));
    let exit = crate::runtime::test_support::text_at(&note, 0);
    assert_eq!(exit.as_deref(), Some(stop_loss.as_str()), "{note:?}");
}

/// A dying TAKE-PROFIT names nothing: the stop still rests and the position is covered.
#[test]
fn a_dying_take_profit_does_not_raise_position_without_stop() {
    let mut core = stop_rejecting_core(CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() });
    core.engine_mut(1).client.rest_stops = true;
    core.engine_mut(1).client.reject_exit_limits = true;
    let (entry, stop_loss, take_profit) = fill_the_alt_entry(&mut core);

    let kept = NoteCoreContingency::DeadExitStopKept { exit: take_profit.clone(), parent: entry };
    let dead_exit = dead_exit_notes();
    assert!(
        said_notes(&core, &dead_exit).contains(&kept.error_code()),
        "the take-profit's death is still said as before: {:?}",
        core.hot.recent
    );
    assert!(
        core.engine(1)
            .registry
            .get(&vike_order_sessions::test_support::key(stop_loss.as_str()))
            .is_some_and(|o| !o.status.is_terminal())
    );
    assert!(naked_note(&core).is_none(), "the stop rests: {:?}", core.hot.recent);
}

/// A bracket stop that dies while ANOTHER stop covers the whole position is not a naked position.
#[test]
fn a_bracket_stop_that_dies_beside_another_stop_raises_nothing() {
    let mut core = stop_rejecting_core(CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() });
    // An unrelated resting stop on `ALT` for the whole size: this venue takes it…
    core.engine_mut(1).client.rest_stops = true;
    let other = vike_model::OrderRequest {
        order_type: vike_model::OrderType::Stop,
        side: -1,
        price: None,
        trigger_price: Some(95.0),
        ..open_order_for(CANON.word(), alt())
    };
    let order_client_ids = core.apply_intent(OrderIntent::Submit(Box::new(other)), 1);
    assert_eq!(order_client_ids.len(), 1, "{order_client_ids:?}");
    // …and refuses the bracket's own.
    core.engine_mut(1).client.rest_stops = false;
    let (entry, stop_loss, take_profit) = fill_the_alt_entry(&mut core);

    assert!(
        core.engine(1)
            .registry
            .get(&vike_order_sessions::test_support::key(stop_loss.as_str()))
            .is_some_and(|o| o.status.is_terminal())
    );
    let siblings = vike_errors::List::texts([&take_profit]);
    let (exit, parent) = (stop_loss.clone(), entry);
    let died = NoteCoreContingency::DeadExitKeptNotStop { exit, parent, siblings };
    let dead_exit = dead_exit_notes();
    assert!(said_notes(&core, &dead_exit).contains(&died.error_code()), "{:?}", core.hot.recent);
    assert!(naked_note(&core).is_none(), "the other stop covers it: {:?}", core.hot.recent);
}
