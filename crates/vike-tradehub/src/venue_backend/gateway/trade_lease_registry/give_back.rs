//! The give-back of an admitted symbol (decision 0205).

use super::*;

impl TradeLeaseRegistry {
    /// **One tick of the give-back settler**: finish the requests the door recorded ([`SymbolAdmitter::release_requested`])
    /// for which the published snapshot now shows the engine no longer lists the symbol, and drop the ones the engine
    /// refused. For each request:
    ///
    /// - **The engine's block is unknown** (it published nothing yet): kept, and given up after
    ///   [`RELEASE_RETRY_FOR`].
    /// - **The engine still lists the symbol**: kept for [`RELEASE_WAIT`] (the snapshot lags the core), then dropped:
    ///   the engine refused it (a position or an order in it, a declared leg), its note says why, and this node
    ///   forgets nothing.
    /// - **The engine let go**: [`Self::forget_admitted`] completes it, and a gatewayhub that did not answer leaves
    ///   the request to the next tick until [`RELEASE_RETRY_FOR`] has passed.
    ///
    /// A request stays IN the table through its slow part, so a re-admission of the symbol at any moment before the
    /// answer (`SymbolAdmitter::admitted` drops the entry) is seen after it: [`Self::forget_admitted`] then forgets
    /// nothing and tells the gatewayhub again, whichever of the forget and the admission's commit it took last.
    /// BLOCKING (the gatewayhub round trip runs with no lock held): run it on a thread of its own, the admitted-pair
    /// reaper's ([`Self::spawn_admitted_reaper`]).
    pub fn settle_releases(&self, holdings: &crate::readmit::ReadmitHoldings) {
        let pending: Vec<((AccountRef, String), Instant)> = self
            .releasing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(key, asked)| (key.clone(), *asked))
            .collect();
        for (key, asked) in pending {
            let (route_key, symbol) = (key.0, &key.1);
            let drop_request = |why: &str| {
                self.releasing.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
                tracing::info!(%route_key, %symbol, "give-back of an admitted symbol: {why}");
            };
            if !holdings.known.contains(&route_key) {
                if asked.elapsed() >= RELEASE_RETRY_FOR {
                    drop_request(
                        "the engine published nothing in all that time; the request is dropped",
                    );
                }
                continue;
            }
            if holdings.listed.contains(&key) {
                if asked.elapsed() >= RELEASE_WAIT {
                    drop_request(
                        "the engine still lists the symbol, so it refused the give-back (its note in the recent \
                         events says why); this node forgets nothing",
                    );
                }
                continue;
            }
            // A re-admission since the table was read has removed it, and then there is nothing to forget.
            if !self.releasing.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&key) {
                continue;
            }
            match self.forget_admitted(route_key, symbol) {
                Ok(true) => tracing::info!(
                    %route_key, %symbol,
                    "the engine gave an admitted symbol back: this node forgot its facts, its price lane and the \
                     gatewayhub's reconcile read, and the slot is free"
                ),
                Ok(false) => tracing::info!(
                    %route_key, %symbol,
                    "an admitted symbol was admitted again while it was being given back: this node keeps it and \
                     told the gatewayhub again"
                ),
                Err(why) if asked.elapsed() >= RELEASE_RETRY_FOR => {
                    self.releasing.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
                    tracing::warn!(
                        %route_key, %symbol,
                        "the engine gave an admitted symbol back, but the gatewayhub was not told ({why}) in \
                         {RELEASE_RETRY_FOR:?}: its reconcile client keeps reading it, and keeps its place in the list, \
                         until the account's engine stops"
                    );
                }
                Err(why) => {
                    tracing::debug!(%route_key, %symbol, "give-back not finished yet ({why}); asked again");
                }
            }
        }
    }

    /// **Forget everything this registry kept for an admitted symbol the engine GAVE BACK**, and tell the gatewayhub's
    /// reconcile client to stop reading it (`TradeLease::forget_symbol`): the symbol leaves the admitted set, the
    /// cached facts, the margin figure, the stamps of the admitted-pair reaper and the rate heal, and its price pump
    /// goes to the idle reaper unless another account admitted the symbol, a lane twin warmed it, an engine holds
    /// its lane or a strategy mount prices it. The twin of what [`Self::engine_stopped`] does for a whole account.
    ///
    /// `Err` only for a gatewayhub that did not answer in time (the caller asks again, and the request stays): nothing
    /// node-side is forgotten then, so the node's mirror of the daemon's list keeps claiming what the daemon may still
    /// read. A daemon that does not know the verb (an older gatewayhub) is not retried: its list keeps the symbol, the
    /// node's mirror too, and the rest is forgotten here.
    ///
    /// `Ok(false)`: the symbol was admitted again during the round trip (the request is gone from the table and the
    /// set holds it), so NOTHING is forgotten: the engine holds the symbol, and with the set emptied no later order
    /// would tell the daemon again and the idle reaper would close its pump. The daemon may have taken the forget after
    /// that admission's commit, so it is committed once more, and its FIFO ends on the admission. A request gone with
    /// the symbol out of the set is a stopped engine ([`Self::engine_stopped`] forgot both): nothing to tell.
    fn forget_admitted(&self, route_key: AccountRef, symbol: &str) -> Result<bool, String> {
        let session =
            self.sessions.lock().unwrap_or_else(PoisonError::into_inner).get(&route_key).cloned();
        let told = session.map(|session| {
            self.ask(route_key, |bound| match bound {
                Some(bound) => session.forget_symbol_within(symbol, bound),
                None => session.forget_symbol(symbol),
            })
        });
        let unanswered = match told {
            Some(Err(e)) if e.is_transient() => Some(e.text().to_string()),
            Some(Err(e)) => {
                let why = e.text();
                tracing::warn!(
                    %route_key, %symbol,
                    "the gatewayhub did not forget the symbol ({why}); its reconcile client keeps a place for it"
                );
                None
            }
            Some(Ok(())) | None => None,
        };
        let key = (route_key, symbol.to_string());
        // One guard across the request and the set: `SymbolAdmitter::admitted` drops the request BEFORE it inserts, so an
        // admission this reads past inserts after this removal, and stands.
        let readmitted = {
            let mut admitted = self.admitted.lock().unwrap_or_else(PoisonError::into_inner);
            let mut releasing = self.releasing.lock().unwrap_or_else(PoisonError::into_inner);
            if !releasing.contains_key(&key) {
                Some(admitted.contains(&key))
            } else {
                if let Some(why) = unanswered {
                    return Err(why);
                }
                releasing.remove(&key);
                admitted.remove(&key);
                None
            }
        };
        if let Some(holds) = readmitted {
            if holds && let Some(Err(why)) = self.commit_to_daemon(route_key, symbol) {
                tracing::warn!(
                    %route_key, %symbol,
                    "the gatewayhub was not told this symbol is admitted again ({why}); its reconcile client may \
                     not read it until the node's next start"
                );
            }
            return Ok(false);
        }
        self.answers.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
        self.leverage.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
        self.failed.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
        self.idle_admitted.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
        self.owed_backoff.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
        if let Some(rows) =
            self.journaled.lock().unwrap_or_else(PoisonError::into_inner).get_mut(&route_key)
        {
            rows.retain(|(s, _)| s != symbol);
        }
        // Nobody admits the pair now: its pump (open, or already given back by the admitted-pair reaper) is the
        // idle reaper's, exactly as a stopped engine's symbols are, and the reaper's mark for it goes.
        let venue = route_key.venue;
        if !self.admitted_on_venue(venue, symbol)
            && !self.mounted.get().is_some_and(|mounted| mounted(venue, symbol))
        {
            let pump = (venue, Symbol::new(symbol));
            self.reaped.lock().unwrap_or_else(PoisonError::into_inner).remove(&pump);
            self.watched
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(pump)
                .or_insert_with(|| Sub::Idle(Instant::now()));
        }
        Ok(true)
    }
}
