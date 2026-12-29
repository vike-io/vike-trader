//! A core-held stop's fire: capped to the live position, closes in flight, plain stops, ticks and bars.

use super::*;
use vike_order_sessions::OrderSessions;

/// **THE FIRE IS CAPPED TO THE LIVE POSITION and goes out `reduce_only`**: a stop armed for more than
/// the book holds sends the book, a stop armed for less sends what it was armed for, and a BUY stop
/// protects a short the same way. The tick lane the stop kept on goes back off once it has fired.
#[test]
fn the_fire_is_capped_to_the_live_position_and_goes_out_reduce_only() {
    for (position, side, armed_quantity, want) in
        [(2.0, -1, 5.0, 2.0), (5.0, -1, 2.0, 2.0), (-3.0, 1, 10.0, 3.0)]
    {
        let mut c = held_core(Venue::Polymarket, position, false);
        let (trigger, px) = if side < 0 { (95.0, 94.0) } else { (105.0, 106.0) };
        c.apply_intent(stop_submit("polymarket", side, armed_quantity, trigger, true), 0);

        c.fire_conditionals_at_price("polymarket", "X", px, 1);

        assert_eq!(c.hot.engine.client.submissions.len(), 1, "position {position}: one market");
        let o = &c.hot.engine.client.submissions[0];
        assert_eq!(
            (o.side, o.qty, o.reduce_only, &o.order_type),
            (side, want, true, &vike_model::OrderType::Market),
            "position {position}, armed {armed_quantity}"
        );
        assert!(
            c.cold.emulated.cond_engine.is_empty() && c.rare & RARE_TICK_CONDITIONALS == 0,
            "spent, and the lane is off again"
        );
    }
}

/// **THE FIRE IS DROPPED WHEN THERE IS NOTHING TO REDUCE**: a flat book, or a position on the side the
/// stop would ADD to. Nothing is sent or registered, the arm is gone, and the ring says so by name.
#[test]
fn the_fire_is_dropped_when_the_position_is_gone_or_on_the_wrong_side() {
    for position in [0.0, -2.0] {
        let mut c = held_core(Venue::Polymarket, position, false);
        c.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, true), 0);
        let arm = oid(&c.armed_ids().into_iter().next().expect("armed"));

        c.fire_conditionals_at_price("polymarket", "X", 94.0, 1);

        assert!(c.hot.engine.client.submissions.is_empty(), "position {position}: nothing sent");
        assert!(c.hot.engine.registry.is_empty(), "…nor registered");
        assert_eq!(armed_count(&c), 0, "…and the arm is gone: it does not wait to fire again");
        assert!(c.cold.emulated.cond_engine.is_empty());
        // a fire names the price it came alive at: the tick's, through the stop
        let (venue, symbol, trigger) = (Venue::Polymarket, "X".into(), 94.0);
        let dropped = NoteCoreHeldStopArm::FireDroppedNoPosition { arm, venue, symbol, trigger };
        assert_eq!(last_said(&c), Some(dropped.error_code()), "{:?}", c.hot.recent);
    }
}

/// **A DUST POSITION IS NO POSITION AT THE FIRE** (the one dust boundary of the reduce-only laws,
/// `vike_model::POSITION_TOLERANCE`): a stop armed over a real position that another order left at
/// dust (5e-13 long, or a short of exactly the boundary) sends nothing and is dropped as having NO position, the
/// clear's and the re-arm's reading, never as covered by closes in flight (none is out). On IG, whose reduce-only
/// stop the core holds.
#[test]
fn a_fire_on_a_dust_position_is_dropped_as_no_position() {
    for (dust, side, trigger, px) in [(5e-13, -1, 95.0, 94.0), (-1e-12, 1, 105.0, 106.0)] {
        let mut c = held_core(Venue::Ig, 2.0 * f64::signum(dust), false);
        c.apply_intent(stop_submit("ig", side, 2.0, trigger, true), 0);
        let arm = oid(&c.armed_ids().into_iter().next().expect("armed"));
        let book = (
            vike_model::InstrumentKey::new(Venue::Ig, "X"),
            vike_model::events::PositionSide::Both,
        );
        c.hot.engine.account.positions.get_mut(&book).expect("the position").size = dust;

        c.fire_conditionals_at_price("ig", "X", px, 1);

        assert!(c.hot.engine.client.submissions.is_empty(), "position {dust}: nothing sent");
        assert_eq!(armed_count(&c), 0, "position {dust}: the arm is spent");
        let (venue, symbol, trigger) = (Venue::Ig, "X".into(), px);
        let dropped = NoteCoreHeldStopArm::FireDroppedNoPosition { arm, venue, symbol, trigger };
        assert_eq!(
            last_said(&c),
            Some(dropped.error_code()),
            "position {dust}: {:?}",
            c.hot.recent
        );
    }
}

/// **UNDER THE DRAWDOWN LATCH THE CAPPED FIRE PASSES ON MERIT.** `RiskGate` trusts a bare
/// `reduce_only` while `Reducing`, and a flag-ignoring venue would then OPEN; with the quantity cut to
/// the book the order is a covered reduce, admitted under `Reducing` AND `Halted` by the same law that
/// admits a flatten.
#[test]
fn under_the_drawdown_latch_the_capped_fire_passes_on_merit() {
    for state in [TradingState::Reducing, TradingState::Halted] {
        let mut c = held_core(Venue::Polymarket, 2.0, false);
        c.apply_intent(stop_submit("polymarket", -1, 5.0, 95.0, true), 0);
        c.hot.engine.trading_state = state;

        c.fire_conditionals_at_price("polymarket", "X", 94.0, 1);

        assert_eq!(c.hot.engine.client.submissions.len(), 1, "{state:?}: the exit is admitted");
        assert_eq!(c.hot.engine.client.submissions[0].qty, 2.0, "{state:?}: capped to the book");
    }
}

/// **A CANCEL OF THE ARM ID DISARMS IT**, the way a held bracket exit is cancelled: nothing reaches
/// the venue, the arm and its tick lane go, the operator is NOT told the id is "unheld", and the
/// crossing price fires nothing. A batch carrying the id takes it out too.
#[test]
fn a_cancel_of_the_arm_id_disarms_the_core_held_stop() {
    let mut c = held_core(Venue::Polymarket, 2.0, false);
    c.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, true), 0);
    let arm_id = c.armed_ids().into_iter().next().expect("armed");
    let ring = c.hot.recent.len();
    c.report_unheld_cancel(&OrderIntent::Cancel(key(&arm_id)));
    assert_eq!(c.hot.recent.len(), ring, "an armed stop is not an unheld row: nothing is said");

    c.apply_intent(OrderIntent::Cancel(key(&arm_id)), 1);

    assert!(c.hot.engine.client.cancels.is_empty(), "no cancel went to the venue");
    assert_eq!(armed_count(&c), 0);
    assert!(c.cold.emulated.cond_engine.is_empty() && c.rare & RARE_TICK_CONDITIONALS == 0);
    let disarmed = NoteCoreConditional::Disarmed { arm: oid(&arm_id) };
    assert_eq!(last_said(&c), Some(disarmed.error_code()), "{:?}", c.hot.recent);
    c.fire_conditionals_at_price("polymarket", "X", 94.0, 2);
    assert!(c.hot.engine.client.submissions.is_empty(), "a disarmed stop does not fire");

    c.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, true), 3);
    let second = c.armed_ids().into_iter().next().expect("re-armed");
    c.apply_intent(OrderIntent::CancelBatch(vec![key(&second)]), 4);
    assert_eq!(armed_count(&c), 0, "the batch took it out as well");
    assert!(c.hot.engine.client.cancels.is_empty());
}

/// **THE TICK LANE FOLLOWS THE STOP, and a pair with no armed book costs and arms nothing.** The
/// lane is the profile's knob OR a core-held stop resting; a mass-cancel takes the arm and so the
/// lane; with the knob ON the lane stays on whatever rests. A tick on a pair nothing is armed on
/// opens no book (the guard now finds the book by comparing names, with no key built per tick).
#[test]
fn the_tick_lane_follows_the_core_held_stop_and_an_idle_pair_arms_nothing() {
    let wipe = || OrderIntent::MassCancel { venue: None, symbol: None, account: None };
    let mut c = held_core(Venue::Polymarket, 2.0, false);
    c.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, true), 0);
    assert!(c.rare & RARE_TICK_CONDITIONALS != 0);

    c.fire_conditionals_at_price("polymarket", "OTHER", 1.0, 1);
    assert!(
        !c.cold
            .emulated
            .order_emulation_arms
            .contains_key(&vike_model::InstrumentKey::new(vike_model::Venue::Polymarket, "OTHER")),
        "a tick on an unarmed pair opens no book"
    );
    assert!(c.hot.engine.client.submissions.is_empty());

    c.apply_intent(wipe(), 2);
    assert!(
        c.cold.emulated.cond_engine.is_empty() && c.rare & RARE_TICK_CONDITIONALS == 0,
        "the lane went with the arm"
    );

    let mut on = held_core(Venue::Polymarket, 2.0, true);
    on.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, true), 0);
    on.apply_intent(wipe(), 1);
    assert!(
        on.rare & RARE_TICK_CONDITIONALS != 0,
        "the profile's knob keeps the lane on whatever rests"
    );
}

/// **A plain arm keeps its bar-close law whatever core-held stop rests** (R16). The core-held stop at 50 keeps the tick
/// lane on; with the profile's knob off the lane judges that stop alone, so the plain sell stop 95 beside it is not
/// fired by the 94 tick but by its bar's close. Under the knob the tick fires it. The gate reads the arm itself, so
/// where the core-held stop rests, this book or another symbol's, cannot change the plain arm's fill.
#[test]
fn a_plain_stop_keeps_its_bar_close_law_while_a_core_held_stop_keeps_the_tick_lane_on() {
    for knob in [false, true] {
        let mut c = held_core(Venue::Polymarket, 2.0, knob);
        c.apply_intent(stop_submit("polymarket", -1, 2.0, 50.0, true), 0);
        c.apply_intent(
            OrderIntent::ArmConditional(ConditionalIntent {
                venue: Venue::Polymarket,
                symbol: "X".into(),
                side: -1,
                qty: 1.0,
                price: Some(95.0),
                trail: None,
                trigger_by: None,
                kind_terms: None,
                account: None,
            }),
            1,
        );
        assert!(
            c.rare & RARE_TICK_CONDITIONALS != 0 && armed_count(&c) == 2,
            "knob {knob}: {:?}",
            c.hot.recent
        );
        c.fire_conditionals_at_price("polymarket", "X", 94.0, 2);
        if !knob {
            assert!(
                c.hot.engine.client.submissions.is_empty(),
                "the tick judged the core-held stop alone"
            );
            assert_eq!(armed_count(&c), 2);
            c.fire_conditionals_bar("polymarket", "X", &mk_bar(3, 94.0, 94.0));
        }
        let sent: Vec<_> =
            c.hot.engine.client.submissions.iter().map(|r| (r.side, r.qty)).collect();
        assert_eq!(sent, [(-1, 1.0)], "knob {knob}: the plain stop fired: {:?}", c.hot.recent);
        assert_eq!(armed_count(&c), 1, "knob {knob}: the core-held stop rests");
    }
}

/// A reduce-only MARKET close of `qty` on `X`, as a flatten, a margin call's liquidation or a first fired
/// stop sends it (an async client has not folded its fill: the book still holds the whole position).
fn reduce_market(venue: &str, side: i32, qty: f64) -> OrderIntent {
    OrderIntent::Submit(Box::new(OrderRequest {
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: "X".into(),
        side,
        qty,
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        ..Default::default()
    }))
}

/// **A FIRE NETS THE CLOSES ALREADY IN FLIGHT** (the margin call and the budget latch's flatten do the
/// same, `closes_in_flight`). Long 2, a reduce-only market SELL 1 already out and unfilled: the stop
/// sends the 1 that is left, not the 2 the folded book still shows. Without the netting the two closes
/// add up to 3 against a position of 2, and on a venue that sends no reduce-only flag (dukascopy, fxcm
/// netting, polymarket) the position flips short.
#[test]
fn a_fire_beside_a_close_already_in_flight_sends_only_what_is_left() {
    let mut c = held_core(Venue::Polymarket, 2.0, false);
    c.apply_intent(stop_submit("polymarket", -1, 5.0, 95.0, true), 0);
    c.apply_intent(reduce_market("polymarket", -1, 1.0), 1);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "precondition: the first close is out");

    c.fire_conditionals_at_price("polymarket", "X", 94.0, 2);

    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 2, "the stop still fired");
    assert_eq!((sent[1].qty, sent[1].reduce_only, sent[1].side), (1.0, true, -1), "{sent:?}");
}

/// …and when the closes in flight already cover the whole position the fire sends NOTHING, names why on
/// the ring (the stop is spent, so the note says what to do if that close fails), and two stops crossed
/// by ONE tick close the position once between them, not once each.
#[test]
fn a_fire_covered_by_closes_in_flight_is_dropped_and_two_crossed_stops_close_once() {
    let mut c = held_core(Venue::Polymarket, 2.0, false);
    c.apply_intent(stop_submit("polymarket", -1, 5.0, 95.0, true), 0);
    let arm = oid(&c.armed_ids().into_iter().next().expect("armed"));
    c.apply_intent(reduce_market("polymarket", -1, 2.0), 1);

    c.fire_conditionals_at_price("polymarket", "X", 94.0, 2);

    assert_eq!(
        c.hot.engine.client.submissions.len(),
        1,
        "no second close beside the one in flight"
    );
    assert_eq!(armed_count(&c), 0, "the arm is spent");
    let (venue, symbol, trigger) = (Venue::Polymarket, "X".into(), 94.0);
    let dropped = NoteCoreHeldStopArm::FireDroppedClosesCover { arm, venue, symbol, trigger };
    assert_eq!(last_said(&c), Some(dropped.error_code()), "{:?}", c.hot.recent);

    let mut two = held_core(Venue::Polymarket, 2.0, false);
    two.apply_intent(stop_submit("polymarket", -1, 2.0, 96.0, true), 0);
    two.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, true), 1);
    two.fire_conditionals_at_price("polymarket", "X", 94.0, 2);
    let sent: Vec<f64> = two.hot.engine.client.submissions.iter().map(|o| o.qty).collect();
    assert_eq!(sent, [2.0], "both stops crossed, the position is closed ONCE");
}

/// **A LIMIT A FIRE RELEASED IS A CLOSE IN FLIGHT, crossing or not** (polymarket sends no reduce-only flag, so
/// two closes of a long 2 would flip it). Two core-held stop-limits (1.5 and 2, limits 94) crossed by a gap to
/// 93 in ONE tick: the first releases a reduce-only limit of 1.5 that rests above the market (it does not
/// cross), and the second is CAPPED to the 0.5 left; a third, crossed later, is DROPPED in words because the
/// released limits cover the whole position. The closes never add up to more than the position.
#[test]
fn a_limit_a_fire_released_capabilities_the_next_core_held_fire_on_a_venue_with_no_reduce_only_flag()
 {
    use vike_model::OrderType;
    let mut c = held_core(Venue::Polymarket, 2.0, false);
    for (qty, at) in [(1.5, 0), (2.0, 1), (2.0, 2)] {
        let mut req = stop_request("polymarket", -1, qty, if at == 2 { 92.0 } else { 95.0 }, true);
        (req.order_type, req.price) = (OrderType::StopLimit, Some(94.0));
        c.apply_intent(OrderIntent::Submit(Box::new(req)), at);
    }
    assert_eq!(armed_count(&c), 3);

    c.fire_conditionals_at_price("polymarket", "X", 93.0, 3);
    let sent: Vec<_> =
        c.hot.engine.client.submissions.iter().map(|o| (o.qty, o.price, o.reduce_only)).collect();
    assert_eq!(sent, [(1.5, Some(94.0), true), (0.5, Some(94.0), true)], "the second is capped");

    let third = oid(&c.armed_ids().into_iter().next().expect("the third stays armed"));
    c.fire_conditionals_at_price("polymarket", "X", 91.0, 4);
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "no third close beside the two resting");
    assert_eq!(armed_count(&c), 0, "every arm is spent");
    // a stop-limit whose limit the tick did not reach names the tick's price
    let (venue, symbol, trigger) = (Venue::Polymarket, "X".into(), 91.0);
    let dropped =
        NoteCoreHeldStopArm::FireDroppedClosesCover { arm: third, venue, symbol, trigger };
    assert_eq!(last_said(&c), Some(dropped.error_code()), "{:?}", c.hot.recent);
}

/// `n` PLAIN sell stops at 95 of the given sizes on `venue`'s `X`, over a long of `position`, crossed by ONE tick
/// (the profile's knob on: a plain arm meets ticks only under it).
fn plain_stops_crossed(
    venue: Venue,
    position: f64,
    sizes: &[f64],
) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = held_core(venue, position, true);
    for (at, &qty) in sizes.iter().enumerate() {
        c.apply_intent(
            OrderIntent::ArmConditional(ConditionalIntent {
                venue,
                symbol: "X".into(),
                side: -1,
                qty,
                price: Some(95.0),
                trail: None,
                trigger_by: None,
                kind_terms: None,
                account: None,
            }),
            at as i64,
        );
    }
    c.fire_conditionals_at_price(venue.word(), "X", 94.0, sizes.len() as i64);
    c
}

/// Fill every order `c` sent, at 94, so the book ends where the venue would.
fn fill_all(c: &mut CoreThread<RecordingClient<OrderSessions>>, venue: &str) {
    let sent: Vec<_> =
        c.hot.engine.client.submissions.iter().map(|r| (r.order_client_id, r.qty)).collect();
    for (order_client_id, qty) in sent {
        for event in fill_events(
            &vike_order_sessions::test_support::name(order_client_id),
            venue,
            "X",
            -1,
            qty,
            94.0,
        ) {
            c.dispatch(Ingest::Event(event));
        }
    }
}

/// **ONLY ONE PLAIN STOP CLOSES; THE OTHER OPENS THE OPPOSITE POSITION** (owner ruling of 2026-11-08: "only 1 can close,
/// other will open new opposite position"; perps, futures, shortable stocks, CFDs and forex alike), on a venue that puts a
/// reduce-only flag on its wire (binance) and on one that does not (dukascopy) alike. Two plain stops of the long's size (2):
/// the first closes it (the close flagged, as always: on ig and a hedging fxcm or oanda account the flag is what CLOSES), the
/// second finds that close in flight, closes nothing and opens a short of 2 (plain). Stops of 1.5 and 2: the first closes
/// 1.5, the second closes the 0.5 left and opens 1.5. Filled, the books end short 2 and short 1.5.
#[test]
fn only_one_plain_stop_closes_and_the_other_opens_the_opposite_position_on_every_venue() {
    for venue in [Venue::Binance, Venue::Dukascopy] {
        for (sizes, want, end) in [
            (vec![2.0, 2.0], vec![(2.0, true), (2.0, false)], -2.0),
            (vec![1.5, 2.0], vec![(1.5, true), (0.5, true), (1.5, false)], -1.5),
        ] {
            let mut c = plain_stops_crossed(venue, 2.0, &sizes);
            let sent: Vec<(f64, bool)> =
                c.hot.engine.client.submissions.iter().map(|r| (r.qty, r.reduce_only)).collect();
            assert_eq!(sent, want, "{venue} {sizes:?}: {:?}", c.hot.recent);
            assert!(
                c.cold.emulated.cond_engine.is_empty() && armed_count(&c) == 0,
                "{venue} {sizes:?}: spent"
            );
            fill_all(&mut c, venue.word());
            assert_eq!(
                c.hot.engine.gate_position_size_of_key("X".into()),
                end,
                "{venue} {sizes:?}"
            );
        }
    }
}

/// **The opening order of the second stop is judged as an opening order**: on a HALTED account the first stop still closes
/// the long, and the second's short is refused in words ("NOT sent"); the arm is spent and the book ends flat.
#[test]
fn on_a_halted_account_the_second_plain_stop_closes_nothing_and_opens_nothing() {
    let mut c = held_core(Venue::Binance, 2.0, true); // a plain arm meets the tick under the knob
    c.hot.engine.trading_state = TradingState::Halted;
    for at in [0, 1] {
        c.apply_intent(
            OrderIntent::ArmConditional(ConditionalIntent {
                venue: Venue::Binance,
                symbol: "X".into(),
                side: -1,
                qty: 2.0,
                price: Some(95.0),
                trail: None,
                trigger_by: None,
                kind_terms: None,
                account: None,
            }),
            at,
        );
    }
    c.fire_conditionals_at_price("binance", "X", 94.0, 2);
    let sent: Vec<(f64, bool)> =
        c.hot.engine.client.submissions.iter().map(|r| (r.qty, r.reduce_only)).collect();
    assert_eq!(sent, [(2.0, true)], "{:?}", c.hot.recent);
    let closing = said_notes(&c, &[NoteCoreHeldStopArmId::FirePastPositionClosing.word()]);
    let qty: Vec<_> = closing.iter().map(|n| vike_execution::testing::figure(n, "qty")).collect();
    assert_eq!(
        qty,
        [Some(2.0)],
        "the second's 2 past the closing long NOT sent: {:?}",
        c.hot.recent
    );
    assert!(c.cold.emulated.cond_engine.is_empty() && armed_count(&c) == 0);
    fill_all(&mut c, "binance");
    assert_eq!(c.hot.engine.gate_position_size_of_key("X".into()), 0.0);
}

/// **On a SPOT (cash) account the second plain stop opens nothing**: crypto spot cannot short (the owner, 2026-11-08).
/// The first stop closes the long of 2; the second's sell of 2 finds nothing free, and the engine refuses it before the
/// gate in `vike_execution`'s `cash_oversell_denial` words, a `Denied` the strategy would hear; filled, the book is flat,
/// never short. The same two stops on the perpetual open the short
/// (`only_one_plain_stop_closes_and_the_other_opens_the_opposite_position_on_every_venue`).
#[test]
fn on_a_spot_account_the_second_plain_stop_is_refused_in_words_and_opens_no_short() {
    let mut c = held_core(Venue::Binance, 2.0, true); // a plain arm meets the tick under the knob
    c.hot.engine.account.admit_margin_mode("X", Some(vike_model::MarginMode::Cash));
    c.hot.engine.collect_applied_fills = true;
    for at in [0, 1] {
        c.apply_intent(
            OrderIntent::ArmConditional(ConditionalIntent {
                venue: Venue::Binance,
                symbol: "X".into(),
                side: -1,
                qty: 2.0,
                price: Some(95.0),
                trail: None,
                trigger_by: None,
                kind_terms: None,
                account: None,
            }),
            at,
        );
    }
    c.fire_conditionals_at_price("binance", "X", 94.0, 2);
    let sent: Vec<(f64, bool)> =
        c.hot.engine.client.submissions.iter().map(|r| (r.qty, r.reduce_only)).collect();
    assert_eq!(
        sent,
        [(2.0, true)],
        "only the first stop's close reached the venue: {:?}",
        c.hot.recent
    );
    let denied: Vec<vike_errors::ErrorCode> = c
        .hot
        .engine
        .order_events
        .iter()
        .filter_map(|e| match &e.event.kind {
            vike_model::OrderEventKind::Denied { error, .. } => Some(error.written()),
            _ => None,
        })
        .collect();
    let oversell = vike_risk::RefusalExecutionRisk::CashOversell { free: 0.0, qty: 2.0 };
    assert_eq!(denied, [oversell.code()], "{oversell}");
    assert!(c.cold.emulated.cond_engine.is_empty() && armed_count(&c) == 0, "both arms are spent");
    fill_all(&mut c, "binance");
    assert_eq!(c.hot.engine.gate_position_size_of_key("X".into()), 0.0, "flat, never short");
}

/// **WHICH VERBS CLEAR A CORE-HELD STOP** (what `docs/ops/reconcile-on-restart.md` says, pinned): an
/// operator's `flatten` sends the close and leaves the stop resting AT THAT MOMENT (the stuck-order sweep
/// clears it once the position is flat: `core_held_stops.rs`), `market-exit` (the mass-cancel leg first) and
/// `mass-cancel` clear it at once.
#[test]
fn a_flatten_leaves_a_core_held_stop_resting_and_market_exit_clears_it() {
    let mut c = held_core(Venue::Polymarket, 2.0, false);
    c.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, true), 0);

    c.apply_intent(
        OrderIntent::Flatten { venue: Venue::Polymarket, symbol: "X".into(), account: None },
        1,
    );

    assert_eq!(c.hot.engine.client.submissions.len(), 1, "the flatten's close went out");
    assert_eq!(armed_count(&c), 1, "…and the stop still rests");
    assert!(c.rare & RARE_TICK_CONDITIONALS != 0);

    c.apply_intent(OrderIntent::MarketExit { venue: Some(Venue::Polymarket), account: None }, 2);

    assert_eq!(armed_count(&c), 0, "market-exit cleared it");
    assert!(c.cold.emulated.cond_engine.is_empty() && c.rare & RARE_TICK_CONDITIONALS == 0);
}

/// **THE SAFE SIDE OF THE STOP FIRES NOTHING, for a long and for a short**, the stop stays armed (and its
/// tick lane on), and the first tick through it fires once. The SELL stop of a long fires below its
/// trigger; the BUY stop of a short above.
#[test]
fn a_tick_on_the_safe_side_of_a_core_held_stop_fires_nothing_for_a_long_and_a_short() {
    for (position, side, trigger, safe, through) in
        [(2.0, -1, 95.0, [100.0, 95.01], 94.99), (-2.0, 1, 105.0, [100.0, 104.99], 105.01)]
    {
        let mut c = held_core(Venue::Polymarket, position, false);
        c.apply_intent(stop_submit("polymarket", side, 2.0, trigger, true), 0);
        for px in safe {
            c.fire_conditionals_at_price("polymarket", "X", px, 1);
        }
        assert!(c.hot.engine.client.submissions.is_empty(), "position {position}: nothing fired");
        assert!(
            armed_count(&c) == 1 && c.rare & RARE_TICK_CONDITIONALS != 0,
            "position {position}: still armed"
        );

        c.fire_conditionals_at_price("polymarket", "X", through, 2);

        assert_eq!(
            c.hot.engine.client.submissions.len(),
            1,
            "position {position}: fired once at {through}"
        );
        assert_eq!(c.hot.engine.client.submissions[0].side, side);
    }
}

/// **A FIRE SAYS WHICH ORDER CARRIES IT, and a refused one says the position is bare.** The arm is spent
/// at the fire, and the order's own refusal line names only its order client id, so without this line an operator
/// cannot tell that a `REFUSED` order was the close of the stop they armed.
#[test]
fn a_fire_names_its_arm_and_order_and_a_refused_close_says_unprotected() {
    let mut c = held_core(Venue::Polymarket, 2.0, false);
    c.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, true), 0);
    let arm = c.armed_ids().into_iter().next().expect("armed");

    c.fire_conditionals_at_price("polymarket", "X", 94.0, 1);

    let order =
        vike_order_sessions::test_support::name(c.hot.engine.client.submissions[0].order_client_id);
    let (arm, trigger, side, qty) = (oid(&arm), 94.0, "SELL", 2.0);
    let (venue, symbol, sent) = (Venue::Polymarket, "X".into(), vike_errors::List::texts([order]));
    let spent = NoteCoreHeldStopArm::FiredSpent { arm, trigger, side, qty, venue, symbol, sent };
    assert_eq!(
        said_notes(&c, &[spent.id().word(), NoteCoreHeldStopArmId::FiredRefused.word()]),
        [spent.error_code()],
        "names the arm, the order and the size, and an order that rests is not said refused: {:?}",
        c.hot.recent
    );

    // The account is stopped between the arm and the fire: the close is refused at once.
    let mut c = held_core(Venue::Polymarket, 2.0, false);
    c.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, true), 0);
    let arm = c.armed_ids().into_iter().next().expect("armed");
    c.cold.retired_engines.with(&mut c.rare, |v| v.push(0));

    c.fire_conditionals_at_price("polymarket", "X", 94.0, 1);

    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reached the venue");
    // refused at once: before an order was minted (no order) or as the order it minted
    let unprotected =
        [NoteCoreHeldStopArmId::FiredRefused.word(), NoteCoreHeldStopArmId::FiredNoOrder.word()];
    let said = said_notes(&c, &unprotected);
    assert_eq!(said.len(), 1, "the fire is said UNPROTECTED, once: {:?}", c.hot.recent);
    let named = said[0].params().first();
    assert_eq!(
        named,
        Some(&vike_errors::ParamValue::order(&arm)),
        "names the arm: {:?}",
        c.hot.recent
    );
    assert!(
        said_notes(&c, &[NoteCoreHeldStopArmId::FiredSpent.word()]).is_empty(),
        "not said spent: {:?}",
        c.hot.recent
    );
}

/// **THE TICK REACHES A STOP ARMED ONTO A LABELLED ACCOUNT even when the venue's DEFAULT engine does not
/// hold the symbol** (an admitted symbol, decision 0174: only ALT trades `X`). The conditional check sat
/// inside the block that hands the price to the default engine, so such a stop was armed, said it was
/// held, and never fired. Through the real `Ingest::Quote` arm: the quote's bid 93 crosses the sell stop at
/// 95 and ALT's own position (1, not the default's) is closed on ALT's client.
#[test]
fn a_labelled_accounts_stop_fires_off_the_venues_tick_though_the_default_engine_lacks_the_symbol() {
    let mut alt = engine_on(Venue::Polymarket, "X", RecordingClient::<OrderSessions>::default());
    alt.route_key = vike_execution::testing::account_key("polymarket#ALT");
    let mut c = core_of(
        engine_on(Venue::Polymarket, "Y", RecordingClient::<OrderSessions>::default()),
        vec![(1_000.0, alt)],
        CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() },
    );
    c.hot.extra_engines[0].1.account.positions.insert(
        (
            vike_model::InstrumentKey::new(vike_model::Venue::Polymarket, "X"),
            vike_model::events::PositionSide::Both,
        ),
        vike_execution::PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    let mut req = stop_request("polymarket", -1, 5.0, 95.0, true);
    req.account =
        Some(vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("label"));
    c.apply_intent(OrderIntent::Submit(Box::new(req)), 0);
    assert_eq!(armed_count(&c), 1, "precondition: armed onto ALT");
    assert!(
        !c.hot.engine.accepts_symbol_key("X".into()),
        "precondition: the default engine does not hold X"
    );

    c.dispatch(vike_execution::Ingest::Quote(vike_execution::QuoteUpdate {
        venue: vike_model::Venue::Polymarket,
        symbol: "X".into(),
        quote: vike_marketdata::TickQuote {
            timestamp: 5,
            local_timestamp: 0,
            bid: 93.0,
            ask: 95.0,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    }));

    let sent = &c.hot.extra_engines[0].1.client.submissions;
    assert_eq!((sent.len(), sent[0].qty, sent[0].reduce_only), (1, 1.0, true), "ALT's 1");
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reached the default account");
}

/// One two-sided quote of `X` through the real `Ingest::Quote` arm.
fn quote_x(venue: &str, bid: f64, ask: f64, timestamp: i64) -> vike_execution::Ingest {
    vike_execution::Ingest::Quote(vike_execution::QuoteUpdate {
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: "X".into(),
        quote: vike_marketdata::TickQuote {
            timestamp,
            local_timestamp: 0,
            bid,
            ask,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    })
}

/// **A stop triggers on ITS side of the quote, never the mid** (owner, 2026-11-15). The owner's example
/// through the real `Ingest::Quote` arm: long, a SELL stop at 99 950. Bid 99 951 / ask 99 959 does not
/// trigger it; bid 99 950 / ask 99 960 FIRES it although the mid, 99 955, is still above the stop. And a BUY
/// stop is the ask's: ask 100 049 leaves it, ask 100 050 fires it while the mid (100 045) is short of it.
#[test]
fn a_sell_stop_fires_when_the_bid_reaches_it_and_a_buy_stop_when_the_ask_does() {
    let mut c = held_core(Venue::Polymarket, 1.0, false);
    c.apply_intent(stop_submit("polymarket", -1, 1.0, 99_950.0, true), 0);
    assert_eq!(armed_count(&c), 1, "precondition: the core holds the sell stop");
    c.dispatch(quote_x("polymarket", 99_951.0, 99_959.0, 1));
    assert!(c.hot.engine.client.submissions.is_empty(), "the bid is above the stop");
    c.dispatch(quote_x("polymarket", 99_950.0, 99_960.0, 2));
    let sent = &c.hot.engine.client.submissions;
    assert_eq!((sent.len(), sent[0].side, sent[0].qty), (1, -1, 1.0), "the BID reached 99 950");

    let mut c = held_core(Venue::Polymarket, -1.0, false);
    c.apply_intent(stop_submit("polymarket", 1, 1.0, 100_050.0, true), 0);
    assert_eq!(armed_count(&c), 1, "precondition: the core holds the buy stop");
    c.dispatch(quote_x("polymarket", 100_040.0, 100_049.0, 1));
    assert!(c.hot.engine.client.submissions.is_empty(), "the ask is below the stop");
    c.dispatch(quote_x("polymarket", 100_040.0, 100_050.0, 2));
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(
        (sent.len(), sent[0].side),
        (1, 1),
        "the ASK reached 100 050, the mid 100 045 did not"
    );
}

/// **A core-held SELL stop is judged at a bar close on the bar's BID path, through the real `Ingest::BarClose` arm**
/// (REVIEW-FIX finding 7). The cTrader example: a sell stop at 1.08480; the window's bid touched 1.08480 while the
/// mid's low was 1.08485. With the bar's sides the stop fires at this close; the same bar with no sides (a candle no
/// quote came beside) is judged on its own OHLC and waits, today's law.
#[test]
fn a_bar_close_fires_a_core_held_sell_stop_on_the_bars_bid_low() {
    let close = |with_sides: bool| {
        let mut c = held_core(Venue::Polymarket, 1.0, false);
        c.apply_intent(stop_submit("polymarket", -1, 1.0, 1.08480, true), 0);
        assert_eq!(armed_count(&c), 1, "precondition: the core holds the sell stop");
        let mut bar = vike_marketdata::test_support::shape_bar(1.08500, 1.08515, 1.08485, 1.08500);
        bar.timestamp = 60_000;
        let sides = vike_marketdata::BarSides {
            bid: vike_marketdata::test_support::shape_bar(1.08495, 1.08510, 1.08480, 1.08495),
            ask: vike_marketdata::test_support::shape_bar(1.08505, 1.08520, 1.08490, 1.08505),
        };
        c.dispatch(vike_execution::Ingest::BarClose(vike_execution::BarUpdate {
            venue: vike_model::Venue::Polymarket,
            symbol: "X".into(),
            interval: vike_marketdata::test_support::bar_interval("1m"),
            bar,
            sides: with_sides.then(|| Box::new(sides)),
            lane: vike_execution::SeriesLaneNo::NONE,
        }));
        c.hot.engine.client.submissions.len()
    };
    assert_eq!(close(true), 1, "the bid's low reached the stop: fired at this close");
    assert_eq!(close(false), 0, "no sides: the mid's low 1.08485 is judged, and waits");
}
