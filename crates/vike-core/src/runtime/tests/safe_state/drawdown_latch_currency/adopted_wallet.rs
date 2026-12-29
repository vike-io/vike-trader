//! A non-dollar group's capital is the wallet it adopted, and a demo or live group waits for that wallet before it is judged.

use super::*;
use vike_order_sessions::OrderSessions;
use vike_risk::drawdown::ADOPT_WAIT_MS;

// ---- a NON-dollar engine's capital is the wallet it adopted, not the configured seed (decision 0183) --------

/// `core.hot.extra_engines[k]` has adopted the venue wallet `wallet` (what a reconcile pass or an account frame does).
fn adopts(core: &mut CoreThread<RecordingClient<OrderSessions>>, k: usize, wallet: f64) {
    let account = &mut core.hot.extra_engines[k].1.account;
    account.balance = wallet;
    account.balance_mode = BalanceMode::Authoritative;
}

/// ⚠ **FXCM's EUR demo account (a 50,000 EUR wallet, seed_cash 1000) is judged against its wallet.** Told EUR it
/// is a group of its own, and judged against ONE seed a 250 EUR move on a 100,000-unit position (0.5% of its
/// money) read as 25% and put the whole node, live accounts included, in liquidate-only. 250 EUR must NOT trip a
/// 20% rule; 12,000 EUR (24% of the wallet) must, and the dollar group keeps its own seed throughout.
///
/// FAILS on a latch whose base for the EUR group is the configured seed.
#[test]
fn a_eur_group_is_judged_against_the_wallet_it_adopted_not_the_seed() {
    let mut core = core_in(1_000.0, &[("fxcm", "EUR")]);
    adopts(&mut core, 0, 50_000.0);
    core.sweep_drawdown_latch(0.2);
    let terms = core.drawdown_terms();
    assert_eq!(terms.base, 1_000.0, "the dollar group keeps its configured seed");
    assert_eq!(terms.foreign[0].1, 50_000.0, "the EUR base is the wallet");
    assert_eq!(core.seed_of(1), 50_000.0, "the one capital-base slot every reader folds");
    assert_eq!(core.latch_groups()[1].peak, Some(50_000.0));

    core.hot.extra_engines[0].1.account.realized_pnl = -250.0; // 25% of the seed, 0.5% of the wallet
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "{:?}", core.hot.recent);
    assert!(latch_notes(&core).is_empty(), "{:?}", core.hot.recent);
    let snap = publish_now(&mut core);
    let rows: Vec<(&str, f64, f64, f64)> = snap
        .portfolio
        .group_curves
        .iter()
        .map(|g| (vike_model::ledger_label(g.currency.as_str()), g.base, g.curve, g.peak))
        .collect();
    assert_eq!(
        rows,
        [("USD", 1_000.0, 1_000.0, 1_000.0), ("EUR", 50_000.0, 49_750.0, 50_000.0)],
        "the alert watches the same curve; the primary group's row is listed too"
    );

    core.hot.extra_engines[0].1.account.realized_pnl = -12_000.0; // 24% of the wallet
    core.sweep_drawdown_latch(0.2);
    assert!(all_reducing(&core), "{:?}", core.hot.recent);
    let notes = latch_notes(&core);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(trips_group(&notes[0], "EUR"), "{notes:?}");
    assert_eq!(cents(&notes[0], "base"), "50000.00", "{notes:?}");
    assert_eq!(cents(&notes[0], "drawdown_percent"), "24.00", "{notes:?}");
}

/// ⚠ **The dollar group is unchanged**: an `Authoritative` dollar engine holding a big shared wallet (the CI box's
/// bybit demo, 53,647) keeps its CONFIGURED seed, so the loss that tripped the latch before still trips it, and
/// nothing is recorded as adopted. Pinned beside a EUR group that DOES adopt.
#[test]
fn the_dollar_groups_base_stays_the_configured_seeds_whatever_wallet_its_engines_hold() {
    let mut core = core_in(1_000.0, &[("bybit", "USD"), ("okx", "USDT"), ("fxcm", "EUR")]);
    adopts(&mut core, 0, 53_647.0);
    adopts(&mut core, 1, 9_000.0);
    adopts(&mut core, 2, 50_000.0);
    core.sweep_drawdown_latch(0.2);
    let terms = core.drawdown_terms();
    assert_eq!(terms.base, 3_000.0, "sim + bybit + okx, one configured seed each");
    assert_eq!((core.seed_of(1), core.seed_of(2)), (1_000.0, 1_000.0));
    assert_eq!(core.latch_groups()[0].peak, Some(3_000.0));
    assert_eq!(terms.foreign[0].1, 50_000.0, "only the EUR engine adopted");
    assert_eq!(core.latch_adopted(), [3]);

    core.hot.engine.account.realized_pnl = -700.0; // 23.3% of the dollar group's 3000
    core.sweep_drawdown_latch(0.2);
    assert!(all_reducing(&core), "{:?}", core.hot.recent);
    assert!(trips_group(&latch_notes(&core)[0], "USD"), "{:?}", core.hot.recent);
}

/// The base is taken ONCE: a third party's later deposit or withdrawal in the wallet moves neither the base,
/// the peak nor the curve, which is what keeps the account's wallet out of the latch's number.
#[test]
fn the_adopted_base_is_taken_once_and_a_later_wallet_move_changes_nothing() {
    let mut core = core_in(1_000.0, &[("fxcm", "EUR")]);
    adopts(&mut core, 0, 50_000.0);
    core.sweep_drawdown_latch(0.2);
    adopts(&mut core, 0, 80_000.0); // a deposit
    core.sweep_drawdown_latch(0.2);
    adopts(&mut core, 0, 20_000.0); // a withdrawal
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.seed_of(1), 50_000.0);
    assert_eq!(core.latch_groups()[1].peak, Some(50_000.0));
    assert_eq!(core.latch_groups()[1].curve, 50_000.0);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "{:?}", core.hot.recent);
}

/// A wallet that is adopted AFTER the group's first sweep (the reconcile pass lands seconds after the start)
/// moves the group's peak by the difference: an addition is not a new high, and a profit booked before the
/// adoption stays in the peak.
#[test]
fn a_wallet_adopted_after_the_first_sweep_moves_the_peak_with_the_base() {
    let mut core = core_in(1_000.0, &[("fxcm", "EUR")]);
    core.hot.extra_engines[0].1.account.realized_pnl = 300.0;
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.latch_groups()[1].peak, Some(1_300.0), "PREMISE: on the seed, 300 up");

    adopts(&mut core, 0, 50_000.0);
    core.hot.extra_engines[0].1.account.realized_pnl = 50.0; // 250 off the peak: 25% of the SEED
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.latch_groups()[1].peak, Some(50_300.0), "1300 + (50000 - 1000)");
    assert_eq!(core.latch_groups()[1].curve, 50_050.0);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "{:?}", core.hot.recent);
}

/// What is NOT adopted: a `Delta` engine (its seed is its capital), a wallet that is no positive number (it
/// stays on the seed and is looked at again), and a STOPPED engine (its successor states the capital).
#[test]
fn only_a_running_authoritative_non_dollar_engine_with_a_positive_wallet_adopts() {
    let mut core = core_in(
        1_000.0,
        &[("okx", "EUR"), ("deribit", "EUR"), ("binance", "GBP"), ("bybit", "GBP")],
    );
    core.hot.extra_engines[0].1.account.balance = 50_000.0; // Delta: a paper or never-reconciled engine
    adopts(&mut core, 1, 0.0);
    adopts(&mut core, 2, f64::NAN);
    adopts(&mut core, 3, 40_000.0);
    stop_account(&mut core, "bybit", 10);
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.seed_of(1), 1_000.0, "Delta");
    assert_eq!(core.seed_of(2), 1_000.0, "an empty wallet");
    assert_eq!(core.seed_of(3), 1_000.0, "no number");
    assert_eq!(core.seed_of(4), 1_000.0, "a tombstone");
    assert!(core.latch_adopted().is_empty());

    adopts(&mut core, 1, 7_000.0); // the empty wallet is funded: looked at again
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.seed_of(2), 7_000.0);
    assert_eq!(core.latch_adopted(), [2]);
}

/// ⚠ **A wallet that paid for its holdings is adopted WITH them** (M3): an ibkr EUR account holding 20,000 EUR of cash
/// and the 30,000 EUR of shares that cash paid for (`Account::paid_at_balance_sync`, what its equity adds back) has
/// 50,000 EUR of capital. Adopted at its cash alone, the base was 20,000: a 5,000 EUR loss on the shares, 10% of the
/// money, read as 25% and tripped a 20% rule.
///
/// FAILS on a wallet read without what the figure paid for.
#[test]
fn a_wallet_that_paid_for_its_holdings_is_adopted_with_them() {
    let mut core = core_in(1_000.0, &[("ibkr", "EUR")]);
    adopts(&mut core, 0, 20_000.0);
    core.hot.extra_engines[0].1.account.paid_at_balance_sync = 30_000.0; // the shares the figure paid for
    core.sweep_drawdown_latch(0.2);
    let adopted = (core.seed_of(1), core.latch_groups()[1].peak);

    core.hot.extra_engines[0].1.account.realized_pnl = -5_000.0; // 10% of the money, 25% of the cash
    core.sweep_drawdown_latch(0.2);
    assert!(
        adopted == (50_000.0, Some(50_000.0))
            && core.hot.engine.trading_state == TradingState::Active,
        "adopted base and peak {adopted:?} (correct: 50 000, the cash and the shares), state {:?} after a 10% loss \
         (correct: Active): {:?}",
        core.hot.engine.trading_state,
        core.hot.recent
    );
}

/// ⚠ **A book a restart holds is valued the same way** (M3, `late_join`'s `held_curve`): its journaled wallet is the
/// cash and what it paid for, as a running engine's is ([`a_wallet_that_paid_for_its_holdings_is_adopted_with_them`]).
///
/// FAILS on a held wallet read without what the figure paid for.
#[test]
fn a_held_book_that_paid_for_its_holdings_is_valued_with_them() {
    let mut book = engine_in(Venue::Ibkr, "EUR");
    book.account.balance = 20_000.0;
    book.account.balance_mode = BalanceMode::Authoritative;
    book.account.paid_at_balance_sync = 30_000.0;
    let snap = book.snapshot_state();
    let held = crate::runtime::cold::late_join::held_curve::<vike_order_sessions::OrderSessions>(
        &snap,
        &vike_execution::price_board::PriceBoardConfig::default(),
        None,
    )
    .expect("the book reads back");
    assert_eq!(held.seed, 50_000.0, "the held wallet: the cash and the shares it paid for");
}

/// An adopting engine 0 (the node led by the EUR account) writes the same slot the snapshot folds, so the
/// published `capital_base` and the curve an alert reads stay the number the latch acts on, bit for bit.
#[test]
fn an_adopting_primary_keeps_the_published_curve_and_the_latchs_the_same_number() {
    let mut core = core_led_by(1_000.0, ("fxcm", "EUR"), &[("bybit", "USD")]);
    core.hot.engine.account.balance = 50_000.0;
    core.hot.engine.account.balance_mode = BalanceMode::Authoritative;
    core.sweep_drawdown_latch(0.2);
    core.hot.engine.account.realized_pnl = -250.0;
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "{:?}", core.hot.recent);

    let terms = core.drawdown_terms();
    assert_eq!(terms.base, 50_000.0);
    let snap = publish_now(&mut core);
    assert_eq!(snap.portfolio.capital_base.to_bits(), terms.base.to_bits());
    assert_eq!(
        snap.portfolio.drawdown_curve().to_bits(),
        (terms.base + terms.pnl).to_bits(),
        "the headline curve is the latch's"
    );
}

/// A restart INTO THE SAME group after an adoption: the tombstone's adopted base leaves the base and the peak
/// together (the base slot holds what the peak was shifted by), the new engine joins on its seed and adopts its
/// own wallet on the next sweep. Nothing disarms and nothing trips.
#[test]
fn a_restart_into_the_same_group_takes_the_adopted_base_out_with_the_tombstone() {
    let mut core = core_in(1_000.0, &[("fxcm", "EUR")]);
    adopts(&mut core, 0, 50_000.0);
    core.sweep_drawdown_latch(0.2);
    core.hot.extra_engines[0].1.account.realized_pnl = -150.0;
    stop_account(&mut core, "fxcm", 10);

    core.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    core.apply_account_change(
        vike_execution::AccountChange::add_engine(1_000.0, engine_in(Venue::Fxcm, "EUR")),
        20,
    );
    assert_eq!(core.latch_groups()[1].peak, Some(1_000.0), "-50000 (adopted) + 1000 (new seed)");
    let eur = core.drawdown_terms().foreign.remove(0);
    assert_eq!((eur.1, eur.2), (1_000.0, -150.0), "one base in the group: the new engine's seed");

    adopts(&mut core, 1, 49_000.0);
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.seed_of(2), 49_000.0);
    assert_eq!(core.latch_groups()[1].peak, Some(49_000.0));
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "{:?}", core.hot.recent);
    assert!(!disarmed(&core), "{:?}", core.hot.recent);
}

// ---- a non-dollar demo or live group is not judged before its engine has adopted its wallet ------------------

/// Put the node's event clock (what every dispatch and timer stamps on every engine) at `ms`.
fn clock_at(core: &mut CoreThread<RecordingClient<OrderSessions>>, ms: i64) {
    core.hot.engine.now_ms = ms;
    for (_, e) in core.hot.extra_engines.iter_mut() {
        e.now_ms = ms;
    }
}

/// `core.hot.extra_engines[k]` is an account at the demo tier (what the mount tells every engine of a real venue).
fn at_demo(core: &mut CoreThread<RecordingClient<OrderSessions>>, k: usize) {
    core.hot.extra_engines[k].1.tier = vike_model::AccountTier::Demo;
}

/// Both wallet-wait ids: what a test that read the `LATCH WAIT` prefix off the ring decides on now.
const LATCH_WAIT: [NoteCoreRiskId; 2] =
    [NoteCoreRiskId::LatchWalletWaits, NoteCoreRiskId::LatchWalletWaitOver];

/// The wallet-wait notes of any of `ids` the core said, of the currency group `group` when one is named.
fn wait_notes(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    ids: &[NoteCoreRiskId],
    group: Option<&str>,
) -> Vec<vike_errors::ErrorCode> {
    let words: Vec<&str> = ids.iter().map(|id| id.word()).collect();
    let notes = said_notes(core, &words);
    notes.into_iter().filter(|code| group.is_none_or(|g| names_group(code, g))).collect()
}

/// ⚠ **A hot-activated EUR account is not judged on its placeholder seed.** FXCM's EUR demo, hot-activated
/// (the CI box, 2026-10-27, v0.1.96): for 70 to 90 s the group's base stayed the 1000 seed until the first reconcile
/// balance adopted the ~50,000 EUR wallet, and a 250 EUR loss in that window read as 25% of 1000 against a 20%
/// rule and would have put the whole node in liquidate-only. Held until the wallet is adopted, then judged on it.
///
/// FAILS on a latch that judges the group against the seed while its engine awaits the wallet.
#[test]
fn a_hot_eur_demo_account_is_not_judged_on_its_seed_before_its_first_wallet() {
    let mut core = core_in(1_000.0, &[("fxcm", "EUR")]);
    at_demo(&mut core, 0);
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.latch_groups()[1].peak, None, "not judged: no peak folded on a placeholder");

    core.hot.extra_engines[0].1.account.realized_pnl = -250.0; // 25% of the seed, 0.5% of the wallet
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "{:?}", core.hot.recent);
    assert!(latch_notes(&core).is_empty(), "no trip: {:?}", core.hot.recent);
    let waits = wait_notes(&core, &[NoteCoreRiskId::LatchWalletWaits], Some("EUR"));
    assert_eq!(waits.len(), 1, "said once, not at every sweep: {:?}", core.hot.recent);
    let snap = publish_now(&mut core);
    let rows: Vec<&str> = snap
        .portfolio
        .group_curves
        .iter()
        .map(|g| vike_model::ledger_label(g.currency.as_str()))
        .collect();
    assert_eq!(
        rows,
        ["USD"],
        "the waiting group publishes nothing (no base to show yet): {rows:?}"
    );

    adopts(&mut core, 0, 50_000.0); // the first reconcile balance lands
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.seed_of(1), 50_000.0);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active, "{:?}", core.hot.recent);
    assert_eq!(core.latch_groups()[1].peak, Some(50_000.0), "judged now, on the wallet");
    let snap = publish_now(&mut core);
    let eur = snap.portfolio.group_curves.iter().find(|g| g.currency == "EUR").expect("judged now");
    assert_eq!((eur.base, eur.curve, eur.peak), (50_000.0, 49_750.0, 50_000.0));
    assert_eq!(
        wait_notes(&core, &LATCH_WAIT, None).len(),
        1,
        "nothing more said: {:?}",
        core.hot.recent
    );
}

/// And the wait is not blindness: a real loss that is past the rule on the WALLET trips as soon as the wallet is
/// adopted. 12,000 EUR on 50,000 (24%) against a 20% rule; the loss was booked while the engine waited.
///
/// FAILS on a latch that does not judge a group once it has adopted (or that never folds its peak).
#[test]
fn a_loss_booked_while_waiting_trips_once_the_wallet_is_adopted() {
    let mut core = core_in(1_000.0, &[("fxcm", "EUR")]);
    at_demo(&mut core, 0);
    core.hot.extra_engines[0].1.account.realized_pnl = -12_000.0;
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "waiting: {:?}",
        core.hot.recent
    );

    adopts(&mut core, 0, 50_000.0);
    core.sweep_drawdown_latch(0.2);
    assert!(all_reducing(&core), "{:?}", core.hot.recent);
    let notes = latch_notes(&core);
    assert_eq!(notes.len(), 1, "tripped once: {notes:?}");
    assert!(trips_group(&notes[0], "EUR"), "{notes:?}");
    assert_eq!(cents(&notes[0], "base"), "50000.00", "{notes:?}");
    assert_eq!(cents(&notes[0], "drawdown_percent"), "24.00", "{notes:?}");
}

/// ⚠ **A group that never gets a wallet is judged as it always was**: a demo or live engine of a venue with no
/// reconcile stays on its seed for ever, so the wait is bounded (`ADOPT_WAIT_MS`), said once when it runs out,
/// and the group is judged on the seed from then on. A wallet that arrives later is still adopted.
#[test]
fn a_group_that_never_gets_a_wallet_is_judged_on_its_seed_after_the_wait() {
    let mut core = core_in(1_000.0, &[("ig", "EUR")]);
    at_demo(&mut core, 0);
    core.hot.extra_engines[0].1.account.realized_pnl = -300.0; // 30% of the seed
    core.sweep_drawdown_latch(0.2);
    clock_at(&mut core, ADOPT_WAIT_MS - 1);
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "still waiting: {:?}",
        core.hot.recent
    );
    assert!(wait_notes(&core, &[NoteCoreRiskId::LatchWalletWaitOver], None).is_empty());

    clock_at(&mut core, ADOPT_WAIT_MS);
    core.sweep_drawdown_latch(0.2);
    assert!(
        all_reducing(&core),
        "the wait is over: judged on the seed, as before: {:?}",
        core.hot.recent
    );
    let notes = latch_notes(&core);
    assert!(trips_group(&notes[0], "EUR"), "{notes:?}");
    assert!(
        cents(&notes[0], "base") == "1000.00" && cents(&notes[0], "drawdown_percent") == "30.00",
        "{notes:?}"
    );
    let over = wait_notes(&core, &[NoteCoreRiskId::LatchWalletWaitOver], Some("EUR"));
    assert_eq!(over.len(), 1, "{:?}", core.hot.recent);
    clock_at(&mut core, ADOPT_WAIT_MS * 2);
    core.sweep_drawdown_latch(0.2);
    let over = wait_notes(&core, &[NoteCoreRiskId::LatchWalletWaitOver], None);
    assert_eq!(over.len(), 1, "said once: {:?}", core.hot.recent);

    adopts(&mut core, 0, 50_000.0); // a late wallet is still the base
    core.sweep_drawdown_latch(0.2);
    assert_eq!(core.seed_of(1), 50_000.0);
    assert_eq!(core.latch_adopted(), [1]);
}

/// PRESERVE: the dollar group never waits (its seeds are its capital, whatever tier), and a PAPER non-dollar
/// engine never waits either (a simulated book has no wallet to wait for). Both trip on the first sweep, with
/// no wait line in the ring, exactly as before.
#[test]
fn a_dollar_group_and_a_paper_group_never_wait() {
    let mut core = core_in(1_000.0, &[("bybit", "USD")]);
    at_demo(&mut core, 0);
    core.sweep_drawdown_latch(0.2);
    core.hot.extra_engines[0].1.account.realized_pnl = -500.0; // 25% of the dollar group's two seeds
    core.sweep_drawdown_latch(0.2);
    assert!(
        all_reducing(&core),
        "a demo DOLLAR engine is judged on its seed at once: {:?}",
        core.hot.recent
    );
    assert!(wait_notes(&core, &LATCH_WAIT, None).is_empty(), "{:?}", core.hot.recent);

    let mut core = core_in(1_000.0, &[("oanda", "EUR")]); // the default tier: Paper
    core.sweep_drawdown_latch(0.2);
    core.hot.extra_engines[0].1.account.realized_pnl = -300.0;
    core.sweep_drawdown_latch(0.2);
    assert!(
        all_reducing(&core),
        "a PAPER EUR engine is judged on its seed at once: {:?}",
        core.hot.recent
    );
    assert!(wait_notes(&core, &LATCH_WAIT, None).is_empty(), "{:?}", core.hot.recent);
}

/// The wait is per GROUP: while an engine of a group waits the whole group is held (its other engine's
/// adopted wallet is not judged beside a placeholder seed), and the group is judged again the moment the last
/// waiting engine adopts. A stopped engine of the group does not hold it.
#[test]
fn a_group_is_held_until_its_last_waiting_engine_has_adopted() {
    let mut core = core_in(1_000.0, &[("okx", "EUR"), ("deribit", "EUR"), ("binance", "EUR")]);
    for k in 0..3 {
        at_demo(&mut core, k);
    }
    adopts(&mut core, 0, 50_000.0);
    stop_account(&mut core, "binance", 10); // a tombstone: it waits for nothing
    core.hot.extra_engines[0].1.account.realized_pnl = -25_000.0; // 48% of the base while b is a placeholder
    core.sweep_drawdown_latch(0.2);
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "b still waits: {:?}",
        core.hot.recent
    );
    assert_eq!(
        (0..=core.hot.extra_engines.len())
            .filter(|&i| core.cold.latch.wait_of(i).is_some())
            .collect::<Vec<_>>(),
        [2],
        "only b waits"
    );

    adopts(&mut core, 1, 50_000.0);
    core.sweep_drawdown_latch(0.2);
    // The group's base is a's 50,000 + b's 50,000 + the tombstone's 1,000 seed: 25,000 is 24.8% of 101,000.
    assert!(all_reducing(&core), "judged now that b has adopted: {:?}", core.hot.recent);
    assert_eq!(cents(&latch_notes(&core)[0], "drawdown_percent"), "24.75", "{:?}", core.hot.recent);
}
