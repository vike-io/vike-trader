//! The conversion rate of an admitted foreign-quoted symbol (decision 0183): the per-venue rate timer
//! ([`TradeLeaseRegistry::spawn_rate_refresher`]), the heal of the journaled symbols no answer rated yet, and the
//! held positions whose rate nothing refreshes ([`TradeLeaseRegistry::unrefreshed_held`]).

use super::*;

impl TradeLeaseRegistry {
    /// Bind the answer to "how old is the engine's standing rate for this currency of this account?", from the
    /// core's published snapshot (once, by the root). Unbound, the timer cannot say a rate is not being refreshed
    /// ([`Self::unrefreshed_held`] answers nothing).
    pub fn bind_rate_rows(
        &self,
        rows: impl Fn(AccountRef, &str) -> Option<i64> + Send + Sync + 'static,
    ) {
        let _ = self.rate_rows.set(Box::new(rows));
    }

    /// The admitted symbols this registry last priced with a conversion rate, as `(route key, symbol)`: the
    /// ones the rate timer keeps fresh. **Least recently read first** (a failed read is rewound to look older
    /// still, `reread`), ties broken by name: when the venue's own budget runs out part-way down the list (IG
    /// answers 12 lookups a minute per account), the symbols that go without are the ones that were read last
    /// time, so the budget rotates and no symbol is the one that always loses (an alphabetical order made the
    /// last name lose every tick, and its rate went stale: opening orders denied).
    pub fn rated_symbols(&self) -> Vec<(AccountRef, String)> {
        let admitted = self.admitted.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let mut rated: Vec<(Instant, (AccountRef, String))> = self
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(key, (_, a))| a.quote_rate.is_some() && admitted.contains(*key))
            .map(|(key, (at, _))| (*at, key.clone()))
            .collect();
        rated.sort();
        rated.into_iter().map(|(_, key)| key).collect()
    }

    /// **One tick of the rate timer, run whole and joined** (decision 0183, phase 1): for every admitted symbol this
    /// registry holds a rate for that `held` says the account still has something in (the production closure asks
    /// for a non-zero position; a resting order alone does not count), read the
    /// venue's rate again and hand the fresh admission to `send`, which puts it on the core's lane. Returns how
    /// many were sent. A symbol that is not held is left alone (the order path re-reads its rate before the next
    /// order is judged); one whose re-read failed keeps the rate the engine has and is tried again at the next
    /// tick, soon ([`RATE_RETRY_AFTER`]). Nothing here is the door: no price is asked and the daemon is not told
    /// anything, the symbol is already admitted.
    ///
    /// ⚠ **This is the synchronous form, for a caller that wants the whole pass finished** (the tests): the running
    /// node's timer ([`Self::spawn_rate_refresher`]) does not join ticks. It shares this tick's two halves,
    /// [`Self::rate_shares`] (what each venue has to read) and [`Self::refresh_venue`] (the read), and hands the
    /// shares to long-lived per-venue workers instead of scoped threads, so one slow venue can no longer delay
    /// the NEXT tick of every venue (A53).
    ///
    /// **Each venue's symbols are read on a thread of their own**: a slow venue (an IBKR gateway that takes seconds
    /// per quiet pair) delays its own symbols only, never another venue's (oanda's rates must land inside the
    /// engine's 120 s window whatever ibkr is doing). What a venue's thread read is handed to `send`, on the
    /// calling thread, THE MOMENT THAT THREAD FINISHES, not when the slowest one has: a venue's rates reach the
    /// engine as soon as they are read, in the order the venues finish. A thread the OS refuses to start is not
    /// a dead timer: that venue's share runs on the calling thread instead, and the threads that did start still
    /// run beside it. All the threads are joined before the tick ends.
    ///
    /// Two more duties, both for a venue that has such a symbol and no one else: the symbols the journal says the
    /// restored engine held in another currency, that are held and have no rated answer (the boot's
    /// re-admission missed them and its retry gave up) are re-admitted by the boot's own retry round
    /// ([`crate::readmit::retry_round_quiet`]), so a restored position is not valued at its restored rate for as
    /// long as it is held: at most ONE such symbol per venue per tick (each try asks the venue's gateway, and for
    /// ibkr its data lane, rationed by the hour), a failed one waits 1, 2, 4, 8 and then 15 minutes
    /// before its next try ([`OwedBackoff`]), and the failure is said once, at `error`, when it first fails, and
    /// the heal once, at `info`; and BEFORE the pass, every held foreign-quoted position whose rate is older than
    /// [`RATE_UNREFRESHED_AFTER`] is named at `warn` with its age ([`Self::unrefreshed_held`]) - the previous
    /// tick's failure, since the engine has folded what the previous tick sent by now.
    pub fn refresh_held_rates(
        &self,
        held: &(dyn Fn(AccountRef, &str) -> bool + Sync),
        send: &mut dyn FnMut(Command),
    ) -> usize {
        let venues = self.rate_shares(held);
        let mut sent = 0;
        std::thread::scope(|scope| {
            // ONE channel for the whole tick: a venue's thread puts what it read on it when it is done, and this
            // thread sends it on at once.
            let (done, finished) = std::sync::mpsc::channel::<Vec<Command>>();
            let mut threads = Vec::new();
            let mut inline = Vec::new();
            for (venue, (rated, owed)) in &venues {
                let done = done.clone();
                let started = std::thread::Builder::new()
                    .name(format!("lease-facts-rates:{venue}"))
                    .spawn_scoped(scope, move || {
                        let _ = done.send(self.refresh_venue(rated, owed, held));
                    });
                match started {
                    Ok(thread) => threads.push(thread),
                    Err(e) => {
                        tracing::warn!(
                            %venue,
                            "could not start the conversion-rate thread of {venue} ({e}); this tick reads its \
                             share on the timer's own thread"
                        );
                        inline.push((rated, owed));
                    }
                }
            }
            drop(done);
            for (rated, owed) in inline {
                for command in self.refresh_venue(rated, owed, held) {
                    send(command);
                    sent += 1;
                }
            }
            // Ends when every venue's thread has put its share on the channel or died without one.
            while let Ok(batch) = finished.recv() {
                for command in batch {
                    send(command);
                    sent += 1;
                }
            }
            // A venue's thread that panicked is joined here (an unjoined one would panic the scope): its symbols
            // keep the rate the engine has, and the next tick tries again.
            for thread in threads {
                if thread.join().is_err() {
                    tracing::error!(
                        "a conversion-rate thread panicked; its symbols keep the rate they have"
                    );
                }
            }
        });
        sent
    }

    /// **What one tick of the rate timer has to do, by venue**: every venue's rated symbols and journaled symbols
    /// nothing has rated yet ([`VenueShare`]). The part of a tick that is the same however it is run, whole and
    /// joined ([`Self::refresh_held_rates`]) or handed to the venues' long-lived workers
    /// ([`Self::spawn_rate_refresher`]): it first names, at `warn`, the held foreign-quoted positions whose rate is
    /// not being refreshed ([`Self::say_unrefreshed`]) and forgets the backoff of a symbol no longer owed.
    fn rate_shares(
        &self,
        held: &(dyn Fn(AccountRef, &str) -> bool + Sync),
    ) -> HashMap<Venue, VenueShare> {
        self.say_unrefreshed(held);
        let rated = self.rated_symbols();
        let owed = self.owed_symbols(&rated);
        // A symbol that is no longer owed (rated by an order, its engine stopped) leaves no state behind.
        self.owed_backoff
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|pair, _| owed.contains(pair));
        let mut venues: HashMap<Venue, VenueShare> = HashMap::new();
        for pair in rated {
            venues.entry(pair.0.venue).or_default().0.push(pair);
        }
        for pair in owed {
            venues.entry(pair.0.venue).or_default().1.push(pair);
        }
        venues
    }

    /// One venue's share of a tick (every pair's route key is of that venue): the fresh admissions of its held
    /// rated symbols, and the heal of its held journaled symbols nothing has rated yet. Returns the commands to
    /// send.
    pub(super) fn refresh_venue(
        &self,
        rated: &[(AccountRef, String)],
        owed: &[(AccountRef, String)],
        held: &(dyn Fn(AccountRef, &str) -> bool + Sync),
    ) -> Vec<Command> {
        let mut out = Vec::new();
        for &(route_key, ref symbol) in rated {
            if held(route_key, symbol)
                && let Some(fresh) = self.reread(route_key, symbol)
            {
                out.push(Command::AdmitSymbol(Box::new(fresh)));
            }
        }
        // At most ONE owed symbol is tried per venue per tick, and none before its backoff has run: each try asks
        // the venue's gateway (for ibkr, a dial of its data lane, rationed by the hour), so every owed symbol every
        // minute would drain the lane and refuse every new symbol until the hour rolled.
        let mut tried = false;
        for &(route_key, ref symbol) in owed {
            if tried || !held(route_key, symbol) || !self.owed_due(route_key, symbol) {
                continue;
            }
            tried = true;
            let missed = crate::readmit::ReadmitMiss {
                target: crate::readmit::ReadmitTarget {
                    route_key,
                    symbol: symbol.clone(),
                    flat: false,
                },
                told: false,
                generation: self.generation(route_key),
            };
            let (still, why) = crate::readmit::retry_round_quiet(&[missed], self, |c| out.push(c));
            self.owed_tried(route_key, symbol, still.is_empty(), why.as_deref());
        }
        out
    }

    /// Whether the rate timer may try the owed `symbol` of `route_key` now (it never failed, or its backoff ran).
    fn owed_due(&self, route_key: AccountRef, symbol: &str) -> bool {
        self.owed_backoff
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(route_key, symbol.to_string()))
            .is_none_or(|state| state.due(Instant::now()))
    }

    /// Record the outcome of the timer's try of an owed symbol, and say it ONCE per change of state: the first
    /// failure at `error` (with the reason), the heal at `info`; the tries between are silent (`debug`), so a
    /// symbol that stays unhealable costs one line, not one a minute.
    fn owed_tried(&self, route_key: AccountRef, symbol: &str, healed: bool, why: Option<&str>) {
        let key = (route_key, symbol.to_string());
        let mut states = self.owed_backoff.lock().unwrap_or_else(PoisonError::into_inner);
        if healed {
            let was = states.remove(&key);
            drop(states);
            tracing::info!(
                %route_key, %symbol,
                "the rate timer re-admitted a restored foreign-quoted position the boot had missed{}; \
                 its conversion rate is fresh again",
                was.map_or(String::new(), |w| format!(" (after {} failed tries)", w.fails))
            );
            return;
        }
        let first = self.owed_retry_first.get().copied().unwrap_or(OWED_RETRY_FIRST);
        let state = OwedBackoff::failed(states.remove(&key), Instant::now(), first);
        let fails = state.fails;
        states.insert(key, state);
        drop(states);
        if fails == 1 {
            tracing::error!(
                %route_key, %symbol,
                "the rate timer could not re-admit a restored foreign-quoted position the boot had missed ({}): its \
                 conversion rate stays the restored one. It tries again after {} s, doubling up to {} min, one try \
                 per tick, and says nothing more until it heals",
                why.unwrap_or("no reason given"),
                first.as_secs(),
                (first * OWED_RETRY_CAP_FACTOR).as_secs() / 60
            );
        } else {
            tracing::debug!(%route_key, %symbol, fails, "the owed symbol is still not re-admitted");
        }
    }

    /// Shorten [`OWED_RETRY_FIRST`] (once; for a test that must not wait a minute).
    pub fn set_owed_retry_first(&self, first: Duration) {
        let _ = self.owed_retry_first.set(first);
    }

    /// The journaled foreign-quoted symbols no answer has rated yet (`rated` is [`Self::rated_symbols`]), as
    /// `(route key, symbol)`, sorted.
    pub(super) fn owed_symbols(&self, rated: &[(AccountRef, String)]) -> Vec<(AccountRef, String)> {
        let mut owed: Vec<(AccountRef, String)> = self
            .journaled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .flat_map(|(route_key, symbols)| {
                symbols.iter().map(move |(symbol, _)| (*route_key, symbol.clone()))
            })
            .filter(|pair| !rated.contains(pair))
            .collect();
        owed.sort();
        owed
    }

    /// **The held foreign-quoted positions whose conversion rate is not being kept fresh**: every symbol the
    /// registry rated or the journal says was restored in another currency, that `held` says the account still
    /// has something in, whose engine rate (as the core publishes it, [`Self::bind_rate_rows`]) is older than
    /// [`RATE_UNREFRESHED_AFTER`] at `now_ms` or missing. The engine keeps valuing such a position (equity,
    /// unrealized PnL, the margin sweep) at that rate and denies opening orders on it from 120 s; nothing on the
    /// node side can change that but a successful re-read, so this names them. Empty while the rows are unbound.
    pub fn unrefreshed_held(
        &self,
        held: &(dyn Fn(AccountRef, &str) -> bool + Sync),
        now_ms: i64,
    ) -> Vec<Unrefreshed> {
        let Some(rows) = self.rate_rows.get() else { return Vec::new() };
        let mut tracked: Vec<(AccountRef, String, String)> = self
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, (_, a))| a.quote_rate.is_some())
            .map(|((route_key, symbol), (_, a))| {
                (
                    *route_key,
                    symbol.clone(),
                    a.quote_currency.map(|c| c.word().to_string()).unwrap_or_default(),
                )
            })
            .collect();
        let admitted = self.admitted.lock().unwrap_or_else(PoisonError::into_inner).clone();
        tracked.retain(|(route_key, symbol, _)| admitted.contains(&(*route_key, symbol.clone())));
        for (route_key, symbols) in
            self.journaled.lock().unwrap_or_else(PoisonError::into_inner).iter()
        {
            for (symbol, currency_value) in symbols {
                if !tracked
                    .iter()
                    .any(|(rk, symbol_name, _)| rk == route_key && symbol_name == symbol)
                {
                    tracked.push((*route_key, symbol.clone(), currency_value.clone()));
                }
            }
        }
        tracked.sort();
        let limit = i64::try_from(RATE_UNREFRESHED_AFTER.as_millis()).unwrap_or(i64::MAX);
        tracked
            .into_iter()
            .filter(|(route_key, symbol, _)| held(*route_key, symbol))
            .filter_map(|(route_key, symbol, currency_value)| {
                let as_of = rows(route_key, &currency_value);
                let age_ms = as_of.map(|at| now_ms.saturating_sub(at));
                if age_ms.is_none_or(|age| age > limit) {
                    Some(Unrefreshed {
                        route_key,
                        symbol,
                        currency: currency_value,
                        age_s: age_ms.map(|ms| ms / 1_000),
                    })
                } else {
                    None
                }
            })
            .collect()
    }

    /// Say at `warn`, once per call, which held foreign-quoted positions are valued at a rate nothing is
    /// refreshing ([`Self::unrefreshed_held`]).
    fn say_unrefreshed(&self, held: &(dyn Fn(AccountRef, &str) -> bool + Sync)) {
        let stale = self.unrefreshed_held(held, vike_model::now_ms());
        if stale.is_empty() {
            return;
        }
        let names: Vec<String> = stale
            .iter()
            .map(|u| match u.age_s {
                Some(age) => {
                    format!("{} {} ({} rate {age} s old)", u.route_key, u.symbol, u.currency)
                }
                None => {
                    format!(
                        "{} {} ({} rate: the engine holds none)",
                        u.route_key, u.symbol, u.currency
                    )
                }
            })
            .collect();
        tracing::warn!(
            symbols = ?names,
            "{} held foreign-quoted position(s) are valued at a conversion rate that is NOT being refreshed: {}. \
             The engine keeps valuing them (equity, unrealized PnL, the margin sweep) at the rate it has and \
             denies an opening order in them once it is 120 s old; the venue's rate source (for ibkr: the \
             gateway's data connection and forex quote) has not answered. This line repeats every minute \
             until a re-read lands",
            stale.len(),
            names.join(", ")
        );
    }

    /// Start the timer thread that hands every venue its share of a tick ([`Self::rate_shares`]) every `every`
    /// until the registry is dropped (it holds only a `Weak`): the rate of a foreign-quoted position is re-read
    /// about once a minute with no order to carry it (the engine calls a rate stale at 120 s). `held` is asked
    /// from the venues' workers and the timer, and `send` is the core's lossless lane, called on the timer thread
    /// alone.
    ///
    /// **Each venue has a LONG-LIVED worker of its own** ([`RatePool`], A53): the timer never reads a rate, it
    /// hands a venue's share to that venue's worker and goes on, so a venue whose read outlasts `every` (an IBKR
    /// gateway that takes seconds per quiet pair) delays NOTHING of any other venue's, not even the next tick:
    /// the tick that finds the slow venue still reading skips it (and the worker reads its share once more, at
    /// once, when it is done, so a slow venue is never a whole period behind the clock). What a worker read is
    /// sent the moment it is done. The workers end with the registry, and a worker the OS refuses to start is not
    /// a dead timer: that venue's share runs on the timer's own thread instead, as before.
    ///
    /// **The ticks keep a fixed rate**: a tick starts `every` after the previous one STARTED, not after it ended.
    /// **The timer waits out the boot window** ([`Self::begin_boot`], looked at again each [`BOOT_RECHECK`]): a
    /// tick that ran inside it would take the boot bound for its asks and could mark a route key `missed` for
    /// the boot's remaining symbols.
    pub fn spawn_rate_refresher(
        self: &Arc<Self>,
        every: Duration,
        held: impl Fn(AccountRef, &str) -> bool + Send + Sync + 'static,
        mut send: impl FnMut(Command) + Send + 'static,
    ) {
        let weak = Arc::downgrade(self);
        let held: Arc<HeldCheck> = Arc::new(held);
        let spawned =
            std::thread::Builder::new().name("lease-facts-rates".into()).spawn(move || {
                let mut pool = RatePool::new(weak.clone(), Arc::clone(&held));
                std::thread::sleep(every);
                loop {
                    let Some(facts) = weak.upgrade() else { return };
                    if facts.boot_open() {
                        drop(facts);
                        std::thread::sleep(BOOT_RECHECK);
                        continue;
                    }
                    let began = Instant::now();
                    for (venue, share) in facts.rate_shares(&*held) {
                        if let Handed::Failed((rated, owed)) = pool.hand_over(venue, share) {
                            for command in facts.refresh_venue(&rated, &owed, &*held) {
                                send(command);
                            }
                        }
                    }
                    // Not held across the wait: the thread ends when the registry is dropped.
                    drop(facts);
                    pool.send_finished_until(began + every, &mut send);
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(
                "could not start the conversion-rate refresher ({e}); a foreign-quoted position's rate \
                 is re-read by an order on it only, and goes stale (opening orders denied) after 120 s"
            );
        }
    }
}
