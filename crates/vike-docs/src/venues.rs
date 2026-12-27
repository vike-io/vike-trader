//! `venues.json` — one record per roster venue, rendered from the per-venue capability tables.
//! - `wiring` — `vike_venues::venue_wiring::wiring_for`'s `Wiring::as_str`: how the trading
//!   daemon wires the venue's exec and reconcile sides (`crates/vike-venues/src/venue_wiring.rs`).
//! - `capabilities` — `vike_venues::capabilities_for` (`crates/vike-venues/src/venue_caps.rs`): what the ADAPTER
//!   wires today.
//! - `margin` — `vike_venues::venue_margin_support`: what the EXCHANGE offers (vendor-doc
//!   transcription — that module's evidence-class note travels with the data, not with this
//!   renderer).
//! - `fees` — `vike_venues::commission_schedule_for`, the DEFAULT registry: polymarket renders `free`; the
//!   V2 probability curve is the `commission_schedule_for_with_pm_curve` OPT-IN and is deliberately not
//!   exported, for the same default-compatibility reason that registry keeps `Free`.
//! - `modify_semantics` — `vike_venues::modify_semantics`: what a modify's QUANTITY means on this
//!   venue. ⚠ A second table on the axis of `capabilities.supports_modify`, keyed differently (`capabilities_for`
//!   resolves a per-BACKEND row), so a record can carry a pair that reads as a contradiction.
//! - `modify_semantics_note` — `vike_venues::venue_modify`'s `CAPABILITIES_DISAGREEMENTS` through
//!   `vike_venues::modify_capabilities_note`: that pair's explanation, or `null` when the two agree (every
//!   roster venue but ibkr today). Gated in both directions by
//!   `crates/vike-docs/tests/docs_data_gate/venues.rs`'s
//!   `an_incoherent_modify_pair_is_explained_and_a_coherent_one_is_not`.
//! - `attribution` — `vike_venues::attribution::attribution_for`.
//! - `tif` — `vike_venues::venue_time_in_force::venue_time_in_force`, one entry per [`vike_model::TimeInForce`]
//!   (every `TimeInForce::ALL` member, for every venue; the key SET is the contract, its order is
//!   not — see the crate doc's "Output contract"). ⚠ Keyed by ROSTER id only: binance's entry is
//!   its SPOT lane, and the `"binance-perp"` LANE sub-key (see `venue_time_in_force`'s own doc) is
//!   deliberately not exported — a lane sub-key is not a roster venue. The `"binance-perp"` commission
//!   lane is skipped on the same grounds.

use serde_json::{Value, json};
use vike_model::{CommissionSchedule, MarginMode, MarginModeSwitch, TimeInForce, VENUES};
use vike_venues::attribution::{AttributionMechanic, attribution_for};
use vike_venues::venue_time_in_force::{TimeInForceOutcome, venue_time_in_force};
use vike_venues::venue_wiring::wiring_for;
use vike_venues::{
    ModifySemantics, TriggerType, VenueCapabilities, capabilities_for, commission_schedule_for,
    modify_capabilities_note, modify_semantics, venue_caps::DataClientCapabilities,
    venue_margin_support, venue_margin_support::VenueMarginSupport,
};

/// Lowercase canonical name for a [`TimeInForce`] — the KEY vocabulary of the `tif` object and the
/// element vocabulary of `supported_tifs`/`accepted_tifs` (canonical names, never venue wire
/// strings — those live inside each `tif` entry's `wire` field).
const fn time_in_force_name(tif: TimeInForce) -> &'static str {
    match tif {
        TimeInForce::Gtc => "gtc",
        TimeInForce::Ioc => "ioc",
        TimeInForce::Fok => "fok",
        TimeInForce::Gtd => "gtd",
        TimeInForce::Day => "day",
        TimeInForce::PostOnly => "post_only",
        TimeInForce::AtOpen => "at_open",
        TimeInForce::AtClose => "at_close",
    }
}

const fn margin_mode_name(mode: MarginMode) -> &'static str {
    match mode {
        MarginMode::Cash => "cash",
        MarginMode::Cross => "cross",
        MarginMode::Isolated => "isolated",
    }
}

const fn switch_mechanism_name(mechanism: MarginModeSwitch) -> &'static str {
    match mechanism {
        MarginModeSwitch::PerOrderField => "per-order-field",
        MarginModeSwitch::PerSymbolEndpoint => "per-symbol-endpoint",
        MarginModeSwitch::AtLeverageSet => "at-leverage-set",
        MarginModeSwitch::AccountLevel => "account-level",
        MarginModeSwitch::NotApplicable => "not-applicable",
    }
}

const fn trigger_type_name(trigger: TriggerType) -> &'static str {
    match trigger {
        TriggerType::StopLoss => "stop-loss",
        TriggerType::TakeProfit => "take-profit",
    }
}

const fn modify_semantics_name(modify: ModifySemantics) -> &'static str {
    match modify {
        ModifySemantics::InPlaceTotal => "in-place-total",
        ModifySemantics::CancelReplace => "cancel-replace",
        ModifySemantics::InPlaceRemaining => "in-place-remaining",
        ModifySemantics::Unsupported => "unsupported",
        ModifySemantics::Unknown => "unknown",
    }
}

/// [`CommissionSchedule`] as a tagged object: `kind` names the shape, the shape's own fields ride beside
/// it. Exhaustive on purpose — a new variant is a compile error here, never a silent omission.
fn commission_value(commissions: CommissionSchedule) -> Value {
    match commissions {
        CommissionSchedule::PercentMakerTaker { maker_bps, taker_bps } => {
            json!({ "kind": "percent-maker-taker", "maker_bps": maker_bps, "taker_bps": taker_bps })
        }
        CommissionSchedule::PerShareWithFloor { per_share, min, max_percent: max_pct } => {
            json!({ "kind": "per-share-with-floor", "per_share": per_share, "min": min, "max_percent": max_pct })
        }
        CommissionSchedule::PercentOfUnderlying { bps, premium_cap_percent: premium_cap_pct } => {
            json!({ "kind": "percent-of-underlying", "bps": bps, "premium_cap_percent": premium_cap_pct })
        }
        CommissionSchedule::BpsWithFloor { bps, min } => {
            json!({ "kind": "bps-with-floor", "bps": bps, "min": min })
        }
        CommissionSchedule::ProbabilityScaled { taker_rate, maker_rate, maker_rebate_share } => {
            json!({
                "kind": "probability-scaled",
                "taker_rate": taker_rate,
                "maker_rate": maker_rate,
                "maker_rebate_share": maker_rebate_share,
            })
        }
        CommissionSchedule::Free => json!({ "kind": "free" }),
    }
}

/// [`AttributionMechanic`] as a tagged object, same convention as [`commission_value`].
fn attribution_value(mechanic: AttributionMechanic) -> Value {
    match mechanic {
        AttributionMechanic::OrderClientIdPrefix { max_total_len } => {
            json!({ "kind": "order-client-id-prefix", "max_total_len": max_total_len })
        }
        AttributionMechanic::Header { name } => json!({ "kind": "header", "name": name }),
        AttributionMechanic::OrderTag { field, max_len } => {
            json!({ "kind": "order-tag", "field": field, "max_len": max_len })
        }
        AttributionMechanic::SignedBuilder { needs_onchain_approval } => {
            json!({ "kind": "signed-builder", "needs_onchain_approval": needs_onchain_approval })
        }
        AttributionMechanic::None => json!({ "kind": "none" }),
    }
}

/// One [`TimeInForceOutcome`] as a tagged object. `Coerced`'s `from` is the entry's own key, so only the
/// substituted `to` and the wire string are carried.
fn time_in_force_outcome_value(outcome: TimeInForceOutcome) -> Value {
    match outcome {
        TimeInForceOutcome::Mapped(wire) => json!({ "outcome": "mapped", "wire": wire }),
        TimeInForceOutcome::Coerced { from: _, to, wire } => {
            json!({ "outcome": "coerced", "to": time_in_force_name(to), "wire": wire })
        }
        TimeInForceOutcome::Ignored { wire } => json!({ "outcome": "ignored", "wire": wire }),
        TimeInForceOutcome::NotEmitted => json!({ "outcome": "not-emitted" }),
        TimeInForceOutcome::Unsupported => json!({ "outcome": "unsupported" }),
    }
}

fn live_data_value(live: DataClientCapabilities) -> Value {
    json!({
        "bars": live.bars,
        "quotes": live.quotes,
        "trades": live.trades,
        "book": live.book,
        "depth": live.depth,
    })
}

/// `usize::MAX` means "the adapter imposes no cap of its own" ([`VenueCapabilities::max_batch`]'s doc) and
/// renders `null` — a 2^64-magnitude integer would silently lose precision in every JS consumer.
fn max_batch_value(max_batch: usize) -> Value {
    if max_batch == usize::MAX { Value::Null } else { Value::from(max_batch) }
}

/// `supports_reduce_only` is the published key of `vike_model::Venue::clips_reduce_only` (the capability row's
/// field it replaced kept its name on the docs data).
fn capabilities_value(venue: vike_model::Venue, capabilities: VenueCapabilities) -> Value {
    json!({
        "supports_modify": capabilities.supports_modify,
        "supports_native_batch": capabilities.supports_native_batch,
        "supports_reduce_only": venue.clips_reduce_only(),
        "supports_combo": capabilities.supports_combo,
        "supports_post_only": capabilities.supports_post_only,
        "supports_display_qty": capabilities.supports_display_quantity,
        "supported_tifs": capabilities.supported_tifs.iter().copied().map(time_in_force_name).collect::<Vec<_>>(),
        "accepted_tifs": capabilities.accepted_tifs.iter().copied().map(time_in_force_name).collect::<Vec<_>>(),
        // the typed sets render their words here, in the order the rows always listed them
        "supported_order_kinds": capabilities.supported_order_kinds.words(),
        "reduce_only_kinds": capabilities.reduce_only_kinds.words(),
        // the attributes wave's two axes, verbatim words (`ORDER_ATTRIBUTES`, the trailing kinds)
        "order_attributes": capabilities.order_attributes.words(),
        "percent_trail_kinds": capabilities.percent_trail_kinds.words(),
        "trigger_types":
            capabilities.trigger_types.iter().copied().map(trigger_type_name).collect::<Vec<_>>(),
        "margin_modes": capabilities.margin_modes.iter().copied().map(margin_mode_name).collect::<Vec<_>>(),
        "default_margin_mode": margin_mode_name(capabilities.default_margin_mode),
        "max_batch": max_batch_value(capabilities.max_batch),
        "live_data": live_data_value(capabilities.live_data),
        "backfill_bars": capabilities.backfill_bars,
        "backfill_ticks": capabilities.backfill_ticks,
    })
}

fn margin_value(margin: VenueMarginSupport) -> Value {
    json!({
        "offered_modes":
            margin.offered_modes.iter().copied().map(margin_mode_name).collect::<Vec<_>>(),
        "switch_mechanism": switch_mechanism_name(margin.switch_mechanism),
        "isolated_wallet_adjustable": margin.isolated_wallet_adjustable,
    })
}

/// One venue's complete `venues.json` record.
///
/// # Panics
/// On a roster venue with no `VENUE_WIRING` row — deliberately: exporting a guessed class would be the
/// silent-wrong-answer failure the playbook exists to remove, and `vike-venues`'s
/// `the_wiring_table_is_roster_complete` keeps this arm unreachable from a green tree.
#[must_use]
pub fn venue_record(venue: &str) -> Value {
    let (wiring, typed) =
        wiring_for(venue).zip(vike_model::Venue::from_word(venue)).unwrap_or_else(|| {
            panic!(
                "roster venue {venue} has no VENUE_WIRING row — add one \
             (crates/vike-venues/src/venue_wiring.rs) before exporting"
            )
        });
    let tif: Value = TimeInForce::ALL
        .iter()
        .map(|&t| {
            (
                time_in_force_name(t).to_string(),
                time_in_force_outcome_value(venue_time_in_force(typed, t)),
            )
        })
        .collect::<serde_json::Map<String, Value>>()
        .into();
    json!({
        "id": venue,
        "wiring": wiring.as_str(),
        "caps": capabilities_value(typed, capabilities_for(typed)),
        "margin": margin_value(venue_margin_support(typed)),
        "fees": commission_value(commission_schedule_for(venue)),
        "modify_semantics": modify_semantics_name(modify_semantics(typed)),
        "modify_semantics_note": modify_capabilities_note(venue),
        "attribution": attribution_value(attribution_for(venue)),
        "tif": tif,
    })
}

/// The whole `venues.json` document: a top-level ARRAY, one [`venue_record`] per [`VENUES`] entry,
/// in roster order.
#[must_use]
pub fn venues_value() -> Value {
    Value::Array(VENUES.iter().copied().map(venue_record).collect())
}
