//! The audience rule, pinned per lane — `crates/vike-core/src/runtime/cold/subscriptions.rs`'s
//! `mount_hears`, the ONE place that says which mounts a market message reaches.
//!
//! One test per [`Audience`] variant (plus one on how the tick rule reads a leg's venue). Each asks
//! the rule directly (no lane, no dispatch) about a fixed set of mounts and pins a case that hears
//! (the mount's own symbol, a declared leg) and a case that does not (the wrong venue, the wrong
//! interval, a leg the lane never consults). The tests that go through `pin` then tombstone one mount
//! that WOULD hear and pin that its slot goes quiet; the Tick-vs-Reference disjointness test only
//! asks. The lanes' own behaviour (who runs, in which order, under which mount index) stays pinned
//! by `multi_mount_tests` and `mount_account_tests`; this file is what keeps a lane's rule and the
//! tick lane's table from drifting apart.
//!
//! **The tick table equals the rule.** The tick lane does not ask the rule per slot; it reads the
//! table `rebuild_tick_audience` builds from it. The second half of this file holds the table to the
//! rule (same slots, same order, for every probed pair and for every pair the table holds) on a fresh
//! core, after a runtime unmount, after runtime mounts, and on a two-account core: a table that
//! drifted from the rule is a mount silently deaf to its ticks, and no lane test would say why. The
//! one deliberate exception is a slot a strategy-hook PANIC leaves empty, which the tick lane's
//! `is_some()` re-check covers (`the_tick_lane_skips_a_slot_left_empty_by_a_hook_panic`).
//!
//! Every probe names its message in words and reads them into a key as a lane's door does
//! (`Venue::from_word`, the symbol interned as a declaration interns it): the rule compares keys only.
//!
//! White-box, in-crate: it needs `Audience` (crate-private) and `core_with` (the runtime's in-crate
//! synchronous builder). `use super::*` imports the runtime module, the sibling-test-module idiom of
//! `multi_mount_tests`.

use super::*;
use std::sync::Mutex;
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, MountSpec};
use vike_marketdata::TickQuote;
use vike_marketdata::test_support::bar_interval;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::accounts::account_keys::AccountLabel;
use vike_order_sessions::OrderSessions;
use vike_risk::RiskGate;

use crate::runtime::cold::subscriptions::Audience;
// The runtime's shared white-box builders: a synchronous `CoreThread` over caller-supplied engines
// (`core_of`) or over the default sim engine (`core_with`).
use crate::runtime::test_support::{core_of, core_with};

/// A mount that does nothing: the rule reads only a mount's coordinates.
struct Mute;

impl Strategy<LiveBroker<'_>> for Mute {}

/// A mount on the `sim` venue (the only engine the core has) with its own `controller_id`, so mounts
/// that share a series do not collide on the derived mount id.
fn mount(
    controller_id: &str,
    symbol: &str,
    interval: &str,
    symbols: Vec<MountLeg>,
    underlying_symbol: Option<&str>,
) -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols,
        controller_id: Some(controller_id.to_string()),
        underlying_symbol: underlying_symbol.map(str::to_string),
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        interval: interval.into(),
        strategy: Box::new(Mute).into(),
    }
}

/// The slot of the mount the tests tombstone: it hears on every lane that a mount of its coordinates
/// can, which is what makes its silence after the unmount a fact about the slot and not about the
/// probe.
const GONE: usize = 4;

/// Six mounts, all on `sim`, in this slot order:
///
/// - 0 `leg-a`: BTCUSDT 1m, declares ETHUSDT (same venue);
/// - 1 `5m-under`: BTCUSDT 5m, watches SPOT as its underlying;
/// - 2 `plain`: ETHUSDT 1m, nothing declared;
/// - 3 `cross`: BTCUSDT 1m, declares BTC-USDT-SWAP on `okx`;
/// - 4 `gone` ([`GONE`]): BTCUSDT 1m, declares both legs above and watches SPOT;
/// - 5 `own-venue-leg`: ADAUSDT 1m, declares XRPUSDT on `sim`, ITS OWN venue (last, so the
///   tombstoned slot's index does not move): the only mount that can tell `Audience::Reference`'s
///   venue guard from its leg test, since a foreign-venue leg alone would be rejected either way.
fn audience_core() -> CoreThread<RecordingClient<OrderSessions>> {
    core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount(
            "leg-a",
            "BTCUSDT",
            "1m",
            vec![MountLeg::same_venue("ETHUSDT")],
            None,
        )),
        extra_mounts: vec![
            mount("5m-under", "BTCUSDT", "5m", Vec::new(), Some("SPOT")),
            mount("plain", "ETHUSDT", "1m", Vec::new(), None),
            mount(
                "cross",
                "BTCUSDT",
                "1m",
                vec![MountLeg::at("BTC-USDT-SWAP", vike_model::Venue::Okx)],
                None,
            ),
            mount(
                "gone",
                "BTCUSDT",
                "1m",
                vec![
                    MountLeg::same_venue("ETHUSDT"),
                    MountLeg::at("BTC-USDT-SWAP", vike_model::Venue::Okx),
                ],
                Some("SPOT"),
            ),
            mount(
                "own-venue-leg",
                "ADAUSDT",
                "1m",
                vec![MountLeg::at("XRPUSDT", vike_model::Venue::Sim)],
                None,
            ),
        ],
        ..CoreConfig::default()
    })
}

/// The key of `(venue, symbol)`, the words read as a lane's door reads them: the venue by `Venue::from_word` (`None`
/// for a word no venue has) and the symbol interned as a declaration interns it (`MountLeg::symbol_key`).
fn key_of(venue: &str, symbol: &str) -> Option<vike_model::InstrumentKey> {
    Some(vike_model::InstrumentKey::new(Venue::from_word(venue)?, symbol))
}

/// The slots that hear `key` on `audience`, in slot order.
fn hearers_of(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    key: vike_model::InstrumentKey,
    audience: Audience,
) -> Vec<usize> {
    (0..core.hot.mounts.len()).filter(|&i| core.mount_hears(i, key, audience)).collect()
}

/// The slots that hear `(venue, symbol)` on `audience`, in slot order ([`key_of`]): a word no venue has names no slot.
fn hearers(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    venue: &str,
    symbol: &str,
    audience: Audience,
) -> Vec<usize> {
    key_of(venue, symbol).map_or_else(Vec::new, |key| hearers_of(core, key, audience))
}

/// One probe: `(venue, symbol, audience, the slots that hear it while every mount is live)`.
type Probe<'a> = (&'a str, &'a str, Audience, &'a [usize]);

/// Pin every probe on the fresh core, then unmount [`GONE`] and pin them again with its slot removed
/// from every expectation: a tombstoned slot hears nothing, and the others do not move.
fn pin(probes: &[Probe<'_>]) {
    let mut core = audience_core();
    for &(venue, symbol, audience, want) in probes {
        assert_eq!(
            hearers(&core, venue, symbol, audience),
            want,
            "every mount live: ({venue}, {symbol}) on {audience:?}"
        );
    }
    core.unmount_strategy_runtime("gone", vike_model::UnmountPosition::Keep);
    assert!(core.hot.mounts[GONE].is_none(), "the unmount left slot {GONE} a tombstone");
    for &(venue, symbol, audience, want) in probes {
        let want: Vec<usize> = want.iter().copied().filter(|&i| i != GONE).collect();
        assert_eq!(
            hearers(&core, venue, symbol, audience),
            want,
            "slot {GONE} tombstoned: ({venue}, {symbol}) on {audience:?}"
        );
        let key = key_of(venue, symbol).expect("a probe names a venue");
        assert!(
            !core.mount_hears(GONE, key, audience),
            "a tombstoned slot hears nothing: ({venue}, {symbol}) on {audience:?}"
        );
    }
}

/// A factory for the runtime-mount half: every spec resolves to a [`Mute`].
fn mute_factory() -> StrategyFactory {
    Box::new(|_spec: &MountSpec| Ok((Box::new(Mute), None)))
}

/// A runtime mount spec on `sim` at 1m, under its own `controller_id`.
fn sim_spec(controller_id: &str, symbol: &str) -> MountSpec {
    MountSpec {
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        account: None,
        controller_id: Some(controller_id.to_string()),
        file: None,
        name: Some("mute".into()),
        rhai: None,
        params: vike_model::params::Params::new(),
        order_client_id_code: None,
    }
}

/// The slot of the mount with declared legs, the one [`the_tick_table_follows_a_runtime_unmount`]
/// takes out: it sits in the MIDDLE, so the slots after it keep their indices.
const LEGS: usize = 2;

/// Five mounts, all on `sim`, in this slot order, plus a strategy factory for runtime mounts:
///
/// - 0 `pair-1m`: BTCUSDT 1m;
/// - 1 `pair-5m`: BTCUSDT 5m, the second mount on one pair;
/// - 2 `legs` ([`LEGS`]): BTCUSDT 1m, declaring ETHUSDT TWICE, its own BTCUSDT, and BTC-USDT-SWAP on
///   `okx` (the repeats are what "a slot enters a pair at most once" is about);
/// - 3 `eth`: ETHUSDT 1m, nothing declared, a plain mount on the leg's symbol;
/// - 4 `sol`: SOLUSDT 1m, a mount on another symbol.
fn table_core() -> CoreThread<RecordingClient<OrderSessions>> {
    core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount("pair-1m", "BTCUSDT", "1m", Vec::new(), None)),
        extra_mounts: vec![
            mount("pair-5m", "BTCUSDT", "5m", Vec::new(), None),
            mount(
                "legs",
                "BTCUSDT",
                "1m",
                vec![
                    MountLeg::same_venue("ETHUSDT"),
                    MountLeg::same_venue("ETHUSDT"),
                    MountLeg::same_venue("BTCUSDT"),
                    MountLeg::at("BTC-USDT-SWAP", vike_model::Venue::Okx),
                ],
                None,
            ),
            mount("eth", "ETHUSDT", "1m", Vec::new(), None),
            mount("sol", "SOLUSDT", "1m", Vec::new(), None),
        ],
        strategy_factory: Some(mute_factory()),
        ..CoreConfig::default()
    })
}

/// The tick table's row of `(venue, symbol)`, the word read as a lane's door reads it: `None` for a word no venue
/// has, as for a pair nobody hears.
fn row_of(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    venue: &str,
    symbol: &str,
) -> Option<Arc<[usize]>> {
    core.tick_audience_of(vike_model::InstrumentKey::new(Venue::from_word(venue)?, symbol))
}

/// The tick table's answer for `(venue, symbol)` as a list, `None` read as nobody.
fn table(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    venue: &str,
    symbol: &str,
) -> Vec<usize> {
    row_of(core, venue, symbol).map(|slots| slots.to_vec()).unwrap_or_default()
}

#[path = "audience/reaches.rs"]
#[cfg(test)]
mod reaches;

#[path = "audience/tick_table.rs"]
#[cfg(test)]
mod tick_table;

#[path = "audience/emptied_slots.rs"]
#[cfg(test)]
mod emptied_slots;

#[path = "audience/tick_row_series.rs"]
#[cfg(test)]
mod tick_row_series;
