//! The capability preflight: refused kinds and lifetimes, brackets, the paper book, every venue row and verb.

use super::*;
use vike_order_sessions::OrderSessions;

// ── capability preflight (w2-task-5) ─────────────────────────────────────────────────────

/// A refused submit follows the Combo arm's shape: NOTHING reaches the client, and the order
/// terminalizes locally as `OrderSubmitted` → `OrderRejected` (status `Rejected`) with the
/// machine-readable reason surfaced on the recent-events strip.
#[test]
fn preflight_refusal_synthesizes_terminal_reject_and_never_reaches_client() {
    let mut c = test_core();
    // polymarket wires no trigger orders (a CLOB of limit orders on outcome tokens): a "stop" is refused
    let order_client_ids = c.apply_intent(
        OrderIntent::Submit(venue_request("polymarket", "stop", vike_model::TimeInForce::Gtc)),
        7,
    );
    assert_eq!(order_client_ids.len(), 1, "the refusal still names the order");
    assert!(c.hot.engine.client.submissions.is_empty(), "refused order must not reach the client");
    let mo = c
        .hot
        .engine
        .registry
        .get(&vike_order_sessions::test_support::key(order_client_ids[0].as_str()))
        .expect("registered for the FSM to advance");
    assert_eq!(mo.status, vike_model::OrderStatus::Rejected, "terminal reject");
    assert!(
        rejections(&mut c).contains(&trigger_refused("stop", "polymarket")),
        "machine-readable reason surfaced: {:?}",
        c.hot.recent
    );
}

/// The aster/ig flip this task ships: a non-GTC limit that would silently rest GTC is now a
/// loud deny — while a GTC limit (what actually rests) still submits.
#[test]
fn preflight_flips_silent_time_in_force_ignores_to_loud_denies() {
    let mut c = test_core();
    c.apply_intent(
        OrderIntent::Submit(venue_request("aster", "limit", vike_model::TimeInForce::Ioc)),
        0,
    );
    assert!(c.hot.engine.client.submissions.is_empty(), "aster Ioc limit is refused");
    let tif = vike_venues::PreflightDeny::IbapiTimeInForce {
        tif: "Ioc".into(),
        venue: vike_model::Venue::Aster,
    };
    assert!(rejections(&mut c).contains(&tif.error_code()), "TIF_UNSUPPORTED: {:?}", c.hot.recent);
    // A refused order registers `Rejected` under its order client id, and that id is spent (the held-order-client-id
    // refusal): the corrected order carries its own, as the door tells an operator to do.
    let mut gtc = venue_request("aster", "limit", vike_model::TimeInForce::Gtc);
    gtc.order_client_id = key("pf-aster-limit-gtc");
    c.apply_intent(OrderIntent::Submit(gtc), 0);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "aster GTC limit still submits");
}

/// A lifetime the venue's adapter would RUN AS ANOTHER ONE is refused by name at the core edge now that
/// an operator or a strategy can name one (polymarket's `Ioc` would be a `Fok`): a terminal rejection that
/// says so, never an order that rests as something else. The honest lifetime and the default still submit.
#[test]
fn a_coerced_lifetime_is_refused_by_name_at_the_core_edge() {
    let mut c = test_core();
    c.apply_intent(
        OrderIntent::Submit(venue_request("polymarket", "limit", vike_model::TimeInForce::Ioc)),
        0,
    );
    assert!(c.hot.engine.client.submissions.is_empty(), "the coerced lifetime is refused");
    let coerced = vike_venues::PreflightDeny::TimeInForceCoerced {
        tif: "Ioc".into(),
        becomes: "Fok".into(),
        venue: vike_model::Venue::Polymarket,
    };
    assert!(rejections(&mut c).contains(&coerced.error_code()), "TIF_COERCED: {:?}", c.hot.recent);
}

/// THE COMPAT LAW at the core edge: everything venues accept-and-honor today still submits —
/// binance's perp-lane GTD (lane union), the honest lifetimes of the coercion venues, and every
/// non-roster (sim/paper) venue id. (The coerced lifetimes themselves are refused by name:
/// `a_coerced_lifetime_is_refused_by_name_at_the_core_edge`.)
#[test]
fn preflight_passes_accepted_requests_through() {
    let mut c = test_core();
    for (venue, ot, tif) in [
        ("binance", "limit", vike_model::TimeInForce::Gtd), // perp lane wires native GTD
        ("polymarket", "limit", vike_model::TimeInForce::Fok), // honest on the CLOB
        ("hyperliquid", "take_profit", vike_model::TimeInForce::Gtc), // native tpsl trigger
        ("sim", "limit", vike_model::TimeInForce::Ioc),     // non-roster venue: no row
    ] {
        let before = c.hot.engine.client.submissions.len();
        c.apply_intent(OrderIntent::Submit(venue_request(venue, ot, tif)), 0);
        assert_eq!(
            c.hot.engine.client.submissions.len(),
            before + 1,
            "{venue}/{ot}/{tif:?} must reach the client"
        );
    }
}

/// A bracket with a preflight-refused child is refused ATOMICALLY: no leg reaches the
/// client, the culprit carries its own reason, the siblings carry the culprit's order client id.
#[test]
fn bracket_with_unsupported_child_is_refused_whole() {
    let mut c = test_core();
    let spec = vike_model::OrderBracket {
        venue: vike_model::Venue::Polymarket, // no native trigger orders → the SL "stop" child is refused
        symbol: "X".into(),
        side: 1,
        qty: 1.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(spec)), 0);
    assert_eq!(order_client_ids.len(), 3);
    assert!(c.hot.engine.client.submissions.is_empty(), "no bracket leg may reach the client");
    for order_client_id in &order_client_ids {
        let mo = c
            .hot
            .engine
            .registry
            .get(&vike_order_sessions::test_support::key(order_client_id.as_str()))
            .expect("every leg registered");
        assert_eq!(mo.status, vike_model::OrderStatus::Rejected, "{order_client_id} terminal");
    }
    let rejected = rejections(&mut c);
    assert!(rejected.contains(&trigger_refused("stop", "polymarket")), "{rejected:?}");
    let sibling = crate::runtime::refusals::RefusalCoreOrderId::BracketSibling.word();
    let sibling = crate::runtime::test_support::word_id(sibling);
    assert!(rejected.iter().any(|r| r.id == sibling), "BRACKET_ATOMIC_REFUSED: {rejected:?}");
}

fn roster_bracket(venue: &str) -> vike_model::OrderBracket {
    vike_model::OrderBracket {
        venue: Venue::from_word(venue).expect("a roster venue"),
        symbol: "X".into(),
        side: 1,
        qty: 1.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    }
}

/// A roster engine of `venue` that was TOLD `tier` (`Engine::set_tier`, what the mount does), or
/// left at `new`'s seed when `tier` is `None` (an engine nobody told: not proof of a simulator).
fn engine_told(
    venue: Venue,
    tier: Option<vike_model::AccountTier>,
) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = engine_on(venue, "X", RecordingClient::<OrderSessions>::default());
    if let Some(tier) = tier {
        e.set_tier(tier);
    }
    e
}

/// **A bracket whose EXIT the venue's adapter would refuse by name is refused WHOLE, in words, before
/// the entry is sent.** The exits are held until the entry fills and are never preflighted again, so
/// before the row said anything about a reduce-only kind (`VenueCapabilities::reduce_only_kinds`) the entry
/// filled and the adapter then refused the exit: IG places a reduce-only MARKET only (its close
/// endpoint cannot rest a stop or a limit), leaving the position naked or without its profit target.
/// (Dukascopy was the second venue until its sidecar took a reduce-only LIMIT as the native
/// take-profit: its bracket now passes, `a_bracket_the_venue_can_rest_is_still_accepted_and_holds_its_exits`.)
///
/// The culprit is the first refused leg: IG's stop-loss. Every leg is registered and Rejected,
/// nothing reaches the client, nothing is held, and the reason on EVERY leg names the leg and the venue.
///
/// **On every tier but a stated `paper` one**: a demo engine, a live engine and an engine nobody told
/// (the seed, which is not proof of a simulator) are refused exactly as before (decision 0201 relaxes a
/// PAPER book only, `a_paper_book_takes_the_bracket_the_live_adapter_would_refuse_and_says_so_once`).
#[test]
fn a_bracket_whose_exit_the_venue_cannot_rest_is_refused_whole_in_words() {
    use vike_model::AccountTier::{Demo, Live};
    for (venue, tier, leg, culprit_reason) in [
        (Venue::Ig, None, "stop_loss", "REDUCE_ONLY_UNSUPPORTED: kind=stop venue=ig"),
        (Venue::Ig, Some(Demo), "stop_loss", "REDUCE_ONLY_UNSUPPORTED: kind=stop venue=ig"),
        (Venue::Ig, Some(Live), "stop_loss", "REDUCE_ONLY_UNSUPPORTED: kind=stop venue=ig"),
    ] {
        let culprit = reduce_only_refused("stop", venue.word());
        let mut c = core_of(engine_told(venue, tier), Vec::new(), CoreConfig::default());
        let order_client_ids =
            c.apply_intent(OrderIntent::Bracket(Box::new(roster_bracket(venue.word()))), 0);
        assert_eq!(order_client_ids.len(), 3, "{venue}: every leg is named");
        assert!(c.hot.engine.client.submissions.is_empty(), "{venue}: the ENTRY must not be sent");
        assert!(
            c.cold.held_orders.is_empty(),
            "{venue}: no exit may be held for an entry never sent"
        );
        // IG's operator stop is now held by the core (`arm_core_held_stop`), but a bracket's stop-loss
        // is NOT: the bracket stays refused whole and arms nothing, so it is never half protected.
        assert_eq!(armed_count(&c), 0, "{venue}: a refused bracket arms no core-held stop");
        assert!(
            c.cold.emulated.cond_engine.is_empty() && c.rare & RARE_TICK_CONDITIONALS == 0,
            "{venue}: nor the tick lane"
        );
        for order_client_id in &order_client_ids {
            let mo = c
                .hot
                .engine
                .registry
                .get(&vike_order_sessions::test_support::key(order_client_id.as_str()))
                .expect("every leg registered");
            assert_eq!(
                mo.status,
                vike_model::OrderStatus::Rejected,
                "{venue}: {order_client_id} terminal"
            );
        }
        let rejected = rejections(&mut c);
        assert!(
            rejected.contains(&culprit.error_code()),
            "{venue}: the culprit leg says why: {rejected:?}"
        );
        let sibling = crate::runtime::refusals::RefusalCoreOrder::BracketSibling {
            culprit: order_client_ids[1].clone(),
            leg,
            venue,
        };
        assert!(
            rejected.contains(&sibling.error_code()),
            "{venue}: a sibling names the refused leg and the venue: {rejected:?}"
        );
        let whole = NoteCoreOrder::BracketLegRefused { venue, leg, refusal: culprit.clone() };
        assert_eq!(
            said_notes(&c, &[NoteCoreOrderId::BracketLegRefused.word()]),
            [whole.error_code()],
            "{venue}: one note says it: {:?}",
            c.hot.recent
        );
        // Its typed twin (`note_group`), what a reader matches: the bracket, refused whole for its culprit leg (by its
        // place, entry 0) with that leg's reason, on its venue, naming its three legs.
        let notes = c.cold.group_notes.as_deref().unwrap_or_default();
        let [note] = notes else { panic!("{venue}: one typed note: {notes:?}") };
        assert_eq!(
            (note.group, &note.verdict, note.venue),
            (
                vike_model::OrderGroupKind::Bracket,
                &vike_model::OrderGroupVerdict::RefusedWhole {
                    refusal: vike_model::RefusalOrderGroup::LegRefused {
                        // every row's culprit is the stop-loss, the bracket's leg 1
                        leg: 1,
                        reason: culprit_reason.to_string(),
                    },
                },
                venue
            ),
        );
        assert_eq!(note.legs, order_client_ids, "{venue}: it names the three legs");
        assert!(note.to_string().contains(culprit_reason), "{venue}: {note}");
        assert!(
            paper_notes(&c).is_empty(),
            "{venue} {tier:?}: nothing was let through, so there is nothing to confess: {:?}",
            c.hot.recent
        );
    }
}

/// The control of the test above, and the PRESERVE half: a venue whose adapter places both exits
/// (binance's perp lane: `reduceOnly` on the stop and on the limit) still takes the bracket, the
/// entry going out and both exits held.
#[test]
fn a_bracket_the_venue_can_rest_is_still_accepted_and_holds_its_exits() {
    for venue in [Venue::Binance, Venue::Fxcm, Venue::Ctrader, Venue::Deribit, Venue::Dukascopy] {
        let mut c = core_of(
            engine_on(venue, "X", RecordingClient::<OrderSessions>::default()),
            Vec::new(),
            CoreConfig::default(),
        );
        let order_client_ids =
            c.apply_intent(OrderIntent::Bracket(Box::new(roster_bracket(venue.word()))), 0);
        assert_eq!(order_client_ids.len(), 3, "{venue}");
        assert_eq!(c.hot.engine.client.submissions.len(), 1, "{venue}: only the entry is sent");
        assert_eq!(
            c.hot.engine.client.submissions[0].order_client_id,
            vike_order_sessions::test_support::key(order_client_ids[0].as_str()),
            "{venue}"
        );
        assert_eq!(c.cold.held_orders.len(), 2, "{venue}: stop-loss and take-profit held");
        // Each held exit's typed note (`note_group`): the bracket's, on its venue, naming that exit, rendered as the ring says it.
        let notes = c.cold.group_notes.as_deref().unwrap_or_default();
        assert_eq!(notes.len(), 2, "{venue}: {notes:?}");
        for (note, exit) in notes.iter().zip(&order_client_ids[1..]) {
            assert_eq!(
                (note.group, &note.verdict, note.venue),
                (
                    vike_model::OrderGroupKind::Bracket,
                    &vike_model::OrderGroupVerdict::LegHeld,
                    venue
                ),
            );
            assert_eq!(note.legs, std::slice::from_ref(exit), "{venue}");
            let line = note.to_string();
            assert_eq!(line, format!("bracket exit {exit} held pending entry fill"));
            let held = NoteCoreOrder::BracketExitHeld { order: exit.clone() };
            assert!(said(&c).contains(&held.error_code()), "{venue}: {note:?}");
        }
    }
}

/// The `paper:` confessions on the recent-events ring (`CoreThread::note_paper_admit`), oldest first, by id and params.
fn paper_notes(c: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<vike_errors::ErrorCode> {
    said_notes(c, &[NoteCoreOrderId::PaperLiveWouldRefuse.word()])
}

/// The confession that the live `venue` adapter refuses a reduce-only `kind` a paper book let through.
fn confessed(venue: &str, kind: &str) -> vike_errors::ErrorCode {
    let live = reduce_only_refused(kind, venue);
    let venue = vike_model::Venue::from_word(venue).expect("a venue");
    NoteCoreOrder::PaperLiveWouldRefuse { venue, kind: kind.into(), live }.error_code()
}

/// **A PAPER book takes the bracket the live adapter would refuse, and says so once** (decision 0201).
/// The exits of a paper bracket go to the simulator, never to the IG adapter whose refusals
/// `VenueCapabilities::reduce_only_kinds` lists, so the engine the mount TOLD `paper` is not judged by that axis:
/// the entry is sent, both exits are held, and the ring says, per `(venue, kind)` and once for the run,
/// that the live adapter would refuse the leg (IG: the stop-loss and the take-profit). A second bracket
/// is silent.
#[test]
fn a_paper_book_takes_the_bracket_the_live_adapter_would_refuse_and_says_so_once() {
    use vike_model::AccountTier::Paper;
    {
        let (venue, kinds) = ("ig", &["stop", "limit"][..]);
        let mut c = core_of(
            engine_told(vike_model::Venue::from_word(venue).expect("a venue word"), Some(Paper)),
            Vec::new(),
            CoreConfig::default(),
        );
        for round in 1..=2usize {
            let order_client_ids =
                c.apply_intent(OrderIntent::Bracket(Box::new(roster_bracket(venue))), round as i64);
            assert_eq!(order_client_ids.len(), 3, "{venue}");
            assert_eq!(
                c.hot.engine.client.submissions.len(),
                round,
                "{venue}: one entry per bracket"
            );
            assert_eq!(
                c.hot.engine.client.submissions[round - 1].order_client_id,
                vike_order_sessions::test_support::key(order_client_ids[0].as_str())
            );
            assert_eq!(
                c.cold.held_orders.len(),
                2 * round,
                "{venue}: both exits of each bracket held"
            );
            // The entry is on the engine; the exits wait in the core until it fills (nothing registered yet).
            let entry = c
                .hot
                .engine
                .registry
                .get(&vike_order_sessions::test_support::key(order_client_ids[0].as_str()))
                .expect("the entry is registered");
            assert_ne!(
                entry.status,
                vike_model::OrderStatus::Rejected,
                "{venue}: the entry is live"
            );
            for exit in &order_client_ids[1..] {
                assert!(c.held_named(exit), "{venue}: {exit} is held for the entry");
            }
            let whole = [
                NoteCoreOrderId::BracketLegRefused.word(),
                NoteCoreOrderId::BracketRefusedWhole.word(),
            ];
            assert!(
                said_notes(&c, &whole).is_empty(),
                "{venue}: nothing was refused: {:?}",
                c.hot.recent
            );
            let notes = paper_notes(&c);
            assert_eq!(
                notes.len(),
                kinds.len(),
                "{venue} round {round}: one line per refused kind, ever: {notes:?}"
            );
            for kind in kinds {
                let words = confessed(venue, kind);
                assert!(
                    notes.iter().filter(|n| **n == words).count() == 1,
                    "{venue}: exactly one note says the live adapter refuses {kind}: {notes:?}"
                );
            }
        }
    }
}

/// A plain reduce-only LIMIT or STOP on a paper book of IG reaches the simulator and is noted
/// once per `(venue, kind)`; the same order on a demo, a live and an untold engine is refused as it was.
/// The reduce-only MARKET (a flatten) is in every row and is neither refused nor noted.
#[test]
fn a_paper_books_reduce_only_limit_and_stop_are_sent_and_other_tiers_refuse_them() {
    use vike_model::AccountTier::{Demo, Live, Paper};
    use vike_model::TimeInForce::Gtc;
    let reduce = |venue: &str, kind: &str, n: u32| {
        let mut r = *venue_request(venue, kind, Gtc);
        r.reduce_only = true;
        r.side = -1;
        r.order_client_id =
            vike_order_sessions::test_support::key(&format!("ro-{venue}-{kind}-{n}"));
        r
    };
    for (venue, kind) in [(Venue::Ig, "limit"), (Venue::Ig, "stop")] {
        for tier in [Some(Paper), Some(Demo), Some(Live), None] {
            let mut c = core_of(engine_told(venue, tier), Vec::new(), CoreConfig::default());
            for n in 0..2 {
                c.apply_intent(OrderIntent::Submit(Box::new(reduce(venue.word(), kind, n))), 0);
            }
            let case = format!("{venue}/{kind} on {tier:?}");
            if tier == Some(Paper) {
                assert_eq!(
                    c.hot.engine.client.submissions.len(),
                    2,
                    "{case}: the simulator gets both"
                );
                let notes = paper_notes(&c);
                assert_eq!(notes.len(), 1, "{case}: said once, not per order: {notes:?}");
                assert_eq!(notes[0], confessed(venue.word(), kind), "{case}: {notes:?}");
            } else {
                assert!(c.hot.engine.client.submissions.is_empty(), "{case}: refused, as before");
                let want = reduce_only_refused(kind, venue.word()).error_code();
                assert!(rejections(&mut c).contains(&want), "{case}: {:?}", c.hot.recent);
                assert!(paper_notes(&c).is_empty(), "{case}: nothing was let through");
            }
        }
        // …and the close every row keeps is no confession on any tier.
        for tier in [Some(Paper), Some(Live), None] {
            let mut c = core_of(engine_told(venue, tier), Vec::new(), CoreConfig::default());
            c.apply_intent(OrderIntent::Submit(Box::new(reduce(venue.word(), "market", 0))), 0);
            assert_eq!(c.hot.engine.client.submissions.len(), 1, "{venue}/market on {tier:?}");
            assert!(
                paper_notes(&c).is_empty(),
                "{venue}/market on {tier:?}: a flatten is in the row"
            );
        }
    }
}

/// **THE MATRIX, through the core: every roster venue x every order kind x every tier**, a reduce-only
/// order each. An order reaches the client exactly when the venue's row lets it (the whole row for a
/// demo, a live and an untold engine), or, for an engine told `paper`, when it would pass WITHOUT the
/// flag (every other axis still bites), and the ring confesses exactly the orders a paper book was let
/// through where the row would have refused. The oracle is `vike-venues`' own function called with no
/// tier, which `vike-venues`' matrix test pins to the three measured cases.
#[test]
fn every_venue_row_kind_and_tier_is_judged_through_the_core_as_the_row_says() {
    use vike_model::AccountTier::{Demo, Live, Paper};
    let mut confessed = Vec::new();
    for &venue in vike_model::VENUES {
        for kind in vike_model::OrderType::KNOWN.iter().map(vike_model::OrderType::as_str) {
            let mut req = *venue_request(venue, kind, vike_model::TimeInForce::Gtc);
            req.reduce_only = true;
            req.side = -1;
            let flagless = OrderRequest { reduce_only: false, ..req.clone() };
            let live_row = vike_venues::preflight_order_at(
                &req,
                vike_model::Venue::from_word(venue).unwrap(),
                None,
            );
            let no_flag = vike_venues::preflight_order_at(
                &flagless,
                vike_model::Venue::from_word(venue).unwrap(),
                None,
            );
            for tier in [Some(Paper), Some(Demo), Some(Live), None] {
                let mut c = core_of(
                    engine_told(vike_model::Venue::from_word(venue).expect("a venue word"), tier),
                    Vec::new(),
                    CoreConfig::default(),
                );
                c.apply_intent(OrderIntent::Submit(Box::new(req.clone())), 0);
                let sent = c.hot.engine.client.submissions.len();
                let case = format!("{venue}/{kind} reduce-only on {tier:?}");
                if tier == Some(Paper) {
                    assert_eq!(
                        sent,
                        usize::from(no_flag.is_ok()),
                        "{case}: judged without the flag"
                    );
                    let admitted_past_the_row = sent == 1 && live_row.is_err();
                    assert_eq!(paper_notes(&c).len(), usize::from(admitted_past_the_row), "{case}");
                    if admitted_past_the_row {
                        confessed.push((venue, kind));
                    }
                } else {
                    assert_eq!(sent, usize::from(live_row.is_ok()), "{case}: the whole row");
                    assert!(paper_notes(&c).is_empty(), "{case}: only a paper book confesses");
                }
            }
        }
    }
    confessed.sort();
    // bybit's stop-limit and take-profit: placed and modified on the demo host, never placed reduce-only, so its
    // row leaves them out of the reduce-only kinds (the `BYBIT` row's doc); dukascopy's stop-limit and if-touched
    // ENTRY orders, which the venue never holds reduce-only (`vike-venues`' twin pin counts them too).
    assert_eq!(
        confessed,
        [
            ("bybit", "stop_limit"),
            ("bybit", "take_profit"),
            ("dukascopy", "stop_limit"),
            ("dukascopy", "take_profit"),
            ("ig", "limit"),
            ("ig", "stop")
        ],
        "the (venue, kind) pairs a paper book is let through where the row refuses"
    );
}

/// The batch arm's own preflight (`lower_submit_batch`, when every leg resolves engine 0) carries the tier
/// too: on a paper book of IG a reduce-only limit leg rides along with the market leg and is noted; on a
/// demo book the same leg is refused and only the market leg is sent.
#[test]
fn an_all_primary_batch_on_a_paper_book_sends_the_reduce_only_leg_and_notes_it() {
    use vike_model::AccountTier::{Demo, Paper};
    use vike_model::TimeInForce::Gtc;
    for (tier, sent) in [(Paper, 2usize), (Demo, 1)] {
        let mut c = core_of(engine_told(Venue::Ig, Some(tier)), Vec::new(), CoreConfig::default());
        assert_eq!(
            c.route_of_venue(EngineRoute::Payload, Venue::Ig),
            Some(0),
            "precondition: engine 0"
        );
        let market = *venue_request("ig", "market", Gtc);
        let mut leg = *venue_request("ig", "limit", Gtc);
        leg.reduce_only = true;
        c.apply_intent(OrderIntent::SubmitBatch(vec![market, leg]), 0);
        assert_eq!(c.hot.engine.client.submissions.len(), sent, "{tier:?}");
        assert_eq!(
            paper_notes(&c).len(),
            usize::from(tier == Paper),
            "{tier:?}: {:?}",
            c.hot.recent
        );
    }
}

/// One of every verb on polymarket (whose row holds no stop), each carrying a STOP that is not reduce-only wherever
/// it carries an order (a bracket's stop-loss is its own, reduce-only).
fn every_verb_with_a_stop() -> Vec<OrderIntent> {
    let tif = vike_model::TimeInForce::Gtc;
    let stop = || OrderRequest {
        venue: Venue::Polymarket,
        symbol: "X".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(0.6),
        ..Default::default()
    };
    let leg = |order_type, price: Option<f64>, trigger_price: Option<f64>, other| {
        vike_model::OrderListLeg {
            side: 1,
            qty: 1.0,
            order_type,
            price,
            trigger_price,
            trail: None,
            reduce_only: false,
            time_in_force: tif,
            parent: None,
            contingency: Some(vike_model::ContingencyType::Oco),
            linked: vec![other],
            order_client_id: None,
        }
    };
    vec![
        OrderIntent::Submit(Box::new(stop())),
        OrderIntent::SubmitBatch(vec![stop()]),
        OrderIntent::Cancel(key("p1")),
        OrderIntent::CancelBatch(vec![key("p1")]),
        OrderIntent::Modify {
            order_client_id: key("p1"),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        },
        OrderIntent::Confirm(key("p1")),
        OrderIntent::MassCancel { venue: Some(Venue::Polymarket), symbol: None, account: None },
        OrderIntent::Flatten { venue: Venue::Polymarket, symbol: "X".into(), account: None },
        OrderIntent::MarketExit { venue: Some(Venue::Polymarket), account: None },
        OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: Venue::Polymarket,
            symbol: "X".into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(0.5),
            stop_loss: 0.4,
            take_profit: 0.6,
            account: None,
            order_client_id: None,
        })),
        OrderIntent::ArmConditional(vike_model::ConditionalIntent {
            venue: Venue::Polymarket,
            symbol: "X".into(),
            side: -1,
            qty: 1.0,
            price: Some(0.4),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        OrderIntent::DisarmConditional { arm_id: key("p1") },
        OrderIntent::Combo(Box::new(vike_model::OrderCombo {
            venue: Venue::Polymarket,
            side: 1,
            qty: 1.0,
            legs: vec![
                vike_model::OrderComboLeg { symbol: "A".into(), ratio: 1, limit: None },
                vike_model::OrderComboLeg { symbol: "B".into(), ratio: -1, limit: None },
            ],
            net_limit: Some(0.01),
            time_in_force: tif,
            account: None,
            order_client_id: None,
        })),
        OrderIntent::OrderList(Box::new(vike_model::OrderList {
            venue: Venue::Polymarket,
            symbol: "X".into(),
            legs: vec![
                leg(vike_model::OrderType::Limit, Some(0.7), None, 1),
                leg(vike_model::OrderType::Stop, None, Some(0.3), 0),
            ],
            account: None,
        })),
        OrderIntent::Exercise(Box::new(vike_model::ExerciseSpec {
            venue: Venue::Polymarket,
            symbol: "X-OPT".into(),
            qty: 1.0,
            account: None,
        })),
        OrderIntent::Rebalance(Box::new(vike_model::RebalanceRequest {
            label: "basket".into(),
            legs: vec![vike_model::RebalanceLeg { leg: "X".into(), weight: 0.5 }],
            options: vike_model::RebalanceOptions::default(),
            id: None,
        })),
    ]
}

/// **THE PREFLIGHT TABLE, WALKED** (`OrderIntent::preflight_form`): every verb goes to a fresh polymarket core, and the
/// row's refusal of the stop it carries (`TRIGGER_UNSUPPORTED`, a bracket's or a list's WHOLE, `REDUCE_ONLY_UNSUPPORTED`
/// on a bracket's stop-loss) is said for exactly the verbs the table judges an order by the row (`Order`, `EachLeg`,
/// `Group`). An arm is judged at its fire, a combo and an exercise by their own rows, and nothing else sends an order.
#[test]
fn the_capability_refusal_fires_for_exactly_the_verbs_its_table_preflights() {
    use vike_model::OrderIntentPreflight as P;
    let walk = every_verb_with_a_stop();
    crate::runtime::test_support::assert_every_order_verb_once(&walk);
    let mut failures = Vec::new();
    for intent in walk {
        let form = intent.preflight_form();
        let expected = matches!(form, P::Order | P::EachLeg | P::Group);
        let verb = format!("{intent:?}");
        let mut c = held_core(Venue::Polymarket, 0.0, false);
        c.apply_intent(intent, 1);
        let row = [
            crate::runtime::test_support::word_id(
                vike_venues::venue_caps::PreflightDenyId::Trigger.word(),
            ),
            crate::runtime::test_support::word_id(
                vike_venues::venue_caps::PreflightDenyId::ReduceOnly.word(),
            ),
        ];
        let said = rejections(&mut c).iter().any(|r| row.contains(&r.id));
        if said != expected || (expected && !c.hot.engine.client.submissions.is_empty()) {
            failures.push(format!(
                "{verb}: {form:?}, said {said}, sent {}; ring {:?}",
                c.hot.engine.client.submissions.len(),
                c.hot.recent
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
