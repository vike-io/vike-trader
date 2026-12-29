//! What a restore gives back: `restore_runtime_state` onto a mount-built engine, and the board `from_snapshot` re-seeds.

use super::*;
use vike_order_sessions::OrderSessions;

/// `restore_runtime_state` writes the folded account, the three dedup sets and the gate's
/// window onto a mount-built engine, and leaves its limits, route key, trading state and
/// configuration alone.
#[test]
fn restore_runtime_state_keeps_limits_client_and_route_key() {
    vike_order_sessions::test_support::in_table(|| {
        use crate::account::PositionEntry;
        let mut journaled = engine_with_state();
        journaled.account.positions.insert(
            (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"), PositionSide::Both),
            PositionEntry { size: 3.0, average_price: 99.0, ..Default::default() },
        );
        journaled.account.realized_pnl = 12.5;
        journaled.account.commissions_paid = 0.25;
        journaled
            .seed_seen_trade_ids([vike_model::events::TradeId::new("t-1").expect("non-empty")]);
        journaled.trading_state = vike_model::TradingState::Reducing;
        journaled.gate.set_throttle_times(vec![900, 950]);
        let snap = journaled.snapshot_state();

        let limits = RiskLimits { max_notional_per_order: Some(5.0), ..RiskLimits::default() };
        let mut live = Engine::new(
            Account::new(1.0, vike_model::Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(limits.clone()),
            RecordingClient::<OrderSessions>::default(),
            vike_model::Venue::Sim,
            "BTCUSDT",
        );
        live.route_key = sim_alt();
        live.equity_seed = 777.0;
        live.restore_runtime_state(&snap);

        assert_eq!(
            live.position_size(vike_model::events::PositionSide::Both),
            3.0,
            "the position came back"
        );
        assert_eq!(live.account.realized_pnl, 12.5);
        assert_eq!(live.account.commissions_paid, 0.25);
        assert!(live.seen_trade_ids().any(|t| t == "t-1"), "with its dedup");
        assert_eq!(live.gate.throttle_times(), vec![900, 950], "the rate window came back");
        assert_eq!(*live.gate.limits, limits, "the settings' limits stay");
        assert_eq!(live.route_key, sim_alt(), "the engine keeps its own route key");
        assert_eq!(live.trading_state, vike_model::TradingState::Active, "the caller decides it");
        assert_eq!(live.equity_seed, 777.0, "configuration stays");
        assert!(live.registry.is_empty(), "no journaled order enters the registry at boot");
    })
}

/// The boot restore tells the client each restored position of its venue, at the gate's figure
/// (`ExecutionClient::on_position`), so a paper book's reduce-only law meets the position the engine
/// holds (decision 0237's amendment); another venue's position is not this client's.
#[test]
fn restore_runtime_state_tells_the_client_the_restored_positions() {
    vike_order_sessions::test_support::in_table(|| {
        use crate::account::PositionEntry;
        let mut journaled = engine_with_state();
        for (venue, symbol, size) in
            [(vike_model::Venue::Sim, "BTCUSDT", 3.0), (vike_model::Venue::Bybit, "ETHUSDT", 1.0)]
        {
            journaled.account.positions.insert(
                (vike_model::InstrumentKey::new(venue, symbol), PositionSide::Both),
                PositionEntry { size, average_price: 99.0, ..Default::default() },
            );
        }
        let snap = journaled.snapshot_state();

        let mut live = Engine::new(
            Account::new(1.0, vike_model::Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::default()),
            RecordingClient::<OrderSessions>::default(),
            vike_model::Venue::Sim,
            "BTCUSDT",
        );
        live.restore_runtime_state(&snap);
        assert_eq!(live.client.positions, vec![("BTCUSDT".to_string(), 3.0)]);
    })
}

/// The boot restore tells the client the lot of every symbol a fill can land on (`ExecutionClient::on_lot`), not only
/// a position's: the mount's, each other one it accepts and each journaled order's, whose book the boot rests again and
/// may fill several times in its first bar.
#[test]
fn restore_runtime_state_tells_the_client_the_lot_of_every_symbol_a_fill_can_land_on() {
    vike_order_sessions::test_support::in_table(|| {
        let mut snap = engine_with_state().snapshot_state();
        snap.registry[0].1.request.symbol = "SOLUSDT".into();
        let limits = RiskLimits { lot_size: Some(0.1), ..RiskLimits::default() };
        let mut live = Engine::new(
            Account::new(1.0, vike_model::Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(limits),
            RecordingClient::<OrderSessions>::default(),
            vike_model::Venue::Sim,
            "BTCUSDT",
        );
        assert_eq!(live.client.lots, vec![("BTCUSDT".to_string(), 0.1)], "stated at assembly");
        live.set_extra_symbols(vec![vike_marketdata::Symbol::new("ETHUSDT")]);
        live.client.lots.clear();
        live.restore_runtime_state(&snap);
        let lot = |symbol: &str| (symbol.to_string(), 0.1);
        assert_eq!(live.client.lots, vec![lot("BTCUSDT"), lot("ETHUSDT"), lot("SOLUSDT")]);
    })
}

/// The boot restore of a journaled `Authoritative` account onto a mount-built (`Delta`) engine
/// brings the mode with the absolute balance, so the engine's resolved equity is the wallet and
/// not the wallet plus the configured seed, and the next `Snapshot` states the mode it came from.
#[test]
fn restore_runtime_state_keeps_an_authoritative_balance_out_of_the_seed() {
    vike_order_sessions::test_support::in_table(|| {
        let mut journaled = engine_with_state();
        journaled.account.balance = 5_000.0;
        journaled.account.balance_mode = BalanceMode::Authoritative;
        let snap = journaled.snapshot_state();

        let mut live = Engine::new(
            Account::new(1.0, vike_model::Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits::default()),
            RecordingClient::<OrderSessions>::default(),
            vike_model::Venue::Sim,
            "BTCUSDT",
        );
        live.restore_runtime_state(&snap);

        let config = crate::price_board::PriceBoardConfig::default();
        assert_eq!(live.resolved_equity(1_000.0, &config), 5_000.0, "no seed on top of the wallet");
        assert_eq!(live.snapshot_state().account.balance_mode, BalanceMode::Authoritative);
    })
}

/// `from_snapshot` PriceBoard re-seed (self-consistency): `PriceBoard` sits OUTSIDE
/// `EngineSnapshot`, so a journal restore rebuilds `Account.marks` but would leave the read-side
/// board EMPTY — and `resolved_position_price` (the price the resolver-routed gate now reads)
/// would return `Missing`/0.0 for a symbol whose restored mark is actually fresh, the two mark
/// stores disagreeing until the next tick. Assert the board answers the restored mark BEFORE any
/// tick, matching `Account.marks`.
#[test]
fn from_snapshot_reseeds_price_board_from_restored_marks() {
    vike_order_sessions::test_support::in_table(|| {
        use crate::account::PositionEntry;
        use crate::price_board::PriceBoardConfig;
        let mut e = engine_with_state();
        // A real open position plus a fresh venue mark in Account.marks.
        e.account.positions.insert(
            (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"), PositionSide::Both),
            PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
        );
        e.account.set_mark_from(
            vike_model::Venue::Sim,
            "BTCUSDT",
            105.0,
            crate::MarkSource::VenueMark,
            1_000,
        );
        let snap = e.snapshot_state();
        assert!(
            snap.account
                .marks
                .iter()
                .any(|((v, s), m)| *v == vike_model::Venue::Sim && s == "BTCUSDT" && *m == 105.0),
            "precondition: the mark rode into the snapshot"
        );

        let restored = Engine::from_snapshot(
            &snap,
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("the snapshot restores");
        let pos = restored.position_size(vike_model::events::PositionSide::Both);
        assert_eq!(pos, 2.0, "precondition: the position restored");
        // BEFORE any tick: the resolver must return the restored mark, not Missing/0.0.
        assert_eq!(
            restored.resolved_position_price(
                vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
                pos,
                &PriceBoardConfig::default()
            ),
            Some(105.0),
            "PriceBoard must be re-seeded from Account.marks on restore"
        );
        // and the account side agrees — the two mark stores are consistent post-restore.
        assert_eq!(
            restored
                .account
                .mark_of(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT")),
            Some(105.0)
        );
    })
}
