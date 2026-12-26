//! **Which rule a connection reads under, and what a data-plane request READS** (the research cloud's rows 9.1 and
//! 9.2). The decision itself is `vike_model::DataRule::admits`; this module holds the two facts the hubs must not
//! spell twice: which role takes the box's rule ([`connection_rule`], both hubs' loops), and which kind and provider
//! each verb of this plane touches ([`judge`], the datahub's loop). The backtesthub names its reads by the store
//! verbs instead (`crates/vike-backtesthub/src/backtesthub_server/ruled_store.rs`), the same kinds as here. What a
//! listing names under a rule is the third ([`lists`], [`lists_venue`], [`coverage_listed`]): both hubs leave out
//! what a read of it would be refused, by the same decision.
//!
//! **Only a `backtester` takes the box's rule.** A research-cloud user is never above `backtester` (decision 0288's
//! roles), and the other three are the owner's own devices: the backtesthub's own datahub device is a `reader` that
//! reads for every user, its own connections judged by the backtesthub. A shared key and a key-less hub name no role
//! and read everything, as before the rule.
//!
//! **Not the command table.** Which verb a role may SEND is `crate::proto::command_roles`' (decision 0288's
//! amendment of 2026-12-10); this judges what an ADMITTED read touches, so a `backtester` the table already refuses a
//! verb never reaches it, and a verb the table opens to it (`LoadBars`) is judged by the data it names.

use vike_data::{InstrumentCoverage, SeriesId};
use vike_hub_protocol::access::Role;
use vike_model::{DataRule, RefusalDataRule, SeriesOrigin, StoreKindId, StorePlane};

use crate::proto::Request;

/// **The rule a connection of `role` reads under**, `backtester_rule` being the box's (`config.backtester_closed_data`,
/// open with no row): a `backtester` takes it, every other role and a connection with none (a shared key, a key-less
/// hub) reads everything. EXHAUSTIVE: a new role does not compile here until its author decides.
#[must_use]
pub fn connection_rule(role: Option<Role>, backtester_rule: &DataRule) -> DataRule {
    match role {
        Some(Role::Backtester) => backtester_rule.clone(),
        Some(Role::Reader | Role::Trader | Role::Admin) | None => DataRule::default(),
    }
}

/// **Whether `rule` admits `request`**: the kind each read verb reads and the provider its `venue` word names, judged
/// by `vike_model::DataRule::admits`. EXHAUSTIVE, with no `_` arm: a verb added to [`Request`] does not compile here
/// until its author says what it reads.
pub fn judge(rule: &DataRule, request: &Request) -> Result<(), RefusalDataRule> {
    if rule.is_open() {
        return Ok(());
    }
    // A read of `kind` kept under the `venue=` word `venue` (`None` when the word is no origin of that kind: the store
    // refuses such a read by name, so there is no data to close).
    let read =
        |kind: StoreKindId, venue: &str| rule.admits(kind, SeriesOrigin::of_kind(kind, venue));
    match request {
        Request::LoadBars { venue, .. } | Request::SeedSeries { venue, .. } => {
            read(StoreKindId::Bar, venue)
        }
        Request::ScanQuotes { venue, .. } => read(StoreKindId::Quote, venue),
        Request::ScanTrades { venue, .. } | Request::TradeOrdinal { venue, .. } => {
            read(StoreKindId::Trade, venue)
        }
        Request::ScanBookUpdates { venue, .. } => read(StoreKindId::Book, venue),
        Request::ScanDepth { venue, .. } => read(StoreKindId::Depth, venue),
        Request::ScanCohort { venue, .. } => read(StoreKindId::Cohort, venue),
        Request::ScanPerpMetrics { venue, .. } => read(StoreKindId::PerpMetrics, venue),
        Request::ScanTexts { text_kind, .. } => read(StoreKindId::Text, text_kind),
        Request::ScanTextScores { text_kind, .. } => read(StoreKindId::TextScore, text_kind),
        Request::ScanChain { venue, .. } => read(StoreKindId::Chain, venue),
        Request::ScanFinancialFacts { venue, .. } => read(StoreKindId::FinancialFact, venue),
        Request::ScanInstitutionalHoldings { venue, .. } => {
            read(StoreKindId::InstitutionalHolding, venue)
        }
        // One venue's instrument facts, its catalog's too: what a closed provider's listings leave out
        // ([`lists_venue`]), refused when named.
        Request::PropertiesAsOf { venue, .. }
        | Request::ScanProperties { venue, .. }
        | Request::VenueCatalog { venue } => read(StoreKindId::Properties, venue),
        Request::SeriesDays { venue, kind, .. } => read(kind.unwrap_or(StoreKindId::Bar), venue),
        Request::SeriesFacts { id } | Request::SeriesGaps { id } => {
            rule.admits(id.kind, Some(id.venue))
        }
        // An account's own rows.
        Request::ScanForecasts { venue, .. } => read(StoreKindId::ExecForecast, venue),
        Request::ScanEquity { venue, .. } => read(StoreKindId::Equity, venue),
        Request::ScanExecFills { venue, .. } | Request::ImportExecFills { venue, .. } => {
            read(StoreKindId::ExecFill, venue)
        }
        Request::ScanExecOrders { venue, .. } => read(StoreKindId::ExecOrder, venue),
        Request::ExecutionSeries { venue, .. } => {
            let origin = |kind| venue.as_deref().and_then(|v| SeriesOrigin::of_kind(kind, v));
            rule.admits(StoreKindId::ExecFill, origin(StoreKindId::ExecFill))?;
            rule.admits(StoreKindId::ExecOrder, origin(StoreKindId::ExecOrder))
        }
        // An account's own state, no one kind's rows: closed when any account kind is.
        Request::ExecutionAccountPositions { .. }
        | Request::ExecutionStreams
        | Request::GatewayLinks { .. } => account_state(rule),
        // Liveness and status.
        Request::Ping | Request::Status | Request::GatewayStatus => Ok(()),
        // The catalog: what is kept, never its rows (rows 9.3 and 9.4 decide who lists it; a `backtester`'s lists leave
        // out what its rule closes, `vike-datahub`'s `backtester_view`).
        Request::ListSeries
        | Request::Inventory
        | Request::InventoryOf { .. }
        | Request::Coverage
        | Request::InstrumentLists
        | Request::InstrumentListsOfVenues { .. }
        | Request::KeptRowsOfVenues { .. }
        | Request::SplitWarnings
        | Request::HistoryChannels
        | Request::ListBackfills
        | Request::LiveFamilyTokens
        | Request::SymbolSets => Ok(()),
        // Writes and the operator's lanes, which the command table decides alone (row 9.3): none reads stored rows.
        Request::Backfill { .. }
        | Request::CancelBackfill { .. }
        | Request::CredentialsChanged { .. }
        | Request::ImportArchive(_)
        | Request::FetchArchive(_)
        | Request::DeleteSeries { .. }
        | Request::CsvUpload(_)
        | Request::CsvUploadChunk { .. }
        | Request::CsvUploadEnd
        | Request::SetSymbolSet { .. }
        | Request::DeleteSymbolSet { .. }
        | Request::RefreshInstrumentLists { .. }
        | Request::OperatorInstruments { .. } => Ok(()),
        // Live feeds, cached from the venues and never read from the store.
        Request::OptionsChain { .. }
        | Request::OptionsRefresh { .. }
        | Request::NewsFeed { .. }
        | Request::EconomicCalendar { .. }
        | Request::EquityCalendar { .. }
        | Request::MarketDataSubscribe { .. }
        | Request::MarketDataUpdate { .. } => Ok(()),
        // The tradehub's strategy lane: the `trade` scope, which no person's device holds.
        Request::StrategyOpen { .. }
        | Request::StrategyFundingHistory { .. }
        | Request::StrategyInputBars { .. }
        | Request::StrategySymbolFacts { .. }
        | Request::StrategyForecasts { .. }
        | Request::StrategyPerpMetrics { .. }
        | Request::ExecutionStreamOpen { .. } => Ok(()),
    }
}

/// **Whether `rule` LISTS `id`**: whether it admits a read of it (`vike_model::DataRule::admits`), so a listing (a
/// series list, an inventory) shows a connection nothing it may not read, both hubs alike (the owner's question of
/// 2026-12-14: why see a closed source at all). A read stays refused by the rule on its own: a profile can name a
/// series it was never listed.
#[must_use]
pub fn lists(rule: &DataRule, id: &SeriesId) -> bool {
    rule.admits(id.kind, Some(id.venue)).is_ok()
}

/// **Whether `rule` lists the venue `venue`'s instrument list**: a read of its instrument facts (`properties`, kept
/// under the venue) admitted. A word that names no venue is listed (no provider to close).
#[must_use]
pub fn lists_venue(rule: &DataRule, venue: &str) -> bool {
    let kind = StoreKindId::Properties;
    rule.admits(kind, SeriesOrigin::of_kind(kind, venue)).is_ok()
}

/// **A coverage report as `rule` lists it**: an instrument whose every kind `rule` refuses (a closed provider's) is
/// left out, and a closed kind's days are blanked in the rest (a row keeps every tick kind,
/// `vike_data::InstrumentCoverage::kinds`'s rule).
#[must_use]
pub fn coverage_listed(
    rule: &DataRule,
    mut report: Vec<InstrumentCoverage>,
) -> Vec<InstrumentCoverage> {
    if rule.is_open() {
        return report;
    }
    report.retain_mut(|row| {
        let venue = Some(row.key.venue);
        let mut listed = false;
        for (kind, days) in &mut row.kinds {
            if rule.admits(*kind, venue).is_ok() {
                listed = true;
            } else {
                *days = Default::default();
            }
        }
        listed
    });
    report
}

/// An account's state (its positions, its execution streams, its gateway sessions): refused when `rule` closes any
/// account kind, by the first one it closes.
fn account_state(rule: &DataRule) -> Result<(), RefusalDataRule> {
    StoreKindId::ALL
        .into_iter()
        .filter(|kind| kind.plane() == StorePlane::Account)
        .try_for_each(|kind| rule.admits(kind, None))
}

#[cfg(test)]
#[path = "data_rule_tests.rs"]
mod data_rule_tests;
