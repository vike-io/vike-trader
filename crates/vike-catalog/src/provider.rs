//! The venue contribution seam. Two population modes: `Enumerable` venues hand over a full list
//! (cached + searched locally); `QueryBacked` venues (IBKR-scale) are searched live per query.
//! `CatalogRoute` is the orthogonal client-side axis (`Direct` venues vs `ServerBacked` ones, the
//! latter listed by whichever datahub the caller's backend advertises).

use crate::PickerTab;
use serde::{Deserialize, Serialize};
use std::fmt;
use vike_model::AssetClass;
use vike_model::Instrument;
use vike_utility::errors::CarriedRefusal;

/// How a venue's universe is obtained (decided by API shape + size, NOT asset class).
///
/// ⚠ **A variant name is a wire tag**: the gatewayhub's `CatalogDescribed` reply carries this enum as
/// it is (`crates/vike-gatewayhub-client/src/proto.rs`'s `Response`), so a renamed variant is a
/// protocol break, and a new one ships with a captured frame in `fixtures/gatewayhub_wire/`
/// (`crates/vike-gatewayhub-client/tests/wire_tag_fixtures.rs`'s `CATALOG_PROVIDER_SOURCE`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum CatalogMode {
    /// Bulk list endpoint + cacheable universe → fetch once, search locally.
    Enumerable,
    /// No bulk endpoint / too big (IBKR) → search the venue's server per query, never cached.
    QueryBacked,
}

// Every binary body (the gatewayhub's `CatalogDescribed`) carries the mode as its place, a readable one as its name
// (`vike_model::lease_codes`): append a variant, never insert or reorder.
vike_model::binary_coded_enum!(CatalogMode);

/// Where the CLIENT gets catalog data, decided per venue by [`crate::catalog_source_for`].
/// Orthogonal to [`CatalogMode`].
///
/// ⚠ **This doc said "`ServerBacked` (the CI box) is Phase 2; the type exists now so the design is
/// stable" until 2026-09-16, and both halves of that have moved on.** The variant is live —
/// `crates/vike-datahub-client/src/catalog_fetch.rs`'s `fetch_venue_catalog` sends the verb and
/// `crates/vike-datahub/src/catalog.rs`'s `real_catalog_table` answers it — and the server is not
/// "the CI box" but whichever datahub the caller's active backend advertises, which on a developer box
/// is a loopback port.
/// `docs/decisions/0062-a-venue-catalog-fetch-is-an-observe-verb-and-not-a-write.md` is the
/// scope decision behind it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CatalogRoute {
    /// The caller LINKS this venue's `CatalogProvider` and fetches it itself. No server is needed
    /// and none should be asked.
    Direct,
    /// The caller does not link it, and it is publicly enumerable, so a datahub carrying the
    /// provider can list it. ⚠ This says only that the route EXISTS: whether a PARTICULAR server
    /// will is answered by the handshake (`vike_datahub_client::FEATURE_VENUE_CATALOG`) and refined
    /// by the response (`CatalogOutcome::NotArmed`, `CatalogRefusal::NotServed`).
    ServerBacked,
}

/// Picker filter. `tab: None` = the "All" tab; `venue: None` = every venue.
#[derive(Clone, Default, Debug)]
pub struct CatalogSearchFilter {
    pub tab: Option<PickerTab>,
    pub venue: Option<String>,
}

/// A catalog fetch/parse failure, the bridge's refusal with its id kept (`refusal.carried()`, free text `.into()`).
/// Never carries secrets. `Display` is `catalog error: ` and the refusal as a person reads it, its id rendered once.
#[derive(Debug, Clone)]
pub struct CatalogError(pub CarriedRefusal);

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "catalog error: {}", self.0.rendered())
    }
}
impl std::error::Error for CatalogError {}

/// One venue's contribution to the catalog.
pub trait CatalogProvider: Send + Sync {
    fn venue(&self) -> &str;
    fn asset_classes(&self) -> &[AssetClass];
    fn mode(&self) -> CatalogMode;

    /// **`Some(why)` when this provider lists from a session the process does not hold right now**
    /// (`crate::CatalogAvailability::HeldSession`: no account of the venue is running), so asking it
    /// would ask nothing: a ROUTINE refusal, which the gatewayhub sends as `SourceError::Refused` and
    /// the datahub folds as no change. `None`, the default, for every provider that needs no session.
    fn no_session(&self) -> Option<CarriedRefusal> {
        None
    }

    /// Enumerable venues: the full universe, fetched off-UI-thread. QueryBacked returns empty.
    fn list_instruments(&self) -> Result<Vec<Instrument>, CatalogError> {
        Ok(Vec::new())
    }

    /// QueryBacked venues: live per-query search (debounced, off-UI-thread). Enumerable defaults.
    fn search_remote(
        &self,
        _query: &str,
        _filter: &CatalogSearchFilter,
    ) -> Result<Vec<Instrument>, CatalogError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PickerTab;
    use crate::test_support::test_row;
    use vike_model::AssetClass;
    use vike_model::Instrument;

    struct FakeEnumerable;
    impl CatalogProvider for FakeEnumerable {
        fn venue(&self) -> &str {
            "fake"
        }
        fn asset_classes(&self) -> &[AssetClass] {
            &[AssetClass::CryptoSpot]
        }
        fn mode(&self) -> CatalogMode {
            CatalogMode::Enumerable
        }
        fn list_instruments(&self) -> Result<Vec<Instrument>, CatalogError> {
            Ok(vec![test_row("sim", "BTCUSDT", "BTC", "USDT", AssetClass::CryptoSpot)])
        }
    }

    #[test]
    fn defaulted_search_remote_is_empty_for_enumerable() {
        let p = FakeEnumerable;
        assert_eq!(p.mode(), CatalogMode::Enumerable);
        assert_eq!(p.list_instruments().unwrap().len(), 1);
        assert!(p.search_remote("btc", &CatalogSearchFilter::default()).unwrap().is_empty());
    }

    #[test]
    fn filter_defaults_to_all() {
        let f = CatalogSearchFilter::default();
        assert!(f.tab.is_none() && f.venue.is_none());
        let _ = PickerTab::Crypto; // Tab in scope
    }
}
