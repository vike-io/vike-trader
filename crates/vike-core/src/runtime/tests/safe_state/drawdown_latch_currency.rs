//! The drawdown latch and the published totals fold PER CURRENCY GROUP (decision 0183, item 13).
//!
//! Every engine books in its own account's currency, so a curve that adds a EUR engine's figures to a
//! USD engine's is no money in either: a EUR loss hides behind a dollar gain, or two small
//! losses in different currencies read as one big one. The latch keeps `(base, pnl, peak)` per
//! group (engine 0's group in the latch's first slot, every other in a slot of its own) and trips
//! when ANY group breaches; the published totals are the PRIMARY group's alone (the first LIVE engine's:
//! `snapshot::build` folds engine 0's and the publish site restates it when engine 0 is a tombstone),
//! `Portfolio::ledger_totals` answers the rest and `Portfolio::group_curves` lets a push alert watch them. A node of ONE currency, which is every node today,
//! is covered by `drawdown_latch.rs` and `crates/vike-core/tests/integration/drawdown_measures_own_pnl.rs`,
//! unchanged; the last test here pins that its notes and state did not move.

use super::*;
use crate::runtime::test_support::{
    DRAWDOWN_LATCH_NOTES, core_of, publish_now, said_notes, sim_engine_with, word_id,
};
use crate::testkit::mount_of;
use vike_execution::testing::cents;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

#[path = "drawdown_latch_currency/group_latch.rs"]
#[cfg(test)]
mod group_latch;

#[path = "drawdown_latch_currency/adopted_wallet.rs"]
#[cfg(test)]
mod adopted_wallet;

#[path = "drawdown_latch_currency/published_groups.rs"]
#[cfg(test)]
mod published_groups;

/// A flat engine on `venue` whose account the node TOLD it is in `currency` (as the node does at assembly).
fn engine_in(venue: Venue, currency: &str) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = Engine::new(
        Account::new(1.0, venue, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        venue,
        "EURUSD",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.set_account_currency(currency).expect("a currency code");
    e
}

/// A core whose PRIMARY is the sim USD engine and whose extras are `(venue, currency)` engines, every
/// engine seeded with `seed`. The booked loss is set per engine by the test (`account.realized_pnl`).
fn core_in(seed: f64, extras: &[(&str, &str)]) -> CoreThread<RecordingClient<OrderSessions>> {
    let extras = extras
        .iter()
        .map(|(venue, currency)| {
            (seed, engine_in(vike_model::Venue::from_word(venue).expect("a venue word"), currency))
        })
        .collect();
    let mut core = core_of(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        extras,
        CoreConfig { seed_cash: seed, ..CoreConfig::default() },
    );
    core.hot.config.seed_cash = seed;
    core
}

/// [`core_in`] with the PRIMARY engine in `primary` too (`(venue, currency)`), so a test can put engine 0 in
/// any group.
fn core_led_by(
    seed: f64,
    primary: (&str, &str),
    extras: &[(&str, &str)],
) -> CoreThread<RecordingClient<OrderSessions>> {
    let extras = extras
        .iter()
        .map(|(venue, currency)| {
            (seed, engine_in(vike_model::Venue::from_word(venue).expect("a venue word"), currency))
        })
        .collect();
    core_of(
        engine_in(vike_model::Venue::from_word(primary.0).expect("a venue word"), primary.1),
        extras,
        CoreConfig { seed_cash: seed, ..CoreConfig::default() },
    )
}

/// Stop the running account `key` (phase one of a stop: the engine becomes a tombstone).
fn stop_account(core: &mut CoreThread<RecordingClient<OrderSessions>>, key: &str, now_ms: i64) {
    core.apply_account_change(
        vike_execution::AccountChange::StopEngine {
            not_running: vike_execution::ArmingNotRunningView {
                account: vike_model::accounts::account_keys::AccountNamed::of(
                    key,
                    vike_model::accounts::account_keys::AccountLabel::Default,
                ),
                tier: None,
                reason: "account inactive".to_string(),
                block: Some(vike_model::ArmingBlock::AccountInactive),
                refusal_id: None,
            },
        },
        now_ms,
    );
}

/// Every drawdown-latch note the core said (a trip or a disarm, of the node or of a group), oldest first.
fn latch_notes(core: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<vike_errors::ErrorCode> {
    said_notes(core, &DRAWDOWN_LATCH_NOTES.map(NoteCoreRiskId::word))
}

/// Whether `code` names the currency group `group` (its first param, a `Symbol`: every `…Group` and wallet-wait id's).
fn names_group(code: &vike_errors::ErrorCode, group: &str) -> bool {
    code.params().first() == Some(&vike_errors::ParamValue::symbol(group))
}

/// Whether `code` is the trip note of the currency group `group` (`core.risk.drawdown_latch.tripped_group`).
fn trips_group(code: &vike_errors::ErrorCode, group: &str) -> bool {
    code.id == word_id(NoteCoreRiskId::LatchTrippedGroup.word()) && names_group(code, group)
}

/// Whether the core said any disarm note, of the node or of a group.
fn disarmed(core: &CoreThread<RecordingClient<OrderSessions>>) -> bool {
    let ids = [NoteCoreRiskId::LatchDisarmed, NoteCoreRiskId::LatchDisarmedGroup];
    !said_notes(core, &ids.map(NoteCoreRiskId::word)).is_empty()
}

fn all_reducing(core: &CoreThread<RecordingClient<OrderSessions>>) -> bool {
    core.hot.engine.trading_state == TradingState::Reducing
        && core.hot.extra_engines.iter().all(|(_, e)| e.trading_state == TradingState::Reducing)
}
