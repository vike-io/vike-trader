//! The ONE cross-venue trigger-price-source authority (the `vike_venues::venue_time_in_force` pattern
//! applied to `OrderRequest.trigger_by`): this table ENCODES what each venue adapter does with a
//! requested trigger source on its CONDITIONAL/trigger-order path, and
//! [`deny_unsupported_trigger_by`] is the shared submit-side gate for the inexpressible rows.
//!
//! `None` (no requested source) is NOT in this table by design: every adapter then emits its
//! default wire bytes (binance: no `workingType` → venue default `CONTRACT_PRICE`; bybit:
//! `triggerBy:"LastPrice"`; okx: no `slTriggerPxType` → venue default `last`; hyperliquid: no field
//! exists — MARK by venue law). The table answers only "what happens when a source IS requested":
//!
//! - binance perp (`vike_venues::venue_time_in_force::OrderApiLane::BinancePerp`, the time-in-force table's
//!   lane split): fapi `workingType` expresses `CONTRACT_PRICE` (last) and `MARK_PRICE` only — Index
//!   is a LOUD deny. The spot lane (the venue itself) has no trigger-source axis (spot stops evaluate on
//!   last trades): Last matches that law, Mark/Index deny.
//! - bybit: V5 `triggerBy` expresses all three (LastPrice/MarkPrice/IndexPrice).
//! - okx: the algo-order `slTriggerPxType` expresses all three (`last`/`mark`/`index`), but ONLY on
//!   the stop-loss leg (`submit_stop_algo`/`build_stop_algo_params`). ⚠ OKX has no take-profit
//!   routing: `submit_order` diverts only `"stop"` to the algo endpoint, so a requested `trigger_by`
//!   on a would-be OKX take-profit has nowhere to ride the wire AND nothing here denies it. That gap
//!   closes with OKX take-profit routing, outside this table
//!   (`docs/superpowers/specs/2026-07-18-order-emulator-design.md` §0.2 item 5).
//! - hyperliquid: NO trigger-source field exists and triggers evaluate against MARK by venue
//!   law — Mark is accepted as [`TriggerByOutcome::VenueLaw`] (nothing to emit), Last/Index deny.
//! - aster: shares binance's family builder (`family::order_map::build_perp_order_params` consumes
//!   this row keyed by the caller-supplied `venue`) and binance-perp's law: its fapi fork documents
//!   `workingType` (MARK_PRICE/CONTRACT_PRICE) as a supported perp order param
//!   (`docs/superpowers/specs/2026-07-16-aster-dex-bridge-design.md` §"Orders & capabilities"), so
//!   Last/Mark map and Index is [`TriggerByOutcome::Unsupported`], gated at submit
//!   (`VenueRestAsterPerp::submit_order`/`submit_batch`) exactly as binance-perp's. Its TIF row is a
//!   separate question (`venue_time_in_force` still reads `Ignored{GTC}` for aster).
//! - deribit: the order's `trigger` param expresses all three (`last_price`/`mark_price`/
//!   `index_price`) on `stop_market`, `stop_limit`, `take_market` and `take_limit`, and the venue
//!   REQUIRES it on those types, so a `None` request sends `last_price` (this module's default law).
//! - every other venue (and the books with no venue behind them): [`TriggerByOutcome::Ignored`] fallthrough — the
//!   adapter never reads `trigger_by`. A venue that grows a trigger-order path MUST add its row.

use vike_model::events::{Event, OrderRejected};
use vike_model::{OrderRequest, OrderType, TriggerBy, Venue};
use vike_venues::venue_time_in_force::OrderApiLane;

/// What one venue adapter does with a REQUESTED `OrderRequest.trigger_by` on its trigger-order
/// path (`None` never consults this table — see the module doc).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerByOutcome {
    /// The requested source goes on the wire 1:1 as this venue string.
    Mapped(&'static str),
    /// The venue triggers on exactly this source BY LAW and exposes no field to say so — the
    /// request matches reality, nothing is emitted, submit proceeds.
    VenueLaw,
    /// The adapter never reads `trigger_by`; the wire is byte-identical regardless (every venue
    /// without a modeled trigger-source axis).
    Ignored,
    /// The venue cannot express this source on its wire, and the adapter REFUSES the order at
    /// submit — a terminal `OrderRejected` (via [`deny_unsupported_trigger_by`], pushed after
    /// the synchronous `OrderSubmitted` per the emitter split) instead of a silent substitution
    /// of a different trigger series (the roster-gate philosophy).
    Unsupported,
}

impl TriggerByOutcome {
    /// The wire string a MAPPING venue emits for the requested source; `None` when nothing
    /// reaches the wire (`VenueLaw` / `Ignored` / `Unsupported`).
    #[must_use]
    pub fn wire(self) -> Option<&'static str> {
        match self {
            TriggerByOutcome::Mapped(w) => Some(w),
            TriggerByOutcome::VenueLaw
            | TriggerByOutcome::Ignored
            | TriggerByOutcome::Unsupported => None,
        }
    }
}

/// Per-venue trigger-source reality, one row per `(lane, source)`. A lane is its venue, plus binance's perp
/// lane ([`OrderApiLane::BinancePerp`]), exactly as in `vike_venues::venue_time_in_force::venue_time_in_force`,
/// because binance's spot and perp lanes genuinely diverge (spot has no trigger-source axis; fapi has
/// `workingType`).
#[must_use]
pub fn venue_trigger_by(lane: impl Into<OrderApiLane>, source: TriggerBy) -> TriggerByOutcome {
    use TriggerBy::{Index, Last, Mark};
    match lane.into() {
        // Consumer: binance family/order_map.rs `build_perp_order_params` (stop arm).
        OrderApiLane::BinancePerp => match source {
            Last => TriggerByOutcome::Mapped("CONTRACT_PRICE"),
            Mark => TriggerByOutcome::Mapped("MARK_PRICE"),
            Index => TriggerByOutcome::Unsupported,
        },
        // Spot stops (STOP_LOSS*) evaluate on last trades, the only series spot has.
        OrderApiLane::Venue(Venue::Binance) => match source {
            Last => TriggerByOutcome::VenueLaw,
            Mark | Index => TriggerByOutcome::Unsupported,
        },
        // Consumer: bybit perp.rs `build_order_params` (stop arm); a None request emits LastPrice.
        OrderApiLane::Venue(Venue::Bybit) => match source {
            Last => TriggerByOutcome::Mapped("LastPrice"),
            Mark => TriggerByOutcome::Mapped("MarkPrice"),
            Index => TriggerByOutcome::Mapped("IndexPrice"),
        },
        // Consumer: okx perp.rs's stop-algo path (`slTriggerPxType`; venue default when absent =
        // last).
        OrderApiLane::Venue(Venue::Okx) => match source {
            Last => TriggerByOutcome::Mapped("last"),
            Mark => TriggerByOutcome::Mapped("mark"),
            Index => TriggerByOutcome::Mapped("index"),
        },
        // Consumer: hyperliquid exec.rs `build_order_wire`; MARK by venue law, no field.
        OrderApiLane::Venue(Venue::Hyperliquid) => match source {
            Mark => TriggerByOutcome::VenueLaw,
            Last | Index => TriggerByOutcome::Unsupported,
        },
        // Consumer: the same binance family builder; binance-perp's law (module doc has the
        // evidence).
        OrderApiLane::Venue(Venue::Aster) => match source {
            Last => TriggerByOutcome::Mapped("CONTRACT_PRICE"),
            Mark => TriggerByOutcome::Mapped("MARK_PRICE"),
            Index => TriggerByOutcome::Unsupported,
        },
        // Consumer: deribit client.rs `order_params_on` (every trigger kind): the order's `trigger`
        // param takes all three series; a None request sends `last_price` (the module doc's
        // "venue default" law, and what binance, bybit and okx send for None).
        OrderApiLane::Venue(Venue::Deribit) => match source {
            Last => TriggerByOutcome::Mapped("last_price"),
            Mark => TriggerByOutcome::Mapped("mark_price"),
            Index => TriggerByOutcome::Mapped("index_price"),
        },
        // A venue growing a trigger-order path MUST add its row here.
        OrderApiLane::Venue(_) => TriggerByOutcome::Ignored,
    }
}

/// Is this request a TRIGGER order — the only shape where a trigger-source axis exists? Matches
/// the venue adapters' own routing: an explicit [`OrderType::Stop`]/[`OrderType::TakeProfit`]
/// kind, or any request carrying a `trigger_price` (hyperliquid's trigger predicate). Deliberately
/// NOT [`OrderType::is_trigger`]: a `stop_limit` counts only through its `trigger_price`, as it
/// always did.
fn is_trigger_order(request: &OrderRequest) -> bool {
    matches!(request.order_type, OrderType::Stop | OrderType::TakeProfit)
        || request.trigger_price.is_some()
}

/// The submit-side trigger-source gate: `Some(OrderRejected)` — terminal, per the emitter split
/// (the adapter pushes it after the synchronous `OrderSubmitted` and returns WITHOUT touching the
/// wire) — when a TRIGGER order requests a source whose row is [`TriggerByOutcome::Unsupported`].
/// `None` requests, non-trigger orders, and every other row pass through (`None` = submit
/// proceeds). The `vike_venues::venue_time_in_force::deny_unsupported_time_in_force` twin.
#[must_use]
pub fn deny_unsupported_trigger_by(
    lane: impl Into<OrderApiLane>,
    request: &OrderRequest,
) -> Option<Event> {
    let venue = lane.into();
    let source = request.trigger_by?;
    if !is_trigger_order(request)
        || venue_trigger_by(venue, source) != TriggerByOutcome::Unsupported
    {
        return None;
    }
    let why = crate::refusals::RefusalBridgeCoreOrder::TriggerByUnsupported {
        source: format!("{source:?}"),
        venue: venue.to_string(),
    };
    Some(Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id: request.order_client_id,
        timestamp: request.timestamp,
        error: why.checked_error().map(vike_errors::NestedError::new),
    }))
}

#[cfg(test)]
mod tests {
    use super::TriggerByOutcome::{Ignored, Mapped, Unsupported, VenueLaw};
    use super::{TriggerByOutcome, deny_unsupported_trigger_by, venue_trigger_by};
    use vike_model::TriggerBy::{self, Index, Last, Mark};
    use vike_order_sessions::test_support::key;
    use vike_venues::venue_time_in_force::OrderApiLane;

    /// A pinned row's lane by its word: `binance-perp`, else the venue the word names (a word that is no venue
    /// is a broken pin, never a fallback).
    fn lane(word: &str) -> OrderApiLane {
        if word == OrderApiLane::BinancePerp.word() {
            OrderApiLane::BinancePerp
        } else {
            vike_model::Venue::from_word(word)
                .unwrap_or_else(|| panic!("`{word}` is no venue"))
                .into()
        }
    }

    const ALL_SOURCES: [TriggerBy; 3] = [Last, Mark, Index];

    /// The CURRENT matrix, verbatim — any drift in a venue row is loud here.
    #[test]
    fn current_trigger_by_matrix_is_pinned() {
        #[rustfmt::skip]
        let rows: &[(&str, TriggerBy, TriggerByOutcome)] = &[
            // binance PERP lane: fapi workingType — no index series
            ("binance-perp", Last, Mapped("CONTRACT_PRICE")),
            ("binance-perp", Mark, Mapped("MARK_PRICE")),
            ("binance-perp", Index, Unsupported),
            // binance SPOT lane: no source axis; last IS the spot law
            ("binance", Last, VenueLaw),
            ("binance", Mark, Unsupported),
            ("binance", Index, Unsupported),
            // bybit: V5 triggerBy expresses all three
            ("bybit", Last, Mapped("LastPrice")),
            ("bybit", Mark, Mapped("MarkPrice")),
            ("bybit", Index, Mapped("IndexPrice")),
            // okx: algo slTriggerPxType expresses all three
            ("okx", Last, Mapped("last")),
            ("okx", Mark, Mapped("mark")),
            ("okx", Index, Mapped("index")),
            // hyperliquid: MARK by venue law, no field
            ("hyperliquid", Last, Unsupported),
            ("hyperliquid", Mark, VenueLaw),
            ("hyperliquid", Index, Unsupported),
            // aster: shares binance-perp's fapi fork and law — same Mapped/Mapped/Unsupported
            // trio, evidenced by aster's own API docs (see the module doc)
            ("aster", Last, Mapped("CONTRACT_PRICE")),
            ("aster", Mark, Mapped("MARK_PRICE")),
            ("aster", Index, Unsupported),
            // deribit: the `trigger` param expresses all three series
            ("deribit", Last, Mapped("last_price")),
            ("deribit", Mark, Mapped("mark_price")),
            ("deribit", Index, Mapped("index_price")),
        ];
        for (venue, source, want) in rows {
            assert_eq!(venue_trigger_by(lane(venue), *source), *want, "{venue}/{source:?}");
        }
        // completeness: every table venue is covered for all three sources
        for v in ["binance-perp", "binance", "bybit", "okx", "hyperliquid", "aster", "deribit"] {
            assert_eq!(rows.iter().filter(|(rv, _, _)| rv == &v).count(), ALL_SOURCES.len(), "{v}");
        }
    }

    /// Venues without a modeled trigger-source axis (and the books with no venue) fall through to `Ignored`.
    #[test]
    fn unmodeled_and_unknown_venues_are_ignored() {
        for v in ["oanda", "polymarket", "ibkr", "user", "sim"] {
            for s in ALL_SOURCES {
                assert_eq!(venue_trigger_by(lane(v), s), Ignored, "{v}/{s:?}");
            }
        }
    }

    /// `wire()` — Some for Mapped only (the request source reaches the wire), None otherwise.
    #[test]
    fn wire_projection() {
        assert_eq!(Mapped("MarkPrice").wire(), Some("MarkPrice"));
        assert_eq!(VenueLaw.wire(), None);
        assert_eq!(Ignored.wire(), None);
        assert_eq!(Unsupported.wire(), None);
    }

    fn req(venue: &str, order_type: &str, tb: Option<TriggerBy>) -> vike_model::OrderRequest {
        vike_model::OrderRequest {
            order_client_id: key("c-deny"),
            // the gate reads its own venue argument, never the request's: a table key off the roster rides as the user's
            venue: vike_model::Venue::from_word(venue).unwrap_or(vike_model::Venue::User),
            symbol: "X".into(),
            side: -1,
            qty: 1.0,
            order_type: vike_model::OrderType::from_stored(order_type),
            trigger_price: if matches!(order_type, "stop" | "take_profit") {
                Some(95.0)
            } else {
                None
            },
            trigger_by: tb,
            ..Default::default()
        }
    }

    /// The deny gate fires ONLY on (trigger-order, Some(source), Unsupported-row) triples.
    #[test]
    fn deny_gate_fires_only_on_unsupported_trigger_rows() {
        // None NEVER denies anywhere — the byte-identical default
        for v in ["binance", "binance-perp", "bybit", "okx", "hyperliquid", "aster", "user"] {
            assert!(
                deny_unsupported_trigger_by(lane(v), &req(v, "stop", None)).is_none(),
                "{v}/None"
            );
        }
        // supported/ignored rows pass
        assert!(
            deny_unsupported_trigger_by(lane("binance-perp"), &req("binance", "stop", Some(Mark)))
                .is_none()
        );
        assert!(
            deny_unsupported_trigger_by(lane("bybit"), &req("bybit", "stop", Some(Index)))
                .is_none()
        );
        assert!(
            deny_unsupported_trigger_by(lane("okx"), &req("okx", "stop", Some(Mark))).is_none()
        );
        assert!(
            deny_unsupported_trigger_by(
                lane("hyperliquid"),
                &req("hyperliquid", "stop", Some(Mark))
            )
            .is_none(),
            "Mark IS hyperliquid's venue law"
        );
        assert!(
            deny_unsupported_trigger_by(lane("aster"), &req("aster", "stop", Some(Mark))).is_none(),
            "Mark maps onto MARK_PRICE, same law as binance-perp"
        );
        // unsupported rows DENY, terminally, naming the source and the venue
        for (v, s) in [
            ("binance-perp", Index),
            ("binance", Mark),
            ("binance", Index),
            ("hyperliquid", Last),
            ("hyperliquid", Index),
            ("aster", Index),
        ] {
            let event = deny_unsupported_trigger_by(lane(v), &req(v, "stop", Some(s)))
                .unwrap_or_else(|| panic!("{v}/{s:?} must deny"));
            match event {
                vike_model::events::Event::OrderRejected(r) => {
                    assert_eq!(r.order_client_id, key("c-deny"));
                    // the error's own params name the source and the venue
                    let error = &r
                        .error
                        .map(vike_errors::NestedError::written)
                        .expect("the refusal's error");
                    let texts = crate::execution_drive::error_texts(error);
                    assert!(texts.contains(&format!("{s:?}")), "{texts:?}");
                    assert!(texts.iter().any(|t| t.contains(v)), "{texts:?}");
                }
                other => panic!("expected OrderRejected, got {other:?}"),
            }
        }
        // take_profit and bare-trigger_price shapes are trigger orders too
        assert!(
            deny_unsupported_trigger_by(
                lane("hyperliquid"),
                &req("hyperliquid", "take_profit", Some(Last))
            )
            .is_some()
        );
        let mut bare = req("hyperliquid", "limit", Some(Last));
        bare.trigger_price = Some(95.0); // HL routes any trigger_price to its trigger path
        assert!(deny_unsupported_trigger_by(lane("hyperliquid"), &bare).is_some());
        // non-trigger orders never deny — the field is meaningless there
        assert!(
            deny_unsupported_trigger_by(
                lane("hyperliquid"),
                &req("hyperliquid", "limit", Some(Last))
            )
            .is_none()
        );
        assert!(
            deny_unsupported_trigger_by(lane("binance"), &req("binance", "market", Some(Mark)))
                .is_none()
        );
    }
}
