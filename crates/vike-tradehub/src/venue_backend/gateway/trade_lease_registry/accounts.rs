//! Each account's open lease and what this registry knows of it: the boot window and the lease round trip
//! ([`TradeLeaseRegistry::begin_boot`], `ask`), the lease's link and start state, the currency anchor, the engine's
//! starts and stops (its generation) and the operator's session restart.

use super::*;
use crate::link_notes::{NoteTradehubLink, framed};

impl TradeLeaseRegistry {
    /// Tell the registry the bound a boot round trip gets: `config.gatewayhub_connect_wait_ms`, the bound
    /// of `VenueBackendGateway::start_adapter` (set once, by the backend that was given it).
    pub fn set_boot_wait(&self, wait: Duration) {
        let _ = self.boot_wait.set(wait);
    }

    /// **Open the boot window**: until the guard drops, every gatewayhub round trip of this registry (the
    /// facts look, the admission commit) waits at most the boot bound, and a lease that missed it is not
    /// asked again; the miss is an `Unavailable` answer, so the symbol is NOT admitted (fail closed) and
    /// nothing is remembered about it. A registry told no bound ([`Self::set_boot_wait`]) opens nothing.
    pub fn begin_boot(&self) -> BootWindow<'_> {
        if let Some(&bound) = self.boot_wait.get() {
            *self.boot.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(Boot { bound, missed: HashSet::new() });
        }
        BootWindow(self)
    }

    /// **Open one retry round** of the boot's missed symbols, for the CALLING thread only: its
    /// gatewayhub round trips wait at most the boot bound and a lease that missed it is not asked again
    /// until the guard drops (a silent lease costs one bound per round, not one per symbol). Every
    /// other thread, the door's included, keeps the lease's own `request_reply`. A registry told no
    /// bound opens nothing.
    pub fn begin_round(&self) -> RoundWindow<'_> {
        if let Some(&bound) = self.boot_wait.get() {
            self.rounds
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(std::thread::current().id(), Boot { bound, missed: HashSet::new() });
        }
        RoundWindow(self)
    }

    /// The bound one round trip of a boot window or a retry round gets (zero when none was told).
    pub fn round_bound(&self) -> Duration {
        self.boot_wait.get().copied().unwrap_or_default()
    }

    /// One gatewayhub round trip over `route_key`'s lease: `call` gets the bound of the boot window, or of
    /// the calling thread's retry round, while one is open; `None` (the lease's own `request_reply`)
    /// otherwise.
    pub(super) fn ask<T>(
        &self,
        route_key: AccountRef,
        call: impl FnOnce(Option<Duration>) -> Result<T, SymbolPropertiesRequestError>,
    ) -> Result<T, SymbolPropertiesRequestError> {
        let me = std::thread::current().id();
        let window = |boot: &Boot| -> Result<Duration, SymbolPropertiesRequestError> {
            if boot.missed.contains(&route_key) {
                return Err(SymbolPropertiesRequestError::Unavailable(format!(
                    "boot: `{route_key}`'s trade lease did not answer within {:?} for an earlier \
                     symbol, so it is not asked again before the node is ready",
                    boot.bound
                )));
            }
            Ok(boot.bound)
        };
        let looked: Option<Result<Duration, SymbolPropertiesRequestError>>;
        let in_round = {
            let rounds = self.rounds.lock().unwrap_or_else(PoisonError::into_inner);
            looked = rounds.get(&me).map(window);
            looked.is_some()
        };
        let looked = if in_round {
            looked
        } else {
            self.boot.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(window)
        };
        let bound = looked.transpose()?;
        let started = Instant::now();
        let answer = call(bound);
        if let Some(bound) = bound
            && answer.as_ref().is_err_and(SymbolPropertiesRequestError::is_transient)
            && started.elapsed() >= bound
        {
            if in_round {
                if let Some(round) =
                    self.rounds.lock().unwrap_or_else(PoisonError::into_inner).get_mut(&me)
                {
                    round.missed.insert(route_key);
                }
            } else if let Some(boot) =
                self.boot.lock().unwrap_or_else(PoisonError::into_inner).as_mut()
            {
                boot.missed.insert(route_key);
            }
        }
        answer
    }

    /// Remember `session` as the open lease of the account `route_key` names (a later start of the
    /// same account replaces it).
    pub fn register(&self, route_key: AccountRef, session: TradeLease) {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(route_key, session.clone());
        // Only a lease that is up starts clean of a word about an older one: one whose link dropped since it opened
        // keeps the words its loss noted (the link thread notes them before the lease reads down, and again after).
        let mut lost = self.trade_links.lock().unwrap_or_else(PoisonError::into_inner);
        if session.link_state() == TradeLinkState::Up {
            lost.remove(&route_key);
        }
        drop(lost);
        // A remembered lookup failure was about the OLD link: the new lease asks afresh.
        self.failed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(key, _), _| *key != route_key);
    }

    /// Remember the grid a start of `route_key` stated for the `symbol` it mounted: the engine's own figures, known
    /// with no venue asked, so the door can judge an order on the mounted symbol ([`SymbolAdmitter::held_grid`]). A
    /// start that stated none leaves nothing held.
    pub fn note_own_grid(
        &self,
        route_key: AccountRef,
        symbol: &str,
        grid: Option<&vike_model::SymbolProperties>,
    ) {
        let mut own = self.own_grids.lock().unwrap_or_else(PoisonError::into_inner);
        match grid {
            Some(grid) => {
                own.insert(route_key, (symbol.to_string(), SymbolGrid::from_properties(grid)))
            }
            None => own.remove(&route_key),
        };
    }

    /// Remember the grids a start of `route_key` stated for its declared `legs`, in place of any an earlier start
    /// stated: what the grid follower holds each leg's row against (`grid_follow`), as [`Self::note_own_grid`] the
    /// mount's.
    pub fn note_leg_grids(
        &self,
        route_key: AccountRef,
        legs: &[(String, vike_model::SymbolProperties)],
    ) {
        let mut held = self.leg_grids.lock().unwrap_or_else(PoisonError::into_inner);
        held.retain(|(key, _), _| *key != route_key);
        for (leg, grid) in legs {
            held.insert((route_key, leg.clone()), SymbolGrid::from_properties(grid));
        }
    }

    /// **Forget the lease a REFUSED start registered** ([`Self::register`]): the start came up, the shared tail
    /// refused it, and its session was detached, so nothing may be asked of it and the currency it stated is
    /// void. Not [`Self::engine_stopped`]: no engine ever existed, so no symbol was admitted and no generation
    /// moves (the watcher's `start_with_cap` already moved it and put the cap answer back).
    pub fn forget_lease(&self, route_key: AccountRef) {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.own_grids.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.note_leg_grids(route_key, &[]);
        self.anchored.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.unconfirmed.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.unanchorable.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.forget_foreign_mount(route_key);
        self.set_balance_held(route_key, None);
        self.assumed_holds.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.set_venue_link_down(route_key, None);
        self.note_venue_path_up(route_key, false);
        self.set_trade_link_lost(route_key, None);
    }

    /// **Register the flag that lifts `route_key`'s balance hold** (`balance_gate::GateSpec::lift`): the engine was
    /// bound to an ASSUMED currency, so its venue cash is held back, and the first facts answer that states the
    /// engine's anchor as the VENUE's own word ([`Self::confirm_assumed_anchor`]) raises `lift` and ends the hold
    /// without restarting the account. Called by `VenueBackendGateway::start_adapter` after [`Self::anchor_currency`]
    /// (which forgets the previous start's), for an `Assumed` binding only.
    pub fn note_assumed_hold(&self, route_key: AccountRef, lift: Arc<AtomicBool>) {
        self.assumed_holds.lock().unwrap_or_else(PoisonError::into_inner).insert(route_key, lift);
    }

    /// **The venue has now NAMED the currency the engine only assumed**: a facts answer that carries the proof
    /// (`SymbolPropertiesWire::account_currency_stated`) for the very currency the account's ledger is anchored to raises the
    /// hold's lift flag ([`Self::note_assumed_hold`]). The anchor and the stated currency must be equal: an answer in
    /// ANOTHER currency lifts nothing (the ledger is mislabelled, and the symbol is refused in words below), and a
    /// stamp without the proof (the lane's own assumed USD stamps `USD` too) lifts nothing either.
    pub(super) fn confirm_assumed_anchor(
        &self,
        route_key: AccountRef,
        facts: &vike_gatewayhub_client::proto::SymbolPropertiesWire,
    ) {
        if !facts.account_currency_stated {
            return;
        }
        let Some(stated) = facts.account_currency.as_ref().map(|asset| asset.word().trim()) else {
            return;
        };
        let Some(lift) = self
            .assumed_holds
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&route_key)
            .cloned()
        else {
            return;
        };
        let anchored =
            self.anchored.lock().unwrap_or_else(PoisonError::into_inner).get(&route_key).cloned();
        if anchored.is_some_and(|anchor| vike_model::same_currency(&anchor, stated))
            && !lift.swap(true, Ordering::SeqCst)
        {
            tracing::info!(
                %route_key, venue = %route_key.venue, currency = %stated,
                "the venue named the account's currency ({stated}), the one the engine's ledger only assumed: \
                 its held balance is released at the next reconcile pass"
            );
        }
    }

    /// **Say that `route_key`'s venue path is down** (`Some`: the last report of the gatewayhub's status verb) or
    /// that it is not (`None`: it reports up, reports nothing, or the lease is gone). Shown as given by
    /// [`LinkHealth::venue_link_down`]. The operator's reading only: several writers share the entry (a stop, an old
    /// lease's worker at its end), so the core's trading status is told the edges ONE worker saw, by that worker.
    pub fn set_venue_link_down(&self, route_key: AccountRef, down: Option<VenueLinkDownWire>) {
        let mut links = self.venue_links.lock().unwrap_or_else(PoisonError::into_inner);
        match down {
            Some(down) => {
                links.insert(route_key, down);
            }
            None => {
                links.remove(&route_key);
            }
        }
    }

    /// [`Self::set_venue_link_down`] for the watch's own "no live adapter": a refusal that already said why keeps its words.
    pub fn note_no_adapter(&self, route_key: AccountRef, down: VenueLinkDownWire) {
        let mut links = self.venue_links.lock().unwrap_or_else(PoisonError::into_inner);
        if !links.get(&route_key).is_some_and(|said| said.no_adapter) {
            links.insert(route_key, down);
        }
    }

    /// **Say that the gatewayhub just said `route_key`'s venue path is up**, or (`false`) that nothing says so any more.
    pub fn note_venue_path_up(&self, route_key: AccountRef, up: bool) {
        let mut heard = self.venue_paths_up.lock().unwrap_or_else(PoisonError::into_inner);
        if up {
            heard.insert(route_key, Instant::now());
        } else {
            heard.remove(&route_key);
        }
    }

    /// **Say that `route_key`'s trade link was lost, and why** (`Some`: the link thread's `TradeLinkSignal::link_lost`, or
    /// the node's own reason, kept as the frame carries it with its twin: `crate::link_notes::framed`) or that it is back
    /// (`None`). A second word on one outage (the close that follows a loss) keeps the first instant.
    pub fn set_trade_link_lost(&self, route_key: AccountRef, why: Option<&NoteTradehubLink>) {
        let mut lost = self.trade_links.lock().unwrap_or_else(PoisonError::into_inner);
        match why {
            Some(why) => {
                let (words, says) = framed(why);
                lost.entry(route_key)
                    .and_modify(|loss| {
                        loss.words.clone_from(&words);
                        loss.says.clone_from(&says);
                    })
                    .or_insert_with(|| TradeLinkLoss { since: Instant::now(), words, says });
            }
            None => {
                lost.remove(&route_key);
            }
        }
    }

    /// **Say why `route_key`'s start was refused** (`Some`: the refusal's words, with the node's code beside its own) or
    /// that this start is a new one (`None`), so a cause outlives no later start. The words are kept as a frame carries
    /// them (`frame_words`), and a code whose words that cut or blanked is dropped: the twin always says the words.
    pub fn set_start_refusal(&self, route_key: AccountRef, why: Option<StartRefusal>) {
        let mut refusals = self.start_refusals.lock().unwrap_or_else(PoisonError::into_inner);
        match why {
            Some(StartRefusal { words, error }) => {
                let framed = frame_words(&words);
                let error = error.filter(|_| framed == words);
                refusals.insert(route_key, StartRefusal { words: framed, error });
            }
            None => {
                refusals.remove(&route_key);
            }
        }
    }

    /// Hand the registry the price feeds' dials, for the observe frame ([`LinkHealth::price_link_down`]).
    pub fn bind_price_links(&self, links: Arc<PriceLinks>) {
        let _ = self.price_links.set(links);
    }

    /// **Say what `route_key`'s balance gate holds back** (`balance_gate`): `Some(reason)` while the venue's cash is
    /// not handed to the engine, `None` once it is (or the engine is gone). The reason is the operator's words with
    /// their note's code, shown as given by [`AccountReadiness::balance_held`].
    pub fn set_balance_held(&self, route_key: AccountRef, reason: Option<&BalanceHoldReason>) {
        let mut held = self.held_balances.lock().unwrap_or_else(PoisonError::into_inner);
        match reason {
            Some(reason) => {
                held.insert(route_key, reason.clone());
            }
            None => {
                held.remove(&route_key);
            }
        }
    }

    /// Record the currency the venue stated for `route_key`'s account at its adapter's start (`None`: it stated
    /// none, or the daemon predates the field, and a symbol quoted in another currency is then refused). Called by
    /// `VenueBackendGateway::start_adapter` beside [`Self::register`], so a later start of the account replaces it.
    pub fn anchor_currency(&self, route_key: AccountRef, currency: Option<&str>) {
        self.unconfirmed.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.unanchorable.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        // A new start decides its own mount afresh ([`Self::note_foreign_mount`] follows when it books one).
        self.forget_foreign_mount(route_key);
        // A new start decides its own hold afresh (its gate writes it): a row of the engine it replaces is void.
        self.set_balance_held(route_key, None);
        self.assumed_holds.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        let mut anchored = self.anchored.lock().unwrap_or_else(PoisonError::into_inner);
        match currency.and_then(vike_model::currency_code) {
            Some(currency_value) => {
                anchored.insert(route_key, currency_value);
            }
            None => {
                anchored.remove(&route_key);
            }
        }
    }

    /// Say WHY `route_key`'s currency was not anchored (the engine's mount fence, `unanchorable_mount`): a call
    /// after [`Self::anchor_currency`]`(route_key, None)` of the same start.
    pub fn note_unanchorable_mount(&self, route_key: AccountRef, why: String) {
        self.unanchorable.lock().unwrap_or_else(PoisonError::into_inner).insert(route_key, why);
    }

    /// [`Self::anchor_currency`] for a currency the VENUE did not state: the one the journal's ledger was anchored to,
    /// used because the read missed at this start (`anchor_with_journal`). (The assumed USD default is NOT this: it
    /// is flagged and warned, and trades inside the conversion's own gates, `anchor_is_unconfirmed`.) Nothing
    /// confirms the journal's, so a symbol quoted
    /// in another currency is refused on it until the account is started again and its own start states one (that
    /// start's `anchor_currency` clears this): a rate would otherwise be booked in a currency nobody checked, and
    /// the owner may have re-pointed the account since the journal was written.
    pub fn anchor_unconfirmed(&self, route_key: AccountRef, currency: Option<&str>) {
        self.anchor_currency(route_key, currency);
        if currency.is_some_and(|c| !c.trim().is_empty()) {
            self.unconfirmed.lock().unwrap_or_else(PoisonError::into_inner).insert(route_key);
        }
    }

    /// Record the `(symbol, quote currency)` pairs the journal says `route_key`'s restored engine held quoted in
    /// another currency. Called by `VenueBackendGateway::start_adapter` from the boot hints. An empty list forgets the
    /// account's entry; a stop of the engine forgets it too ([`Self::engine_stopped`]).
    pub fn note_journaled_foreign(&self, route_key: AccountRef, symbols: &[(String, String)]) {
        let mut journaled = self.journaled.lock().unwrap_or_else(PoisonError::into_inner);
        if symbols.is_empty() {
            journaled.remove(&route_key);
        } else {
            journaled.insert(route_key, symbols.to_vec());
        }
    }

    /// Bind the answer to "does this account run with an account-wide exposure ceiling?" for the
    /// engines the BOOT built, from the policy row and the account rows it read. Unbound, no account
    /// counts as capped (a live account is then refused a new symbol). An account started later in the
    /// running node is answered by [`Self::engine_starting`], not by this.
    pub fn bind_exposure_cap(&self, armed: impl Fn(AccountRef) -> bool + Send + Sync + 'static) {
        let _ = self.exposure.set(Box::new(armed));
    }

    /// Bind the answer to "is this account a CASH account?" (decision 0338) for the engines the BOOT built, from the
    /// account rows it read ([`super::rows_state_cash`]). Unbound, no account is. An account started later in the
    /// running node is answered by [`Self::engine_cash_account`], not by this, as the ceiling is.
    pub fn bind_cash_accounts(&self, cash: impl Fn(AccountRef) -> bool + Send + Sync + 'static) {
        let _ = self.cash_accounts.set(Box::new(cash));
    }

    /// **The account's engine is about to be (re)built by a hot start, and `cash` is whether the rows it is built from
    /// make it a CASH account** (decision 0338): called beside [`Self::engine_starting`], so a symbol admitted into the
    /// new engine is judged by that engine's rows ([`Self::is_cash_account`]).
    pub fn engine_cash_account(&self, route_key: AccountRef, cash: bool) {
        self.engines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(route_key)
            .or_default()
            .cash = Some(cash);
    }

    /// Whether `route_key`'s running engine is a CASH account's (decision 0338): its hot start's word, else the boot's
    /// rows. Every symbol admitted into it is then booked `Cash` and a perpetual or a future is refused
    /// ([`Self::with_account_terms`]).
    pub(super) fn is_cash_account(&self, route_key: AccountRef) -> bool {
        let hot = self
            .engines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&route_key)
            .and_then(|state| state.cash);
        hot.unwrap_or_else(|| self.cash_accounts.get().is_some_and(|cash| cash(route_key)))
    }

    /// **The account watcher's word on the lane twins**, replacing the last: `real` are the route keys of
    /// operators' own accounts that spell a twin's label ([`AccountReadiness::real_account_under_twin_label`]), and
    /// `closing` the twins kept up only to be closed ([`AccountReadiness::lane_twin_closing_only`]). Called when
    /// either changed; the door reads both per command.
    pub fn set_lane_twin_flags(&self, real: &[AccountRef], closing: &[AccountRef]) {
        let mut flags = self.twin_flags.lock().unwrap_or_else(PoisonError::into_inner);
        flags.real = real.iter().copied().collect();
        flags.closing = closing.iter().copied().collect();
    }

    /// **The route keys of the lane twins the node DERIVED from the account rows and runs**, replacing the last
    /// ([`AccountReadiness::derived_lane_twin`]). The watcher's memory of what the rows derived while the engine ran:
    /// a `live` engine is the door's twin only when it is in here.
    pub fn set_derived_lane_twins(&self, derived: &[AccountRef]) {
        self.twin_flags.lock().unwrap_or_else(PoisonError::into_inner).derived =
            derived.iter().copied().collect();
    }

    /// **The accounts the rows configure, by venue, replacing the last** ([`AccountReadiness::configured_accounts`]), or
    /// why the rows could not be read, which the door answers by refusing a bare venue.
    pub fn set_configured_accounts(
        &self,
        configured: Result<HashMap<Venue, Vec<AccountRef>>, String>,
    ) {
        self.twin_flags.lock().unwrap_or_else(PoisonError::into_inner).configured =
            Some(configured);
    }

    /// **The account's engine is about to be (re)built by a hot start** (decision 0169), called BEFORE the
    /// start so the engine is never visible to the door under the previous engine's answer:
    /// `cap_armed` is whether the engine the start builds carries an account-wide ceiling, read from
    /// the rows the start will build it from ([`rows_arm_a_cap`]). The door's
    /// [`AccountReadiness::exposure_cap_armed`] answers this instead of the boot's rows, and the account's
    /// generation moves ([`Self::generation`]). Returns what the answer was, for
    /// [`Self::engine_start_refused`].
    pub fn engine_starting(&self, route_key: AccountRef, cap_armed: bool) -> Option<bool> {
        let mut engines = self.engines.lock().unwrap_or_else(PoisonError::into_inner);
        let state = engines.entry(route_key).or_default();
        state.generation += 1;
        state.stopped = false;
        state.cap.replace(cap_armed)
    }

    /// **The account's engine was just started (in the running node, or by the boot) and its venue balance has
    /// not landed** (decisions 0169 and 0246): its equity is the seed cash until the reconcile driver's first
    /// pass over its leg, so [`AccountReadiness::awaiting_balance`] answers `Some`, with the cell's reason, and the
    /// door refuses its opening orders until `synced` has landed. Called by the start BEFORE the engine joins the
    /// core (a hot start's hook) or before the driver takes the boot's legs. A later start of the same account
    /// replaces the entry.
    pub fn engine_awaiting_balance(
        &self,
        route_key: AccountRef,
        synced: &Arc<ReconcileFirstBalance>,
    ) {
        let mut engines = self.engines.lock().unwrap_or_else(PoisonError::into_inner);
        engines.entry(route_key).or_default().awaiting = Some((Arc::clone(synced), Instant::now()));
    }

    /// The start announced by [`Self::engine_starting`] built no engine: the cap answer goes back to
    /// `before` (the generation stays moved, which only ends work tied to the older one).
    pub fn engine_start_refused(&self, route_key: AccountRef, before: Option<bool>) {
        let mut engines = self.engines.lock().unwrap_or_else(PoisonError::into_inner);
        let state = engines.entry(route_key).or_default();
        state.cap = before;
        // The start built no engine: there is still none, whatever [`Self::engine_starting`] said.
        state.stopped = true;
    }

    /// The account's ENGINE GENERATION: moves at every hot start and stop of its engine. Work tied to an
    /// engine (the boot's retry of the symbols it missed) captures it and ends when it moves: the new
    /// engine's own start does its own admission, through the door's gates.
    pub fn generation(&self, route_key: AccountRef) -> u64 {
        self.engines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&route_key)
            .map_or(0, |state| state.generation)
    }

    /// **The account's engine was stopped** (decision 0169): the symbols this node admitted into it die
    /// with it (the next engine under the key starts with none). Forgetting them lets
    /// [`SymbolAdmitter::release`] and [`SymbolAdmitter::price`] treat a symbol the new engine asks for as
    /// not-yet-admitted again, and hands a symbol no other account of the venue admitted to the idle
    /// reaper, so its pump is not permanent.
    ///
    /// The generation moves, the door's ceiling answer becomes "none" (a stopped account takes no new
    /// symbol, and a live one is not read as capped on the strength of a dead engine) until the next
    /// start says otherwise, and the account's lease session is forgotten, so nothing is asked of a
    /// dead lease.
    pub fn engine_stopped(&self, route_key: AccountRef) {
        {
            let mut engines = self.engines.lock().unwrap_or_else(PoisonError::into_inner);
            let state = engines.entry(route_key).or_default();
            state.generation += 1;
            state.cap = Some(false);
            // A stopped account takes no order at all; the next start announces its own wait.
            state.awaiting = None;
            state.stopped = true;
        }
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        // Its combo legs go with it: the next engine under the key holds none, and its lease was told nothing.
        self.combo_legs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(rk, _), _| *rk != route_key);
        self.own_grids.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.note_leg_grids(route_key, &[]);
        let gone: Vec<String> = {
            let mut admitted = self.admitted.lock().unwrap_or_else(PoisonError::into_inner);
            let gone = admitted
                .iter()
                .filter(|(key, _)| *key == route_key)
                .map(|(_, symbol)| symbol.clone())
                .collect();
            admitted.retain(|(key, _)| *key != route_key);
            gone
        };
        self.anchored.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.unconfirmed.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.unanchorable.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.forget_foreign_mount(route_key);
        self.set_balance_held(route_key, None);
        self.assumed_holds.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.set_venue_link_down(route_key, None);
        self.note_venue_path_up(route_key, false);
        self.set_trade_link_lost(route_key, None);
        self.journaled.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        // A rate kept for the old engine's account is judged again by the next start (its currency, its ceiling).
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(key, _), (_, a)| *key != route_key || a.quote_rate.is_none());
        // The next engine under the key starts with no per-symbol margin rate, so no figure outlives this one.
        self.leverage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(key, _), _| *key != route_key);
        self.idle_admitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(key, _), _| *key != route_key);
        // A give-back asked of the old engine dies with it: the next engine under the key starts with no symbol.
        self.releasing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(key, _), _| *key != route_key);
        let venue = route_key.venue;
        for symbol in gone {
            if self.admitted_on_venue(venue, &symbol) {
                continue;
            }
            // Nobody admits it now: the pump (open, or closed by the admitted-pair reaper) is the idle reaper's.
            let pump = (venue, Symbol::new(&symbol));
            self.reaped.lock().unwrap_or_else(PoisonError::into_inner).remove(&pump);
            self.watched
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(pump)
                .or_insert_with(|| Sub::Idle(Instant::now()));
        }
        // The pump a lane twin WARMED is in no `admitted` set (its symbol is the engine's own, admitted by
        // nobody): hand it back too, unless another twin or an account's admission holds the symbol.
        let warmed_here: Vec<String> = self
            .warmed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(key, _)| *key == route_key)
            .map(|(_, symbol)| symbol.clone())
            .collect();
        for symbol in warmed_here {
            self.release_warmed(route_key, &symbol);
        }
        // …and the lane its OWN symbol was held on ([`Self::hold_price`]): a stopped engine is priced by nobody.
        let held_here: Vec<String> = self
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .filter(|(key, _)| *key == route_key)
            .map(|(_, symbol)| symbol.clone())
            .collect();
        for symbol in held_here {
            self.drop_hold(route_key, &symbol);
        }
    }

    /// **Restart `route_key`'s venue SESSION at the gatewayhub** (decision 0314, the operator's `trade account restart` of
    /// a running account), over the account's own open lease (`TradeLease::reconnect`): the gatewayhub answers, then tears
    /// the adapter down with nothing cancelled, ends the lease and begins a new epoch, and this lease's re-teaching worker
    /// (`reteach.rs`) starts the adapter again on what the store holds now, teaches the resting orders and reconciles at
    /// once. One round trip with no lock held; nothing here waits for the new session.
    ///
    /// `None` when this node holds no open lease for the account (it does not run here); otherwise the lease's answer:
    /// `Ok` once the gatewayhub has begun the restart, or the lease's words (a gatewayhub that does not advertise the
    /// restart, the daemon's refusal, the transport's).
    pub fn reconnect(&self, route_key: AccountRef) -> Option<Result<(), String>> {
        let session =
            self.sessions.lock().unwrap_or_else(PoisonError::into_inner).get(&route_key).cloned();
        session.map(|session| session.reconnect())
    }

    /// Whether the boot re-admission window is open ([`Self::begin_boot`]).
    pub(super) fn boot_open(&self) -> bool {
        self.boot.lock().unwrap_or_else(PoisonError::into_inner).is_some()
    }
}
