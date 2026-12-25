//! The kept listings and their single-flight slots: `SymbolPropertiesCache`'s fetch-once-and-keep half.

use std::sync::{Arc, PoisonError};

use vike_gatewayhub_client::proto::{
    PROPERTIES_BUSY, PROPERTIES_LIST_EMPTY, PROPERTIES_LIST_UNAVAILABLE, SymbolPropertiesRefusal,
    SymbolPropertiesRefusalCode,
};
use vike_model::Instrument;

#[cfg(doc)]
use super::FAILED_TTL;
use super::{InstrumentList, Listing, MAX_SLOTS, Slot, SymbolLister, SymbolPropertiesCache, coded};

impl SymbolPropertiesCache {
    /// The whole listing `key` names (a venue's slug, or a network's own key): the kept one while
    /// fresh, else fetched with its slot held, so a concurrent asker waits for this fetch instead of making
    /// its own.
    pub(super) fn listing(
        &self,
        key: &str,
        list: &InstrumentList,
    ) -> Result<Listing, SymbolPropertiesRefusal> {
        self.kept(key, key, false, || list(key))
    }

    /// `venue`'s rows for the ONE symbol `wanted`, kept and single-flighted under their own slot: the
    /// slot's lock is held across this symbol's fetch only, so an ask for any other symbol (or venue) never
    /// waits on it. A venue that answers with no row is remembered for [`FAILED_TTL`] only (the symbol may
    /// be listed a minute later), not for the listing's keep time.
    pub(super) fn symbol_listing(
        &self,
        venue: &str,
        wanted: &str,
        lister: &SymbolLister,
    ) -> Result<Listing, SymbolPropertiesRefusal> {
        self.kept(&format!("{venue}\u{1f}{wanted}"), venue, true, || lister(venue, wanted))
    }

    /// The rows kept under `slot_key` while fresh, else `fetch`ed with that slot held. `one_symbol`: an
    /// empty answer is "no such symbol" (kept briefly), not an empty LIST (a failure).
    fn kept(
        &self,
        slot_key: &str,
        venue: &str,
        one_symbol: bool,
        fetch: impl FnOnce() -> Result<Vec<Instrument>, String>,
    ) -> Result<Listing, SymbolPropertiesRefusal> {
        let slot = self.slot(slot_key, venue)?;
        let mut held = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, keep, rows)) = held.listing.as_ref()
            && self.age(*at) < *keep
        {
            return Ok(Arc::clone(rows));
        }
        if let Some((at, why)) = held.failed.as_ref()
            && self.age(*at) < self.failed_ttl
        {
            return Err(why.clone());
        }
        // A per-symbol lookup is one upstream request: spend the venue's token first. A refusal makes no
        // network call and is NOT remembered (`held.failed` stays as it was): it is "not now", not a verdict.
        if one_symbol && !self.take_lookup(venue, self.now()) {
            return Err(coded(
                SymbolPropertiesRefusalCode::Busy,
                format!(
                    "{venue}: {PROPERTIES_BUSY} (per-symbol lookups are rate-limited to protect the venue's \
                     request budget; retry shortly)"
                ),
            ));
        }
        let fetched = fetch()
            .map_err(|why| {
                coded(
                    SymbolPropertiesRefusalCode::ListUnavailable,
                    format!("{venue}: {PROPERTIES_LIST_UNAVAILABLE}: {why}"),
                )
            })
            .and_then(|rows| {
                if rows.is_empty() && !one_symbol {
                    Err(coded(
                        SymbolPropertiesRefusalCode::ListEmpty,
                        format!("{venue}: {PROPERTIES_LIST_EMPTY}"),
                    ))
                } else {
                    Ok(rows)
                }
            });
        match fetched {
            Ok(rows) => {
                let keep = if rows.is_empty() { self.failed_ttl } else { self.ttl };
                let rows: Listing =
                    Arc::new(rows.into_iter().map(|row| (row.raw_symbol.clone(), row)).collect());
                held.listing = Some((self.now(), keep, Arc::clone(&rows)));
                held.failed = None;
                Ok(rows)
            }
            Err(why) => {
                held.failed = Some((self.now(), why.clone()));
                Err(why)
            }
        }
    }

    /// The slot named `key`, made if absent. Only the map is locked here, and only briefly (never across
    /// a fetch). At [`MAX_SLOTS`] the slots whose rows and failure have both expired are dropped first,
    /// then (all still fresh) the OLDEST finished one; a slot whose lock is taken is mid-fetch and stays,
    /// and if every slot is, the ask is answered "busy" (not now, not remembered).
    fn slot(&self, key: &str, venue: &str) -> Result<Slot, SymbolPropertiesRefusal> {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        if slots.len() >= MAX_SLOTS && !slots.contains_key(key) {
            slots.retain(|_, slot| match slot.try_lock() {
                Ok(state) => {
                    state.listing.as_ref().is_some_and(|(at, keep, _)| self.age(*at) < *keep)
                        || state
                            .failed
                            .as_ref()
                            .is_some_and(|(at, _)| self.age(*at) < self.failed_ttl)
                }
                Err(_) => true,
            });
            if slots.len() >= MAX_SLOTS {
                let oldest = slots
                    .iter()
                    .filter_map(|(k, slot)| match slot.try_lock() {
                        Ok(state) => Some((k, state.taken_at())),
                        Err(std::sync::TryLockError::Poisoned(p)) => {
                            Some((k, p.into_inner().taken_at()))
                        }
                        Err(std::sync::TryLockError::WouldBlock) => None,
                    })
                    .min_by_key(|(_, at)| *at)
                    .map(|(k, _)| k.clone());
                let Some(oldest) = oldest else {
                    return Err(coded(
                        SymbolPropertiesRefusalCode::Busy,
                        format!(
                            "{venue}: {PROPERTIES_BUSY} (every slot of the symbol table is mid-lookup; \
                             retry shortly)"
                        ),
                    ));
                };
                slots.remove(&oldest);
            }
        }
        Ok(Arc::clone(slots.entry(key.to_string()).or_default()))
    }
}
