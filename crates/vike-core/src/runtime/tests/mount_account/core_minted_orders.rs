//! The orders the core mints itself (stops, margin calls, flattens, bar fills) and the panic button.

use super::*;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

// ---------------------------------------------------------------------------------------------
// THE ORDERS THE CORE MINTS ITSELF — the half the mount's own `EngineRoute::Mount` never covered.
//
// Everything above is about an order a STRATEGY asked for, which lowers through the one choke
// point `apply_strategy_intent` and carries its mount index. Three orders do not: a fired
// conditional (armed once, released later, off a bar), a margin-call liquidation (produced by a
// per-engine sweep) and a mount-budget flatten. Each was routed by the payload's VENUE string —
// the venue's DEFAULT account — while the book it was protecting belonged to another account.
//
// The failure they share is the worst-shaped one available: a protective order that acts on the
// wrong book does not fail, it SUCCEEDS at the wrong thing, leaving the exposure it was meant to
// close wide open and opening a second one nobody asked for. On the spread this file is about —
// long on one account, short on the other — the wrong book is the one holding the opposite side.
// ---------------------------------------------------------------------------------------------

/// A strategy that arms ONE protective stop on its first `on_feed_status` and does nothing else.
struct Stopper {
    price: f64,
}

impl Strategy<LiveBroker<'_>> for Stopper {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        broker.submit_stop(-1, 1.0, self.price);
    }
}

/// A mount that trades nothing at all — the DEFAULT-account mount in the tests below, present so
/// the assertion "the default account's client is empty" is about ROUTING rather than about there
/// being no strategy on that account.
struct Idle;

impl Strategy<LiveBroker<'_>> for Idle {}

fn mount_with_account(
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    account: Option<AccountLabel>,
    controller_id: &str,
) -> Mount {
    Mount {
        order_client_id_code: None,
        account,
        symbols: Vec::new(),
        controller_id: Some(controller_id.to_string()),
        underlying_symbol: None,
        venue: CANON,
        symbol: SYMBOL.into(),
        interval: INTERVAL.into(),
        strategy: strategy.into(),
    }
}

/// A closed bar whose LOW takes out a sell stop at 90 — the trigger in the tests below.
pub(crate) fn crashing_bar() -> Bar {
    Bar::ohlcv(1, 95.0, 95.0, 89.0, 89.0, 1.0)
}

pub(crate) fn set_position(
    engine: &mut Engine<RecordingClient<OrderSessions>>,
    size: f64,
    avg_px: f64,
) {
    engine.account.positions.insert(
        (vike_model::InstrumentKey::new(CANON, SYMBOL), vike_model::events::PositionSide::Both),
        vike_execution::PositionEntry { size, average_price: avg_px, ..Default::default() },
    );
}

fn stop_core(stop_price: f64) -> CoreThread<RecordingClient<OrderSessions>> {
    let config = CoreConfig {
        seed_cash: 1_000.0,
        strategy: Some(mount_with_account(Box::new(Idle), Some(default_account()), "m-default")),
        extra_mounts: vec![mount_with_account(
            Box::new(Stopper { price: stop_price }),
            Some(alt()),
            "m-alt",
        )],
        ..CoreConfig::default()
    };
    core_of(engine(CANON.word(), 1_000.0), vec![(2_000.0, engine("binance#ALT", 2_000.0))], config)
}

/// ⚠ **A labelled mount's PROTECTIVE STOP fires into its own account.**
///
/// `conditional_books` is keyed by `(venue, symbol)` — an EXCHANGE fact — so both accounts of a
/// venue arm into ONE book and a `OrderEmulationFire` names no account. The release used to lower
/// through `apply_intent`, i.e. by the payload's venue, which resolves the venue's DEFAULT engine:
/// `ALT`'s stop-loss sold into the default account's book. `ALT`'s position stayed open and
/// unprotected while a naked short opened beside it, with no error on either side.
/// `OrderEmulationBook::cond_engine` records the arm's engine at ARM time and the fire spends it.
#[test]
fn a_labelled_mounts_protective_stop_fires_into_its_own_account() {
    let mut core = stop_core(90.0);

    core.drive_strategy_feed_status(CANON, SYMBOL.into(), FeedStatus::Disconnected);
    // The arm sits in the ONE book both accounts share, tagged to the engine that armed it —
    // which is the only place the account survives between the arm and the fire.
    assert_eq!(
        core.cold.emulated.cond_engine.values().map(|a| a.engine).collect::<Vec<usize>>(),
        vec![1]
    );
    // ...and WHICH MOUNT armed it (mount 1 is `m-alt`), so the fire stays that strategy's order.
    assert_eq!(
        core.cold.emulated.cond_engine.values().map(|a| a.mount).collect::<Vec<_>>(),
        vec![Some(1)]
    );

    // …and the stop is taken out.
    let bar = crashing_bar();
    core.fire_conditionals_bar(CANON.word(), SYMBOL, &bar);

    assert_eq!(
        core.engine(1).client.submissions.len(),
        1,
        "the fired stop reaches the account that armed it"
    );
    assert!(
        core.engine(0).client.submissions.is_empty(),
        "…and NOT the venue's default account, which armed nothing and holds nothing"
    );
    assert_eq!(
        core.mount_of_name(&vike_order_sessions::test_support::name(
            core.engine(1).client.submissions[0].order_client_id
        )),
        Some(1),
        "the fired stop is attributed to the mount that armed it"
    );
    assert!(
        core.cold.emulated.cond_engine.is_empty(),
        "the arm left the book, so its account entry left with it (the map's bound)"
    );
}

/// A plain stop is judged a close against the position of the account that ARMED it: long on `ALT` and flat on the
/// default it is flagged, long on the default and flat on `ALT` it can open on `ALT` and stays plain.
#[test]
fn a_labelled_mounts_stop_is_judged_a_close_against_its_own_accounts_position() {
    for (default_position, alt_position, flagged) in [(0.0, 1.0, true), (1.0, 0.0, false)] {
        let mut core = stop_core(90.0);
        set_position(core.engine_mut(0), default_position, 95.0);
        set_position(core.engine_mut(1), alt_position, 95.0);
        core.drive_strategy_feed_status(CANON, SYMBOL.into(), FeedStatus::Disconnected);
        core.fire_conditionals_bar(CANON.word(), SYMBOL, &crashing_bar());
        assert_eq!(core.engine(1).client.submissions[0].reduce_only, flagged);
    }
}

/// The same lane on a SINGLE-account core, as a frozen baseline: the index recorded at the arm is
/// the answer the payload lookup already gave, so the fire is byte-identical where it always
/// worked.
#[test]
fn an_account_less_mounts_stop_fires_exactly_where_it_always_did() {
    let config = CoreConfig {
        seed_cash: 1_000.0,
        strategy: Some(mount_with_account(Box::new(Stopper { price: 90.0 }), None, "m-default")),
        ..CoreConfig::default()
    };
    let mut core = core_of(engine(CANON.word(), 1_000.0), Vec::new(), config);

    core.drive_strategy_feed_status(CANON, SYMBOL.into(), FeedStatus::Disconnected);
    assert_eq!(
        core.cold.emulated.cond_engine.values().map(|a| a.engine).collect::<Vec<usize>>(),
        vec![0]
    );

    let bar = crashing_bar();
    core.fire_conditionals_bar(CANON.word(), SYMBOL, &bar);
    assert_eq!(core.engine(0).client.submissions.len(), 1);
}

/// A DISARM and a scoped mass-cancel take the arm's account entry with them — the bound on
/// `cond_engine`, asserted rather than promised in a comment.
#[test]
fn an_arm_that_leaves_its_book_takes_its_account_entry_with_it() {
    let mut core = stop_core(90.0);

    core.drive_strategy_feed_status(CANON, SYMBOL.into(), FeedStatus::Disconnected);
    let arm_id = core.armed_ids().into_iter().next().expect("one arm");
    core.apply_intent(OrderIntent::DisarmConditional { arm_id: key(&arm_id) }, 1);
    assert!(core.cold.emulated.cond_engine.is_empty(), "a disarmed arm leaves no entry behind");

    // …and again through the scoped mass-cancel, which empties a whole book at once.
    core.drive_strategy_feed_status(CANON, SYMBOL.into(), FeedStatus::Disconnected);
    assert_eq!(core.cold.emulated.cond_engine.len(), 1, "re-armed");
    core.apply_intent(
        OrderIntent::MassCancel { venue: Some(CANON), symbol: Some(SYMBOL.into()), account: None },
        2,
    );
    assert!(
        core.cold.emulated.cond_engine.is_empty(),
        "clearing a book clears its arms' account entries"
    );
}

/// ⚠ **A labelled account's MARGIN CALL liquidates its own book.**
///
/// The sweep is already per-engine — it reads `ALT`'s account, at `ALT`'s seed, through `ALT`'s
/// price board — but the reduce-only close it produced lowered through `apply_intent` and was
/// routed by the position's VENUE string, which resolves the default account. Against a flat
/// default account that is a reduce-only order with nothing to reduce (refused at the venue, `ALT`
/// never liquidated — protection that silently does nothing); against this file's spread it is a
/// close of the other leg of the operator's own position.
#[test]
fn a_labelled_accounts_margin_call_liquidates_its_own_book() {
    let config = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    let mut core = core_of(
        engine(CANON.word(), 1_000.0),
        vec![(100.0, engine("binance#ALT", 100.0))],
        CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() },
    );

    // `ALT` is long 10 at 100 on a seed of 100 and the market is at 40: equity 100 − 600 = −500
    // against a maintenance requirement of 10·40·0.05 = 20. The DEFAULT account is flat.
    set_position(&mut core.hot.extra_engines[0].1, 10.0, 100.0);
    core.hot.extra_engines[0].1.price_board.set_quote(
        vike_model::InstrumentKey::new(CANON, SYMBOL),
        40.0,
        40.5,
        1,
    );

    core.sweep_margin_call(&config, 3);

    assert_eq!(
        core.engine(1).client.submissions.len(),
        1,
        "the liquidation reaches the engine whose account actually breached"
    );
    assert!(core.engine(1).client.submissions[0].reduce_only, "…as a reduce-only close");
    assert!(
        core.engine(0).client.submissions.is_empty(),
        "…and the healthy default account is never asked to close a position it does not hold"
    );
}

/// ⚠ **A labelled mount's BUDGET FLATTEN closes its own book.**
///
/// Everything else in `CoreThread::latch_mount` is mount-scoped — the attributed order client ids it cancels,
/// the attributed size it closes, the mount id it stamps on the journal record — but the flatten
/// itself was routed by the payload's venue, so a labelled mount's breach closed a position on the
/// default account and left its own untouched: the latch reporting success having bounded nothing.
#[test]
fn a_labelled_mounts_budget_flatten_closes_its_own_book() {
    let seen = Arc::new(TestMutex::new(Vec::new()));
    let mut core = spread_core(&seen);

    // The `ALT` mount (index 1) is 100 down on an attributed long, against a budget of 10.
    core.hot.mount_attribution[1].size = 1.0;
    core.hot.mount_attribution[1].average_price = 100.0;
    core.hot.mount_attribution[1].realized_pnl = -100.0;
    let budget = MountBudget {
        max_loss: Some(10.0),
        max_notional: None,
        loss_action: vike_model::MountLossAction::Flatten,
        max_leverage: None,
    };
    core.cold.mount_budget.with(&mut core.rare, |m| m.0[1] = Some(budget));
    // the gate a mount door raises with an active budget (`recompute_mount_gates`)
    core.rare |= RARE_MOUNT_BUDGET;

    core.sweep_mount_budgets(1);

    assert!(core.hot.mount_latched[1], "the breaching mount latched");
    assert_eq!(
        core.engine(1).client.submissions.len(),
        1,
        "the flatten reaches the account the latched mount actually trades"
    );
    assert!(core.engine(1).client.submissions[0].reduce_only);
    assert!(
        core.engine(0).client.submissions.is_empty(),
        "…and not the default account, whose book the latch has no business closing"
    );
}

/// **A second account's PAPER book is filled by the bar clock too.**
///
/// `ExecutionClient::on_bar` is the paper exchange's fill clock (a real adapter's default impl
/// ignores it), and it was delivered only to the engine the venue string resolves. A second
/// account that fell back to `vike_paper::ExecutionClientPaper` at mount — credentials absent, the
/// live gate doing its job — therefore held a book nothing ever filled: its strategy's orders
/// rested forever, never filling and never terminalizing, with no error anywhere.
#[test]
fn every_account_of_a_venue_gets_the_bar_that_fills_its_paper_book() {
    let core = core_of(
        engine(CANON.word(), 1_000.0),
        vec![(2_000.0, engine("binance#ALT", 2_000.0))],
        CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() },
    );
    assert_eq!(
        core.engines_of_venue(CANON),
        vec![0, 1],
        "both accounts of the exchange, default account first"
    );
    assert!(core.engines_of_venue(Venue::Okx).is_empty(), "a venue this core runs no engine for");

    // …and the CALL SITE, which is the half a helper test cannot see: a real closed bar through
    // the real `dispatch` must reach BOTH accounts' clients. `RecordingClient::bars` exists for
    // this: `on_bar`'s trait default is a no-op, so a client that never received the bar is
    // otherwise indistinguishable from one that received it and had nothing to fill.
    let mut core = core;
    core.dispatch(Ingest::BarClose(BarUpdate {
        venue: CANON,
        symbol: SYMBOL.into(),
        interval: vike_marketdata::test_support::bar_interval(INTERVAL),
        bar: crashing_bar(),
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    }));
    assert_eq!(core.engine(0).client.bars.len(), 1, "the default account's book is clocked");
    assert_eq!(
        core.engine(1).client.bars.len(),
        1,
        "…and so is the second account's, which is the whole finding"
    );

    // …and on a single-account core it is exactly the one engine the venue lookup answered with,
    // which is what makes the loop at the `on_bar` site byte-identical there.
    let solo = core_of(
        engine(CANON.word(), 1_000.0),
        Vec::new(),
        CoreConfig { seed_cash: 1_000.0, ..CoreConfig::default() },
    );
    assert_eq!(solo.engines_of_venue(CANON), vec![0]);
}

/// **THE ACCOUNT-AGGREGATE EXPOSURE CEILING IS SPENT PER ACCOUNT, THROUGH THE REAL ROUTING** —
/// `vike_model::RiskLimits::max_account_exposure`, driven where the account-to-engine resolution
/// actually happens.
///
/// The exec-crate suite (`crates/vike-execution/tests/risk/risk_account_ceiling.rs`'s
/// `a_labelled_second_account_of_one_venue_has_its_own_budget`) can only show that two ENGINES
/// carry two budgets, because the fold reads one engine's own book and nothing above it. The
/// property an operator actually depends on is one layer up and lives here: the order a mount mints
/// is judged against the ceiling of the account THAT MOUNT NAMES. A misroute — the `(venue, symbol)`
/// first-match this module exists to have deleted — would spend the wrong account's budget, and
/// every assertion in the exec suite would still pass.
///
/// The DEFAULT account is loaded past its ceiling in a symbol NEITHER mount trades, so the refusal
/// can only come from the account aggregate: the per-symbol lane sees a flat `BTCUSDT` book on both
/// engines and both orders are the identical size. `ALT` holds nothing, so its order must be
/// ADMITTED — the arm that stops this passing against a ceiling armed at zero, or against a lane
/// that refuses everything once it is set.
#[test]
fn each_account_spends_its_own_share_of_the_account_exposure_ceiling() {
    /// Small enough that the loaded account is over it and the clean one is not, at the size the
    /// `Prober` mount submits (1 @ 100).
    const CEILING: f64 = 150.0;
    /// A symbol NEITHER mount trades, so what it loads is account exposure and nothing else.
    const OTHER: &str = "ETHUSDT";

    /// ⚠ **`Account::new`'s first argument is the contract MULTIPLIER, not cash** — the trap
    /// `crates/vike-core/src/runtime/apply.rs`'s combo tests also record. [`engine`] above passes
    /// the seed there, which is harmless for a test that judges no notional; every lane this
    /// ceiling touches multiplies by it, so a `1_000.0` multiplier would make a 1-lot order
    /// 100 000 of exposure and no sane ceiling could tell the two accounts apart. Hence `1.0`.
    fn engine_capped(route_key: &str) -> Engine<RecordingClient<OrderSessions>> {
        let mut e = Engine::new(
            Account::new(1.0, CANON, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits { max_account_exposure: Some(CEILING), ..RiskLimits::new() }),
            RecordingClient::<OrderSessions>::default(),
            CANON,
            SYMBOL,
        );
        e.share_sessions(vike_order_sessions::test_support::table());
        e.route_key = vike_execution::testing::account_key(route_key);
        e.collect_applied_fills = true;
        e
    }

    let seen = Arc::new(TestMutex::new(Vec::new()));
    let config = CoreConfig {
        seed_cash: 1_000.0,
        strategy: Some(mount("default", Some(default_account()), "m-default", &seen)),
        extra_mounts: vec![mount("alt", Some(alt()), "m-alt", &seen)],
        ..CoreConfig::default()
    };
    let mut core =
        core_of(engine_capped(CANON.word()), vec![(2_000.0, engine_capped("binance#ALT"))], config);
    assert_eq!(core.hot.mount_engine, vec![0, 1], "precondition: one mount per account");

    // Load the DEFAULT account past its ceiling: 2 × 100 = 200 against 150. Priced on BOTH stores,
    // so no resolver arm can move the number under test.
    {
        let e = core.engine_mut(0);
        e.account.positions.insert(
            (vike_model::InstrumentKey::new(CANON, OTHER), vike_model::events::PositionSide::Both),
            vike_execution::PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
        );
        e.account.set_mark_from(CANON, OTHER, 100.0, vike_execution::MarkSource::VenueMark, 0);
        e.price_board.set_mark(vike_model::InstrumentKey::new(CANON, OTHER), 100.0, 1);
    }

    core.drive_strategy_feed_status(CANON, SYMBOL.into(), FeedStatus::Disconnected);

    let both_ran = seen.lock().unwrap().len();
    assert_eq!(both_ran, 2, "precondition: both mounts were driven, or neither result means much");
    assert!(
        core.engine(0).client.submissions.is_empty(),
        "the loaded account is over its ceiling and must refuse its own mount's order: {:?}",
        core.engine(0).client.submissions
    );
    assert_eq!(
        core.engine(1).client.submissions.len(),
        1,
        "…and `ALT`'s identical order must still reach the venue: one account's exposure may not \
         spend another account's ceiling, and a misroute here would show up as this order being \
         judged against the loaded book"
    );
}

/// **A LANE TWIN AND ITS PARENT ARE BOUNDED BY ONE CEILING** (`Engine::exposure_partner`,
/// `CoreThread::refresh_exposure_pairs`): two engines of one venue over one account row, the ceiling armed
/// on both. Each order is judged against its own book plus the PARTNER's last handed-over figure, so the
/// pair cannot spend the ceiling twice (it could: 2x, decision 0184).
///
/// Every refusal below is paired with the control that admits the same order: before the first refresh
/// the partner's figure is `0.0` and the twin's order goes through, so the later refusal is the partner's
/// book alone (own 40 + 40 projected is inside 150; the pair is not).
#[test]
fn a_lane_twin_and_its_parent_spend_one_account_ceiling() {
    const CEILING: f64 = 150.0;
    const OTHER: &str = "ETHUSDT";
    fn capped(route_key: &str) -> Engine<RecordingClient<OrderSessions>> {
        let mut e = Engine::new(
            Account::new(1.0, CANON, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits { max_account_exposure: Some(CEILING), ..RiskLimits::new() }),
            RecordingClient::<OrderSessions>::default(),
            CANON,
            SYMBOL,
        );
        e.share_sessions(vike_order_sessions::test_support::table());
        e.route_key = vike_execution::testing::account_key(route_key);
        e.account.set_mark_from(CANON, SYMBOL, 100.0, vike_execution::MarkSource::VenueMark, 0);
        e.price_board.set_mark(vike_model::InstrumentKey::new(CANON, SYMBOL), 100.0, 1);
        e
    }
    let order = |order_client_id: &str| {
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key(order_client_id),
            venue: CANON,
            symbol: SYMBOL.into(),
            side: 1,
            qty: 0.4,
            order_type: vike_model::OrderType::Limit,
            price: Some(100.0),
            ..Default::default()
        }))
    };
    let mut parent = capped(CANON.word());
    // The parent holds 1 @ 100 of a symbol the orders below do not trade, priced on both stores.
    parent.account.positions.insert(
        (vike_model::InstrumentKey::new(CANON, OTHER), vike_model::events::PositionSide::Both),
        vike_execution::PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    parent.account.set_mark_from(CANON, OTHER, 100.0, vike_execution::MarkSource::VenueMark, 0);
    parent.price_board.set_mark(vike_model::InstrumentKey::new(CANON, OTHER), 100.0, 1);
    let mut twin = capped("binance#PERP");
    twin.exposure_partner =
        Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(CANON));
    let mut core = core_of(parent, vec![(1_000.0, twin)], CoreConfig::default());
    let go = |core: &mut CoreThread<RecordingClient<OrderSessions>>,
              order_client_id: &str,
              engine: usize| {
        core.apply_intent_routed(
            order(order_client_id),
            1,
            OrderCancelIntent::Unspecified,
            EngineRoute::Engine(engine),
        );
    };

    // CONTROL: no figure handed over yet, so the twin's order (own 0 + 40 projected) is admitted and
    // rests (40 of live order).
    go(&mut core, "t-1", 1);
    assert_eq!(core.engine(1).client.submissions.len(), 1, "the control order is admitted");

    // The TIMER does it (armed because an engine names a partner; due a tick after its arming).
    assert!(core.any_exposure_partner());
    core.arm_exposure_pair_timer(0);
    assert!(
        core.cold.exposure_pair_armed && !core.cold.timers.is_empty(),
        "the pair timer is armed"
    );
    core.drive_due_timers(2_000);
    assert_eq!(core.engine(1).sibling_exposure, 100.0, "the twin is handed the parent's book");
    assert_eq!(core.engine(0).sibling_exposure, 40.0, "the parent is handed the twin's live order");

    // The twin: own 40 live + the parent's 100 + 40 projected = 180 > 150. Alone it would be 80.
    go(&mut core, "t-2", 1);
    assert_eq!(core.engine(1).client.submissions.len(), 1, "the pair is over the one ceiling");
    // The parent: own 100 + the twin's 40 + 40 projected = 180 > 150. Alone it would be 140.
    go(&mut core, "p-1", 0);
    assert!(core.engine(0).client.submissions.is_empty(), "…from the parent's side too");

    // A partner this core does not run counts nothing: the figure goes back to 0.0.
    core.engine_mut(1).exposure_partner =
        Some(vike_execution::testing::account_key("binance#GONE"));
    core.refresh_exposure_pairs();
    assert_eq!(core.engine(1).sibling_exposure, 0.0);
}

/// **A LANE TWIN COUNTS ITS PARTNER'S SLOTS** (RISK-10, `Engine::set_sibling_open_positions`): the open-position
/// limits are the ACCOUNT's, so each engine's counts add the partner's last handed-over counts, the way the exposure
/// ceiling above adds its figure. A symbol both engines hold is counted twice (errs high, the spec's §3.3).
///
/// Each refusal is paired with the control that admits it alone: before the first hand-over the twin's entry on
/// `SYMBOL` is admitted, so the later refusals are the partner's slots.
#[test]
fn a_lane_twin_counts_its_partners_slots() {
    const OTHER: &str = "ETHUSDT";
    const THIRD: &str = "SOLUSDT";
    fn limited(route_key: &str) -> Engine<RecordingClient<OrderSessions>> {
        let mut e = Engine::new(
            Account::new(1.0, CANON, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits { open_positions_max: Some(2), ..RiskLimits::new() }),
            RecordingClient::<OrderSessions>::default(),
            CANON,
            SYMBOL,
        );
        e.share_sessions(vike_order_sessions::test_support::table());
        e.route_key = vike_execution::testing::account_key(route_key);
        e.set_extra_symbols(vec![THIRD.into()]);
        e
    }
    let order = |order_client_id: &str, symbol: &str| {
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key(order_client_id),
            venue: CANON,
            symbol: symbol.into(),
            side: 1,
            qty: 0.4,
            order_type: vike_model::OrderType::Limit,
            price: Some(100.0),
            ..Default::default()
        }))
    };
    let mut parent = limited(CANON.word());
    // The parent holds a symbol the orders below do not trade.
    parent.account.positions.insert(
        (vike_model::InstrumentKey::new(CANON, OTHER), vike_model::events::PositionSide::Both),
        vike_execution::PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    let mut twin = limited("binance#PERP");
    twin.exposure_partner =
        Some(vike_model::accounts::account_keys::AccountRef::sole_account_of(CANON));
    let mut core = core_of(parent, vec![(1_000.0, twin)], CoreConfig::default());
    let go = |core: &mut CoreThread<RecordingClient<OrderSessions>>,
              id: &str,
              symbol: &str,
              engine: usize| {
        core.apply_intent_routed(
            order(id, symbol),
            1,
            OrderCancelIntent::Unspecified,
            EngineRoute::Engine(engine),
        );
    };

    // CONTROL: no counts handed over yet, so the twin's entry on SYMBOL is admitted and rests.
    go(&mut core, "t-1", SYMBOL, 1);
    assert_eq!(core.engine(1).client.submissions.len(), 1, "the control order is admitted");

    core.arm_exposure_pair_timer(0);
    core.drive_due_timers(2_000);
    let one_long = vike_risk::RiskOpenPositions { all: 1, long: 1, short: 0 };
    assert_eq!(core.engine(1).sibling_open_positions(), one_long, "the parent's OTHER");
    assert_eq!(core.engine(0).sibling_open_positions(), one_long, "the twin's resting buy");

    // The twin: its own SYMBOL + the parent's OTHER, so THIRD would be a third symbol. Alone it is the second.
    go(&mut core, "t-2", THIRD, 1);
    assert_eq!(core.engine(1).client.submissions.len(), 1, "the pair holds both slots");
    // The parent: its own OTHER + the twin's SYMBOL, counted though the order is on SYMBOL (errs high).
    go(&mut core, "p-1", SYMBOL, 0);
    assert!(core.engine(0).client.submissions.is_empty(), "…from the parent's side too");

    // A partner this core does not run counts nothing.
    core.engine_mut(1).exposure_partner =
        Some(vike_execution::testing::account_key("binance#GONE"));
    core.refresh_exposure_pairs();
    assert_eq!(core.engine(1).sibling_open_positions(), vike_risk::RiskOpenPositions::default());
}

// ---------------------------------------------------------------------------------------------
// THE PANIC BUTTON — the operator's own verb, and the one that names an EXCHANGE rather than a
// book.
//
// Everything above is about an order that belongs to ONE account and had to learn to say so.
// `OrderIntent::MarketExit { venue: Some(v) }` naming NO account is the opposite shape: the
// operator named an exchange and no book of it (the shape every DOM click, tradehub ticket and
// CLI verb had before the reducing verbs could carry an account — see the section at the end),
// and naming the exchange IS naming every book on it. The verb lowered both of its legs as if the
// venue named one account instead.
// ---------------------------------------------------------------------------------------------

/// ⚠ **THE PANIC BUTTON REACHES THE BOOK IT READ** — a venue-scoped `MarketExit` on TWO ACCOUNTS OF
/// ONE EXCHANGE flattens each account's own position and cancels each account's own orders.
///
/// # The two legs, and both were mis-routed
///
/// * **FLATTEN.** `CoreThread::market_exit_flatten_legs` walks engine by engine and reads each
///   position out of a SPECIFIC engine — and then emitted an `OrderIntent::Flatten { venue,
///   symbol }`, which carries no account, so the index it had in hand died on the line that built
///   the leg. Downstream `engine_index_for_sole_account_of` resolves a venue to that
///   venue's DEFAULT account, so on this core the two positions produced BYTE-IDENTICAL intents
///   and both landed on engine 0: `Flatten` re-resolves the size at apply time, so the default
///   account was sold twice — the second leg REVERSING the position the first had just closed —
///   while `ALT` was never flattened at all.
/// * **MASS-CANCEL.** The exit's own cancel leg lowers as `MassCancel { venue: Some(v) }`, and
///   that arm resolved ONE engine through `CoreThread::route_of`, whose fallback is the same
///   default account. So the venue-scoped exit flattened BOTH books (badly) and cancelled NOTHING
///   on one of them, leaving `ALT`'s resting order live and free to fill straight after the
///   flatten and put the operator back in — from the button they pressed to get out.
///
/// # ⚠ How this differs from the test whose NAME says it already covers this
///
/// `crates/vike-core/src/runtime/tests/apply/market_exit.rs`'s
/// `market_exit_walks_every_engine_and_routes_each_flatten_to_its_own` mounts `"sim"`
/// and `"bin"` — TWO EXCHANGES. Each leg's own venue STRING names its engine there, so the payload
/// route resolves it correctly with no index at all: that test proves the cross-VENUE walk and
/// could not have failed on this one. The distinction is the whole reason this file exists — both
/// engines here carry the canonical venue [`CANON`] and differ only in `route_key`, and both hold
/// the same [`SYMBOL`], so the two legs are indistinguishable as strings and only the engine index
/// can separate them.
///
/// The two positions are deliberately OPPOSITE and of DIFFERENT sizes: a leg that lands on the
/// wrong book is then a position INCREASE of the wrong quantity rather than a benign no-op, and
/// each assertion below names a side and a size that only its own account's book can produce.
#[test]
fn a_venue_scoped_market_exit_reaches_each_account_of_the_exchange() {
    let seen = Arc::new(TestMutex::new(Vec::new()));
    let mut core = spread_core(&seen);
    assert!(
        core.rare & RARE_MULTI_ACCOUNT != 0,
        "the harness must actually be two accounts of one exchange"
    );
    assert_eq!(core.engines_of_venue(CANON), vec![0, 1], "…and the exchange must own both of them");

    // ONE RESTING ORDER PER ACCOUNT, each minted by that account's own mount through the real
    // choke point — so "each account's own orders" is a fact about the core, not about the harness.
    core.drive_strategy_feed_status(CANON, SYMBOL.into(), FeedStatus::Disconnected);
    let resting_default = core.engine(0).client.submissions[0].order_client_id;
    let resting_alt = core.engine(1).client.submissions[0].order_client_id;
    assert_ne!(resting_default, resting_alt, "two orders, or the cancel assertions say nothing");

    // …and ONE POSITION PER ACCOUNT, opposite sides and different sizes.
    set_position(&mut core.hot.engine, 2.0, 100.0);
    set_position(&mut core.hot.extra_engines[0].1, -3.0, 100.0);

    // THE BUTTON: an external command, which can name no account.
    core.apply_intent(OrderIntent::MarketExit { venue: Some(CANON), account: None }, 2);

    // ── the CANCEL leg: each account's own book, and only its own.
    assert_eq!(
        core.engine(0).client.cancels,
        vec![vike_order_sessions::test_support::name(resting_default).to_string()],
        "the default account's resting order is cancelled"
    );
    assert_eq!(
        core.engine(1).client.cancels,
        vec![vike_order_sessions::test_support::name(resting_alt).to_string()],
        "…and so is `ALT`'s, which the venue's default-account routing left resting behind a \
         flatten — free to fill and put the operator straight back in"
    );

    // ── the FLATTEN legs: `(side, qty)` per reduce-only close, per account. The resting limits are
    // filtered out, so what is left is exactly what this verb minted.
    assert_eq!(
        closes(core.engine(0)),
        vec![(-1, 2.0)],
        "the default account is closed ONCE, for its OWN long — two entries here is the defect: \
         the second leg re-resolves the same size and reverses the position"
    );
    assert_eq!(
        closes(core.engine(1)),
        vec![(1, 3.0)],
        "…and `ALT`'s own short is bought back on `ALT`'s book, at `ALT`'s size"
    );
}

/// The reduce-only closes one engine's client was handed, as `(side, qty)` — the resting limits
/// filtered out, so what is left is exactly what a market exit minted there.
pub(crate) fn closes(e: &Engine<RecordingClient<OrderSessions>>) -> Vec<(i32, f64)> {
    e.client.submissions.iter().filter(|o| o.reduce_only).map(|o| (o.side, o.qty)).collect()
}

/// The same verb UNSCOPED, on the same core: `MarketExit { venue: None }` still reaches every
/// engine, which is the property that must SURVIVE the fix rather than be traded for it.
///
/// The panic button may never require an argument — naming the whole set IS naming the target — so
/// this is the guard against "fixing" the venue-scoped case by making the scope mandatory.
#[test]
fn an_unscoped_market_exit_still_reaches_every_engine() {
    let seen = Arc::new(TestMutex::new(Vec::new()));
    let mut core = spread_core(&seen);

    core.drive_strategy_feed_status(CANON, SYMBOL.into(), FeedStatus::Disconnected);
    set_position(&mut core.hot.engine, 2.0, 100.0);
    set_position(&mut core.hot.extra_engines[0].1, -3.0, 100.0);

    core.apply_intent(OrderIntent::MarketExit { venue: None, account: None }, 2);

    assert_eq!(core.engine(0).client.cancels.len(), 1, "the default account's order is cancelled");
    assert_eq!(core.engine(1).client.cancels.len(), 1, "…and so is `ALT`'s");
    assert_eq!(closes(core.engine(0)), vec![(-1, 2.0)], "the default account is flattened once");
    assert_eq!(closes(core.engine(1)), vec![(1, 3.0)], "…and `ALT` once, on its own side and size");
}

/// **A venue-scoped exit a LABELLED MOUNT issued stays on that mount's own book** — the other half
/// of the scope, and the thing a blanket "always fan over every account" would have broken.
///
/// An operator's exit names an exchange and means every account of it. A STRATEGY's does not: the
/// mount named its account at assemble, so `EngineRoute::Mount` carries it, and closing the
/// operator's other book because a strategy asked to get out of its own would be the mirror-image
/// defect. `CoreThread::exit_scope_engines` keeps the one-engine answer wherever the caller
/// actually named a book.
#[test]
fn a_labelled_mounts_own_market_exit_does_not_reach_the_other_account() {
    let seen = Arc::new(TestMutex::new(Vec::new()));
    let mut core = spread_core(&seen);

    core.drive_strategy_feed_status(CANON, SYMBOL.into(), FeedStatus::Disconnected);
    set_position(&mut core.hot.engine, 2.0, 100.0);
    set_position(&mut core.hot.extra_engines[0].1, -3.0, 100.0);

    // Mount 1 is the `ALT` mount (`spread_core`'s `extra_mounts`), so this is `ALT` asking to get
    // out of `binance` — its own `binance`.
    core.apply_intent_routed(
        OrderIntent::MarketExit { venue: Some(CANON), account: None },
        2,
        OrderCancelIntent::Unspecified,
        EngineRoute::Mount(1),
    );

    assert!(
        core.engine(0).client.cancels.is_empty(),
        "the default account's book is not the strategy's to cancel"
    );
    assert_eq!(
        closes(core.engine(0)),
        Vec::<(i32, f64)>::new(),
        "…nor its position the strategy's to close"
    );
    assert_eq!(core.engine(1).client.cancels.len(), 1, "`ALT` cancels its own");
    assert_eq!(
        closes(core.engine(1)),
        vec![(1, 3.0)],
        "…and flattens its own short, at its own size"
    );
}
