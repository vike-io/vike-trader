//! binance's refusals, declared once (`vike_errors::error_enum!`, decision 0301): each has its id and its ONE text,
//! and code and tests decide on the variant, never on the words. Every id is published in the workspace's
//! `refusals.json` (`crates/vike-backend/tests/refusal_catalog.rs`).
//!
//! A refusal leaves this crate as its text where the shared seam carries a `String`
//! (`vike_bridge_core::symbol_properties::SymbolPropertiesError`, `vike_bridge_core::leverage_read::LeverageReader`,
//! `vike_bridge_core::venue_adapter::ModeHealOutcome`, `vike_data::source::SourceError`, a `pub fn` the gatewayhub
//! calls): its `Display`, byte for byte the words it had before it was typed. An ORDER record's refusal is
//! [`RefusalBinanceOrder`]'s, `family/`'s (aster's code too) included: the record's `error` is the variant's
//! `checked_error()` (decision 0319); the venue's own words are
//! `vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said`.

use vike_bridge_core::transport::VenueApiError;
use vike_model::{Asset, AssetClass, Contract, OrderType, RefusalOrderTerms};

vike_errors::error_enum! {
    /// Why this bridge refuses an order, a cancel or a modify in its OWN words (aster's too, through `crate::family`):
    /// each literal is the text the record always carried.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalBinanceOrder with ids RefusalBinanceOrderId {
        /// A perpetual GTD limit with no `gtd_expiry` (`crate::execution::rest::perp::deny_invalid_gtd`).
        GtdNoExpiry => outcome NotSent, "binance.order.gtd_no_expiry":
            "GTD on binance-perp requires gtd_expiry (fapi goodTillDate is mandatory) — a good-till date is never \
             invented client-side; order refused",
        /// A `gtd_expiry` at or after fapi's maximum (`crate::execution::rest::perp::GTD_MAX_MS`).
        GtdPastMax { expiry: i64 } => outcome NotSent, "binance.order.gtd_past_max":
            "gtd_expiry {expiry} is at/after the venue maximum 253402300799000 (fapi -5040 bound) — order refused",
        /// A `gtd_expiry` less than 600 s after `now_ms`.
        GtdTooSoon { expiry: i64, now_ms: i64 } => outcome NotSent, "binance.order.gtd_too_soon":
            "gtd_expiry {expiry} is less than 600s ahead of now ({now_ms}) — fapi requires goodTillDate > now + 600s \
             (-5040); order refused",
        /// An opening order on a dated contract inside its last 24 h (`crate::execution::rest::perp::deny_delivery`).
        DeliveryWindow { symbol: vike_marketdata::Symbol, hours: i64 }
            => outcome NotSent, "binance.order.delivery_window":
            "binance: {symbol} is delivered in {hours} h and takes no OPENING order inside its last 24 h: the venue \
             settles a position at the delivery and the engine books no settlement, so it would hold a position the \
             venue closed. A reduce-only order is still taken; open the next expiry instead; order refused",
        /// Any order on a dated contract past its delivery.
        Delivered { symbol: vike_marketdata::Symbol } => outcome NotSent, "binance.order.delivered":
            "binance: {symbol} was delivered at its expiry and no longer trades; order refused",
        /// A trigger order whose own terms are refused (`vike_model::order_terms_refusal`).
        TermsRefused { why: RefusalOrderTerms } => outcome NotSent, "binance.order.terms_refused":
            "{why}; order refused",
        /// A stop-limit of another lifetime than GTC; `tif` is the lifetime's word.
        StopLimitGtcOnly { tif: &'static str } => outcome NotSent, "binance.order.stop_limit_gtc_only":
            "binance rests a stop_limit GTC only (`{tif}` was asked); order refused",
        /// A take-profit with a limit of another lifetime than GTC.
        TakeProfitLimitGtcOnly { tif: &'static str }
            => outcome NotSent, "binance.order.take_profit_limit_gtc_only":
            "binance rests a take_profit with a limit GTC only (`{tif}` was asked); order refused",
        /// A `trailing` trailed by a price.
        TrailByPrice { trail: f64 } => outcome NotSent, "binance.order.trail_by_price":
            "binance trails by a percent, never by a price (a trail of {trail} was asked); order refused",
        /// A spot `trailing` whose percent is no whole number of basis points.
        SpotTrailNotBips { percent: f64 } => outcome NotSent, "binance.order.spot_trail_not_bips":
            "binance spot trails in whole basis points (0.01%): a trail of {percent}% is not one; order refused",
        /// A perpetual `trailing` whose percent is outside `callbackRate`'s range
        /// (`crate::execution::rest::algo::CALLBACK_RATE_RANGE`).
        PerpTrailOutside { percent: f64 } => outcome NotSent, "binance.order.perp_trail_outside":
            "binance's perpetual trails by 0.1% to 20% (`callbackRate`): a trail of {percent}% is outside it; order \
             refused",
        /// A kind neither lane builds.
        UnbuiltKind { kind: OrderType } => outcome NotSent, "binance.order.unbuilt_kind":
            "binance builds no `{kind}` order; order refused",
        /// A `display_qty` on the perpetual, which has no iceberg.
        PerpNoIceberg => outcome NotSent, "binance.order.perp_no_iceberg":
            "binance's perpetual has no iceberg: it shows every order whole (`display_qty` was asked); order refused",
        /// A visible size that is not a number above zero.
        DisplayQtyNotPositive { shown: f64 } => outcome NotSent, "binance.order.display_qty_not_positive":
            "the display quantity {shown} is not a number above zero; order refused",
        /// A spot iceberg on a kind or lifetime `icebergQty` does not ride; `tif` is the lifetime's word.
        SpotIcebergGtcLimitOnly { kind: OrderType, tif: &'static str } =>
            outcome NotSent, "binance.order.spot_iceberg_gtc_limit_only":
            "binance spot shows part of a LIMIT, STOP_LOSS_LIMIT or TAKE_PROFIT_LIMIT resting GTC only (an iceberg \
             `{kind}` `{tif}` was asked); order refused",
        /// A request on a quanto client, answered by the COIN-M transport itself under its local code
        /// (`crate::execution::rest::coin_m::NO_QUANTO_BOOK`, read back by `crate::execution::rest::coin_m::own_refusal`):
        /// a cancel's or a modify's refusal, whose events said `order.venue_refused`.
        NoQuantoBook => "binance.order.no_quanto_book":
            "binance has no quanto futures book (its books are USDⓈ-M, linear, and COIN-M, inverse): nothing was sent",
        /// [`RefusalBinanceOrder::NoQuantoBook`]'s words for an ORDER on a quanto client, refused before the wire
        /// (`crate::execution::rest::coin_m::deny_unbuilt`, whose events said `order.venue_capability`).
        NoQuantoBookNotSent => outcome NotSent, "binance.order.no_quanto_book_not_sent":
            "binance has no quanto futures book (its books are USDⓈ-M, linear, and COIN-M, inverse): nothing was sent",
        /// A conditional kind on a COIN-M client (`crate::execution::rest::coin_m::deny_unbuilt`).
        CoinMNoAlgo { kind: OrderType } => outcome NotSent, "binance.order.coin_m_no_algo":
            "binance COIN-M builds no `{kind}` order: dapi has no Algo Service and its own conditional types are \
             unmeasured; order refused",
        /// A GTD lifetime on a COIN-M client.
        CoinMNoGtd => outcome NotSent, "binance.order.coin_m_no_gtd":
            "binance COIN-M has no good-till-date: its instrument rows list GTC, IOC, FOK and GTX; order refused",
        /// A conditional order POSTed on a COIN-M host (`crate::execution::rest::coin_m::E_NO_ALGO_SERVICE`).
        NoAlgoService => "binance.order.no_algo_service":
            "binance COIN-M (dapi) has no Algo Service: a conditional order is not built on this book, nothing was sent",
        /// A COIN-M mount whose `dapi` row could not be had; `why` is the read's words
        /// (`crate::execution`'s `coin_m_execution_refusal`).
        CoinMUnmounted { symbol: String, why: String } => outcome NotSent, "binance.order.coin_m_unmounted":
            "binance: cannot mount the COIN-M (coin-margined) contract {symbol:?}: {why}. Its grid, its face \
             (contractSize US dollars a contract) and its settle coin are its row's, and a guess would size every \
             order wrong, so nothing is sent (the account is retried at its next start)",
        /// An order on the lane this engine does not run, refused by a per-symbol client factory
        /// (`crate::family::execution::dispatch::lane_symbol`, aster's too): `venue` is the venue's word, `this` and
        /// `other` the two lanes' (`perp`, `spot`).
        OtherLane { venue: &'static str, label: String, this: &'static str, other: &'static str }
            => outcome NotSent, "binance.order.other_lane":
            "{venue}: cannot sign {label:?}: this account's engine runs the {this} lane and {label:?} is a {other} \
             symbol; the {other} lane has no user-data stream here, so its fills would never arrive. The order was \
             not sent",
        /// A foreign symbol whose grid could not be read, refused by a per-symbol client factory
        /// (`crate::execution`'s `no_grid_reason`): never a guessed grid.
        NoGrid { label: String } => outcome NotSent, "binance.order.no_grid":
            "binance: cannot sign {label:?}: exchangeInfo has no usable grid for it (unknown symbol, a symbol this \
             account's network does not list (the demo list is shorter than mainnet's, TradFi perpetuals above all), \
             or the venue was unreachable); the order was not sent",
        /// A foreign perpetual of another settle coin than the engine's (`crate::execution`'s `coin_fence`); `theirs`
        /// is its settle coin's word.
        OtherSettleCoin { label: String, theirs: String, ours: Asset }
            => outcome NotSent, "binance.order.other_settle_coin":
            "binance: {label:?} settles in {theirs} but this engine keeps its books in {ours}, and one engine holds \
             one settle coin (the venue keeps one wallet per coin), so the order was not sent. Use an account \
             mounted on a contract of that coin",
        /// A foreign contract that is not COIN-M on a COIN-M engine (`crate::execution`'s `coin_fence`).
        NotCoinM { label: String, ours: Asset } => outcome NotSent, "binance.order.not_coin_m":
            "binance: {label:?} is not a COIN-M contract, but this engine is mounted on one and keeps its books in \
             {ours}: an engine counts money one way, so the order was not sent. Use an account mounted on a USDⓈ-M \
             contract",
        /// A foreign COIN-M contract on a USDⓈ-M engine (`crate::execution`'s `coin_fence`); `theirs` is its settle
        /// coin, or `an unnamed coin` when its row states no money model.
        CoinMOnLinear { label: String, theirs: String } => outcome NotSent, "binance.order.coin_m_on_linear":
            "binance: {label:?} is a COIN-M (coin-margined, {theirs}) contract and this engine is mounted on a USDⓈ-M \
             one: an engine counts money one way, so the order was not sent. Use an account mounted on a COIN-M \
             contract of that coin",
        /// A modify of a conditional order (`crate::execution::rest::algo`'s `refuse_stop_modify`): nothing is sent.
        StopModify => outcome NotSent, "binance.order.stop_modify":
            "binance: a conditional (stop) order cannot be modified in place (Algo Service: modification of \
             untriggered conditional orders is not supported); cancel it and place a new one",
        /// A conditional order the stream reports `REJECTED` with no `rm` words.
        AlgoRejected => "binance.order.algo_rejected": "algo order REJECTED",
        /// A conditional order the post-reconnect replay reads back `REJECTED`.
        AlgoRejectedInGap => "binance.order.algo_rejected_in_gap":
            "reconcile: algo order rejected during reconnect gap",
        /// A spot modify of another kind than LIMIT.
        SpotModifyLimitOnly => outcome NotSent, "binance.order.spot_modify_limit_only":
            "binance spot modify supports LIMIT orders only (cancel and re-submit instead)",
        /// A spot modify whose quantity or price is not finite and above zero.
        SpotModifyNotPositive => outcome NotSent, "binance.order.spot_modify_not_positive":
            "binance spot modify needs a positive finite quantity and price",
        /// A cancel-replace that failed (`cause`, the venue's words) and whose read-back failed too (`why`).
        ReplaceUnread { cause: String, why: String } => outcome OutcomeUnknown, "binance.order.replace_unread":
            "{cause} (order state unknown, status query failed: {why}; resync pending)",
        /// A cancel-replace that failed (`cause`, the venue's words) and whose order the read-back finds gone at the
        /// venue (`crate::execution::rest::spot`'s `settle_replace`): the order is over.
        ReplaceGone { cause: String } => "binance.order.replace_gone":
            "cancel-replace: the order is gone at the venue ({cause})",
        /// A cancel-replace that failed (`cause`, the venue's words) whose cancel half landed, read back from the
        /// order's status (`settle_replace`): the order is over, its replacement refused.
        ReplaceCancelLanded { cause: String } => "binance.order.replace_cancel_landed":
            "cancel-replace: the cancel landed, the replacement did not ({cause})",
        /// A by-order-client-id read that finds the order `REJECTED` (`crate::family::execution::confirm`).
        ReportedRejected => "binance.order.reported_rejected": "venue reports the order REJECTED",
        /// A batch element the venue refused with a code and no words.
        BatchReject => "binance.order.batch_reject": "batch order reject",
        /// `-4061` on a LIVE account, whose mode the bridge never changes (`crate::account::modes::order_reject_reason`).
        HedgeLive { msg: String } => "binance.order.hedge_live":
            "binance: the account is in HEDGE position mode and this adapter orders ONE-WAY (positionSide BOTH), so \
             the venue refuses the order (-4061: {msg}). The bridge changes no LIVE account's mode: choose One-way \
             Mode in the Binance Futures preferences (Binance allows it only while the account holds no position and \
             no resting order on any symbol), then send the order again",
        /// `-4061` on a DEMO account the start's switch left in hedge mode.
        HedgeDemo { msg: String } => "binance.order.hedge_demo":
            "binance: the account is in HEDGE position mode and this adapter orders ONE-WAY (positionSide BOTH), so \
             the venue refuses the order (-4061: {msg}). The bridge switches the account to one-way by itself at start \
             when it holds no position and no resting order on any symbol; this one still is in hedge mode, so \
             something blocked the switch (see the start's log): close the positions and cancel the orders, then set \
             the account's `active` off and on (or choose One-way Mode in the Binance Futures preferences)",
        /// `-4061`, and the re-probe switched the account to one-way just now (`crate::account::modes::Reprobe`).
        HedgeSwitched { msg: String } => "binance.order.hedge_switched":
            "binance: the venue refused this order because the account was in HEDGE position mode and this adapter \
             orders ONE-WAY (positionSide BOTH) (-4061: {msg}). The bridge has switched the account to one-way just \
             now (it held no position and no resting order): send the order again",
        /// `-4061`, and the re-probe reads the account one-way already.
        HedgeNowOneWay { msg: String } => "binance.order.hedge_now_one_way":
            "binance: the venue refused this order because the account was in HEDGE position mode and this adapter \
             orders ONE-WAY (positionSide BOTH) (-4061: {msg}). The account reads ONE-WAY now (it was switched a \
             moment ago): send the order again",
        /// `-4061`, and the re-probe's switch was refused: `why` is the mode refusal's words.
        HedgeSwitchRefused { why: String, msg: String } => "binance.order.hedge_switch_refused":
            "{why} (this order: -4061: {msg})",
        /// `-4411`: the symbol's TradFi-Perps agreement is not signed (`crate::account::class_prep::agreement_hand_step`).
        TradfiAgreement { symbol: String, msg: String } => "binance.order.tradfi_agreement":
            "binance: Binance requires the TradFi-Perps agreement for {symbol} (-4411: {msg}): accept it once in the \
             Binance app (Futures → TradFi), then send again. The bridge never signs it, on a demo account either",
        /// `-2027` on a DEMO host (`crate::account::class_prep::position_at_leverage_reason`).
        PositionAtLeverageDemo { msg: String } => "binance.order.position_at_leverage_demo":
            "binance: the venue refused the order (-2027: {msg}). On an account that never traded the symbol this is \
             the venue's default leverage being above the symbol's own maximum (a TradFi equity perpetual is capped \
             near 5x): a DEMO account's symbol is given a leverage by the bridge before its first order, so this order \
             is bigger than the symbol's current leverage allows: send it smaller, or lower the leverage",
        /// `-2027` on a LIVE host.
        PositionAtLeverageLive { msg: String } => "binance.order.position_at_leverage_live":
            "binance: the venue refused the order (-2027: {msg}). On an account that never traded the symbol this is \
             the venue's default leverage being above the symbol's own maximum (a TradFi equity perpetual is capped \
             near 5x): set a leverage for the symbol in the Binance app (the bridge writes no LIVE account's leverage \
             for a symbol it never traded), or, if the symbol has traded, send the order smaller or lower the \
             leverage",
    }
}

vike_errors::error_enum! {
    /// Why a symbol the gatewayhub asks this venue's facts of is not admitted
    /// (`crate::symbol_properties::SymbolPropertiesListSpecBinance`). `expired` and `no_instrument` are the
    /// gatewayhub's own words (`vike_bridge_core::symbol_properties::SymbolPropertiesWords`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalBinanceProperties with ids RefusalBinancePropertiesId {
        /// A dated future whose delivery has passed, though the venue's list still shows it TRADING.
        Delivered { venue: String, symbol: String, date: String, expired: &'static str } =>
            "binance.properties.delivered":
            "{venue}: {symbol} was delivered on {date}; the venue's list still shows it as TRADING, but {expired}, \
             so the symbol is not admitted",
        /// A COIN-M symbol the COIN-M list of the account's network does not hold; `host` names that list's host.
        CoinMNotListed { no_instrument: &'static str, key: String, host: &'static str } =>
            "binance.properties.coin_m_not_listed":
            "binance{no_instrument}{key} in the venue's instrument list (the COIN-M contracts that are TRADING on \
             {host})",
        /// A COIN-M row with no positive `contractSize`: its face is the row's alone, never a guessed one.
        CoinMValueUnknown { key: String, face: f64, contract: Contract } =>
            "binance.properties.coin_m_value_unknown":
            "binance: {key} is a COIN-M row whose value is unknown (contractSize {face}, {contract:?}): its face is \
             the row's alone, so it is not admitted",
    }
}

vike_errors::error_enum! {
    /// Why a kline or funding history ask is refused before (or instead of) a page (`crate::history`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBinanceHistory with ids RefusalBinanceHistoryId {
        /// A class claim this venue's data path does not address (`vike_catalog::addressing_for`); `addressed` is
        /// the classes it does, `suffix` the futures lane's (`vike_venues::PERP_SUFFIX`).
        UnaddressableClass {
            addressed: &'static [AssetClass],
            class: AssetClass,
            symbol: String,
            suffix: &'static str,
        } => "binance.history.unaddressable_class":
            "binance: this venue's kline path addresses {addressed:?}, and {class:?} is not one of them (symbol \
             {symbol:?}). ⚠ A dated future (CryptoFuture, USDⓈ-M or COIN-M) is reached with no claim, through the \
             futures lane suffix, as `<venue symbol>{suffix}` (e.g. `BTCUSD_261225{suffix}`), and so is a COIN-M \
             perpetual (`BTCUSD_PERP{suffix}`).",
        /// A symbol whose perpetual marker and the caller's class claim disagree: neither is obeyed.
        ContradictingClaim { symbol: String, marker: &'static str, class: AssetClass } =>
            "binance.history.contradicting_claim":
            "binance: {symbol:?} carries the {marker:?} perpetual marker but the caller claimed {class:?} — two \
             claims that disagree, so neither is obeyed. Drop the suffix or drop the claim.",
        /// A dated COIN-M delivery contract has no funding rate.
        DatedHasNoFunding { wire: String, suffix: &'static str } => "binance.history.dated_has_no_funding":
            "binance: {wire:?} is a DATED COIN-M delivery contract — a dated delivery contract has no funding rate \
             to ask for. The COIN-M PERPETUALS (`<PAIR>_PERP`, e.g. `BTCUSD_PERP`) do, through the store's \
             `{suffix}` suffix.",
        /// The COIN-M listing that picks a futures symbol's book could not be had (`crate::instrument::listing`).
        Listing { refusal: RefusalBinanceListing } => "binance.history.listing": "{refusal}",
    }
}

vike_errors::error_enum! {
    /// Why binance's COIN-M listing (`crate::instrument::listing`) gives no answer: never read as "not COIN-M".
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBinanceListing with ids RefusalBinanceListingId {
        /// The list could not be read: the read's own words.
        Unread { why: String } => "binance.listing.unread": "{why}",
        /// The list read but named no TRADING COIN-M contract: the parser no longer matches the venue's shape.
        ParserMismatch { url: String } => "binance.listing.parser_mismatch":
            "binance: {url} answered but named no TRADING COIN-M contract. That is not a delisting — the venue \
             listed 30 (20 PERPETUAL, 10 dated) when this parser was written — so it is read as this parser no \
             longer matching the venue's shape, and it is refused rather than cached. \
             `vike_binance::instrument::listing::parse_coin_m_contracts` is the map; the row key it gates on is \
             `contractStatus`, which is NOT the `status` key every other binance host spells.",
    }
}

vike_errors::error_enum! {
    /// Why the family's market-data engine (`crate::family::feed::bus`'s `FamilyBus`) does not route a stream.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBinanceFeed with ids RefusalBinanceFeedId {
        /// A spot pair's mark price was asked: spot has none (`@markPrice@1s` is a futures stream).
        SpotHasNoMark { venue: vike_model::Venue, symbol: vike_marketdata::Symbol } => "binance.feed.spot_has_no_mark":
            "{venue}: a spot pair has no mark price ({symbol})",
    }
}

vike_errors::error_enum! {
    /// Why a USER name has no lane name (`crate::instrument::names::lane_name_of`): `why` is the kept list's words
    /// (`vike_catalog::kept_raw_of_user_name`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBinanceName with ids RefusalBinanceNameId {
        /// No list kept, no row of that name, or two.
        NotKept { why: String } => outcome NotSent, "binance.name.not_kept": "binance: {why}; nothing was sent",
    }
}

vike_errors::error_enum! {
    /// Why an account's key pair asks nothing (`crate::adapter`'s `VenueAdapterBinance`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBinanceAccount with ids RefusalBinanceAccountId {
        /// The account holds no binance key pair: no leverage written, no mode healed, no reader built.
        NoKeyPair => "binance.account.no_key_pair": "the account holds no binance api key pair",
        /// The same, for an operator's read of the account.
        NoKeyPairNothingAsked => "binance.account.no_key_pair_nothing_asked":
            "the account holds no binance api key pair; nothing was asked",
    }
}

vike_errors::error_enum! {
    /// Why the account's leverage for a symbol cannot be read or written (`crate::account::leverage`,
    /// `crate::account::class_prep`, `crate::execution::write_symbol_leverage`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBinanceLeverage with ids RefusalBinanceLeverageId {
        /// A spot symbol has no leverage.
        SpotSymbol { symbol: String } => "binance.leverage.spot_symbol":
            "{symbol} is a binance SPOT symbol: leverage is a USDⓈ-M futures setting (a perpetual is spelled with \
             the .P suffix)",
        /// A signed read failed: `what` is the read, `why` the transport's words.
        Unread { what: &'static str, why: VenueApiError } => "binance.leverage.unread":
            "{what} could not be read: {why}",
        /// `positionRisk` answered no array.
        NoArray => "binance.leverage.no_array": "positionRisk answered no array",
        /// `positionRisk` answered no row for the symbol.
        NoRow { symbol: String } => "binance.leverage.no_row":
            "the venue answered no positionRisk row for {symbol}",
        /// Several rows: the account is in hedge mode.
        HedgeRows { count: usize, symbol: String } => "binance.leverage.hedge_rows":
            "the venue answered {count} positionRisk rows for {symbol}: the account is in hedge mode, and this \
             adapter orders one-way (positionSide BOTH): choose One-way Mode in the Binance Futures preferences (a \
             DEMO account that is flat is switched by the bridge at its start, and the figure then applies after \
             the account's `active` is set off and on; a live account is never switched by the bridge)",
        /// One row that is a hedge-mode side.
        HedgeSide => "binance.leverage.hedge_side":
            "the positionRisk row is a hedge-mode side (LONG/SHORT), not BOTH",
        /// The symbol is on a margin mode the engine does not model.
        NotCross { mode: String } => "binance.leverage.not_cross":
            "the symbol is on {mode} margin; the engine models cross margin (choose Cross in the Binance Futures \
             preferences; a DEMO symbol that is flat is switched by the bridge at its start, and the figure then \
             applies after the account's `active` is set off and on; a live account is never switched by the \
             bridge)",
        /// No margin word at all.
        NoMarginType => "binance.leverage.no_margin_type":
            "positionRisk carries no marginType, so the margin mode is unknown",
        /// The row's leverage is no figure of at least 1.
        NoLeverage => "binance.leverage.no_leverage": "the positionRisk row carries no usable leverage",
        /// The row's amount is unreadable, so it is not read as flat.
        NoPositionAmt => "binance.leverage.no_position_amt":
            "the positionRisk row carries no usable positionAmt",
        /// A never-traded symbol (leverage `0`) whose first write the venue refused (`crate::account::class_prep`).
        FirstWriteRefused { symbol: String, figure: i64, error: VenueApiError } =>
            "binance.leverage.first_write_refused":
            "binance: {symbol} reads leverage 0 on this account (never traded) and the venue refused the bridge's \
             write of {figure}x ({error}); the venue's default can exceed the symbol's maximum, which makes it \
             refuse the first order (-2027): set a leverage for the symbol in the Binance app",
    }
}

vike_errors::error_enum! {
    /// An account mode the bridge's switch could not put right (`crate::account::modes`): what is wrong, what blocks
    /// the fix, what to do.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBinanceMode with ids RefusalBinanceModeId {
        /// The account is in HEDGE position mode and the switch to one-way did not land.
        Hedge { blocker: RefusalBinanceModeSwitch } => "binance.mode.hedge":
            "binance: this account is in HEDGE position mode and this adapter orders ONE-WAY (positionSide BOTH), \
             so the venue refuses every order (-4061). The bridge tried to switch it to one-way and could not: \
             {blocker}. Binance switches the mode only while the account holds no position and no resting order \
             on ANY symbol: close the positions and cancel the orders, then send an order again (the bridge asks \
             the venue again at a refused order, at most every 30 seconds) or set the account's `active` off and \
             on (or choose One-way Mode in the Binance Futures preferences)",
        /// The symbol is on ISOLATED margin and the switch to cross did not land.
        Isolated { symbol: String, blocker: RefusalBinanceModeSwitch } => "binance.mode.isolated":
            "binance: {symbol} is on ISOLATED margin and the engine's margin math models CROSS. The bridge tried to \
             switch it to cross and could not: {blocker}. Orders are NOT refused and trade on isolated margin \
             meanwhile; Binance switches a symbol's margin type only while it holds no position and no resting \
             order: close or cancel them and restart the account, or choose Cross in the Binance Futures \
             preferences",
    }
}

vike_errors::error_enum! {
    /// What blocked a mode switch ([`RefusalBinanceMode`]'s `blocker`), from the venue's own refusal (its `code` and
    /// `msg` always ride along).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBinanceModeSwitch with ids RefusalBinanceModeSwitchId {
        /// The switch's own "resting orders" code.
        RestingOrders { code: i64, msg: String } => "binance.mode.blocker.resting_orders":
            "it holds RESTING ORDERS (the venue answered {code}: {msg})",
        /// The switch's own "open position" code.
        OpenPosition { code: i64, msg: String } => "binance.mode.blocker.open_position":
            "it holds an OPEN POSITION (the venue answered {code}: {msg})",
        /// The key may not change settings (`-2014`/`-2015`).
        KeyRefused { code: i64, msg: String } => "binance.mode.blocker.key_refused":
            "this key may not change account settings (the venue answered {code}: {msg}): enable Futures trading \
             on the key and whitelist this box's IP",
        /// The write got no verdict and the read-back shows the old mode.
        NoVerdict { code: i64, msg: String } => "binance.mode.blocker.no_verdict":
            "the switch got no verdict (the venue answered {code}: {msg}) and reading the account back shows the \
             old mode still",
        /// Any other refusal.
        Refused { code: i64, msg: String } => "binance.mode.blocker.refused":
            "the venue refused the switch (the venue answered {code}: {msg})",
    }
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;
