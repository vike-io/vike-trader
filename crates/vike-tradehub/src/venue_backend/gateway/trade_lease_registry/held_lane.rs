//! The held lane of an engine's OWN symbol (decision 0197; a labelled engine's too since 0198).

use super::*;
use vike_venues::venue_held_lane::{HeldLane, held_lane_for};

impl TradeLeaseRegistry {
    /// Whether `symbol`, the own symbol of `route_key`'s engine, may get a held lane at all: its venue's
    /// row is [`HeldLane::Held`] ([`held_lane_for`], whatever the engine's label), the engine has not stopped, and no
    /// strategy mount prices the symbol already. The engine may be the venue's default one or a labelled one (decision
    /// 0198: the quote the lane brings reaches the default engine's board, and a labelled engine is priced by the mark
    /// the tap is switched to hand the core, [`Self::sync_labelled_mark`]). Silent: each of these is a standing fact.
    fn may_hold(&self, route_key: AccountRef, symbol: &str) -> bool {
        !symbol.is_empty()
            && held_lane_for(route_key.venue) == HeldLane::Held
            && !self
                .engines
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&route_key)
                .is_some_and(|state| state.stopped)
            && !self.mounted.get().is_some_and(|mounted| mounted(route_key.venue, symbol))
    }

    /// Claim the opening of the held lane of `route_key`'s own `symbol`: `Some((generation, after_refusal))` when
    /// the caller must open it ([`Self::open_hold`]; the entry is now `Opening`), `None` when there is nothing to
    /// do: the engine may not hold a lane ([`Self::may_hold`]), the lane is open (this sighting is stamped, which
    /// is what keeps it past [`HOLD_GRACE`]), being opened, refused less than [`HOLD_RETRY_AFTER`] ago, or the
    /// reaper is closing that very pump (the keeper asks again at its next tick).
    pub(super) fn claim_hold(&self, route_key: AccountRef, symbol: &str) -> Option<(u64, bool)> {
        if !self.may_hold(route_key, symbol) {
            return None;
        }
        let key = (route_key, symbol.to_string());
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let after_refusal = match held.get(&key).copied() {
            Some(Hold::Open { .. }) => {
                held.insert(key, Hold::Open { seen: Instant::now() });
                return None;
            }
            Some(Hold::Opening { .. }) => return None,
            Some(Hold::Refused { at }) if at.elapsed() < HOLD_RETRY_AFTER => return None,
            Some(Hold::Refused { .. }) => true,
            None => false,
        };
        let generation = self.generation(route_key);
        held.insert(key.clone(), Hold::Opening { generation });
        // The reaper marks a pump `Closing` BEFORE it asks whether anyone holds it ([`Self::close_idle`]), and this
        // entry is in BEFORE the pump is looked at: one of the two sees the other, so a lane is never closed
        // under a hold that has just been claimed.
        let closing = self
            .watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(route_key.venue, Symbol::new(symbol)))
            .copied()
            == Some(Sub::Closing);
        if closing {
            held.remove(&key);
            return None;
        }
        Some((generation, after_refusal))
    }

    /// Take back a claim [`Self::claim_hold`] made and nothing opened.
    pub(super) fn unclaim_hold(&self, route_key: AccountRef, symbol: &str) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (route_key, symbol.to_string());
        if matches!(held.get(&key), Some(Hold::Opening { .. })) {
            held.remove(&key);
        }
    }

    /// Open the lane a [`Self::claim_hold`] claimed, and settle the entry: `Open`, or `Refused` with the reason
    /// said ONCE at `warn` (a retry that is refused again is `debug`). The facts look-up and the datahub subscribe
    /// run with no lock held, through the very calls the door and the twin's warm-up use (the same watcher, so
    /// the same venue ceilings: OANDA's stream cap, IG's lane cap, the strategy lane's key limits); a ceiling
    /// hit is a `Refused` entry and nothing else, never an order refused.
    pub(super) fn open_hold(
        &self,
        route_key: AccountRef,
        symbol: &str,
        generation: u64,
        after_refusal: bool,
    ) {
        let venue = route_key.venue;
        let opened = self.watcher(venue).and_then(|watcher| {
            self.lane_tick(route_key, symbol)?;
            watcher
                .subscribe_ticks(symbol)
                .map_err(|e| format!("cannot subscribe {venue}'s prices for `{symbol}`: {e}"))
        });
        let key = (route_key, symbol.to_string());
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let ours = matches!(held.get(&key), Some(Hold::Opening { generation: g }) if *g == generation)
            && self.generation(route_key) == generation;
        if !ours {
            // Released, or the engine stopped (or restarted) while the lane was opening: nobody keeps it now.
            drop(held);
            if opened.is_ok() {
                self.hand_back(venue, symbol);
            }
            return;
        }
        match opened {
            Ok(()) => {
                held.insert(key, Hold::Open { seen: Instant::now() });
                self.sync_labelled_mark(&held, venue, symbol);
                drop(held);
                tracing::info!(
                    %route_key, %symbol,
                    "keeping the price lane of the engine's own symbol open: the engine holds a position or an \
                     order in it (decision 0197)"
                );
            }
            Err(why) => {
                held.insert(key, Hold::Refused { at: Instant::now() });
                drop(held);
                if after_refusal {
                    tracing::debug!(%route_key, %symbol, "the engine's own symbol still has no price lane ({why})");
                } else if self.watcher(venue).is_err() {
                    // A standing fact, not a fault: this node runs no price feed for the venue (polymarket's
                    // prices come from a mount's market feed), so what the engine holds stays unpriced here.
                    tracing::info!(
                        %route_key, %symbol,
                        "no price lane for the engine's own symbol ({why}): what it holds there stays unpriced \
                         on this node"
                    );
                } else {
                    tracing::warn!(
                        %route_key, %symbol,
                        "the price lane of the engine's own symbol could not be kept open ({why}): what the engine \
                         holds there stays unpriced on this node, and no order is refused for it. Asked again \
                         about once a minute, said once"
                    );
                }
            }
        }
    }

    /// **Keep the price lane of `route_key`'s own `symbol` open while the engine holds a position or a live order
    /// in it** (decision 0197): the lease facts, the datahub subscribe, and the entry that makes the lane the
    /// engine's (not counted under [`MAX_WATCHED`], never closed by the reaper) until [`Self::keep_lanes`] or
    /// [`Self::engine_stopped`] hands it back. Idempotent (an open lane is left alone and its sighting stamped),
    /// best effort (a failure is said once and the keeper tries again), and BLOCKING: run it off the order's thread.
    /// The boot calls it for each restored hold, on a short-lived thread ([`crate::readmit::warm_twins`]).
    pub fn hold_price(&self, route_key: AccountRef, symbol: &str) {
        if let Some((generation, after_refusal)) = self.claim_hold(route_key, symbol) {
            self.open_hold(route_key, symbol, generation, after_refusal);
        }
    }

    /// Hand the held lane of `route_key`'s `symbol` back: forget the entry, and give the pump to the idle reaper
    /// unless something else holds it. Answers whether a lane was open (or opening) for it.
    pub(super) fn drop_hold(&self, route_key: AccountRef, symbol: &str) -> bool {
        let was = {
            let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            let was = held.remove(&(route_key, symbol.to_string()));
            self.sync_labelled_mark(&held, route_key.venue, symbol);
            was
        };
        let had_lane = matches!(was, Some(Hold::Open { .. } | Hold::Opening { .. }));
        if had_lane {
            self.hand_back(route_key.venue, symbol);
        }
        had_lane
    }

    /// Give the pump of `(venue, symbol)` to the idle reaper (`Idle` from now), unless an account admitted the
    /// symbol, a lane twin warmed it or another engine holds it. An entry the door already made is left as it is.
    fn hand_back(&self, venue: Venue, symbol: &str) {
        if self.admitted_on_venue(venue, symbol)
            || self.warmed_on_venue(venue, symbol)
            || self.held_on_venue(venue, symbol)
        {
            return;
        }
        self.watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry((venue, Symbol::new(symbol)))
            .or_insert_with(|| Sub::Idle(Instant::now()));
    }

    /// Whether ANY engine of `venue` holds the lane of `symbol` open (or is opening it): the pump is then the
    /// engine's, whichever account's refused order left a `watched` entry beside it.
    pub(super) fn held_on_venue(&self, venue: Venue, symbol: &str) -> bool {
        self.held.lock().unwrap_or_else(PoisonError::into_inner).iter().any(
            |((route_key, held_symbol), hold)| {
                held_symbol == symbol
                    && route_key.venue == venue
                    && matches!(hold, Hold::Open { .. } | Hold::Opening { .. })
            },
        )
    }

    /// **Switch the tap's mark for a LABELLED engine's own `symbol` to what `held` says right now** (decision 0198): on
    /// while a labelled engine of `venue` (a route key that is not the venue's default one) has the lane `Open`, off
    /// otherwise. The core hands a venue's quote, trade and book to the venue's default engine only, so a labelled
    /// engine's own symbol is priced in its engine by a MARK (`PriceTap::set_labelled_mark`), the lane twin's way;
    /// the lane itself is the one subscription every holder shares. Called with the `held` guard in hand at every
    /// change of an entry, so two engines changing at once cannot leave the switch at a stale answer. A venue this
    /// node runs no price feed for has nothing to switch.
    fn sync_labelled_mark(
        &self,
        held: &HashMap<(AccountRef, String), Hold>,
        venue: Venue,
        symbol: &str,
    ) {
        let Ok(watcher) = self.watcher(venue) else { return };
        let wanted = held.iter().any(|((route_key, held_symbol), hold)| {
            held_symbol == symbol
                && !route_key.is_default()
                && route_key.venue == venue
                && matches!(hold, Hold::Open { .. })
        });
        watcher.set_labelled_mark(venue.word(), symbol, wanted);
    }

    /// **One tick of the lane keeper**: hold the lane of every `(route key, venue, symbol)` in `wanted` (the engines
    /// the published snapshot shows holding a position or a live order in their own symbol,
    /// [`crate::readmit::own_symbol_holds`]), and hand back the lanes of the ones that are not in it any more
    /// ([`HOLD_GRACE`] after they were last wanted; a lane that was refused is forgotten at once, so the next
    /// holding says it afresh). Nothing blocks: a lane is opened on a thread of its own.
    pub fn keep_lanes(&self, wanted: &[crate::readmit::ReadmitTarget]) {
        for target in wanted {
            SymbolAdmitter::hold_lane(self, target.route_key, &target.symbol);
        }
        let due: Vec<(AccountRef, String)> = self
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|((route_key, symbol), hold)| {
                let wanted_still =
                    wanted.iter().any(|t| t.route_key == *route_key && t.symbol == *symbol);
                !wanted_still
                    && match hold {
                        Hold::Open { seen } => seen.elapsed() >= HOLD_GRACE,
                        Hold::Refused { .. } => true,
                        Hold::Opening { .. } => false,
                    }
            })
            .map(|(key, _)| key.clone())
            .collect();
        for (route_key, symbol) in due {
            if self.drop_hold(route_key, &symbol) {
                tracing::info!(
                    %route_key, %symbol,
                    "the engine's own symbol is not held any more (it holds nothing there, or it is a paper account \
                     whose market has closed): its price lane goes back to the idle reaper (decision 0197)"
                );
            }
        }
    }

    /// Start the thread that calls [`Self::keep_lanes`] every `every` until the registry is dropped (it holds only a
    /// `Weak`): `wanted` reads the published engines. It also gives [`SymbolAdmitter::hold_lane`] the handle it opens
    /// lanes with. The ticks keep a fixed rate and wait out the boot window, as [`Self::spawn_rate_refresher`]'s do.
    pub fn spawn_lane_keeper(
        self: &Arc<Self>,
        every: Duration,
        wanted: impl Fn() -> Vec<crate::readmit::ReadmitTarget> + Send + 'static,
    ) {
        let _ = self.me.set(Arc::downgrade(self));
        let weak = Arc::downgrade(self);
        let spawned =
            std::thread::Builder::new().name("lease-facts-lanes".into()).spawn(move || {
                std::thread::sleep(every);
                loop {
                    let Some(facts) = weak.upgrade() else { return };
                    if facts.boot_open() {
                        drop(facts);
                        std::thread::sleep(BOOT_RECHECK);
                        continue;
                    }
                    let began = Instant::now();
                    facts.keep_lanes(&wanted());
                    drop(facts);
                    std::thread::sleep(every.saturating_sub(began.elapsed()));
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(
                "could not start the price-lane keeper ({e}); an engine's own symbol is priced only by a \
                 strategy mount, or by the order that asked for it"
            );
        }
    }
}
