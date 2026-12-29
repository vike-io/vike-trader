//! One sizing law for every contract kind, on the broker alone and through the real core.

use super::*;
use vike_order_sessions::OrderSessions;

/// **ONE sizing law for every contract kind** (decision 0170, item 9, amended 2026-11-08): `order_target_value`,
/// `order_target_percent` and `set_holdings` size by what ONE unit of the mounted contract is worth in the
/// ACCOUNT's money at the broker's price (`vike_model::ContractValue::unit_value`), the money
/// [`OrderBroker::equity`] reports. A linear contract is worth `price · per_unit`, bit for bit what it always was
/// ([`linear_law`] is the old law, frozen here); an inverse one is worth its face, and the price never enters.
mod sizing_every_kind {
    use super::*;
    use vike_model::ContractValue;

    /// The law the verbs had before the inverse arm, frozen as the linear reference: `target / (price · u)`,
    /// `0.0` on a non-positive denominator.
    fn linear_law(target: f64, price: f64, u: f64) -> f64 {
        let denominator = price * u;
        if denominator > 0.0 { target / denominator } else { 0.0 }
    }

    /// A FLAT broker on a contract worth `cv` at `price` with `equity` (the account's money), no lot grid.
    fn on(cv: ContractValue, price: f64, equity: f64) -> LiveBrokerState {
        LiveBrokerState { contract_value: cv, price, equity, position: 0.0, ..ctx() }
    }

    /// The one order a verb buffered, signed by its side; `None` when it buffered nothing.
    fn sent(b: &LiveBroker) -> Option<f64> {
        match b.submissions.as_slice() {
            [] => None,
            [s] => Some(f64::from(s.side) * s.qty),
            more => panic!("one order at most, got {}", more.len()),
        }
    }

    fn value(cv: ContractValue, price: f64, target: f64) -> Option<f64> {
        let mut b = on(cv, price, 0.0);
        let mut b = LiveBroker::new(&mut b);
        b.order_target_value(target);
        sent(&b)
    }

    fn percent(cv: ContractValue, price: f64, equity: f64, pct: f64) -> Option<f64> {
        let mut b = on(cv, price, equity);
        let mut b = LiveBroker::new(&mut b);
        b.order_target_percent(pct);
        sent(&b)
    }

    fn holdings(
        cv: ContractValue,
        price: f64,
        equity: f64,
        pos: f64,
        lot: f64,
        pct: f64,
    ) -> Option<f64> {
        let mut b = LiveBrokerState { position: pos, lot_size: lot, ..on(cv, price, equity) };
        let mut b = LiveBroker::new(&mut b);
        b.set_holdings(pct);
        sent(&b)
    }

    /// Deribit `BTC-PERPETUAL` (inverse, face 1 USD, a coin ledger under decision 0258): a value of 1,000 in
    /// the account's money is 1,000 contracts AT ANY PRICE, and 30 % of an equity of 2 BTC valued at P (the
    /// equity `OrderBroker::equity` reports, `2·P` dollars) is `0.3 · 2 · P` contracts. Before the law this verb
    /// refused an inverse mount and buffered nothing.
    #[test]
    fn deribit_btc_perpetual_sizes_by_its_face_at_any_price() {
        let perp = ContractValue::inverse(1.0);
        for p in [60_000.0, 100_000.0, 3.5] {
            assert_eq!(value(perp, p, 1_000.0), Some(1_000.0), "value at {p}");
        }
        assert_eq!(percent(perp, 60_000.0, 2.0 * 60_000.0, 0.3), Some(36_000.0));
        assert_eq!(percent(perp, 100_000.0, 2.0 * 100_000.0, 0.3), Some(60_000.0));
        // a short target is a sell of the same size
        assert_eq!(value(perp, 60_000.0, -1_000.0), Some(-1_000.0));
        // a coin-margined contract whose face is 100 USD: ten of them are 1,000
        assert_eq!(value(ContractValue::inverse(100.0), 60_000.0, 1_000.0), Some(10.0));
    }

    /// `set_holdings` walks the lot grid with the same unit: deribit's grid is 10 contracts, so 30 % of
    /// 120,005 (36,001.5 contracts) lands UNDER, at 36,000, and from a long of 1,000 the order is 35,000.
    #[test]
    fn deribit_set_holdings_lands_at_or_under_the_target_on_the_lot_grid() {
        let perp = ContractValue::inverse(1.0);
        assert_eq!(holdings(perp, 60_000.0, 120_005.0, 0.0, 10.0, 0.3), Some(36_000.0));
        assert_eq!(holdings(perp, 60_000.0, 120_005.0, 1_000.0, 10.0, 0.3), Some(35_000.0));
        // exactly on the grid, and the price does not move it
        assert_eq!(holdings(perp, 100_000.0, 120_000.0, 0.0, 10.0, 0.3), Some(36_000.0));
        // at the target already: nothing
        assert_eq!(holdings(perp, 60_000.0, 120_000.0, 36_000.0, 10.0, 0.3), None);
    }

    /// Every LINEAR kind the workspace trades, through all three verbs, is the old law bit for bit: spot
    /// (binance `BTCUSDT`), an equity (alpaca/ibkr `AAPL`), a USDC option priced by its premium (deribit), a
    /// polymarket outcome share (price in 0..1), a forex pair in units (oanda, fxcm, ctrader, dukascopy), a
    /// forex pair in contracts of 10,000 units (IG's `contractSize`), and a future with an exchange multiplier
    /// (ibkr `ES`, 50). okx and bybit linear quantities reach the engine in base units (`per_unit` 1).
    #[test]
    fn every_linear_kind_is_the_old_law_bit_for_bit() {
        let kinds: [(&str, f64, f64, f64); 7] = [
            ("spot BTCUSDT", 1.0, 50_000.0, 1_000.0),
            ("equity AAPL", 1.0, 200.0, 1_000.0),
            ("usdc option premium", 1.0, 512.0, 1_024.0),
            ("polymarket share", 1.0, 0.25, 10.0),
            ("fx EURUSD in units", 1.0, 1.25, 125_000.0),
            ("fx EURUSD in IG contracts", 10_000.0, 1.25, 125_000.0),
            ("future ES x50", 50.0, 5_000.0, 500_000.0),
        ];
        for (kind, u, p, target) in kinds {
            let cv = ContractValue::linear(u);
            let want = linear_law(target, p, u);
            assert_eq!(
                value(cv, p, target).map(f64::to_bits),
                Some(want.to_bits()),
                "{kind}: value"
            );
            let pct = linear_law(0.5 * 20_000.0, p, u);
            assert_eq!(
                percent(cv, p, 20_000.0, 0.5).map(f64::to_bits),
                Some(pct.to_bits()),
                "{kind}: percent"
            );
            // without a lot grid set_holdings is order_target_percent
            assert_eq!(
                holdings(cv, p, 20_000.0, 0.0, 0.0, 0.5).map(f64::to_bits),
                Some(pct.to_bits()),
                "{kind}"
            );
            // on a grid it lands at or under: the old walk over the unit `price · u`
            let lot = 1.0;
            let walk = vike_model::amount_to_order(0.0, 0.5 * 20_000.0, p * u, lot);
            let got = holdings(cv, p, 20_000.0, 0.0, lot, 0.5).unwrap_or(0.0);
            assert_eq!(got.to_bits(), walk.to_bits(), "{kind}: lot walk");
        }
        // the readable numbers behind three rows
        assert_eq!(value(ContractValue::linear(1.0), 50_000.0, 1_000.0), Some(0.02));
        assert_eq!(value(ContractValue::linear(10_000.0), 1.25, 125_000.0), Some(10.0));
        assert_eq!(value(ContractValue::linear(1.0), 0.25, 10.0), Some(40.0));
    }

    /// No usable price is still a no-op for every kind (the oracle guard), never a target of zero units.
    #[test]
    fn no_usable_price_sizes_nothing_for_any_kind() {
        for cv in
            [ContractValue::linear(1.0), ContractValue::linear(50.0), ContractValue::inverse(1.0)]
        {
            for p in [0.0, -1.0] {
                let mut b = LiveBrokerState { position: 3.0, ..on(cv, p, 10_000.0) };
                let mut b = LiveBroker::new(&mut b);
                b.order_target_value(1_000.0);
                b.order_target_percent(0.5);
                b.set_holdings(0.5);
                b.lot_size = 1.0;
                b.set_holdings(0.5);
                assert!(b.submissions.is_empty(), "{cv:?} at {p}");
            }
        }
    }

    /// Decision 0183's factor is a parameter of the law: USDJPY in IG contracts of 10,000 units on a USD
    /// account at 128, factor 1/128, is 10,000 dollars a contract through every verb; a factor the engine
    /// does not hold (`NaN`, `Account::quote_rate_of` of an unrated foreign symbol) sizes NOTHING for
    /// any kind, never at par. `order_target(units)` still trades.
    #[test]
    fn the_quote_factor_is_applied_and_a_missing_one_refuses() {
        let jpy = |rate| LiveBrokerState {
            quote_rate: rate,
            ..on(ContractValue::linear(10_000.0), 128.0, 20_000.0)
        };
        let mut b = jpy(1.0 / 128.0);
        let mut b = LiveBroker::new(&mut b);
        b.order_target_value(100_000.0);
        assert_eq!(sent(&b), Some(10.0));
        let mut b = jpy(1.0 / 128.0);
        let mut b = LiveBroker::new(&mut b);
        b.order_target_percent(0.5);
        assert_eq!(sent(&b), Some(1.0));
        let mut b = LiveBrokerState { lot_size: 1.0, ..jpy(1.0 / 128.0) };
        let mut b = LiveBroker::new(&mut b);
        b.set_holdings(0.75); // 15,000 dollars: one contract, under the target
        assert_eq!(sent(&b), Some(1.0));

        for cv in [ContractValue::linear(10_000.0), ContractValue::inverse(1.0)] {
            let mut b = LiveBrokerState { quote_rate: f64::NAN, ..on(cv, 128.0, 20_000.0) };
            let mut b = LiveBroker::new(&mut b);
            b.order_target_value(100_000.0);
            b.order_target_percent(0.5);
            b.set_holdings(0.5);
            b.lot_size = 1.0;
            b.set_holdings(0.5);
            assert!(b.submissions.is_empty(), "{cv:?}: no factor, no size");
            b.order_target(3.0);
            assert_eq!(sent(&b), Some(3.0), "units still trade");
        }
    }

    /// The value a strategy READS (`OrderBroker::contract_value`) is the unit in the ACCOUNT's money, decision 0183's
    /// factor in it, so a size the order language works out from money (`vike_model::TradeSize::units`, which takes
    /// no factor of its own) is the verbs' above: 10 contracts for 100,000 dollars, where the unit read in yen gave
    /// 0.078125. At a factor of one the unit is read bit for bit; with no factor it is read as it stands, the row its
    /// account keeps (the gate denies that symbol's opening).
    #[test]
    fn the_value_a_strategy_reads_is_in_the_accounts_money() {
        let unit = ContractValue::linear(10_000.0);
        let read = |rate| {
            let mut b = LiveBrokerState { quote_rate: rate, ..on(unit, 128.0, 20_000.0) };
            vike_model::OrderBroker::contract_value(&LiveBroker::new(&mut b), SymbolId::OWN)
        };
        let value = read(1.0 / 128.0).expect("the mount's own symbol");
        assert_eq!(Some(value), unit.in_account(1.0 / 128.0));
        let at = vike_model::TradeSizeAt {
            price: 128.0,
            side: 1,
            equity: 20_000.0,
            value,
            commission: vike_model::Commission::None,
            step: None,
            stop: None,
            atr: f64::NAN,
        };
        assert_eq!(vike_model::order_value(100_000.0).units(&at), Ok(10.0));
        assert_eq!(read(1.0), Some(unit), "the account's own currency");
        assert_eq!(read(f64::NAN), Some(unit), "no factor: the unit as it stands");
    }

    /// The same law through the REAL core: what each lane hands the broker (the mount's own engine's
    /// equity and the contract value of its own symbol) is what the verbs size with.
    mod through_the_core {
        use std::sync::{Arc, Mutex};

        use super::*;
        use vike_execution::testing::{RecordingClient, engine_on};
        use vike_execution::{Account, BalanceMode, Engine};
        use vike_model::RiskLimits;
        use vike_risk::RiskGate;

        use crate::runtime::test_support::core_of;
        use crate::testkit::mount_of;

        struct Idle;
        impl Strategy<LiveBroker<'_>> for Idle {}

        type Seen = Arc<Mutex<Vec<(f64, Option<f64>)>>>;

        /// One tick at `price` on `(venue, symbol)`: `verb` runs on the mount's broker, which records the
        /// equity it saw and the one order it buffered, then CLEARS the buffer (nothing reaches the gate:
        /// the subject is the size, not the venue's answer).
        fn tick(
            core: &mut CoreThread<RecordingClient<OrderSessions>>,
            venue: &str,
            symbol: &str,
            price: f64,
            verb: fn(&mut LiveBroker),
        ) -> (f64, Option<f64>) {
            let seen: Seen = Arc::default();
            let s = Arc::clone(&seen);
            core.drive_strategy_tick_named(venue, symbol, price, price, 8_000, move |_, b| {
                verb(b);
                s.lock().unwrap().push((vike_model::OrderBroker::equity(b), sent(b)));
                b.clear_buffers();
            });
            let got = seen.lock().unwrap().clone();
            assert_eq!(got.len(), 1, "the mount heard the tick once");
            got[0]
        }

        fn mounted(
            engine: Engine<RecordingClient<OrderSessions>>,
            seed: f64,
        ) -> CoreThread<RecordingClient<OrderSessions>> {
            let (venue, symbol) = (engine.venue, engine.symbol);
            let config = CoreConfig {
                seed_cash: seed,
                strategy: Some(mount_of(venue, &symbol, "1m", Box::new(Idle))),
                ..Default::default()
            };
            core_of(engine, Vec::new(), config)
        }

        /// Deribit `BTC-PERPETUAL` on a COIN LEDGER holding 2 BTC: the equity the broker sees is the coin
        /// at the contract's own price (`2·P` dollars), a value of 1,000 is 1,000 contracts at any price,
        /// and 30 % is `0.3 · 2 · P` contracts.
        #[test]
        fn a_deribit_coin_ledger_sizes_by_face_through_the_core() {
            let mut grid = indexmap::IndexMap::new();
            grid.insert("BTC-PERPETUAL".to_string(), ContractValue::inverse(1.0));
            let mut engine = Engine::new(
                Account::new(1.0, Venue::Deribit, Some(grid), BalanceMode::Delta),
                RiskGate::new(RiskLimits::new()),
                RecordingClient::<OrderSessions>::default(),
                Venue::Deribit,
                "BTC-PERPETUAL",
            );
            engine.share_sessions(vike_order_sessions::test_support::table());
            let mut core = mounted(engine, 0.0);
            assert!(core.hot.engine.account.coin_key().is_some(), "precondition: a coin ledger");
            core.hot.engine.account.balance = 2.0; // BTC
            for p in [60_000.0, 100_000.0] {
                let (equity, size) = tick(&mut core, "deribit", "BTC-PERPETUAL", p, |b| {
                    b.order_target_value(1_000.0)
                });
                assert_eq!(equity, 2.0 * p, "the coin at the contract's own price");
                assert_eq!(size, Some(1_000.0), "value at {p}");
                let (_, size) =
                    tick(&mut core, "deribit", "BTC-PERPETUAL", p, |b| b.order_target_percent(0.3));
                assert_eq!(size, Some(0.3 * (2.0 * p)), "percent at {p}");
            }
        }

        /// USDJPY on a USD account, 10,000 units a contract, at 128 with the 0183 factor 1/128: one contract
        /// is 10,000 dollars, so 100,000 dollars is 10 contracts and half of 20,000 is one.
        #[test]
        fn a_pair_quoted_in_another_currency_sizes_through_its_factor() {
            let mut engine =
                engine_on(Venue::Sim, "USDJPY", RecordingClient::<OrderSessions>::default());
            engine.set_account_currency("USD").unwrap();
            engine
                .account
                .admit_quoted(
                    "USDJPY".into(),
                    vike_model::Asset::from_word("JPY").expect("an asset"),
                    Some(ContractValue::linear(10_000.0)),
                    Some((1.0 / 128.0, 8_000)),
                    vike_model::Asset::USD,
                    8_000,
                )
                .unwrap();
            let mut core = mounted(engine, 20_000.0);
            let (_, size) =
                tick(&mut core, "sim", "USDJPY", 128.0, |b| b.order_target_value(100_000.0));
            assert_eq!(size, Some(10.0));
            let (_, size) =
                tick(&mut core, "sim", "USDJPY", 128.0, |b| b.order_target_percent(0.5));
            assert_eq!(size, Some(1.0));
        }

        /// EURUSD MOUNTED on a EUR account (decision 0183's mounted-symbol amendment), declared and NOT YET
        /// RATED: the engine holds no factor, so no verb sizes (it never sizes at par), with or without a lot
        /// size; once the rate lands (0.5 EUR per USD) a value of 1,250 EUR at 1.25 is 2,000 units. The lot
        /// is the ENGINE's: a tick step's broker reads its grid from the engine, as a bar step's does.
        #[test]
        fn a_foreign_quote_without_its_factor_sizes_nothing_until_the_rate_lands() {
            for lot in [None, Some(1.0)] {
                let mut engine =
                    engine_on(Venue::Sim, "EURUSD", RecordingClient::<OrderSessions>::default());
                engine.set_account_currency("EUR").unwrap();
                engine.declare_mount_quote_currency("USD").unwrap();
                engine.gate.limits.lot_size = lot;
                let mut core = mounted(engine, 20_000.0);
                for verb in [
                    (|b: &mut LiveBroker| b.order_target_value(1_250.0)) as fn(&mut LiveBroker),
                    |b| b.order_target_percent(0.5),
                    |b| b.set_holdings(0.5),
                ] {
                    assert_eq!(
                        tick(&mut core, "sim", "EURUSD", 1.25, verb).1,
                        None,
                        "unrated (lot {lot:?}): refused"
                    );
                }
                core.hot
                    .engine
                    .account
                    .admit_quoted(
                        "EURUSD".into(),
                        vike_model::Asset::USD,
                        None,
                        Some((0.5, 8_000)),
                        vike_model::Asset::from_word("EUR").expect("an asset"),
                        8_000,
                    )
                    .unwrap();
                let (_, size) =
                    tick(&mut core, "sim", "EURUSD", 1.25, |b| b.order_target_value(1_250.0));
                assert_eq!(size, Some(2_000.0), "lot {lot:?}");
            }
        }
    }
}
