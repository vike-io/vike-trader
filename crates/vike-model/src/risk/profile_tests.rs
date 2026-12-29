use super::*;

/// A `RiskLimits` shaped like a real `from_properties` fetch: a populated instrument grid,
/// operator budget still at the `new()`/`Default` off-state.
fn venue_fetched_base() -> RiskLimits {
    RiskLimits {
        tick_size: Some(0.5),
        lot_size: Some(0.01),
        min_qty: Some(0.01),
        min_notional: Some(10.0),
        ..RiskLimits::new()
    }
}

/// A profile with ONLY operator-budget fields set (no venue-owned instrument fields).
fn operator_only_profile() -> ProfileRisk {
    ProfileRisk {
        order_value_max: Some(25_000.0),
        position_value_max: Some(100_000.0),
        orders_per_window_max: Some(5),
        orders_window_ms: 2000,
        leverage_max: Some(4.0),
        block_reduce_only_overshoot: true,
        equity_reserve_percent: 10.0,
        ..ProfileRisk::default()
    }
}

#[test]
fn apply_to_operator_only_leaves_venue_fields_byte_identical() {
    let base = venue_fetched_base();
    let profile = operator_only_profile();

    let got =
        profile.apply_to(base.clone(), GridFetch::VenueFetched).expect("no venue field set -> Ok");

    assert_eq!(got.tick_size, base.tick_size);
    assert_eq!(got.lot_size, base.lot_size);
    assert_eq!(got.min_qty, base.min_qty);
    assert_eq!(got.min_notional, base.min_notional);
    assert_eq!(got.max_notional_per_order, Some(25_000.0));
    assert_eq!(got.max_total_exposure, Some(100_000.0));
    assert_eq!(got.max_orders_per_window, Some(5));
    assert_eq!(got.window_ms, 2000);
    assert_eq!(got.max_leverage, Some(4.0));
    assert!(got.block_reduce_only_overshoot);
    assert_eq!(got.initial_margin_requirement, Some(0.25), "4x leverage ⇒ 25% initial margin");
    assert_eq!(got.required_free_buying_power_percent, 0.1, "10 percent ⇒ the fraction 0.1");
}

#[test]
fn apply_to_each_venue_owned_field_is_config_error_when_grid_fetched() {
    let cases: &[(&str, ProfileRisk)] = &[
        ("risk.tick_size", ProfileRisk { tick_size: Some(1.0), ..ProfileRisk::default() }),
        ("risk.lot_size", ProfileRisk { lot_size: Some(1.0), ..ProfileRisk::default() }),
        (
            "risk.order_units_min",
            ProfileRisk { order_units_min: Some(1.0), ..ProfileRisk::default() },
        ),
        (
            "risk.order_value_min",
            ProfileRisk { order_value_min: Some(1.0), ..ProfileRisk::default() },
        ),
    ];
    for (key, profile) in cases {
        let err = profile
            .apply_to(venue_fetched_base(), GridFetch::VenueFetched)
            .expect_err(&format!("{key} set alongside a fetched grid must be Err"));
        match err {
            ProfileRiskError::Validation(m) => {
                assert!(m.contains(key), "error must name `{key}`: {m}")
            }
            other => panic!("expected Validation error for {key}, got {other:?}"),
        }
    }
}

/// **The grid source follows the ACCOUNT's tier** (decision 0156 item 7): a `paper` account fetches
/// no grid and may take the profile's, a `demo` or `live` account mounts the venue's real grid and
/// refuses a profile that sets any of the four venue-owned fields — the refusal that used to be
/// made at LOAD for a `mode = "live"` profile, now made at the mount of every account it reaches.
#[test]
fn the_grid_source_is_the_tier_of_the_mounted_account() {
    use crate::AccountTier;
    assert_eq!(GridFetch::for_tier(AccountTier::Paper), GridFetch::NoGridFetched);
    assert_eq!(GridFetch::for_tier(AccountTier::Demo), GridFetch::VenueFetched);
    assert_eq!(GridFetch::for_tier(AccountTier::Live), GridFetch::VenueFetched);

    let every_venue_field = ProfileRisk {
        tick_size: Some(1.0),
        lot_size: Some(1.0),
        order_units_min: Some(1.0),
        order_value_min: Some(1.0),
        ..ProfileRisk::default()
    };
    for tier in [AccountTier::Demo, AccountTier::Live] {
        let err = every_venue_field
            .apply_to(venue_fetched_base(), GridFetch::for_tier(tier))
            .expect_err("a demo/live account refuses a profile that sets the venue's grid");
        let ProfileRiskError::Validation(m) = err else { panic!("expected a Validation error") };
        for key in
            ["risk.tick_size", "risk.lot_size", "risk.order_units_min", "risk.order_value_min"]
        {
            assert!(m.contains(key), "{tier}: the refusal names `{key}`: {m}");
        }
    }
    let paper = every_venue_field
        .apply_to(RiskLimits::new(), GridFetch::for_tier(AccountTier::Paper))
        .expect("a paper account fetched no grid, so the profile supplies it");
    assert_eq!(paper.tick_size, Some(1.0));
}

#[test]
fn apply_to_names_every_offending_field_in_one_error() {
    let profile =
        ProfileRisk { tick_size: Some(1.0), order_units_min: Some(1.0), ..ProfileRisk::default() };
    let err = profile
        .apply_to(venue_fetched_base(), GridFetch::VenueFetched)
        .expect_err("multiple venue fields set must still be Err");
    let ProfileRiskError::Validation(m) = err else { panic!("expected Validation error") };
    assert!(m.contains("risk.tick_size"), "message: {m}");
    assert!(m.contains("risk.order_units_min"), "message: {m}");
    assert!(!m.contains("risk.lot_size"), "message must not name an unset field: {m}");
}

#[test]
fn apply_to_no_grid_fetched_profile_supplies_instrument_fields() {
    let profile = ProfileRisk {
        tick_size: Some(0.25),
        lot_size: Some(0.5),
        order_units_min: Some(0.75),
        order_value_min: Some(2.5),
        ..ProfileRisk::default()
    };
    let got = profile
        .apply_to(RiskLimits::new(), GridFetch::NoGridFetched)
        .expect("no venue grid was fetched -> profile instrument fields are allowed");
    assert_eq!(got.tick_size, Some(0.25));
    assert_eq!(got.lot_size, Some(0.5));
    assert_eq!(got.min_qty, Some(0.75));
    assert_eq!(got.min_notional, Some(2.5));
}

#[test]
fn apply_to_no_grid_fetched_ignores_bases_venue_fields() {
    let profile = ProfileRisk::default(); // no instrument fields set
    let got = profile
        .apply_to(venue_fetched_base(), GridFetch::NoGridFetched)
        .expect("empty profile risk is always Ok");
    assert_eq!(got.tick_size, None, "NoGridFetched must use the profile's None, not base's Some");
    assert_eq!(got.lot_size, None);
    assert_eq!(got.min_qty, None);
    assert_eq!(got.min_notional, None);
}

#[test]
fn apply_to_matches_to_risk_limits_when_no_grid_fetched() {
    let p = ProfileRisk {
        order_value_max: Some(50_000.0),
        position_value_max: Some(200_000.0),
        orders_per_window_max: Some(20),
        orders_window_ms: 1000,
        leverage_max: Some(5.0),
        block_reduce_only_overshoot: true,
        equity_reserve_percent: 5.0,
        ..ProfileRisk::default()
    };
    let via_apply = p.apply_to(RiskLimits::new(), GridFetch::NoGridFetched).unwrap();
    let via_to_risk_limits = p.to_risk_limits();
    assert_eq!(via_apply, via_to_risk_limits);
}

#[test]
fn apply_to_preserves_fields_neither_side_owns() {
    use crate::PriceCollar;
    let mut base = venue_fetched_base();
    let symbol = vike_marketdata::Symbol::new;
    base.symbol_rows.set_initial_margin(symbol("BTCUSDT"), 0.05);
    base.max_slippage_bps = Some(12.0);
    base.require_fillable = true;
    base.price_collar = Some(PriceCollar { percent: 0.1, abs_floor: 0.01 });
    base.symbol_rows.set_collar(symbol("ETHUSDT"), PriceCollar { percent: 0.2, abs_floor: 0.02 });

    let got = operator_only_profile().apply_to(base.clone(), GridFetch::VenueFetched).unwrap();

    assert_eq!(got.symbol_rows.initial_margins(), base.symbol_rows.initial_margins());
    assert_eq!(got.max_slippage_bps, base.max_slippage_bps);
    assert_eq!(got.require_fillable, base.require_fillable);
    assert_eq!(got.price_collar, base.price_collar);
    assert_eq!(got.symbol_rows.collars(), base.symbol_rows.collars());
}

// ---------------------------------------------------------------------------------------
// `window_ms`'s serde default (0) must never silently clobber a real `window_ms` (e.g.
// `RiskLimits::new()`'s 1000) just because SOME profile was merged in.
// ---------------------------------------------------------------------------------------

/// A profile that arms `max_orders_per_window` but leaves `window_ms` at its serde default (0,
/// since a TOML profile that never mentions the key parses to that) must be REJECTED, not
/// silently merged with a zero window (cutoff == now ⇒ the throttle never trips even though
/// `max_orders_per_window` reads as armed).
#[test]
fn apply_to_rejects_armed_throttle_with_non_positive_window_ms() {
    let profile = ProfileRisk { orders_per_window_max: Some(5), ..ProfileRisk::default() };
    let err = profile
        .apply_to(venue_fetched_base(), GridFetch::VenueFetched)
        .expect_err("orders_per_window_max set with orders_window_ms <= 0 must be Err");
    match err {
        ProfileRiskError::Validation(m) => {
            assert!(m.contains("orders_window_ms"), "error must name orders_window_ms: {m}");
            assert!(m.contains("orders_per_window_max"), "error must name the throttle: {m}");
        }
        other => panic!("expected Validation error, got {other:?}"),
    }
}

/// A profile that never mentions `max_orders_per_window` at all must NOT touch `window_ms` —
/// `base`'s own window (e.g. a real venue-fetched grid's `RiskLimits::new()`-derived 1000) is
/// carried through untouched, exactly like any other field neither side asked to change.
#[test]
fn apply_to_inherits_bases_window_ms_when_throttle_is_untouched() {
    let profile = ProfileRisk::default();
    let got = profile
        .apply_to(venue_fetched_base(), GridFetch::VenueFetched)
        .expect("no orders_per_window_max is always Ok");
    assert_eq!(
        got.window_ms, 1000,
        "must inherit base's window_ms (1000), not the serde default 0"
    );
}

/// A profile that DOES arm the throttle with a valid positive window still wins over `base`'s
/// own window — the operator's explicit choice is respected, not silently ignored in favor of
/// the inherited default.
#[test]
fn apply_to_uses_profiles_window_ms_when_throttle_is_armed() {
    let profile = ProfileRisk {
        orders_per_window_max: Some(3),
        orders_window_ms: 250,
        ..ProfileRisk::default()
    };
    let got = profile
        .apply_to(venue_fetched_base(), GridFetch::VenueFetched)
        .expect("a positive orders_window_ms alongside orders_per_window_max is Ok");
    assert_eq!(got.window_ms, 250);
    assert_eq!(got.max_orders_per_window, Some(3));
}

// ---------------------------------------------------------------------------------------
// `max_leverage` is the ONE operator-facing leverage name, and it is ENFORCED — it converts to
// the `initial_margin_requirement` the buying-power check actually reads.
// ---------------------------------------------------------------------------------------

/// The conversion itself, across the whole plausible range, on all three converters — the
/// point of the change: `max_leverage = N` must arm the buying-power check at `1/N`, not sit
/// inert the way `RiskLimits::max_leverage` always did.
#[test]
fn max_leverage_converts_to_the_enforced_initial_margin_requirement() {
    for (leverage, initial_margin) in
        [(1.0, 1.0), (2.0, 0.5), (4.0, 0.25), (10.0, 0.1), (100.0, 0.01)]
    {
        let p = ProfileRisk { leverage_max: Some(leverage), ..ProfileRisk::default() };
        assert_eq!(
            p.initial_margin_requirement(),
            Some(initial_margin),
            "{leverage}x ⇒ im {initial_margin}"
        );
        assert_eq!(p.to_risk_limits().initial_margin_requirement, Some(initial_margin));
        assert_eq!(
            p.apply_to(RiskLimits::new(), GridFetch::NoGridFetched)
                .unwrap()
                .initial_margin_requirement,
            Some(initial_margin)
        );
        assert_eq!(
            p.apply_operator_budget_only(RiskLimits::new()).initial_margin_requirement,
            Some(initial_margin)
        );
    }
}

/// An UNSET `max_leverage` must leave the buying-power lane disarmed — as an unset
/// `initial_margin_requirement` always did, and the precondition for `vike-tradehub-core`'s
/// conservative 1× rescue (`.or(Some(1.0))`) still firing on a profile that never mentions
/// leverage.
#[test]
fn absent_max_leverage_leaves_the_buying_power_check_disarmed() {
    let p = ProfileRisk::default();
    assert_eq!(p.initial_margin_requirement(), None);
    assert_eq!(p.to_risk_limits().initial_margin_requirement, None);
    assert_eq!(p.apply_operator_budget_only(RiskLimits::new()).initial_margin_requirement, None);
}

/// The guard. A leverage below 1.0 (or non-finite) is a config error `apply_to` REJECTS —
/// `0.0` would divide by zero and a negative would produce a NEGATIVE margin requirement, i.e.
/// unbounded buying power, which is the one direction this must never fail in.
#[test]
fn apply_to_rejects_a_max_leverage_below_one() {
    for leverage in [0.0, 0.5, -2.0, f64::NAN, f64::INFINITY] {
        let p = ProfileRisk { leverage_max: Some(leverage), ..ProfileRisk::default() };
        let err = p
            .apply_to(venue_fetched_base(), GridFetch::VenueFetched)
            .expect_err(&format!("leverage_max = {leverage} must be Err"));
        match err {
            ProfileRiskError::Validation(m) => {
                assert!(m.contains("risk.leverage_max"), "error must name the key: {m}")
            }
            other => panic!("expected Validation error for {leverage}, got {other:?}"),
        }
    }
}

/// The infallible converters cannot return an error, so they must degrade CONSERVATIVELY on
/// the same nonsense input: 1× (`initial_margin 1.0`), never `None` (gate silently off) and never a
/// negative fraction (unbounded buying power).
#[test]
fn infallible_converters_degrade_a_bad_max_leverage_to_one_x() {
    for leverage in [0.0, 0.5, -2.0, f64::NAN, f64::INFINITY] {
        let p = ProfileRisk { leverage_max: Some(leverage), ..ProfileRisk::default() };
        assert_eq!(
            p.initial_margin_requirement(),
            Some(1.0),
            "{leverage} must degrade to 1x, not disarm"
        );
        assert_eq!(p.to_risk_limits().initial_margin_requirement, Some(1.0));
        assert_eq!(
            p.apply_operator_budget_only(RiskLimits::new()).initial_margin_requirement,
            Some(1.0)
        );
    }
}

// NOTE: the twin property — `[risk] initial_margin_requirement` is now a LOUD `deny_unknown_fields` parse
// error rather than a silently-ignored key — is pinned where the TOML actually gets parsed,
// in `vike_config::run_profile`'s tests (`retired_initial_margin_requirement_key_is_rejected_by_name`).
// This crate has no `toml` dependency and should not grow one for a single test.

// ---------------------------------------------------------------------------------------
// `apply_operator_budget_only` — the fallback merge `vike-tradehub-core`
// uses when `apply_to` rejects a profile, so an illegal venue-owned field never costs the
// operator their ENTIRE risk budget.
// ---------------------------------------------------------------------------------------

/// The operator-owned fields must ALL still arm even though this profile illegally also sets
/// a venue-owned field (the exact shape that makes `apply_to` return `Err` under
/// `VenueFetched`) — `apply_operator_budget_only` is the fallback that must never leave the
/// budget at "zero caps".
#[test]
fn apply_operator_budget_only_arms_the_budget_despite_an_illegal_venue_field() {
    let profile = ProfileRisk {
        tick_size: Some(999.0), // illegal under VenueFetched — must be dropped, not honored
        order_value_max: Some(100.0),
        position_value_max: Some(500.0),
        orders_per_window_max: Some(5),
        orders_window_ms: 2000,
        leverage_max: Some(5.0),
        equity_reserve_percent: 10.0,
        ..ProfileRisk::default()
    };
    let base = venue_fetched_base();
    // Confirm this profile really would be rejected by `apply_to` first (the scenario this
    // fallback exists for).
    assert!(profile.apply_to(base.clone(), GridFetch::VenueFetched).is_err());

    let got = profile.apply_operator_budget_only(base.clone());
    assert_eq!(got.tick_size, base.tick_size, "venue field must be base's, not the profile's");
    assert_eq!(got.max_notional_per_order, Some(100.0));
    assert_eq!(got.max_total_exposure, Some(500.0));
    assert_eq!(got.max_orders_per_window, Some(5));
    assert_eq!(got.window_ms, 2000);
    assert_eq!(got.max_leverage, Some(5.0));
    assert_eq!(got.initial_margin_requirement, Some(0.2), "5x leverage ⇒ 20% initial margin");
    assert_eq!(got.required_free_buying_power_percent, 0.1);
}

/// A profile with an invalid `window_ms` (the serde default 0) that also arms
/// `max_orders_per_window` falls back to `base`'s window rather than zeroing it — and since
/// `base` here has a REAL positive window (`venue_fetched_base`'s inherited 1000, same as any
/// `RiskLimits::new()`/`from_properties` base ever is), arming with that inherited window is
/// safe: it is exactly the same window `apply_to` would have used had the profile simply not
/// mentioned `window_ms` at all.
#[test]
fn apply_operator_budget_only_falls_back_to_bases_window_when_profiles_own_is_invalid() {
    let profile = ProfileRisk {
        tick_size: Some(999.0),
        orders_per_window_max: Some(5),
        ..ProfileRisk::default() // orders_window_ms stays the serde default (0)
    };
    let base = venue_fetched_base();
    let got = profile.apply_operator_budget_only(base.clone());
    assert_eq!(got.window_ms, base.window_ms, "must inherit base's real window, never 0");
    assert_eq!(
        got.max_orders_per_window,
        Some(5),
        "arming with the inherited (valid, positive) window is safe"
    );
}

/// The degenerate case the guard above exists for: if `base` ITSELF carries a non-positive
/// window (never true of a real `RiskLimits::new()`/`from_properties` base, but not something
/// this infallible fallback can rule out), falling back to it would reproduce the zero-window
/// hazard (armed count, zero-width window, cutoff == now). The fallback must
/// disarm the throttle instead of silently merging a zero window.
#[test]
fn apply_operator_budget_only_disarms_throttle_if_even_bases_window_is_non_positive() {
    let profile = ProfileRisk {
        tick_size: Some(999.0),
        orders_per_window_max: Some(5),
        ..ProfileRisk::default() // orders_window_ms stays the serde default (0)
    };
    let base = RiskLimits { tick_size: Some(0.5), window_ms: 0, ..RiskLimits::default() };
    let got = profile.apply_operator_budget_only(base);
    assert_eq!(got.window_ms, 0);
    assert_eq!(
        got.max_orders_per_window, None,
        "an inconsistent throttle request must disarm, not silently merge a zero window"
    );
}

/// **`ProfileRisk::keys` is the struct's own field list**, asked of serde's derive: every key is a
/// `pub <key>:` field of the struct in this module's source, in declaration order, and no field is
/// missing from it. A rename, an addition or a removal moves the answer with no second edit, which
/// is the property the `[risk]` mirror in vike-config is built on.
#[test]
fn keys_are_the_structs_own_fields_in_declaration_order() {
    let src = include_str!("profile.rs");
    let open = src.find("pub struct ProfileRisk {").expect("the struct is in its own source");
    let body = &src[open..open + src[open..].find("\n}").expect("the struct body closes")];
    let declared: Vec<&str> = body
        .lines()
        .filter_map(|l| l.trim().strip_prefix("pub "))
        .filter_map(|l| l.split_once(':').map(|(name, _)| name.trim()))
        .collect();
    assert_eq!(ProfileRisk::keys(), declared.as_slice());
    assert!(ProfileRisk::keys().contains(&"order_value_max"), "{:?}", ProfileRisk::keys());
}

/// **The box-wide leverage ceiling only ever LOWERS the profile's `max_leverage`** (the whole
/// matrix, both argument orders): `min` when both exist; the profile unchanged when the ceiling is
/// absent (the ordinary box: no `policy.leverage_max` row) or looser; and a profile that names NO
/// `max_leverage` unchanged too — a ceiling must not SET a leverage, or every box that wrote one
/// would be re-leveraged to it.
#[test]
fn a_leverage_ceiling_narrows_and_never_raises_or_sets() {
    let with = |held: Option<f64>, ceiling: Option<f64>| {
        ProfileRisk { leverage_max: held, ..operator_only_profile() }
            .narrowed_to_leverage_ceiling(ceiling)
            .leverage_max
    };
    assert_eq!(with(Some(10.0), Some(5.0)), Some(5.0), "above the ceiling: lowered to it");
    assert_eq!(with(Some(3.0), Some(5.0)), Some(3.0), "under the ceiling: never raised to it");
    assert_eq!(with(Some(5.0), Some(5.0)), Some(5.0), "at the ceiling: unchanged");
    assert_eq!(with(Some(10.0), None), Some(10.0), "no row ⇒ no ceiling ⇒ unchanged");
    assert_eq!(
        with(None, Some(5.0)),
        None,
        "a ceiling must not SET a leverage the profile left off"
    );
    assert_eq!(with(None, None), None);
}

/// **No ceiling is the identity, field for field** — the property that makes a box without the
/// `policy.leverage_max` row behave exactly as before the row was enforced — and a ceiling that
/// bites changes `max_leverage` and nothing else.
#[test]
fn a_leverage_ceiling_touches_max_leverage_and_nothing_else() {
    let profile = ProfileRisk { leverage_max: Some(10.0), ..operator_only_profile() };
    assert_eq!(profile.narrowed_to_leverage_ceiling(None), profile);

    let narrowed = profile.narrowed_to_leverage_ceiling(Some(2.0));
    assert_eq!(narrowed, ProfileRisk { leverage_max: Some(2.0), ..profile.clone() });
    assert_eq!(profile.leverage_max, Some(10.0), "the original is not mutated");
}

/// **The narrowed leverage is the ENFORCED one**: the initial-margin fraction the buying-power lane
/// reads (`initial_margin = 1/leverage`) and the `RiskLimits` the merge builds both follow the ceiling, so the
/// gate and the venue-account leverage derived from the same profile cannot disagree.
#[test]
fn the_narrowed_leverage_is_what_the_buying_power_lane_derives() {
    let profile = ProfileRisk { leverage_max: Some(10.0), ..operator_only_profile() };
    assert_eq!(profile.initial_margin_requirement(), Some(0.1));
    let narrowed = profile.narrowed_to_leverage_ceiling(Some(4.0));
    assert_eq!(
        narrowed.initial_margin_requirement(),
        Some(0.25),
        "4x ⇒ a quarter of the notional as margin"
    );

    let limits = narrowed
        .apply_to(RiskLimits::new(), GridFetch::VenueFetched)
        .expect("an operator-only profile merges");
    assert_eq!(limits.initial_margin_requirement, Some(0.25));
    assert_eq!(limits.max_leverage, Some(4.0), "the declared cap agrees with the enforced one");
}

// ---------------------------------------------------------------------------------------
// The trading names (step 2): `PROFILE_KEY_RENAMES` and the number each old key moves with.
// ---------------------------------------------------------------------------------------

/// **Every `[risk]` key of the table is a NEW name, and every old one is gone**: each `risk.*` row's
/// new key is a `ProfileRisk` key, its old key is not (so the typed parse cannot read it), and every
/// row names its key once.
#[test]
fn the_risk_renames_name_the_structs_keys_and_never_an_old_one() {
    // The one key only a backtest's `[risk]` holds is `vike_backtest`'s to check (its
    // `ProfileBacktestRisk`); every other `[risk]` rename names a key of this table, the three
    // open-position limits too (RISK-10: both tables state them).
    let backtest_only = ["mount_leverage_max"];
    for rename in PROFILE_KEY_RENAMES {
        let Some(new) = rename.new.strip_prefix("risk.") else { continue };
        let old = rename.old.strip_prefix("risk.").expect("a [risk] key stays in [risk]");
        assert!(
            ProfileRisk::keys().contains(&new) != backtest_only.contains(&new),
            "{new} is a key of exactly one [risk] table"
        );
        assert!(!ProfileRisk::keys().contains(&old), "{old} is no [risk] key any more");
    }
    for (i, a) in PROFILE_KEY_RENAMES.iter().enumerate() {
        for b in &PROFILE_KEY_RENAMES[i + 1..] {
            assert!(a.old != b.old && a.new != b.new, "{a:?} and {b:?} share a key");
        }
    }
    assert_eq!(
        ProfileKeyRename::of("guards.max_drawdown").map(|r| r.new),
        Some("guards.drawdown_percent_max")
    );
    assert_eq!(ProfileKeyRename::of("risk.tick_size"), None, "tick_size kept its name");
}

/// **The number moves in its TEXT**: the decimal point shifted, never a float product, so the new
/// key read back and divided at its reader is the very double the old key held.
#[test]
fn a_renamed_number_moves_its_decimal_point_exactly() {
    let percent = ProfileKeyRename::of("risk.required_free_buying_power_percent").unwrap();
    let millis = ProfileKeyRename::of("exchange.resolution.window_secs").unwrap();
    let same = ProfileKeyRename::of("risk.max_leverage").unwrap();
    for (rename, old, new) in [
        (percent, "0.05", "5"),
        (percent, "0.07", "7"),
        (percent, "0.25", "25"),
        (percent, "0.125", "12.5"),
        (percent, "0", "0"),
        (percent, "-0.5", "-50"),
        (percent, "5e-2", "5"),
        (percent, "1.5E-3", "0.15"),
        (percent, ".5", "50"),
        (millis, "300", "300000"),
        (millis, "+1_800", "1800000"),
        (same, "10.0", "10"),
        (same, "250000.0", "250000"),
    ] {
        assert_eq!(rename.new_value(old).as_deref(), Some(new), "{} = {old}", rename.old);
    }
    for not_a_number in ["inf", "nan", "\"0.1\"", "", "1.2.3", "e5"] {
        assert_eq!(percent.new_value(not_a_number), None, "{not_a_number:?}");
    }
    // `0.07 * 100.0` is `7.000000000000001`: the product is NOT what the text shift writes, and the
    // shifted text read back and divided is the old double, bit for bit.
    assert_ne!(0.07_f64 * 100.0, 7.0);
    for old in ["0.05", "0.07", "0.1", "0.15", "0.2", "0.25", "0.33"] {
        let new: f64 = percent.new_value(old).unwrap().parse().unwrap();
        let old_value: f64 = old.parse().unwrap();
        let profile = ProfileRisk { equity_reserve_percent: new, ..ProfileRisk::default() };
        assert_eq!(profile.equity_reserve_fraction().to_bits(), old_value.to_bits(), "{old}");
    }
}

/// **The open-position limits are the profile's** (RISK-10): `to_risk_limits`, `apply_to` and
/// `apply_operator_budget_only` each carry the three keys verbatim from the profile, never from `base`, and the
/// parser reads them by their key names.
#[test]
fn the_open_position_limits_are_the_profiles_own() {
    let profile = ProfileRisk {
        open_positions_max: Some(3),
        open_long_max: Some(2),
        ..ProfileRisk::default()
    };
    let of = |l: &RiskLimits| (l.open_positions_max, l.open_long_max, l.open_short_max);
    let want = (Some(3), Some(2), None);
    assert_eq!(of(&profile.to_risk_limits()), want);
    let base = RiskLimits { open_short_max: Some(9), ..RiskLimits::new() };
    let merged = profile.apply_to(base.clone(), GridFetch::VenueFetched).expect("merges");
    assert_eq!(of(&merged), want, "the profile's, not base's");
    assert_eq!(of(&profile.apply_operator_budget_only(base)), want);
    let parsed: ProfileRisk =
        serde_json::from_str(r#"{"open_positions_max":3,"open_long_max":2}"#).expect("parses");
    assert_eq!(parsed, profile);
}
