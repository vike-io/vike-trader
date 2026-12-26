//! HOT: runs on every order of a usual run (`CapabilitiesVenue::preflight_plain`).
//! Engine routing: which engine an event, a venue/symbol, a route key, an arm or a mount resolves to.
//!
//! The role is three files: this page (its contract, [`CapabilitiesVenue`] and `engine_index_where`, a live lookup
//! whose `#[inline(always)]` the cold fence refuses), `crates/vike-core/src/runtime/hot/routing.rs` (the backtest
//! path: an order's route and capability venue, a fill's engine, the engine reads) and
//! `crates/vike-core/src/runtime/cold/routing.rs` (a live event's route, an account's or a key's engine, the exit
//! scope, the multi-account mirrors and the admitted fan-out).
//!
//! **`CoreThread::order_client_id_row_needed(engine_index)`** (`crates/vike-core/src/runtime/hot/routing.rs`) is THE predicate for "does this order get an
//! engine row" (`OrderFacts::row`, what the retired `order_client_id_venue` map held; its doc says why engine 0 needs one only as a LABELLED account). A new site that files
//! an order's row asks it. Without the row a fill is dropped as foreign wherever no gateway ring names the account, and a held
//! exit is released onto the DEFAULT account's book. Per order, never per message.
//!
//! **An order's engine row (`OrderFacts::row`, what the retired `order_client_id_venue` map held) RETIRES, so a new READ asks
//! `crates/vike-core/src/runtime/cold/routing.rs`'s `engine_of_order_key` (`engine_of_order` by number), never the row.** Its doc gives the linger
//! (`ORDER_CLIENT_ID_PRUNE_LINGER_MS`, `prune_terminal_order_client_ids`) and the answer for a gone row. A fill's mount is
//! `crates/vike-core/src/runtime/cold/broker_drain.rs`'s `mount_of_fill` (the order's mount in `CoreHot::orders`, else the one live mount whose
//! strategy code an id of ours names, the boot's `mount_by_code`). An id whose shape carries no account code (`vike_model::OrderClientIdShape::account`) and a v1 id, with no
//! code at all: the
//! registry answers for their engine within the process, and a late fill of one that ended before a restart takes the old fallbacks. The proofs:
//! `crates/vike-core/src/runtime/tests/mount_account/ended_order_rows.rs`.

use super::*;

// The order-lifecycle reply routing key is `vike_model::events::Event::order_client_id` (B1.21).
// ⚠ It answers for `Event::Fill`, the one VENUE-TAGGED payload that names its order: a bare execution
// report names the order it belongs to, and `CoreThread::route_event` uses that as its second-most-exact
// answer — above the symbol, below the payload's own stamped route key — because an order client id
// resolves through the submit-time `order_client_id_venue` map and is therefore EXACT for every order
// this process placed, while a symbol is exact only while one engine of the venue claims it. It changes
// nothing for a payload with no venue: `route_event`'s venue arm returns before the order client id
// fallback, so the non-venue-tagged lifecycle events reach that fallback exactly as they always did. A
// commission correction (`Event::CommissionCorrection`) reaches the engine its fill reached (decision 0238).

impl<C: ExecutionClient> CoreThread<C> {
    /// The ONE lookup under every route-key question: the first engine `is` names, primary first.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    #[inline(always)]
    pub(in crate::runtime) fn engine_index_where(
        &self,
        is: impl Fn(&Engine<C>) -> bool,
    ) -> Option<usize> {
        // Decision 0169, slice S2: a core that stopped an account holds the stopped engine AND, once the
        // account started again, a newer one under the same key. One bit (`RARE_RETIRED_ENGINES`) for every core
        // that never stopped one; the answer is unchanged there. A placeholder is no stop: no lookup answers a
        // stand-in, so a core of placeholders keeps this fast path for its whole life.
        if self.rare & RARE_RETIRED_ENGINES != 0 {
            return self.live_engine_index_where(is);
        }
        if is(&self.hot.engine) {
            return Some(0);
        }
        self.hot.extra_engines.iter().position(|(_, e)| is(e)).map(|i| i + 1)
    }
}

/// The venue whose capability row judges a payload ([`CoreThread::capabilities_venue`]): the ROUTED engine's
/// own, or, for a payload nothing routed, the payload's own. Both are typed; a book with no venue behind it
/// (`user`, `sim`) is judged by the tables' fallback rows (each table's named `User | Sim` arm).
#[derive(Debug, Clone, Copy)]
pub(crate) struct CapabilitiesVenue(pub(in crate::runtime) vike_model::Venue);

impl CapabilitiesVenue {
    /// Its declared capability row.
    #[inline]
    pub(crate) fn row(self) -> vike_venues::VenueCapabilities {
        vike_venues::capabilities_for(self.0)
    }

    /// [`vike_venues::preflight_order_at`] on it at `tier`.
    ///
    /// `inline(always)`: it is asked on every order, and it is the table's own inline guard; F0 2026-12-08,
    /// unmarked with `emulation` and `engine_index_where`: folio 100 full +116/step.
    #[inline(always)]
    pub(crate) fn preflight(
        self,
        req: &OrderRequest,
        tier: Option<vike_model::AccountTier>,
    ) -> Result<(), vike_venues::PreflightDeny> {
        vike_venues::preflight_order_at(req, self.0, tier)
    }

    /// [`Self::preflight`] of a PLAIN order (`lower_submit_as`'s `PLAIN`): whether the routed venue's row admits it,
    /// one load and one bit test (`vike_venues::venue_caps::preflight_order_plain`, which a debug build holds to the
    /// full preflight's answer). On `false` the caller asks [`Self::preflight`] for the refusal's words.
    ///
    /// How often: once per plain order a drain's fast path lowers.
    #[inline]
    pub(crate) fn preflight_plain(self, req: &OrderRequest) -> bool {
        vike_venues::venue_caps::preflight_order_plain(req, self.0)
    }

    /// [`vike_venues::emulation_of`] on it at `tier`.
    ///
    /// `inline(always)`: as [`Self::preflight`], with which F0 2026-12-08 unmarked it.
    #[inline(always)]
    pub(crate) fn emulation(
        self,
        req: &OrderRequest,
        tier: Option<vike_model::AccountTier>,
    ) -> Option<vike_venues::OrderEmulationKind> {
        vike_venues::emulation_of(req, self.0, tier)
    }

    /// [`vike_venues::order_list_refusal`] on it.
    #[inline]
    pub(crate) fn order_list_refusal(
        self,
        legs: &[OrderRequest],
    ) -> Option<vike_venues::refusals::RefusalVenuesOrder> {
        vike_venues::order_list_refusal(self.0, legs)
    }

    /// [`vike_venues::venue_caps::exercise_refusal`] on it.
    #[inline]
    pub(crate) fn exercise_refusal(self) -> Option<vike_venues::refusals::RefusalVenuesOrder> {
        vike_venues::venue_caps::exercise_refusal(self.0)
    }

    /// The venue whose row it reads.
    #[inline]
    pub(crate) fn venue(self) -> vike_model::Venue {
        self.0
    }
}

impl std::fmt::Display for CapabilitiesVenue {
    /// The venue's word: the routed engine's, or the payload's own.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.word())
    }
}
