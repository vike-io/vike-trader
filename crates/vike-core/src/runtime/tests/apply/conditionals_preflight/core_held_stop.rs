//! Which reduce-only stops the core holds where the venue's row refuses them, and which it refuses.

use super::*;
use vike_order_sessions::OrderSessions;

// ── the operator's CORE-HELD reduce-only STOP, on a venue with no native stop ───────────────

/// **THE ARM.** A `--type stop --reduce-only` submit on polymarket (whose row declares no stop, and never
/// will: a CLOB of limit orders; deribit's gained one with its native stops) used to
/// terminate as `TRIGGER_UNSUPPORTED`; it is now ARMED in the core's book, with nothing minted,
/// registered or sent, the flag and the engine on the arm's side record, and the tick lane on for it
/// although the profile's `guards.conditionals_on_ticks` is OFF. The note says, in the operator's
/// words, that the node holds it and that an outage is no protection.
#[test]
fn a_reduce_only_stop_on_a_venue_with_no_native_stop_is_held_by_the_core_not_refused() {
    let mut c = held_core(Venue::Polymarket, 2.0, false);
    assert!(
        c.rare & RARE_TICK_CONDITIONALS == 0,
        "precondition: the knob is off and nothing rests"
    );
    let sequence_before = c.hot.order_client_id_gen.state().1;

    let order_client_ids = c.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, true), 7);

    assert!(
        order_client_ids.is_empty(),
        "nothing was submitted: the arm id is in the note, not an order client id"
    );
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    assert!(
        c.hot.engine.registry.is_empty(),
        "no order was registered, so none was rejected either"
    );
    assert_eq!(
        c.hot.order_client_id_gen.state().1,
        sequence_before,
        "validate-then-mint: no order client id was burned"
    );
    assert_eq!(armed_count(&c), 1);
    let armed = c.cold.emulated.cond_engine.values().next().expect("the arm's side record");
    assert!(armed.reduce_only && armed.engine == 0 && armed.mount.is_none(), "{armed:?}");
    assert!(
        c.rare & RARE_TICK_CONDITIONALS != 0,
        "a stop checked per closed bar is no protection: the tick lane is on"
    );
    let arm = format!("{}a0", c.hot.order_client_id_gen.state().0);
    let (crosses, market) =
        (NoteCoreHeldStopTerm::Crosses { trigger: 95.0 }, NoteCoreHeldStopTerm::SendsMarket);
    let stop = vike_model::OrderType::Stop;
    let armed = armed_note(&arm, (Venue::Polymarket, 2.0, 2.0), stop, crosses, market);
    assert_eq!(last_said(&c), Some(armed.error_code()), "told, by its id: {:?}", c.hot.recent);
}

/// **A stop that is not THIS verb keeps the refusal it always had**: not reduce-only (a breakout
/// ENTRY nobody asked to hold unattended), and reduce-only with no trigger price.
#[test]
fn a_stop_that_is_not_a_reduce_only_stop_with_a_trigger_stays_refused() {
    let mut c = held_core(Venue::Polymarket, 2.0, false);
    let entry = c.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, false), 0);
    let no_trigger = OrderRequest {
        order_client_id: key("no-trigger"),
        venue: vike_model::Venue::Polymarket,
        symbol: "X".into(),
        side: -1,
        qty: 2.0,
        order_type: vike_model::OrderType::Stop,
        reduce_only: true,
        ..Default::default()
    };
    let bare = c.apply_intent(OrderIntent::Submit(Box::new(no_trigger)), 0);

    assert_eq!(entry.len() + bare.len(), 2, "both refusals still NAME their order");
    assert_eq!(armed_count(&c), 0, "neither was armed");
    assert!(c.hot.engine.client.submissions.is_empty());
    for order_client_id in entry.iter().chain(&bare) {
        let mo = c
            .hot
            .engine
            .registry
            .get(&vike_order_sessions::test_support::key(order_client_id.as_str()))
            .expect("registered for the FSM to advance");
        assert_eq!(mo.status, vike_model::OrderStatus::Rejected, "{order_client_id} terminal");
    }
    let rejected = rejections(&mut c);
    assert!(rejected.contains(&trigger_refused("stop", "polymarket")), "{rejected:?}");
}

/// **THE CAP IS THE ARM'S OWN ACCOUNT'S POSITION, never the venue's default account's.** Two accounts
/// of polymarket: the default holds +3, ALT holds +1. A stop naming no account is refused as ambiguous
/// (the rule every risk-increasing verb has), one naming ALT is armed onto ALT's engine, and its fire
/// is a market for ALT's 1 on ALT's client, with nothing sent to the default account.
#[test]
fn a_labelled_accounts_core_held_stop_is_capped_against_that_accounts_position() {
    let mut alt = engine_on(Venue::Polymarket, "X", RecordingClient::<OrderSessions>::default());
    alt.route_key = vike_execution::testing::account_key("polymarket#ALT");
    let mut c = core_of(
        engine_on(Venue::Polymarket, "X", RecordingClient::<OrderSessions>::default()),
        vec![(1_000.0, alt)],
        CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() },
    );
    let long =
        |size| vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() };
    let key = || {
        (
            vike_model::InstrumentKey::new(vike_model::Venue::Polymarket, "X"),
            vike_model::events::PositionSide::Both,
        )
    };
    c.hot.engine.account.positions.insert(key(), long(3.0));
    c.hot.extra_engines[0].1.account.positions.insert(key(), long(1.0));

    c.apply_intent(stop_submit("polymarket", -1, 5.0, 95.0, true), 0);
    assert_eq!(armed_count(&c), 0, "no account named on a two-account venue: refused as ambiguous");

    let mut req = stop_request("polymarket", -1, 5.0, 95.0, true);
    req.account =
        Some(vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("label"));
    c.apply_intent(OrderIntent::Submit(Box::new(req)), 1);
    assert_eq!(
        c.cold.emulated.cond_engine.values().map(|a| (a.engine, a.reduce_only)).collect::<Vec<_>>(),
        [(1, true)]
    );

    c.fire_conditionals_at_price("polymarket", "X", 94.0, 2);

    let sent = &c.hot.extra_engines[0].1.client.submissions;
    assert_eq!(
        (sent.len(), sent[0].qty, sent[0].reduce_only),
        (1, 1.0, true),
        "ALT's 1, not 3 or 5"
    );
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reached the default account");
}

/// **A STOPPED ACCOUNT IS NOT ARMED ONTO** (decision 0169): the submit tail refuses everything sent to
/// it as `ACCOUNT_NOT_RUNNING`, and a stop that was held instead would wait there for a fire the tail
/// would then refuse. The stop falls through to that refusal.
#[test]
fn a_stopped_accounts_reduce_only_stop_is_refused_not_armed() {
    let mut c = held_core(Venue::Polymarket, 2.0, false);
    c.cold.retired_engines.with(&mut c.rare, |v| v.push(0));

    let order_client_ids = c.apply_intent(stop_submit("polymarket", -1, 2.0, 95.0, true), 0);

    assert_eq!(order_client_ids.len(), 1, "the refusal names its order");
    assert_eq!(armed_count(&c), 0, "nothing armed onto a stopped account");
    let stopped =
        crate::runtime::refusals::RefusalCoreOrder::AccountStopped { account: c.account_key(0) };
    assert!(
        rejections(&mut c).contains(&stopped.error_code()),
        "ACCOUNT_NOT_RUNNING: {:?}",
        c.hot.recent
    );
}

/// **THE CAPABILITY MAP ALONE DECIDES, per venue.** Every roster venue takes a reduce-only stop; the
/// ones whose row takes it (the preflight passes it: `stop` is a kind AND a reduce-only kind) hand it
/// to their native path (nothing armed), the ones whose row refuses it (no `stop` kind, or a `stop`
/// that is an entry kind only: IG) hold it in the core (nothing registered). No venue is named here,
/// so a venue that gains a native stop leaves this path with no edit, and one that has none takes it
/// with no edit.
#[test]
fn the_capability_map_alone_decides_which_venues_take_the_core_held_path() {
    let mut held = Vec::new();
    for &venue in vike_model::VENUES {
        let native =
            vike_venues::preflight_order(&stop_request(venue, -1, 2.0, 95.0, true)).is_ok();
        let mut c =
            held_core(vike_model::Venue::from_word(venue).expect("a venue word"), 2.0, false);
        c.apply_intent(stop_submit(venue, -1, 2.0, 95.0, true), 0);
        if native {
            assert_eq!(armed_count(&c), 0, "{venue} has a native stop: it must never be core-held");
            assert!(
                !c.hot.engine.registry.is_empty() || !c.hot.engine.client.submissions.is_empty(),
                "{venue}: the order went down its own path"
            );
        } else {
            assert_eq!(armed_count(&c), 1, "{venue} has no native stop: the core holds it");
            assert!(c.hot.engine.registry.is_empty(), "{venue}: nothing was minted or rejected");
            held.push(venue);
        }
    }
    assert!(!held.is_empty(), "vacuous unless some roster venue declares no stop");
}

/// **EVERY ROSTER VENUE x EVERY ORDER KIND x REDUCE-ONLY OR NOT, against the one decision**: the core
/// holds an order exactly when it is a reduce-only trigger kind (a stop, a stop-limit, a take-profit, a
/// trailing stop, a trailing-limit) its venue's row refuses and whose fire the row takes, and every other
/// order is judged as it always was (refused in the preflight's own words, or sent down the venue's path).
/// The set that is held today is PINNED by name, on purpose: a row change that adds or retires a venue
/// or a kind here must be read, not slip through (the production code names none). `ig` is the row that
/// takes a stop as an ENTRY kind and not as a reduce-only one (`reduce_only_kinds: ["market"]`), so of its
/// held kinds only the two whose fire is a market are held; `polymarket` has no trigger kind at all.
#[test]
fn only_a_reduce_only_stop_the_row_refuses_is_held_and_every_other_order_is_judged_as_before() {
    let mut held = Vec::new();
    let kinds =
        ["market", "limit", "stop", "stop_limit", "take_profit", "trailing", "trailing_limit"];
    for &venue in vike_model::VENUES {
        for kind in kinds {
            for reduce_only in [false, true] {
                let mut req = *venue_request(venue, kind, vike_model::TimeInForce::Gtc);
                req.reduce_only = reduce_only;
                req.trigger_price =
                    matches!(kind, "stop" | "stop_limit" | "take_profit").then_some(95.0);
                if req.order_type.is_trailing() {
                    // a trailing kind states no price; its trail, and a trailing-limit's offset
                    req.price = None;
                    req.trail = Some(5.0);
                    req.limit_offset = (kind == "trailing_limit").then_some(1.0);
                }
                let verdict = vike_venues::preflight_order(&req);
                let order_client_id = req.order_client_id;
                let what = format!("{venue} {kind} reduce_only={reduce_only}");

                // a mark, so a trailing arm can seed its extreme
                let mut c = held_core(
                    vike_model::Venue::from_word(venue).expect("a venue word"),
                    0.0,
                    false,
                );
                c.hot.engine.account.set_mark_from(
                    c.hot.engine.venue,
                    "X",
                    100.0,
                    MarkSource::VenueMark,
                    0,
                );
                c.apply_intent(OrderIntent::Submit(Box::new(req)), 0);

                let was_held = armed_count(&c) == 1;
                assert!(armed_count(&c) <= 1, "{what}");
                assert!(
                    !was_held || (reduce_only && verdict.is_err()),
                    "{what}: refused reduce-only"
                );
                if was_held {
                    assert!(c.hot.engine.registry.is_empty(), "{what}: held, nothing registered");
                    held.push((venue, kind));
                } else if let Err(deny) = verdict {
                    let mo = c
                        .hot
                        .engine
                        .registry
                        .get(&order_client_id)
                        .expect("refused in words, registered");
                    assert_eq!(mo.status, vike_model::OrderStatus::Rejected, "{what}");
                    assert!(
                        rejections(&mut c).contains(&deny.error_code()),
                        "{what}: the preflight's own refusal: {:?}",
                        c.hot.recent
                    );
                } else {
                    assert!(
                        !c.hot.engine.registry.is_empty()
                            || !c.hot.engine.client.submissions.is_empty(),
                        "{what}: it went down its own path"
                    );
                }
            }
        }
    }
    held.sort_unstable();
    // Every reduce-only trigger kind a row refuses is held, BUT on ig a kind whose fire is a reduce-only
    // LIMIT (a stop-limit, a limit-if-touched take-profit, a trailing-limit): ig's row places no
    // reduce-only limit, so those keep their refusal at accept (decision 0219's shape).
    assert_eq!(
        held,
        [
            ("alpaca", "take_profit"),
            ("alpaca", "trailing"),
            ("alpaca", "trailing_limit"),
            ("aster", "stop_limit"),
            ("aster", "take_profit"),
            ("aster", "trailing"),
            ("aster", "trailing_limit"),
            ("binance", "trailing"),
            ("binance", "trailing_limit"),
            ("bybit", "stop_limit"),
            ("bybit", "take_profit"),
            ("bybit", "trailing"),
            ("bybit", "trailing_limit"),
            ("ctrader", "take_profit"),
            ("ctrader", "trailing"),
            ("ctrader", "trailing_limit"),
            ("deribit", "trailing_limit"),
            ("dukascopy", "stop_limit"),
            ("dukascopy", "take_profit"),
            ("dukascopy", "trailing"),
            ("dukascopy", "trailing_limit"),
            ("fxcm", "stop_limit"),
            ("fxcm", "take_profit"),
            ("fxcm", "trailing"),
            ("fxcm", "trailing_limit"),
            ("hyperliquid", "trailing"),
            ("hyperliquid", "trailing_limit"),
            ("ibkr", "take_profit"),
            ("ibkr", "trailing"),
            ("ibkr", "trailing_limit"),
            ("ig", "stop"),
            ("ig", "trailing"),
            ("oanda", "stop_limit"),
            ("oanda", "trailing"),
            ("oanda", "trailing_limit"),
            ("okx", "trailing_limit"),
            ("polymarket", "stop"),
            ("polymarket", "stop_limit"),
            ("polymarket", "take_profit"),
            ("polymarket", "trailing"),
            ("polymarket", "trailing_limit"),
        ]
    );
}

/// **THE ATTRIBUTES WAVE'S FORMS x EVERY ROSTER VENUE x REDUCE-ONLY OR NOT** (decision 0267, question 3): a
/// trailing take-profit (with and without its offset), a percent trailing stop and trailing-limit, and an
/// adjustable stop and stop-limit. The core holds one exactly when it is reduce-only, its row refuses its
/// kind, its percent (`percent_trail_kinds`) or `adjust`, and the row takes its fire; every other one is
/// refused in the preflight's own words or sent down the venue's path. Pinned by name: the forms a row
/// takes (`opened`, A6's flips behind their smokes) go down the venue's path, reduce-only or not; every
/// other reduce-only form is held, BUT on ig the three whose fire is a reduce-only LIMIT (an offset
/// take-profit, a trailing-limit, an adjustment of a stop-limit). A row that opens one of these moves it
/// from the held set to `opened` and must be read here.
#[test]
fn the_attribute_waves_forms_are_held_exactly_where_the_row_refuses_them() {
    use vike_model::{OrderStopAdjust, OrderStopAdjustTo, OrderType};
    let forms: [(&str, OrderType); 6] = [
        ("ttp", OrderType::TrailingTakeProfit),
        ("ttp_offset", OrderType::TrailingTakeProfit),
        ("trailing_pct", OrderType::Trailing),
        ("trailing_limit_pct", OrderType::TrailingLimit),
        ("stop_adjust", OrderType::Stop),
        ("stop_limit_adjust", OrderType::StopLimit),
    ];
    // the forms a row takes natively, each behind its own smoke, sorted
    let opened: &[(&str, &str)] = &[
        ("binance", "trailing_pct"),
        ("ibkr", "stop_adjust"),
        ("ibkr", "stop_limit_adjust"),
        ("ibkr", "trailing_pct"),
        ("ibkr", "ttp"),
        // the row cannot tell `TRAIL LIT` (an offset) from `TRAIL MIT`: the bridge's to refuse
        ("ibkr", "ttp_offset"),
        ("okx", "trailing_pct"),
    ];
    let mut held = Vec::new();
    let mut sent = Vec::new();
    for &venue in vike_model::VENUES {
        for (form, kind) in &forms {
            for reduce_only in [false, true] {
                let mut req = *venue_request(venue, kind.as_str(), vike_model::TimeInForce::Gtc);
                req.reduce_only = reduce_only;
                (req.price, req.trigger_price) = (None, None);
                match *form {
                    "ttp" => req.trail = Some(5.0),
                    "ttp_offset" => (req.trail, req.limit_offset) = (Some(5.0), Some(1.0)),
                    "trailing_pct" => req.trail_percent = Some(5.0),
                    "trailing_limit_pct" => {
                        (req.trail_percent, req.limit_offset) = (Some(5.0), Some(1.0));
                    }
                    "stop_adjust" => {
                        req.trigger_price = Some(95.0);
                        req.adjust = Some(OrderStopAdjust {
                            at: 90.0,
                            to: OrderStopAdjustTo::Stop { stop: 93.0 },
                        });
                    }
                    _ => {
                        (req.trigger_price, req.price) = (Some(95.0), Some(96.0));
                        let to = OrderStopAdjustTo::StopLimit { stop: 93.0, limit: 94.0 };
                        req.adjust = Some(OrderStopAdjust { at: 90.0, to });
                    }
                }
                let verdict = vike_venues::preflight_order(&req);
                let order_client_id = req.order_client_id;
                let what = format!("{venue} {form} reduce_only={reduce_only}");
                let mut c = held_core(
                    vike_model::Venue::from_word(venue).expect("a venue word"),
                    0.0,
                    false,
                );
                c.hot.engine.account.set_mark_from(
                    c.hot.engine.venue,
                    "X",
                    100.0,
                    MarkSource::VenueMark,
                    0,
                );
                c.apply_intent(OrderIntent::Submit(Box::new(req)), 0);

                let was_held = armed_count(&c) == 1;
                assert!(
                    !was_held || (reduce_only && verdict.is_err()),
                    "{what}: refused reduce-only"
                );
                if was_held {
                    assert!(c.hot.engine.registry.is_empty(), "{what}: held, nothing registered");
                    held.push((venue, *form));
                } else if let Err(deny) = verdict {
                    let mo = c
                        .hot
                        .engine
                        .registry
                        .get(&order_client_id)
                        .expect("refused in words, registered");
                    assert_eq!(mo.status, vike_model::OrderStatus::Rejected, "{what}");
                    assert!(
                        rejections(&mut c).contains(&deny.error_code()),
                        "{what}: the preflight's own refusal: {:?}",
                        c.hot.recent
                    );
                } else {
                    assert!(
                        !c.hot.engine.registry.is_empty()
                            || !c.hot.engine.client.submissions.is_empty(),
                        "{what}: it went down its own path"
                    );
                    sent.push((venue, *form));
                }
            }
        }
    }
    sent.sort_unstable();
    sent.dedup();
    assert_eq!(sent, opened, "the forms a row takes, both reduce-only and not");
    let ig_limit_fires =
        [("ig", "stop_limit_adjust"), ("ig", "trailing_limit_pct"), ("ig", "ttp_offset")];
    let mut want: Vec<(&str, &str)> = vike_model::VENUES
        .iter()
        .flat_map(|&v| forms.iter().map(move |(f, _)| (v, *f)))
        .filter(|p| !ig_limit_fires.contains(p) && !opened.contains(p))
        .collect();
    want.sort_unstable();
    held.sort_unstable();
    assert_eq!(held, want);
}

/// **IG: AN OPERATOR'S REDUCE-ONLY STOP IS HELD BY THE CORE AND FIRES AS A CAPPED REDUCE-ONLY MARKET.**
/// IG's row takes `stop` as an ENTRY kind but lists `reduce_only_kinds: ["market"]` (its close endpoint
/// rests nothing), so the stop used to end `REDUCE_ONLY_UNSUPPORTED: kind=stop venue=ig` with no stop-loss
/// at all. Now it is armed (nothing minted, registered or sent, the tick lane on although the profile's
/// knob is off) with a note that says the node holds it and an outage is no protection; a price on the
/// safe side fires nothing; the crossing one sends the position (2), not the armed size (5), as a
/// reduce-only MARKET: the one reduce-only kind IG's close route places.
#[test]
fn an_igs_reduce_only_stop_is_held_by_the_core_and_fires_as_a_capped_reduce_only_market() {
    let mut c = held_core(Venue::Ig, 2.0, false);
    assert!(
        c.rare & RARE_TICK_CONDITIONALS == 0,
        "precondition: the knob is off and nothing rests"
    );
    let sequence_before = c.hot.order_client_id_gen.state().1;

    let order_client_ids = c.apply_intent(stop_submit("ig", -1, 5.0, 95.0, true), 7);

    assert!(
        order_client_ids.is_empty(),
        "nothing was submitted: the arm id is in the note, not an order client id"
    );
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    assert!(
        c.hot.engine.registry.is_empty(),
        "no order was registered, so none was rejected either"
    );
    assert_eq!(
        c.hot.order_client_id_gen.state().1,
        sequence_before,
        "validate-then-mint: no order client id was burned"
    );
    assert_eq!(armed_count(&c), 1);
    assert!(
        c.rare & RARE_TICK_CONDITIONALS != 0,
        "a stop checked per closed bar is no protection: the lane is on"
    );
    let arm = format!("{}a0", c.hot.order_client_id_gen.state().0);
    let (crosses, market) =
        (NoteCoreHeldStopTerm::Crosses { trigger: 95.0 }, NoteCoreHeldStopTerm::SendsMarket);
    let stop = vike_model::OrderType::Stop;
    let armed = armed_note(&arm, (Venue::Ig, 5.0, 2.0), stop, crosses, market);
    assert_eq!(last_said(&c), Some(armed.error_code()), "ig holds no stop: {:?}", c.hot.recent);
    let reduce_only = crate::runtime::test_support::word_id(
        vike_venues::venue_caps::PreflightDenyId::ReduceOnly.word(),
    );
    assert!(!rejections(&mut c).iter().any(|r| r.id == reduce_only), "{:?}", c.hot.recent);

    c.fire_conditionals_at_price("ig", "X", 96.0, 8);
    assert!(c.hot.engine.client.submissions.is_empty(), "the safe side of the stop fires nothing");

    c.fire_conditionals_at_price("ig", "X", 94.0, 9);

    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "one close: {sent:?}");
    assert_eq!(
        (sent[0].side, sent[0].qty, sent[0].reduce_only, &sent[0].order_type),
        (-1, 2.0, true, &vike_model::OrderType::Market),
        "the position, not the armed 5; a reduce-only MARKET, the one kind IG's close route takes"
    );
    assert!(
        c.cold.emulated.cond_engine.is_empty() && c.rare & RARE_TICK_CONDITIONALS == 0,
        "spent, and the lane is off again"
    );
}

/// **ON IG ONLY THE REDUCE-ONLY STOP WITH A TRIGGER IS HELD**: an ENTRY stop (not reduce-only) is a working
/// order and goes down the venue's path as it always did; a reduce-only LIMIT, and a reduce-only stop with
/// no trigger price, keep the preflight's refusal in words. Nothing is armed for any of the three.
#[test]
fn on_ig_an_entry_stop_a_reduce_only_limit_and_a_triggerless_stop_keep_their_way() {
    let mut c = held_core(Venue::Ig, 2.0, false);

    c.apply_intent(stop_submit("ig", 1, 2.0, 105.0, false), 0);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "the entry stop is a working order, sent");
    assert_eq!(c.hot.engine.client.submissions[0].order_type, vike_model::OrderType::Stop);
    assert!(!c.hot.engine.client.submissions[0].reduce_only);

    let limit = OrderRequest {
        order_client_id: key("ig-ro-limit"),
        venue: vike_model::Venue::Ig,
        symbol: "X".into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(99.0),
        reduce_only: true,
        ..Default::default()
    };
    let triggerless = OrderRequest {
        order_client_id: key("ig-ro-stop"),
        order_type: vike_model::OrderType::Stop,
        price: None,
        ..limit.clone()
    };
    for (req, deny) in [
        (limit, reduce_only_refused("limit", "ig")),
        (triggerless, reduce_only_refused("stop", "ig")),
    ] {
        let order_client_id = req.order_client_id;
        c.apply_intent(OrderIntent::Submit(Box::new(req)), 1);
        let mo = c.hot.engine.registry.get(&order_client_id).expect("refused in words, registered");
        assert_eq!(mo.status, vike_model::OrderStatus::Rejected, "{order_client_id:?}");
        let rejected = rejections(&mut c);
        assert!(rejected.contains(&deny.error_code()), "{order_client_id:?}: {rejected:?}");
    }
    assert_eq!(armed_count(&c), 0, "none of the three was armed");
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "only the entry stop reached the venue");
}

/// **A REDUCE-ONLY STOP-LIMIT, LIMIT-IF-TOUCHED OR TRAILING-LIMIT THE ROW REFUSES IS HELD AND FIRES A
/// LIMIT**, capped to the position and `reduce_only`, never a market (wave 3, decision 0199's shape). On
/// polymarket, whose row has none of the three and takes a reduce-only limit: the arm is held (nothing
/// minted or sent, the note names the limit it sends), a price on the safe side fires nothing, and the
/// crossing one sends the position (2), not the armed 5, as a reduce-only LIMIT at the arm's limit.
#[test]
fn a_held_stop_limit_take_profit_or_trailing_limit_fires_a_capped_reduce_only_limit() {
    use vike_model::OrderType;
    // (kind, price, trigger, trail, offset, the safe tick, the crossing tick, the limit sent)
    let cases = [
        (OrderType::StopLimit, Some(94.0), Some(95.0), None, None, 96.0, 94.5, 94.0),
        (OrderType::TakeProfit, Some(104.5), Some(105.0), None, None, 104.0, 105.5, 104.5),
        (OrderType::TrailingLimit, None, None, Some(5.0), Some(1.0), 99.0, 94.0, 94.0),
    ];
    for (kind, price, trigger, trail, offset, safe, cross, limit) in cases {
        let mut c = held_core(Venue::Polymarket, 2.0, false);
        c.hot.engine.account.set_mark_from(
            vike_model::Venue::Polymarket,
            "X",
            100.0,
            MarkSource::VenueMark,
            0,
        );
        let mut req = stop_request("polymarket", -1, 5.0, 0.0, true);
        (req.order_type, req.price, req.trigger_price) = (kind.clone(), price, trigger);
        (req.trail, req.limit_offset) = (trail, offset);
        let sequence_before = c.hot.order_client_id_gen.state().1;

        assert!(c.apply_intent(OrderIntent::Submit(Box::new(req)), 7).is_empty(), "{kind}");
        assert_eq!(armed_count(&c), 1, "{kind}: held");
        assert!(
            c.hot.engine.registry.is_empty() && c.hot.engine.client.submissions.is_empty(),
            "{kind}"
        );
        assert_eq!(
            c.hot.order_client_id_gen.state().1,
            sequence_before,
            "{kind}: no order client id was burned"
        );
        let when = match trigger {
            Some(trigger) if kind == OrderType::TakeProfit => {
                NoteCoreHeldStopTerm::Touches { trigger }
            }
            Some(trigger) => NoteCoreHeldStopTerm::Crosses { trigger },
            None => {
                let trail = trail.expect("a trailing kind");
                NoteCoreHeldStopTerm::ComesBack {
                    distance: Box::new(NoteCoreHeldStopTerm::Trail { trail }),
                }
            }
        };
        let sends = match offset {
            Some(offset) => NoteCoreHeldStopTerm::SendsLimitOffset { offset },
            None => NoteCoreHeldStopTerm::SendsLimit { limit },
        };
        let arm = format!("{}a0", c.hot.order_client_id_gen.state().0);
        let armed = armed_note(&arm, (Venue::Polymarket, 5.0, 2.0), kind.clone(), when, sends);
        assert_eq!(last_said(&c), Some(armed.error_code()), "{kind}: a limit: {:?}", c.hot.recent);

        c.fire_conditionals_at_price("polymarket", "X", safe, 8);
        assert!(c.hot.engine.client.submissions.is_empty(), "{kind}: the safe side fires nothing");
        c.fire_conditionals_at_price("polymarket", "X", cross, 9);

        let sent = &c.hot.engine.client.submissions;
        assert_eq!(sent.len(), 1, "{kind}: one close: {sent:?}");
        assert_eq!(
            (sent[0].side, sent[0].qty, sent[0].reduce_only, &sent[0].order_type, sent[0].price),
            (-1, 2.0, true, &OrderType::Limit, Some(limit)),
            "{kind}: the position, as a reduce-only LIMIT"
        );
        assert!(
            c.cold.emulated.cond_engine.is_empty() && c.rare & RARE_TICK_CONDITIONALS == 0,
            "{kind}: spent"
        );
    }
}

/// **ON IG A REDUCE-ONLY KIND WHOSE FIRE IS A LIMIT KEEPS ITS REFUSAL** (ig's row places no reduce-only
/// limit, so the core could not send what the arm would fire): refused at accept in the row's words,
/// nothing armed. A reduce-only TRAILING stop, whose fire is a market, is held.
#[test]
fn on_ig_a_reduce_only_kind_that_fires_a_limit_is_refused_and_a_trailing_stop_is_held() {
    use vike_model::OrderType;
    let mut c = held_core(Venue::Ig, 2.0, false);
    c.hot.engine.account.set_mark_from(vike_model::Venue::Ig, "X", 100.0, MarkSource::VenueMark, 0);
    let mut stop_limit = stop_request("ig", -1, 1.0, 95.0, true);
    (stop_limit.order_client_id, stop_limit.order_type, stop_limit.price) =
        (key("ig-ro-sl"), OrderType::StopLimit, Some(94.0));
    c.apply_intent(OrderIntent::Submit(Box::new(stop_limit)), 1);
    let mo = c.hot.engine.registry.get(&key("ig-ro-sl")).expect("refused in words, registered");
    assert_eq!(mo.status, vike_model::OrderStatus::Rejected);
    assert!(
        rejections(&mut c).contains(&trigger_refused("stop_limit", "ig")),
        "{:?}",
        c.hot.recent
    );
    assert_eq!(armed_count(&c), 0);

    let mut tr = stop_request("ig", -1, 1.0, 0.0, true);
    (tr.order_type, tr.trigger_price, tr.trail) = (OrderType::Trailing, None, Some(5.0));
    c.apply_intent(OrderIntent::Submit(Box::new(tr)), 2);
    assert_eq!(armed_count(&c), 1, "the trailing stop is held: {:?}", c.hot.recent);
    c.fire_conditionals_at_price("ig", "X", 94.0, 3);
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        (sent[0].qty, sent[0].reduce_only, &sent[0].order_type),
        (1.0, true, &OrderType::Market)
    );
}

/// **A held trailing exit whose mark is already past its activation trails at once, from that mark, and exits where
/// the simulator does** (backtest = live). The simulator's `seed_trailing` and the paper book's submit activate such
/// an order at the submit; the core's arm takes the same rule from the side's mark, and one short of its level waits.
/// The bars are `crates/vike-simulator/tests/laws/trailing_activation.rs`'s
/// `a_mark_already_past_the_level_activates_at_the_submit_from_that_mark`, run through the simulator here: a close at
/// 112, past the sell's level 110, then a bar that never comes back to 110 but falls through the stop at 107.
#[test]
fn a_held_trailing_exit_whose_mark_is_past_its_level_trails_from_it_as_the_simulator_does() {
    use vike_marketdata::Bar;
    use vike_model::{Fill, OrderType, Strategy};
    use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

    let bars = [
        Bar::ohlcv(1_000, 100.0, 100.0, 100.0, 100.0, 100.0),
        Bar::ohlcv(2_000, 100.0, 112.0, 100.0, 112.0, 100.0),
        Bar::ohlcv(3_000, 109.0, 109.0, 100.0, 101.0, 100.0),
    ];
    // a long entered on bar 0, the activated sell (trail 5, level 110) rested on bar 1
    struct ExitOnBarOne(Vec<Fill>);
    impl Strategy<OrderBrokerSimulator> for ExitOnBarOne {
        fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, _bar: &Bar) {
            match ctx.index {
                0 => ctx.submit("X", 1, 1.0, 0.0, true, None),
                1 => ctx.submit_trailing_activated("X", -1, 1.0, 5.0, 110.0, 0.0, true),
                _ => {}
            }
        }
        fn on_fill(&mut self, _ctx: &mut OrderBrokerSimulator, fill: &Fill) {
            self.0.push(fill.clone());
        }
    }
    let config = StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() };
    let series = vec![("X".to_string(), bars.to_vec())];
    let mut sim = StrategyEngine::new(series, ExitOnBarOne(Vec::new()), config);
    sim.run();
    let exit = sim.strategy.0.get(1).map(|f| (f.side, f.price, f.timestamp));
    assert_eq!(exit, Some((-1, 107.0, 3_000)), "the simulator's own case");

    // The core: the same exit held on ig, armed at bar 1's close (112), then judged on the bar after it.
    for (level, armed) in [(110.0, Some(112.0)), (113.0, None)] {
        let mut c = held_core(Venue::Ig, 1.0, false);
        c.hot.engine.account.set_mark_from(Venue::Ig, "X", 112.0, MarkSource::VenueMark, 0);
        let mut tr = stop_request("ig", -1, 1.0, level, true);
        (tr.order_type, tr.trail) = (OrderType::Trailing, Some(5.0));
        c.apply_intent(OrderIntent::Submit(Box::new(tr)), 2_000);
        let extreme = c.cold.emulated.order_emulation_arms.values().flat_map(|b| b.iter()).next();
        let extreme = extreme.map(|(_, a)| a.order.extreme);
        assert_eq!(
            extreme,
            Some(armed),
            "level {level}: from the mark only once it reached the level"
        );
        c.fire_conditionals_bar("ig", "X", &bars[2]);
        let sent = &c.hot.engine.client.submissions;
        if armed.is_none() {
            assert!(sent.is_empty(), "level {level}: still waiting: {sent:?}");
            continue;
        }
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!((sent[0].side, sent[0].qty, sent[0].reduce_only), (-1, 1.0, true));
        let fired = said_notes(&c, &[NoteCoreHeldStopArmId::FiredSpent.word()]);
        let at: Vec<_> =
            fired.iter().map(|n| vike_execution::testing::figure(n, "trigger")).collect();
        assert_eq!(at, [Some(107.0)], "at the simulator's 107: {:?}", c.hot.recent);
    }
}
