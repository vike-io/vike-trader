//! The notional cap, the rate token, `ControlLimitsConfig::from_policy` and `preview_vet`.
use super::*;

#[test]
fn notional_cap_rejects_oversized_submit_allows_small() {
    let mut l = limits(Some(1_000.0), 1e9); // huge rate so ONLY the size cap is under test
    assert!(l.vet(&submit(100.0, Some(50.0)), &[], &[]).is_some(), "100*50=5000 > 1000 → refused");
    assert!(l.vet(&submit(10.0, Some(50.0)), &[], &[]).is_none(), "10*50=500 ≤ 1000 → allowed");
    assert!(
        l.vet(&submit(-100.0, Some(50.0)), &[], &[]).is_some(),
        "|qty| used: -100*50=5000 → refused"
    );
}

/// One dust guard (decision 0346): a notional its own float product takes past the ceiling by rounding dust is at
/// the ceiling (three lots of 0.1 are `0.30000000000000004`); a fourth lot is refused.
#[test]
fn a_notional_past_the_ceiling_by_float_dust_is_allowed() {
    let mut l = limits(Some(0.3), 1e9);
    assert!(l.vet(&submit(3.0, Some(0.1)), &[], &[]).is_none(), "3 * 0.1 is the ceiling of 0.3");
    assert!(l.vet(&submit(4.0, Some(0.1)), &[], &[]).is_some(), "4 * 0.1 is past it");
}

/// **The door's per-order ceiling (`policy.order_value_max`) binds an order addressed to a LIVE lane
/// twin exactly as it binds any other**: the address is the twin's (`binance#PERP`, published at `live`), the
/// verdict is the same number on the same arithmetic, and the read-only preview agrees with the send. A
/// tier-blind ceiling is the one the twin must never get around (the owner opened its `live` tier,
/// 2026-10-19).
#[test]
fn the_notional_cap_binds_an_order_addressed_to_a_live_lane_twin() {
    let live = |route_key: &str, symbol: &str| vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        route_key: vike_execution::testing::account_key(route_key),
        symbol: symbol.into(),
        tier: Some(vike_model::AccountTier::Live),
        ..Default::default()
    };
    let blocks = [live("binance", "BTCUSDT"), live("binance#PERP", "BTCUSDT.P")];
    let to = |account: Option<&str>, symbol: &str, qty: f64| {
        CommandWire::Submit(OrderRequestWire {
            order_client_id: "c1".into(),
            venue: "binance".into(),
            symbol: symbol.into(),
            side: 1,
            qty,
            order_type: "limit".into(),
            price: Some(50.0),
            trigger_price: None,
            reduce_only: false,
            account: account.map(str::to_string),
            time_in_force: None,
            gtd_expiry: None,
            display_quantity: None,
            release: None,
            trail: None,
            limit_offset: None,
            peg: None,
            attributes: None,
            trail_percent: None,
            adjust: None,
        })
    };
    let mut l = limits(Some(1_000.0), 1e9);
    for (account, symbol) in [(Some("PERP"), "BTCUSDT.P"), (None, "BTCUSDT")] {
        let big = to(account, symbol, 100.0);
        assert!(l.vet(&big, &blocks, &[]).is_some(), "{account:?}: 100*50=5000 > 1000 → refused");
        assert!(l.preview_vet(&big, &blocks, &[]).is_some(), "{account:?}: the preview agrees");
        let small = to(account, symbol, 10.0);
        assert!(l.vet(&small, &blocks, &[]).is_none(), "{account:?}: 10*50=500 ≤ 1000 → allowed");
        assert!(l.preview_vet(&small, &blocks, &[]).is_none(), "{account:?}: the preview agrees");
    }
}

#[test]
fn market_order_without_a_price_skips_the_size_cap() {
    // No price in the frame → this step has nothing to size. `ControlLimits::market_reason`, the next
    // step, judges it at the price the node holds (`the_ceiling_binds_a_market_order_...`).
    let mut l = limits(Some(1.0), 1e9);
    assert!(l.vet(&submit(1_000_000.0, None), &[], &[]).is_none());
}

/// **A stop or take-profit names its TRIGGER and no price, and the door sizes it at the trigger** —
/// the reference price the core's `RiskGate` gives it (`price.or(trigger_price)`). It used to be
/// "priceless, therefore not sized", so a stop of any size walked past `policy.order_value_max`,
/// the one place that ceiling is enforced. The send and the read-only preview agree; a price of its
/// own (a stop-limit) still wins over the trigger; a limit order and a market order are unchanged.
#[test]
fn a_stop_or_take_profit_is_sized_at_its_trigger_not_waved_through() {
    let trigger_order = |order_type: &str, qty: f64, price: Option<f64>, trigger: f64| {
        CommandWire::Submit(OrderRequestWire {
            order_client_id: "c1".into(),
            venue: "hyperliquid".into(),
            symbol: "BTC".into(),
            side: 1,
            qty,
            order_type: order_type.into(),
            price,
            trigger_price: Some(trigger),
            reduce_only: false,
            account: None,
            time_in_force: None,
            gtd_expiry: None,
            display_quantity: None,
            release: None,
            trail: None,
            limit_offset: None,
            peg: None,
            attributes: None,
            trail_percent: None,
            adjust: None,
        })
    };
    let mut l = limits(Some(1_000.0), 1e9);
    for kind in ["stop", "take_profit"] {
        let big = trigger_order(kind, 10.0, None, 100_000.0);
        let reason =
            l.vet(&big, &[], &[]).unwrap_or_else(|| panic!("{kind}: 10*100000 > 1000")).text;
        assert!(reason.contains("order_value_max"), "{kind}: {reason}");
        assert!(l.preview_vet(&big, &[], &[]).is_some(), "{kind}: the preview agrees");
        let small = trigger_order(kind, 10.0, None, 50.0);
        assert!(l.vet(&small, &[], &[]).is_none(), "{kind}: 10*50=500 <= 1000 → allowed");
        assert!(l.preview_vet(&small, &[], &[]).is_none(), "{kind}: the preview agrees");
    }
    // A stop-limit is sized at its limit PRICE (as the core does), whatever its trigger.
    assert!(l.vet(&trigger_order("stop_limit", 10.0, Some(50.0), 100_000.0), &[], &[]).is_none());
    assert!(l.vet(&trigger_order("stop_limit", 10.0, Some(5_000.0), 1.0), &[], &[]).is_some());
    // A limit order is what it was, and a market order (no price, no trigger) is still the core's.
    assert!(l.vet(&submit(100.0, Some(50.0)), &[], &[]).is_some(), "limit: 5000 > 1000");
    assert!(l.vet(&submit(10.0, Some(50.0)), &[], &[]).is_none(), "limit: 500 <= 1000");
    assert!(l.vet(&submit(1_000_000.0, None), &[], &[]).is_none(), "market: nothing to size");
}

/// THE MODIFY HOLE: the cap matched `Modify { new_qty: Some, new_price: Some }` — BOTH
/// required — so omitting the price fell to `_ => None` and the ceiling did not apply at all.
/// `/orders` prints order client ids, so the reachable sequence from either remote surface was
/// `/orders` → `/modify <order client id> qty=<huge>` with no price named. Unsizeable must fail CLOSED.
#[test]
fn a_priceless_quantity_raising_modify_is_refused_not_waved_through() {
    let mut l = limits(Some(1_000.0), 1e9);
    let reason = l
        .vet(
            &CommandWire::Modify {
                order_client_id: "c1".into(),
                new_qty: Some(1e9),
                new_price: None,
                new_trigger_price: None,
            },
            &[],
            &[],
        )
        .expect("a modify the edge cannot size must be REFUSED, not allowed")
        .text;
    assert!(
        reason.contains("no price"),
        "the refusal must tell the operator how to make it checkable, got {reason:?}"
    );
    // ...and the same shape is refused on the read-only preview, so a preview can never report
    // a command as fine that `vet` would refuse (they share `notional_reason`).
    assert!(
        l.preview_vet(
            &CommandWire::Modify {
                order_client_id: "c1".into(),
                new_qty: Some(1e9),
                new_price: None,
                new_trigger_price: None,
            },
            &[],
            &[],
        )
        .is_some()
    );
}

/// A priced modify is still sized normally — the refusal above must not become a blanket ban on
/// the verb, and a price-only modify (no qty change) carries no new size to check.
#[test]
fn a_priced_modify_is_capped_and_a_price_only_modify_is_not_refused() {
    let mut l = limits(Some(1_000.0), 1e9);
    let m = |q: Option<f64>, p: Option<f64>| CommandWire::Modify {
        order_client_id: "c1".into(),
        new_qty: q,
        new_price: p,
        new_trigger_price: None,
    };
    assert!(l.vet(&m(Some(100.0), Some(50.0)), &[], &[]).is_some(), "100*50=5000 > 1000 → refused");
    assert!(l.vet(&m(Some(10.0), Some(50.0)), &[], &[]).is_none(), "10*50=500 ≤ 1000 → allowed");
    // No qty change ⇒ nothing to size at this edge (the core RiskGate judges the projected
    // order either way, and it DOES hold the resting terms).
    assert!(
        l.vet(&m(None, Some(50.0)), &[], &[]).is_none(),
        "a price-only modify is not size-refused"
    );
    assert!(l.vet(&m(None, None), &[], &[]).is_none(), "an empty modify is not size-refused");
}

/// NOTIONAL IS A MAGNITUDE. The cap abs'd the QTY but not the PRICE, so a negative price made
/// `n` negative, `n > max` could never trip, and the ceiling was bypassed by a sign alone —
/// on BOTH the submit and the modify arm. (`vike_model::order_notional`, which the core
/// `RiskGate` uses, abs's every factor; this edge did not.)
#[test]
fn a_negative_price_cannot_slip_past_the_cap() {
    let mut l = limits(Some(1_000.0), 1e9);
    assert!(
        l.vet(&submit(100.0, Some(-50.0)), &[], &[]).is_some(),
        "|100 * -50| = 5000 > 1000 → refused; without the price abs this returned -5000 and passed"
    );
    assert!(
        l.vet(
            &CommandWire::Modify {
                order_client_id: "c1".into(),
                new_qty: Some(100.0),
                new_price: Some(-50.0),
                new_trigger_price: None,
            },
            &[],
            &[],
        )
        .is_some(),
        "the modify arm had the identical sign hole"
    );
}

#[test]
fn risk_reducing_verbs_are_never_size_capped() {
    let mut l = limits(Some(1.0), 1e9);
    assert!(l.vet(&CommandWire::Cancel("c1".into()), &[], &[]).is_none());
    assert!(
        l.vet(
            &CommandWire::Flatten {
                venue: "hyperliquid".into(),
                symbol: "BTC".into(),
                account: None
            },
            &[],
            &[],
        )
        .is_none()
    );
    assert!(l.vet(&CommandWire::MarketExit { venue: None, account: None }, &[], &[]).is_none());
    assert!(
        l.vet(&CommandWire::MassCancel { venue: None, symbol: None, account: None }, &[], &[])
            .is_none()
    );
}

/// The B4 vetting decision, pinned: `UpdateParams` is NOT notional-capped (it is not an order —
/// see the `notional_reason` arm for the argument) but it DOES consume a rate token like every
/// command, so a re-tune flood is still rate-refused.
#[test]
fn update_params_skips_the_size_cap_but_still_pays_the_rate_token() {
    let up = || CommandWire::UpdateParams {
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        mount_id: None,
        params: serde_json::json!({"SpreadMaker": {"qty": 1e12}}),
    };
    // A tiny notional ceiling that would refuse ANY sized order: the re-tune passes anyway.
    let mut sized = limits(Some(0.000_001), 1e9);
    assert!(sized.vet(&up(), &[], &[]).is_none(), "a params update carries no order notional");
    // …but the rate bucket applies: 2/s ⇒ the third immediate re-tune is refused.
    let mut rated = limits(None, 2.0);
    assert!(rated.vet(&up(), &[], &[]).is_none(), "token 1");
    assert!(rated.vet(&up(), &[], &[]).is_none(), "token 2");
    assert!(rated.vet(&up(), &[], &[]).is_some(), "3rd immediate re-tune → rate limited");
}

#[test]
fn rate_limit_refuses_a_burst_past_the_cap() {
    let mut l = limits(None, 2.0); // 2/s, bucket starts full at 2 tokens
    assert!(l.vet(&submit(1.0, Some(1.0)), &[], &[]).is_none(), "token 1");
    assert!(l.vet(&submit(1.0, Some(1.0)), &[], &[]).is_none(), "token 2");
    assert!(
        l.vet(&submit(1.0, Some(1.0)), &[], &[]).is_some(),
        "3rd immediate command → rate limited"
    );
}

/// **Accepted 11-22 (B1): a rate below 1/s starts FULL**, so a new connection's first command goes through at once (the
/// old continuous bucket started at `rate` tokens and refused it for `(1 - rate)/rate` s); the next waits one whole
/// period, 2 s at 0.5/s.
#[test]
fn a_rate_below_one_per_second_admits_the_first_command_at_once() {
    let mut l = limits(None, 0.5);
    assert!(l.vet(&submit(1.0, Some(1.0)), &[], &[]).is_none(), "the first command: at once");
    assert!(l.vet(&submit(1.0, Some(1.0)), &[], &[]).is_some(), "the second waits its 2 s period");
}

/// **Accepted 11-22 (B2): after an idle that ended mid-period, ONE command more passes inside one period** (the home's
/// whole-period clock, `vike_utility::token_bucket`'s module doc). At 20/s, the default: an idle of 20.5 periods, a
/// drained burst of 20, and the 21st goes through 25 ms after the drain, inside the 50 ms period. Never a 22nd.
#[test]
fn after_an_idle_the_one_extra_command_falls_inside_one_period() {
    let ms = std::time::Duration::from_millis;
    let t0 = std::time::Instant::now();
    let mut bucket = rate_bucket(20.0, t0);
    let drained = t0 + ms(1_025);
    assert!((0..20).all(|_| bucket.take(drained)), "the burst after the idle: 20");
    assert!(!bucket.take(drained), "the 21st at the drain is refused");
    assert!(
        bucket.take(drained + ms(25)),
        "the extra one, 25 ms after the drain: inside one 50 ms period"
    );
    assert!(!bucket.take(drained + ms(25)), "and only one");
}

#[test]
fn no_size_cap_without_a_policy_ceiling() {
    // No `policy.order_value_max` row ⇒ `from_policy(None, ..)` ⇒
    // `max_notional: None` ⇒ any notional passes (the RiskGate is the floor); a huge order is
    // NOT refused by the size gate. This is today's default, unchanged by Phase 5.
    let mut l = limits(None, 1e9);
    assert!(l.vet(&submit(1e9, Some(1e9)), &[], &[]).is_none());
}

// --- ControlLimitsConfig::from_policy — the pure resolver main.rs feeds the loaded POLICY
// ceiling and the raw rate value to (audit F13: the semantics the retired per-connection
// `from_env` had, now unit-testable and with the ceiling no longer env-settable). ---

#[test]
fn from_policy_with_nothing_set_gives_the_default_config() {
    assert_eq!(ControlLimitsConfig::from_policy(None, None), ControlLimitsConfig::default());
    // …and the default is: no size cap, DEFAULT_CONTROL_RATE commands/sec.
    assert_eq!(
        ControlLimitsConfig::default(),
        ControlLimitsConfig { max_notional: None, rate_per_sec: DEFAULT_CONTROL_RATE }
    );
}

/// The Phase-5 "value flows" property at this end: a `policy.order_value_max` ceiling
/// becomes the server-edge notional cap, while the rate keeps its (still env-settable) string
/// parse.
#[test]
fn from_policy_carries_the_ceiling_through_and_still_trims_the_rate() {
    assert_eq!(
        ControlLimitsConfig::from_policy(Some(250.5), Some(" 40 ")),
        ControlLimitsConfig { max_notional: Some(250.5), rate_per_sec: 40.0 }
    );
}

#[test]
fn from_policy_treats_a_nonsense_ceiling_or_rate_as_unset() {
    // A non-positive/non-finite ceiling degrades to OFF rather than arming a limit that would
    // refuse EVERY order (a silent halt) — `vike_config` already rejects both when loading
    // the `policy` rows, so this only bites a `Policy` built some other way. Garbage/non-positive
    // rate falls back to the default, exactly as before.
    for bad in [Some(0.0), Some(-1.0), Some(f64::NAN), Some(f64::INFINITY)] {
        assert_eq!(ControlLimitsConfig::from_policy(bad, None), ControlLimitsConfig::default());
    }
    assert_eq!(
        ControlLimitsConfig::from_policy(None, Some("nope")),
        ControlLimitsConfig::default()
    );
    assert_eq!(ControlLimitsConfig::from_policy(None, Some("-3")), ControlLimitsConfig::default());
}

#[test]
fn preview_vet_applies_the_notional_cap() {
    // The dry-run verdict mirrors the executing `vet`'s notional decision (oversized → reason,
    // within-cap → None), so a Preview reflects the real gate.
    let l = limits(Some(1_000.0), 1e9);
    assert!(
        l.preview_vet(&submit(100.0, Some(50.0)), &[], &[]).is_some(),
        "5000 > 1000 → would refuse"
    );
    assert!(
        l.preview_vet(&submit(10.0, Some(50.0)), &[], &[]).is_none(),
        "500 ≤ 1000 → would pass"
    );
}

#[test]
fn preview_vet_consumes_no_rate_token() {
    // A preview must not drain the command budget nor be rate-limited: even a tiny bucket answers
    // every preview, and the real `vet` afterward still has its full allotment of tokens.
    let mut l = limits(None, 2.0);
    for _ in 0..100 {
        assert!(
            l.preview_vet(&submit(1.0, Some(1.0)), &[], &[]).is_none(),
            "previews are never rate-limited"
        );
    }
    // The bucket is untouched: two real commands still pass, the third is rate-limited (as if no
    // preview had ever happened).
    assert!(l.vet(&submit(1.0, Some(1.0)), &[], &[]).is_none(), "token 1 intact");
    assert!(l.vet(&submit(1.0, Some(1.0)), &[], &[]).is_none(), "token 2 intact");
    assert!(
        l.vet(&submit(1.0, Some(1.0)), &[], &[]).is_some(),
        "3rd → rate limited, so previews consumed none"
    );
}

/// A qty-only modify of an order the node KNOWS is sized at that order's standing price (the venue
/// keeps it): within the ceiling it passes, over it it is refused for its NOTIONAL, not for naming
/// no price. An order with no standing price (or none known) stays the refusal above.
#[test]
fn a_quantity_only_modify_is_sized_at_the_standing_price() {
    let mut l = limits(Some(1_000.0), 1e9);
    let open =
        [published_order("c1", "binance", None, "BTCUSDT", vike_model::OrderStatus::Accepted)];
    let m = |q: f64| CommandWire::Modify {
        order_client_id: "c1".into(),
        new_qty: Some(q),
        new_price: None,
        new_trigger_price: None,
    };
    assert!(l.vet(&m(500.0), &[], &open).is_none(), "500 * standing 1.0 <= 1000 -> allowed");
    let reason = l.vet(&m(2_000.0), &[], &open).expect("2000 * 1.0 > 1000 -> refused").text;
    assert_eq!(
        reason, "order notional 2000.00 exceeds the node's policy ceiling order_value_max 1000.00",
        "refused for its size, not for the missing price"
    );
}

fn quantity_only(q: f64) -> CommandWire {
    CommandWire::Modify {
        order_client_id: "c1".into(),
        new_qty: Some(q),
        new_price: None,
        new_trigger_price: None,
    }
}

/// A standing price of 0 (or a negative / non-finite one) is NO price: notional 0 would let any size
/// pass the ceiling. A market order (no price) and a stop-market order are the same refusal.
#[test]
fn a_quantity_only_modify_of_a_zero_or_unpriced_order_is_refused() {
    let mut l = limits(Some(1_000.0), 1e9);
    for px in [Some(0.0), Some(-1.0), Some(f64::NAN), Some(f64::INFINITY), None] {
        let mut o =
            published_order("c1", "binance", None, "BTCUSDT", vike_model::OrderStatus::Accepted);
        o.price = px;
        let reason = l
            .vet(&quantity_only(1e9), &[], &[o])
            .unwrap_or_else(|| panic!("standing price {px:?} must be refused, not sized at 0"))
            .text;
        assert!(reason.contains("no price"), "{reason}");
    }
    let mut stop =
        published_order("c1", "binance", None, "BTCUSDT", vike_model::OrderStatus::Accepted);
    stop.order_type = vike_model::OrderType::Stop;
    stop.price = None;
    stop.trigger_price = Some(50.0);
    assert!(
        l.vet(&quantity_only(1e9), &[], &[stop]).is_some(),
        "a stop with no limit price: refused"
    );
}

/// THE STALE SNAPSHOT: the price was raised a moment ago through this surface, the coalesced snapshot
/// still shows the old (low) one. The qty-only modify that follows is sized at the HIGHER price.
#[test]
fn a_quantity_only_modify_is_sized_at_the_higher_of_the_snapshot_and_a_recent_modify_price() {
    let mut l = limits(Some(1_000.0), 1e9);
    let stale =
        [published_order("c1", "binance", None, "BTCUSDT", vike_model::OrderStatus::Accepted)];
    // snapshot price 1.0: 500 * 1.0 <= 1000 passes before any modify
    assert!(l.vet(&quantity_only(500.0), &[], &stale).is_none());
    // price modified to 10.0 (in the cap: 10 * 10 = 100); the snapshot still says 1.0
    let reprice = CommandWire::Modify {
        order_client_id: "c1".into(),
        new_qty: None,
        new_price: Some(10.0),
        new_trigger_price: None,
    };
    assert!(l.vet(&reprice, &[], &stale).is_none());
    assert!(
        l.vet(&quantity_only(500.0), &[], &stale).is_some(),
        "500 * 10.0 > 1000 on the real price, though the stale snapshot says 1.0 -> refused"
    );
    assert!(
        l.preview_vet(&quantity_only(500.0), &[], &stale).is_some(),
        "the read-only preview agrees with vet"
    );
    assert!(l.vet(&quantity_only(50.0), &[], &stale).is_none(), "50 * 10.0 <= 1000 still passes");
}

/// THE OTHER SURFACE: a price modify THIS surface's `ControlLimits` never saw (another connection, the
/// Telegram channel's too, a strategy) is still in flight, and the order view says so (`OrderView::pending_price`).
/// A qty-only modify is sized at the HIGHER of the standing price and that one, so it cannot walk past the
/// ceiling at a price the coalesced snapshot has not caught up with. Without a pending price the standing
/// one decides, as before; a non-finite or non-positive pending price is no price.
#[test]
fn a_quantity_only_modify_is_sized_at_the_pending_price_of_a_modify_from_another_surface() {
    let mut l = limits(Some(1_000.0), 1e9);
    let mut o =
        published_order("c1", "binance", None, "BTCUSDT", vike_model::OrderStatus::Accepted);
    // standing 1.0; another surface moved it to 10.0 and the venue has not answered yet
    o.pending_price = Some(10.0);
    assert!(
        l.vet(&quantity_only(500.0), &[], std::slice::from_ref(&o)).is_some(),
        "500 * 10.0 > 1000 on the price in flight, though the snapshot says 1.0 -> refused"
    );
    assert!(
        l.preview_vet(&quantity_only(500.0), &[], std::slice::from_ref(&o)).is_some(),
        "the read-only preview agrees with vet"
    );
    assert!(
        l.vet(&quantity_only(50.0), &[], std::slice::from_ref(&o)).is_none(),
        "50 * 10.0 <= 1000 still passes"
    );
    for bad in [Some(0.0), Some(-3.0), Some(f64::NAN), Some(f64::INFINITY), None] {
        o.pending_price = bad;
        assert!(
            l.vet(&quantity_only(500.0), &[], std::slice::from_ref(&o)).is_none(),
            "a pending price of {bad:?} is no price: the standing 1.0 decides (500 * 1.0 <= 1000)"
        );
    }
}
