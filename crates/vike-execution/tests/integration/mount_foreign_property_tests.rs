//! Property suite for the MOUNTED symbol quoted in a currency other than the ledger's (decision 0183, the
//! mounted-symbol amendment): a EUR account mounted on `EURUSD`, whose mount is declared quoted in `USD`
//! (`Engine::declare_mount_quote_currency`) and rated by `AdmitSymbol` of the mounted symbol.
//!
//! The law, against a hand-written oracle that shares no code with the account: **realized PnL of a round
//! trip on the mount is the QUOTE PnL of each closing portion times the rate in force when THAT fill
//! folds** (the margin-account convention of `crates/vike-execution/src/account/fx.rs`'s module doc; no entry
//! rate is stored), whatever rate stood when the position was opened and however the rate moved between
//! the closing fills; and a commission stated in the ACCOUNT's currency is booked exactly as stated.
//!
//! No wall clock is read: every `now_ms` is passed in. FAILURE POLICY: a counterexample is a REAL finding
//! about the engine (never adjust a bound here to make it pass, decision 0021): commit the seed beside this
//! file as `mount_foreign_properties.proptest-regressions` (proptest reads it from beside the source, so it
//! moves WITH this file). A module of the `integration` binary since 2026-10-31.

use proptest::prelude::*;
use vike_execution::testing::RecordingClient;
use vike_execution::{
    Account, AdmitOutcome, BalanceMode, Engine, EventBusOutbox, EventHandler, SymbolAdmission,
};
use vike_model::Venue;
use vike_model::events::{Event, FillEvent, PositionSide, TradeId};
use vike_model::{RiskLimits, SymbolGrid};
use vike_order_sessions::OrderSessions;
use vike_risk::RiskGate;

const VENUE: Venue = Venue::Oanda;
const MOUNT: &str = "EURUSD";
const NOW: i64 = 1_700_000_000_000;

/// The standard the sums agree to, relative to the SCALE of the cancelling terms (a few ULP of it).
const SCALE_TOLERANCE: f64 = 1e-12;

/// A EUR account on `EURUSD` with its mount declared quoted in USD and no rate yet.
fn engine() -> Engine<RecordingClient<OrderSessions>> {
    let mut e = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        MOUNT,
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.set_account_currency("EUR").expect("a currency code");
    e.declare_mount_quote_currency("USD").expect("the mount is declared");
    e.now_ms = NOW;
    e
}

/// The mount's admission at `rate` (EUR per USD), observed at `at`; the engine's clock moves to `at`.
fn admit(e: &mut Engine<RecordingClient<OrderSessions>>, rate: f64, at: i64) -> AdmitOutcome {
    e.now_ms = at;
    e.admit_symbol(&SymbolAdmission {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE),
        symbol: MOUNT.into(),
        grid: SymbolGrid { tick_size: Some(1e-5), lot_size: Some(1.0), ..SymbolGrid::default() },
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: vike_model::Asset::from_word("USD"),
        quote_rate: Some(rate),
        rate_as_of_ms: Some(at),
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    })
}

fn fold(
    e: &mut Engine<RecordingClient<OrderSessions>>,
    id: usize,
    side: i32,
    qty: f64,
    px: f64,
    commission: f64,
) {
    let fill = FillEvent {
        trade_id: TradeId::prefixed("M", id),
        order_client_id: Default::default(),
        venue: VENUE,
        symbol: MOUNT.into(),
        side,
        last_qty: qty,
        last_price: px,
        commission,
        commission_asset: vike_model::Asset::from_word("EUR"),
        liquidity_side: "taker".into(),
        timestamp: 0,
        mark_price: None,
        position_side: PositionSide::Both,
    };
    e.on_event(&Event::Fill(fill), &mut EventBusOutbox::default());
}

proptest! {
    /// Open `total` units at `entry` while the rate is `r0`, then close them in 1 to 4 portions, each at
    /// its own price, after the rate has moved again (a refreshed admission, each step well inside the jump
    /// cap): realized PnL is the sum, over the closing portions, of `quote PnL x the rate in force at that
    /// fold`; the commissions in EUR are the sum of the commissions as stated; nothing remains open.
    #[test]
    fn a_round_trip_on_a_foreign_mount_realizes_the_quote_pnl_at_each_closing_rate(
        long in any::<bool>(),
        entry in 0.5f64..2.5,
        r0 in 0.3f64..2.0,
        open_commission in 0.0f64..5.0,
        legs in prop::collection::vec((1u32..=200_000, 0.5f64..2.5, 0.9f64..1.1, 0.0f64..5.0), 1..5),
    ) {
        let mut e = engine();
        prop_assert_eq!(admit(&mut e, r0, NOW), AdmitOutcome::Mounted);

        let side = if long { 1 } else { -1 };
        let total: f64 = legs.iter().map(|l| f64::from(l.0)).sum();
        fold(&mut e, 0, side, total, entry, open_commission);

        let (mut rate, mut at) = (r0, NOW);
        let (mut want, mut scale, mut commissions) = (0.0_f64, 0.0_f64, 0.0_f64);
        commissions += open_commission;
        for (i, (qty, exit, step, commission)) in legs.iter().enumerate() {
            at += 1_000;
            rate *= step;
            prop_assert_eq!(admit(&mut e, rate, at), AdmitOutcome::Mounted);
            fold(&mut e, i + 1, -side, f64::from(*qty), *exit, *commission);
            want += f64::from(side) * (exit - entry) * f64::from(*qty) * rate;
            scale += f64::from(*qty) * exit.max(entry) * rate;
            commissions += commission;
        }

        let got = e.account.realized_pnl;
        prop_assert!(
            (got - want).abs() <= SCALE_TOLERANCE * scale,
            "realized {got} want {want} (scale {scale}, last rate {rate})"
        );
        let held = e.account.positions.get(&(vike_model::InstrumentKey::new(VENUE, MOUNT), PositionSide::Both));
        prop_assert_eq!(held.map(|p| p.size), Some(0.0), "every unit was closed");
        prop_assert_eq!(e.account.commissions_paid.to_bits(), commissions.to_bits(), "EUR commissions are booked as stated");
        prop_assert_eq!(e.account.commissions_unconverted(), 0);
    }
}
