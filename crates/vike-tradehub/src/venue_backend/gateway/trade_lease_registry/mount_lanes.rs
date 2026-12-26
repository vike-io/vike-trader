//! The lanes of a mount the boot did not wire (decision 0245): the tap's mount marks and the bar lanes.

use super::*;

impl TradeLeaseRegistry {
    /// Bind "is a strategy mounted on this `(venue, symbol)`?" (once, by the root). The mount's feed holds that
    /// lane and the gatewayhub allows one tick pump per symbol per session, so a mounted symbol gets no hold: it
    /// is priced already.
    pub fn bind_mounted(&self, mounted: impl Fn(Venue, &str) -> bool + Send + Sync + 'static) {
        let _ = self.mounted.set(Box::new(mounted));
    }

    /// **Switch the tap's MOUNT mark to exactly `wanted`** (decision 0245): the `(venue, symbol)` of every published
    /// mount whose engine is on a LABELLED account, boot or runtime ([`crate::readmit::mount_mark_pairs`], handed
    /// by the lane keeper each tick). The core gives a venue's quote, trade and book to its DEFAULT engine only
    /// (decision 0208), so such a mount had a price board written at its bar closes and nothing between them: the
    /// 30-second risk clock skipped it as stale. The tap now hands the core a throttled MARK for the symbol
    /// ([`StrategyLaneCexWatcher::set_mount_mark`]), the lane twin's way, except while the venue itself is stating a mark for
    /// it (a perpetual's kline lane carries one). A pair that left `wanted` (the mount is gone) is switched off; a
    /// venue this node wired no feed for has nothing to switch. Idempotent.
    pub fn sync_mount_marks(&self, wanted: HashSet<(Venue, Symbol)>) {
        let mut applied = self.mount_marks.lock().unwrap_or_else(PoisonError::into_inner);
        for &(venue, symbol) in applied.difference(&wanted) {
            if let Ok(watcher) = self.watcher(venue) {
                watcher.set_mount_mark(venue.word(), &symbol, false);
            }
        }
        for &(venue, symbol) in wanted.difference(&applied) {
            if let Ok(watcher) = self.watcher(venue) {
                watcher.set_mount_mark(venue.word(), &symbol, true);
            }
        }
        *applied = wanted;
    }

    /// Bind the bar series the boot's mounts subscribed (once, by the root): [`Self::keep_bars`] leaves them alone.
    pub fn bind_boot_bars(&self, series: HashSet<SeriesKey>) {
        let _ = self.boot_bars.set(series);
    }

    /// **Open the BAR lane of every mount the boot did not wire** (decision 0245: a mount works by candles and by
    /// ticks): `wanted` is the `(venue, symbol, interval)` of every published mount. A runtime mount (or one
    /// resurrected from the topology sidecar) starts no feed, so a series nobody subscribed was never heard and its
    /// `on_bar` never ran. Each series is asked ONCE, on a thread of its own (the datahub round trip runs with no
    /// lock held), through the venue's watcher, so the bars reach the core through the sink the mounted arm built;
    /// a refusal (a venue with no bar lane of its own, a feed that is down) is said once at `warn` and asked again
    /// after [`HOLD_RETRY_AFTER`], quietly. An open series stays to the process's end: the feed's teardown releases
    /// it with the mounts' own. Idempotent; with no keeper running ([`Self::spawn_bar_keeper`]) it opens nothing.
    /// `wanted` is remembered as the mounts' series, the only lanes [`SymbolAdmitter::bar_series`] counts.
    pub fn keep_bars(&self, wanted: &[SeriesKey]) {
        *self.mount_bars.lock().unwrap_or_else(PoisonError::into_inner) =
            wanted.iter().copied().collect();
        self.open_bar_lanes(wanted);
    }

    /// Open the bar lane of each series in `wanted` not heard yet ([`Self::keep_bars`]'s body, and a price alert's).
    pub(super) fn open_bar_lanes(&self, wanted: &[SeriesKey]) {
        let Some(me) = self.me.get().and_then(std::sync::Weak::upgrade) else { return };
        for series in wanted {
            if self.boot_bars.get().is_some_and(|boot| boot.contains(series)) {
                continue;
            }
            {
                let mut bars = self.bars.lock().unwrap_or_else(PoisonError::into_inner);
                match bars.get(series).copied() {
                    Some(BarHold::Open | BarHold::Opening) => continue,
                    Some(BarHold::Refused { at }) if at.elapsed() < HOLD_RETRY_AFTER => continue,
                    _ => {}
                }
                bars.insert(*series, BarHold::Opening);
            }
            let (opener, owned) = (Arc::clone(&me), *series);
            let spawned = std::thread::Builder::new()
                .name("bar-hold".into())
                .spawn(move || opener.open_bars(&owned));
            if let Err(e) = spawned {
                self.bars.lock().unwrap_or_else(PoisonError::into_inner).remove(series);
                tracing::warn!(
                    venue = %series.instrument.venue, symbol = %series.instrument.symbol,
                    interval = %series.interval,
                    "could not start the thread that opens a mount's bar lane ({e}); asked again at the next tick"
                );
            }
        }
    }

    /// Subscribe one series ([`Self::keep_bars`]) and settle its entry.
    fn open_bars(&self, series: &SeriesKey) {
        let SeriesKey { instrument, interval } = *series;
        let (venue, symbol) = (instrument.venue, instrument.symbol);
        let opened = self.watcher(venue).and_then(|watcher| {
            watcher.subscribe_bars(symbol, interval).map_err(|e| {
                format!("cannot subscribe {venue}'s {interval} bars for `{symbol}`: {e}")
            })
        });
        let mut bars = self.bars.lock().unwrap_or_else(PoisonError::into_inner);
        match opened {
            Ok(()) => {
                bars.insert(*series, BarHold::Open);
                drop(bars);
                tracing::info!(
                    %venue, %symbol, %interval,
                    "opened the bar lane of a mount the boot did not wire (decision 0245): it works by candles and by ticks"
                );
            }
            Err(why) => {
                let first = !matches!(bars.get(series), Some(BarHold::Refused { .. }));
                bars.insert(*series, BarHold::Refused { at: Instant::now() });
                drop(bars);
                if first {
                    tracing::warn!(
                        %venue, %symbol, %interval,
                        "a mount's bar lane could not be opened ({why}): the mount hears no `{interval}` bar \
                         (its ticks, if its tick lane is held, still reach it). Asked again about once a \
                         minute, said once"
                    );
                } else {
                    tracing::debug!(%venue, %symbol, %interval, "the mount's bar lane is still refused ({why})");
                }
            }
        }
    }

    /// Start the thread that calls [`Self::keep_bars`] every `every` until the registry is dropped (it holds only a
    /// `Weak`), waiting out the boot window as [`Self::spawn_lane_keeper`]'s does. It also gives `keep_bars` the
    /// handle it opens lanes with.
    pub fn spawn_bar_keeper(
        self: &Arc<Self>,
        every: Duration,
        wanted: impl Fn() -> Vec<SeriesKey> + Send + 'static,
    ) {
        let _ = self.me.set(Arc::downgrade(self));
        let weak = Arc::downgrade(self);
        let spawned =
            std::thread::Builder::new().name("lease-facts-bars".into()).spawn(move || {
                std::thread::sleep(every);
                loop {
                    let Some(facts) = weak.upgrade() else { return };
                    if facts.boot_open() {
                        drop(facts);
                        std::thread::sleep(BOOT_RECHECK);
                        continue;
                    }
                    let began = Instant::now();
                    facts.keep_bars(&wanted());
                    drop(facts);
                    std::thread::sleep(every.saturating_sub(began.elapsed()));
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(
                "could not start the mount bar-lane keeper ({e}); a mount added while the node runs hears the \
                 bar series the boot subscribed, and no other"
            );
        }
    }
}
