//! The lease that answers for an engine with none of its own: the keyless facts look-up, a venue's DEMO login, the
//! tick a lane subscribes on, and the PAPER engines priced and sized through the demo login.

use super::*;
use vike_venues::venue_paper_unit::unit_stated_over_demo_login;

impl TradeLeaseRegistry {
    /// **State each PAPER engine's own epic's contract size, read over the venue's DEMO login** (the owner's ruling
    /// of 2026-11-16, [`unit_stated_over_demo_login`]). For the newest `paper` block of each route key on such a
    /// venue, with a symbol, not yet stated to its engine ([`Self::generation`]: a restarted engine is stated
    /// again), while a `demo` account of the venue holds a lease here, the symbol's facts are asked over THAT lease
    /// ([`Self::admission`]: the gatewayhub answers an ig epic from its kept market details, one IG read the first
    /// time and none after; the paper account never logs in and sends the venue nothing), and their contract value
    /// goes to `send` as the journaled `Command::AdmitSymbol` of the paper engine's mounted symbol: the engine books
    /// by it and tells its book (`vike_execution::Engine::admit_symbol`'s mounted arm), which then takes the epic's
    /// orders and fills them on the venue's bid and ask.
    ///
    /// Nothing is sent with no demo login: the book refuses every order of the epic in the owner's words (`no
    /// price: no demo login for ig`), and THIS is where that is said, at `error`, once (the paper start runs before
    /// any statement can exist, so it says nothing of it). Nor for an epic the facts refuse or whose money is not the
    /// paper book's one ledger currency (it would book another money at par): said at `warn` once per reason. Each is
    /// asked again next tick.
    ///
    /// **While the venue's market is closed at `now_ms` nothing is asked** (`vike_venues::session::paper_waits_for_open`:
    /// the demo login itself does not log in before the open, so its absence is no fault): the account's wait is said ONCE
    /// at `info`, with the open, and for [`PAPER_UNITS_OPEN_GRACE`] after the open a missing demo login is still that
    /// login coming up and is said nothing of; the first tick that finds it states the size, with no restart.
    /// Returns how many were sent.
    pub fn state_paper_units(
        &self,
        blocks: &[VenueBlock],
        now_ms: i64,
        send: &mut dyn FnMut(Command),
    ) -> usize {
        let mut sent = 0;
        for (i, block) in blocks.iter().enumerate() {
            if block.tier != Some(vike_model::AccountTier::Paper)
                || block.symbol.is_empty()
                || !unit_stated_over_demo_login(block.route_key.venue)
                || blocks[i + 1..].iter().any(|newer| newer.route_key == block.route_key)
            {
                continue;
            }
            let key = (block.route_key, block.symbol.clone());
            let generation = self.generation(block.route_key);
            let tried =
                self.paper_units.lock().unwrap_or_else(PoisonError::into_inner).get(&key).cloned();
            if tried.as_ref().is_some_and(|t| t.generation == generation && t.failed.is_none()) {
                continue;
            }
            let waits =
                |at: i64| vike_venues::session::paper_waits_for_open(block.tier, block.venue, at);
            let closed = waits(now_ms);
            // An epic's contract size is the same over any demo account of the venue: the lowest route key, stable.
            let demo = if closed.is_some() {
                None
            } else {
                self.demo_lease_key(
                    Some(CredentialedStreamLogin::AnyDemoSession),
                    block.route_key.venue,
                )
            };
            // The open has just come and the demo login the clock held back is still logging in: still the wait.
            let grace_ms = i64::try_from(PAPER_UNITS_OPEN_GRACE.as_millis()).unwrap_or(i64::MAX);
            let waiting = match (closed, &demo) {
                (None, None) => waits(now_ms.saturating_sub(grace_ms)),
                _ => closed,
            };
            if let Some(open) = waiting {
                let why =
                    crate::server::symbol_admission::paper_market_closed(block.venue.word(), open);
                if tried.and_then(|t| t.failed).as_ref() != Some(&why) {
                    tracing::info!(
                        route_key = %block.route_key, symbol = %block.symbol,
                        "{}: waits for the open: {why}. One unit of `{}` is read over a {} demo login, which logs in \
                         at the open, and is stated then with no restart",
                        block.route_key.word().replacen('#', "/", 1), block.symbol, block.venue
                    );
                }
                self.paper_units
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(key, PaperUnitTry { generation, failed: Some(why) });
                continue;
            }
            let Some(demo) = demo else {
                // No demo login: every order of the epic is refused, said ONCE, HERE, where it is known (the paper
                // START cannot know it: `unit_stated_over_demo_login`); asked again next tick.
                let venue = block.venue.word();
                let why = format!(
                    "{}: one unit of `{}` is read over a running {venue} demo login, and \
                     no {venue} demo account runs here, so its paper book refuses every \
                     order of it rather than book a guessed unit. Arm one \
                     (`account.active = 1` on its `demo` row)",
                    crate::server::symbol_admission::no_demo_login(venue),
                    block.symbol
                );
                if tried.and_then(|t| t.failed).as_ref() != Some(&why) {
                    tracing::error!(route_key = %block.route_key, symbol = %block.symbol, "{why}");
                }
                self.paper_units
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(key, PaperUnitTry { generation, failed: Some(why) });
                continue;
            };
            let ledger = vike_model::DEFAULT_CURRENCY;
            let read = self
                .admission(demo, &block.symbol)
                .map_err(|e| e.text().to_string())
                .and_then(|facts| {
                    // No currency named: the symbol is quoted in the demo account's own money.
                    let money = facts.quote_currency.map(|c| c.word().to_string()).or_else(|| {
                        self.anchored.lock().unwrap_or_else(PoisonError::into_inner).get(&demo).cloned()
                    });
                    match money {
                        Some(money) if money == ledger => Ok(facts.contract_value.unwrap_or_default()),
                        other => Err(format!(
                            "the demo login states it is quoted in {}, and a paper book is one {ledger} ledger \
                             with no rate",
                            other.as_deref().unwrap_or("no currency")
                        )),
                    }
                });
            let mut kept = self.paper_units.lock().unwrap_or_else(PoisonError::into_inner);
            match read {
                Ok(value) => {
                    kept.insert(key, PaperUnitTry { generation, failed: None });
                    drop(kept);
                    send(Command::AdmitSymbol(Box::new(SymbolAdmission {
                        route_key: block.route_key,
                        symbol: block.symbol.clone(),
                        grid: SymbolGrid::default(),
                        contract_value: Some(value),
                        initial_mark: None,
                        initial_mark_ms: None,
                        quote_currency: None,
                        quote_rate: None,
                        rate_as_of_ms: None,
                        initial_margin_requirement: None,
                        release: false,
                        margin_mode: None,
                    })));
                    sent += 1;
                }
                Err(why) => {
                    if tried.and_then(|t| t.failed).as_ref() != Some(&why) {
                        tracing::warn!(
                            route_key = %block.route_key, symbol = %block.symbol, demo = %demo,
                            "{}: the paper account's `{}` takes no contract size from the demo login `{demo}` \
                             ({why}); its orders stay refused, and it is asked again",
                            block.venue, block.symbol
                        );
                    }
                    kept.insert(key, PaperUnitTry { generation, failed: Some(why) });
                }
            }
        }
        sent
    }

    /// Start the thread that calls [`Self::state_paper_units`] over the blocks `blocks` reads (the published
    /// snapshot's), on the wall clock, every `every` ([`MOUNT_RATE_TICK`]) until the registry is dropped (it holds
    /// only a `Weak`), waiting out the boot window like the mount rater ([`Self::spawn_mount_rater`]).
    pub fn spawn_paper_unit_stater(
        self: &Arc<Self>,
        every: Duration,
        blocks: impl Fn() -> Vec<VenueBlock> + Send + 'static,
        mut send: impl FnMut(Command) + Send + 'static,
    ) {
        let weak = Arc::downgrade(self);
        let spawned =
            std::thread::Builder::new().name("lease-facts-paper-units".into()).spawn(move || {
                loop {
                    let Some(facts) = weak.upgrade() else { return };
                    if facts.boot_open() {
                        drop(facts);
                        std::thread::sleep(BOOT_RECHECK);
                        continue;
                    }
                    facts.state_paper_units(&blocks(), vike_model::now_ms(), &mut send);
                    drop(facts);
                    std::thread::sleep(every);
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(
                "could not start the paper contract-size stater ({e}); a paper ig account's orders stay refused \
                 (`no price: no demo login for ig`)"
            );
        }
    }

    /// **Bind the keyless facts look-up** (once, by the root): an account with NO trade lease whose route key the
    /// look-up answers for (a `paper` one: it never logs in) is admitted on the facts the datahub states for the
    /// symbol (`vike_datahub_client::strat::symbol_facts`: the store's recorded row, else the venue's public catalog
    /// row, decision 0285's amendment of 2026-11-16). Unbound, or `None` for the route key, such an account's look-up
    /// is the no-lease refusal, as ever.
    pub fn bind_keyless_facts(
        &self,
        keyless: impl Fn(
            AccountRef,
            &str,
        )
            -> Option<Result<vike_model::SymbolProperties, (FailureOutcome, String)>>
        + Send
        + Sync
        + 'static,
    ) {
        let _ = self.keyless.set(Box::new(keyless));
    }

    /// The admission of `symbol` on the keyless look-up's `facts` ([`Self::bind_keyless_facts`]): their grid, no rate
    /// (a paper ledger books the symbol in its own money), cached like a lease's answer. The datahub's answer refusing
    /// it is refused in its words and remembered like any refusal ([`NEGATIVE_TTL`]), so a flood of orders is not a
    /// flood of reads; a link that carried no answer (a datahub restarting) says nothing about the symbol, so it is
    /// `Unavailable` and never remembered: the next order asks again.
    pub(super) fn keyless_admission(
        &self,
        facts: Result<vike_model::SymbolProperties, (FailureOutcome, String)>,
        route_key: AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        let facts = facts.map_err(|(outcome, why)| {
            let why = format!(
                "`{symbol}` on {} cannot be admitted for this paper account, which holds no trade lease: {why}",
                route_key.venue
            );
            match outcome {
                FailureOutcome::Refused => SymbolPropertiesRequestError::Refused(why),
                _ => SymbolPropertiesRequestError::Unavailable(why),
            }
        })?;
        let admission = SymbolAdmission {
            route_key,
            symbol: symbol.to_string(),
            grid: SymbolGrid::from_properties(&facts),
            contract_value: None,
            initial_mark: None,
            initial_mark_ms: None,
            quote_currency: None,
            quote_rate: None,
            rate_as_of_ms: None,
            initial_margin_requirement: None,
            release: false,
            margin_mode: None,
        };
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((route_key, symbol.to_string()), (Instant::now(), admission.clone()));
        Ok(admission)
    }

    /// **The route key of the running `demo` lease that is `venue`'s DEMO LOGIN**: the session the gatewayhub serves the
    /// venue's quotes off for a paper account (`crate::feeds::paper_quotes_through_demo`; the owner's ruling of
    /// 2026-11-16), picked by whose login the stream rides ([`pick_demo_login`]). `None`: that account does not run here
    /// (a stopped engine's lease is forgotten, [`Self::engine_stopped`]).
    pub(super) fn demo_login_key(&self, venue: Venue) -> Option<AccountRef> {
        self.demo_lease_key(crate::feeds::paper_price_login(venue.word()), venue)
    }

    /// The ONE search of the open leases for `venue`'s running `demo` lease, by the `login` rule ([`pick_demo_login`]):
    /// [`Self::demo_login_key`] (a paper account's quotes, the stream's own rule) and [`Self::state_paper_units`] (an
    /// epic's contract size, any demo lease of the venue) both ask it.
    fn demo_lease_key(
        &self,
        login: Option<CredentialedStreamLogin>,
        venue: Venue,
    ) -> Option<AccountRef> {
        let sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let leases =
            sessions.iter().map(|(route_key, session)| (*route_key, session.account().tier));
        pick_demo_login(login, venue, leases)
    }

    /// **The tick size `route_key`'s engine states for `symbol`, the gate a price lane of it opens behind**: the symbol
    /// facts of the lease that answers for it ([`Self::lease_key`]: its own, or a demo login's for a `paper` engine of a
    /// venue priced through one or whose paper units come from one, ig). An account with NO lease at all (a `paper` engine of every other venue: it never logs in) reads the
    /// venue's KEPT instrument list row instead, so it is priced from its venue's live quote like every other account
    /// (the owner, 2026-11-16: "the same for ALL"); a symbol the list does not carry is the lease's refusal, but on ig
    /// ([`unit_stated_over_demo_login`]) it is the refusal that names the missing demo login. The lane subscribes no
    /// tick: a pump's book stands on the symbol's grid at the gatewayhub (G4-b), so only the refusal is used.
    pub(super) fn lane_tick(&self, route_key: AccountRef, symbol: &str) -> Result<f64, String> {
        let venue = route_key.venue;
        let key = self.lease_key(route_key);
        let leased =
            self.sessions.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&key);
        if !leased && let Some(tick) = kept_tick(venue, symbol) {
            return Ok(tick);
        }
        // ig's tick is read over a demo login only: the datahub's keyless facts would only say no public catalog exists.
        if !leased && unit_stated_over_demo_login(venue) {
            return Err(format!(
                "no {venue} demo login is running, so {} has no tick for `{symbol}`: {venue} publishes none publicly \
                 and its kept list states none. Arm a {venue} demo account (`account.active = 1` on its `demo` row)",
                route_key.word().replacen('#', "/", 1)
            ));
        }
        self.admission(key, symbol)
            .map_err(|e| e.text().to_string())?
            .grid
            .tick_size
            .ok_or_else(|| format!("{venue} publishes no tick size for `{symbol}`"))
    }

    /// The route key whose lease answers a facts look for `route_key`'s symbol: its own, or, for an account with no
    /// lease of its own on a venue whose paper prices come through the demo login (a `paper` engine there), the demo
    /// login's ([`Self::demo_login_key`]), and on a venue whose paper units come from the demo login
    /// ([`unit_stated_over_demo_login`]: ig, whose kept list states no grid and whose facts no public catalog answers),
    /// the demo lease [`Self::state_paper_units`] reads them over. The paper account itself never logs in and sends the
    /// venue nothing.
    fn lease_key(&self, route_key: AccountRef) -> AccountRef {
        let venue = route_key.venue;
        let own =
            self.sessions.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&route_key);
        let demo = if own {
            None
        } else if crate::feeds::paper_quotes_through_demo(venue.word()) {
            self.demo_login_key(venue)
        } else if unit_stated_over_demo_login(venue) {
            self.demo_lease_key(Some(CredentialedStreamLogin::AnyDemoSession), venue)
        } else {
            None
        };
        demo.unwrap_or(route_key)
    }

    /// **Price and fill the PAPER engines of the venues priced through their demo login** (the owner's ruling of
    /// 2026-11-16; `engines` is [`crate::readmit::paper_quote_engines`], handed by the lane keeper each tick): the tap
    /// folds each one's own symbol's quotes into its book's bars ([`StrategyLaneCexWatcher::set_paper_bars`], switched
    /// to exactly these pairs), and an engine whose venue has NO running demo login is said on every frame as
    /// [`crate::server::symbol_admission::no_demo_login`] (`trade health`'s engine row reads it), and the statement
    /// goes when a demo login runs or the engine leaves. While the venue's market is closed at `now_ms`
    /// (`vike_venues::session::paper_waits_for_open`: its demo login does not log in before the open) the statement is
    /// the wait for the open instead ([`crate::server::symbol_admission::paper_market_closed`]). Idempotent.
    pub fn sync_paper_quotes(&self, engines: &[crate::readmit::ReadmitTarget], now_ms: i64) {
        let wanted: HashSet<(Venue, Symbol)> =
            engines.iter().map(|t| (t.route_key.venue, Symbol::new(&t.symbol))).collect();
        let waits = |t: &crate::readmit::ReadmitTarget| {
            vike_venues::session::paper_waits_for_open(
                Some(vike_model::AccountTier::Paper),
                t.route_key.venue,
                now_ms,
            )
        };
        let unpriced: HashSet<AccountRef> = engines
            .iter()
            .filter(|t| waits(t).is_some() || self.demo_login_key(t.route_key.venue).is_none())
            .map(|t| t.route_key)
            .collect();
        let mut folded = self.paper_bars.lock().unwrap_or_else(PoisonError::into_inner);
        for &(venue, symbol) in folded.difference(&wanted) {
            if let Ok(watcher) = self.watcher(venue) {
                watcher.set_paper_bars(venue.word(), &symbol, false);
            }
        }
        for &(venue, symbol) in wanted.difference(&folded) {
            if let Ok(watcher) = self.watcher(venue) {
                watcher.set_paper_bars(venue.word(), &symbol, true);
            }
        }
        *folded = wanted;
        drop(folded);
        let mut said = self.paper_unpriced.lock().unwrap_or_else(PoisonError::into_inner);
        for route_key in said.difference(&unpriced) {
            self.set_venue_link_down(*route_key, None);
        }
        for target in engines.iter().filter(|t| unpriced.contains(&t.route_key)) {
            let venue = target.route_key.venue.word();
            let (why, effect) = match waits(target) {
                Some(open) => (
                    crate::server::symbol_admission::paper_market_closed(venue, open),
                    "this paper account's orders are refused until the open".to_string(),
                ),
                None => (
                    crate::server::symbol_admission::no_demo_login(venue),
                    format!(
                        "this paper account's orders are refused: {}",
                        crate::server::symbol_admission::paper::demo_login_needed(venue)
                    ),
                ),
            };
            self.set_venue_link_down(
                target.route_key,
                Some(VenueLinkDownWire {
                    route_key: target.route_key.into(),
                    failed_restarts: 0,
                    retry_in_ms: 0,
                    no_adapter: false,
                    // shortcut: these are `symbol_admission`'s shared paper sentences, not typed yet, so they cross as
                    // the link's words (`NoteTradehubLink::Said`). Give them a catalog when the door's paper refusals
                    // get theirs.
                    why_says: crate::link_notes::framed(
                        &crate::link_notes::NoteTradehubLink::Said { words: why },
                    )
                    .1,
                    effect_says: crate::link_notes::framed(
                        &crate::link_notes::NoteTradehubLink::Said { words: effect },
                    )
                    .1,
                }),
            );
        }
        *said = unpriced;
    }
}
