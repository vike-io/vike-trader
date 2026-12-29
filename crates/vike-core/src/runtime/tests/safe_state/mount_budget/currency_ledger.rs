//! The mount ledger of a symbol quoted in ANOTHER currency books what the account booked, at each fill's rate.

use super::*;
use vike_order_sessions::OrderSessions;

// ---- multi-currency: the mount ledger books what the ACCOUNT booked ------------------------------
//
// The per-mount ledger folds each attributed fill through `compute_fill_value` with the contract
// value and the commission the ACCOUNT folded that fill with (`AppliedFill::fx`), because re-reading
// them could price the fill at a rate that has since moved and the raw commission may be in the
// symbol's currency. So on a USD account trading a yen-quoted symbol, `Σ mounts + residual ==
// account` must stay exact. Every figure below is a dyadic rational (1/128, 65/8192, whole prices
// and quantities), so each product is exact and the comparisons are `to_bits`, never a tolerance.

/// 128 yen to the dollar, then 65/8192 (about 126.03) after the refresh.
const R1: f64 = 1.0 / 128.0;
const R2: f64 = 65.0 / 8192.0;

/// An `order_client_id_fill` with a commission of `commission` stated in `asset`.
fn priced_fill(
    order_client_id: &str,
    symbol: &str,
    side: i32,
    qty: f64,
    px: f64,
    commission: f64,
    asset: &str,
) -> FillEvent {
    FillEvent {
        commission,
        commission_asset: vike_model::Asset::from_word(asset),
        ..order_client_id_fill(order_client_id, symbol, side, qty, px)
    }
}

/// `USD_JPY` quoted in yen at `rate`, observed at `as_of_ms`, with a mark to open against.
fn jpy_admission(rate: f64, as_of_ms: i64) -> vike_execution::SymbolAdmission {
    vike_execution::SymbolAdmission {
        route_key: vike_execution::testing::account_key("sim"),
        symbol: "USD_JPY".into(),
        grid: vike_model::SymbolGrid {
            tick_size: Some(0.25),
            lot_size: Some(1.0),
            ..vike_model::SymbolGrid::default()
        },
        contract_value: None,
        initial_mark: Some(150.0),
        initial_mark_ms: None,
        quote_currency: vike_model::Asset::from_word("JPY"),
        quote_rate: Some(rate),
        rate_as_of_ms: Some(as_of_ms),
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    }
}

/// A core whose one mount trades `symbol` and hears the fills the engine applies.
fn ledger_core(symbol: &str) -> CoreThread<RecordingClient<OrderSessions>> {
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount(symbol)),
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;
    core
}

/// The mount's four-fill life: it rests an order and is filled long 1000 @ 150 (commission 200 in
/// `open_asset`), then `refresh` runs, then it sells 400 @ 151 (0.25 in USD) and 100 @ 152 (3.0 in
/// BNB, a THIRD currency for the yen account).
fn play_ledger(
    core: &mut CoreThread<RecordingClient<OrderSessions>>,
    symbol: &str,
    open_asset: &str,
    refresh: impl FnOnce(&mut CoreThread<RecordingClient<OrderSessions>>),
) {
    core.drive_strategy_tick_named("sim", symbol, 150.0, 150.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    assert_eq!(core.hot.engine.registry.len(), 1, "the mount's order passed the gate and rests");
    let open = order_client_id_of(core, 0);
    core.hot.bus.publish(
        Event::Fill(priced_fill(open.as_str(), symbol, 1, 1000.0, 150.0, 200.0, open_asset)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();

    refresh(core);

    core.set_mount_of_name(&oid("cA-close1"), 0);
    core.hot.bus.publish(
        Event::Fill(priced_fill("cA-close1", symbol, -1, 400.0, 151.0, 0.25, "USD")),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    core.set_mount_of_name(&oid("cA-close2"), 0);
    core.hot.bus.publish(
        Event::Fill(priced_fill("cA-close2", symbol, -1, 100.0, 152.0, 3.0, "BNB")),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
}

/// `Σ mount rows + residual == account`, exactly: the mount rows are net of commissions, the residual is
/// the account's net realized minus them. Returns the residual's figure.
fn residual_of(core: &CoreThread<RecordingClient<OrderSessions>>) -> f64 {
    let views = core.mount_views();
    let attributed: f64 = views
        .iter()
        .filter(|v| v.kind == vike_execution::MountViewKind::Mount)
        .map(|v| v.realized_pnl)
        .sum();
    let account = &core.hot.engine.account;
    assert_eq!(
        attributed.to_bits(),
        (account.realized_pnl - account.commissions_paid).to_bits(),
        "the mount rows are the whole of the account's net realized PnL"
    );
    views
        .iter()
        .find(|v| v.kind == vike_execution::MountViewKind::Residual)
        .expect("a core with a mount publishes the residual row")
        .realized_pnl
}

/// **The headline.** A USD account, a mount on a yen-quoted symbol: opened at one rate, the rate
/// REFRESHED, then closed in two parts. The ledger of the mount equals the ACCOUNT's booked
/// realized PnL and commissions, bit for bit, and each leg of it was booked at the rate in force when its
/// fill folded: the open commission (200 yen) at `R1`, both closes at `R2`. The BNB commission is left out of
/// BOTH (the account cannot convert it and says so once), never booked at par into either.
#[test]
fn a_mount_ledger_on_a_yen_symbol_books_what_the_account_booked_at_each_fills_rate() {
    let mut core = ledger_core("USD_JPY");
    core.hot.engine.quote_asset = vike_model::Asset::USD;
    core.hot.engine.now_ms = 1_000;
    assert_eq!(
        core.hot.engine.admit_symbol(&jpy_admission(R1, 1_000)),
        vike_execution::AdmitOutcome::Admitted
    );

    play_ledger(&mut core, "USD_JPY", "JPY", |core| {
        core.hot.engine.now_ms = 2_000;
        assert_eq!(
            core.hot.engine.admit_symbol(&jpy_admission(R2, 2_000)),
            vike_execution::AdmitOutcome::Refreshed,
            "a repeat admission with a newer rate is the refresh"
        );
    });

    // The oracle, from the formula: qty * (exit - entry) * unit * rate-at-the-fold, and the commissions
    // each converted at the rate in force at ITS fold.
    let realized = 400.0 * (151.0 - 150.0) * 1.0 * R2 + 100.0 * (152.0 - 150.0) * 1.0 * R2;
    let commissions = 200.0 * R1 + 0.25;
    assert_eq!(realized.to_bits(), 4.760_742_187_5_f64.to_bits(), "the oracle itself");
    assert_eq!(
        commissions.to_bits(),
        1.8125_f64.to_bits(),
        "…and its commissions: 200 yen at 1/128 plus 0.25 USD"
    );

    let account = &core.hot.engine.account;
    assert_eq!(account.realized_pnl.to_bits(), realized.to_bits(), "the account booked the oracle");
    assert_eq!(account.commissions_paid.to_bits(), commissions.to_bits());
    assert_eq!(account.commissions_unconverted(), 1, "the BNB commission was counted as left out");

    let mount = &core.hot.mount_attribution[0];
    assert_eq!(
        mount.realized_pnl.to_bits(),
        account.realized_pnl.to_bits(),
        "mount == account, PnL"
    );
    assert_eq!(
        mount.commissions_paid.to_bits(),
        account.commissions_paid.to_bits(),
        "mount == account, commissions"
    );
    assert_eq!(mount.size.to_bits(), 500.0_f64.to_bits(), "1000 opened, 500 closed");
    assert_eq!(mount.average_price.to_bits(), 150.0_f64.to_bits());
    assert_eq!(
        residual_of(&core).to_bits(),
        0.0_f64.to_bits(),
        "nothing is left to the residual row"
    );

    // What is left of the position is valued at the rate NOW (R2), through the same contract value.
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "USD_JPY"),
        153.0,
        5_000,
    );
    let views = core.mount_views();
    let row = views
        .iter()
        .find(|v| v.kind == vike_execution::MountViewKind::Mount)
        .expect("the mount's row");
    assert_eq!(row.position.to_bits(), 500.0_f64.to_bits());
    assert_eq!(row.unrealized_pnl.to_bits(), ((153.0 - 150.0) * 500.0 * R2).to_bits());
    assert_eq!(row.notional.to_bits(), (500.0 * 153.0 * R2).to_bits());
}

/// **The twin.** The same four fills on a symbol quoted in the account's own currency: no fx book,
/// every commission as the venue stated it (the BNB one included, as it always was), the mount
/// ledger equal to the account's, the residual zero. The legacy path is what it was.
#[test]
fn the_single_currency_twin_books_the_same_fills_as_it_always_did() {
    let mut core = ledger_core("ETHUSDT");
    core.hot.engine.set_extra_symbols(vec!["ETHUSDT".into()]);

    play_ledger(&mut core, "ETHUSDT", "USDT", |_| {});

    let account = &core.hot.engine.account;
    assert!(!account.has_foreign_quote(), "no foreign-quoted symbol: the fx book never existed");
    assert_eq!(account.commissions_unconverted(), 0);
    let realized: f64 = 400.0 * (151.0 - 150.0) * 1.0 + 100.0 * (152.0 - 150.0) * 1.0;
    assert_eq!(account.realized_pnl.to_bits(), realized.to_bits(), "600 of price PnL at unit 1.0");
    assert_eq!(
        account.commissions_paid.to_bits(),
        (200.0 + 0.25 + 3.0_f64).to_bits(),
        "every commission as stated, whatever its asset"
    );
    let mount = &core.hot.mount_attribution[0];
    assert_eq!(mount.realized_pnl.to_bits(), account.realized_pnl.to_bits());
    assert_eq!(mount.commissions_paid.to_bits(), account.commissions_paid.to_bits());
    assert_eq!(residual_of(&core).to_bits(), 0.0_f64.to_bits());
}

/// FEES-AUDIT 2026-10-26 §4.8 b. **An INVERSE contract's mount ledger books the commission the account booked.**
/// Deribit charges its commission in the settle COIN (0.00002 BTC here); the account converts it at the fill
/// price (`Account::commission_in_quote`), but the mount's ledger added the raw coin figure, so the
/// mount's net PnL, the drawdown latch and the per-mount budget saw the commission at about 1/50,000 of its
/// dollar value. Two fills of one mount (open, close at a higher price), and the mount must equal the
/// account to the bit, with nothing left to the residual row.
#[test]
fn a_mount_ledger_on_an_inverse_contract_books_the_coin_commission_at_the_fill_price() {
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount("BTCUSDT")),
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;
    let mut grid = indexmap::IndexMap::new();
    grid.insert("BTCUSDT".to_string(), vike_model::ContractValue::inverse(1.0));
    core.hot.engine.account = vike_execution::Account::new(
        1.0,
        Venue::Sim,
        Some(grid),
        vike_execution::BalanceMode::Delta,
    );

    core.drive_strategy_tick_named("sim", "BTCUSDT", 50_000.0, 50_000.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id = order_client_id_of(&core, 0);
    for (side, px) in [(1, 50_000.0), (-1, 51_000.0)] {
        let fill = FillEvent {
            commission: 0.000_02,
            commission_asset: vike_model::Asset::from_word("BTC"),
            ..order_client_id_fill(order_client_id.as_str(), "BTCUSDT", side, 1_000.0, px)
        };
        core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
        core.dispatch_applied_fills();
    }

    let account = &core.hot.engine.account;
    let booked: f64 = 0.000_02 * 50_000.0 + 0.000_02 * 51_000.0;
    assert_eq!(
        account.commissions_paid.to_bits(),
        booked.to_bits(),
        "the account converts the coin commission"
    );
    assert!(
        account.commissions_paid > 2.0,
        "about two dollars of commission, not 4e-5 of coin: {}",
        account.commissions_paid
    );
    let mount = &core.hot.mount_attribution[0];
    assert_eq!(
        mount.commissions_paid.to_bits(),
        account.commissions_paid.to_bits(),
        "mount == account, commissions"
    );
    assert_eq!(
        mount.realized_pnl.to_bits(),
        account.realized_pnl.to_bits(),
        "mount == account, PnL"
    );
    assert_eq!(
        residual_of(&core).to_bits(),
        0.0_f64.to_bits(),
        "nothing is left to the residual row"
    );
}

/// [`BudgetSubmit`] that also records the `fee` of every fill its `on_fill` hears.
struct CommissionEar(std::sync::Arc<std::sync::Mutex<Vec<f64>>>);
impl Strategy<LiveBroker<'_>> for CommissionEar {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
    }
    fn on_fill(&mut self, _broker: &mut LiveBroker, fill: &Fill) {
        self.0.lock().unwrap().push(fill.commission);
    }
}

/// **A strategy hears an INVERSE contract's commission in the settle coin, the money its own PnL fold books**
/// (decision 0258; `vike_model::TradeFold::apply_value` books the PnL in the coin and takes the commission as
/// given). The paper book states an inverse commission in `USD` (`vike_paper`'s `commission_asset_for`) and every
/// venue states the coin: the dollar commission reaches `on_fill` divided by the fill price, the coin commission as stated.
/// Base: the paper book's 5 dollars reached the strategy as 5 coins, so a position executor's `net()`
/// took 5 dollars off a coin PnL.
#[test]
fn a_strategy_hears_an_inverse_commission_in_the_settle_coin() {
    let commissions = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mount = Mount {
        strategy: Box::new(CommissionEar(std::sync::Arc::clone(&commissions))).into(),
        ..budget_mount("BTCUSDT")
    };
    let config = CoreConfig { seed_cash: 10_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;
    let mut grid = indexmap::IndexMap::new();
    grid.insert("BTCUSDT".to_string(), vike_model::ContractValue::inverse(1.0));
    core.hot.engine.account = vike_execution::Account::new(
        1.0,
        Venue::Sim,
        Some(grid),
        vike_execution::BalanceMode::Delta,
    );
    core.hot.engine.account.set_coin_books("BTCUSDT".into());

    core.drive_strategy_tick_named("sim", "BTCUSDT", 50_000.0, 50_000.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id = order_client_id_of(&core, 0);
    for (side, px, commission, asset) in
        [(1, 50_000.0, 5.0, "USD"), (-1, 51_000.0, 0.000_02, "BTC")]
    {
        let fill = FillEvent {
            commission,
            commission_asset: vike_model::Asset::from_word(asset),
            ..order_client_id_fill(order_client_id.as_str(), "BTCUSDT", side, 1_000.0, px)
        };
        core.hot.bus.publish(Event::Fill(fill), &mut core.hot.engine);
        core.dispatch_applied_fills();
    }

    let heard = commissions.lock().unwrap().clone();
    assert_eq!(heard, vec![5.0 / 50_000.0, 0.000_02], "the coin, as the coin ledger booked it");
    let booked = core.hot.engine.account.commissions_paid;
    assert_eq!(
        booked.to_bits(),
        (heard[0] + heard[1]).to_bits(),
        "strategy == account, in the coin"
    );
}
