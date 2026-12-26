//! Databento's datasets and the [`Market`] each one's history is kept under (the owner's provider + market
//! ruling of 2026-11-28): a dataset is one venue's feed, named `<PREFIX>.<FEED>`, and its prefix IS that
//! venue's ISO 10383 MIC (`GLBX.MDP3` is CME Globex, `XNAS.ITCH` Nasdaq). The table is databento's
//! vocabulary, so it lives beside the source; it is CLOSED, and a dataset outside it is refused before any
//! fetch. A consolidated dataset (`DBEQ.*`, `EQUS.*`: many venues in one, each row naming its venue by a
//! publisher id) is refused in words until a publisher-to-MIC table exists.

use vike_model::{Market, Mic};

use crate::CollectError;
use crate::provider_market::RefusalBackfillProviderMarket;

/// Every dataset prefix this build stores, each a MIC: the futures and options venues, then the US equity
/// venues' own feeds.
pub const DATASET_MICS: [&str; 23] = [
    "GLBX", "IFEU", "IFUS", "IFLL", "NDEX", "XEUR", "XEEE", "OPRA", "XNAS", "XBOS", "XPSX", "XNYS",
    "XCIS", "XASE", "XCHI", "ARCX", "BATS", "BATY", "EDGA", "EDGX", "IEXG", "EPRL", "MEMX",
];

/// The consolidated prefixes: one dataset, many venues.
pub const CONSOLIDATED: [&str; 2] = ["DBEQ", "EQUS"];

/// The market databento's `dataset` is kept under: its prefix's MIC, EXACT (databento's ids are upper case).
///
/// # Errors
/// [`RefusalBackfillProviderMarket::DatabentoDatasetConsolidated`] for a consolidated dataset,
/// [`RefusalBackfillProviderMarket::DatabentoDatasetUnknown`] for a prefix outside [`DATASET_MICS`].
pub fn market_of(dataset: &str) -> Result<Market, CollectError> {
    let prefix = dataset.split('.').next().unwrap_or_default();
    if CONSOLIDATED.contains(&prefix) {
        let refusal = RefusalBackfillProviderMarket::DatabentoDatasetConsolidated {
            dataset: dataset.to_string(),
        };
        return Err(CollectError::Refused(refusal.carried()));
    }
    match Mic::from_word(prefix) {
        Some(mic) if DATASET_MICS.contains(&prefix) => Ok(Market::Mic(mic)),
        _ => {
            let refusal = RefusalBackfillProviderMarket::DatabentoDatasetUnknown {
                dataset: dataset.to_string(),
                known: DATASET_MICS.join(", "),
            };
            Err(CollectError::Refused(refusal.carried()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every prefix is a MIC listed once, a dataset reads as its prefix's MIC whatever its feed, a
    /// consolidated one is refused as such, and any other is refused naming the known prefixes.
    #[test]
    fn a_dataset_reads_as_its_venues_mic() {
        let mut prefixes = DATASET_MICS.to_vec();
        prefixes.sort_unstable();
        prefixes.dedup();
        assert_eq!(prefixes.len(), DATASET_MICS.len(), "a prefix is listed once");
        for prefix in DATASET_MICS {
            assert_eq!(
                Mic::from_word(prefix).map(|m| m.word().to_string()).as_deref(),
                Some(prefix)
            );
        }
        for (dataset, mic) in [
            ("GLBX.MDP3", "GLBX"),
            ("XNAS.ITCH", "XNAS"),
            ("OPRA.PILLAR", "OPRA"),
            ("IFEU.IMPACT", "IFEU"),
        ] {
            assert_eq!(market_of(dataset).unwrap(), Market::from_word(mic).unwrap(), "{dataset}");
        }
        let refused = |dataset: &str| match market_of(dataset) {
            Err(CollectError::Refused(why)) => why.rendered(),
            other => panic!("{dataset}: {other:?}"),
        };
        for consolidated in ["DBEQ.BASIC", "EQUS.MINI"] {
            assert!(refused(consolidated).contains("backfill.databento.dataset.consolidated"));
        }
        for unknown in ["glbx.mdp3", "XLON.X", "XNASX.ITCH", ""] {
            assert!(refused(unknown).contains("backfill.databento.dataset.unknown"), "{unknown}");
        }
    }
}
