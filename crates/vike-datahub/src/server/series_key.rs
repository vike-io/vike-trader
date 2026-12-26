//! A read's SERIES KEY, judged once at the door. Every verb that names a stored series by its words (a symbol,
//! a group, a `source=` lane) is checked by the rules the store's writes keep before `super::route`'s `dispatch`
//! routes it, so a key the store would refuse to write never becomes a path, an interned symbol or a memo key on a
//! read either. A refused key is answered the store's own query refusal (`RefusalDatahub::StoreQuery`, the frame a
//! write of it answers), worded by the rule, and the connection goes on.
//!
//! The rules are their homes': `vike_paths::store_path::refuse_a_path_hostile_symbol` over a symbol's store name
//! (`vike_paths::store_path::store_name_of_user_name`, as the store files it) and over a group as it is, and
//! `vike_data::store::store_kind::refuse_an_unknown_lane` for a lane. This file only says which words of which verb
//! they judge. [`refuse_a_hostile_series_key`] matches every [`Request`] with no wildcard, so a new verb is
//! classified here before it compiles.

use vike_data::{HistoryStoreError, SeriesId};
use vike_datahub_client::proto::Request;

/// `Err` naming the first word of `request`'s series key a store rule refuses; `Ok` for a request that names none.
pub(super) fn refuse_a_hostile_series_key(request: &Request) -> Result<(), HistoryStoreError> {
    match request {
        Request::LoadBars { symbol, source, .. }
        | Request::ScanQuotes { symbol, source, .. }
        | Request::SeriesDays { symbol, source, .. }
        | Request::StrategyInputBars { symbol, source, .. } => {
            refuse_a_symbol(symbol)?;
            source.as_deref().map_or(Ok(()), refuse_a_lane)
        }
        // Each word below is the `symbol=` leaf of its kind's series.
        Request::ScanTrades { symbol, .. }
        | Request::ScanBookUpdates { symbol, .. }
        | Request::ScanDepth { symbol, .. }
        | Request::ScanCohort { asset: symbol, .. }
        | Request::ScanPerpMetrics { symbol, .. }
        | Request::ScanTexts { collector: symbol, .. }
        | Request::ScanChain { underlying: symbol, .. }
        | Request::ScanFinancialFacts { symbol, .. }
        | Request::ScanInstitutionalHoldings { symbol, .. }
        | Request::ScanTextScores { model_name: symbol, .. }
        | Request::ScanForecasts { symbol, .. }
        | Request::ScanEquity { symbol, .. }
        | Request::ScanExecFills { symbol, .. }
        | Request::ScanExecOrders { symbol, .. }
        | Request::PropertiesAsOf { symbol, .. }
        | Request::ScanProperties { symbol, .. }
        | Request::TradeOrdinal { symbol, .. }
        | Request::StrategyFundingHistory { symbol, .. }
        | Request::StrategySymbolFacts { symbol, .. }
        | Request::StrategyForecasts { symbol, .. }
        | Request::StrategyPerpMetrics { symbol, .. } => refuse_a_symbol(symbol),
        Request::ExecutionSeries { symbol, .. } => {
            symbol.as_deref().map_or(Ok(()), refuse_a_symbol)
        }
        Request::SeriesFacts { id } | Request::SeriesGaps { id } => refuse_an_id(id),
        // No stored series named by a reader's words: a write the store's own write verbs judge (`Backfill`,
        // `ImportExecFills`, the CSV upload, the archive import and download; `SeedSeries`, after its own
        // allowlist, `vike_hub_protocol::wire_ident::validate_seed_symbol`), a running backfill
        // matched by its words (`CancelBackfill`), a removal of LISTED series (`DeleteSeries`), the options chain
        // (its own gate against the served list), a live feed in the venue's spelling (the market-data verbs, the
        // strategy lane), or no series at all.
        Request::Ping
        | Request::Status
        | Request::ListSeries
        | Request::Inventory
        | Request::InventoryOf { .. }
        | Request::Coverage
        | Request::Backfill { .. }
        | Request::ListBackfills
        | Request::CancelBackfill { .. }
        | Request::HistoryChannels
        | Request::GatewayStatus
        | Request::GatewayLinks { .. }
        | Request::CredentialsChanged { .. }
        | Request::ImportArchive(_)
        | Request::FetchArchive(_)
        | Request::SeedSeries { .. }
        | Request::VenueCatalog { .. }
        | Request::OptionsChain { .. }
        | Request::OptionsRefresh { .. }
        | Request::NewsFeed { .. }
        | Request::EconomicCalendar { .. }
        | Request::EquityCalendar { .. }
        | Request::DeleteSeries { .. }
        | Request::MarketDataSubscribe { .. }
        | Request::MarketDataUpdate { .. }
        | Request::StrategyOpen { .. }
        | Request::CsvUpload(_)
        | Request::CsvUploadChunk { .. }
        | Request::CsvUploadEnd
        | Request::SymbolSets
        | Request::SetSymbolSet { .. }
        | Request::DeleteSymbolSet { .. }
        | Request::InstrumentLists
        | Request::InstrumentListsOfVenues { .. }
        | Request::KeptRowsOfVenues { .. }
        | Request::RefreshInstrumentLists { .. }
        | Request::OperatorInstruments { .. }
        | Request::SplitWarnings
        | Request::LiveFamilyTokens
        | Request::ExecutionStreamOpen { .. }
        | Request::ExecutionStreams
        | Request::ExecutionAccountPositions { .. }
        | Request::ImportExecFills { .. } => Ok(()),
    }
}

/// A symbol judged as the store files it: its store name. A saved symbol list's symbols are judged by it too
/// (`super::symbol_sets`).
pub(super) fn refuse_a_symbol(symbol: &str) -> Result<(), HistoryStoreError> {
    let store = vike_paths::store_path::store_name_of_user_name(symbol);
    vike_paths::store_path::refuse_a_path_hostile_symbol(&store).map_err(HistoryStoreError::Query)
}

fn refuse_a_lane(source: &str) -> Result<(), HistoryStoreError> {
    vike_data::store::store_kind::refuse_an_unknown_lane(source).map_err(HistoryStoreError::Query)
}

/// Every word of an id that becomes a directory: its symbol, its group and its lane.
fn refuse_an_id(id: &SeriesId) -> Result<(), HistoryStoreError> {
    refuse_a_symbol(&id.symbol)?;
    if let Some(group) = &id.group {
        vike_paths::store_path::refuse_a_path_hostile_symbol(group)
            .map_err(HistoryStoreError::Query)?;
    }
    id.source.as_deref().map_or(Ok(()), refuse_a_lane)
}
