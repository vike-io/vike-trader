//! Nothing that exists moved: the multi-currency change is IDENTITY for every engine that quotes in its
//! account's currency.
//!
//! 1. **Beside a foreign symbol.** The same events folded into two engines, one plain and one that
//!    additionally holds a foreign-quoted symbol it never trades: every number the account-quoted symbols
//!    produce (positions, realized PnL, closed PnLs, balance, commissions, funding, equity) is BIT-identical,
//!    step by step, over a deterministic pseudo-random run that includes commissions in the account's currency
//!    and in none, funding, a balance frame and forced closes. (Not commissions in a third currency: that is the
//!    one thing a foreign-quoted symbol on the book changes for an account-quoted one, by design.)
//! 2. **Against the pinned figures.** A scenario with NO foreign symbol hashes exactly as pinned: `state_hash`
//!    and the FNV-1a64 of the canonical `serde_json` bytes of `snapshot_state()`. `state_hash` is compared across
//!    binary versions by the replay (`vike_core::replay`), so a byte that moved here is a recorded journal that no
//!    longer verifies. Last re-pinned for the lot snap (the owner's ruling of 2026-12-22, `vike_model::FillOutcome`'s
//!    `on_lot`): the scenario's 0.3 bought and 0.1 sold on its 0.0001 lot is held as exactly 0.2, where the tree
//!    before held the raw `0.19999999999999998` (16 bytes more of JSON); nothing else in the scenario moved. An old
//!    journal whose fills left such dust on a lot symbol no longer verifies under `replay_offline`; boot restore
//!    does not fence on the hash.
//!
//! ⚠ Test 2 must COMPILE on an older tree, so a move of the figures can be measured against the tree before it: this
//! file builds its admissions from JSON, never from a struct literal, and names only APIs that tree has. Test 1's
//! precondition (`contract_value_of` of the foreign symbol is not the default) is the one assertion that cannot hold
//! on a tree before the multi-currency book; it is not run there.

use serde_json::json;
use vike_execution::testing::RecordingClient;
use vike_execution::{
    AdmitOutcome, Engine, EventBusOutbox, EventHandler, MarkSource, SymbolAdmission, state_hash,
};
use vike_model::Venue;
use vike_model::events::{AccountState, Event, FillEvent, PositionSide, TradeId};
use vike_model::{ContractValue, OrderRequest, RiskLimits};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use vike_execution::testing::EngineBuilder;
use vike_execution::testing::Lcg;

const VENUE: Venue = Venue::Oanda;
const MOUNTED: &str = "EURUSD";
const OTHER: &str = "GBPUSD";
const FOREIGN: &str = "USDJPY";
const T0: i64 = 1_000_000;

fn admission(v: serde_json::Value) -> SymbolAdmission {
    serde_json::from_value(v).expect("a SymbolAdmission")
}

fn account_quoted(symbol: &str) -> SymbolAdmission {
    admission(json!({
        "route_key": VENUE.word(),
        "symbol": symbol,
        "grid": {"tick_size": 0.00001, "lot_size": 1.0},
    }))
}

/// USDJPY on a USD account, with its rate. (On a tree without the currency fields the unknown keys are
/// ignored and this is an ordinary admission.)
fn foreign() -> SymbolAdmission {
    admission(json!({
        "route_key": VENUE.word(),
        "symbol": FOREIGN,
        "grid": {"tick_size": 0.001, "lot_size": 1.0},
        "quote_currency": "JPY",
        "quote_rate": 1.0 / 150.0,
        "rate_as_of_ms": T0,
    }))
}

fn usd_engine() -> Engine<RecordingClient<OrderSessions>> {
    let mut e =
        EngineBuilder { venue: VENUE, symbol: MOUNTED.into(), ..Default::default() }.build();
    e.quote_asset = vike_model::Asset::USD;
    e.now_ms = T0;
    assert_eq!(e.admit_symbol(&account_quoted(OTHER)), AdmitOutcome::Admitted);
    e
}

fn fill(i: usize, r: u64) -> FillEvent {
    let symbol = if r.is_multiple_of(2) { MOUNTED } else { OTHER };
    let (commission, asset) = match (r >> 20) % 6 {
        0 => (0.0, ""),
        1 => (0.4, "USD"),
        2 => (-0.1, "USD"),
        // (A commission in a THIRD currency is not part of this identity: beside a foreign-quoted symbol it
        // converts at the book's rate for that currency, or is left out, where an engine with no such
        // symbol books it as stated. `quote_money`'s F3 test owns that rule.)
        3 => (0.002, "USD"),
        4 => (0.0, "EUR"),
        _ => (0.7, ""),
    };
    FillEvent {
        trade_id: TradeId::prefixed("id-", i),
        order_client_id: Default::default(),
        venue: VENUE,
        symbol: symbol.into(),
        side: if (r >> 1).is_multiple_of(2) { 1 } else { -1 },
        last_qty: ((r >> 2) % 40 + 1) as f64 * 500.0,
        last_price: 1.0 + ((r >> 8) % 4000) as f64 * 0.0001,
        commission,
        commission_asset: vike_model::Asset::from_word(asset),
        liquidity_side: "taker".into(),
        timestamp: T0,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

/// The event stream of step `i`: a fill, and now and then funding, a balance frame or a forced close.
fn events(i: usize, r: u64) -> Vec<Event> {
    let f = fill(i, r);
    let (symbol, px) = (f.symbol, f.last_price);
    let mut out = vec![Event::Fill(f)];
    // Funding and forced closes are built from JSON like the admissions (module doc): a struct
    // literal would name the currency fields an older tree does not have.
    if i % 29 == 7 {
        let amount: f64 = if r.is_multiple_of(3) { 0.25 } else { -0.5 };
        out.push(Event::Funding(
            serde_json::from_value(json!({
                "venue": VENUE.word(),
                "symbol": symbol,
                "position_side": "BOTH",
                "funding_rate": 0.0001,
                "amount": amount,
                "timestamp": T0,
            }))
            .expect("a FundingEvent"),
        ));
    }
    if i % 61 == 13 {
        out.push(Event::AccountState(AccountState {
            venue: VENUE,
            balances: vec![(vike_model::Asset::USD, 5_000.0 + i as f64)],
            timestamp: T0,
            route_key: None,
        }));
    }
    if i % 97 == 50 {
        out.push(Event::PositionLiquidated(
            serde_json::from_value(json!({
                "venue": VENUE.word(),
                "symbol": symbol,
                "position_side": "BOTH",
                "qty": 0.0,
                "liquidation_price": px,
                "fee": 0.3,
                "timestamp": T0,
                "trade_id": format!("liq-{i}"),
            }))
            .expect("a PositionLiquidated"),
        ));
    }
    out
}

/// Every number the account-quoted book produces, as bits.
fn book(e: &Engine<RecordingClient<OrderSessions>>) -> Vec<u64> {
    let a = &e.account;
    let mut out = vec![
        a.realized_pnl.to_bits(),
        a.balance.to_bits(),
        a.commissions_paid.to_bits(),
        a.funding_paid.to_bits(),
        a.closed_pnls.len() as u64,
        a.positions.len() as u64,
    ];
    for ((key, _), p) in &a.positions {
        out.push(key.symbol.len() as u64);
        out.push(p.size.to_bits());
        out.push(p.average_price.to_bits());
    }
    out.extend(a.closed_pnls.iter().map(|x| x.to_bits()));
    out.extend(a.commissions_by_asset.values().map(|x| x.to_bits()));
    out.extend(a.balances_by_asset.values().map(|x| x.to_bits()));
    out
}

#[test]
fn the_account_quoted_book_is_bit_identical_beside_a_foreign_symbol() {
    let mut plain = usd_engine();
    let mut beside = usd_engine();
    assert_eq!(beside.admit_symbol(&foreign()), AdmitOutcome::Admitted);
    assert_ne!(
        beside.account.contract_value_of_key(FOREIGN.into()),
        ContractValue::linear(1.0),
        "precondition: the second engine really holds a foreign-quoted symbol"
    );

    let mut rng = Lcg(0x5EED);
    for i in 0..400 {
        for event in events(i, rng.next_u64()) {
            let a = plain.on_event(&event, &mut EventBusOutbox::default());
            let b = beside.on_event(&event, &mut EventBusOutbox::default());
            assert_eq!(format!("{a:?}"), format!("{b:?}"), "step {i}: the fold verdict");
        }
        assert_eq!(book(&plain), book(&beside), "step {i}: the book");
    }
    let closed = plain.account.closed_pnls.len();
    assert!(closed > 20, "the run must close positions to mean anything: {closed}");
    assert!(plain.account.positions.len() >= 2 && plain.account.commissions_paid != 0.0);

    // equity at identical marks, to the bit
    for (symbol, px) in [(MOUNTED, 1.2345), (OTHER, 1.0987)] {
        plain.account.set_mark_from(VENUE, symbol, px, MarkSource::VenueMark, T0);
        beside.account.set_mark_from(VENUE, symbol, px, MarkSource::VenueMark, T0);
    }
    assert_eq!(
        plain.account.equity_all(1_000.0).to_bits(),
        beside.account.equity_all(1_000.0).to_bits()
    );
    assert_eq!(plain.account.balance_mode, beside.account.balance_mode);
    assert_eq!(
        plain.account.realized_pnl_at_balance_sync,
        beside.account.realized_pnl_at_balance_sync
    );
    assert!(beside.account.positions.keys().all(|(k, _)| k.symbol.as_str() != FOREIGN));
}

/// The figures pinned for this scenario (see the module doc). A move here is a move of the persisted format.
/// Re-recorded once when the order client id key was spelled out in full (P4.5b): the canonical JSON's key moved,
/// nothing it describes did; and again (2026-11-14) for the phase-4 stored words (P4.5b's order client id keys and
/// P4.5c's field words); and again (2026-11-19) for format 34's FSM trade ids written as their difference from the
/// account's; and again (2026-12-22) for the lot snap (the module doc's test 2): the ETHUSDT position is 0.2 on its
/// lot; and again (2026-12-23) for journal format 50's commission names: the account's charge keys moved, nothing
/// they describe did.
const PINNED_STATE_HASH: u64 = 4_527_944_466_990_406_187;
const PINNED_JSON_FNV: u64 = 2_940_414_599_805_527_114;

/// One admitted ordinary symbol with a contract value and a seeded mark, a resting order, fills with a
/// commission, funding and a balance frame: every part of the account that a snapshot writes.
fn scenario() -> Engine<RecordingClient<OrderSessions>> {
    let limits = RiskLimits {
        tick_size: Some(0.1),
        lot_size: Some(0.001),
        initial_margin_requirement: Some(0.25),
        max_notional_per_order: Some(1_000_000.0),
        ..RiskLimits::new()
    };
    let mut e = EngineBuilder {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        limits,
        ..Default::default()
    }
    .build();
    e.now_ms = 1_000;
    e.equity_seed = 10_000.0;
    let a = admission(json!({
        "route_key": "binance",
        "symbol": "ETHUSDT",
        "grid": {"tick_size": 0.01, "lot_size": 0.0001},
        "contract_value": {"kind": "linear", "per_unit": 10.0},
        "initial_mark": 3000.0,
    }));
    assert_eq!(e.admit_symbol(&a), AdmitOutcome::Admitted);

    let order: OrderRequest = serde_json::from_value(json!({
        "order_client_id": "e1", "venue": "binance", "symbol": "ETHUSDT",
        "side": 1, "qty": 0.5, "order_type": "limit", "price": 3000.0
    }))
    .expect("an order");
    e.submit_order(&order, 1_000, &mut EventBusOutbox::default());
    assert!(e.registry.contains_key(&key("e1")), "the order passed the gate and rests");

    let fill = |id: &'static str, side: i32, qty: f64, px: f64, commission: f64| {
        Event::Fill(FillEvent {
            trade_id: id.into(),
            order_client_id: key("e1"),
            venue: Venue::Binance,
            symbol: "ETHUSDT".into(),
            side,
            last_qty: qty,
            last_price: px,
            commission,
            commission_asset: vike_model::Asset::from_word("USDT"),
            liquidity_side: "taker".into(),
            timestamp: 1_000,
            mark_price: None,
            position_side: PositionSide::Both,
        })
    };
    let mut ob = EventBusOutbox::default();
    e.on_event(&fill("s1", 1, 0.3, 3000.0, 0.18), &mut ob);
    e.on_event(&fill("s2", -1, 0.1, 3010.0, 0.06), &mut ob);
    e.on_event(
        &Event::Funding(
            serde_json::from_value(json!({
                "venue": "binance",
                "symbol": "ETHUSDT",
                "position_side": "BOTH",
                "funding_rate": 0.0001,
                "amount": -0.4,
                "mark_price": 3005.0,
                "timestamp": 1_000,
            }))
            .expect("a FundingEvent"),
        ),
        &mut ob,
    );
    e.on_event(
        &Event::AccountState(AccountState {
            venue: Venue::Binance,
            balances: vec![
                (vike_model::Asset::USDT, 10_000.0),
                (vike_model::Asset::from_word("BNB").expect("an asset"), 1.5),
            ],
            timestamp: 1_000,
            route_key: None,
        }),
        &mut ob,
    );
    e
}

#[test]
fn a_scenario_without_a_foreign_symbol_hashes_as_pinned() {
    vike_order_sessions::test_support::in_table(|| {
        let e = scenario();
        let snap = e.snapshot_state();
        let bytes = serde_json::to_vec(&snap).expect("serializes");
        let json = String::from_utf8(bytes.clone()).expect("utf-8");

        // what must be ABSENT for the bytes to be main's
        assert!(!json.contains(r#""fx""#) && !json.contains("account_currency"), "{json}");
        assert!(
            !snap.limits.symbol_rows.holds_initial_margins(),
            "no admission stated a margin rate"
        );

        // the pinned figures
        let hash =
            vike_order_sessions::test_support::in_table(|| state_hash(std::slice::from_ref(&snap)));
        let fnv = vike_utility::fnv::fnv1a64(&bytes);
        println!("quote_identity: state_hash={hash} json_fnv1a64={fnv} json_len={}", bytes.len());
        assert_eq!(
            hash, PINNED_STATE_HASH,
            "state_hash drifted from the pinned figure (json_fnv1a64={fnv})"
        );
        assert_eq!(
            fnv, PINNED_JSON_FNV,
            "canonical JSON drifted from the pinned figure (state_hash={hash})"
        );

        // a snapshot restore is the same engine, byte for byte
        let back = Engine::from_snapshot(
            &snap,
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("the snapshot restores");
        assert_eq!(back.snapshot_state(), snap);
        assert_eq!(
            vike_order_sessions::test_support::in_table(|| state_hash(&[back.snapshot_state()])),
            hash
        );
        assert_eq!(
            vike_utility::fnv::fnv1a64(&serde_json::to_vec(&back.snapshot_state()).unwrap()),
            fnv
        );
    })
}
