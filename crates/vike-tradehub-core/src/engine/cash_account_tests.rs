//! **A CASH account books every symbol `Cash`, in live and in paper, and holds no derivative** (decision 0338): the
//! mount over a scripted venue and the paper engine, judged on the engine it builds.
//!
//! | test | what would be true without it |
//! |---|---|
//! | [`the_owners_example_is_refused_alike_in_live_and_in_paper`] | a cash brokerage account's short or over-cash buy admitted by the core (live: refused late by the broker; paper: FILLED) |
//! | [`a_second_over_cash_buy_is_refused_on_paper_once_the_first_one_fills`] | the paper book spending the $1000 twice once the first buy's shares are held |
//! | [`a_ticker_admitted_at_runtime_on_a_cash_account_is_cash`] | a second ticker the door admits on a cash account shorted, or bought past the cash |
//! | [`a_cross_or_unstated_account_mounts_exactly_as_before`] | the column moving an existing alpaca, ibkr or crypto mount, or `Cross` forcing `Cross` onto a spot pair |
//! | [`a_cash_account_states_cash_for_every_leg_and_margins_at_1x`] | a declared leg left `Cross`, or a profile's `leverage_max` letting the gate lend a cash account |
//! | [`a_perpetual_or_a_future_on_a_cash_account_is_refused_at_mount_by_id`] | a cash account running a margined derivative, the venue being asked first, or the refusal read as a venue that did not connect (and retried) |

use std::collections::{BTreeMap, HashSet};
use vike_order_sessions::OrderSessions;

use vike_config::ArmingAccount;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::{FillEvent, PositionSide, TradeId};
use vike_model::{
    AccountTier, ArmingBlock, GridSource, MarginMode, RefusalOrderDenial, Venue,
    VenueAdapterDeclarationView,
};
use vike_order_sessions::test_support::key;

use crate::test_support::doubles::NoopClient;
use crate::test_support::risk::budget;
use crate::{
    AdapterBind, AdapterEnv, AdapterPolicy, ArmingRow, ArmingTable, EngineError,
    RefusalTradehubCoreMountId, VenueBackendScript, VenueBackendScriptCall,
    make_engine_for_account,
};

type EngineBoxed = vike_execution::Engine<
    Box<dyn vike_execution::ExecutionClient<Sessions = OrderSessions> + Send>,
>;

/// The owner's stock and its price (2026-12-21): a cash alpaca account holding $1000, AAPL at $200.
const AAPL: &str = "AAPL";
const PRICE: f64 = 200.0;
const CASH: f64 = 1_000.0;

/// A table that arms the default account of `venue` at `tier`.
fn table_at(venue: &'static str, tier: AccountTier) -> ArmingTable {
    let facts = BTreeMap::from([(
        venue.to_string(),
        VenueAdapterDeclarationView {
            adapter_present: true,
            addresses_accounts: true,
            takes_reconcile_trigger: false,
            grid_source: GridSource::NoGrid,
            clock_declaration_word: vike_model::ClockDeclarationKind::NotWired,
        },
    )]);
    let row = ArmingRow {
        arming: ArmingAccount {
            venue: Venue::from_word(venue).expect("a roster venue"),
            label: AccountLabel::Default,
            tier: Some(tier),
            effective: Some(tier),
            block: ArmingBlock::None,
            account_ids: vec![1],
        },
        book: None,
    };
    ArmingTable::new(facts, vec![row])
}

/// The default account of `venue`: one ACTIVE row at `tier` stating `margin_mode`.
fn policy_of(venue: &str, tier: AccountTier, margin_mode: Option<MarginMode>) -> AdapterPolicy {
    let row = vike_secrets::AccountRow {
        margin_mode,
        ..vike_secrets::account_row(1, venue, tier, None, true)
    };
    AdapterPolicy::default().with_account_row(row)
}

/// What the mount of `venue`'s default account at `tier` on `symbol` (and `legs`) gives under `policy` and `risk`,
/// with every venue call the start made.
fn mount_under(
    venue: &'static str,
    tier: AccountTier,
    (symbol, legs): (&str, &[String]),
    policy: &AdapterPolicy,
    risk: &vike_model::ProfileRisk,
) -> (Result<EngineBoxed, EngineError>, Vec<VenueBackendScriptCall>) {
    let table = table_at(venue, tier);
    let bind = AdapterBind {
        client: Box::new(NoopClient),
        reconcile: None,
        bound_tier: tier,
        grid: None,
        contract_value: None,
        margin_mode: None,
        leg_grids: Vec::new(),
        leverage_cap: None,
        account_currency: None,
        native_time_release: false,
        broker_code_len: 0,
        mount_symbol: None,
    };
    let route_key = vike_model::accounts::account_keys::route_key_of(venue, &AccountLabel::Default);
    let backend = VenueBackendScript::new(table.clone()).script_start(&route_key, Ok(bind));
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let mut env = AdapterEnv::new(&backend, &table, &tx, &mut live);
    env.risk_profile = Some(risk);
    env.policy = Some(policy);
    let built = make_engine_for_account(&mut env, venue, symbol, &AccountLabel::Default, legs)
        .map(|(engine, _)| engine);
    (built, backend.calls())
}

/// [`mount_under`] with the default budget, the engine or a panic.
fn mount(
    venue: &'static str,
    tier: AccountTier,
    symbol: &str,
    legs: &[String],
    margin_mode: Option<MarginMode>,
) -> EngineBoxed {
    let policy = policy_of(venue, tier, margin_mode);
    match mount_under(venue, tier, (symbol, legs), &policy, &budget()).0 {
        Ok(engine) => engine,
        Err(other) => panic!("{venue} {symbol} at {tier}: the start built no engine: {other}"),
    }
}

/// The denial `engine` answers a limit order of `qty` AAPL at [`PRICE`] on `side` with, or `None` when it lets it by.
fn verdict(engine: &mut EngineBoxed, id: &str, side: i32, qty: f64) -> Option<RefusalOrderDenial> {
    verdict_on(engine, AAPL, id, side, qty)
}

/// [`verdict`] on `symbol`.
fn verdict_on(
    engine: &mut EngineBoxed,
    symbol: &str,
    id: &str,
    side: i32,
    qty: f64,
) -> Option<RefusalOrderDenial> {
    let request = vike_model::OrderRequest {
        order_client_id: key(id),
        venue: Venue::Alpaca,
        symbol: symbol.into(),
        side,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(PRICE),
        ..Default::default()
    };
    let mut outbox = vike_execution::EventBusOutbox::default();
    engine.submit_order(&request, 1_000, &mut outbox);
    outbox.0.iter().find_map(|event| match event {
        vike_model::events::Event::OrderDenied(denied) => {
            Some(denied.denial.expect("a denial of this build states its type"))
        }
        _ => None,
    })
}

/// The fill of `qty` AAPL bought at [`PRICE`], folded into `engine`'s account.
fn bought(engine: &mut EngineBoxed, qty: f64) {
    let fill = FillEvent {
        trade_id: TradeId::prefixed("t-", AAPL),
        order_client_id: Default::default(),
        venue: Venue::Alpaca,
        symbol: AAPL.into(),
        side: 1,
        last_qty: qty,
        last_price: PRICE,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 0,
        mark_price: None,
        position_side: PositionSide::Both,
    };
    assert!(engine.account.apply_fill(&fill).applied(), "the account folds the fill");
}

/// The order `id` the engine let by, acknowledged and FILLED whole at [`PRICE`] by the venue (`qty` AAPL bought): the
/// events a venue sends, folded as the node folds them.
fn filled(engine: &mut EngineBoxed, id: &str, qty: f64) {
    use vike_model::events::{Event, OrderAccepted, OrderFilled, OrderSubmitted};
    let fill = FillEvent {
        trade_id: TradeId::prefixed("t-", id),
        order_client_id: key(id),
        venue: Venue::Alpaca,
        symbol: AAPL.into(),
        side: 1,
        last_qty: qty,
        last_price: PRICE,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 0,
        mark_price: Some(PRICE),
        position_side: PositionSide::Both,
    };
    let mut bus = vike_execution::EventBus::new();
    for event in [
        Event::OrderSubmitted(OrderSubmitted { order_client_id: key(id), timestamp: 0 }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key(id),
            venue_order_id: Some("v-1".into()),
            timestamp: 0,
        }),
        // The bare fill moves the book; its wrap moves the order (`Engine::on_event`).
        Event::Fill(fill.clone()),
        Event::OrderFilled(OrderFilled { order_client_id: key(id), fill, timestamp: 0 }),
    ] {
        bus.publish(event, engine);
    }
    assert_eq!(engine.registry[&key(id)].status, vike_model::OrderStatus::Filled, "{id}");
}

/// **The owner's example (2026-12-21), on the live core path and on paper**: a cash alpaca account holds $1000 and
/// AAPL trades at $200. Buy 10 is refused (it needs $2000), buy 5 is admitted, and once the 5 are held a sell of 6
/// is refused (no short). The verdicts are the same on both paths; the sell is refused by the one spot sell rule on
/// both, the buy by the core's cash rule on paper (`RefusalOrderDenial::CashOverbuy`) and by the buying-power gate at
/// the cash account's 1x live (`InsufficientMargin`: the core judges no live cash buy, decision 0338's known gap).
#[test]
fn the_owners_example_is_refused_alike_in_live_and_in_paper() {
    let mut verdicts = Vec::new();
    for tier in [AccountTier::Demo, AccountTier::Paper] {
        let mut engine = mount("alpaca", tier, AAPL, &[], Some(MarginMode::Cash));
        assert_eq!(engine.account.default_margin_mode_of(AAPL), MarginMode::Cash, "{tier}");
        engine.equity_seed = CASH;
        let buy_10 = verdict(&mut engine, "buy-10", 1, 10.0);
        let buy_5 = verdict(&mut engine, "buy-5", 1, 5.0);
        bought(&mut engine, 5.0);
        let held = engine.snapshot_state().account.positions;
        assert_eq!(
            held.iter().map(|(_, p)| (p.size, p.margin_mode)).collect::<Vec<_>>(),
            [(5.0, MarginMode::Cash)],
            "{tier}: the 5 shares are held as a cash holding"
        );
        let sell_6 = verdict(&mut engine, "sell-6", -1, 6.0);
        let named = if tier == AccountTier::Paper {
            RefusalOrderDenial::CashOverbuy
        } else {
            RefusalOrderDenial::InsufficientMargin
        };
        assert_eq!(buy_10, Some(named), "{tier}: buy 10 needs $2000 and is refused");
        assert_eq!(buy_5, None, "{tier}: buy 5 is paid for by the $1000");
        assert_eq!(sell_6, Some(RefusalOrderDenial::CashOversell), "{tier}: 5 held, no short");
        verdicts.push((buy_10.is_some(), buy_5.is_some(), sell_6.is_some()));
    }
    assert_eq!(verdicts[0], verdicts[1], "live and paper agree");

    // The same account as a margin account (nothing stated) may still go short on paper, as before; the cash one
    // may not sell a share it does not hold.
    for (mode, denial) in
        [(None, None), (Some(MarginMode::Cash), Some(RefusalOrderDenial::CashOversell))]
    {
        let mut engine = mount("alpaca", AccountTier::Paper, AAPL, &[], mode);
        engine.equity_seed = CASH;
        assert_eq!(verdict(&mut engine, "short-1", -1, 1.0), denial, "{mode:?}");
    }
}

/// **The owner's example, the second buy, on paper (review of #4647, item 3)**: the $1000 account buys 5 AAPL at $200,
/// the venue fills the order, and a second buy of 5 needs $1000 the account no longer holds; refused by the core's one
/// cash rule (`RefusalOrderDenial::CashOverbuy`). Live, the core refuses an over-cash buy only from flat, and this
/// second one meets only the broker (decision 0338's known gap; its follow-up, `2026-12-22-live-cash-buy-spec.md`,
/// adds the live twin of this test as its acceptance test).
#[test]
fn a_second_over_cash_buy_is_refused_on_paper_once_the_first_one_fills() {
    let mut engine = mount("alpaca", AccountTier::Paper, AAPL, &[], Some(MarginMode::Cash));
    engine.equity_seed = CASH;
    assert_eq!(verdict(&mut engine, "buy-5", 1, 5.0), None, "the first 5 are paid for");
    filled(&mut engine, "buy-5", 5.0);
    let held = engine.snapshot_state().account.positions;
    assert_eq!(
        held.iter().map(|(_, p)| (p.size, p.margin_mode)).collect::<Vec<_>>(),
        [(5.0, MarginMode::Cash)],
        "the 5 shares are held as a cash holding"
    );
    assert_eq!(
        verdict(&mut engine, "buy-5-again", 1, 5.0),
        Some(RefusalOrderDenial::CashOverbuy),
        "the $1000 is spent on the first 5"
    );
    assert_eq!(
        verdict(&mut engine, "sell-6", -1, 6.0),
        Some(RefusalOrderDenial::CashOversell),
        "5 held, no short"
    );
    assert_eq!(verdict(&mut engine, "sell-5", -1, 5.0), None, "what is held sells");
}

/// **A ticker the door admits at runtime on a cash account is `Cash`** (review of #4647, item 2): the node's
/// admission of a cash account's symbol states `Cash` (`vike-tradehub`'s `TradeLeaseRegistry`, its
/// `with_account_terms`), and the engine then refuses a short of it and, from flat, a buy past the cash, on the live
/// core path and on paper. The same admission stating nothing (a margin account's) lets the short by, as before.
#[test]
fn a_ticker_admitted_at_runtime_on_a_cash_account_is_cash() {
    let admission = |engine: &EngineBoxed, margin_mode| vike_execution::SymbolAdmission {
        route_key: engine.route_key,
        symbol: "MSFT".to_string(),
        grid: vike_model::SymbolGrid {
            tick_size: Some(0.01),
            lot_size: Some(1.0),
            ..vike_model::SymbolGrid::default()
        },
        contract_value: None,
        initial_mark: Some(PRICE),
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: Some(1.0),
        release: false,
        margin_mode,
    };
    for tier in [AccountTier::Demo, AccountTier::Paper] {
        let mut engine = mount("alpaca", tier, AAPL, &[], Some(MarginMode::Cash));
        engine.equity_seed = CASH;
        let admitted = admission(&engine, Some(MarginMode::Cash));
        let outcome = engine.admit_symbol(&admitted);
        assert_eq!(outcome, vike_execution::AdmitOutcome::Admitted, "{tier}");
        assert_eq!(engine.account.default_margin_mode_of("MSFT"), MarginMode::Cash, "{tier}");
        let short = verdict_on(&mut engine, "MSFT", "short-1", -1, 1.0);
        assert_eq!(short, Some(RefusalOrderDenial::CashOversell), "{tier}: no short");
        // refused under the owner's example's names (`the_owners_example_is_refused_alike_in_live_and_in_paper`)
        let named = if tier == AccountTier::Paper {
            RefusalOrderDenial::CashOverbuy
        } else {
            RefusalOrderDenial::InsufficientMargin
        };
        let overbuy = verdict_on(&mut engine, "MSFT", "buy-10", 1, 10.0);
        assert_eq!(overbuy, Some(named), "{tier}: $2000 of $1000");

        let mut margin = mount("alpaca", tier, AAPL, &[], None);
        margin.equity_seed = CASH;
        let admitted = admission(&margin, None);
        let outcome = margin.admit_symbol(&admitted);
        assert_eq!(outcome, vike_execution::AdmitOutcome::Admitted, "{tier}");
        let short = verdict_on(&mut margin, "MSFT", "short-1", -1, 1.0);
        assert_eq!(short, None, "{tier}: a margin account may short it");
    }
}

/// **`Cross` and nothing stated mount exactly as before**: the engine an existing alpaca, ibkr or crypto mount builds
/// (live and paper) is the one it built with no `margin_mode` column, snapshot for snapshot, and `Cross` never forces
/// `Cross` onto a spot pair.
#[test]
fn a_cross_or_unstated_account_mounts_exactly_as_before() {
    for (venue, symbol, mode) in [
        ("alpaca", AAPL, MarginMode::Cross),
        ("ibkr", AAPL, MarginMode::Cross),
        ("binance", "BTCUSDT", MarginMode::Cash),
        ("bybit", "BTCUSDT.P", MarginMode::Cross),
    ] {
        for tier in [AccountTier::Demo, AccountTier::Paper] {
            let unstated = mount(venue, tier, symbol, &[], None);
            let cross = mount(venue, tier, symbol, &[], Some(MarginMode::Cross));
            assert_eq!(
                unstated.snapshot_state(),
                cross.snapshot_state(),
                "{venue} {symbol} {tier}"
            );
            for engine in [&unstated, &cross] {
                assert_eq!(engine.account.default_margin_mode_of(symbol), mode, "{venue} {tier}");
            }
        }
    }
}

/// **A cash account states `Cash` for every symbol its engine trades, the declared legs included, and margins at 1x**
/// whatever a run profile's `leverage_max` says: the buying-power gate must not lend a cash account what it does
/// not hold. The margin account beside it takes the profile's figure, as before.
#[test]
fn a_cash_account_states_cash_for_every_leg_and_margins_at_1x() {
    let legs = ["MSFT".to_string()];
    for tier in [AccountTier::Demo, AccountTier::Paper] {
        let mut engine = mount("alpaca", tier, AAPL, &legs, Some(MarginMode::Cash));
        for symbol in [AAPL, "MSFT"] {
            assert_eq!(engine.account.default_margin_mode_of(symbol), MarginMode::Cash, "{tier}");
        }
        let admitted = engine.snapshot_state().account.admitted_margin_modes;
        assert_eq!(
            admitted.iter().map(|(s, m)| (s.as_str(), *m)).collect::<Vec<_>>(),
            [(AAPL, MarginMode::Cash), ("MSFT", MarginMode::Cash)],
            "{tier}: stated in the snapshot, so a replay and a restore open them `Cash` too"
        );
        // …and in the mount's grid, so a re-admission of the leg that states no mode leaves it `Cash`.
        engine.account.admit_margin_mode("MSFT", None);
        assert_eq!(engine.account.default_margin_mode_of("MSFT"), MarginMode::Cash, "{tier}");
    }
    let lent = vike_model::ProfileRisk { leverage_max: Some(4.0), ..budget() };
    let initial_margin = |mode| {
        let policy = policy_of("alpaca", AccountTier::Demo, mode);
        let (built, _) = mount_under("alpaca", AccountTier::Demo, (AAPL, &[]), &policy, &lent);
        built.expect("an engine").gate.limits.initial_margin_requirement
    };
    assert_eq!(initial_margin(None), Some(0.25), "a margin account: the profile's 4x");
    assert_eq!(initial_margin(Some(MarginMode::Cash)), Some(1.0), "a cash account: 1x");
}

/// **A perpetual or a dated future on a cash account is refused at mount, by its catalog id**, as the mount's own
/// symbol or a declared leg, at `demo` and at `paper`: the account does not run, and no venue is asked to start it.
/// A stock, a spot pair and an option are no such symbol, and a margin account mounts a perpetual as before.
#[test]
fn a_perpetual_or_a_future_on_a_cash_account_is_refused_at_mount_by_id() {
    let refused = |symbol: &str, legs: &[String]| {
        crate::arming::cash_account_refusal("binance", &AccountLabel::Default, symbol, legs)
    };
    for (symbol, legs) in [
        ("BTCUSDT.P", Vec::new()),
        ("BTCUSDT_261225", Vec::new()),
        ("BTCUSDT", vec!["ETHUSDT.P".to_string()]),
    ] {
        let refusal = refused(symbol, &legs).expect("a derivative");
        assert_eq!(refusal.id(), RefusalTradehubCoreMountId::CashAccountDerivative, "{symbol}");
        assert!(
            refusal.rendered().contains("tradehub_core.mount.cash_account_derivative"),
            "{}",
            refusal.rendered()
        );
        for tier in [AccountTier::Demo, AccountTier::Paper] {
            let policy = policy_of("binance", tier, Some(MarginMode::Cash));
            let (built, calls) = mount_under("binance", tier, (symbol, &legs), &policy, &budget());
            match built {
                Err(EngineError::NotRunning(stopped)) => {
                    assert_eq!(stopped.tier, Some(tier), "{symbol} {tier}");
                    assert_eq!(
                        stopped.block,
                        ArmingBlock::CashAccountDerivative,
                        "{symbol} {tier}"
                    );
                    assert!(!stopped.block.venue_not_connected(), "no venue is at fault");
                }
                Ok(_) => panic!("{symbol} at {tier}: a cash account ran a derivative"),
                Err(other) => panic!("{symbol} at {tier}: refused for another reason: {other}"),
            }
            assert!(
                !calls.iter().any(|c| matches!(c, VenueBackendScriptCall::Start { .. })),
                "{symbol} {tier}: refused before the venue is asked"
            );
        }
    }
    for (venue, symbol) in
        [("alpaca", AAPL), ("binance", "BTCUSDT"), ("deribit", "BTC-27DEC26-100000-C")]
    {
        assert!(
            crate::arming::cash_account_refusal(venue, &AccountLabel::Default, symbol, &[])
                .is_none(),
            "{venue} {symbol}"
        );
    }
    let perp = mount("binance", AccountTier::Demo, "BTCUSDT.P", &[], Some(MarginMode::Cross));
    assert_eq!(perp.account.default_margin_mode_of("BTCUSDT.P"), MarginMode::Cross);
}
