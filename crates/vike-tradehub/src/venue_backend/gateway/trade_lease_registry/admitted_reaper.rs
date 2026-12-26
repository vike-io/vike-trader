//! The admitted-pair reaper (A39): the price pump of an ADMITTED symbol nobody holds anything in goes back after
//! [`ADMITTED_IDLE_GRACE`], and opens again as soon as an engine holds something in it.

use super::*;

impl TradeLeaseRegistry {
    /// Shorten [`ADMITTED_IDLE_GRACE`] (once; for a test that must not wait five minutes).
    pub fn set_admitted_idle_grace(&self, grace: Duration) {
        let _ = self.admitted_idle_grace.set(grace);
    }

    fn admitted_idle_grace(&self) -> Duration {
        self.admitted_idle_grace.get().copied().unwrap_or(ADMITTED_IDLE_GRACE)
    }

    /// **One tick of the admitted-pair reaper** (A39): give back the price pump of an ADMITTED symbol of a venue whose
    /// credentialed row reaps one (`vike_gatewayhub_client::credentialed_limits::reaps_idle_admitted`: fxcm, dukascopy,
    /// ibkr, each with its cap's reason) once every account that admitted it has shown `holdings` with no position and
    /// no live order in it for [`ADMITTED_IDLE_GRACE`], and open it again as soon as one holds something in it.
    ///
    /// - **Unknown is not idle.** An account `holdings` has no block for (an engine that has published nothing yet)
    ///   is skipped and its count of idleness forgotten.
    /// - **The count restarts at an order.** A committing ask at the door ([`SymbolAdmitter::price`]) clears the symbol's
    ///   idle stamp, because the snapshot does not show the order yet.
    /// - **Nothing else is closed under anyone.** A pump a lane twin warmed, an engine's held own-symbol lane or a
    ///   strategy mount prices stays. A pump under an open venue gap goes like any other, and its gap is ended with
    ///   it (A55). Several accounts admitting one symbol share one pump: it goes only when ALL of them are idle.
    /// - **The engine keeps the symbol.** The admission, the engine's slot and the daemon's reconcile reads are
    ///   untouched (giving the slot back is the operator's `unadmit-symbol`, decision 0205, and
    ///   [`Self::settle_releases`] forgets the pair's tables then, this reaper's stamps among them); only the price
    ///   lane goes. The next order on the pair opens it
    ///   through the door's own ask and is held for the first price, or refused `has no price on this node yet`
    ///   once, as a pair never admitted is.
    ///
    /// BLOCKING (the datahub round trips run with no lock held): run it on a thread of its own
    /// ([`Self::spawn_admitted_reaper`]).
    pub fn reap_idle_admitted(&self, holdings: &crate::readmit::ReadmitHoldings) {
        let now = Instant::now();
        let grace = self.admitted_idle_grace();
        let mut groups: HashMap<(Venue, Symbol), Vec<AccountRef>> = HashMap::new();
        for (route_key, symbol) in
            self.admitted.lock().unwrap_or_else(PoisonError::into_inner).iter()
        {
            let venue = route_key.venue;
            if holdings.known.contains(route_key)
                && vike_gatewayhub_client::credentialed_limits::reaps_idle_admitted(venue.word())
                    .is_some()
            {
                groups.entry((venue, Symbol::new(symbol))).or_default().push(*route_key);
            }
        }
        let (mut to_close, mut to_reopen) = (Vec::new(), Vec::new());
        {
            let mut idle = self.idle_admitted.lock().unwrap_or_else(PoisonError::into_inner);
            // A pair no account admits any more (or one whose engine has gone quiet in the snapshot) has no count.
            idle.retain(|(route_key, symbol), _| {
                groups
                    .get(&(route_key.venue, Symbol::new(symbol)))
                    .is_some_and(|route_keys| route_keys.contains(route_key))
            });
            let reaped = self.reaped.lock().unwrap_or_else(PoisonError::into_inner);
            for (&pump, route_keys) in &groups {
                let symbol = pump.1;
                let holds = |route_key: &AccountRef| {
                    holdings.held.iter().any(|t| t.route_key == *route_key && symbol == t.symbol)
                };
                let holder = route_keys.iter().find(|route_key| holds(route_key));
                let mut all_past_grace = true;
                for route_key in route_keys {
                    let key = (*route_key, symbol.to_string());
                    if holds(route_key) {
                        idle.remove(&key);
                    } else {
                        let since = *idle.entry(key).or_insert(now);
                        all_past_grace &= now.saturating_duration_since(since) >= grace;
                    }
                }
                match (holder, reaped.get(&pump)) {
                    // The engine holds something in a pair whose pump was given back: open it again (a failed try
                    // waits out `HOLD_RETRY_AFTER`).
                    (Some(holder), Some(tried))
                        if tried.is_none_or(|at| at.elapsed() >= HOLD_RETRY_AFTER) =>
                    {
                        to_reopen.push((*holder, symbol));
                    }
                    // Every admitter idle for the grace and the pump still open.
                    (None, None) if all_past_grace => to_close.push(pump),
                    _ => {}
                }
            }
        }
        for (venue, symbol) in to_close {
            self.close_admitted_pump(venue, &symbol);
        }
        for (route_key, symbol) in to_reopen {
            self.reopen_admitted_pump(route_key, &symbol);
        }
    }

    /// Give the pump of the admitted `(venue, symbol)` back (blocking), unless something else holds it.
    fn close_admitted_pump(&self, venue: Venue, symbol: &str) {
        if self.warmed_on_venue(venue, symbol)
            || self.held_on_venue(venue, symbol)
            || self.mounted.get().is_some_and(|mounted| mounted(venue, symbol))
        {
            return;
        }
        let Ok(watcher) = self.watcher(venue) else { return };
        // A pump under an open venue gap is closed like any other: the close ends the gap (A55,
        // `StrategyLaneCexWatcher::close_ticks`), so the core's link dead-man window for the symbol closes with it.
        // Marked BEFORE the pump goes, so a door ask that lands in between (and re-subscribes) clears the mark.
        let pump = (venue, Symbol::new(symbol));
        self.reaped.lock().unwrap_or_else(PoisonError::into_inner).insert(pump, None);
        if watcher.close_ticks(venue.word(), symbol) {
            tracing::info!(
                %venue, %symbol,
                "no account holds a position or an order in this admitted symbol any more: its price pump goes \
                 back (the admission stays; the next order opens it again)"
            );
        } else {
            self.reaped.lock().unwrap_or_else(PoisonError::into_inner).remove(&pump);
        }
    }

    /// Open the pump of the admitted `(venue, symbol)` again because `route_key`'s engine holds something in it
    /// (blocking): the door's own ask, whose success clears the reaped mark. A failure is said once and retried
    /// after [`HOLD_RETRY_AFTER`].
    fn reopen_admitted_pump(&self, route_key: AccountRef, symbol: &str) {
        match SymbolAdmitter::price(self, route_key, symbol, true) {
            Ok(_) => tracing::info!(
                %route_key, %symbol,
                "the engine holds something in an admitted symbol whose price pump had gone back: the pump is open again"
            ),
            Err(why) => {
                let pump = (route_key.venue, Symbol::new(symbol));
                let mut reaped = self.reaped.lock().unwrap_or_else(PoisonError::into_inner);
                let first = reaped.get(&pump).is_some_and(Option::is_none);
                reaped.insert(pump, Some(Instant::now()));
                drop(reaped);
                if first {
                    tracing::warn!(
                        %route_key, %symbol,
                        "the engine holds something in an admitted symbol whose price pump had gone back, and it \
                         could not be opened again ({why}); what it holds there stays unpriced until it can. \
                         Asked again about once a minute, said once"
                    );
                } else {
                    tracing::debug!(%route_key, %symbol, "the admitted symbol still has no price pump ({why})");
                }
            }
        }
    }

    /// Start the thread that calls [`Self::reap_idle_admitted`] every `every` until the registry is dropped (it holds
    /// only a `Weak`): `holdings` reads the published engines, and answers `None` while there is no snapshot to
    /// read (nothing is reaped then). The ticks keep a fixed rate and wait out the boot window, as
    /// [`Self::spawn_lane_keeper`]'s do.
    pub fn spawn_admitted_reaper(
        self: &Arc<Self>,
        every: Duration,
        holdings: impl Fn() -> Option<crate::readmit::ReadmitHoldings> + Send + 'static,
    ) {
        let weak = Arc::downgrade(self);
        let spawned =
            std::thread::Builder::new().name("lease-facts-admitted".into()).spawn(move || {
                std::thread::sleep(every);
                loop {
                    let Some(facts) = weak.upgrade() else { return };
                    if facts.boot_open() {
                        drop(facts);
                        std::thread::sleep(BOOT_RECHECK);
                        continue;
                    }
                    let began = Instant::now();
                    if let Some(holdings) = holdings() {
                        // First the symbols the engine gave back (decision 0205), so the reaper below never
                        // counts idleness for a pair nobody admits any more.
                        facts.settle_releases(&holdings);
                        // ...and the combo legs: an owed commit asked again, a leg nothing needs forgotten.
                        facts.settle_combo_legs(&holdings);
                        facts.reap_idle_admitted(&holdings);
                    }
                    drop(facts);
                    std::thread::sleep(every.saturating_sub(began.elapsed()));
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(
                "could not start the admitted-pair reaper ({e}); the price pumps of admitted symbols stay open \
                 until their engine stops"
            );
        }
    }
}
