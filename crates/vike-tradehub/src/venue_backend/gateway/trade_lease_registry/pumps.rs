//! The price pump of a symbol the door asks about: the lane twin's warm-up, the claim of a place under
//! [`MAX_WATCHED`] and the idle reaper that closes a released symbol's pump after [`IDLE_TTL`].

use super::*;

impl TradeLeaseRegistry {
    /// Bind each venue's feed handle (after the feeds are wired, and again for a venue whose feed joins the running
    /// node later: `crate::late_feeds`, decision 0314). Until a venue's is bound, a price ask of it is answered `Err`:
    /// nothing can deliver one. A venue bound twice keeps the later handle.
    ///
    /// **Where a feed's venue word becomes a [`Venue`]**: the feed wiring keys its handles by the word, read here once
    /// (`Venue::from_word`, exact). A word this build does not know is bound to nothing and said at `warn`: no door
    /// verb can name it (the door reads the command's word the same way), so its asks are answered as before.
    pub fn bind_prices(&self, watchers: HashMap<String, StrategyLaneCexWatcher>) {
        let typed = watchers.into_iter().filter_map(|(word, watcher)| match Venue::from_word(&word) {
            Some(venue) => Some((venue, watcher)),
            None => {
                tracing::warn!(venue = %word, "a price feed under a venue word this build does not know is bound to nothing");
                None
            }
        });
        self.prices.lock().unwrap_or_else(PoisonError::into_inner).extend(typed);
    }

    /// **Open the price lane of `symbol` for `route_key` now, ahead of any order**: what the door's first
    /// opening order on the symbol would do ([`SymbolAdmitter::price`] with `subscribe`), done at the engine's
    /// start instead. A lane twin's own symbol is mounted on no strategy, so nothing else prices it, and the
    /// first order after a hot start used to pay the facts look-up, the datahub dial and the pump's first
    /// frame while the door held it. Idempotent (an open pump is left alone), best effort (a failure is said
    /// and the order's own ask still stands), and BLOCKING (a lease round trip and a datahub subscribe, no
    /// lock held): run it off the account watcher's thread. The pump it opened is handed back to the idle
    /// reaper when the twin's engine stops ([`Self::engine_stopped`]), unless another twin or an admission holds it.
    /// While the twin runs the pump is held: another account's refused order on the same symbol
    /// ([`SymbolAdmitter::release`]) cannot idle it ([`Self::warmed_on_venue`]).
    pub fn warm_price(&self, route_key: AccountRef, symbol: &str) {
        // The engine this warm is FOR: a stop (or a restart) during the seconds it takes ends it.
        let generation = self.generation(route_key);
        match SymbolAdmitter::price(self, route_key, symbol, true) {
            Ok(_) if !self.keep_warmed(route_key, symbol, generation) => tracing::info!(
                %route_key, %symbol,
                "the lane twin's engine stopped while its price lane was opening; the lane is handed \
                 back to the idle reaper"
            ),
            Ok(Some(_)) => tracing::info!(
                %route_key, %symbol,
                "the price lane of the lane twin's own symbol is open ahead of its first order"
            ),
            // No price yet, or the reaper was closing the pump and nothing was opened: the order's own ask
            // subscribes (again) and is held for the first price.
            Ok(None) => tracing::info!(
                %route_key, %symbol,
                "the price lane of the lane twin's own symbol was asked for ahead of its first order and \
                 has no price yet; the first order asks again and is held for it"
            ),
            Err(why) => tracing::warn!(
                %route_key, %symbol,
                "the price lane of the lane twin's own symbol could not be opened at its start ({why}); \
                 the first order on it asks again and is held for the first price"
            ),
        }
    }

    /// Remember that `route_key`'s twin warmed `symbol`'s pump, unless its engine stopped or restarted since
    /// `generation` (the stop already ran, and nothing would ever hand this pump back): then it is handed back
    /// here, and `false` is returned. The generation is checked under the lock [`Self::release_warmed`] takes,
    /// so a stop is either seen by this check or finds the entry this inserts.
    fn keep_warmed(&self, route_key: AccountRef, symbol: &str, generation: u64) -> bool {
        {
            let mut warmed = self.warmed.lock().unwrap_or_else(PoisonError::into_inner);
            if self.generation(route_key) == generation {
                warmed.insert((route_key, symbol.to_string()));
                // A release that ran before this entry (a sibling twin's stop) must not leave the lane to the reaper.
                if let Some(sub) = self
                    .watched
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_mut(&(route_key.venue, Symbol::new(symbol)))
                    && matches!(sub, Sub::Idle(_))
                {
                    *sub = Sub::Open;
                }
                return true;
            }
        }
        self.release_warmed(route_key, symbol);
        false
    }

    /// Whether a running lane twin of `venue` warmed `symbol`'s pump ([`Self::keep_warmed`]) and has not stopped.
    pub(super) fn warmed_on_venue(&self, venue: Venue, symbol: &str) -> bool {
        self.warmed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(key, s)| s == symbol && key.venue == venue)
    }

    /// Hand back the pump `route_key`'s twin warmed for `symbol`: forget the entry, and give an open pump nobody
    /// else holds (another twin that warmed it, an account that admitted the symbol) to the idle reaper.
    pub(super) fn release_warmed(&self, route_key: AccountRef, symbol: &str) {
        let venue = route_key.venue;
        let mut warmed = self.warmed.lock().unwrap_or_else(PoisonError::into_inner);
        warmed.remove(&(route_key, symbol.to_string()));
        let held_by_another = warmed.iter().any(|(other, s)| s == symbol && other.venue == venue);
        if held_by_another || self.admitted_on_venue(venue, symbol) {
            return;
        }
        if let Some(sub) = self
            .watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&(venue, Symbol::new(symbol)))
            && *sub == Sub::Open
        {
            *sub = Sub::Idle(Instant::now());
        }
    }

    /// The price watcher this node holds for `venue`, or the door's words for its absence.
    pub(super) fn watcher(&self, venue: Venue) -> Result<StrategyLaneCexWatcher, String> {
        self.prices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&venue)
            .cloned()
            .ok_or_else(|| format!("this node runs no price feed for {venue}"))
    }

    /// Shorten [`IDLE_TTL`] (once; for a test that must not wait half a minute).
    pub fn set_idle_ttl(&self, ttl: Duration) {
        let _ = self.idle_ttl.set(ttl);
    }

    /// How long the pump of a released symbol stays open ([`IDLE_TTL`] unless a test says otherwise).
    fn idle_ttl(&self) -> Duration {
        self.idle_ttl.get().copied().unwrap_or(IDLE_TTL)
    }

    /// Whether ANY account of `venue` admitted `symbol`: its pump is then the engine's and permanent,
    /// whichever account's refused order left a watched entry beside it.
    pub(super) fn admitted_on_venue(&self, venue: Venue, symbol: &str) -> bool {
        self.admitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(route_key, s)| s == symbol && route_key.venue == venue)
    }

    /// Take (or find) the place of `key`'s pump under [`MAX_WATCHED`]. A full set first gives its oldest
    /// idle pump up; `Err` only when every place is held by a pump someone is using.
    pub(super) fn claim_pump(&self, key: (Venue, Symbol)) -> Result<Claim, String> {
        for _ in 0..2 {
            {
                let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
                match watched.get(&key).copied() {
                    // Asked again: the pump is still open, the symbol is in use once more.
                    Some(Sub::Idle(_)) => {
                        watched.insert(key, Sub::Open);
                        return Ok(Claim::Held);
                    }
                    Some(Sub::Opening | Sub::Open) => return Ok(Claim::Held),
                    Some(Sub::Closing) => return Ok(Claim::Closing),
                    None if watched.len() < MAX_WATCHED => {
                        watched.insert(key, Sub::Opening);
                        return Ok(Claim::Subscribe);
                    }
                    None => {}
                }
            }
            if self.close_idle(Duration::ZERO, 1) == 0 {
                break;
            }
        }
        Err(format!(
            "this node already holds {MAX_WATCHED} price subscriptions for symbols it has not \
             admitted; retry once they clear"
        ))
    }

    /// Close the pumps of symbols the door let go of without admitting them and that have been idle for
    /// `older_than`, oldest first, at most `limit`. Returns how many places were freed. A symbol some
    /// account admitted meanwhile frees its place but keeps its pump. **A pump with a venue gap open is
    /// closed like any other, and its gap is ended with it** ([`crate::feeds::StrategyLaneCexWatcher::close_ticks`] says
    /// `Live` for the symbol, so the core's link dead-man window for it closes instead of tripping after its
    /// grace: a cancel and a HALT of the venue for a symbol no account admitted). It used to be kept
    /// while the gap stayed open, on every venue the dead-man arms, and a pair whose stream cannot connect
    /// held its place for ever. The datahub round trips run with no lock held.
    fn close_idle(&self, older_than: Duration, limit: usize) -> usize {
        let watchers = self.prices.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if watchers.is_empty() {
            return 0;
        }
        let picked: Vec<(Instant, (Venue, Symbol))> = {
            let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
            let mut idle: Vec<_> = watched
                .iter()
                .filter_map(|(key, sub)| match sub {
                    Sub::Idle(since) if since.elapsed() >= older_than => Some((*since, *key)),
                    _ => None,
                })
                .collect();
            // Oldest first; a tie in the order of the words, as the text keys sorted.
            idle.sort_by_key(|(since, (venue, symbol))| (*since, venue.word(), *symbol));
            idle.truncate(limit);
            for (_, key) in &idle {
                watched.insert(*key, Sub::Closing);
            }
            idle
        };
        let mut freed = 0;
        for (_, key) in picked {
            let (venue, symbol) = key;
            let watcher = watchers.get(&venue);
            let keep_pump =
                self.admitted_on_venue(venue, &symbol) || self.held_on_venue(venue, &symbol);
            // Read before the close, which ends the gap.
            let under_gap =
                !keep_pump && watcher.is_some_and(|w| w.gap_open(venue.word(), &symbol));
            let closed =
                !keep_pump && watcher.is_some_and(|w| w.close_ticks(venue.word(), &symbol));
            let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
            // Only the entry this call marked: `admitted` may have removed it meanwhile.
            if watched.get(&key) != Some(&Sub::Closing) {
                continue;
            }
            watched.remove(&key);
            freed += 1;
            if closed {
                tracing::info!(
                    %venue, %symbol, under_gap,
                    "closed the price subscription of a symbol that was never admitted{}",
                    if under_gap {
                        " (its venue gap was open: ended with it, so the link dead-man's window for it is closed)"
                    } else {
                        ""
                    }
                );
            }
        }
        freed
    }

    /// Close every pump that has been idle for [`IDLE_TTL`] ([`Self::close_idle`]).
    pub fn close_idle_pumps(&self) -> usize {
        self.close_idle(self.idle_ttl(), usize::MAX)
    }

    /// Start the thread that calls [`Self::close_idle_pumps`] every [`REAP_EVERY`] until the registry is
    /// dropped (it holds only a `Weak`).
    pub fn spawn_idle_reaper(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let spawned =
            std::thread::Builder::new().name("lease-facts-reaper".into()).spawn(move || {
                loop {
                    std::thread::sleep(REAP_EVERY);
                    let Some(facts) = weak.upgrade() else { return };
                    facts.close_idle_pumps();
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(
                "could not start the idle price-subscription reaper ({e}); idle pumps close only \
                 when a full set needs the place"
            );
        }
    }
}
