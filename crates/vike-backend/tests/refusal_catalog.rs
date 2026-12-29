//! **`refusals.json`, the workspace's refusal catalog, checked against the compiled code** (refusal catalog step 4).
//! The catalog holds every refusal id this workspace declares, its ONE text template, the crate that declares it, the
//! outcome of the refused call its table declares (`category`: the macro's `outcome` column, `refused` when unmarked),
//! its `number` and its `params`: what a screen that links no table needs to word a `vike_errors::ErrorCode`
//! (`{"id": <number>, "params": [..]}`) it receives. `number` is the `vike_errors::ErrorId` that code carries, the
//! FNV-1a 64 of the id (`vike_utility::fnv::fnv1a64`), written as a DECIMAL STRING because JavaScript's `JSON.parse`
//! rounds an integer above 2^53; `params` is the variant's field names in declared order (the id enum's `params()`),
//! the order of the code's positional params. A retired row (an id once published, `"retired": true`) states no
//! `category` and no `params`: no code declares it any more.
//!
//! **Written by `just xtask errors-table`** (`xtask/src/errors_table.rs`'s `render_catalog`), the one generator of
//! both catalog files, from every `error_enum!` declaration READ AS TEXT, beside the screens' directory
//! (`crates/vike-errors-table/src/generated/table.rs`); `crates/vike-ops/tests/docs/errors_table_gate.rs` holds both
//! committed files to that render, byte for byte. The committed copy is `crates/vike-mcp/src/refusals.json`: the MCP
//! server compiles it in (`vike_mcp::REFUSAL_CATALOG`, served as `vike://refusals`) and the release copies it beside
//! `cli.json` (`.github/workflows/release.yml`'s docs-data step).
//!
//! **Checked in this crate** because only `vike-backend` (layer 68) links every crate that refuses: the engine, the
//! core, the hubs' clients and the CLI; `vike-docs` at 25 and `vike-mcp` at 35 cannot. What these tests hold:
//! - the copy says what each refusal enum's compiled `ALL` says, the guard that the generator's text reading is right
//!   (`the_committed_catalog_is_the_compiled_enums`);
//! - every `error_enum!` a production file declares is walked by [`declared`] (`every_error_enum_is_walked`);
//! - no id is declared twice, in one enum or across two ([`compiled`]).
//!
//! Whole-file gated on the `vike-trader`, `vike-gatewayhub` and `vike-telegram` features, the three optional edges it
//! names (`vike_trader::refusals::RefusalCliFlagId`, `vike_gatewayhub::refusals::RefusalGatewayhubUrlProbeId`,
//! `vike_telegram::RefusalTelegramId`); the crate's self dev-dependency turns `full`, and so all three, on in every
//! test build.
#![cfg(all(feature = "vike-trader", feature = "vike-gatewayhub", feature = "vike-telegram"))]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};
use vike_tradehub_client::refusals::RefusalTradehubId;
use vike_utility::errors::FailureOutcome;

/// One refusal enum's ids: the id enum's path (its crate and its name), and each id's `word()`, `template()`,
/// declared `failure_outcome()` and `params()`.
struct Declared {
    path: &'static str,
    ids: Vec<(&'static str, &'static str, FailureOutcome, &'static [&'static str])>,
}

fn ids_of<I: Copy + 'static>(
    all: &[I],
    word: fn(I) -> &'static str,
    template: fn(I) -> &'static str,
    outcome: fn(I) -> FailureOutcome,
    params: fn(I) -> &'static [&'static str],
) -> Declared {
    Declared {
        path: std::any::type_name::<I>(),
        ids: all.iter().map(|&id| (word(id), template(id), outcome(id), params(id))).collect(),
    }
}

/// `ids_of` over each id enum's own `ALL`, `word`, `template`, `failure_outcome` and `params`.
macro_rules! walk {
    ($($id:path),+ $(,)?) => {
        vec![$(ids_of(
            &<$id>::ALL,
            <$id>::word,
            <$id>::template,
            <$id>::failure_outcome,
            <$id>::params,
        )),+]
    };
}

/// Every refusal enum of the workspace, by its id enum. A new `error_enum!` is a line here:
/// `every_error_enum_is_walked` fails without it.
fn declared() -> Vec<Declared> {
    walk![
        vike_accesshub::refusals::RefusalAccesshubStartId,
        vike_accesshub::refusals::RefusalDeviceId,
        vike_accesshub::refusals::RefusalTunnelId,
        vike_accesshub::refusals::RefusalWsId,
        vike_alpaca::refusals::RefusalAlpacaCatalogId,
        vike_alpaca::refusals::RefusalAlpacaFeedId,
        vike_alpaca::refusals::RefusalAlpacaNameId,
        vike_alpaca::refusals::RefusalAlpacaOrderId,
        vike_alpaca::refusals::RefusalAlpacaPropertiesId,
        vike_alpaca::refusals::RefusalAlpacaReconcileId,
        vike_alpaca::refusals::RefusalAlpacaStartId,
        vike_alpaca::refusals::RefusalAlpacaStreamId,
        vike_alpaca::refusals::RefusalAlpacaVenueReadId,
        vike_analytics::record::NoteAnalyticsInvalidId,
        vike_analytics::record::NoteAnalyticsLabelId,
        vike_analytics::walkforward::RefusalAnalyticsWalkforwardId,
        vike_aster::refusals::RefusalAsterFeedId,
        vike_aster::refusals::RefusalAsterOrderId,
        vike_backfill::execution_import::RefusalBackfillExecImportId,
        vike_backfill::nse::RefusalBackfillNseId,
        vike_backfill::provider_market::RefusalBackfillProviderMarketId,
        vike_backfill::refusals::RefusalBackfillBinId,
        vike_backfill::refusals::RefusalBackfillVikedataId,
        vike_backfill::venues::dukascopy::market_day::NoteBackfillMarketDaySourceId,
        vike_backfill::venues::dukascopy::market_day::RefusalBackfillMarketDayId,
        vike_backtest::run::data_notes::NoteBacktestDataId,
        vike_backtest::run::data_notes::NoteBacktestEventsCountsId,
        vike_backtest::run::data_notes::NoteBacktestEventsId,
        vike_backtest::run::data_notes::NoteBacktestEventsPlaceId,
        vike_backtest::run::data_notes::NoteBacktestEventsUncomparedId,
        vike_backtest::run::data_notes::NoteBacktestEventsValueId,
        vike_backtest::run::refusals::RefusalBacktestProfileId,
        vike_backtest_vectorized::refusals::NoteBacktestVectorizedId,
        vike_backtest_vectorized::refusals::RefusalBacktestVectorizedId,
        vike_backtesthub::backtesthub_server::NoteBacktesthubJobLimitsId,
        vike_backtesthub::backtesthub_server::user_writes::RefusalUserWriteId,
        vike_backtesthub::strategy_migrate::NoteBacktesthubMigrateReachedId,
        vike_backtesthub::strategy_migrate::RefusalBacktesthubMigrateId,
        vike_backtesthub::study_files::NoteBacktesthubStudyId,
        vike_backtesthub::study_files::NoteBacktesthubStudyNotSavedId,
        vike_backtesthub::study_sandbox::RefusalStudyChannelId,
        vike_backtesthub_client::client::RefusalBacktesthubAuthoringId,
        vike_backtesthub_client::client::RefusalBacktesthubDialId,
        vike_backtesthub_client::client::RefusalBacktesthubMigrateCallId,
        vike_backtesthub_client::refusals::RefusalBacktesthubCurveId,
        vike_backtesthub_client::refusals::RefusalBacktesthubId,
        vike_backtesthub_client::refusals::RefusalBacktesthubLegacyId,
        vike_backtesthub_client::refusals::RefusalBacktesthubRequestId,
        vike_backtesthub_client::refusals::RefusalBacktesthubRunId,
        vike_backtesthub_client::refusals::RefusalBacktesthubSdkId,
        vike_backtesthub_client::refusals::RefusalBacktesthubStrategyFileId,
        vike_backtesthub_client::refusals::RefusalBacktesthubStudyId,
        vike_backtesthub_client::strategy_save::RefusalBacktesthubStrategySaveId,
        vike_binance::refusals::RefusalBinanceAccountId,
        vike_binance::refusals::RefusalBinanceFeedId,
        vike_binance::refusals::RefusalBinanceHistoryId,
        vike_binance::refusals::RefusalBinanceLeverageId,
        vike_binance::refusals::RefusalBinanceListingId,
        vike_binance::refusals::RefusalBinanceModeSwitchId,
        vike_binance::refusals::RefusalBinanceModeId,
        vike_binance::refusals::RefusalBinanceNameId,
        vike_binance::refusals::RefusalBinanceOrderId,
        vike_binance::refusals::RefusalBinancePropertiesId,
        vike_bridge_core::data_client::bus::engine::RefusalDataClientBusId,
        vike_bridge_core::refusals::RefusalBridgeCoreOrderId,
        vike_bridge_core::venue_link::NoteBridgeCoreLinkId,
        vike_bybit::refusals::RefusalBybitAccountId,
        vike_bybit::refusals::RefusalBybitHistoryId,
        vike_bybit::refusals::RefusalBybitLeverageId,
        vike_bybit::refusals::RefusalBybitOrderId,
        vike_bybit::refusals::RefusalBybitSymbolId,
        vike_catalog::RefusalCatalogInstrumentListId,
        vike_catalog::refusals::RefusalCatalogSessionListId,
        vike_catalog::refusals::RefusalCatalogSymbolId,
        vike_trader::refusals::RefusalCliAccessPassId,
        vike_trader::refusals::RefusalCliAccountPlaneId,
        vike_trader::refusals::RefusalCliCloudId,
        vike_trader::refusals::RefusalCliDataPlaneId,
        vike_trader::refusals::RefusalCliFlagId,
        vike_trader::refusals::RefusalCliMountVerbId,
        vike_trader::refusals::RefusalCliOrderLineId,
        vike_trader::refusals::RefusalCliRenameKeysId,
        vike_trader::refusals::RefusalCliRetiredConfigSpellingId,
        vike_trader::refusals::RefusalCliRetiredDataSpellingId,
        vike_trader::refusals::RefusalCliRetiredSpellingId,
        vike_trader::refusals::RefusalCliRetiredTradeSpellingId,
        vike_trader::refusals::RefusalCliStrategyPlaneId,
        vike_client::refusals::RefusalClientBackgroundRunId,
        vike_client::refusals::RefusalClientBacktestCallId,
        vike_client::refusals::RefusalClientCloudId,
        vike_client::refusals::RefusalClientConnectId,
        vike_client::refusals::RefusalClientDeviceKeyId,
        vike_client::refusals::RefusalClientIndicatorListId,
        vike_client::refusals::RefusalClientModifyId,
        vike_client::refusals::RefusalClientNodeAddressId,
        vike_client::refusals::RefusalClientOrderGateId,
        vike_client::refusals::RefusalClientOrderListId,
        vike_client::refusals::RefusalClientPreviewTokenId,
        vike_client::refusals::RefusalClientProfileTemplateId,
        vike_client::refusals::RefusalClientRenamedArgumentId,
        vike_client::refusals::RefusalClientRenamedToolId,
        vike_client::refusals::RefusalClientStrategyFileId,
        vike_client::refusals::RefusalClientSubmitRuleId,
        vike_config::refusals::RefusalConfigId,
        vike_config::refusals::RefusalConfigSettingsWriteId,
        vike_core::FaultCoreId,
        vike_core::NoteCoreDataId,
        vike_core::NoteCoreHealthId,
        vike_core::NoteCoreRestoreBookId,
        vike_core::NoteCoreRestoreDroppedId,
        vike_core::NoteCoreRestoreId,
        vike_core::NoteCoreRestoreKeptId,
        vike_core::NoteCoreRestoreSampleId,
        vike_core::NoteCoreRestoreSeqId,
        vike_core::NoteCoreRestoreSkipId,
        vike_core::NoteCoreRoutingId,
        vike_core::RefusalCoreOrderId,
        vike_core::RefusalCoreDrainId,
        vike_core::RefusalCoreCountBarMountId,
        vike_core::RefusalCoreMountLegId,
        vike_core::RefusalCoreOrphanDropId,
        vike_core::runtime::NoteCoreConditionalId,
        vike_core::runtime::NoteCoreContingencyId,
        vike_core::runtime::NoteCoreHeldStopArmId,
        vike_core::runtime::NoteCoreHeldStopTermId,
        vike_core::runtime::NoteCoreOrderFlowId,
        vike_core::runtime::NoteCoreStrategyDriveId,
        vike_core::replay::NoteCoreJournalCausesId,
        vike_core::replay::NoteCoreJournalCountsId,
        vike_core::replay::NoteCoreJournalEvidenceId,
        vike_core::replay::NoteCoreJournalMovedId,
        vike_core::replay::NoteCoreJournalOutcomeId,
        vike_core::replay::NoteCoreJournalRestoreId,
        vike_core::replay::NoteCoreJournalStampId,
        vike_core::NoteCoreOrderId,
        vike_core::NoteCoreFigureId,
        vike_core::NoteCoreReconCancelId,
        vike_core::NoteCoreRiskId,
        vike_core::RefusalCoreUnlatchId,
        vike_core::NoteCoreMountId,
        vike_core::RefusalCoreMountId,
        vike_core::NoteCoreAccountId,
        vike_core::NoteCoreLivenessId,
        vike_core::NoteCoreVenueResumedId,
        vike_core::RefusalCoreVenueResumeId,
        vike_core::NoteCoreFaultId,
        vike_core::NoteCoreWatchdogId,
        vike_core::NoteCoreEmulatedId,
        vike_core::NoteCoreEmulatedWaitId,
        vike_core::NoteCoreHeldCloseId,
        vike_core::NoteCoreHeldOpenId,
        vike_core::NoteCoreHeldReleaseId,
        vike_core::NoteCoreHeldStopId,
        vike_core::NoteCoreHeldWaitId,
        vike_core::NoteCoreItemId,
        vike_core::NoteCoreReconId,
        vike_core::NoteCoreReconBareId,
        vike_core::NoteCoreReconGapId,
        vike_core::NoteCoreReconHeldId,
        vike_core::NoteCoreReconOutcomeId,
        vike_core::NoteCoreReconWhyId,
        vike_ctrader::history::RefusalCtraderHistoryConfigId,
        vike_ctrader::refusals::RefusalCtraderCatalogId,
        vike_ctrader::refusals::RefusalCtraderCommissionId,
        vike_ctrader::refusals::RefusalCtraderHistoryId,
        vike_ctrader::refusals::RefusalCtraderNameId,
        vike_ctrader::refusals::RefusalCtraderOrderId,
        vike_ctrader::refusals::RefusalCtraderPropertiesId,
        vike_ctrader::refusals::RefusalCtraderRateId,
        vike_ctrader::refusals::RefusalCtraderReconcileId,
        vike_ctrader::refusals::RefusalCtraderStartId,
        vike_ctrader::refusals::RefusalCtraderVenueReadId,
        vike_ctrader::refusals::NoteCtraderLinkId,
        vike_data::refusals::RefusalDataId,
        vike_data::store::removal::RefusalDataRemovalId,
        vike_data::store::removal::RefusalDataSelectorId,
        vike_datahub::recorder::RefusalDatahubRecorderProfileId,
        vike_datahub_client::client::data_ops::RefusalDatahubDeleteId,
        vike_datahub_client::refusals::RefusalDatahubId,
        vike_deribit::execution::combo::ComboMapErrorId,
        vike_deribit::refusals::RefusalDeribitClockId,
        vike_deribit::refusals::RefusalDeribitContractId,
        vike_deribit::refusals::RefusalDeribitFeedId,
        vike_deribit::refusals::RefusalDeribitForeignId,
        vike_deribit::refusals::RefusalDeribitHistoryId,
        vike_deribit::refusals::RefusalDeribitNameId,
        vike_deribit::refusals::RefusalDeribitOptionsId,
        vike_deribit::refusals::RefusalDeribitOrderId,
        vike_deribit::refusals::RefusalDeribitPropertiesId,
        vike_deribit::refusals::RefusalDeribitReconcileId,
        vike_deribit::refusals::RefusalDeribitVenueReadId,
        vike_dukascopy::RefusalDukascopyId,
        vike_dukascopy::refusals::RefusalDukascopyHistoryId,
        vike_dukascopy::refusals::RefusalDukascopyOrderId,
        vike_dukascopy::refusals::RefusalDukascopyPriceLaneId,
        vike_dukascopy::refusals::RefusalDukascopyPropertiesId,
        vike_dukascopy::refusals::RefusalDukascopyRateId,
        vike_dukascopy::refusals::RefusalDukascopyReconcileId,
        vike_dukascopy::refusals::RefusalDukascopyStartId,
        vike_dukascopy::refusals::NoteDukascopyLinkId,
        vike_execution::emulated::OrderEmulationEndedId,
        vike_execution::emulated::RefusalOrderEmulationId,
        vike_execution::emulated::OrderEmulationUnderMinimumId,
        vike_execution::emulated::chase::OrderEmulationChaseStopId,
        vike_execution::emulated::iceberg::OrderEmulationIcebergStopId,
        vike_execution::execution_engine::FillDropId,
        vike_execution::execution_engine::RefusalExecutionOrderId,
        vike_execution::rebalance::RebalanceBrokenId,
        vike_execution::rebalance::RebalanceEndedId,
        vike_execution::rebalance::RebalanceLegDeniedId,
        vike_execution::recon::NoteExecutionReconForeignId,
        vike_execution::recon::NoteExecutionReconHoldId,
        vike_execution::recon::NoteExecutionReconId,
        vike_execution::recon::NoteExecutionReconJournalId,
        vike_execution::recon::NoteExecutionReconTermsId,
        vike_execution::recon::NoteExecutionReconWhatId,
        vike_fills::refusals::RefusalFillsCostId,
        vike_fxcm::refusals::RefusalFxcmArchiveFileId,
        vike_fxcm::refusals::RefusalFxcmCatalogId,
        vike_fxcm::refusals::RefusalFxcmHistoryId,
        vike_fxcm::refusals::RefusalFxcmOrderId,
        vike_fxcm::refusals::RefusalFxcmPriceId,
        vike_fxcm::refusals::FaultFxcmSessionId,
        vike_fxcm::refusals::RefusalFxcmSubscribeId,
        vike_fxcm::refusals::RefusalFxcmSymbolId,
        vike_fxcm::refusals::RefusalFxcmVenueReadId,
        vike_fxcm::refusals::NoteFxcmLinkId,
        vike_gatewayhub::refusals::RefusalGatewayhubGridStartId,
        vike_gatewayhub::refusals::RefusalGatewayhubUrlProbeId,
        vike_gatewayhub::refusals::NoteGatewayhubGridCureId,
        vike_gatewayhub_client::refusals::RefusalGatewayhubId,
        vike_gatewayhub_client::refusals::RefusalGatewayhubKeyWriteId,
        vike_gatewayhub_client::refusals::RefusalGatewayhubTradeId,
        vike_hub_protocol::call::RefusalHubAccessId,
        vike_hub_protocol::device::RefusalDoorAddressId,
        vike_hub_protocol::pass::RefusalPassId,
        vike_hub_protocol::refusal::RefusalHubLoopId,
        vike_hub_protocol::slots::RefusalDialSlotId,
        vike_hyperliquid::refusals::RefusalHyperliquidAccountId,
        vike_hyperliquid::refusals::RefusalHyperliquidCatalogId,
        vike_hyperliquid::refusals::RefusalHyperliquidFeedId,
        vike_hyperliquid::refusals::RefusalHyperliquidHistoryId,
        vike_hyperliquid::refusals::RefusalHyperliquidLeverageId,
        vike_hyperliquid::refusals::RefusalHyperliquidOrderId,
        vike_hyperliquid::refusals::RefusalHyperliquidPropertiesId,
        vike_hyperliquid::refusals::RefusalHyperliquidReconcileId,
        vike_hyperliquid::refusals::RefusalHyperliquidVenueReadId,
        vike_ibkr::refusals::RefusalIbkrConfigId,
        vike_ibkr::refusals::RefusalIbkrOrderId,
        vike_ibkr::refusals::RefusalIbkrReadId,
        vike_ibkr::refusals::RefusalIbkrSymbolId,
        vike_ibkr::refusals::RefusalIbkrVenueReadId,
        vike_ibkr::refusals::NoteIbkrLinkId,
        vike_ig::refusals::RefusalIgHistoryId,
        vike_ig::refusals::RefusalIgLoginId,
        vike_ig::refusals::RefusalIgOrderId,
        vike_ig::refusals::RefusalIgPricesId,
        vike_ig::refusals::RefusalIgRateId,
        vike_ig::refusals::RefusalIgSymbolId,
        vike_ig::refusals::RefusalIgVenueReadId,
        vike_ig::refusals::NoteIgLinkId,
        vike_journal::JournalPositionUnknownCauseId,
        vike_journal::JournalReportsUnverifiedCauseId,
        vike_journal::NoteJournalCorruptId,
        vike_journal::RefusalJournalIoId,
        vike_model::ComboErrorId,
        vike_model::NoteOrderResizedId,
        vike_model::RefusalBacktestFillId,
        vike_model::RefusalBacktestOrderId,
        vike_model::RefusalOrderDenialId,
        vike_model::RefusalOrderDropId,
        vike_model::RefusalOrderGroupId,
        vike_model::RefusalOrderId,
        vike_model::RefusalOrderTermsId,
        vike_model::RefusalOrderListId,
        vike_model::RefusalOrderClientIdId,
        vike_model::RefusalTradeSizeId,
        vike_model::RefusalOrderAccountId,
        vike_model::RefusalOrderExerciseId,
        vike_model::RefusalDataRuleId,
        vike_model::RefusalSeriesKeyId,
        vike_oanda::RefusalOandaHistoryTokenId,
        vike_oanda::refusals::RefusalOandaCandleId,
        vike_oanda::refusals::RefusalOandaCatalogId,
        vike_oanda::refusals::RefusalOandaFeedId,
        vike_oanda::refusals::RefusalOandaGridId,
        vike_oanda::refusals::RefusalOandaHistoryId,
        vike_oanda::refusals::RefusalOandaOrderId,
        vike_oanda::refusals::RefusalOandaPropertiesId,
        vike_oanda::refusals::RefusalOandaRateId,
        vike_oanda::refusals::RefusalOandaReconcileId,
        vike_oanda::refusals::RefusalOandaSeedId,
        vike_oanda::refusals::RefusalOandaVenueReadId,
        vike_okx::refusals::RefusalOkxAccountId,
        vike_okx::refusals::RefusalOkxHistoryId,
        vike_okx::refusals::RefusalOkxInstrumentId,
        vike_okx::refusals::RefusalOkxLeverageId,
        vike_okx::refusals::RefusalOkxModeSwitchId,
        vike_okx::refusals::RefusalOkxModeId,
        vike_okx::refusals::RefusalOkxMountId,
        vike_okx::refusals::RefusalOkxOrderId,
        vike_okx::refusals::RefusalOkxPropertiesId,
        vike_okx::refusals::RefusalOkxSignId,
        vike_paper::refusals::RefusalPaperOrderId,
        vike_polymarket::refusals::RefusalPolymarketChainId,
        vike_polymarket::refusals::RefusalPolymarketEgressId,
        vike_polymarket::refusals::RefusalPolymarketFeedId,
        vike_polymarket::refusals::RefusalPolymarketL2Id,
        vike_polymarket::refusals::RefusalPolymarketMarketRefId,
        vike_polymarket::refusals::RefusalPolymarketOrderId,
        vike_polymarket::refusals::RefusalPolymarketPropertiesId,
        vike_polymarket::refusals::RefusalPolymarketReadId,
        vike_polymarket::refusals::RefusalPolymarketRedeemId,
        vike_polymarket::refusals::RefusalPolymarketRulesId,
        vike_polymarket::refusals::RefusalPolymarketStartId,
        vike_polymarket::refusals::RefusalPolymarketVenueReadId,
        vike_rhai::refusals::RefusalRhaiDefaultsId,
        vike_rhai::refusals::RefusalRhaiNameId,
        vike_rhai::refusals::RefusalRhaiScriptId,
        vike_rhai::refusals::RefusalRhaiSizeId,
        vike_risk::RefusalExecutionRiskId,
        vike_simulator::NoteSimulatorDataId,
        vike_strategy_builder::builder::RefusalBuilderCallerId,
        vike_strategy_builder::builder::RefusalBuilderDeviceId,
        vike_strategy_builder::builder::RefusalBuilderStartId,
        vike_strategy_builder::client::RefusalBuilderBuildRequestId,
        vike_strategy_builder::render::RefusalBuilderBuildId,
        vike_strategy_sandbox::refusals::RefusalSandboxId,
        vike_studio_core::cost_model::NoteStudioCostModelId,
        vike_study_runner::study_dispatch::RefusalStudyLearnerId,
        vike_tactics::refusals::RefusalTacticsNameId,
        vike_tactics::refusals::RefusalTacticsOrderId,
        vike_tactics::refusals::RefusalTacticsSavedId,
        vike_telegram::RefusalTelegramId,
        vike_tradehub::refusals::NoteTradehubBalanceHoldId,
        vike_tradehub::refusals::NoteTradehubOwnMarkId,
        vike_tradehub::refusals::NoteTradehubStreamId,
        vike_tradehub::refusals::RefusalTradehubAccountRestartId,
        vike_tradehub::refusals::RefusalTradehubAccountVerbId,
        vike_tradehub::refusals::RefusalTradehubAdapterStartId,
        vike_tradehub::refusals::RefusalTradehubCommandId,
        vike_tradehub::refusals::RefusalTradehubDoorId,
        vike_tradehub::refusals::RefusalTradehubLimitId,
        vike_tradehub::refusals::RefusalTradehubMountFileId,
        vike_tradehub::refusals::RefusalTradehubMountProfileId,
        vike_tradehub::refusals::RefusalTradehubMountVerbId,
        vike_tradehub::refusals::RefusalTradehubNotRunningId,
        vike_tradehub::refusals::RefusalTradehubSessionId,
        vike_tradehub::refusals::RefusalTradehubSettingsId,
        vike_tradehub::refusals::RefusalTradehubSymbolId,
        vike_tradehub::refusals::RefusalTradehubVenueReadId,
        vike_tradehub::link_notes::NoteTradehubLinkId,
        vike_tradehub::link_notes::NoteTradehubPriceLinkId,
        vike_tradehub_core::RefusalTradehubCoreMountId,
        vike_tradehub_core::remote_strategy::NoteTradehubCoreSandboxId,
        vike_tradehub_core::remote_strategy::RefusalTradehubCoreSandboxId,
        vike_venues::refusals::RefusalVenuesOrderId,
        vike_venues::venue_caps::PreflightDenyId,
        vike_venues::venue_modify_mode::NoteVenuesModifyModeId,
        RefusalTradehubId,
    ]
}

/// The crate an id enum's path names: its first segment, as the package spells it.
fn crate_of(path: &str) -> String {
    path.split("::").next().unwrap_or_default().replace('_', "-")
}

/// The id enum's own name: its path's last segment.
fn name_of(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or_default()
}

/// What a call refused with the id DID, as the catalog spells it: the outcome its table declares
/// (`vike_errors::error_enum!`'s `outcome` column, `failure_outcome()`), stated for every live id. A retired id
/// states none: no code declares it any more.
fn category_of(outcome: FailureOutcome) -> &'static str {
    match outcome {
        FailureOutcome::NotSent => "not_sent",
        FailureOutcome::OutcomeUnknown => "outcome_unknown",
        FailureOutcome::NotNow => "not_now",
        FailureOutcome::Refused => "refused",
    }
}

/// Every live row the compiled enums say, by id: `{category, crate, id, number, params, template}`, `number` the
/// FNV-1a 64 of the id (`vike_utility::fnv::fnv1a64`, what the macro's `error_code()` sends) as a decimal string.
/// Panics on an id declared twice.
fn compiled() -> BTreeMap<&'static str, Value> {
    let mut rows = BTreeMap::new();
    for enumeration in declared() {
        let krate = crate_of(enumeration.path);
        for (id, template, outcome, params) in enumeration.ids {
            let row = json!({
                "category": category_of(outcome),
                "crate": krate,
                "id": id,
                "number": vike_utility::fnv::fnv1a64(id.as_bytes()).to_string(),
                "params": params,
                "template": template,
            });
            if let Some(first) = rows.insert(id, row) {
                panic!(
                    "the id {id} is declared twice ({} and {krate}): an id names ONE refusal",
                    first["crate"]
                );
            }
        }
    }
    rows
}

/// The committed copy says what the compiled enums say: its live rows are exactly the compiled ids, each with the
/// same template, category, crate, number and params, and no retired row is an id the code declares. The writer
/// (`xtask/src/errors_table.rs`) reads the declarations as TEXT; this is the guard that it reads them right.
#[test]
fn the_committed_catalog_is_the_compiled_enums() {
    let compiled: BTreeMap<&str, Value> = compiled();
    let catalog: Value =
        serde_json::from_str(vike_mcp::REFUSAL_CATALOG).expect("a catalog is JSON");
    let mut committed = BTreeMap::new();
    let mut retired_but_declared = Vec::new();
    for row in catalog["refusals"].as_array().expect("a catalog carries `refusals`") {
        let id = row["id"].as_str().expect("every row has an id");
        if row["retired"] == true {
            if compiled.contains_key(id) {
                retired_but_declared.push(id);
            }
        } else {
            committed.insert(id, row);
        }
    }
    assert!(
        retired_but_declared.is_empty(),
        "retired rows the code still declares: {retired_but_declared:?}"
    );
    let differing: Vec<String> = compiled
        .keys()
        .copied()
        .chain(committed.keys().copied().filter(|id| !compiled.contains_key(*id)))
        .filter(|id| compiled.get(*id) != committed.get(*id).copied())
        .map(|id| {
            format!("{id}: compiled {:?}, committed {:?}", compiled.get(id), committed.get(id))
        })
        .collect();
    assert!(
        differing.is_empty(),
        "crates/vike-mcp/src/refusals.json is not what the compiled refusal enums say ({} ids; the first: {:?}): \
         re-render it with `just xtask errors-table`; if it stays red, `xtask/src/errors_table.rs` misreads a \
         declaration",
        differing.len(),
        differing.first()
    );
}

/// Every id enum a PRODUCTION file declares through `error_enum!` (`enum X with ids XId {`). Test code is left out:
/// a `tests/` directory, a `tests.rs` or `*_tests.rs` file; so is a comment line and the macro's own `$id` pattern.
fn declared_in_source() -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut directories = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("..")];
    while let Some(directory) = directories.pop() {
        let entries = std::fs::read_dir(&directory)
            .unwrap_or_else(|e| panic!("cannot list {}: {e}", directory.display()));
        for entry in entries {
            let path = entry.expect("a directory entry").path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            if path.is_dir() {
                if !matches!(name.as_str(), "tests" | "target" | "node_modules") {
                    directories.push(path);
                }
                continue;
            }
            if !name.ends_with(".rs") || name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
            for line in text.lines().map(str::trim_start).filter(|line| !line.starts_with("//")) {
                if let Some((head, tail)) = line.split_once(" with ids ")
                    && head.contains("enum ")
                {
                    let id: String = tail
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    if !id.is_empty() {
                        found.insert(id);
                    }
                }
            }
        }
    }
    found
}

/// Both ways: every refusal enum the workspace declares is walked, and every walked one is found by the scan (a scan
/// that found nothing would pass the first half alone).
#[test]
fn every_error_enum_is_walked() {
    let walked: BTreeSet<String> =
        declared().iter().map(|enumeration| name_of(enumeration.path).to_string()).collect();
    assert_eq!(
        declared_in_source(),
        walked,
        "the id enums `error_enum!` declares (left) and the ones `declared` walks (right) differ: a new refusal \
         enum is a line in `declared`"
    );
}
