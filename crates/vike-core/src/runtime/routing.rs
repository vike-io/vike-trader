//! HOT: runs on every order of a usual run (`route_of_venue`); kept whole: no split without an F0.
//! Engine routing: which engine an event, a venue/symbol, a route key, an arm or a mount resolves to.
//!
//! **`CoreThread::order_client_id_row_needed(engine_index)`** (`crates/vike-core/src/runtime/routing.rs`) is THE predicate for "does this order get an
//! engine row" (`OrderFacts::row`, what the retired `order_client_id_venue` map held; its doc says why engine 0 needs one only as a LABELLED account). A new site that files
//! an order's row asks it. Without the row a fill is dropped as foreign wherever no gateway ring names the account, and a held
//! exit is released onto the DEFAULT account's book. Per order, never per message.
//!
//! **An order's engine row (`OrderFacts::row`, what the retired `order_client_id_venue` map held) RETIRES, so a new READ asks
//! `crates/vike-core/src/runtime/routing.rs`'s `engine_of_order_key` (`engine_of_order` by number), never the row.** Its doc gives the linger
//! (`ORDER_CLIENT_ID_PRUNE_LINGER_MS`, `prune_terminal_order_client_ids`) and the answer for a gone row. A fill's mount is
//! `crates/vike-core/src/runtime/strategy_drive/broker_drain.rs`'s `mount_of_fill` (the order's mount in `CoreHot::orders`, else the one live mount whose
//! strategy code an id of ours names, the boot's `mount_by_code`). An id whose shape carries no account code (`vike_model::OrderClientIdShape::account`) and a v1 id, with no
//! code at all: the
//! registry answers for their engine within the process, and a late fill of one that ended before a restart takes the old fallbacks. The proofs:
//! `crates/vike-core/src/runtime/tests/mount_account/ended_order_rows.rs`.

use super::*;
use vike_model::orders::client_id::OrderIdKey;

/// The SYMBOL a venue-tagged payload names, for the two-accounts-of-one-exchange disambiguation in
/// [`CoreThread::route_event`]. `None` for every other event, and — importantly — for
/// [`Event::AccountState`].
///
/// ⚠ **`AccountState` has no symbol, and it does not need one.** It is an account-wide balance
/// snapshot, so it never had a symbol to be disambiguated by — the residual this used to declare.
/// It is now closed by [`event_route_key`] instead: the payload carries the route key outright,
/// stamped by the MOUNT (`vike_tradehub_core::account_event_sender`), which is the layer that knows which
/// account a venue lane belongs to. Its POSITIONS and FILLS were never affected — those are
/// symbol-tagged and route exactly.
pub(crate) fn event_symbol(event: &Event) -> Option<&str> {
    match event {
        Event::Fill(f) => Some(&f.symbol),
        Event::CommissionCorrection(f) => Some(&f.symbol),
        Event::Funding(f) => Some(&f.symbol),
        Event::PositionLiquidated(p) => Some(&p.symbol),
        Event::OrderSubmitted(_)
        | Event::OrderAccepted(_)
        | Event::OrderRejected(_)
        | Event::OrderDenied(_)
        | Event::OrderTriggered(_)
        | Event::OrderPartiallyFilled(_)
        | Event::OrderFilled(_)
        | Event::OrderCanceled(_)
        | Event::OrderExpired(_)
        | Event::OrderLiquidated(_)
        | Event::OrderModified(_)
        | Event::PositionOpened(_)
        | Event::PositionChanged(_)
        | Event::PositionClosed(_)
        | Event::AccountState(_)
        | Event::OrderCancelRejected(_)
        | Event::OrderModifyRejected(_)
        | Event::OrderResized(_) => None,
    }
}

/// The route key a venue-tagged payload carries OUTRIGHT — the exact answer to "which account of
/// this exchange", consulted by [`CoreThread::route_event`] before the symbol disambiguator.
///
/// **EVERY venue-tagged payload with no ORDER-CLIENT-ID answers here** — [`Event::AccountState`],
/// [`Event::Funding`] and [`Event::PositionLiquidated`] — and the membership rule is exactly that:
/// an order client id or a stamped key, never a symbol.
///
/// ⚠ **The last two are a CORRECTION, and the reasoning that omitted them is kept because it was
/// nearly right.** The rule used to be "only `AccountState`, because every other venue-tagged
/// payload names a symbol and a symbol resolves EXACTLY — the mount's symbol-collision rule makes
/// it unique per account within a venue". When that rule was deleted (two accounts on one
/// instrument is an ordinary spread — `vike_config::venue_accounts`), the justification was
/// rewritten to "what carries the other payloads instead is their order-client-id", and THAT is
/// where it went wrong: it is true of [`Event::Fill`] and of nothing else.
/// [`Event::Funding`] and [`Event::PositionLiquidated`] carry a symbol and no order client id, so on the very
/// configuration a labelled mount creates — both engines claiming one symbol, so
/// [`CoreThread::engine_index_for_venue_symbol`] answers `None` — they fell through to the venue
/// lookup and folded into the venue's DEFAULT engine. A labelled account's funding debit landed on
/// the default account's `balance`; a labelled account's liquidation CLOSED the default account's
/// position at the venue's liq price while the liquidated account went on reporting it open.
/// `vike_model::events::FundingEvent::route_key` carries the same argument from the wire's side.
///
/// [`Event::Fill`] stays OUT deliberately: [`Event::order_client_id`] resolves it through the submit-time
/// `order_client_id_venue` map, exactly, for every order this process placed and with nothing on the wire — so
/// stamping it would put a redundant field on the one shape the frozen parity fixtures pin, to
/// answer a question already answered.
///
/// `None` on a default-account box — nothing stamps a key equal to its own venue
/// (`vike_execution::EventSender::routed`), so this returns `None` for every payload such a box has
/// ever seen and the caller takes the branch it always took.
pub(crate) fn event_route_key(event: &Event) -> Option<AccountRef> {
    match event {
        Event::AccountState(a) => a.route_key,
        Event::Funding(f) => f.route_key,
        Event::PositionLiquidated(p) => p.route_key,
        // a commission adjustment names its order like a fill, so the order client id is its handle, not a key
        Event::Fill(_)
        | Event::CommissionCorrection(_)
        | Event::OrderSubmitted(_)
        | Event::OrderAccepted(_)
        | Event::OrderRejected(_)
        | Event::OrderDenied(_)
        | Event::OrderTriggered(_)
        | Event::OrderPartiallyFilled(_)
        | Event::OrderFilled(_)
        | Event::OrderCanceled(_)
        | Event::OrderExpired(_)
        | Event::OrderLiquidated(_)
        | Event::OrderModified(_)
        | Event::PositionOpened(_)
        | Event::PositionChanged(_)
        | Event::PositionClosed(_)
        | Event::OrderCancelRejected(_)
        | Event::OrderModifyRejected(_)
        | Event::OrderResized(_) => None,
    }
}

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
    /// Drain every conflated slot (per-symbol freshest ticks + freshest forming bars)
    /// and clear the marker so the next publish re-arms it. One marker can carry many
    /// symbols' updates.
    /// The engine that owns `(venue, symbol)` — the LAST-RESORT disambiguator [`Self::route_event`]
    /// uses when two engines share one exchange, and consulted from nowhere else.
    ///
    /// It matches on `Engine::venue` (the exchange, shared by both accounts) plus the
    /// engine's own mounted symbol or one of its `extra_symbols`.
    ///
    /// ⚠ **It answers only when EXACTLY ONE engine claims the symbol, and that qualifier is a
    /// correction.** This used to return the FIRST match, and it was described as exact — because
    /// two active accounts of one venue could not be armed on one symbol. That refusal is gone
    /// (`vike_config::venue_accounts`' module doc: two accounts on one instrument is an ordinary
    /// spread), so a first-match answer would silently fold a second account's venue-tagged payload
    /// into the first account's book. Ambiguity is now `None`, which sends the caller to the venue
    /// lookup — the same place a symbol no engine claims has always gone.
    ///
    /// **What that leaves, declared rather than implied**: an ambiguous payload with no other
    /// handle lands on the venue's DEFAULT engine. In practice the handle is there —
    /// [`Self::route_event`] consults the payload's stamped route key (every order-client-id-less payload:
    /// `AccountState`, `Funding`, `PositionLiquidated`) and then its order-client-id (resolved
    /// through the submit-time `order_client_id_venue` map) BEFORE reaching here, so every payload belonging
    /// to an order this process placed, and every payload the mount stamped, routes exactly.
    ///
    /// ⚠ This residual was once stated as covering the funding and liquidation lanes too, on the
    /// strength of "every other payload carries an order client id". It does not: those two carry a symbol and
    /// nothing else, so the residual silently included a labelled account's funding debits and its
    /// liquidations — see [`event_route_key`]. They are stamped now, and what is genuinely left is
    /// the one case nothing can name: a FOREIGN fill (an order this process did not place, so no
    /// `order_client_id_venue` entry) reaching an UNSTAMPED lane, on a symbol two of its accounts both trade.
    /// That is reconcile's territory, not this lane's — unless it came out of a gateway ring, whose
    /// account [`Self::route_event_via`] asks BEFORE this lookup.
    // out of line, as the word-comparing body it replaced was: inlined, it costs the per-message fold registers
    #[inline(never)]
    pub(crate) fn engine_index_for_venue_symbol(
        &self,
        venue: vike_model::Venue,
        symbol: &str,
    ) -> Option<usize> {
        // A placeholder (an account that did not start, decision 0305's ruling 3) carries its account's venue and
        // symbol but is no account's book: it claims nothing. Cold: this rung is reached by an event no other names.
        let claims = |index: usize, e: &Engine<C>| {
            e.venue == venue
                && (e.symbol == symbol || e.extra_symbols().iter().any(|s| s == symbol))
                && !self.is_placeholder(index)
        };
        let mut found = None;
        if claims(0, &self.hot.engine) {
            found = Some(0);
        }
        for (i, (_, e)) in self.hot.extra_engines.iter().enumerate() {
            if claims(i + 1, e) {
                if found.is_some() {
                    // TWO accounts of one exchange on one symbol — legal, and not something this
                    // lookup can decide. Saying nothing is the whole point.
                    return None;
                }
                found = Some(i + 1);
            }
        }
        found
    }

    /// **Every running account of one EXCHANGE**, its default first — the routing answer for work that
    /// belongs to the venue rather than to one account of it.
    ///
    /// Exactly one element on a core that runs one account of the venue, its default or a labelled one (and empty
    /// for a venue this core runs no engine for, which is the `None` the venue lookup returns there), so a caller
    /// that iterates it does on such a core precisely what the venue lookup made it do. Not only the default on a
    /// core of one account per venue: a labelled account whose venue's default does not run (`bybit#DEMO` beside an
    /// inactive `bybit`) was no engine of its venue, so a link dead-man trip left its orders resting.
    pub(crate) fn engines_of_venue(&self, venue: vike_model::Venue) -> Vec<usize> {
        let primary = self.engine_index_for_route_key(AccountRef::sole_account_of(venue));
        let mut out: Vec<usize> = primary.into_iter().collect();
        for i in 0..=self.hot.extra_engines.len() {
            // A STOPPED account (decision 0169) is no longer an account of the exchange.
            if Some(i) != primary && self.engine(i).venue == venue && !self.is_retired(i) {
                out.push(i);
            }
        }
        out
    }

    /// **The engine of the account that takes `key`'s prices**: the venue's DEFAULT account's engine, else the first
    /// running account of the venue that takes the symbol. A closed bar (a series route's input, `series.rs`'s
    /// `route_now`), the market lane's venue mark, top of book and bar-close tick (`ingest.rs`'s `drain_market`) are
    /// written to it, and every mirror leaves it out. Never the default alone: a labelled account whose venue's default
    /// does not run (`bybit#DEMO` beside an inactive `bybit`) had no engine there, so its prices went nowhere or into
    /// engine 0, another exchange's. Not the tick lane's: a tick goes to the default account only (`tick_rows.rs`'s
    /// `tick_row_now`, decision 0208 verdict 1). In line: the default's lookup; only a venue with no default asks the tail.
    #[inline]
    pub(crate) fn account_of(&self, key: vike_model::InstrumentKey) -> Option<usize> {
        self.engine_index_for_sole_account_of(key.venue)
            .or_else(|| self.account_without_default(key))
    }

    /// [`Self::account_of`] for a venue with no default account here: its first running, non-stand-in engine that takes
    /// the symbol. Cold: no core the gates measure has such a venue.
    #[cold]
    #[inline(never)]
    fn account_without_default(&self, key: vike_model::InstrumentKey) -> Option<usize> {
        (0..=self.hot.extra_engines.len()).find(|&i| {
            let e = self.engine(i);
            e.venue == key.venue
                && !e.stand_in
                && !self.is_retired(i)
                && e.accepts_symbol_key(key.symbol)
        })
    }

    /// Routing index for a ROUTE KEY: 0 = primary, i+1 = extra i, None = unknown.
    ///
    /// Matches on `Engine::route_key` — which ACCOUNT's engine — and NEVER on `Engine::venue`, which
    /// answers the different question of what the exchange supports. The key is TYPED
    /// (`vike_model::accounts::account_keys::AccountRef`, `Copy`): a venue byte and an interned label,
    /// compared without reading text (the owner's rule of 2026-11-27), so the per-event lookups in
    /// [`Self::route_event`] and `drain_market` read no string and allocate nothing. A STAND-IN
    /// (`Engine::stand_in`: a placeholder, a replay core's tombstone primary) carries its account's key and
    /// is never the answer, so its key needs no decoration to stay apart.
    ///
    /// ⚠ **Many callers hold only a CANONICAL VENUE** — `FillEvent::venue`, `OrderRequest::venue`,
    /// `MountSpec::venue`, an operator's `--venue` argument — and ask for that venue's DEFAULT account:
    /// [`Self::engine_index_for_sole_account_of`] (an event's typed venue, compared as a value) and
    /// `vike_model::accounts::account_keys::AccountRef::sole_account_of` (a typed `Venue`). Each is the
    /// claim "this exchange has exactly ONE account in this process", the seam a second account has to
    /// come through (a `FillEvent` labelled `"binance"` cannot say WHICH binance account it belongs to),
    /// so `git grep -c 'sole_account_of' -- crates/` IS the roster of sites a second account must
    /// revisit — a derived list rather than a prose one. The callers that carry a REAL key pass it here:
    /// [`Self::reconcile_reports`] (via `ReconcileReports::route`), [`Self::confirm_reconcile`] (via the
    /// held alert's stored key), and every lane payload that names its account.
    // out of line, as the text lookup it replaced was: inlined, its typed compare costs the per-message fold registers
    #[inline(never)]
    pub(crate) fn engine_index_for_route_key(&self, route_key: AccountRef) -> Option<usize> {
        self.engine_index_where(|e| e.route_key == route_key && !e.stand_in)
    }

    /// **The engine of `venue`'s DEFAULT account, the venue an event names** (a fill's, a funding's, typed): the
    /// claim [`Self::engine_index_for_route_key`]'s doc names, for the hot path. It compares each engine's own venue
    /// (one byte) and its key's label, so no event venue is parsed and no text is read: the same engine
    /// `engine_index_for_route_key(AccountRef::sole_account_of(venue))` answers (an engine's key names its own venue:
    /// the mount builds it from the engine's venue).
    #[inline]
    pub(crate) fn engine_index_for_sole_account_of(
        &self,
        venue: vike_model::Venue,
    ) -> Option<usize> {
        self.engine_index_where(|e| {
            e.venue == venue
                && e.route_key.is_default()
                && e.route_key.venue == e.venue
                && !e.stand_in
        })
    }

    /// The ONE lookup under every route-key question: the first engine `is` names, primary first.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    #[inline(always)]
    fn engine_index_where(&self, is: impl Fn(&Engine<C>) -> bool) -> Option<usize> {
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

    /// The lookup of a core that has stopped an account: the NEWEST engine `is` names that is still running,
    /// else the newest stopped one. The stopped one must stay reachable (its last events, its published
    /// block, its refusals) and must never fall through to ANOTHER account of the exchange.
    #[cold]
    #[inline(never)]
    fn live_engine_index_where(&self, is: impl Fn(&Engine<C>) -> bool) -> Option<usize> {
        let mut stopped = None;
        for index in (0..=self.hot.extra_engines.len()).rev() {
            if !is(self.engine(index)) {
                continue;
            }
            if !self.is_retired(index) {
                return Some(index);
            }
            stopped.get_or_insert(index);
        }
        stopped
    }

    /// Whether engine `index` was STOPPED (decision 0169, slice S2): it stays in the list, its client is
    /// detaching and the account is listed NOT RUNNING. A placeholder is stopped from birth and answers too. In line:
    /// a core that stopped no account and holds no placeholder (most) answers by one masked read.
    #[inline]
    pub(crate) fn is_retired(&self, index: usize) -> bool {
        self.rare & (RARE_RETIRED_ENGINES | RARE_PLACEHOLDERS) != 0 && self.is_listed_retired(index)
    }

    /// [`Self::is_retired`] on a core with a tombstone or a placeholder: the two lists asked.
    #[inline(never)]
    fn is_listed_retired(&self, index: usize) -> bool {
        self.cold.retired_engines.contains(&index) || self.cold.placeholders.contains(&index)
    }

    /// Whether engine `index` is a PLACEHOLDER (`spawn.rs`'s `is_placeholder_engine`): no account's book.
    pub(crate) fn is_placeholder(&self, index: usize) -> bool {
        self.cold.placeholders.contains(&index)
    }

    /// **The ACCOUNT engine `index` stands for**, as its route key: the engine's own, which for a placeholder IS the
    /// account that did not start (decision 0305's ruling 3; the placeholder is a stand-in, `Engine::stand_in`, so
    /// no lookup confuses the two). THE one read for every question about engine `index`'s account (a refusal's
    /// words, its NOT RUNNING row, its status's route, its trade link, a rebinding).
    pub(crate) fn account_key(&self, index: usize) -> AccountRef {
        self.engine(index).route_key
    }

    /// The placeholder of the account `route_key` that did not start (`spawn.rs`'s `not_running_placeholder`),
    /// newest first. Cold: asked only for a key no engine carries.
    pub(crate) fn placeholder_of(&self, route_key: AccountRef) -> Option<usize> {
        (0..=self.hot.extra_engines.len())
            .rev()
            .find(|&i| self.is_placeholder(i) && self.engine(i).route_key == route_key)
    }

    /// **§4.2's `N`** — how many engines of one EXCHANGE this process runs, counted without
    /// allocating.
    ///
    /// Equal to `self.engines_of_venue(venue).len()` for every input (pinned by
    /// `mount_account_tests`' `the_account_count_is_the_engine_set_it_claims_to_be`); it exists
    /// separately because [`Self::route_event`]'s last rung asks the question ON THE FOLD, where a
    /// `Vec` allocation would be a per-event cost for an answer that is one integer.
    ///
    /// `1` on every single-account process for every venue it mounts (a labelled-only venue too), `0` for a venue it
    /// does not.
    #[inline(never)]
    pub(crate) fn accounts_of_venue(&self, venue: vike_model::Venue) -> usize {
        let primary = self.engine_index_for_route_key(AccountRef::sole_account_of(venue));
        let others = (0..=self.hot.extra_engines.len())
            .filter(|&i| Some(i) != primary && self.engine(i).venue == venue && !self.is_retired(i))
            .count();
        usize::from(primary.is_some()) + others
    }

    /// **THE engine one MOUNT trades on** — [`CoreHot::mount_engine`] at that index, i.e. the account
    /// the mount declared, resolved once at assemble.
    ///
    /// Every strategy lane reads its `LiveBroker` context through this rather than re-deriving an
    /// index from the mount's venue STRING, and that is the structural half of the account seam: a
    /// venue-keyed lookup (`engine_index_for_route_key(sole_account_of(venue))`) can only ever answer
    /// with a venue's DEFAULT account, so while the lanes asked that question a second account was
    /// unaddressable no matter what a mount declared — and the mount's READS would have kept
    /// pointing at the default account's book even once its WRITES moved, which is a worse defect
    /// and one no order-routing test would catch.
    pub(crate) fn mount_engine(&self, mount_index: usize) -> usize {
        self.hot.mount_engine[mount_index]
    }

    /// **The engine an [`EngineRoute`] NAMES, or `None` when it names none for this payload** —
    /// [`Self::route_of_venue`] without its venue-default fallback, which is the half a VENUE-SCOPED
    /// command needs: "did the caller address one ACCOUNT" and "which account does this venue
    /// default to" are different questions, and collapsing them is how a command that names an
    /// EXCHANGE came to act on one account of it (see [`Self::exit_scope_engines`]).
    pub(crate) fn routed_engine(
        &self,
        route: EngineRoute,
        payload_venue: vike_model::Venue,
    ) -> Option<usize> {
        let declared = Self::declared_engine_of(&self.hot.mount_engine, route);
        // The SAME foreign-venue deference `EngineRoute::Mount` needs, applied to
        // `EngineRoute::Engine` too: an engine index names an ACCOUNT of one exchange, so a
        // payload on a different exchange is not that account's business.
        //
        // ⚠ It is INERT for every `Engine` producer in this tree, and since
        // [`Self::route_for_payload_account`] joined them that is true for TWO different reasons
        // rather than one. The core-internal producers (the per-engine margin-call sweep, the
        // conditional FIRE, the panic button's flatten legs) read the venue OUT OF the engine they
        // name, so the two sides are the same string by construction. The payload-account
        // resolution goes the other way — it composes a route key FROM the payload's venue and
        // looks an engine up by it — and is inert for a second reason: that key is an `AccountRef`
        // whose `venue` IS the payload's venue, and `vike_tradehub_core::make_engine_accounts` stamps
        // an engine's key from the canonical id the engine was built from, so a key that matches
        // determines the engine's venue.
        //
        // That second property is a fact about the MOUNT rather than about this function, which is
        // exactly why the filter stays spelled once, here, rather than being assumed at each
        // producer: an engine whose `route_key` and `venue` were ever set apart would make it live,
        // and the right answer there is still to defer to the payload rather than to trade a
        // foreign book. A backstop that costs one byte compare on a cold path is worth keeping
        // even while nothing can trip it.
        declared.filter(|&e| self.engine(e).venue == payload_venue)
    }

    /// The engine `route` DECLARES, before any venue check: a mount's own, a named engine, none for a payload.
    #[inline]
    fn declared_engine_of(mount_engine: &[usize], route: EngineRoute) -> Option<usize> {
        match route {
            EngineRoute::Payload => None,
            EngineRoute::Mount(i) => Some(mount_engine[i]),
            EngineRoute::Engine(i) => Some(i),
        }
    }

    /// [`Self::route_of_venue`] for a payload an engine folded (a fill's, a liquidation's venue): the declared engine's
    /// venue compared as a value, the venue-default fallback [`Self::engine_index_for_sole_account_of`].
    pub(crate) fn route_of_key(
        &self,
        route: EngineRoute,
        payload_venue: vike_model::Venue,
    ) -> Option<usize> {
        let declared = Self::declared_engine_of(&self.hot.mount_engine, route);
        if let Some(e) = declared.filter(|&e| self.engine(e).venue == payload_venue) {
            return Some(e);
        }
        self.engine_index_for_sole_account_of(payload_venue)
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

    /// `venue` when an engine keeps it: what a payload an engine folded names (an applied fill, whose venue is its
    /// engine's). `None` for a venue no engine keeps.
    pub(crate) fn kept_venue(&self, venue: vike_model::Venue) -> Option<vike_model::Venue> {
        std::iter::once(&self.hot.engine)
            .chain(self.hot.extra_engines.iter().map(|(_, e)| e))
            .any(|e| e.venue == venue)
            .then_some(venue)
    }

    /// **The route a PAYLOAD'S OWN `account` field names** — `Some(route)` when the destination is
    /// determined, `None` when the payload names an account this process runs no engine for.
    ///
    /// This is the seam `vike_model::OrderRequest`'s `account` field exists for, and it is asked
    /// BEFORE [`Self::ambiguous_accounts`] rather than inside it. The ordering is the whole fix:
    /// [`Self::routed_engine`] answers `None` for [`EngineRoute::Payload`] unconditionally — an
    /// `EngineRoute` carries no account, because until the field existed a payload had nowhere to
    /// name one — so every labelled order reaching a two-account venue was refused as *ambiguous*
    /// before routing was consulted at all, whatever it said. Resolving here turns the payload's
    /// statement into an [`EngineRoute::Engine`], after which the gate, the journal's route key,
    /// `capabilities_venue` and [`Self::route_of_venue`] are each handed a destination that is already
    /// determined, and none of them needs widening.
    ///
    /// # The three answers
    ///
    /// * **A route that ALREADY names a book on this payload's exchange wins, unchanged.** That is
    ///   what keeps the strategy lane untouched by construction rather than by care: a mount's
    ///   account is resolved at assemble through `CoreHot::mount_engine`, it is a stronger
    ///   statement than a string on a payload, and a strategy-minted `OrderRequest` carries no
    ///   account to consult in the first place. The case where the route names a book on a
    ///   DIFFERENT exchange is §9 item 2's foreign-venue fallthrough — `routed_engine` filters that
    ///   deference away, correctly — and there the payload's own account is the only statement
    ///   anyone has made about THIS venue, so it is consulted.
    /// * **An account this core runs an engine for** resolves to that engine and only that one.
    /// * **An account it does not** is `None`, and the caller REFUSES. It must not fall through to
    ///   [`Self::route_of_venue`]'s `sole_account_of`, and the single-account node is the dangerous case
    ///   rather than the safe one: there `multi_account` is false, the ambiguity gate is silent by
    ///   construction, and the fallback would answer `Some(0)` — trading the one book the node has
    ///   on a client's typo, with nothing anywhere saying so.
    ///
    /// ⚠ **This widens NOTHING for an account-LESS payload.** `account: None` never reaches here
    /// (the caller's `match` short-circuits on it), so every existing caller — every strategy
    /// order, every pre-field wire ticket, every journal replay — takes a path this function is not
    /// on. The `N = 0` affordance [`Self::ambiguous_accounts`] protects by name (an unknown venue
    /// keeps `unwrap_or(0)`) is likewise untouched for them; a payload that NAMES an account of a
    /// venue this core runs nothing for is a different question with a different answer, because
    /// the sender named a specific book rather than declining to.
    ///
    /// # Cost
    ///
    /// No allocation: the key is the typed `AccountRef` of the payload's venue (read once from its word, here, on
    /// an ORDER boundary, never on the per-message fold) and the label the payload named, and only a payload that
    /// came from the wire naming an account pays even that. A venue word this build does not know names no engine.
    pub(crate) fn route_for_payload_account(
        &self,
        route: EngineRoute,
        payload_venue: &str,
        account: &vike_model::accounts::account_keys::AccountLabel,
    ) -> Option<EngineRoute> {
        let venue = vike_model::Venue::from_word(payload_venue)?;
        self.route_for_venue_account(route, venue, account)
    }

    /// [`Self::route_for_payload_account`] for a venue that is TYPED (a reducing verb's,
    /// [`Self::reduce_route_for_account`]): the same three answers, the venue compared as a value.
    pub(crate) fn route_for_venue_account(
        &self,
        route: EngineRoute,
        venue: vike_model::Venue,
        account: &vike_model::accounts::account_keys::AccountLabel,
    ) -> Option<EngineRoute> {
        if self.routed_engine(route, venue).is_some() {
            return Some(route);
        }
        // The key the payload NAMED, never `sole_account_of`: it is composed from a venue and a label, so the
        // caller is asserting nothing about how many accounts of this venue exist, and this site stays out of
        // the derived `sole_account_of` roster ([`Self::engine_index_for_route_key`]'s doc): it is the one place
        // a second account has already reached.
        self.engine_index_for_route_key(AccountRef { venue, label: *account })
            .map(EngineRoute::Engine)
    }

    /// **The route a risk-REDUCING verb acts under, given the account its payload names** —
    /// [`Self::route_for_payload_account`] for `MassCancel`, `Flatten` and `MarketExit`, with the
    /// two refusals those verbs need said here once rather than at three arms.
    ///
    /// * **No account** — `Some(route)`, UNCHANGED. This is the whole of the no-regression claim:
    ///   §4.5's fan-out (a reducing verb naming no account reaches every account of its venue) and
    ///   the unscoped panic button (`venue: None` too — every engine) both stay exactly as they
    ///   were, because nothing here is consulted for them. Every internal producer — the dead-man,
    ///   the shutdown sweep, a strategy's `mass_cancel`, the panic button's own flatten legs —
    ///   passes `None` and takes this arm.
    /// * **An account of a venue this core HOLDS** — the route that names that account's engine,
    ///   which [`Self::exit_scope_engines`] then answers with as ONE engine: the verb reaches that
    ///   book and no other. A route that already names a book on this venue (a labelled mount's
    ///   own intent) wins, exactly as it does for a submit.
    /// * **An account it does NOT hold** — refused by name ([`Self::refuse_unheld_account`]), and
    ///   `None`. It must not widen back to the venue: a narrowed verb that fell through to the
    ///   fan-out would cancel and flatten every book of the exchange on a client's typo, and on a
    ///   single-account core the fan-out IS the one book the node has.
    /// * **An account with NO venue** — refused by name ([`Self::refuse_venueless_account`]), and
    ///   `None`. An account label names one book OF a venue, and the arm a venue-less reducing verb
    ///   reaches is the GLOBAL one; reading the account as ignorable would turn the narrowest
    ///   request into the widest action this core can take.
    ///
    /// The caller returns on `None` without touching an engine, a book or a held exit — the refusal
    /// has already been said on both of the core's surfaces.
    ///
    /// Command cadence, never the per-message fold: one `String` (the composed route key) per
    /// LABELLED reducing verb, and nothing at all on the account-less path.
    pub(crate) fn reduce_route_for_account(
        &mut self,
        verb: &'static str,
        route: EngineRoute,
        venue: Option<vike_model::Venue>,
        account: Option<&vike_model::accounts::account_keys::AccountLabel>,
    ) -> Option<EngineRoute> {
        let Some(account) = account else {
            return Some(route);
        };
        let Some(venue) = venue else {
            self.refuse_venueless_account(verb, account);
            return None;
        };
        let resolved = self.route_for_venue_account(route, venue, account);
        if resolved.is_none() {
            self.refuse_unheld_account(verb, venue, account);
        }
        resolved
    }

    /// **The engine a HELD bracket exit will be released onto** — the one answer
    /// [`Self::submit_resolved`] acts on, factored out so the account-scoped clear of the held set
    /// (`clear_held_scope`) attributes an exit to exactly the book its release would reach rather
    /// than to a second derivation of it.
    ///
    /// `order_client_id_venue` first (recorded at the bracket's mint for every non-primary engine), then the
    /// payload venue's sole-account engine, then engine 0 — the fallback chain `submit_resolved`'s
    /// own comment argues, and whose stage-4 ruling (leave it) is recorded there.
    ///
    /// A restored order OWED to an account that did not start (`late_join.rs`'s `AwaitingRestore::rows`) answers that
    /// account's placeholder, where `submit_resolved` refuses it terminally, never a re-derivation from the venue
    /// onto another account's book.
    ///
    /// Asked by the exit's KEY (its request's): the engine of an order keyed so ([`Self::engine_of_order_key`]), no text.
    pub(crate) fn held_release_engine(&self, key: OrderIdKey, venue: vike_model::Venue) -> usize {
        self.engine_of_order_key(key)
            .or_else(|| self.owed_placeholder_of(key))
            .or_else(|| self.engine_index_for_route_key(AccountRef::sole_account_of(venue)))
            .unwrap_or(0)
    }

    /// The placeholder of the account a restored order is owed to while that account has not started. Cold: one
    /// `is_empty` read on every core whose accounts all started.
    fn owed_placeholder_of(&self, key: OrderIdKey) -> Option<usize> {
        if self.cold.awaiting.rows.is_empty() {
            return None;
        }
        let (_, account) = self.cold.awaiting.rows.iter().find(|(owed, _)| *owed == key)?;
        self.placeholder_of(*account)
    }

    /// **The engine an order sits on, by its key: its `order_client_id_venue` row, or the answer that row would
    /// give.** A row is RETIRED [`ORDER_CLIENT_ID_PRUNE_LINGER_MS`] after its order's terminal, with the order's
    /// `order_client_id_mount` entry (`CoreThread::prune_terminal_order_client_ids`), so the map holds the orders that
    /// ended recently, not every order since boot. Without a row the answer is the engine whose registry holds the order
    /// (the registries keep every order this process registered), else, for an order of OURS that no registry holds
    /// (one that ended before this process started), the one engine whose `Engine::account_code` its v2 id names: the
    /// rule a refold routes that order's late event by (`crates/vike-core/src/replay/refold.rs`'s
    /// `account_code_routes`). Either answer counts only on an engine that needs a row
    /// ([`Self::order_client_id_row_needed`]), so an order that never had one keeps every caller's fallback.
    ///
    /// ⚠ Every READ of `order_client_id_venue` goes through here, so a retired row is never needed. One map lookup;
    /// a miss pays one length compare on a core of one default account, and the out-of-line rest elsewhere
    /// (order cadence).
    ///
    /// ⚠ **One id on two engines names no engine** (two accounts' orders, decision 0207's point 5): `None`, so no
    /// caller acts on one of them by the key alone. An operator's verb is refused before it asks
    /// (`crates/vike-core/src/runtime/refusals/unroutable.rs`'s `refuse_order_on_several_engines`), and a venue event takes the
    /// engine its gateway ring names ([`Self::engine_of_key_in_ring`]). A core of one engine asks nothing more; one of
    /// several probes each engine's registry once (order cadence).
    ///
    /// The order keyed `key` (a venue's answer, parsed by its sender, decision 0317; an operator's verb, keyed at its
    /// door; an order the core keyed where it entered): the registries' key indexes and the order's facts by its
    /// number. An order no registry holds is asked of the facts by its key (a held order's row); only one the core holds
    /// no facts of either (an order of ours that ended before this process started) is judged by its key's account
    /// label and the session it was minted under ([`Self::engine_without_row`]).
    pub(crate) fn engine_of_order_key(&self, key: OrderIdKey) -> Option<usize> {
        let mut holding = self.engines_holding_key(key);
        let first = holding.next();
        if !self.hot.extra_engines.is_empty() && holding.next().is_some() {
            return None;
        }
        let row = first
            .and_then(|i| self.number_on_key(i, key))
            .and_then(|o| self.hot.orders.get(o))
            .and_then(|f| f.row);
        match (row, first) {
            (Some(i), _) => Some(i),
            (None, _)
                if self.hot.extra_engines.is_empty() && !self.order_client_id_row_needed(0) =>
            {
                None
            }
            (None, Some(i)) => Some(i).filter(|&i| self.order_client_id_row_needed(i)),
            // no registry holds it: a row filed by its key (a held order's, a replay core's `order_client_id_routes`),
            // else its key's account label
            (None, None) => self
                .hot
                .orders
                .of_key(key)
                .and_then(|f| f.row)
                .or_else(|| self.engine_without_row(key)),
        }
    }

    /// The engines whose registry holds an order keyed `key`, in index order.
    pub(crate) fn engines_holding_key(&self, key: OrderIdKey) -> impl Iterator<Item = usize> + '_ {
        (0..=self.hot.extra_engines.len()).filter(move |&i| self.engine(i).registry.holds(&key))
    }

    /// The core's number of engine `engine`'s order keyed `key`: its registry's key index and the order's handle.
    pub(crate) fn number_on_key(&self, engine: usize, key: OrderIdKey) -> Option<OrderCoreId> {
        let registry = &self.engine(engine).registry;
        registry.get_index_of(&key).and_then(|at| registry.handle(at)).and_then(|h| h.order_core_id)
    }

    /// **The engine of a venue event's order when several engines hold its key**: the one of them whose route key is
    /// the gateway ring the event came out of (the account it is from), `None` when none is or no ring came. Asked only
    /// where [`Self::engine_of_order_key`] named none.
    pub(crate) fn engine_of_key_in_ring(
        &self,
        key: OrderIdKey,
        ring: Option<AccountRef>,
    ) -> Option<usize> {
        let ring = ring?;
        let mut held = self.engines_holding_key(key).filter(|&i| self.engine(i).route_key == ring);
        let one = held.next()?;
        held.next().is_none().then_some(one)
    }

    /// [`Self::engine_of_order_key`] by the order's number (its row read off its facts, else its key's answer without
    /// a row): `None` for a number the core holds no facts for.
    pub(crate) fn engine_of_order(&self, order: OrderCoreId) -> Option<usize> {
        match self.hot.orders.get(order)?.row {
            Some(i) => Some(i),
            None if self.hot.extra_engines.is_empty() && !self.order_client_id_row_needed(0) => {
                None
            }
            None => self.engine_without_row(self.hot.orders.key(order)?),
        }
    }

    /// **The engine a delivered FILL's order sits on** (the fill lane's `reidx`): `held`, the order's row, else the
    /// engine the lowering sent it to (both read off its facts by its number, `FillFacts::engine`), else, for an order
    /// the core holds no facts for, its venue's sole account. The engine an order was sent to without a row is engine 0
    /// on its venue's DEFAULT account (`order_client_id_row_needed`), which is what the venue fallback answers there;
    /// debug builds check the two agree on every fill.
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

    /// [`Self::engine_of_order_key`]'s answer for an order without a row: the engine whose registry holds it, else the
    /// one engine its key's account label names (`OrderSessions::shape_of`: a key of ours read with no text; a foreign
    /// key's text is its sender's own, kept verbatim, and read for a v2 form the split did not take).
    #[cold]
    #[inline(never)]
    fn engine_without_row(&self, key: OrderIdKey) -> Option<usize> {
        use vike_model::orders::client_id::{OrderClientIdAccountCode, OrderIdShape};
        let engines = 0..=self.hot.extra_engines.len();
        let holder = engines.clone().find(|&i| self.engine(i).registry.holds(&key));
        let found = holder.or_else(|| {
            let account = match self.hot.engine.registry.sessions().shape_of(key) {
                Some(OrderIdShape::V2(row)) => row.account,
                _ => None,
            };
            let code = account.filter(|c| *c != OrderClientIdAccountCode::NONE)?;
            if self.execution_ownership(key) != vike_model::orders::ExecutionOwnership::Ours {
                return None;
            }
            let mut carriers = engines.filter(|&i| self.engine(i).account_code == code);
            carriers.next().filter(|_| carriers.next().is_none())
        });
        found.filter(|&i| self.order_client_id_row_needed(i))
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
    pub(crate) fn order_client_id_row_needed(&self, engine_index: usize) -> bool {
        // the primary's answer kept since assembly (`submit_facts.rs`): no compare of its two names per order
        debug_assert_eq!(
            self.hot.primary_needs_row,
            super::submit_facts::primary_needs_row(&self.hot.engine)
        );
        engine_index != 0 || self.hot.primary_needs_row
    }

    /// **The engine an ARMED conditional will fire onto, or `None` when its fire reaches NO
    /// engine.** It serves the same purpose as [`Self::held_release_engine`]: the account-scoped
    /// clear attributes an arm to the book its fire would actually reach, never to a guess at it.
    ///
    /// `cond_engine`'s recorded index answers first. An arm with no row (one seeded from a restored
    /// `Snapshot`, `CoreConfig::order_emulation_arms`' declared residual) fires through `submit_fired`'s MISS
    /// arm: `EngineRoute::Payload`, with no account on the request. So this asks what the Submit arm
    /// asks of that request, in the same order:
    ///
    /// * **[`Self::ambiguous_accounts`] says the venue has several accounts** → `None`. The Submit
    ///   arm refuses that fire as ambiguous, so it lands in no book, and the arm belongs to no
    ///   account a labelled clear could name. The clear then leaves it under every label. Only
    ///   the account-less, venue-wide clear takes it.
    ///
    ///   ⚠ This answered with the venue's DEFAULT engine until 2026-09-26, through
    ///   `route_of(Payload, ..)`, which is the engine the Submit arm would have used before the
    ///   ambiguity gate existed. So `mass-cancel binance DEFAULT` disarmed a restored arm that may
    ///   have been `ALT`'s, and `mass-cancel binance ALT` kept it for the same wrong reason.
    ///   `mount_account_tests`'
    ///   `a_labelled_mass_cancel_leaves_a_restored_arm_it_cannot_attribute_to_the_named_account`
    ///   pins both the refused fire and the clear.
    /// * **Otherwise** → the Submit arm's own `route_of(..).unwrap_or(0)`. That is the venue's one
    ///   engine, or engine 0 for a venue this core runs nothing for. This is exactly the engine the
    ///   fire is submitted to.
    ///
    /// Command cadence, called only by the narrowed clear. The ambiguity question allocates one
    /// `Vec` per restored arm there, and nothing on the fold.
    pub(crate) fn armed_engine(&self, arm: OrderIdKey, venue: vike_model::Venue) -> Option<usize> {
        if let Some(armed) = self.cold.emulated.cond_engine.get(arm) {
            return Some(armed.engine);
        }
        if self.ambiguous_accounts(EngineRoute::Payload, venue).is_some() {
            return None;
        }
        Some(self.route_of_venue(EngineRoute::Payload, venue).unwrap_or(0))
    }

    /// **Every engine ONE venue-scoped command acts on** — the engine set behind
    /// [`vike_model::OrderIntent::MarketExit`] and the `MassCancel { venue: Some(_) }` arm it lowers
    /// through, and the set its flatten legs are READ from.
    ///
    /// Three cases, and the middle one is the fix:
    ///
    /// * **`venue: None`** — EVERY engine, whatever the route says. Naming the whole set IS naming
    ///   the target: the panic button must never require an argument, and the unscoped `MassCancel`
    ///   arm has always fanned over every engine.
    /// * **`venue: Some(v)`, route names no engine** (every EXTERNAL command path that names no
    ///   account — a DOM click, a tradehub ticket, a CLI verb) — EVERY engine of that EXCHANGE,
    ///   through [`Self::engines_of_venue`]. This used to be [`Self::route_of_venue`], i.e. the venue's
    ///   DEFAULT account: on a two-account node the operator's "get me out of binance" cancelled
    ///   one book, flattened the other account's position ONTO that same book — the default
    ///   flattened twice, possibly reversed — and left the second account holding both its position
    ///   and its resting orders.
    /// * **`venue: Some(v)`, route names an engine** (a labelled mount's own intent, a
    ///   core-internal producer that already resolved one — [`super::EngineRoute::Engine`] — or an
    ///   operator's reducing verb whose PAYLOAD named its account, which
    ///   [`Self::reduce_route_for_account`] turns into that engine's route before this is asked) —
    ///   that ONE engine. A strategy's exit must not reach another account's book,
    ///   `sweep_link_deadman` addresses each account explicitly for exactly this reason, and a
    ///   `market-exit binance ALT` is a way out of ALT's book and no other.
    ///
    /// The empty-`engines_of_venue` case (a venue this core runs no engine for) keeps
    /// `route_of(..).unwrap_or(0)`'s historical answer verbatim — engine 0 — rather than becoming a
    /// silent no-op: that fallback is load-bearing for the `MassCancel` arm's own tests, and the
    /// flatten walk discards it anyway through its `engine_venue != v` filter.
    ///
    /// Command cadence, never the per-message fold: one `Vec` per operator action, sized by the
    /// number of accounts this process runs on one exchange (one, on every core whose account
    /// table arms no labelled account).
    pub(crate) fn exit_scope_engines(
        &self,
        route: EngineRoute,
        venue: Option<vike_model::Venue>,
    ) -> Vec<usize> {
        let Some(v) = venue else {
            return (0..=self.hot.extra_engines.len()).collect();
        };
        if let Some(e) = self.routed_engine(route, v) {
            return vec![e];
        }
        let all = self.engines_of_venue(v);
        // `engines_of_venue` is empty EXACTLY when no engine of this core claims `v`, which is
        // precisely when `route_of` answered `None` and the caller took its `unwrap_or(0)`.
        if all.is_empty() { vec![0] } else { all }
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

    /// **A venue PRICE belongs to every account of that exchange** — mirror one onto the venue's
    /// other engines, after the routed one has taken it.
    ///
    /// A mark, a bar close and a quote are facts about the EXCHANGE, not about an account: two
    /// accounts of one venue see the same book. The mark lanes route by venue, so with a second
    /// account mounted every price landed in the FIRST account's engine and the second account's
    /// `Account` priced its positions off nothing — its `resolved_equity` and
    /// `resolved_position_price` fell through to their fallbacks while the operator watched a
    /// correctly-routed order fill into a book that could not value it.
    ///
    /// ⚠ **Guarded on `RARE_MULTI_ACCOUNT`, which is `false` for every single-account process** —
    /// so this is one already-computed bool read on the measured p99 mark drain and the fold is
    /// byte-identical there. It writes through the SAME engine doors the routed write used
    /// (`Engine::write_bar_close`, `Engine::write_venue_mark`, `Engine::write_last_price`), so the mark-source
    /// precedence law holds once per engine rather than being bypassed.
    ///
    /// `board` mirrors the ROUTED write's own board behaviour and must not be inferred from
    /// `source`: the bar-close and venue-mark lanes file a board slot (`Some(ts)`), while the
    /// TRADE-TICK lane files the account mark's last price only (the cell's `LastPrice`, decision 0309 as amended)
    /// and leaves the board's trade/quote slots to their own producers — filing a sub-bar print as a rung there would
    /// move the mirrored engine's resolver, which reads no tick of the pair.
    // cold and out of line (its twin too): only a multi-account core gets past the guard, and so marked the bar and
    // tick folds that call it keep their registers for the path a single-account core takes (the F0 bench)
    #[cold]
    #[inline(never)]
    pub(crate) fn mirror_venue_price(
        &mut self,
        key: vike_model::InstrumentKey,
        px: f64,
        source: MarkSource,
        now: i64,
        board: Option<i64>,
    ) {
        if self.rare & RARE_MULTI_ACCOUNT == 0 {
            return;
        }
        let (venue, symbol) = (key.venue, key.symbol);
        let took = self.account_of(key);
        for i in 0..=self.hot.extra_engines.len() {
            if Some(i) == took || self.engine(i).venue != venue {
                continue;
            }
            let engine =
                if i == 0 { &mut self.hot.engine } else { &mut self.hot.extra_engines[i - 1].1 };
            let key = engine.instrument(symbol);
            match (source, board) {
                // a bar close through its one door (`Engine::write_bar_close`), keeping no indices
                (MarkSource::BarClose, Some(ts)) => {
                    engine.write_bar_close(key, &mut Default::default(), px, ts, now);
                }
                (_, board) => {
                    if source.is_venue_mark() {
                        engine.write_venue_mark(key, px, source, now);
                    } else {
                        engine.write_last_price(key, px, source, now);
                    }
                    // a cell made: the valuation table catches up (`Engine::sync_valuation_slots`' list of writers)
                    if let Some(ts) = board
                        && engine.price_board.set_mark(key, px, ts)
                    {
                        engine.sync_valuation_slots();
                    }
                }
            }
        }
    }

    /// [`Self::mirror_venue_price`]'s BAR CLOSE of series `id` on the closed-bar lane (`CoreThread::moment_mark`; a
    /// history run's `CoreThread::run_mark` mirrors through `mirror_venue_price`): onto the engines of the series'
    /// mirror row (`CoreCold::bar_mirrors`, by series id), each at the board cell its last close was written at, so a
    /// bar finds no engine by a scan, no cell by a hash and catches up no valuation table.
    /// The row is taken again after the plan generation moved (writers 3 and 4 move the engine set; `plans.rs`' module
    /// doc), and a debug build compares its engines with [`Self::bar_mirror_engines_now`] at every read. Read by
    /// number: a key-hashed row put a second caller on the key's equality, and the one-account fold's other users of
    /// it (`Engine::account_mark`, `drain_broker_buffered`) rose 5 instructions a call (tick bench, +0.09/quote).
    #[cold]
    #[inline(never)]
    pub(crate) fn mirror_bar_close(
        &mut self,
        id: usize,
        key: vike_model::InstrumentKey,
        px: f64,
        now: i64,
        ts: i64,
    ) {
        let plan = self.hot.plan_gen;
        if !self
            .cold
            .bar_mirrors
            .get(id)
            .is_some_and(|row| row.as_ref().is_some_and(|r| r.at == plan))
        {
            let engines =
                self.bar_mirror_engines_now(key).map(|i| (i, Default::default())).collect();
            if self.cold.bar_mirrors.len() <= id {
                self.cold.bar_mirrors.resize_with(id + 1, || None);
            }
            self.cold.bar_mirrors[id] =
                Some(super::core_thread::BarMirrorRow { at: plan, engines });
        }
        debug_assert!(
            self.cold.bar_mirrors[id].as_ref().is_some_and(|row| row
                .engines
                .iter()
                .map(|e| e.0)
                .eq(self.bar_mirror_engines_now(key))),
            "series {id}'s mirror row was kept past a writer of the engine set (plans.rs' writer list)"
        );
        let CoreThread { hot: CoreHot { engine, extra_engines, .. }, cold, .. } = self;
        let Some(Some(row)) = cold.bar_mirrors.get_mut(id) else { return };
        for (i, slots) in row.engines.iter_mut() {
            let engine = if *i == 0 { &mut *engine } else { &mut extra_engines[*i - 1].1 };
            let at = engine.instrument(key.symbol);
            engine.write_bar_close(at, slots, px, ts, now);
        }
    }

    /// [`Self::mirror_venue_price`]'s TICK, the mid of a quote or a book's top or a print's price of tick row `row`
    /// ([`Self::write_tick_price`]), stamped `now`: onto the engines of the row's mirror row (`CoreCold::tick_mirrors`,
    /// by tick row; [`Self::mirror_bar_close`]'s row and rule), each at the board cell its last mirrored price was
    /// written at (`Engine::write_last_price_slot`), so a tick finds no engine by a scan (nor the venue's sole account by
    /// its key) and no cell by key. The same engines in the same order and the same write as
    /// `mirror_venue_price(key, px, MarkSource::TradeTick, now, None)` makes (`Engine::write_last_price` by key): a
    /// sibling's account mark, its board cell and its valuation table move exactly as they would there, on every tick
    /// (`crates/vike-core/src/runtime/tests/tick_mirror.rs` holds the two to the same bits). The caller asks
    /// `RARE_MULTI_ACCOUNT` first.
    #[cold]
    #[inline(never)]
    pub(crate) fn mirror_tick_price(
        &mut self,
        row: usize,
        key: vike_model::InstrumentKey,
        px: f64,
        now: i64,
    ) {
        #[cfg(test)]
        if self.cold.tick_mirror_by_key {
            self.mirror_venue_price(key, px, MarkSource::TradeTick, now, None);
            return;
        }
        // a price no account's last price takes (`Engine::write_last_price`'s guard) writes nothing anywhere: asked once
        // here, so each account's write below asks it no more
        if !(px > 0.0 && px < f64::INFINITY) {
            return;
        }
        let plan = self.hot.plan_gen;
        if !self
            .cold
            .tick_mirrors
            .get(row)
            .is_some_and(|r| r.as_ref().is_some_and(|r| r.at == plan))
        {
            let engines =
                self.bar_mirror_engines_now(key).map(|i| (i, Default::default())).collect();
            if self.cold.tick_mirrors.len() <= row {
                self.cold.tick_mirrors.resize_with(row + 1, || None);
            }
            self.cold.tick_mirrors[row] =
                Some(super::core_thread::BarMirrorRow { at: plan, engines });
        }
        debug_assert!(
            self.cold.tick_mirrors[row].as_ref().is_some_and(|r| r
                .engines
                .iter()
                .map(|e| e.0)
                .eq(self.bar_mirror_engines_now(key))),
            "tick row {row}'s mirror row was kept past a writer of the engine set (plans.rs' writer list)"
        );
        let CoreThread { hot: CoreHot { engine, extra_engines, .. }, cold, .. } = self;
        let Some(Some(r)) = cold.tick_mirrors.get_mut(row) else { return };
        for (i, slots) in r.engines.iter_mut() {
            let engine = if *i == 0 { &mut *engine } else { &mut extra_engines[*i - 1].1 };
            let at = engine.instrument(key.symbol);
            engine.write_last_price_slot(at, &mut slots.cell, px, MarkSource::TradeTick, now);
        }
    }

    /// The engines a closed bar of `key` is mirrored onto as the engines stand: the venue's engines other than
    /// [`Self::account_of`]'s (a [`super::core_thread::BarMirrorRow`]'s fact, what [`Self::mirror_bar_close`] keeps).
    fn bar_mirror_engines_now(
        &self,
        key: vike_model::InstrumentKey,
    ) -> impl Iterator<Item = usize> + '_ {
        let took = self.account_of(key);
        (0..=self.hot.extra_engines.len())
            .filter(move |&i| Some(i) != took && self.engine(i).venue == key.venue)
    }

    /// [`Self::mirror_venue_price`]'s QUOTE twin: the price tap's top of book (`drain_market`) onto the venue's
    /// other engines' board quote slots (`PriceBoard::set_quote`), so every account of the exchange values the
    /// symbol at its side of the spread. The same guard: one bool read on a single-account process.
    #[cold]
    #[inline(never)]
    pub(crate) fn mirror_venue_quote(
        &mut self,
        key: vike_model::InstrumentKey,
        bid: f64,
        ask: f64,
        ts: i64,
    ) {
        if self.rare & RARE_MULTI_ACCOUNT == 0 {
            return;
        }
        let (venue, symbol) = (key.venue, key.symbol);
        let took = self.account_of(key);
        for i in 0..=self.hot.extra_engines.len() {
            if Some(i) != took && self.engine(i).venue == venue {
                let key = self.engine(i).instrument(symbol);
                let engine = self.engine_mut(i);
                if engine.price_board.set_quote(key, bid, ask, ts) {
                    engine.sync_valuation_slots();
                }
            }
        }
    }

    /// **Rebuild [`CoreCold::admitted_fanout`]** — the engines a venue's quote, trade and book must
    /// ALSO reach because the venue's default account is not the only one that trades the symbol:
    /// every LABELLED engine (its `route_key` is not its `venue`) holding a symbol that
    /// `Command::AdmitSymbol` installed (an `on_demand` grid row; a declared leg or a combo leg keeps
    /// the lanes it always had). The default engine is never listed, so a quote the existing route
    /// already gave it is not applied twice.
    ///
    /// COLD: called at assembly (a restored or replayed engine already holds its admissions) and
    /// after every `AdmitSymbol` that admitted something. The list is a function of the engines'
    /// folded state alone (their `extra_symbols` and grid rows, all journaled or snapshotted), never of
    /// a clock or a mark, so a replay rebuilds exactly the list the live run had. The core's engine set
    /// grows and retires only in `account_change.rs`, which calls this after each change; a retired engine is never listed.
    pub(crate) fn rebuild_admitted_fanout(&mut self) {
        let mut out = Vec::new();
        for i in 0..=self.hot.extra_engines.len() {
            let e = self.engine(i);
            if !self.is_retired(i)
                && !e.route_key.is_default()
                && e.extra_symbols()
                    .iter()
                    .any(|&s| e.gate.limits.grid_row(s).is_some_and(|g| g.on_demand))
            {
                out.push(i);
            }
        }
        self.cold.admitted_fanout.with(&mut self.rare, |fanout| *fanout = out);
    }

    /// **Give an admitted symbol BACK to ONE account's engine** — the arm of a `SymbolAdmission` that states
    /// `release` (decision 0205): `Engine::unadmit_symbol` decides, the core says what happened, and
    /// after a release the fan-out list is rebuilt (a labelled engine that held only that symbol leaves it).
    ///
    /// Addressed by ROUTE KEY like the admission it undoes. A refusal is a recent-events note and a WARN, never a
    /// panic, and writes nothing: the engine refuses what it still has business in (a position, a live order, a
    /// recent one). COLD: once per release; the verdict reads folded state and the engine clock only, so a replay
    /// of the journaled statement reaches the same one. ⚠ Nothing here reads a book the core keeps outside the
    /// fenced state (conditionals, held exits): a replay does not rebuild those faithfully, so a verdict that
    /// read them could differ on it. The node's door checks them on the published snapshot before it sends.
    #[cold]
    pub(crate) fn release_symbol(&mut self, a: &vike_execution::SymbolAdmission) {
        let Some(engine_index) = self.engine_index_for_route_key(a.route_key) else {
            self.say_routing(NoteCoreRouting::ReleaseNoEngine { account: a.route_key });
            return;
        };
        let outcome = self.engine_mut(engine_index).unadmit_symbol(&a.symbol);
        // a series' moment plan reads whether its engine takes its symbol (`runtime/plans.rs`)
        self.move_plans();
        match outcome {
            vike_execution::UnadmitOutcome::Released => {
                tracing::info!(
                    target: "vike_core::core",
                    route_key = %a.route_key,
                    symbol = %a.symbol,
                    "symbol given back (its slot is free)"
                );
                let (symbol, account) = (vike_marketdata::Symbol::new(&a.symbol), a.route_key);
                self.say_routing(NoteCoreRouting::GivenBack { symbol, account });
                // its row is gone: a mount on it keeps the scalars' grid again (`grid_moved`)
                self.grid_moved();
                self.rebuild_admitted_fanout();
                // A released symbol's value is the account's default again.
                self.rebuild_leg_values();
            }
            vike_execution::UnadmitOutcome::Refused(why) => {
                tracing::warn!(
                    target: "vike_core::core",
                    route_key = %a.route_key,
                    symbol = %a.symbol,
                    why,
                    "AdmitSymbol release REFUSED"
                );
                let (symbol, account) = (a.symbol.clone(), a.route_key);
                self.say_routing(NoteCoreRouting::ReleaseRefused { symbol, account, why });
            }
        }
    }

    /// A venue's QUOTE (or a book's derived top) for every [`CoreCold::admitted_fanout`] engine of
    /// that venue that accepts the symbol — the routed write in `dispatch` already gave it to the
    /// venue's default engine. Only reached when the list is non-empty. Writes the SAME board slot
    /// the routed write does (`set_quote`), and marks the core's prices moved when it wrote one: a quote on
    /// a symbol only a LABELLED account holds touches nothing else, so without the mark the
    /// priced position waited in the board for the next unrelated event to publish it. That is one
    /// snapshot build per price cadence (`CoreHot::prices_moved`; never on a core that admitted nothing).
    ///
    /// A two-sided quote also moves the engine's ACCOUNT mark, as `drive_strategy_tick` does for
    /// the default engine: the mid as the cell's last price, a `MarkSource::TradeTick` on the core clock
    /// (`Engine::write_last_price`), so a venue mark still inside its window keeps the account mark and one nothing
    /// refreshed yields to the quote, as it does on the board (`PriceBoard::classify`). Before, only the board took
    /// it, and the account mark (the published `marks`, `LiveBroker.price`, the liq badge) kept a stale fill mark
    /// until a bar close.
    ///
    /// The quote's pair is its tick ROW's (`runtime/tick_rows.rs`), as the reference lane reads it: the caller's fold
    /// keeps neither the venue nor the symbol live past the row's lookup.
    // out of line, as the word-comparing body it replaced was: inlined, it costs the per-message fold registers
    #[inline(never)]
    pub(crate) fn fan_out_quote(&mut self, row: usize, bid: f64, ask: f64, ts: i64) {
        let (venue, symbol) = (self.hot.tick_rows[row].venue, self.hot.tick_rows[row].symbol);
        let mut wrote = false;
        for k in 0..self.cold.admitted_fanout.len() {
            let i = self.cold.admitted_fanout[k];
            let e = self.engine_mut(i);
            if e.venue == venue && e.accepts_symbol_key(symbol) {
                let key = e.instrument(symbol);
                if e.price_board.set_quote(key, bid, ask, ts) {
                    e.sync_valuation_slots();
                }
                if bid > 0.0 && ask > 0.0 {
                    let now = e.now_ms;
                    e.write_last_price(key, (bid + ask) / 2.0, MarkSource::TradeTick, now);
                }
                wrote = true;
            }
        }
        self.hot.prices_moved |= wrote;
    }

    /// [`Self::fan_out_quote`] for a TRADE print (`set_last_trade`).
    #[inline(never)]
    pub(crate) fn fan_out_trade(
        &mut self,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        px: f64,
        ts: i64,
    ) {
        for k in 0..self.cold.admitted_fanout.len() {
            let i = self.cold.admitted_fanout[k];
            let e = self.engine_mut(i);
            if e.venue == venue && e.accepts_symbol_key(symbol) {
                let key = e.instrument(symbol);
                if e.price_board.set_last_trade(key, px, ts) {
                    e.sync_valuation_slots();
                }
            }
        }
    }

    /// Read access to an engine by routing index (0 = primary).
    pub(crate) fn engine(&self, index: usize) -> &Engine<C> {
        if index == 0 { &self.hot.engine } else { &self.hot.extra_engines[index - 1].1 }
    }

    /// Mutable twin of [`Self::engine`].
    pub(crate) fn engine_mut(&mut self, index: usize) -> &mut Engine<C> {
        if index == 0 { &mut self.hot.engine } else { &mut self.hot.extra_engines[index - 1].1 }
    }

    /// The equity seed an engine folds against (primary = config.seed_cash).
    pub(crate) fn seed_of(&self, index: usize) -> f64 {
        if index == 0 { self.hot.config.seed_cash } else { self.hot.extra_engines[index - 1].0 }
    }
}

/// The venue whose capability row judges a payload ([`CoreThread::capabilities_venue`]): the ROUTED engine's
/// own, or, for a payload nothing routed, the payload's own. Both are typed; a book with no venue behind it
/// (`user`, `sim`) is judged by the tables' fallback rows (each table's named `User | Sim` arm).
#[derive(Debug, Clone, Copy)]
pub(crate) struct CapabilitiesVenue(vike_model::Venue);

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
