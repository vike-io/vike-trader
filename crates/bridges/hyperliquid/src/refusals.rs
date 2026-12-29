//! hyperliquid's refusals, declared once (`vike_errors::error_enum!`, decision 0301): each has its id and its ONE
//! text, and code and tests decide on the variant, never on the words. Every id is published in the workspace's
//! `refusals.json` (`crates/vike-backend/tests/refusal_catalog.rs`).
//!
//! A refusal leaves this crate as its text where the shared seam carries a `String`
//! (`vike_bridge_core::symbol_properties::SymbolPropertiesListSpec::symbol_refusal` and `SymbolPropertiesError`,
//! `vike_data::source::SourceError`, the gatewayhub's leverage lane, `venue_read`, the reconcile client): its
//! `Display`, byte for byte the words it had before it was typed. The venue's OWN words (an `/exchange` refusal, `crate::execution::event_mapper`'s status words) and another
//! crate's (`vike_venues::venue_urls::UrlRefusal`, the kept list's words) are not here: they travel in a hole.
//!
//! The enums sit outside the `execution` gate, so a feeds-only build declares every id too.

use vike_model::{AssetClass, USDC};

vike_errors::error_enum! {
    /// Why a symbol the gatewayhub asks this venue's facts of is not admitted
    /// (`crate::symbol_properties::SymbolPropertiesListSpecHyperliquid`, decisions 0218 and 0290). `not_answered` is
    /// the gatewayhub's own head (`vike_bridge_core::symbol_properties::SymbolPropertiesWords`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalHyperliquidProperties with ids RefusalHyperliquidPropertiesId {
        /// The venue's wire name `@N` of a spot pair, refused by its shape before any read.
        WireName { not_answered: &'static str, symbol: String } => "hyperliquid.properties.wire_name":
            "{not_answered}: hyperliquid `{symbol}` is the venue's wire name of a spot pair; write the pair's base \
             and quote (for example HYPEUSDC)",
        /// No kept row (or two) answers the USER name; `why` is the kept list's words.
        NoKeptRow { not_answered: &'static str, why: String } => "hyperliquid.properties.no_kept_row":
            "{not_answered}: hyperliquid {why}",
        /// A perpetual the venue has delisted.
        Delisted { symbol: String } => "hyperliquid.properties.delisted":
            "hyperliquid: `{symbol}` is delisted; no order can open on it",
        /// A spot pair quoted in another token than USDC.
        SpotNotUsdcQuoted { symbol: String, quote: String } => "hyperliquid.properties.spot_not_usdc_quoted":
            "hyperliquid: `{symbol}` is quoted in {quote}, and only a pair quoted in {USDC} is admitted (the \
             engine's ledger is one currency)",
        /// A row of a class that is neither a perpetual nor a spot pair.
        NeitherPerpNorSpot { not_answered: &'static str, symbol: String } =>
            "hyperliquid.properties.neither_perp_nor_spot":
            "{not_answered}: hyperliquid `{symbol}` is neither a perpetual nor a spot pair",
    }
}

vike_errors::error_enum! {
    /// Why a candle or funding history read (`crate::history`) has no answer: a store name no kept row stores
    /// (nothing was asked), or a page the venue did not answer.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalHyperliquidHistory with ids RefusalHyperliquidHistoryId {
        /// No kept row (or two) is stored under the series' store name; `why` is the kept list's words.
        UnstoredName { why: String } => "hyperliquid.history.unstored_name":
            "hyperliquid history: {why}; nothing was asked of the venue",
        /// A `candleSnapshot` page failed; `why` is the transport's words.
        CandlesUnread { coin: String, interval: String, why: String } => "hyperliquid.history.candles_unread":
            "hyperliquid candleSnapshot {coin} {interval}: {why}",
        /// A `fundingHistory` page failed; `why` is the transport's words.
        FundingUnread { why: String } => "hyperliquid.history.funding_unread": "fundingHistory: {why}",
    }
}

vike_errors::error_enum! {
    /// Why a market-data stream is not subscribed (`crate::feed::HyperliquidBus`): nothing was sent, and the
    /// raw name is never subscribed as a coin (audit flag HL-3).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalHyperliquidFeed with ids RefusalHyperliquidFeedId {
        /// A mark lane of a spot pair: the venue states no mark for one.
        SpotHasNoMark { symbol: String } => "hyperliquid.feed.spot_has_no_mark":
            "hyperliquid: `{symbol}` is a spot pair, and the venue states no mark price for one",
        /// A lossless book lane: `l2Book` is a full snapshot every frame.
        BookSnapshotOnly => "hyperliquid.feed.book_snapshot_only": "hyperliquid l2Book is snapshot-only",
        /// The loaded list holds no row of the user name; `fix` is `; <the refresh's words>` or empty.
        NoInstrument { symbol: String, fix: String } => "hyperliquid.feed.no_instrument":
            "hyperliquid: `{symbol}` names no instrument of the venue's list (decision 0290's names: a perpetual \
             `BTCUSDC.P`, a spot pair `HYPEUSDC`){fix}; nothing was subscribed",
        /// The list the coin is read off was not loaded within the lane's wait.
        ListNotLoaded { symbol: String, wait_ms: u128 } => "hyperliquid.feed.list_not_loaded":
            "hyperliquid: `{symbol}`'s wire coin is read off the venue's list (meta, spotMeta), which this feed has \
             not loaded within {wait_ms} ms; nothing was subscribed",
    }
}

vike_errors::error_enum! {
    /// Why an operator's ask of the account (its leverage cap, `crate::account::leverage`; its read,
    /// `crate::reconcile::venue_read`) has no answer: no key, an unusable one, a book the venue did not name, or a
    /// keyless `/info` read that failed. And why an order is refused for the account's wallets
    /// (`crate::reconcile::WalletGuard`): the product its mount's balance figure does not read.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalHyperliquidAccount with ids RefusalHyperliquidAccountId {
        /// The account holds no `PRIVATE_KEY`: nothing was asked.
        NoKey => "hyperliquid.account.no_key": "the account holds no hyperliquid key",
        /// The key does not parse; `why` is the signer's words, which carry no character of the key.
        KeyUnusable { why: String } => "hyperliquid.account.key_unusable": "the account's key is unusable ({why})",
        /// The venue's `userRole` did not confirm the book the key trades: never a read of the agent's empty one.
        MasterUnconfirmed => "hyperliquid.account.master_unconfirmed":
            "the venue did not confirm which account this key trades for",
        /// A read failed; `what` names it (`meta`, `activeAssetData`, `frontendOpenOrders`), `why` is the
        /// transport's words.
        Unread { what: &'static str, why: String } => "hyperliquid.account.unread": "{what} could not be read: {why}",
        /// An OPENING order on the product the mount is not (a spot buy on a perpetual mount, a perpetual on a spot
        /// mount), on an account whose mode (`userAbstraction`) was not read as unified: two wallets, of which the
        /// engine's figure reads the mount's alone. An unread mode refuses too (fail closed).
        OtherWallet { symbol: String } => outcome NotSent, "hyperliquid.account.other_wallet":
            "hyperliquid: `{symbol}` trades from the account's other wallet: the account's mode (userAbstraction) is \
             not read as unified, so this engine trades only the product it is mounted on, and an opening order on \
             the other is refused (a spot sell, and a perpetual's reduce-only order, still go); nothing was sent. \
             Mount `{symbol}` as a second account, or make the venue account unified",
    }
}

vike_errors::error_enum! {
    /// Why the gatewayhub's leverage lane has no cap for a coin (`crate::account::leverage`, decision 0181): a coin
    /// the engine cannot margin cross, or an answer of a shape the reader does not know, never a guess.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalHyperliquidLeverage with ids RefusalHyperliquidLeverageId {
        /// `meta` lists no core perpetual of that coin.
        NotListed { coin: String } => "hyperliquid.leverage.not_listed":
            "hyperliquid lists no core perpetual `{coin}` (meta)",
        /// The coin is delisted.
        Delisted { coin: String } => "hyperliquid.leverage.delisted": "hyperliquid has delisted `{coin}`",
        /// The coin trades isolated only (`onlyIsolated`, `strictIsolated`, `noCross`).
        IsolatedOnly { coin: String } => "hyperliquid.leverage.isolated_only":
            "`{coin}` can only be traded isolated; the engine margins cross",
        /// `meta` states no `maxLeverage` of at least 1.
        NoMaxLeverage { coin: String } => "hyperliquid.leverage.no_max_leverage":
            "meta carries no usable maxLeverage for `{coin}`",
        /// `activeAssetData` carries no `leverage` object.
        NoLeverage { coin: String } => "hyperliquid.leverage.no_leverage":
            "activeAssetData carries no leverage for `{coin}`",
        /// The account holds the coin at a leverage that is not cross.
        NotCross { coin: String } => "hyperliquid.leverage.not_cross":
            "this account holds a non-cross leverage on `{coin}`; the engine margins cross, so set it to cross on \
             the venue first",
        /// The cross leverage carries no figure of at least 1.
        NoCrossLeverage { coin: String } => "hyperliquid.leverage.no_cross_leverage":
            "activeAssetData carries no usable cross leverage for `{coin}`",
        /// No core perpetual of `meta` is named the USER name; `fix` is `; <the refresh's words>` or empty.
        NoPerpetualNamed { symbol: String, fix: String } => "hyperliquid.leverage.no_perpetual_named":
            "hyperliquid lists no core perpetual named `{symbol}` (meta){fix}",
    }
}

vike_errors::error_enum! {
    /// Why an operator's read of the account (`crate::reconcile::venue_read`) has no answer in the venue's reply.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalHyperliquidVenueRead with ids RefusalHyperliquidVenueReadId {
        /// The balance read answered no figure.
        NoBalance => "hyperliquid.venue_read.no_balance": "hyperliquid states no balance for this account",
        /// `frontendOpenOrders` answered something other than a list.
        NotAList => "hyperliquid.venue_read.not_a_list": "hyperliquid's frontendOpenOrders answer is not a list",
        /// `spotClearinghouseState` answered no `balances` array, so the spot wallet's coins cannot be listed.
        SpotBalancesNotAList => "hyperliquid.venue_read.spot_balances_not_a_list":
            "spotClearinghouseState: expected a `balances` array",
    }
}

vike_errors::error_enum! {
    /// Why the venue's listing (`crate::catalog::CatalogProviderHyperliquid`) has no answer: a class this venue lists
    /// none of (`crate::config::unlisted_class`: the catalog, the grid and the reconcile reads branch on `CryptoPerp`
    /// (`meta`) and `CryptoSpot` (`spotMeta`) only), or a keyless `/info` read of the listing that failed.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalHyperliquidCatalog with ids RefusalHyperliquidCatalogId {
        /// Any other class, named.
        UnlistedClass { class: AssetClass } => "hyperliquid.catalog.unlisted_class":
            "hyperliquid lists no {class:?} instrument: its classes are CryptoPerp (meta) and CryptoSpot (spotMeta)",
        /// A listing read failed; `what` names it (`perpDexs read`, `meta/spotMeta load`), `why` is the transport's
        /// words.
        Unread { what: &'static str, why: String } => "hyperliquid.catalog.unread": "hyperliquid {what}: {why}",
    }
}

vike_errors::error_enum! {
    /// Why the reconcile client reads no commission schedule for the mount (`crate::reconcile`'s `read_commission_rates`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalHyperliquidReconcile with ids RefusalHyperliquidReconcileId {
        /// A HIP-3 builder-dex perpetual: its commission scale is stated by no documented read.
        Hip3Fee { symbol: String } => "hyperliquid.reconcile.hip3_fee":
            "{symbol} is a HIP-3 builder-dex perpetual: its fee is the account's perp rate times the deployer's fee \
             scale (1+s under 1, 2s from 1, a tenth in growth mode), which no read this bridge makes states, so the \
             account's core perp rate is not reported as its fee schedule",
    }
}

vike_errors::error_enum! {
    /// Why an order, a cancel or a modify is refused in this bridge's own words (`crate::execution::state`,
    /// `crate::execution::order_wire`, `crate::account::modes`, `crate::execution::event_mapper`,
    /// `crate::execution::confirm`; decision 0319): an event's `error` is the refusal's `checked_error()`. The venue's own words, with no sentence of ours around them, are
    /// `vike_bridge_core::refusals::RefusalBridgeCoreOrder`'s `Said`.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalHyperliquidOrder with ids RefusalHyperliquidOrderId {
        /// An order whose side is neither a buy nor a sell.
        SideZero => outcome NotSent, "hyperliquid.order.side_zero": "order side is 0 (neither buy nor sell)",
        /// A coin the testnet's universe lacks.
        UnknownSymbolTestnet { symbol: String } => outcome NotSent, "hyperliquid.order.unknown_symbol_testnet":
            "unknown symbol {symbol}: Hyperliquid's testnet list has no such coin (the network this account trades \
             on; the testnet list is not mainnet's)",
        /// [`RefusalHyperliquidOrder::UnknownSymbolTestnet`] of a universe that read no stored names; `why` is
        /// `crate::instrument::symbology::Symbology::why_unnamed`'s.
        /// shortcut: `why` is a sentence of ours as text (the symbology keeps it as a `String`); type it with its
        /// producer.
        UnknownSymbolTestnetUnnamed { symbol: String, why: String } => outcome NotSent,
            "hyperliquid.order.unknown_symbol_testnet_unnamed":
            "unknown symbol {symbol}: Hyperliquid's testnet list has no such coin (the network this account trades \
             on; the testnet list is not mainnet's); {why}",
        /// A coin the mainnet's universe lacks.
        UnknownSymbolMainnet { symbol: String } => outcome NotSent, "hyperliquid.order.unknown_symbol_mainnet":
            "unknown symbol {symbol}: Hyperliquid's mainnet list has no such coin (the network this account trades \
             on)",
        /// [`RefusalHyperliquidOrder::UnknownSymbolMainnet`] of a universe that read no stored names.
        UnknownSymbolMainnetUnnamed { symbol: String, why: String } => outcome NotSent,
            "hyperliquid.order.unknown_symbol_mainnet_unnamed":
            "unknown symbol {symbol}: Hyperliquid's mainnet list has no such coin (the network this account trades \
             on); {why}",
        /// A size that rounds to nothing on the coin's size grid.
        SizeBelowStep { qty: f64, sz_decimals: u32 } => outcome NotSent, "hyperliquid.order.size_below_step":
            "size {qty} rounds below the {sz_decimals}-dp step",
        /// A trailing order: the venue's `trailingStop` action carries no cloid.
        TrailingNoCloid => outcome NotSent, "hyperliquid.order.trailing_no_cloid":
            "trailing is not placed on hyperliquid: its trailingStop action carries no order client id (cloid), so \
             the order's updates, fills, cancel and restart could not be tied to this order; order refused",
        /// A trailing limit: the venue's trailing stop fires a market order.
        NoTrailingLimit => outcome NotSent, "hyperliquid.order.no_trailing_limit":
            "hyperliquid has no trailing limit order (its trailing stop fires a market order); trailing_limit \
             refused",
        /// A kind this bridge builds no order for.
        UnsupportedKind { order_type: vike_model::OrderType } => outcome NotSent,
            "hyperliquid.order.unsupported_kind":
            "unsupported order_type `{order_type}` on hyperliquid; order refused",
        /// A stop-limit without both its trigger and its limit price.
        StopLimitNeedsBothPrices { order_type: vike_model::OrderType } => outcome NotSent,
            "hyperliquid.order.stop_limit_needs_both_prices":
            "{order_type} needs a trigger_price and a limit price on hyperliquid; order refused, never sent as a \
             plain limit or a stop-market",
        /// A post-only order that is not a plain limit.
        PostOnlyNeedsLimit { order_type: vike_model::OrderType } => outcome NotSent,
            "hyperliquid.order.post_only_needs_limit":
            "time_in_force PostOnly needs a plain limit order on hyperliquid (a {order_type} order would take \
             liquidity); order refused",
        /// A trigger source other than the mark, which the venue's triggers evaluate against; `source` is the
        /// requested `vike_model::TriggerBy`'s `Debug` word.
        TriggerByNotMark { source: String } => outcome NotSent, "hyperliquid.order.trigger_by_not_mark":
            "trigger_by {source} is not supported on hyperliquid — triggers evaluate against MARK by venue law; \
             order refused, never silently coerced",
        /// A stop with no trigger price.
        StopWithoutTrigger { symbol: String } => outcome NotSent, "hyperliquid.order.stop_without_trigger":
            "stop order for {symbol} without a trigger_price",
        /// A trigger price that rounds to nothing.
        TriggerRoundsToZero => outcome NotSent, "hyperliquid.order.trigger_rounds_to_zero":
            "trigger price rounds to zero",
        /// A market order whose emulating limit has no mid to be priced off.
        NoMid { symbol: String } => outcome NotSent, "hyperliquid.order.no_mid":
            "no mid available to emulate a market order for {symbol}",
        /// A limit order with no price.
        NoPrice { order_type: vike_model::OrderType } => outcome NotSent, "hyperliquid.order.no_price":
            "{order_type} order without a price",
        /// A price that rounds to nothing.
        PriceRoundsToZero => outcome NotSent, "hyperliquid.order.price_rounds_to_zero": "price rounds to zero",
        /// The margin guard's switch of an isolated coin to cross failed (`crate::account::modes`); `why` travels as
        /// its own error: the venue's words (`vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said`, or the
        /// transport's by their code, `RefusalBridgeCoreOrder::words_of`) or one of the `CrossSwitch*` sentences below.
        CrossSwitchFailed { coin: String, why: vike_errors::CarriedReason } => outcome NotSent,
            "hyperliquid.order.cross_switch_failed":
            "{coin} is held in ISOLATED margin on this account and the switch to cross failed ({why}); the engine \
             margins cross, so the order was not sent. Set {coin} to cross margin in the Hyperliquid app, or retry",
        /// [`RefusalHyperliquidOrder::CrossSwitchFailed`]'s `why`: the venue refused the `updateLeverage` and stated no
        /// reason (`crate::account::modes`'s `update_leverage_reply`).
        CrossSwitchNoReason => "hyperliquid.order.cross_switch_no_reason": "the venue refused it without a reason",
        /// [`RefusalHyperliquidOrder::CrossSwitchFailed`]'s `why`: the venue's answer to the `updateLeverage` is neither
        /// `ok` nor `err` (`answer`, the venue's JSON), so whether the switch applied is not known.
        CrossSwitchNotOk { answer: String } => outcome OutcomeUnknown, "hyperliquid.order.cross_switch_not_ok":
            "the venue's answer was not `ok`: {answer}",
        /// [`RefusalHyperliquidOrder::CrossSwitchFailed`]'s `why`: the `updateLeverage`'s reply was lost after the send
        /// (`words`, the transport's), so whether the switch applied is not known.
        CrossSwitchTimedOut { words: String } => outcome OutcomeUnknown, "hyperliquid.order.cross_switch_timed_out":
            "the request timed out after it was sent, so whether it applied is unknown ({words})",
        /// A cancel of an order this thread holds no asset for.
        NoCancelMapping => outcome NotSent, "hyperliquid.order.no_cancel_mapping": "no local order mapping to cancel",
        /// A venue cloid's cancel whose open-order list could not be read.
        WireCancelListUnread => outcome NotSent, "hyperliquid.order.wire_cancel_list_unread":
            "the venue's open-order list could not be read, so the order was not cancelled",
        /// A venue cloid no resting order carries.
        WireCancelNotListed => outcome NotSent, "hyperliquid.order.wire_cancel_not_listed":
            "no resting order of this account carries that cloid (already gone or filled?); nothing was sent",
        /// A venue cloid listed more than once.
        WireCancelListedTwice => outcome NotSent, "hyperliquid.order.wire_cancel_listed_twice":
            "that cloid is listed more than once, so which order it names is unknown; nothing was sent, cancel it at \
             the venue",
        /// A venue cloid resting on a coin the symbology does not know.
        WireCancelUnknownCoin { coin: String } => outcome NotSent, "hyperliquid.order.wire_cancel_unknown_coin":
            "the order rests on coin {coin}, which the loaded symbology does not know, so its asset is unknown; \
             cancel it at the venue",
        /// A cancel whose reply was lost after the send; `words` the transport's.
        CancelTimedOut { words: String } => outcome OutcomeUnknown, "hyperliquid.order.cancel_timed_out":
            "cancel outcome unknown (timed out after send; the venue may have applied it): {words}",
        /// A cancel the venue refused whole without words.
        CancelRequestFailed => "hyperliquid.order.cancel_request_failed": "cancel request failed",
        /// A cancel answered with neither `success` nor an error.
        CancelNotConfirmed => outcome OutcomeUnknown, "hyperliquid.order.cancel_not_confirmed":
            "cancel not confirmed",
        /// A modify of an order with no resting venue oid here.
        NoRestingOrder => "hyperliquid.order.no_resting_order": "no resting venue order to modify",
        /// A modify while the previous one's outcome is unknown.
        PreviousModifyUnknown => "hyperliquid.order.previous_modify_unknown":
            "modify refused: outcome of the previous modify unknown, requery pending",
        /// A modify the venue refused whole without words.
        ModifyRequestFailed => "hyperliquid.order.modify_request_failed": "modify request failed",
        /// A modify whose status is an error without words.
        ModifyRejectedNoWords => "hyperliquid.order.modify_rejected_no_words": "modify rejected",
        /// An order batch the venue refused whole without words.
        OrderRequestFailed => "hyperliquid.order.order_request_failed": "order request failed",
        /// An order whose status is an error without words.
        OrderRejectedNoWords => "hyperliquid.order.order_rejected_no_words": "order rejected",
        /// A submit reached the confirm client, which sends none.
        ConfirmSendsNoOrders => outcome NotSent, "hyperliquid.order.confirm_sends_no_orders":
            "the hyperliquid confirm client sends no orders",
        /// A cancel reached the confirm client, which sends none.
        ConfirmSendsNoCancels => outcome NotSent, "hyperliquid.order.confirm_sends_no_cancels":
            "the hyperliquid confirm client sends nothing",
    }
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;
