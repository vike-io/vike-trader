//! What is published per currency group: the latch's totals, every group's curve, the primary group, and a Residual row per currency.

use super::*;
use vike_order_sessions::OrderSessions;

/// The published totals are the latch's, bit for bit, group by group: the primary group is the
/// snapshot's `capital_base` / `pnl_total`, and every other group's row is the latch's pair for it.
#[test]
fn the_published_groups_equal_the_latchs_bit_for_bit() {
    let mut core = core_in(1_000.0, &[("oanda", "EUR"), ("ig", "GBP")]);
    core.hot.engine.account.realized_pnl = 12.345_678_9;
    core.hot.extra_engines[0].1.account.realized_pnl = -7.654_321_1;
    core.hot.extra_engines[0].1.account.commissions_paid = 0.123_456_7;
    // NOT π: `clippy::approx_constant` is deny-by-default; any un-round decimal serves.
    core.hot.extra_engines[1].1.account.funding_paid = 3.847_216_5;
    // An UNREALIZED term in every group, priced off a live quote: the fold the latch runs
    // (`resolved_own_pnl`) and the one the snapshot publishes (`unrealized` of each block) must agree to
    // the bit on a term that is not a plain account scalar.
    set_position(&mut core.hot.engine, "sim", "BTCUSDT", 2.0, 100.125);
    core.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        110.375,
        110.875,
        1,
    );
    set_position(&mut core.hot.extra_engines[0].1, "oanda", "EURUSD", 3.0, 1.103_7);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Oanda, "EURUSD"),
        1.208_9,
        1.209_4,
        1,
    );
    set_position(&mut core.hot.extra_engines[1].1, "ig", "EURUSD", -4.0, 1.211_3);
    core.hot.extra_engines[1].1.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Ig, "EURUSD"),
        1.198_7,
        1.199_2,
        1,
    );

    let snap = crate::snapshot::build(
        1,
        &core.hot.engine,
        &core.hot.extra_engines,
        core.hot.config.seed_cash,
        core.hot.config.price_config,
        vike_model::MarginCallConfig::default().maintenance_margin_requirement,
        &core.hot.recent,
        &core.cold.published_bars,
        std::sync::Arc::new([]),
        &core.fault_words(),
        vike_execution::ReconcileBlock::default(),
        Vec::new(),
        &mut crate::snapshot::OrderWindows::default(),
    );
    let terms = core.drawdown_terms();
    let pf = &snap.portfolio;
    assert!(
        pf.venues.iter().all(|v| v.unrealized != 0.0),
        "PREMISE: every group holds an unrealized term: {:?}",
        pf.venues.iter().map(|v| v.unrealized).collect::<Vec<_>>()
    );
    assert_eq!(pf.capital_base.to_bits(), terms.base.to_bits(), "primary base");
    assert_eq!(pf.pnl_total().to_bits(), terms.pnl.to_bits(), "primary pnl");
    assert_eq!(
        pf.drawdown_curve().to_bits(),
        (terms.base + terms.pnl).to_bits(),
        "the curve an alert reads is the one the latch acts on"
    );
    let rows = pf.ledger_totals();
    assert_eq!(rows.len(), 3, "USD, EUR, GBP");
    assert_eq!(terms.foreign.len(), 2);
    for (k, (currency, _base, pnl)) in terms.foreign.iter().enumerate() {
        assert_eq!(
            rows[k + 1].currency,
            vike_execution::Interned::from(*currency),
            "group order agrees"
        );
        assert_eq!(rows[k + 1].pnl.to_bits(), pnl.to_bits(), "{currency} pnl: published == latch");
    }
    // The totals the snapshot publishes are the primary group's alone.
    assert_eq!(pf.equity_total.to_bits(), rows[0].equity.to_bits());
    assert_eq!(pf.margin_used_total.to_bits(), rows[0].margin_used.to_bits());
    assert_eq!(
        pf.equity_total.to_bits(),
        pf.venues[0].equity.to_bits(),
        "the EUR and GBP engines are not in it"
    );
}

/// The equity sampler's TOTAL row is the PRIMARY group's alone: it is persisted as the node's equity
/// curve, and a row that added a EUR engine to a dollar one would be a series in no currency. Every
/// engine keeps its own row, in its own currency, and every OTHER group is a series of its own
/// (`TOTAL_EUR`), so the foreign equity is not lost and no stored row is a sum across currencies. A
/// node of one currency pushes no group row at all.
#[test]
fn the_equity_samplers_total_row_adds_the_primary_currency_only() {
    let captured = Arc::new(Mutex::new(Vec::<EquitySample>::new()));
    let cap = Arc::clone(&captured);
    let mut core = core_in(1_000.0, &[("oanda", "EUR")]);
    core.hot.config.on_equity_sample =
        Some(Box::new(move |rows: &[EquitySample]| cap.lock().unwrap().extend_from_slice(rows)));
    core.hot.engine.account.realized_pnl = 5.0;
    core.hot.extra_engines[0].1.account.realized_pnl = -300.0;

    core.sample_equity(1_000);
    let rows = captured.lock().unwrap();
    let row =
        |venue: &str| rows.iter().find(|r| r.venue.to_string() == venue).expect("a row").clone();
    let (total, usd, eur) = (row("TOTAL"), row("sim"), row("oanda"));
    assert_eq!(eur.realized, -300.0, "the EUR engine keeps its own row");
    assert_eq!(
        total.realized.to_bits(),
        usd.realized.to_bits(),
        "the EUR -300 is not in the TOTAL"
    );
    assert_eq!(total.equity.to_bits(), usd.equity.to_bits());
    assert_eq!(total.unrealized.to_bits(), usd.unrealized.to_bits());
    // The EUR group is its own series, and equals its one engine's row.
    let group = row("TOTAL_EUR");
    assert_eq!(group.equity.to_bits(), eur.equity.to_bits());
    assert_eq!(group.realized.to_bits(), eur.realized.to_bits());
    assert_eq!(rows.iter().filter(|r| r.venue.to_string().starts_with("TOTAL")).count(), 2);
}

/// One currency: the batch is the engines' rows and the one `TOTAL`, exactly as before.
#[test]
fn one_currency_samples_no_group_row() {
    let captured = Arc::new(Mutex::new(Vec::<EquitySample>::new()));
    let cap = Arc::clone(&captured);
    let mut core = core_in(1_000.0, &[("bybit", "USD")]);
    core.hot.config.on_equity_sample =
        Some(Box::new(move |rows: &[EquitySample]| cap.lock().unwrap().extend_from_slice(rows)));
    core.sample_equity(1_000);
    let venues: Vec<String> =
        captured.lock().unwrap().iter().map(|r| r.venue.to_string()).collect();
    assert_eq!(venues, ["sim", "bybit", "TOTAL"]);
}

/// A group in a LONG code (past `Asset::MAX_LEN`, held whole in `Asset`'s long-word table) keeps its own series:
/// the group row names the engines' account currency, already an `Asset`, so no group is lost to a code none holds,
/// and its word reads back to the series.
#[test]
fn a_long_currency_code_keeps_its_group_series() {
    let mut core = core_in(1_000.0, &[("oanda", "STABLECOIN")]);
    core.sample_equity(1_000);
    let rows = &core.cold.equity_rows;
    let words: Vec<String> = rows.iter().map(|r| r.venue.to_string()).collect();
    assert_eq!(words, ["sim", "oanda", "TOTAL", "TOTAL_STABLECOIN"]);
    let group = rows[3].venue;
    assert_eq!(vike_model::EquitySeries::from_word("TOTAL_STABLECOIN"), Some(group));
    assert_eq!(rows[3].equity.to_bits(), rows[1].equity.to_bits(), "the group is its one engine");
}

/// A latch that has not swept (no `max_drawdown`, or before the first sweep) has no peak, so nothing is
/// published and the alert keeps its session peak: the path of a core without the latch.
#[test]
fn a_latch_that_has_not_swept_publishes_no_row() {
    let mut core = core_in(1_000.0, &[("bybit", "USD")]);
    assert!(publish_now(&mut core).portfolio.group_curves.is_empty(), "never swept");
    core.sweep_drawdown_latch(0.0);
    assert!(publish_now(&mut core).portfolio.group_curves.is_empty(), "the sweep is disarmed");
}

// ---- the groups a push alert cannot see through the primary's curve, and what "primary" means ----------

/// Start account `venue` again, as a NEW engine seeded 1000 and told it is in `currency`.
fn restart_as(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    venue: Venue,
    currency: &str,
    now_ms: i64,
) {
    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    core.apply_account_change(
        vike_execution::AccountChange::add_engine(1_000.0, engine_in(venue, currency)),
        now_ms,
    );
}

/// ⚠ **The base, curve and peak of EVERY group are PUBLISHED**, in the group's own money: the primary's too
/// (the summary line prints its high-water mark; the alert's adapter skips that row, it reads the group through
/// `Portfolio::drawdown_curve`), and every other group so a push alert can watch what the latch watches (it trips
/// the whole node when ANY group breaches, and the primary's curve alone would stay flat through it).
#[test]
fn the_published_snapshot_carries_every_groups_base_curve_and_peak_the_primarys_included() {
    let mut core = core_in(1_000.0, &[("oanda", "EUR"), ("ig", "GBP")]);
    core.sweep_drawdown_latch(0.2);
    core.hot.extra_engines[0].1.account.realized_pnl = -150.0; // 15% under its peak: no trip at 20%
    core.hot.extra_engines[1].1.account.realized_pnl = 40.0; // a new high of its own
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "PREMISE: no group trips");

    let snap = publish_now(&mut core);
    let rows: Vec<(&str, f64, f64, f64)> = snap
        .portfolio
        .group_curves
        .iter()
        .map(|g| (vike_model::ledger_label(g.currency.as_str()), g.base, g.curve, g.peak))
        .collect();
    assert_eq!(
        rows,
        [
            ("USD", 1_000.0, 1_000.0, 1_000.0),
            ("EUR", 1_000.0, 850.0, 1_000.0),
            ("GBP", 1_000.0, 1_040.0, 1_040.0)
        ],
        "the primary (dollar) group has a peak now"
    );

    // The same numbers the next sweep moves: a deeper EUR loss is the published curve of the next publish.
    core.hot.extra_engines[0].1.account.realized_pnl = -300.0;
    core.sweep_drawdown_latch(0.2);
    let snap = publish_now(&mut core);
    assert_eq!(snap.portfolio.group_curves[1].curve, 700.0);
    assert_eq!(snap.portfolio.group_curves[1].peak, 1_000.0, "a drop does not move the peak");
}

/// ⚠ **The primary group is the group of the first LIVE engine**, not of the first engine ever: engine 0 is
/// the EUR account `oanda`, engine 1 a dollar account. When `oanda` stops and starts again as a DOLLAR
/// account the headline must be the dollar group (two live dollar accounts), and the stopped EUR engine, a
/// tombstone that cannot trade, is a group listed beside it, not the headline reading 950 EUR while every
/// live account sits under "other ledgers".
///
/// FAILS on a node whose primary group stays engine 0's.
#[test]
fn the_headline_follows_the_first_live_engine_when_engine_zero_restarts_into_another_group() {
    let mut core = core_led_by(1_000.0, ("oanda", "EUR"), &[("bybit", "USD")]);
    core.hot.engine.account.realized_pnl = -50.0;
    core.hot.extra_engines[0].1.account.realized_pnl = 20.0;
    core.sweep_drawdown_latch(0.2);
    let before = publish_now(&mut core);
    assert_eq!(
        vike_model::ledger_label(before.portfolio.primary_currency().as_str()),
        "EUR",
        "PREMISE: EUR leads"
    );
    assert_eq!(
        before.portfolio.equity_total.to_bits(),
        before.portfolio.venues[0].equity.to_bits()
    );

    stop_account(&mut core, "oanda", 10);
    assert!(core.is_retired(0), "PREMISE: engine 0 is a tombstone");
    restart_as(&mut core, Venue::Oanda, "USD", 20);
    core.sweep_drawdown_latch(0.2);
    let snap = publish_now(&mut core);
    let pf = &snap.portfolio;
    assert_eq!(pf.venues.len(), 3, "the tombstone, the dollar account, the restarted one");
    assert_eq!(
        vike_model::ledger_label(pf.venues[0].ledger_currency.as_str()),
        "EUR",
        "PREMISE: the tombstone's group"
    );
    assert_eq!(
        vike_model::ledger_label(pf.primary_currency().as_str()),
        "USD",
        "the first LIVE engine's group"
    );
    let usd = vike_math::summation::compensated_sum([pf.venues[1].equity, pf.venues[2].equity]);
    assert_eq!(
        pf.equity_total.to_bits(),
        usd.to_bits(),
        "both live dollar accounts, not the tombstone"
    );
    assert_ne!(pf.equity_total.to_bits(), pf.venues[0].equity.to_bits());
    assert_eq!(pf.capital_base, 2_000.0, "one seed each of the two live dollar accounts");
    let rows = pf.ledger_totals();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        vike_model::ledger_label(rows[0].currency.as_str()),
        "USD",
        "the headline group leads the rows"
    );
    // The tombstone's group is still a fact, and the alert can watch it: its seed and loss stay in it. The
    // headline (dollar) group is listed too, with its own base and peak.
    let groups: Vec<(&str, f64, f64, f64)> = pf
        .group_curves
        .iter()
        .map(|g| (vike_model::ledger_label(g.currency.as_str()), g.base, g.curve, g.peak))
        .collect();
    assert_eq!(groups, [("EUR", 1_000.0, 950.0, 1_000.0), ("USD", 2_000.0, 2_020.0, 2_020.0)]);
}

/// The other way round: engine 0 (a dollar account) restarts into EUR while engine 1 is a dollar account:
/// the first live engine is still dollar, so the headline stays dollar, and the stopped dollar engine (with its
/// loss) stays in it; the restarted EUR account is a group beside it.
#[test]
fn the_headline_stays_dollar_when_engine_zero_restarts_into_eur_beside_a_live_dollar_account() {
    let mut core = core_led_by(1_000.0, ("oanda", "USD"), &[("bybit", "USD")]);
    assert!(!core.cold.ledger_mixed, "PREMISE: one currency");
    core.hot.engine.account.realized_pnl = -50.0;
    core.sweep_drawdown_latch(0.2);
    stop_account(&mut core, "oanda", 10);
    restart_as(&mut core, Venue::Oanda, "EUR", 20);
    assert!(core.cold.ledger_mixed, "the hot add made a second group");
    core.sweep_drawdown_latch(0.2);

    let snap = publish_now(&mut core);
    let pf = &snap.portfolio;
    assert_eq!(vike_model::ledger_label(pf.primary_currency().as_str()), "USD");
    let usd = vike_math::summation::compensated_sum([pf.venues[0].equity, pf.venues[1].equity]);
    assert_eq!(pf.equity_total.to_bits(), usd.to_bits(), "the tombstone is still a dollar fact");
    assert_eq!(pf.capital_base, 2_000.0, "the EUR account's seed is not in it");
    let groups: Vec<(&str, f64, f64, f64)> = pf
        .group_curves
        .iter()
        .map(|g| (vike_model::ledger_label(g.currency.as_str()), g.base, g.curve, g.peak))
        .collect();
    assert_eq!(groups, [("USD", 2_000.0, 1_950.0, 2_000.0), ("EUR", 1_000.0, 1_000.0, 1_000.0)]);
}

/// The equity sampler's TOTAL follows a NON-DOLLAR primary the same way: the EUR account leads, so `TOTAL` is
/// its group's alone, the dollar accounts (USD and USDT: one group) are `TOTAL_USD` and the pound account is
/// `TOTAL_GBP`: three series, none of them a sum across currencies.
#[test]
fn the_equity_samplers_total_row_follows_a_non_dollar_primary_through_three_groups() {
    let captured = Arc::new(Mutex::new(Vec::<EquitySample>::new()));
    let cap = Arc::clone(&captured);
    let mut core =
        core_led_by(1_000.0, ("oanda", "EUR"), &[("bybit", "USD"), ("ig", "GBP"), ("okx", "USDT")]);
    core.hot.config.on_equity_sample =
        Some(Box::new(move |rows: &[EquitySample]| cap.lock().unwrap().extend_from_slice(rows)));
    core.hot.engine.account.realized_pnl = -300.0;
    core.hot.extra_engines[0].1.account.realized_pnl = 5.0;
    core.hot.extra_engines[1].1.account.realized_pnl = 7.0;
    core.hot.extra_engines[2].1.account.realized_pnl = 11.0;

    core.sample_equity(1_000);
    let rows = captured.lock().unwrap();
    let venues: Vec<String> = rows.iter().map(|r| r.venue.to_string()).collect();
    assert_eq!(venues, ["oanda", "bybit", "ig", "okx", "TOTAL", "TOTAL_USD", "TOTAL_GBP"]);
    let row =
        |venue: &str| rows.iter().find(|r| r.venue.to_string() == venue).expect("a row").clone();
    let (eur, usd, gbp, usdt) = (row("oanda"), row("bybit"), row("ig"), row("okx"));
    let total = row("TOTAL");
    assert_eq!(total.equity.to_bits(), eur.equity.to_bits(), "TOTAL is the EUR group alone");
    assert_eq!(total.realized.to_bits(), eur.realized.to_bits());
    let dollars = row("TOTAL_USD");
    assert_eq!(
        dollars.equity.to_bits(),
        vike_math::summation::compensated_sum([usd.equity, usdt.equity]).to_bits()
    );
    assert_eq!(
        dollars.realized.to_bits(),
        vike_math::summation::compensated_sum([usd.realized, usdt.realized]).to_bits()
    );
    assert_eq!(row("TOTAL_GBP").equity.to_bits(), gbp.equity.to_bits());
}

// ---- the Residual row (`account realized - sum of the mounts`) is one currency's too ------------------

/// A mount that does nothing: the Residual row's arithmetic is the subject, not a strategy.
struct Idle;
impl Strategy<LiveBroker<'_>> for Idle {}

/// A core with two idle mounts: mount 0 on the dollar `sim` engine, mount 1 on the `oanda` engine (in `currency`).
fn core_with_two_mounts(currency: &str) -> CoreThread<RecordingClient<OrderSessions>> {
    let core = core_of(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        vec![(1_000.0, engine_in(Venue::Oanda, currency))],
        CoreConfig {
            seed_cash: 1_000.0,
            strategy: Some(mount_of(vike_model::Venue::Sim, "BTCUSDT", "1m", Box::new(Idle))),
            extra_mounts: vec![mount_of(vike_model::Venue::Oanda, "EURUSD", "1m", Box::new(Idle))],
            ..CoreConfig::default()
        },
    );
    assert_eq!(
        (core.mount_engine(0), core.mount_engine(1)),
        (0, 1),
        "PREMISE: one mount per engine"
    );
    core
}

/// ⚠ **Each Residual row adds ONE currency's accounts and mounts** (decision 0183, item 13): a row is
/// `account realized - sum of the mounts` and must be zero when every fill belongs to a mount. Summed across
/// currencies a EUR account's figure is added to a dollar one, so the row would read a number in no currency;
/// the primary group's row (`currency` empty for the dollar) comes first, every other group follows on a row of
/// its own naming it, and the mount rows stay one per mount, each in its own account's money.
///
/// FAILS on a row that sums every engine (the EUR -304.5 is no dollar fact), on one that sums the engines of
/// the group but every mount's attribution, and on a node that shows the primary group's row alone.
#[test]
fn each_currency_group_closes_its_ledger_on_a_residual_row_of_its_own() {
    let mut core = core_with_two_mounts("EUR");
    core.hot.engine.account.realized_pnl = 9.0; // the dollar account's
    core.hot.extra_engines[0].1.account.realized_pnl = -304.5; // the EUR account's
    core.hot.mount_attribution[0].realized_pnl = 9.0;
    core.hot.mount_attribution[1].realized_pnl = -304.5;
    assert_eq!(
        core.account_net_realized_in(core.residual_group()),
        9.0,
        "the EUR account is another currency"
    );
    assert_eq!(core.account_net_realized_in(Some("EUR".into())), -304.5);

    let first = publish_now(&mut core);
    let rows = &first.mounts;
    assert_eq!(rows.len(), 4, "two mounts and one residual per currency group");
    assert_eq!(rows[1].realized_pnl, -304.5, "the EUR mount keeps its own row, in EUR");
    assert_eq!(rows[2].kind, vike_execution::MountViewKind::Residual);
    assert!(rows[2].currency.is_empty(), "the dollar group: no code");
    assert_eq!(rows[2].realized_pnl, 0.0, "every dollar fill belongs to a dollar mount");
    assert_eq!(rows[3].kind, vike_execution::MountViewKind::Residual);
    assert_eq!(rows[3].currency, "EUR");
    assert_eq!(rows[3].realized_pnl, 0.0, "every EUR fill belongs to the EUR mount");
    assert!(rows[..2].iter().all(|m| m.currency.is_empty()), "a mount row names no group");

    // An UNATTRIBUTED move in the EUR account is the EUR residual and only that: the dollar row is
    // untouched, and the rebuilt list is what a fresh build gives.
    core.hot.extra_engines[0].1.account.realized_pnl = -400.0;
    let moved_eur = publish_now(&mut core);
    assert!(
        !std::ptr::eq(first.mounts.as_ptr(), moved_eur.mounts.as_ptr()),
        "the EUR residual moved, so the list is rebuilt"
    );
    assert_eq!(moved_eur.mounts[2].realized_pnl, 0.0);
    assert_eq!(moved_eur.mounts[3].realized_pnl, -95.5);
    assert_eq!(moved_eur.mounts[3].currency, "EUR");

    // Nothing moved since: the rows are reused, both residuals included.
    let same = publish_now(&mut core);
    assert!(std::ptr::eq(moved_eur.mounts.as_ptr(), same.mounts.as_ptr()));

    // A dollar ticket no mount minted is the dollar residual, and only that: +2.
    core.hot.engine.account.realized_pnl = 11.0;
    let moved = publish_now(&mut core);
    assert_eq!(moved.mounts[2].realized_pnl, 2.0);
    assert_eq!(moved.mounts[3].realized_pnl, -95.5);
    for (got, want) in moved.mounts.iter().zip(core.mount_views().iter()) {
        assert_eq!(got.realized_pnl.to_bits(), want.realized_pnl.to_bits());
        assert_eq!(got.currency, want.currency);
    }
}

/// Three groups: the primary's residual first, then the others in the order an engine of each first appears,
/// each closing against ITS OWN mounts (a GBP mount's figure never reaches the EUR row), and the cache
/// notices a move in any one of them.
#[test]
fn three_currency_groups_have_three_residual_rows_in_engine_order() {
    let mut core = core_of(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        vec![(1_000.0, engine_in(Venue::Oanda, "EUR")), (1_000.0, engine_in(Venue::Ig, "GBP"))],
        CoreConfig {
            seed_cash: 1_000.0,
            strategy: Some(mount_of(vike_model::Venue::Sim, "BTCUSDT", "1m", Box::new(Idle))),
            extra_mounts: vec![
                mount_of(vike_model::Venue::Oanda, "EURUSD", "1m", Box::new(Idle)),
                mount_of(vike_model::Venue::Ig, "GBPUSD", "1m", Box::new(Idle)),
            ],
            ..CoreConfig::default()
        },
    );
    core.hot.engine.account.realized_pnl = 9.0;
    core.hot.extra_engines[0].1.account.realized_pnl = -304.5;
    core.hot.extra_engines[1].1.account.realized_pnl = 40.0;
    core.hot.mount_attribution[0].realized_pnl = 9.0;
    core.hot.mount_attribution[1].realized_pnl = -300.0; // 4.5 of the EUR loss belongs to no mount
    core.hot.mount_attribution[2].realized_pnl = 25.0; // 15 of the GBP gain belongs to no mount

    let first = publish_now(&mut core);
    let residuals: Vec<(String, f64)> = first
        .mounts
        .iter()
        .filter(|m| m.kind == vike_execution::MountViewKind::Residual)
        .map(|m| (m.currency.to_string(), m.realized_pnl))
        .collect();
    assert_eq!(
        residuals,
        [(String::new(), 0.0), ("EUR".into(), -4.5), ("GBP".into(), 15.0)],
        "primary first, then engine order, each against its own mounts"
    );
    let again = publish_now(&mut core);
    assert!(std::ptr::eq(first.mounts.as_ptr(), again.mounts.as_ptr()), "nothing moved: reused");

    core.hot.extra_engines[1].1.account.realized_pnl = 50.0; // a GBP-only move
    let moved = publish_now(&mut core);
    assert!(!std::ptr::eq(first.mounts.as_ptr(), moved.mounts.as_ptr()), "the cache saw it");
    assert_eq!(moved.mounts.last().expect("a row").realized_pnl, 25.0);
    for (got, want) in moved.mounts.iter().zip(core.mount_views().iter()) {
        assert_eq!(got.realized_pnl.to_bits(), want.realized_pnl.to_bits());
        assert_eq!(got.currency, want.currency);
    }
}

/// The control: two accounts of ONE currency (USD and USDT are one group) are added, as they always were.
#[test]
fn the_residual_row_of_one_currency_still_adds_every_account() {
    let mut core = core_with_two_mounts("USDT");
    core.hot.engine.account.realized_pnl = 9.0;
    core.hot.extra_engines[0].1.account.realized_pnl = -304.5;
    core.hot.mount_attribution[0].realized_pnl = 9.0;
    core.hot.mount_attribution[1].realized_pnl = -304.5;
    assert_eq!(
        core.account_net_realized_in(core.residual_group()),
        -295.5,
        "both accounts, one currency"
    );
    assert_eq!(core.mount_views()[2].realized_pnl, 0.0);
    core.hot.extra_engines[0].1.account.realized_pnl = -400.0; // an unattributed move in the second account
    assert_eq!(core.mount_views()[2].realized_pnl, -95.5);
}

/// **A placeholder is in no currency group** (decision 0305's ruling 3: an account that did not start, no capital
/// and no book, `crate::runtime::not_running_placeholder`). Beside a EUR-led node it opens no empty dollar group of its
/// own (no `DISARMED` note, no several-currency node), and beside paper engines it never reads as the group's demo or
/// live engine, which would judge the group on its zero seed alone and leave the paper loss unwatched.
#[test]
fn a_placeholder_is_in_no_currency_group() {
    let placeholder = || {
        crate::runtime::not_running_placeholder(
            RecordingClient::<OrderSessions>::default(),
            vike_execution::testing::account_key("bybit"),
            "BTCUSDT",
        )
    };
    let seeded = CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() };
    let mut core = core_of(engine_in(Venue::Oanda, "EUR"), vec![(0.0, placeholder())], seeded);
    assert!(!core.cold.ledger_mixed, "one currency: the placeholder is none");
    let terms = core.drawdown_terms();
    assert!(terms.foreign.is_empty(), "no group of its own");
    assert_eq!(terms.base, 1_000.0, "the EUR account's seed alone");
    core.sweep_drawdown_latch(0.2);
    assert!(!disarmed(&core), "{:?}", core.hot.recent);

    let mut paper = engine_in(Venue::Sim, "USD");
    paper.set_tier(vike_model::AccountTier::Paper);
    let seeded = CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() };
    let mut core = core_of(paper, vec![(0.0, placeholder())], seeded);
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "PREMISE: flat at the peak");
    core.hot.engine.account.realized_pnl = -300.0;
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Reducing,
        "the paper group is judged on its own seed: {:?}",
        core.hot.recent
    );
    assert!(!disarmed(&core), "{:?}", core.hot.recent);
}
