//! The drawdown latch measures the daemon's OWN PnL, and the margin-call sweep prices on one basis.

use super::*;
use crate::runtime::test_support::{
    DRAWDOWN_LATCH_NOTES, core_of, drive_bar, said_note, said_notes, sim_engine_with,
};
use std::assert_matches;
use vike_execution::testing::{cents, engine_on};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

#[path = "drawdown_latch/own_pnl.rs"]
#[cfg(test)]
mod own_pnl;

#[path = "drawdown_latch/margin_call_basis.rs"]
#[cfg(test)]
mod margin_call_basis;

#[path = "drawdown_latch/price_only_sweep.rs"]
#[cfg(test)]
mod price_only_sweep;

#[path = "drawdown_latch/stale_engine.rs"]
#[cfg(test)]
mod stale_engine;

#[path = "drawdown_latch/held_book.rs"]
#[cfg(test)]
mod held_book;

/// A node of two PRICE-ONLY engines, `a` the primary (seed `seeds.0`) and `b` (seed `seeds.1`), with the margin
/// call armed and a 20% latch.
pub(super) fn two_leg_core(
    a: (&str, &str),
    b: (&str, &str),
    seeds: (f64, f64),
) -> CoreThread<RecordingClient<OrderSessions>> {
    core_of(
        engine_on(
            vike_model::Venue::from_word(a.0).expect("a venue word"),
            a.1,
            RecordingClient::<OrderSessions>::default(),
        ),
        vec![(
            seeds.1,
            engine_on(
                vike_model::Venue::from_word(b.0).expect("a venue word"),
                b.1,
                RecordingClient::<OrderSessions>::default(),
            ),
        )],
        CoreConfig {
            seed_cash: seeds.0,
            margin_call: Some(vike_model::MarginCallConfig {
                maintenance_margin_requirement: 0.05,
                warn_fraction: 0.05,
                buffer: 0.10,
            }),
            max_drawdown: Some(0.2),
            price_only: Some(PriceOnlyConfig {
                venues: [a.0, b.0]
                    .iter()
                    .map(|v| vike_model::Venue::from_word(v).expect("a venue word"))
                    .collect(),
                sweep_interval: std::time::Duration::from_secs(30),
                max_price_age: std::time::Duration::from_secs(60),
                price_source: Default::default(),
            }),
            ..CoreConfig::default()
        },
    )
}

/// The node's first trip note (`core.risk.drawdown_latch.tripped`); panics naming the ring when it said none.
pub(super) fn latch_trip(
    core: &CoreThread<RecordingClient<OrderSessions>>,
) -> vike_errors::ErrorCode {
    let trips = said_note(core, NoteCoreRiskId::LatchTripped.word());
    *trips.first().unwrap_or_else(|| panic!("no trip note: {:?}", core.hot.recent))
}

/// Every id whose line began `price-only risk sweeps SKIP`.
pub(super) const PRICE_ONLY_SKIPS: [NoteCoreRiskId; 3] =
    [NoteCoreRiskId::SkipNetwork, NoteCoreRiskId::SkipStale, NoteCoreRiskId::SkipStaleLatch];

/// The skip notes of any of `ids` the core said of `venue`'s engine (their first param), oldest first.
pub(super) fn skips_of(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    ids: &[NoteCoreRiskId],
    venue: Venue,
) -> Vec<vike_errors::ErrorCode> {
    let named = vike_errors::ParamValue::Venue(venue.code());
    let words: Vec<&str> = ids.iter().map(|id| id.word()).collect();
    said_notes(core, &words)
        .into_iter()
        .filter(|code| code.params().first() == Some(&named))
        .collect()
}

/// The age a stale skip note names, its `age_s` (the fourth field of every `SkipStale*` variant).
pub(super) fn skip_age(code: &vike_errors::ErrorCode) -> i64 {
    match code.params().get(3) {
        Some(vike_errors::ParamValue::Int(age_s)) => *age_s,
        other => panic!("{code:?} names no age: {other:?}"),
    }
}
