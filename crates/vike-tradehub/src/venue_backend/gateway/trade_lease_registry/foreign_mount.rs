//! The engine's OWN symbol booked through a rate (decision 0183, the mounted-symbol amendment).

use super::*;

impl TradeLeaseRegistry {
    /// **Note that `route_key`'s engine is mounted on `symbol`, quoted in `currency`, a currency other than its ledger's,
    /// and that the venue's lane rates it** (`VenueBackendGateway::start_adapter`, after [`Self::anchor_currency`] of the
    /// same start): the engine's assembly declares such a mount foreign-quoted with no rate, so this registry keeps
    /// it rated: [`Self::rate_foreign_mounts`] reads it at the next tick and about every [`MOUNT_RATE_EVERY`] after,
    /// and the door re-rates it when an order meets a rate that has aged ([`SymbolAdmitter::own_symbol_rate`]).
    /// Replaces the account's earlier entry (a start decides afresh).
    pub fn note_foreign_mount(&self, route_key: AccountRef, symbol: &str, currency_value: &str) {
        let Some(currency_value) =
            vike_model::currency_asset(currency_value).filter(|_| !symbol.trim().is_empty())
        else {
            return;
        };
        self.mounts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(route_key, MountQuote { symbol: symbol.to_string(), currency: currency_value });
        // A mount just noted is due now.
        self.mount_next.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
    }

    /// Forget `route_key`'s mount (a new start, a stop, a refused start).
    pub(super) fn forget_foreign_mount(&self, route_key: AccountRef) {
        self.mounts.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
        self.mount_next.lock().unwrap_or_else(PoisonError::into_inner).remove(&route_key);
    }

    /// Whether `symbol` is `route_key`'s engine's mount booked through a rate ([`Self::note_foreign_mount`]).
    pub(super) fn is_foreign_mount(&self, route_key: AccountRef, symbol: &str) -> bool {
        self.mounts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&route_key)
            .is_some_and(|m| m.symbol == symbol)
    }

    /// **One tick of the mount rate timer**: for every engine whose mount is booked through a rate and whose next
    /// read is due (a mount just noted, or [`MOUNT_RATE_EVERY`] after its last good read, or [`RATE_RETRY_AFTER`]
    /// after a failed one), read the venue's facts for the mount and hand the fresh admission to `send`, which puts
    /// it on the core's lossless lane. Returns how many were sent.
    ///
    /// This is the START-TIME admission of the mount (the engine declared it with no rate, and denies an opening
    /// order on it until one lands), its refresh while the account runs (with or without a position and whether or
    /// not a strategy is mounted on it: a strategy's orders never meet the door) and the heal after a boot (the
    /// restore brings the snapshot's rate back stale). Nothing here is the door: no price is asked, no symbol slot
    /// is spent and the daemon is told nothing: the mount is the engine's own symbol, not an admission.
    ///
    /// A failed read keeps the rate the engine has and is tried again soon; the first failure of a run is said at
    /// `warn` (with the reason), the ones after it at `debug` and every thirtieth at `warn` again, and the heal at
    /// `info`, so a closed market costs a line, not a line every ten seconds. A venue whose answer no longer states
    /// the mount's currency is not sent (the engine would refuse it `quote-currency-missing`).
    pub fn rate_foreign_mounts(&self, send: &mut dyn FnMut(Command)) -> usize {
        let due: Vec<(AccountRef, MountQuote)> = {
            let now = Instant::now();
            let next = self.mount_next.lock().unwrap_or_else(PoisonError::into_inner);
            self.mounts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .filter(|(route_key, _)| next.get(*route_key).is_none_or(|(at, _)| now >= *at))
                .map(|(route_key, mount)| (*route_key, mount.clone()))
                .collect()
        };
        let mut sent = 0;
        for (route_key, mount) in due {
            let read = match self.lookup(route_key, &mount.symbol) {
                Ok(fresh) if fresh.quote_currency == Some(mount.currency) => Ok(fresh),
                Ok(other) => Err(format!(
                    "the venue's facts for the mount `{}` state {} and the engine's mount is quoted in {}",
                    mount.symbol,
                    other.quote_currency.as_ref().map_or("no currency", vike_model::Asset::word),
                    mount.currency
                )),
                Err(why) => Err(why.text().to_string()),
            };
            // The mount may have been dropped or replaced while the venue answered (a stop, a new start).
            if self.mounts.lock().unwrap_or_else(PoisonError::into_inner).get(&route_key)
                != Some(&mount)
            {
                continue;
            }
            let mut next = self.mount_next.lock().unwrap_or_else(PoisonError::into_inner);
            match read {
                Ok(fresh) => {
                    let failed = next.remove(&route_key).map_or(0, |(_, fails)| fails);
                    next.insert(route_key, (Instant::now() + MOUNT_RATE_EVERY, 0));
                    drop(next);
                    if failed > 0 {
                        tracing::info!(
                            %route_key, symbol = %mount.symbol,
                            "the mounted symbol's conversion rate is being read again (after {failed} failed read(s))"
                        );
                    }
                    send(Command::AdmitSymbol(Box::new(fresh)));
                    sent += 1;
                }
                Err(why) => {
                    let fails = next.get(&route_key).map_or(0, |(_, fails)| *fails) + 1;
                    next.insert(route_key, (Instant::now() + RATE_RETRY_AFTER, fails));
                    drop(next);
                    if fails == 1 || fails.is_multiple_of(30) {
                        tracing::warn!(
                            %route_key, symbol = %mount.symbol, fails, error = %why,
                            "could not read the conversion rate of the engine's mounted symbol; the engine \
                             keeps the rate it has (none yet: an opening order on the mount is denied \
                             `quote-rate-stale`, a closing one never) and it is read again in {} s",
                            RATE_RETRY_AFTER.as_secs()
                        );
                    } else {
                        tracing::debug!(%route_key, symbol = %mount.symbol, fails, "{why}");
                    }
                }
            }
        }
        sent
    }

    /// Start the thread that calls [`Self::rate_foreign_mounts`] every `every` ([`MOUNT_RATE_TICK`]) until the
    /// registry is dropped (it holds only a `Weak`), waiting out the boot window like the held-rate timer
    /// ([`Self::spawn_rate_refresher`]): a tick inside it would take the boot bound for its asks.
    pub fn spawn_mount_rater(
        self: &Arc<Self>,
        every: Duration,
        mut send: impl FnMut(Command) + Send + 'static,
    ) {
        let weak = Arc::downgrade(self);
        let spawned =
            std::thread::Builder::new().name("lease-facts-mount-rates".into()).spawn(move || {
                loop {
                    let Some(facts) = weak.upgrade() else { return };
                    if facts.boot_open() {
                        drop(facts);
                        std::thread::sleep(BOOT_RECHECK);
                        continue;
                    }
                    facts.rate_foreign_mounts(&mut send);
                    drop(facts);
                    std::thread::sleep(every);
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(
                "could not start the mounted-symbol rate refresher ({e}); an engine whose mount is booked through a \
                 conversion rate gets its rate from the orders that meet the door only, and goes stale (opening \
                 orders on the mount denied) after 120 s"
            );
        }
    }
}
