//! HOT: the engine routing a usual run reads: an order's route (`route_of_venue`, `declared_engine_of`), its row
//! question (`order_client_id_row_needed`) and its capability venue (`capabilities_venue`), a fill's engine
//! (`engine_of_fill`), the stopped-account test (`is_retired`) and the engine reads (`engine`, `engine_mut`,
//! `seed_of`). The role's contract and the type both name: `crates/vike-core/src/runtime/routing.rs`; its rare
//! code: `crates/vike-core/src/runtime/cold/routing.rs`.

use crate::runtime::routing::CapabilitiesVenue;

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Whether engine `index` was STOPPED (decision 0169, slice S2): it stays in the list, its client is
    /// detaching and the account is listed NOT RUNNING. A placeholder is stopped from birth and answers too. In line:
    /// a core that stopped no account and holds no placeholder (most) answers by one masked read.
    ///
    /// How often: on every order and fill of a usual run (the submit gate, the fill lane), one masked read of the rare
    /// word; [`Self::is_listed_retired`] only once an account stopped or a placeholder is held.
    #[inline]
    pub(crate) fn is_retired(&self, index: usize) -> bool {
        self.rare & (RARE_RETIRED_ENGINES | RARE_PLACEHOLDERS) != 0 && self.is_listed_retired(index)
    }

    /// The engine `route` DECLARES, before any venue check: a mount's own, a named engine, none for a payload.
    ///
    /// How often: once per order of a usual run, through [`Self::route_of_venue`], and once per rare re-route
    /// ([`Self::route_of_key`], [`Self::routed_engine`]).
    #[inline]
    pub(in crate::runtime) fn declared_engine_of(
        mount_engine: &[usize],
        route: EngineRoute,
    ) -> Option<usize> {
        match route {
            EngineRoute::Payload => None,
            EngineRoute::Mount(i) => Some(mount_engine[i]),
            EngineRoute::Engine(i) => Some(i),
        }
    }

    /// **Lower an [`EngineRoute`] onto a concrete engine index**, given the payload's own TYPED venue: the
    /// declared engine's venue compared as a value, else the venue's default account.
    ///
    /// [`EngineRoute::Mount`] answers with the mount's engine when the payload is on that engine's
    /// own exchange, and defers to the payload otherwise — see that enum for why a cross-venue
    /// declared leg must not inherit the mount's account. `None` has the same meaning it has in
    /// [`Self::engine_index_for_route_key`]: no engine claims this payload, and the caller applies
    /// its own historical fallback.
    ///
    /// ⚠ **This answers with ONE engine, always, and that is right for a payload that names an
    /// ORDER and wrong for one that names an EXCHANGE.** A single order belongs to a single book;
    /// a venue-scoped mass-cancel or market exit belongs to every account of that exchange. The
    /// second shape resolves through [`Self::exit_scope_engines`] instead.
    ///
    /// How often: once per order a strategy places (`apply/submit.rs`, a strategy hook), every trading bar of a usual
    /// run; its fallback ([`Self::engine_index_for_route_key`]) only when the declared engine is on another venue.
    pub(crate) fn route_of_venue(
        &self,
        route: EngineRoute,
        payload_venue: vike_model::Venue,
    ) -> Option<usize> {
        let declared = Self::declared_engine_of(&self.hot.mount_engine, route);
        if let Some(e) = declared.filter(|&e| self.engine(e).venue == payload_venue) {
            return Some(e);
        }
        self.engine_index_for_route_key(AccountRef::sole_account_of(payload_venue))
    }

    /// **The engine a delivered FILL's order sits on** (the fill lane's `reidx`): `held`, the order's row, else the
    /// engine the lowering sent it to (both read off its facts by its number, `FillFacts::engine`), else, for an order
    /// the core holds no facts for, its venue's sole account. The engine an order was sent to without a row is engine 0
    /// on its venue's DEFAULT account (`order_client_id_row_needed`), which is what the venue fallback answers there;
    /// debug builds check the two agree on every fill.
    ///
    /// How often: once per fill of a usual run (`hot/order_events.rs`'s fill lane); its name fallback only for an order
    /// the core holds no facts for, and in a debug build's check.
    pub(crate) fn engine_of_fill(
        &self,
        held: Option<usize>,
        fill: &vike_model::events::FillEvent,
    ) -> usize {
        let by_name = || {
            self.engine_of_order_key(fill.order_client_id)
                .or_else(|| self.engine_index_for_sole_account_of(fill.venue))
                .unwrap_or(0)
        };
        match held {
            Some(engine) => {
                // asked only once a question by name built the index: built by this check, it would make a history
                // core's later mints file their names in a debug build alone (plan D's N2)
                debug_assert!(
                    !self.hot.orders.names_indexed() || engine == by_name(),
                    "{}: the order's engine by number",
                    self.key_shown(fill.order_client_id)
                );
                engine
            }
            None => by_name(),
        }
    }

    /// **Does an order routed to engine `engine_index` need an `order_client_id_venue` row?** Every non-primary engine's
    /// does. The primary's does NOT, but only while engine 0 is its venue's DEFAULT account: every
    /// fallback (`route_event`'s venue rung, [`Self::held_release_engine`], every `unwrap_or(0)`) then
    /// re-derives engine 0 from the venue string and lands on it.
    ///
    /// ⚠ **Engine 0 is not always a default account.** `vike_tradehub_core`'s build puts the DEFAULT
    /// engines first and the labelled ones after, so engine 0 is a labelled account (route key
    /// `venue#LABEL`) exactly when NO default account runs at boot (decisions 0156 and 0172: a venue
    /// of labelled accounts only lists no default). If the venue's default account is started later
    /// (`add_engine_hot` appends it), the venue string re-derives the DEFAULT engine, so a fill of a
    /// labelled order at engine 0 falls through `route_event` to its last rung and is dropped as
    /// foreign wherever a gateway ring does not name the account, and a held exit of that order is
    /// released onto the default account's book.
    ///
    /// Per order, never per message. A node whose engine 0 is a default account (every node with a
    /// default account running, and every single-account node) pays one string compare and keeps
    /// `order_client_id_venue` empty at engine 0, as before; only a node with a labelled engine 0 grows the map
    /// for engine-0 orders, and its other engines already grow it per order.
    ///
    /// How often: once per order the core numbers ([`Self::number_lowered_key`]), and once per order a restore, a late
    /// join or a held release files.
    pub(crate) fn order_client_id_row_needed(&self, engine_index: usize) -> bool {
        // the primary's answer kept since assembly (`submit_facts.rs`): no compare of its two names per order
        debug_assert_eq!(
            self.hot.primary_needs_row,
            crate::runtime::cold::submit_facts::primary_needs_row(&self.hot.engine)
        );
        engine_index != 0 || self.hot.primary_needs_row
    }

    /// The CANONICAL venue whose declared capability row applies to a payload that has ALREADY been
    /// routed — the ROUTED engine's own `Engine::venue`, which is the only thing
    /// `vike_venues::capabilities_for` / `preflight_order_at` / `modify_semantics` are facts about.
    ///
    /// **Why this exists.** An order payload carries ONE venue string and it does two jobs: it is
    /// what [`Self::engine_index_for_route_key`] routes on, and it is what the caps row is selected
    /// by. `Engine` split those two jobs into two fields; a payload cannot, so the moment
    /// one has to carry a per-ACCOUNT routing key the caps lookup reads a string
    /// `vike_model::VENUES` does not contain — and `preflight_order`'s unknown-venue affordance
    /// answers `Ok(())`, i.e. every capability check SKIPPED (order kind, TIF, margin mode), for
    /// one account of one exchange, with no log line. Asking the engine instead of the payload
    /// removes that: the engine knows its own exchange whatever it is routed by.
    ///
    /// `routed` is [`Self::engine_index_for_route_key`]'s VERBATIM answer, `None` included — do not
    /// pass `unwrap_or(0)`. A payload that resolves NO engine keeps its own venue
    /// (`payload_venue`), because attributing it to the primary engine's caps row would start refusing
    /// traffic that flows today.
    ///
    /// Inert while every engine's `route_key` IS its `venue`: a routed payload's own venue then EQUALS
    /// `self.engine(i).venue` by construction, so the answer is the venue it always was. Both venues are
    /// typed, so the tables are asked with no word read.
    ///
    /// How often: once per order of a usual run (the submit's capability check), and once per modify, combo, order list
    /// or held release.
    pub(crate) fn capabilities_venue(
        &self,
        routed: Option<usize>,
        payload_venue: vike_model::Venue,
    ) -> CapabilitiesVenue {
        CapabilitiesVenue(match routed {
            Some(i) => self.engine(i).venue,
            None => payload_venue,
        })
    }

    /// Read access to an engine by routing index (0 = primary).
    ///
    /// How often: many times per bar, order and fill of a usual run: every read of an engine goes through it.
    pub(crate) fn engine(&self, index: usize) -> &Engine<C> {
        if index == 0 { &self.hot.engine } else { &self.hot.extra_engines[index - 1].1 }
    }

    /// Mutable twin of [`Self::engine`].
    ///
    /// How often: many times per bar, order and fill of a usual run: every write of an engine goes through it.
    pub(crate) fn engine_mut(&mut self, index: usize) -> &mut Engine<C> {
        if index == 0 { &mut self.hot.engine } else { &mut self.hot.extra_engines[index - 1].1 }
    }

    /// The equity seed an engine folds against (primary = config.seed_cash).
    ///
    /// How often: once per fill and per equity read of a usual run (the fill lane, the strategy drive), and once per
    /// risk sweep or rebalance.
    pub(crate) fn seed_of(&self, index: usize) -> f64 {
        if index == 0 { self.hot.config.seed_cash } else { self.hot.extra_engines[index - 1].0 }
    }
}
