//! The control door's four source traits over this registry: [`SymbolAdmitter`], [`AccountReadiness`],
//! [`LinkHealth`] and [`VenueReads`].

use super::*;
use crate::link_notes::{NoteTradehubLink, framed};

impl SymbolAdmitter for TradeLeaseRegistry {
    fn price_source(&self, venue: Venue) -> Result<(), String> {
        self.watcher(venue).map(|_| ())
    }

    /// A name is resolved by ASKING THE FACTS over the lease: the gatewayhub resolves it (Gamma is a venue
    /// socket, and this node opens none) and answers the facts of the symbol it resolved to with that symbol's
    /// spelling (`SymbolPropertiesWire::symbol`). `Self::lookup` files the answer under the resolved symbol, so the
    /// planner's next ask for it (the admission) is a cache hit and costs no second round trip. A refusal is
    /// remembered like any other (30 s, under the typed text).
    fn resolve(&self, route_key: AccountRef, typed: &str) -> Result<String, String> {
        self.admission(route_key, typed)
            .map(|admission| admission.symbol)
            .map_err(|e| e.text().to_string())
    }

    fn admission(
        &self,
        route_key: AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        let key = (route_key, symbol.to_string());
        let cached = self
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            // An answer that carries a conversion rate is only as good as the rate ([`RATE_FRESH_FOR`]).
            .filter(|(at, a)| at.elapsed() < kept_for(a))
            .map(|(_, admission)| admission.clone());
        // A cached answer stands in for the daemon unless it is an ADMITTED symbol the daemon's reconcile client was not
        // told: after a gatewayhub restart (or a re-teaching it refused) nobody told
        // the new one, and the cache must not keep the request from reaching it.
        if let Some(admission) = cached
            && !self.daemon_missed(route_key, symbol)
        {
            // The kept answer may predate the last commit's figure, or the engine's start on a cash account.
            return self.with_account_terms(admission);
        }
        if let Some((at, why)) =
            self.failed.lock().unwrap_or_else(PoisonError::into_inner).get(&key)
            && at.elapsed() < NEGATIVE_TTL
        {
            return Err(why.clone());
        }
        let looked = self.lookup(route_key, symbol);
        let mut failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        match &looked {
            Ok(_) => {
                failed.remove(&key);
            }
            // Only a DEFINITIVE answer is remembered; a lost link, a timeout or a busy or restarting daemon
            // says nothing about the symbol, so the next order asks again.
            Err(e) if e.is_transient() => {
                failed.remove(&key);
            }
            Err(e) => {
                remember_refusal(&mut failed, key, e.clone());
            }
        }
        looked
    }

    /// The start's own figures for the mounted symbol, else a facts answer younger than [`FACTS_TTL`] (the rate an
    /// answer may carry ages faster, the grid does not). Two map reads: no lease is asked.
    fn held_grid(&self, route_key: AccountRef, symbol: &str) -> Option<SymbolGrid> {
        let own = self.own_grids.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, grid)) = own.get(&route_key).filter(|(mounted, _)| mounted == symbol) {
            return Some(grid.clone());
        }
        drop(own);
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(route_key, symbol.to_string()))
            .filter(|(at, _)| at.elapsed() < FACTS_TTL)
            .map(|(_, admission)| admission.grid.clone())
    }

    fn price(
        &self,
        route_key: AccountRef,
        symbol: &str,
        subscribe: bool,
    ) -> Result<Option<f64>, String> {
        let venue = route_key.venue;
        let watcher = self.watcher(venue)?;
        if subscribe {
            // A committing ask is activity: the snapshot does not show the order yet, so the reaper starts counting
            // the symbol's idleness again ([`Self::reap_idle_admitted`]).
            self.idle_admitted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&(route_key, symbol.to_string()));
            let key = (venue, Symbol::new(symbol));
            // An ADMITTED symbol is the engine's to bound; only the not-yet-admitted ones are counted
            // here, so a boot that subscribes the restored symbols after re-admitting them leaves no
            // entry behind.
            let counted = !self
                .admitted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&(route_key, symbol.to_string()));
            let first = if counted {
                match self.claim_pump(key)? {
                    Claim::Subscribe => true,
                    Claim::Held => false,
                    Claim::Closing => return Ok(None),
                }
            } else {
                true
            };
            if first {
                // The two RPCs run with NO lock held. A failure forgets the entry so the next ask
                // tries again; a second asker meanwhile reads the price and gets "none yet".
                let opened = self.lane_tick(route_key, symbol).and_then(|_| {
                    watcher.subscribe_ticks(symbol).map_err(|e| {
                        format!("cannot subscribe {venue}'s prices for `{symbol}`: {e}")
                    })
                });
                if counted {
                    let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
                    match &opened {
                        // Only the entry this ask opened: an `admitted` that removed it meanwhile
                        // made the pump the admitted symbol's, which this map no longer counts.
                        Ok(()) => {
                            if let Some(sub) = watched.get_mut(&key)
                                && *sub == Sub::Opening
                            {
                                *sub = Sub::Open;
                            }
                        }
                        Err(_) => {
                            watched.remove(&key);
                        }
                    }
                }
                opened?;
                // The pump is open (again): whatever the reaper closed of it is the engine's once more.
                self.reaped.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
            }
        }
        // A venue whose tap refuses a stream (ibkr: a delayed quote is not a mark) says so here.
        watcher.door_price(venue.word(), symbol)
    }

    fn price_made_ms(&self, venue: Venue, symbol: &str, px: f64) -> Option<i64> {
        self.watcher(venue).ok()?.door_price_made_ms(venue.word(), symbol, px)
    }

    fn top_of_book(&self, route_key: AccountRef, symbol: &str) -> Option<(f64, f64)> {
        self.watcher(route_key.venue).ok()?.door_top(route_key.venue.word(), symbol)
    }

    fn last_trade(&self, venue: Venue, symbol: &str) -> Option<f64> {
        self.watcher(venue).ok()?.last_trade(venue.word(), symbol)
    }

    /// A price alert's lanes: opened like a mount's, never counted as a paper book's price source.
    fn keep_bars(&self, wanted: &[SeriesKey]) {
        self.open_bar_lanes(wanted);
    }

    fn lane_verdict(&self, route_key: AccountRef, symbol: &str) -> Option<String> {
        let venue = route_key.venue;
        let since = self.watcher(venue).ok()?.gap_since(venue.word(), symbol)?;
        let down_s = vike_model::now_ms().saturating_sub(since).max(0) / 1_000;
        Some(format!(
            "its price stream is DOWN ({venue}'s stream for it has been in a gap for {down_s} s: the venue \
             refused the subscription or dropped the connection; the gatewayhub's log has the venue's words)"
        ))
    }

    fn admitted(&self, route_key: AccountRef, symbol: &str) {
        // The engine's OWN symbol, re-rated at the door ([`SymbolAdmitter::own_symbol_rate`]), is no admission: no
        // slot of the engine's sixteen, no price lane of this registry's, and the daemon's reconcile client
        // already reads the mounted symbol, so it is told nothing.
        if self.is_foreign_mount(route_key, symbol) {
            return;
        }
        // An admission of a symbol being given back is the newer word: whatever the engine did with the earlier
        // statement, the symbol is wanted again, and `settle_releases` must not forget it (decision 0205). BEFORE
        // the insert: `forget_admitted` reads this table and removes from the set under one guard, so an insert it
        // can undo is one whose removal here it has already seen.
        self.releasing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(route_key, symbol.to_string()));
        self.admitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((route_key, symbol.to_string()));
        // An admitted symbol is the ENGINE's to bound (`MAX_EXTRA_SYMBOLS` per account); this map
        // counts only the subscriptions of symbols that are not admitted (yet).
        self.watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(route_key.venue, Symbol::new(symbol)));
        // The admission is REAL now (`AdmitSymbol` was sent, at the door or at boot), so tell the
        // daemon: its reconcile client reads this symbol from the next pass on. Every lookup before
        // this was a probe and told it nothing, so a Preview or a refused order never takes one of
        // its sixteen slots. One request per admission, with no lock held, and none for a symbol the
        // daemon holds a confirmed leverage for already ([`Self::settled`]: the seconds-long commit is not
        // repeated at every facts refresh); a failure is a warning, and the symbol is then read only after
        // the next commit.
        if self.settled(route_key, symbol) {
            return;
        }
        if let Some(Err(why)) = self.commit_to_daemon(route_key, symbol) {
            tracing::warn!(
                %route_key, %symbol,
                "the gatewayhub was not told this symbol is admitted ({why}); its reconcile \
                 client will not read it until the next admission request succeeds"
            );
        }
    }

    fn tell_daemon(&self, route_key: AccountRef, symbol: &str) -> Result<(), String> {
        // Only the commit: the set entry and the pump bookkeeping were made by `admitted` when the
        // admission was sent, and a stopped engine's were pruned (the caller checked the generation).
        // A daemon that was told already took it: the retry that follows `admitted` in the same round does not
        // pay the commit twice.
        if self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&route_key)
            .is_some_and(|session| session.has_told(symbol))
        {
            return Ok(());
        }
        match self.commit_to_daemon(route_key, symbol) {
            Some(told) => told,
            None => Err(format!("`{route_key}` has no open trade lease to tell `{symbol}` over")),
        }
    }

    fn confirmed_leverage(&self, route_key: AccountRef, symbol: &str) -> Option<f64> {
        self.leverage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(route_key, symbol.to_string()))
            .copied()
    }

    /// Never waits and never refuses: the claim is a lock, and the lane (a lease look-up and a datahub
    /// subscribe) is opened on a thread of its own, as the boot's twin warm-up does.
    fn priced_by_mount(&self, venue: Venue, symbol: &str) -> bool {
        self.mounted.get().is_some_and(|mounted| mounted(venue, symbol))
    }

    fn demo_login(&self, venue: Venue) -> bool {
        self.demo_login_key(venue).is_some()
    }

    /// A boot mount on the pair ([`Self::bind_mounted`], [`Self::bind_boot_bars`]) or a bar lane the keeper opened or is
    /// opening for one since ([`Self::keep_bars`]). A lane only a price alert asked for does not count (its candles
    /// carry no quotes: `mount_bars`' doc).
    fn bar_series(&self, venue: Venue, symbol: &str) -> bool {
        let of_pair = |k: &SeriesKey| k.instrument.venue == venue && k.instrument.symbol == symbol;
        let for_a_mount = |key: &SeriesKey| {
            self.mount_bars.lock().unwrap_or_else(PoisonError::into_inner).contains(key)
        };
        self.mounted.get().is_some_and(|mounted| mounted(venue, symbol))
            || self.boot_bars.get().is_some_and(|series| series.iter().any(of_pair))
            || self.bars.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|(key, hold)| {
                of_pair(key) && matches!(hold, BarHold::Open | BarHold::Opening) && for_a_mount(key)
            })
    }

    fn hold_lane(&self, route_key: AccountRef, symbol: &str) {
        let Some((generation, after_refusal)) = self.claim_hold(route_key, symbol) else {
            return;
        };
        let Some(me) = self.me.get().and_then(std::sync::Weak::upgrade) else {
            // No keeper runs on this registry, so nothing could open the lane: the claim goes back.
            self.unclaim_hold(route_key, symbol);
            return;
        };
        let s = symbol.to_string();
        let spawned = std::thread::Builder::new().name("lane-hold".into()).spawn(move || {
            me.open_hold(route_key, &s, generation, after_refusal);
        });
        if let Err(e) = spawned {
            self.unclaim_hold(route_key, symbol);
            tracing::warn!(
                %route_key, %symbol,
                "could not start the thread that opens the price lane of the engine's own symbol ({e}); the \
                 lane keeper asks again at its next tick"
            );
        }
    }

    fn release_requested(&self, route_key: AccountRef, symbol: &str) {
        self.releasing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((route_key, symbol.to_string()), Instant::now());
    }

    fn release(&self, route_key: AccountRef, symbol: &str) {
        let venue = route_key.venue;
        let admitted = self
            .admitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&(route_key, symbol.to_string()));
        if admitted {
            return;
        }
        // The pump a RUNNING lane twin warmed is the twin's, whoever else asked for the symbol and was refused
        // (v0.1.80 review b: a second binance perp account's refused order on `BTCUSDT.P` left the shared pump
        // idle, and the reaper closed it under the twin). It goes idle when the twin stops
        // ([`Self::engine_stopped`]).
        // …and so is the pump an engine holds for its OWN symbol ([`Self::hold_price`]).
        if self.warmed_on_venue(venue, symbol) || self.held_on_venue(venue, symbol) {
            return;
        }
        // The pump stays open and keeps its place under [`MAX_WATCHED`] for [`IDLE_TTL`], so the
        // operator's retry finds it; [`Self::close_idle_pumps`] closes it after that (under an open venue
        // gap too: the close says `Live` for the symbol, so the core's link dead-man window closes with it).
        let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(sub) = watched.get_mut(&(venue, Symbol::new(symbol)))
            && *sub == Sub::Open
        {
            *sub = Sub::Idle(Instant::now());
        }
    }

    fn own_symbol_rate(
        &self,
        route_key: AccountRef,
        symbol: &str,
        engine: &VenueBlock,
    ) -> Option<SymbolAdmission> {
        let mount =
            self.mounts.lock().unwrap_or_else(PoisonError::into_inner).get(&route_key)?.clone();
        if mount.symbol != symbol {
            return None;
        }
        // The engine's own word on how old its rate for the mount's currency is, as published (the node's clock:
        // `rate_as_of_ms` is stamped with it). A fresh one is left alone; a missing, stale or aged one is re-read.
        let now_ms = vike_model::now_ms();
        let fresh_ms = i64::try_from(RATE_FRESH_FOR.as_millis()).unwrap_or(i64::MAX);
        let kept = engine
            .quote_rates
            .iter()
            .find(|row| &*row.currency == mount.currency.word())
            .is_some_and(|row| !row.stale && now_ms.saturating_sub(row.as_of_ms) < fresh_ms);
        if kept {
            return None;
        }
        match self.lookup(route_key, symbol) {
            Ok(fresh) if fresh.quote_currency == Some(mount.currency) => {
                // The timer's own next read is a whole period away from THIS read.
                self.mount_next
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(route_key, (Instant::now() + MOUNT_RATE_EVERY, 0));
                Some(fresh)
            }
            Ok(other) => {
                tracing::warn!(
                    %route_key, %symbol,
                    "the venue's facts for the engine's own symbol state {} and the mount is quoted in {}; the \
                     order is judged on the rate the engine has",
                    other.quote_currency.as_ref().map_or("no currency", vike_model::Asset::word),
                    mount.currency
                );
                None
            }
            Err(why) => {
                tracing::warn!(
                    %route_key, %symbol,
                    "could not re-read the conversion rate of the engine's own symbol at the door ({}); the order \
                     is judged on the rate the engine has (an opening one is denied `quote-rate-stale` once it is \
                     120 s old, a closing one never)",
                    why.text()
                );
                None
            }
        }
    }

    fn refresh(&self, route_key: AccountRef, symbol: &str) -> Option<SymbolAdmission> {
        let key = (route_key, symbol.to_string());
        if !self.admitted.lock().unwrap_or_else(PoisonError::into_inner).contains(&key) {
            return None;
        }
        let due = self
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .is_none_or(|(at, a)| at.elapsed() >= refresh_after(a));
        if !due {
            return None;
        }
        self.reread(route_key, symbol)
    }
}

impl AccountReadiness for TradeLeaseRegistry {
    fn exposure_cap_armed(&self, route_key: AccountRef) -> bool {
        let hot = self
            .engines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&route_key)
            .and_then(|state| state.cap);
        hot.unwrap_or_else(|| self.exposure.get().is_some_and(|armed| armed(route_key)))
    }

    fn awaiting_balance(&self, route_key: AccountRef) -> Option<BalanceWait> {
        let engines = self.engines.lock().unwrap_or_else(PoisonError::into_inner);
        let (cell, since) = engines.get(&route_key)?.awaiting.as_ref()?;
        (!cell.landed()).then(|| BalanceWait { since: since.elapsed(), why: cell.why() })
    }

    fn balance_held(&self) -> Vec<(AccountRef, BalanceHoldReason)> {
        let held = self.held_balances.lock().unwrap_or_else(PoisonError::into_inner);
        held.iter().map(|(route_key, reason)| (*route_key, reason.clone())).collect()
    }

    fn start_refusal(&self, route_key: AccountRef) -> Option<StartRefusal> {
        self.start_refusals.lock().unwrap_or_else(PoisonError::into_inner).get(&route_key).cloned()
    }

    fn generation(&self, route_key: AccountRef) -> u64 {
        TradeLeaseRegistry::generation(self, route_key)
    }

    fn real_account_under_twin_label(&self, route_key: AccountRef) -> bool {
        self.twin_flags.lock().unwrap_or_else(PoisonError::into_inner).real.contains(&route_key)
    }

    fn lane_twin_closing_only(&self, route_key: AccountRef) -> bool {
        self.twin_flags.lock().unwrap_or_else(PoisonError::into_inner).closing.contains(&route_key)
    }

    fn derived_lane_twin(&self, route_key: AccountRef) -> bool {
        self.twin_flags.lock().unwrap_or_else(PoisonError::into_inner).derived.contains(&route_key)
    }

    fn configured_accounts(&self, venue: Venue) -> Option<Result<Vec<AccountRef>, String>> {
        let flags = self.twin_flags.lock().unwrap_or_else(PoisonError::into_inner);
        flags.configured.as_ref().map(|configured| match configured {
            Ok(by_venue) => Ok(by_venue.get(&venue).cloned().unwrap_or_default()),
            Err(why) => Err(why.clone()),
        })
    }
}

impl LinkHealth for TradeLeaseRegistry {
    fn venue_link_down(&self) -> Vec<VenueLinkDownWire> {
        self.venue_links.lock().unwrap_or_else(PoisonError::into_inner).values().cloned().collect()
    }

    fn venue_path_up(&self) -> Vec<AccountNamed> {
        let heard = self.venue_paths_up.lock().unwrap_or_else(PoisonError::into_inner);
        let fresh = heard.iter().filter(|(_, at)| at.elapsed() <= VENUE_PATH_UP_FRESH);
        fresh.map(|(route_key, _)| AccountNamed::Known(*route_key)).collect()
    }

    fn price_dials_up(&self) -> Option<u32> {
        self.price_links.get().map(|links| links.up())
    }

    /// Whether a lease is up is the SESSION's state; the `trade_links` map only adds the words and the instant, so a
    /// late word about an old lease cannot list a new one. A lease this node is ending itself (a stop, a teardown) is
    /// no loss, unless the node said why the engine lost it ([`TradeLeaseRegistry::set_trade_link_lost`]).
    fn trade_link_down(&self) -> Vec<TradeLinkDownWire> {
        let sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        let noted = self.trade_links.lock().unwrap_or_else(PoisonError::into_inner);
        let mut down: Vec<TradeLinkDownWire> = sessions
            .iter()
            .filter_map(|(route_key, session)| {
                let closed = match session.link_state() {
                    TradeLinkState::Up => return None,
                    TradeLinkState::Down => false,
                    TradeLinkState::Closed => true,
                };
                let note = noted.get(route_key);
                let ending_it = session.is_stopping();
                if closed && ending_it && note.is_none() {
                    return None;
                }
                let said = note.map(|loss| (loss.words.clone(), loss.says.clone()));
                // The link's own words for a closed lease, as the frame carries them, with their twin.
                let closed_words = (!ending_it)
                    .then(|| session.closed_reason())
                    .flatten()
                    .map(|words| framed(&NoteTradehubLink::Said { words }));
                let (why, why_says) = closed_words.or(said).unwrap_or_default();
                // The twin alone crosses (protocol 6): words with none cross as the link's own.
                let why_says = why_says.or_else(|| {
                    (!why.is_empty())
                        .then(|| framed(&NoteTradehubLink::Said { words: why }).1)
                        .flatten()
                });
                Some(TradeLinkDownWire {
                    route_key: AccountNamed::Known(*route_key),
                    down_ms: note.map_or(0, |loss| {
                        u64::try_from(loss.since.elapsed().as_millis()).unwrap_or(u64::MAX)
                    }),
                    closed,
                    why_says,
                })
            })
            .collect();
        // In route-key order, as the words sort.
        down.sort_by_cached_key(|link| link.route_key.word());
        down
    }

    fn price_link_down(&self) -> Vec<PriceLinkDownWire> {
        self.price_links.get().map_or_else(Vec::new, |links| links.lost())
    }
}

impl VenueReads for TradeLeaseRegistry {
    /// The operator's READ over `route_key`'s open lease, one round trip with no lock held. Reads
    /// the registry only: it asks the daemon nothing about symbols, registers nothing, tells the daemon's
    /// reconcile client nothing and keeps nothing of the answer.
    fn venue_read(
        &self,
        route_key: AccountRef,
        kind: VenueReadKind,
    ) -> Result<VenueRead, vike_utility::errors::CarriedRefusal> {
        let session =
            self.sessions.lock().unwrap_or_else(PoisonError::into_inner).get(&route_key).cloned();
        let Some(session) = session else {
            return Err(format!(
                "{route_key}: this node holds no open trade lease for the account, so it is not \
                 running here and there is no path to its venue (`vike-trader trade health` says why \
                 an account is not running)"
            )
            .into());
        };
        session.venue_read(kind, VENUE_READ_BOUND)
    }

    /// The wire ids over `route_key`'s open lease, one paged ask with no lock held, at [`WIRE_IDS_BOUND`].
    fn wire_ids(
        &self,
        route_key: AccountRef,
        order_client_ids: &[OrderClientId],
    ) -> Result<Vec<(OrderClientId, String)>, String> {
        let session =
            self.sessions.lock().unwrap_or_else(PoisonError::into_inner).get(&route_key).cloned();
        let Some(session) = session else {
            return Err(format!(
                "{route_key}: this node holds no open trade lease for the account"
            ));
        };
        session.wire_pairs(order_client_ids, WIRE_IDS_BOUND).map_err(|e| e.text().to_string())
    }
}
