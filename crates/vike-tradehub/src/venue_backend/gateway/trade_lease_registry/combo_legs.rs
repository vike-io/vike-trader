//! A combo's LEGS, committed to the daemon rather than admitted ([`TradeLeaseRegistry::tell_combo_legs`]), and
//! their keeper on the admitted-pair reaper's tick.

use super::*;

impl TradeLeaseRegistry {
    /// **Tell the daemon behind `route_key`'s lease the LEGS of a combo its engine holds**, and keep them in
    /// [`Self::combo_legs`] for [`Self::settle_combo_legs`]: the commit of an admission and nothing else. The core wrote
    /// the legs into the engine itself and sent no `AdmitSymbol`, so without this the daemon's reconcile client never
    /// read a leg: a held leg was an `OrphanLocalPosition` on every pass once the bridge's own memory of the leg's fills
    /// was gone (a gatewayhub restart). Told, the leg is in the lease's record (`TradeLease::has_told`) and the
    /// re-teaching worker tells a restarted gatewayhub again. Not an admission of this registry: no place, no price lane.
    ///
    /// `combos` are the order client ids of the combos that name the legs (the core's hook gives one; the boot the live
    /// ones the journal restored): while one of them is live the legs stay read. Idempotent: a leg the current daemon
    /// was told costs no request, and an account with no lease (a `paper` engine) asks nothing and keeps nothing. A leg
    /// the gatewayhub could not be asked is OWED, asked again on the reaper's ticks; one the daemon REFUSES (deribit's
    /// coin-settled option, whose facts are refused) is one warning and never asked again, and the bridge then reads it
    /// only as its own fills teach it.
    pub fn tell_combo_legs(&self, route_key: AccountRef, combos: &[String], legs: &[String]) {
        if !self.sessions.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&route_key) {
            return;
        }
        let now = Instant::now();
        for leg in legs {
            {
                let mut kept = self.combo_legs.lock().unwrap_or_else(PoisonError::into_inner);
                let entry = kept.entry((route_key, leg.clone())).or_insert_with(|| ComboLeg {
                    combos: Vec::new(),
                    named: now,
                    told: false,
                    owed: None,
                    forgetting: None,
                });
                entry.named = now;
                entry.forgetting = None;
                for combo in combos {
                    if !entry.combos.contains(combo) {
                        entry.combos.push(combo.clone());
                    }
                }
            }
            self.commit_leg(route_key, leg);
        }
    }

    /// One leg's commit (none when the current daemon was told it already), and what it leaves in
    /// [`Self::combo_legs`]: told; owed since the first failure that may heal; or refused, and never asked again.
    fn commit_leg(&self, route_key: AccountRef, leg: &str) {
        let told_already = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&route_key)
            .is_some_and(|session| session.has_told(leg));
        let outcome = if told_already { Some(Ok(())) } else { self.commit(route_key, leg) };
        let mut kept = self.combo_legs.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = kept.get_mut(&(route_key, leg.to_string())) else { return };
        match outcome {
            // The lease went during the round trip: its engine's stop empties the table.
            None => {}
            Some(Ok(())) => {
                entry.told = true;
                entry.owed = None;
            }
            Some(Err(e)) if e.is_transient() => {
                let why = e.text();
                if entry.owed.is_none() {
                    entry.owed = Some(Instant::now());
                    tracing::warn!(
                        %route_key, symbol = %leg,
                        "the gatewayhub could not be told the combo leg `{leg}` ({why}); asked again on the next \
                         ticks for up to {COMBO_LEG_RETRY_FOR:?}"
                    );
                }
            }
            Some(Err(e)) => {
                let why = e.text();
                entry.owed = None;
                tracing::warn!(
                    %route_key, symbol = %leg,
                    "the gatewayhub refused the combo leg `{leg}` ({why}); its reconcile client reads the leg only \
                     from fills it saw itself"
                );
            }
        }
    }

    /// **One tick of the combo legs' keeper**, on the admitted-pair reaper's thread ([`Self::spawn_admitted_reaper`],
    /// never the fold), for each leg [`Self::combo_legs`] keeps, read off the published `holdings`:
    ///
    /// - **Needed** (its engine holds a non-flat position in it, a combo that named it is live, or a combo named it
    ///   within [`COMBO_LEG_QUIET`]): an OWED commit is asked again, until [`COMBO_LEG_RETRY_FOR`] has passed since its
    ///   first failure, then given up at `warn`.
    /// - **Needed by nothing**: the daemon is told to stop reading it (`TradeLease::forget_symbol`), so it costs no
    ///   read and its place in the daemon's list and the lease's record is free; a gatewayhub that did not answer is
    ///   asked again until [`COMBO_LEG_RETRY_FOR`]. A leg never told is only dropped, and a leg the door ADMITTED too is
    ///   the admission's to give back: dropped here, never forgotten. ⚠ The ENGINE keeps listing the leg (to
    ///   `vike_execution::Engine::unadmit_symbol` a combo leg is configuration, not a slot), so its own place under
    ///   `MAX_EXTRA_SYMBOLS` stays taken.
    /// - **Its engine published nothing yet**: left for the next tick.
    ///
    /// A leg a later combo names is told again ([`Self::tell_combo_legs`]). BLOCKING: the round trips run with no lock.
    pub fn settle_combo_legs(&self, holdings: &crate::readmit::ReadmitHoldings) {
        let legs: Vec<((AccountRef, String), ComboLeg)> = self
            .combo_legs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(key, leg)| (key.clone(), leg.clone()))
            .collect();
        for (key, leg) in legs {
            let (route_key, symbol) = (key.0, &key.1);
            if !holdings.known.contains(&route_key) {
                continue;
            }
            let needed = leg.named.elapsed() < COMBO_LEG_QUIET
                || leg.combos.iter().any(|combo| holdings.live_orders.contains(combo))
                || holdings.held.iter().any(|t| t.route_key == route_key && t.symbol == *symbol);
            if needed {
                match leg.owed {
                    Some(since) if since.elapsed() >= COMBO_LEG_RETRY_FOR => {
                        if let Some(entry) = self
                            .combo_legs
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .get_mut(&key)
                        {
                            entry.owed = None;
                        }
                        tracing::warn!(
                            %route_key, %symbol,
                            "the gatewayhub was not told the combo leg `{symbol}` in {COMBO_LEG_RETRY_FOR:?}; its \
                             reconcile client reads the leg only from fills it saw itself"
                        );
                    }
                    Some(_) => self.commit_leg(route_key, symbol),
                    None => {}
                }
                continue;
            }
            let admitted =
                self.admitted.lock().unwrap_or_else(PoisonError::into_inner).contains(&key);
            if !leg.told || admitted {
                self.combo_legs.lock().unwrap_or_else(PoisonError::into_inner).remove(&key);
                continue;
            }
            self.forget_leg(&key, &leg);
        }
    }

    /// Tell the daemon to stop reading a combo leg nothing needs ([`Self::settle_combo_legs`]). A combo that named the
    /// leg during the round trip wins: the leg is committed again, so the daemon's FIFO ends on its commit.
    fn forget_leg(&self, key: &(AccountRef, String), leg: &ComboLeg) {
        let (route_key, symbol) = (key.0, &key.1);
        let session =
            self.sessions.lock().unwrap_or_else(PoisonError::into_inner).get(&route_key).cloned();
        let Some(session) = session else {
            self.combo_legs.lock().unwrap_or_else(PoisonError::into_inner).remove(key);
            return;
        };
        let answer = self.ask(route_key, |bound| match bound {
            Some(bound) => session.forget_symbol_within(symbol, bound),
            None => session.forget_symbol(symbol),
        });
        let mut kept = self.combo_legs.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.get(key).is_some_and(|now| now.named != leg.named) {
            drop(kept);
            self.commit_leg(route_key, symbol);
            return;
        }
        match answer {
            Ok(()) => {
                kept.remove(key);
                tracing::info!(
                    %route_key, %symbol,
                    "no combo and no position needs the combo leg `{symbol}` any more: the gatewayhub's reconcile \
                     client stops reading it and its place is free"
                );
            }
            Err(e) if !e.is_transient() => {
                let why = e.text();
                kept.remove(key);
                tracing::warn!(
                    %route_key, %symbol,
                    "the gatewayhub did not forget the combo leg `{symbol}` ({why}); its reconcile client keeps \
                     reading it"
                );
            }
            Err(e) => {
                let why = e.text();
                let since = leg.forgetting.unwrap_or_else(Instant::now);
                if since.elapsed() >= COMBO_LEG_RETRY_FOR {
                    kept.remove(key);
                    tracing::warn!(
                        %route_key, %symbol,
                        "the gatewayhub was not told to stop reading the combo leg `{symbol}` ({why}) in \
                         {COMBO_LEG_RETRY_FOR:?}; its reconcile client keeps reading it until the account's engine \
                         stops"
                    );
                } else if let Some(entry) = kept.get_mut(key) {
                    entry.forgetting = Some(since);
                    tracing::debug!(%route_key, %symbol, "the combo leg's forget is not answered yet ({why})");
                }
            }
        }
    }

    /// **The core's `vike_core::CoreConfig::on_combo_legs` over this registry**: each accepted combo's legs go down a
    /// channel to one `combo-legs` thread that runs [`Self::tell_combo_legs`], so the round trips never run on the
    /// fold thread. The thread ends with the core (the closure holds the sender) or with this registry.
    pub fn combo_leg_teller(self: &Arc<Self>) -> vike_core::ComboLegsHook {
        let (tx, rx) = std::sync::mpsc::channel::<(AccountRef, String, Vec<String>)>();
        let weak = Arc::downgrade(self);
        let spawned = std::thread::Builder::new().name("combo-legs".into()).spawn(move || {
            while let Ok((route_key, combo, legs)) = rx.recv() {
                let Some(facts) = weak.upgrade() else { return };
                facts.tell_combo_legs(route_key, std::slice::from_ref(&combo), &legs);
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(
                "could not start the combo-leg thread ({e}); a combo's legs are read by the gatewayhub's \
                 reconcile client only from fills it saw itself"
            );
        }
        Box::new(move |route_key: AccountRef, combo: &str, legs: &[String]| {
            let _ = tx.send((route_key, combo.to_string(), legs.to_vec()));
        })
    }
}
