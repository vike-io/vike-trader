//! What a venue block publishes of its engine: commissions, margin mode, contract values, symbols and tier, ledger fields.

use super::*;
use vike_order_sessions::OrderSessions;

#[test]
fn snapshot_surfaces_the_engines_commission_schedule() {
    // commission model follow-up 1: the mount tags each engine with its resolved commission schedule and the
    // snapshot must surface it read-only on the per-venue block for the GUI cost display.
    let mut e = engine_with_position();
    let sched =
        vike_model::CommissionSchedule::PercentMakerTaker { maker_bps: 2.0, taker_bps: 5.5 };
    e.commission_schedule = Some(sched);
    let snap = build_snap(&e, 1_000.0);
    assert_eq!(snap.portfolio.venues[0].commission_schedule, Some(sched));
    // an untagged engine surfaces None (default path unchanged).
    let untagged = engine_with_position();
    assert_eq!(build_snap(&untagged, 1_000.0).portfolio.venues[0].commission_schedule, None);
}

/// The per-position `margin_mode`/`isolated_margin` carrier surfaces on `PositionView`
/// (feat/margin-mode-field): a default position reads Cross/None; an isolated position flows
/// its mode AND its allocated wallet straight from the account's `PositionEntry`, and so does the lot the engine
/// stated for it (decision 0346: the row a reader beside the gate reads a close on).
#[test]
fn position_view_surfaces_the_margin_mode_carrier() {
    use vike_model::MarginMode;
    let mut e = engine_with_position(); // seeds a cross BTC long 1 @ 100
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "ETH"), PositionSide::Both),
        PositionEntry {
            size: 2.0,
            average_price: 50.0,
            margin_mode: MarginMode::Isolated,
            isolated_margin: Some(40.0),
            lot: Some(0.01),
        },
    );
    let snap = build_snap(&e, 1_000.0);
    let btc = snap.positions.iter().find(|p| p.symbol == "BTC").unwrap();
    assert_eq!(btc.margin_mode, MarginMode::Cross, "default position is cross");
    assert_eq!(btc.isolated_margin, None);
    assert_eq!(btc.lot, None, "no lot stated");
    let eth = snap.positions.iter().find(|p| p.symbol == "ETH").unwrap();
    assert_eq!(eth.margin_mode, MarginMode::Isolated);
    assert_eq!(eth.isolated_margin, Some(40.0));
    assert_eq!(eth.lot, Some(0.01), "the entry's lot, copied");
}

#[test]
fn snapshot_no_feed_equity_is_byte_identical() {
    // no board prices, no marks -> equity_total bits identical to the legacy law.
    let (snap, legacy_equity_total) = build_snapshot_no_feed_and_legacy();
    assert_eq!(snap.portfolio.equity_total.to_bits(), legacy_equity_total.to_bits());
    assert_eq!(snap.portfolio.missing_prices_total, snap.positions.len() as u32);
    assert!(snap.positions.iter().all(|p| p.mark_source.is_none()));
}

/// An engine whose account carries a bespoke multiplier grid (the deribit-options shape:
/// contract size != 1), holding a position in exactly ONE of the graded symbols.
fn engine_with_multipliers() -> Engine<RecordingClient<OrderSessions>> {
    let mut mults: indexmap::IndexMap<String, vike_model::ContractValue> =
        indexmap::IndexMap::new();
    mults.insert("BTC-PERP".to_string(), vike_model::ContractValue::linear(10.0));
    // deliberately NEVER traded — the options confirm-ticket case
    mults.insert("BTC-30AUG26-90000-C".to_string(), vike_model::ContractValue::linear(0.1));
    let mut e = Engine::new(
        Account::new(1.0, Venue::Deribit, Some(mults), BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Deribit,
        "BTC-PERP",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.account.positions.insert(
        (
            vike_model::InstrumentKey::new(vike_model::Venue::Deribit, "BTC-PERP"),
            PositionSide::Long,
        ),
        PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    e
}

#[test]
fn snapshot_exposes_the_engine_contract_value() {
    use vike_model::ContractValue;
    let e = engine_with_multipliers();
    let snap = build_snap(&e, 1_000.0);
    // The snapshot must agree with the ONE authority, `Account::contract_value_of`.
    assert_eq!(snap.contract_value_of("deribit", "BTC-PERP"), ContractValue::linear(10.0));
    assert_eq!(
        snap.contract_value_of("deribit", "BTC-PERP"),
        e.account.contract_value_of_key("BTC-PERP".into())
    );
    assert_eq!(snap.portfolio.venues[0].contract_value_of("BTC-PERP"), ContractValue::linear(10.0));
}

/// Decision 0170: an INVERSE value rides the published block as a KIND.
#[test]
fn snapshot_publishes_an_inverse_value() {
    use vike_model::ContractValue;
    let mut grid: indexmap::IndexMap<String, ContractValue> = indexmap::IndexMap::new();
    grid.insert("BTC-PERPETUAL".to_string(), ContractValue::inverse(1.0));
    let mut e = Engine::new(
        Account::new(1.0, Venue::Deribit, Some(grid), BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Deribit,
        "BTC-PERPETUAL",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    let snap = build_snap(&e, 1_000.0);
    assert_eq!(snap.contract_value_of("deribit", "BTC-PERPETUAL"), ContractValue::inverse(1.0));
}

#[test]
fn snapshot_multiplier_resolves_for_a_symbol_with_no_position() {
    // THE motivating case: the deribit options confirm-ticket prices a contract the account
    // has never traded. If this ever regresses to "position-only", the pre-submit notional cap
    // silently under-measures options notional again (the #458/#468/#477 bug class).
    let e = engine_with_multipliers();
    let snap = build_snap(&e, 1_000.0);
    assert!(
        snap.position("deribit", "BTC-30AUG26-90000-C").is_none(),
        "precondition: the account holds no position in this symbol"
    );
    assert_eq!(
        snap.contract_value_of("deribit", "BTC-30AUG26-90000-C"),
        vike_model::ContractValue::linear(0.1)
    );
}

#[test]
fn snapshot_multiplier_defaults_to_one_for_ungraded_symbols_and_venues() {
    let e = engine_with_multipliers();
    let snap = build_snap(&e, 1_000.0);
    // absent from the grid → the account's legacy scalar default (1.0 here)
    let one = vike_model::ContractValue::default();
    assert_eq!(snap.contract_value_of("deribit", "ETH-PERP"), one);
    assert_eq!(snap.portfolio.venues[0].contract_value_default, one);
    // unknown venue → the default (documented permissive answer, NOT proof of a plain instrument)
    assert_eq!(snap.contract_value_of("nosuchvenue", "BTC-PERP"), one);
    // an engine built with no grid at all publishes an empty map, every symbol the default
    let plain = build_snap(&engine_with_position(), 1_000.0);
    assert!(plain.portfolio.venues[0].contract_values.is_empty());
    assert_eq!(plain.contract_value_of("binance", "BTC"), one);
}

/// The published capability IS the engine's fail-closed flag: an engine the mount made fail closed on
/// symbols (the node door's `Admits` venues) publishes `admits_symbols`, any other does not.
#[test]
fn snapshot_publishes_whether_the_engine_admits_symbols_on_demand() {
    let mut e = engine_with_position();
    assert!(!build_snap(&e, 1_000.0).portfolio.venues[0].admits_symbols);
    e.gate.limits.deny_unadmitted_symbols = true;
    assert!(build_snap(&e, 1_000.0).portfolio.venues[0].admits_symbols);
}

#[test]
fn snapshot_multiplier_grid_is_shared_by_pointer_not_deep_cloned() {
    // The publish path is coalesced only while busy — it also runs on every idle transition, so
    // per event on a sporadic feed — and must not deep-clone per venue per tick: two
    // successive builds share ONE allocation with the engine's account.
    let e = engine_with_multipliers();
    let a = build_snap(&e, 1_000.0);
    let b = build_snap(&e, 1_000.0);
    assert!(std::sync::Arc::ptr_eq(
        &a.portfolio.venues[0].contract_values,
        &b.portfolio.venues[0].contract_values
    ));
    assert!(std::sync::Arc::ptr_eq(
        &a.portfolio.venues[0].contract_values,
        &e.account.contract_value_grid()
    ));
}

/// The block names what its engine trades and its account's tier (Trade window spec §4.3): the
/// primary symbol, then `extra_symbols`, which is exactly `accepts_symbol_key`'s set, and the tier.
#[test]
fn a_venue_block_names_its_symbols_and_tier() {
    let mut e = engine_with_position();
    e.set_extra_symbols(vec!["ETH".into()]);
    e.tier = vike_model::AccountTier::Demo;
    let snap = build_snap(&e, 1_000.0);
    let vb = &snap.portfolio.venues[0];
    assert_eq!(vb.symbol, "BTC");
    assert_eq!(vb.extra_symbols, vec!["ETH".to_string()]);
    assert_eq!(vb.tier, Some(vike_model::AccountTier::Demo));
    for s in ["BTC", "ETH", "SOL"] {
        assert_eq!(
            vb.trades(s),
            e.accepts_symbol_key(s.into()),
            "{s}: the block and the engine agree"
        );
    }
}

/// The unnamed default block says nothing, so a reader treats it as "not said".
#[test]
fn a_default_venue_block_names_no_symbol_and_no_tier() {
    let vb = VenueBlock::default();
    assert!(vb.symbol.is_empty() && vb.extra_symbols.is_empty());
    assert_eq!(vb.tier, None);
    assert!(!vb.trades("BTC"));
}

/// **The block says when its ledger currency is only the owner's ASSUMED USD** (decision 0189, A52):
/// `VenueBlock::currency_assumed` is what the engine was told (`Engine::set_account_currency_assumed`), `false` for an
/// engine that was never told anything and for one told a stated currency, and it moves nothing else the block
/// publishes (the currency group stays the engine's own key).
#[test]
fn the_block_says_when_its_ledger_currency_is_only_assumed() {
    let mut e = engine_with_limits(RiskLimits::new());
    let block = |e: &Engine<RecordingClient<OrderSessions>>| {
        build_at_mm(e, 1_000.0, 0.5).portfolio.venues[0].clone()
    };
    assert!(!block(&e).currency_assumed, "an engine told nothing assumes nothing");
    e.set_account_currency("USD").expect("a currency code");
    assert!(!block(&e).currency_assumed, "a told currency is a stated one until said otherwise");
    let stated = block(&e);
    e.set_account_currency_assumed(true);
    let assumed = block(&e);
    assert!(assumed.currency_assumed);
    assert_eq!(
        vike_execution::VenueBlock { currency_assumed: false, ..assumed },
        stated,
        "the flag changes nothing else the block publishes"
    );
    e.set_account_currency_assumed(false);
    assert!(!block(&e).currency_assumed, "told again as stated");
}

/// The foreign-currency ledger's two health counters (`Account::commissions_unconverted`,
/// `Account::commissions_at_stale_rate`) and the refused-colliding-fill counter
/// (`Account::colliding_fills_refused`) ride the published block, so a reader of the core's snapshot can
/// see an amount the ledger left out or booked at a rate it could not vouch for, and a genuine fill the
/// account dropped. An account with no foreign-quoted symbol and no collision publishes `0` for all.
#[test]
fn the_block_publishes_the_fx_ledgers_health_counters() {
    let mut e = engine_with_limits(RiskLimits::new());
    e.set_account_currency("USD").expect("a currency code");
    let published = |e: &Engine<RecordingClient<OrderSessions>>| {
        let b = build_at_mm(e, 1_000.0, 0.5).portfolio.venues[0].clone();
        (b.commissions_unconverted, b.commissions_at_stale_rate)
    };
    assert_eq!(published(&e), (0, 0), "no foreign-quoted symbol: nothing to count");
    // the collision counter is the account's own field (counted by `fill_dedup_tests`); this pins that
    // the block reads it
    e.account.colliding_fills_refused = 2;
    let block = build_at_mm(&e, 1_000.0, 0.5).portfolio.venues[0].clone();
    assert_eq!(block.colliding_fills_refused, 2);
    e.account.colliding_fills_refused = 0;

    let yen = vike_execution::SymbolAdmission {
        route_key: vike_execution::testing::account_key("binance"),
        symbol: "USDJPY".into(),
        grid: vike_model::SymbolGrid {
            tick_size: Some(0.001),
            lot_size: Some(1.0),
            ..Default::default()
        },
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: vike_model::Asset::from_word("JPY"),
        quote_rate: Some(1.0 / 150.0),
        rate_as_of_ms: Some(0),
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    };
    assert_eq!(e.admit_symbol(&yen), vike_execution::AdmitOutcome::Admitted);
    let funding = |currency_value: Option<&str>| vike_model::events::FundingEvent {
        venue: Venue::Binance,
        symbol: "USDJPY".into(),
        position_side: PositionSide::Both,
        funding_rate: 0.0001,
        amount: -1.0,
        mark_price: None,
        timestamp: 0,
        route_key: None,
        currency: currency_value.and_then(vike_model::Asset::from_word),
    };
    // no currency stated on a yen symbol: left out and counted
    e.account.apply_funding(&funding(None));
    assert_eq!(published(&e), (1, 0));
    // stated in yen but with no time: booked at the rate, flagged
    e.account.apply_funding(&funding(Some("JPY")));
    assert_eq!(published(&e), (1, 1));
}

/// **The block says how a client mints an id for its account** (decision 0270): once the root told the engine its
/// account code and its broker code's length, the block carries the code and the venue's UNTAGGED fit for that
/// length (a client never carries an instance tag): Binance's compact shape for a code of 8. An engine told nothing
/// says neither, the block it always was.
#[test]
fn a_told_engine_publishes_its_account_code_and_the_clients_shape() {
    use vike_model::orders::client_id::{OrderClientIdAccountCode, OrderClientIdShape};
    let mut e = engine_with_limits(RiskLimits::new());
    let untold = build_snap(&e, 1_000.0);
    assert_eq!(
        (untold.portfolio.venues[0].account_code, untold.portfolio.venues[0].order_client_id_shape),
        (None, None)
    );
    e.account_code = OrderClientIdAccountCode::of_id(4);
    e.broker_code_len = 8;
    let told = build_snap(&e, 1_000.0);
    let block = &told.portfolio.venues[0];
    assert_eq!(block.account_code, Some(OrderClientIdAccountCode::of_id(4)));
    let fit =
        vike_venues::venue_order_client_id_budget::order_client_id_shape_for(Venue::Binance, 8, 0);
    assert_eq!(
        block.order_client_id_shape,
        Some(OrderClientIdShape { account: false, u_width: 12, max_gen: 9, tag: false })
    );
    assert_eq!(block.order_client_id_shape, Some(OrderClientIdShape { tag: false, ..fit }));
}
