//! vike-model — the vike trading core's domain model.
//!
//! Exact ports (origin/main `023d6e8`) of:
//! - `core/model.py`        → `vike_marketdata::Bar` (that crate's, not re-exported here), [`money::position::{Position, Fill, Trade}`]
//! - `core/ticks.py`        → `vike_marketdata::{TickQuote, TickTrade}` (likewise)
//! - `core/fill.py`         → [`money::fill::{compute_fill, FillOutcome}`] (THE cost-basis primitive)
//! - `core/orders.py`       → [`orders::order::OrderResting`] (resting record; the fill-trigger fn,
//!   R1's [`orders::fill_trigger::order_fill_price`], lives here since 2026-07-07 — it was ported
//!   into `vt-sim`, the simulator crate later renamed `vike-backtest`)
//! - `core/order_intent.py` → [`orders::order::{OrderRequest, OrderResting::from_request}`]
//! - `exec/events.py`       → [`events`] (the full event union)
//! - `data/instrument_db.py` (filter row shape) → [`instrument::SymbolProperties`]
//!
//! Plus the [`time::clock::Clock`] trait (Test/Live), the backtest=live seam.
//!
//! The market-data vocabulary (`Bar`, the tick types, `L2Book`, `L2BookUpdate`, `OptionKind`, the
//! consolidator) is `vike-marketdata`'s, and this crate does NOT re-export it: its own signatures
//! name `vike_marketdata::X`, and so does every consumer (one name per symbol; decision 0067's
//! amendment).
//!
//! PARITY RULES (apply to every file in this crate + vike-simulator/vike-execution):
//! - f64 end-to-end, expressions in the SAME order as Python; no `mul_add`, no fast-math.
//! - Exact-zero flat checks stay `== 0.0` where Python has `== 0.0`.
//! - Timestamps are epoch-ms i64 (live events may ADD a recv_ns stamp later; never replace ms).

#![warn(unreachable_pub)]

// Account identity: the multi-account credential-key grammar and the account-tier vocabulary.
pub mod accounts;
// The GUI's appearance words the settings rows store, below the loader and the design system both.
pub mod appearance;
// Who a stored series came from, beside `Venue` and never one of its forms: `DataProvider` (who delivered
// market data), `Feed` (what a series of text is) and `SeriesOrigin` (one of the two, the store's `venue=`
// word). Re-exported at this root.
mod data_sources;
pub mod diagnostic;
// Where an event stood in a gateway's per-account event ring: the ONE cursor the lease wire, the journal and
// the client's duplicate guard share. Re-exported at this root as `EventRingCursor`.
mod event_ring_cursor;
pub mod events;
// How a simulated exchange executes an order, as configuration: the `[exchange]` table a backtest profile and the
// daemon's run part both read (`ProfileExchange`, decision 0327) and the in-bar fill rules (`InBarRules`).
// Re-exported at this root.
mod exchange;
pub mod fair;
pub mod feed_status;
pub mod finite;
pub mod host_build;
pub mod instrument;
// What the journal's archive does at its limit (`JournalArchiveFull`, the `config.journal_archive_full` row's
// words), re-exported at this root.
mod journal_archive;
// An enum of our vocabulary as a trade lease carries it: its variant's place, `[place, payload]` for one with data;
// its derived word everywhere else (`lease_coded_enum!`).
pub mod lease_codes;
// The names a trade lease numbers (a symbol, an account, a label, an asset as the connection's numbers) and their
// field codecs: words everywhere else.
pub mod lease_names;
pub mod market_slippage;
// A strategy mount's id, interned process-wide (`MountId`): its name enters once, its number indexes the core's
// per-mount tables, its bytes are the name's. Re-exported at this root.
mod mount_id;
// Positions and money: cost basis, equity, margin and liquidation, sizing and commissions.
pub mod money;
// A value a peer named that this build may not know, kept with its word (`Named<T>`, `NamedWord`): the observe wire's
// and the read model's one type for it. Re-exported at this root.
mod named;
// Order vocabulary: the request, its client id, how it triggers and fills against a bar, its
// barriers, and whether HALT admits it.
pub mod orders;
// This crate's types as an error's typed params (`vike_errors::AsParam`) and the vocabularies that word a venue's and
// an enum value's code (`VOCABULARIES`, `teach_param_vocabularies`). Re-exported at this root.
mod param_vocabularies;
pub mod params;
pub mod rate_limits;
// The pre-trade risk CONFIGURATION: the gate's limits and the run profile's `[risk]` table (the
// gate itself stays in vike-execution). Named at this root.
pub mod risk;
pub mod run_request;
pub mod scalar;
/// The pure SOURCE SCANNER behind the settings-registry gate and every other gate that reads Rust text
/// (`env::var` sites, map lookups, named calls, comment stripping). It was `vike_ops::scan` until
/// 2026-10-08; it moved here so a gate living in ANY crate can take it as a dev-dependency without
/// taking `vike-ops`. Gated exactly like `strategy::OrderBrokerMock`, for the same reason: test machinery with
/// no production caller, reached as a dev-dependency feature.
#[cfg(any(test, feature = "test-support"))]
pub mod scan;
// A value that never prints: `Secret<T>`, redacting `Debug`, no `Display`, no `Serialize`.
pub mod secret;
// The stored kinds (`StoreKindId`, `StoreKindError`) and whose data each holds, the market's or an
// account's (`StoreKindId::plane`, `StorePlane`). Its names are spelled from this root.
pub mod store_plane;
pub mod strategy;
// The live-stream vocabulary, every name re-exported at this root: the stream-health disclosure every
// layer speaks (`StreamStatus`: the health state machine, the data seam, the datahub market-data wire),
// how far behind the market a stream is (`StreamDelay`: a label, never a gate, decision 0140) and the
// tick-lane words a stream is named by (`StreamLabel`), the lane a subscription is on (`DataLane`) and the word a
// disclosure names (`StreamWord`).
/// The session table's one file (`vike_order_sessions`' `table.rs`), compiled inside this crate for its OWN unit tests
/// alone, whose keys must be this build's types: under `extern crate self as vike_model`, its `vike_model::` paths are
/// this crate. Every other crate links `vike_order_sessions` (decision 0317's amendment of 2026-12-28).
#[cfg(test)]
#[path = "../../vike-order-sessions/src/table.rs"]
// The file's `pub` surface is its crate's: here only the unit tests reach into it, and not all of it.
#[expect(dead_code, unreachable_pub)]
pub(crate) mod order_sessions_table;
mod stream;
/// Test helpers several crates' tests used to copy — gated exactly like `scan` above, for the
/// same reason: test machinery reached as a dev-dependency feature, never production vocabulary.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
extern crate self as vike_model;
// Time: the UTC epoch/label conversions over `vike_utility::calendar` (its own items) and the `Clock`
// seam.
pub mod time;
// What an operator's stop of a strategy does with its position (`UnmountPosition`). Re-exported at this root.
mod unmount_position;
// The venue ROSTER (`Venue`, `VENUES`), what a venue's adapter declares and what its startup
// probes answer, and what a venue tells us: the reconcile report rows and the position words beside
// them. The per-venue tables that iterate the roster are `vike-venues`' (decision 0162).
pub mod venues;
// The word pins of every vocabulary this crate declares through `vike_utility::word_enum!`.
#[path = "word_enum_tests.rs"]
#[cfg(test)]
mod word_enum_tests;

pub use accounts::arming::{ArmingBlock, ArmingBlockWire};
pub use accounts::book_id::BookId;
pub use accounts::credential_presence::CredentialPresence;
pub use accounts::link_session::{LinkPlane, LinkRoute, LinkSessionRow};
pub use accounts::tier::{AccountTier, AccountTierError};
pub use accounts::venue_network::VenueNetwork;
pub use data_sources::data_rule::{DataRule, RefusalDataRule, RefusalDataRuleId};
pub use data_sources::feed::Feed;
pub use data_sources::market::{Exchange, Market, Mic};
pub use data_sources::origin::SeriesOrigin;
pub use data_sources::provider::DataProvider;
pub use diagnostic::Diagnostic;
pub use event_ring_cursor::EventRingCursor;
pub use exchange::in_bar::{InBarExit, InBarOrderFacts, InBarRules};
pub use exchange::profile::{
    PAPER_EXCHANGE_KEYS, ProfileExchange, ProfileExchangeQueueModel, ProfileExchangeQuotes,
    ProfileExchangeResolution, ProfileExchangeWordError,
};
pub use finite::FiniteNumbers;
pub use instrument::SymbolProperties;
pub use instrument::asset_class::AssetClass;
pub use instrument::contract::{
    Contract, ContractCfd, ContractCfdExpiry, ContractCfdProduct, ContractCfdUnderlying,
    ContractCombo, ContractComboKind, ContractComboLeg, ContractEquity, ContractFuture,
    ContractFutureDelivery, ContractFutureFamily, ContractFutureTenor, ContractFx, ContractOption,
    ContractOptionExerciseStyle, ContractPerp, ContractPredictionOutcome, Margining,
};
pub use instrument::key::{
    FeedKey, InstrumentKey, RefusalSeriesKey, RefusalSeriesKeyId, SeriesKey,
};
pub use instrument::polymarket_token_id::{PolymarketTokenId, PolymarketTokenIdError};
pub use instrument::record::{
    Instrument, InstrumentNames, InstrumentNaming, InstrumentRowUnread, InstrumentVenueIds,
    read_instrument_rows,
};
pub use instrument::split::StockSplit;
pub use instrument::tick_scheme::{
    GridTickBands, GridTickScheme, GridTickTier, MAX_GRID_BAND_TABLES, MAX_GRID_TICK_BANDS,
    MAX_GRID_TICK_TIERS, TickSchemeError, round_price_tiered,
};
pub use journal_archive::JournalArchiveFull;
pub use money::commissions::{
    CommissionSchedule, OrderCommissions, commission_round_trip_maker, commission_round_trip_xemm,
};
pub use money::contract_value::{ContractValue, NotionalKind};
pub use money::costs::{
    COST_PARAMS, COST_PARAMS_RETIRED, Commission, CommissionUnit, Costs, SLIPPAGE_TICK_SIZE,
    Slippage, SlippageUnit, is_cost_key, set_axis,
};
pub use money::currency::{
    AccountPerQuote, AccountPerQuoteLeg, QuoteRate, QuoteRateError, commission_in_account,
    currency_asset, currency_code, same_currency,
};
pub use money::equity::{EquitySample, EquitySeries};
pub use money::fill::{
    FillKind, FillOutcome, TradeFold, TradeFoldClose, TradeFoldStep, compute_fill,
    compute_fill_value, held_on_lot,
};
pub use money::ledger::{AccountLedgerBlock, LedgerSums, ledger_sums};
pub use money::lot::{LOT_DUST, Lot, LotClose, close_lots_fifo};
pub use money::margin::{
    amount_to_order, clamp_leverage, free_buying_power, has_sufficient_margin, initial_margin,
    liquidation_price, maintenance_margin,
};
pub use money::margin_mode::{MarginMode, MarginModeSwitch};
pub use money::position::{Fill, FillMode, Position, Trade};
pub use money::slippage::{ProfileEngineSlippage, SlippageModel};
pub use money::trade_closed::{TradeClosedOpenLot, TradeClosedRow};
pub use money::trade_size::{
    RefusalTradeSize, RefusalTradeSizeId, TRADE_SIZE_ATR_DEFAULT, TRADE_SIZE_AXIS_PREFIX,
    TRADE_SIZE_DEFAULT, TRADE_SIZE_HEADER_AT, TRADE_SIZE_RUN_AT, TradeSize, TradeSizeAt,
    TradeSizeChosen, TradeSizeFrom, TradeSizeShort, order_units, order_value, percent_of_equity,
    percent_risk, percent_risk_atr,
};
pub use mount_id::{MountId, mount_id_with};
pub use named::{Named, NamedWord};
pub use orders::cancel::OrderCancelIntent;
pub use orders::client_id::origin::{OrderClientIdOrigin, OrderClientIdOriginError};
pub use orders::client_id::{
    OrderClientId, is_valid_crypto_order_client_id, retired_order_client_id_key,
    retired_order_client_id_refusal,
};
pub use orders::command_refusals::{
    RefusalOrderAccount, RefusalOrderAccountId, RefusalOrderClientId, RefusalOrderClientIdId,
};
pub use orders::drop::{
    OrderDrop, RefusalBacktestFill, RefusalBacktestFillId, RefusalBacktestOrder,
    RefusalBacktestOrderId, RefusalOrderDrop, RefusalOrderDropId,
};
pub use orders::fill_trigger::{
    apply_stop_adjust, limit_part, one_price_bar, order_fill_price, order_fill_price_granular,
    stop_adjust_reached, stop_trigger_reached, trailing_activation_reached,
};
pub use orders::group_note::{
    OrderGroupKind, OrderGroupNote, OrderGroupVerdict, RefusalOrderGroup, RefusalOrderGroupId,
};
pub use orders::halt_admit::{
    ArmingHaltAdmit, HaltAdmit, HaltVerify, effective_halt_admit, halt_admit_arming,
};
pub use orders::intent::{
    ConditionalAdjust, ConditionalIntent, ConditionalKindTerms, OrderIntent, OrderIntentAccount,
    OrderIntentCancels, OrderIntentKind, OrderIntentOnStoppedAccount, OrderIntentPreflight,
    OrderIntentStatus, RebalanceLeg, RebalanceOptions, RebalanceRequest,
};
pub use orders::order::{
    ComboError, ComboErrorId, ContingencyType, ExerciseSpec, LadderSpec, LadderTarget,
    OrderAttributes, OrderBracket, OrderCombo, OrderComboLeg, OrderKind, OrderList, OrderListLeg,
    OrderPeg, OrderPegAnchor, OrderRelease, OrderReleasePrice, OrderReleasePriceSide, OrderRequest,
    OrderRequestPlain, OrderResting, OrderStopAdjust, OrderStopAdjustTo, OrderType, OrderTypeError,
    RELEASE_CANCELED_REASON, RefusalOrderExercise, RefusalOrderExerciseId, TimeInForce,
    TimeInForceError, TriggerBy, attributes_refusal, build_bracket, build_combo, build_ladder,
    build_order_list, combo_legs_cross, combo_net, combo_net_cross, combo_net_from_legs,
    display_refusal, lifetime_refusal, non_finite_refusal, not_finite, order_list_build_refusal,
    order_terms_refusal, price_source, side_from_word, side_word, stop_adjust_refusal,
    time_in_force_deadline, time_in_force_expired,
};
pub use orders::order_side::OrderSide;
pub use orders::own_order::{
    OrderBookOwn, OrderBookOwnEntry, OrderBookOwnQuantityFilter, OrderBookOwnSide,
    OrderBookOwnStatus, OrderBookOwnStatusMask,
};
pub use orders::placement::{OrderPlacement, OrderTerms};
pub use orders::record::{
    LifecycleStep, OrderRecord, OrderStatus, OrderTransitionError, modified_order,
    modified_price_is_trigger, modified_prices,
};
pub use orders::refusals::{
    NoteOrderResized, NoteOrderResizedId, RefusalOrder, RefusalOrderDenial, RefusalOrderDenialId,
    RefusalOrderId, RefusalOrderList, RefusalOrderListId, RefusalOrderTerms, RefusalOrderTermsId,
};
pub use orders::strategy_id::{OrderStrategyId, OrderStrategyIds};
pub use orders::venue_id::OrderVenueId;
pub use param_vocabularies::{VOCABULARIES, teach_param_vocabularies};
pub use rate_limits::{DEFAULT_UTILIZATION, MAX_UTILIZATION, MIN_UTILIZATION, RateLimitConfig};
pub use risk::dead_man::DeadManAction;
pub use risk::grid::{GridFetch, GridSource};
pub use risk::limits::{Grid, PriceCollar, RiskLimits, SymbolGrid, SymbolLimits, SymbolRows};
pub use risk::margin_call::MarginCallConfig;
pub use risk::mount_loss::{MountBudget, MountLossAction};
pub use risk::profile::{
    AccountRules, PROFILE_KEY_RENAMES, ProfileKeyRename, ProfileRisk, ProfileRiskError,
};
pub use risk::submit_ack::{
    DEFAULT_SUBMIT_ACK_CONFIRM_GRACE, DEFAULT_SUBMIT_ACK_TIMEOUT, submit_ack_last_resort,
};
pub use risk::trading_state::TradingState;
pub use risk::trading_status::{
    NotActivePolicy, NotRunningBlock, NotRunningReason, TradingStatus, TradingStatusCause,
    TradingStatusError, TradingStatusLift, TradingStatusScope,
};
pub use scalar::{
    POSITION_TOLERANCE, cap_on_step, closed_or_turned, closing_side, floor_to_step,
    floor_to_step_ulps, gross_notional, is_covered_reduce, is_reducing_direction, nz_step, on_step,
    order_closes_position, order_notional, position_on_lot, reduce_lot, reduce_on_lot,
    reduce_only_room, round_to, round_to_step, sent_on_grid, share_quantity, signed_notional,
    snap_limit, snap_stop,
};
pub use store_plane::{StoreKindError, StoreKindId, StorePlane};
pub use strategy::triple_barrier::{
    PositionControllerParams, TripleBarrier, TripleBarrierHit, TripleBarrierKind,
    evaluate_barriers, evaluate_barriers_at_price, stop_loss_price, take_profit_price,
    time_barrier_hit,
};
pub use strategy::{
    AsParams, BarStep, FeedStatus, FlowToxicity, Forecast, ForecastRow, HorizonMode, InputId,
    KappaMode, LadderLevel, LadderOffsetUnit, LadderParams, LadderSizeProfile, LeverageCeiling,
    OrderBroker, OrderEvent, OrderEventKind, OutsideNames, PriceDomain, QuoteStyle,
    RESERVED_SOURCE_KEY, RefreshTolerance, ReservationModel, RewardParams, SpreadMakerParams,
    SpreadModel, SpreadSource, Strategy, StrategyFailures, StrategyHears, StrategyParams,
    StrategyState, StrategyStateRefusal, SymbolId, SymbolIds, TickMark, ToxicityParams,
    VarianceMode, XemmParams,
};
pub use stream::delay::StreamDelay;
pub use stream::label::StreamLabel;
pub use stream::lane::DataLane;
pub use stream::status::StreamStatus;
pub use stream::word::StreamWord;
pub use time::clock::{Clock, ClockLive, ClockTest, now_ms, now_ms_u64, now_ns, now_us};
pub use time::{
    MS_PER_DAY, MS_PER_DAY_F64, MS_PER_DAY_U64, MS_PER_HOUR, MS_PER_HOUR_F64, MS_PER_HOUR_U64,
    MS_PER_MINUTE, MS_PER_SECOND, MS_PER_WEEK, MarketDayKind, SECONDS_PER_DAY, SECONDS_PER_HOUR,
    SECONDS_PER_MINUTE, epoch_ns_to_utc_date, parse_date_label, parse_utc_timestamp_ms, parse_ymd,
    utc_day, utc_weekday,
};
pub use unmount_position::UnmountPosition;
pub use venues::declaration::{
    ClockDeclarationKind, ClockRisk, VenueAdapterDeclarationView, Withhold,
};
pub use venues::position::{PositionLeg, PositionMode, PositionPrediction, PositionRows};
pub use venues::preflight::{CredentialGap, NetReading, ServerTimeGap};
pub use venues::read::{
    MAX_VENUE_OPEN_ORDERS, MAX_VENUE_POSITIONS, VenueRead, VenueReadAllowance,
    VenueReadAssetBalance, VenueReadBalance, VenueReadKind, VenueReadOpenOrder, VenueReadPosition,
    not_offered_words, open_orders_read,
};
pub use venues::reconcile::{
    ReconcileDivergenceKind, ReconcileDivergenceOrigin, ReconcilePolicyName,
};
pub use venues::report::{FillReport, OrderStatusReport, PositionStatusReport};
pub use venues::{VENUES, Venue};

// The money vocabulary of the currency, money-model and account-position homes.
pub use money::account_position::{AccountPosition, AccountVenuePosition};
pub use money::asset::{Asset, asset_stated, asset_word};
pub use money::currency::{
    AccountCurrency, CONVERSION_HUB, ConversionLeg, ConversionRefusal, ConversionRoute,
    DEFAULT_CURRENCY, DOLLAR_LABELS, FiatQuote, MINOR_UNITS, MinorUnit, USDC, USDT, fiat_code,
    is_dollar_group, ledger_label,
};
pub use money::money_model::{MoneyModel, MoneyModelRefusal};

/// Decode a fixture f64 encoded as a hex bit-pattern string (e.g. "3ff0000000000000").
/// Golden fixtures carry floats as `f64::to_bits` hex so last-ulp divergences are unambiguous.
pub fn f64_from_hex_bits(s: &str) -> Result<f64, std::num::ParseIntError> {
    Ok(f64::from_bits(u64::from_str_radix(s, 16)?))
}

/// Encode an f64 as its hex bit-pattern string (the fixture wire format).
pub fn f64_to_hex_bits(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}
