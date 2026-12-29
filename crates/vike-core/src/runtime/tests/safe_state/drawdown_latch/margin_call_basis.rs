//! The margin-call sweep prices on ONE basis: margin and equity off the same board, never a candle close, and a stale rate keeps it running.

use super::*;
use vike_order_sessions::OrderSessions;

/// Margin-call sweep prices BOTH sides of the breach test through the resolver (risk-lane
/// completion): equity AND maintenance margin read the same board, so a STALE `Account.marks`
/// scalar can no longer sit on one side of the comparison.
///
/// Part 1 — the #518 asymmetry, healed: stale mark 100, fresh quote 40. The OLD split basis
/// judged margin off the stale mark (10·100·0.05 = 50) against a fresh-quote equity (40) and
/// LIQUIDATED an account that is genuinely healthy at the real price (maintenance
/// 10·40·0.05 = 20 ≤ equity 40 with room). One basis ⇒ Healthy.
/// Part 2 — a genuine quote-lane breach still liquidates, with the plan itself priced off the
/// quote (candidates and per-unit margin at 40, not the stale 100).
#[test]
fn margin_call_sweep_prices_margin_and_equity_on_one_basis() {
    let config = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };

    // Part 1: stale-mark overstatement no longer manufactures a liquidation.
    let mut core = test_core();
    core.hot.config.seed_cash = 640.0;
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    ); // stale mark — no longer consulted
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        1,
    ); // fresh crash
    // one basis: equity = 640 + 10·(40−100) = 40; margin_used = 10·40·0.05 = 20 → healthy
    core.sweep_margin_call(&config, 3);
    assert!(
        said_note(&core, NoteCoreRiskId::MarginCallLiquidating.word()).is_empty(),
        "a stale mark must not overstate margin against fresh-quote equity: {:?}",
        core.hot.recent
    );
    assert!(
        core.hot.engine.client.submissions.is_empty(),
        "no liquidation order for a healthy book"
    );

    // Part 2: a genuine breach on the one basis liquidates, plan priced off the quote.
    let mut core = test_core();
    core.hot.config.seed_cash = 100.0;
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    ); // stale mark — no longer consulted
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        40.5,
        1,
    );
    // equity = 100 − 600 = −500; margin_used = 20 → breach (remaining ≤ 0, LEAN buffer holds);
    // excess 520 at per-unit 40·0.05 = 2 → capped at the full 10 units.
    core.sweep_margin_call(&config, 3);
    assert!(
        !said_note(&core, NoteCoreRiskId::MarginCallLiquidating.word()).is_empty(),
        "a genuine quote-lane breach must still liquidate: {:?}",
        core.hot.recent
    );
    assert_eq!(
        core.hot.engine.client.submissions.len(),
        1,
        "one reduce-only liquidation order reaches the client"
    );
    let liquidation = &core.hot.engine.client.submissions[0];
    assert!(liquidation.reduce_only, "liquidation is reduce-only");
    assert_eq!(liquidation.qty, 10.0, "the plan prices the close off the quote basis (full close)");
}

/// **The closed-bar lane meets the margin-call sweep** — the exact ten-line window this round of
/// the fix is about. `drive_strategy` writes the bar close into the account mark slot and then
/// calls `sweep_margin_call`, so before the law moved inside `Account::set_mark_from` a crashing
/// candle could displace a fresh venue mark and be the basis of a liquidation decision in the
/// same call.
///
/// Two bases are asserted separately, because they are NOT the same code path and only one of
/// them was ever exposed:
/// - the RUNTIME sweep is board-priced (#518/#524): it resolves through `price_board`, whose
///   mark and bar_close are separate source-tagged slots, so it was already immune. Pinned here
///   so a future change that re-points it at `Account.marks` fails loudly.
/// - the ACCOUNT slot itself — read by the pre-trade gate, the marks-priced margin fold,
///   `equity_all`, the trailing-stop seed, `LiveBroker.price` and `check_margin_call_priced`
///   priced at the account marks — WAS exposed. The non-vacuity half below shows that basis genuinely flipping from
///   Healthy to Liquidate once the mark ages out, which is exactly what a crashing close would
///   have done at any time before this fix.
#[test]
fn a_closed_bar_cannot_hand_the_margin_call_sweep_a_candle_close_basis() {
    let config = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    let key = SeriesKey::from_words("sim", "BTCUSDT", "1m").expect("roster words");
    // long 10 @ 100, seeded 640: healthy at the mark (used 50 vs equity 640), and deeply
    // underwater on the account basis if a crash close were to take the slot (equity −260).
    let crash = Bar {
        timestamp: 60_000,
        open: 10.0,
        high: 10.0,
        low: 10.0,
        close: 10.0,
        volume: 1.0,
        symbol: None,
    };

    let mut core = test_core();
    core.hot.config.seed_cash = 640.0;
    core.hot.config.margin_call = Some(config);
    core.hot.engine.now_ms = 1_000;
    core.hot.engine.account.set_mark_staleness_ms(core.hot.config.mark_staleness_ms);
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 10.0, 100.0);
    core.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        1_000,
    );
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        100.0,
        1_000,
    );

    drive_bar(&mut core, &key, &crate::BarHistory::from(vec![crash.clone()]));

    assert_eq!(
        core.hot
            .engine
            .account_mark(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT")),
        Some(100.0),
        "the closed-bar lane must not displace a fresh venue mark"
    );
    assert!(
        said_note(&core, NoteCoreRiskId::MarginCallLiquidating.word()).is_empty(),
        "the sweep that runs ten lines later must not liquidate on a candle-close basis: {:?}",
        core.hot.recent
    );
    assert!(core.hot.engine.client.submissions.is_empty());
    // the account basis, at the mark: used 10·100·0.05 = 50 vs equity 640 → healthy
    let account = at_account_marks(&core.hot.engine);
    let equity = account.equity_all(640.0);
    assert_eq!(at_marks(&account, equity, &config), vike_risk::margin_call::MarginCall::Healthy);

    // NON-VACUITY: age the mark past the ownership window and drive the SAME bar. The close now
    // legitimately reclaims the slot, and the account basis flips to a liquidation — i.e. the
    // assertion above is pinning a real difference, not an inert one.
    core.hot.engine.now_ms = 1_000 + core.hot.config.mark_staleness_ms + 1;
    drive_bar(&mut core, &key, &crate::BarHistory::from(vec![crash.clone()]));
    assert_eq!(
        core.hot
            .engine
            .account_mark(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT")),
        Some(10.0),
        "a silent mark releases"
    );
    let account = at_account_marks(&core.hot.engine);
    let equity = account.equity_all(640.0);
    assert_matches!(
        at_marks(&account, equity, &config),
        vike_risk::margin_call::MarginCall::Liquidate(_),
        "the account basis really does swing on which concept holds the slot"
    );
}

/// The engine's account with its slot holding the engine's ACCOUNT MARK (`Engine::account_mark`: a bar close lives in
/// the board cell, decision 0309 as amended 2026-12-02), each written as a venue mark, which always lands.
fn at_account_marks(
    engine: &vike_execution::Engine<vike_execution::testing::RecordingClient<OrderSessions>>,
) -> vike_execution::Account {
    let mut account = engine.account.clone();
    for (key, px) in engine.account_marks() {
        account.set_mark_from_key(key, px, MarkSource::VenueMark, 0);
    }
    account
}

/// The margin-call law priced at the account's own marks (the account basis this file pins).
fn at_marks(
    account: &vike_execution::Account,
    equity: f64,
    config: &vike_model::MarginCallConfig,
) -> vike_risk::margin_call::MarginCall {
    vike_execution::check_margin_call_priced(account, equity, config, false, |(k, _side), _p| {
        account.mark_of(*k)
    })
}

// ---- multi-currency: the margin-call sweep keeps running on a STALE rate -----------------------
//
// A conversion rate older than `DEFAULT_QUOTE_RATE_TTL_MS` denies OPENING orders on its currency's
// symbols (`quote-rate-stale`), but the account's valuation keeps the last rate and the margin-call
// sweep keeps running on it: skipping a yen position because its rate aged would be the
// "unpriceable contributes nothing" shortcut, which hides losses. The liquidation the sweep releases
// is a covered reduce, so the gate that denies an opening order on the same symbol lets it through.
// (No alert naming the stale rate is built, and none is asserted.) Dyadic figures throughout.

/// 128 yen to the dollar.
const YEN_R: f64 = 1.0 / 128.0;
/// One millisecond past the window: the rate admitted at 0 is stale here.
const STALE_NOW: i64 = vike_execution::DEFAULT_QUOTE_RATE_TTL_MS + 1;

/// A USD core long 100 000 `USD_JPY` @ 150 whose rate (`YEN_R`) was observed at 0, the market at
/// 100 yen (a bid of 100): the position is down 50 yen a unit, 39 062.5 USD in all, and its
/// maintenance requirement is 5% of `100 000 * 100 / 128`, 3 906.25.
fn yen_core(seed: f64) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut core = test_core();
    core.hot.config.seed_cash = seed;
    core.hot.engine.quote_asset = vike_model::Asset::USD;
    core.hot.engine.now_ms = 0;
    let admitted = core.hot.engine.admit_symbol(&vike_execution::SymbolAdmission {
        route_key: vike_execution::testing::account_key("sim"),
        symbol: "USD_JPY".into(),
        grid: vike_model::SymbolGrid {
            tick_size: Some(0.25),
            lot_size: Some(1.0),
            ..vike_model::SymbolGrid::default()
        },
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: vike_model::Asset::from_word("JPY"),
        quote_rate: Some(YEN_R),
        rate_as_of_ms: Some(0),
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    });
    assert_eq!(admitted, vike_execution::AdmitOutcome::Admitted);
    set_position(&mut core.hot.engine, "sim", "USD_JPY", 100_000.0, 150.0);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "USD_JPY"),
        100.0,
        100.5,
        1,
    );
    core
}

/// What a breach releases: `(symbol, side, qty, reduce_only)` of every order that reached the client.
fn released(core: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<(String, i32, f64, bool)> {
    core.hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| (r.symbol.to_string(), r.side, r.qty, r.reduce_only))
        .collect()
}

/// **A breach on a stale rate still liquidates, and the plan is the fresh rate's plan.** In the very
/// state where the gate denies an opening order for the rate's age (the non-vacuity half), the
/// sweep releases one reduce-only close of the whole position, and it reaches the venue.
#[test]
fn a_stale_rate_does_not_stop_the_margin_call_sweep() {
    let config = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };

    // Fresh: the reference plan.
    let mut fresh = yen_core(10_000.0);
    fresh.hot.engine.now_ms = 1_000;
    assert_eq!(fresh.hot.engine.account.quote_leg("USD_JPY".into(), 1_000), (YEN_R, false));
    fresh.sweep_margin_call(&config, 1_000);
    let liquidating = said_note(&fresh, NoteCoreRiskId::MarginCallLiquidating.word());
    assert!(!liquidating.is_empty(), "{:?}", fresh.hot.recent);
    let reference = released(&fresh);
    assert_eq!(reference, vec![("USD_JPY".to_string(), -1, 100_000.0, true)]);

    // Stale: the same book, the same market, the clock a millisecond past the window.
    let mut core = yen_core(10_000.0);
    core.hot.engine.now_ms = STALE_NOW;
    assert_eq!(
        core.hot.engine.account.quote_leg("USD_JPY".into(), STALE_NOW),
        (YEN_R, true),
        "the rate is stale, and it is still the rate the account values with"
    );
    // …so an OPENING order on the symbol is denied for the rate, by name.
    let opening = vike_model::OrderRequest {
        order_client_id: key("o-open"),
        venue: vike_model::Venue::Sim,
        symbol: "USD_JPY".into(),
        side: 1,
        qty: 100.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    };
    let mut outbox = vike_execution::EventBusOutbox::default();
    core.hot.engine.submit_order(&opening, STALE_NOW, &mut outbox);
    let denial = outbox.0.iter().find_map(|e| match e {
        Event::OrderDenied(d) => Some(vike_execution::testing::said(
            d.error.map(vike_errors::NestedError::written).as_ref(),
            "",
        )),
        _ => None,
    });
    assert_eq!(denial.as_deref(), Some("quote-rate-stale"));
    assert!(core.hot.engine.client.submissions.is_empty(), "the denied opening reached no venue");

    // The sweep runs on that same stale rate and releases the fresh plan.
    core.sweep_margin_call(&config, STALE_NOW);
    assert!(
        !said_note(&core, NoteCoreRiskId::MarginCallLiquidating.word()).is_empty(),
        "a breach on a stale rate still liquidates: {:?}",
        core.hot.recent
    );
    assert_eq!(released(&core), reference, "…with the plan a fresh rate gives");
}

/// The other half: staleness alone liquidates nothing. A healthy yen book on a stale rate is left
/// alone, so the sweep neither skips the position nor invents a breach for it.
#[test]
fn a_stale_rate_on_a_healthy_book_liquidates_nothing() {
    let config = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    // equity = 100 000 - 39 062.5 = 60 937.5 against a 3 906.25 requirement
    let mut core = yen_core(100_000.0);
    core.hot.engine.now_ms = STALE_NOW;
    assert!(core.hot.engine.account.quote_leg("USD_JPY".into(), STALE_NOW).1, "the rate is stale");
    core.sweep_margin_call(&config, STALE_NOW);
    assert!(
        said_notes(
            &core,
            &[
                NoteCoreRiskId::MarginCallLiquidating.word(),
                NoteCoreRiskId::MarginCallWarning.word()
            ]
        )
        .is_empty(),
        "{:?}",
        core.hot.recent
    );
    assert!(core.hot.engine.client.submissions.is_empty());
}
