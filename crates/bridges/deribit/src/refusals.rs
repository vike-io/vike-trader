//! deribit's refusals, declared once (`vike_errors::error_enum!`, decision 0301): each has its id and its ONE text,
//! and code and tests decide on the variant, never on the words. Every id is published in the workspace's
//! `refusals.json` (`crates/vike-backend/tests/refusal_catalog.rs`).
//!
//! A refusal leaves this crate as its text where the shared seam carries a `String`
//! (`vike_bridge_core::symbol_properties::SymbolPropertiesError`, `vike_data::source::SourceError`,
//! `VenueAdapter::venue_read`, the data feed's plan): its `Display`, byte for byte the words it had before it was
//! typed. Through `vike_bridge_core::options::OptionsSpec` and the option-trades source
//! (`crate::option_trades::OptionTradeSourceDeribit`) it leaves as its `carried()`: the same words, under its id.

vike_errors::error_enum! {
    /// Why a symbol the gatewayhub asks this venue's facts of is not admitted
    /// (`crate::symbol_properties::SymbolPropertiesListSpecDeribit`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDeribitProperties with ids RefusalDeribitPropertiesId {
        /// A coin-settled option: its premium is a coin amount the one-currency ledger would book as dollars.
        CoinSettledOption { symbol: String, settle: String } => "deribit.properties.coin_settled_option":
            "deribit: {symbol} is a coin-settled option: its premium is quoted in {settle}, so its notional and \
             PnL are coin amounts that an account's one-currency ledger would book as dollars. Trade the \
             USDC-settled options of the same underlying",
        /// Neither a perpetual, a dated future nor a USDC option (a spot pair has no position at the venue).
        NotADerivative { symbol: String, class: String } => "deribit.properties.not_a_derivative":
            "deribit: {symbol} is {class}, not a perpetual, a dated future or a USDC option; a spot pair has no \
             position at the venue (a holding is only a currency balance), so the gatewayhub does not admit one",
        /// A dated contract whose delivery has passed; `expired` is the gatewayhub's words for it.
        Delivered { symbol: String, expired: String } => "deribit.properties.delivered":
            "deribit: {symbol} was delivered at 08:00 UTC of the day in its name and {expired}, so the symbol is \
             not admitted",
        /// A quanto contract, whose notional is not valued.
        Quanto { symbol: String } => "deribit.properties.quanto":
            "deribit: {symbol} is a quanto contract, whose notional is not valued",
    }
}

vike_errors::error_enum! {
    /// Why one instrument row has no contract value, so no account is mounted on it and no account adds it
    /// (`crate::catalog::contract_value_of`, `crate::catalog::coin_option_refusal`; decision 0170, decision 0233).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDeribitContract with ids RefusalDeribitContractId {
        /// A coin-settled option: its premium is quoted in its coin.
        CoinSettledOption { name: String, settle: String } => "deribit.contract.coin_settled_option":
            "{name} is a coin-settled option: its premium is quoted in {settle}, so its notional and PnL are coin \
             amounts that an account's one-currency ledger would book as dollars. Trade the USDC-settled options \
             of the same underlying",
        /// A contract margined in a third asset.
        Quanto => "deribit.contract.quanto":
            "the instrument is margined in a third asset (quanto), whose notional this build does not value",
        /// A future or perpetual whose row states no margining word the venue is known by.
        MarginingUnstated { name: String } => "deribit.contract.margining_unstated":
            "the {name} row states no instrument_type the venue is known by (`reversed` or `linear`), so whether \
             its amount is dollars or coin cannot be known",
    }
}

vike_errors::error_enum! {
    /// Why a client signs no order on an instrument other than its mounted one
    /// (`crate::execution::rest::VenueRestDeribit`'s `context_kept`, decisions 0173, 0174 and 0233): the instrument's row could not be read, is not one an account
    /// adds (`crate::execution::rest::money_model_of_row`), or counts money another way than the mount
    /// (`crate::execution::rest`'s `admits_in_words`). An order's refusal carries it as
    /// [`RefusalDeribitOrder::CannotSign`]'s `why`; the mount's own read (`money_model_of_mount_row`) adds
    /// [`RefusalDeribitForeign::MountedOption`], and a client so mounted adds no instrument.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDeribitForeign with ids RefusalDeribitForeignId {
        /// The row's contract has no value (`crate::catalog::coin_option_refusal`: a coin-settled option).
        Contract { why: RefusalDeribitContract } => carries why, "deribit.foreign.contract": "{why}",
        /// The row states no contract this build can value.
        ContractUnstated { name: String } => "deribit.foreign.contract_unstated":
            "{name}: the instrument row states no contract this build can value (a combo, or a row without its \
             margining or settlement currency)",
        /// A spot pair: the venue reports no position for it.
        SpotPair { name: String } => "deribit.foreign.spot_pair":
            "{name} is a spot pair: Deribit reports no position for it (a holding is only a currency balance, the \
             same wallet that is the collateral of the coin-margined contracts), so the node could not reconcile one",
        /// Neither a perpetual, a dated future nor a USDC option.
        NotADerivative { name: String } => "deribit.foreign.not_a_derivative":
            "{name} is not a perpetual, a dated future or a USDC option, the instruments an account may add",
        /// A quanto contract, whose notional is not valued.
        Quanto { name: String } => "deribit.foreign.quanto":
            "{name} is a quanto contract, whose notional this build does not value",
        /// The MOUNTED row is an option: an engine mounted on one adds no instrument
        /// (`crate::execution::rest::money_model_of_mount_row`).
        MountedOption { name: String } => "deribit.foreign.mounted_option":
            "{name} is an option; an engine mounted on one adds no instrument",
        /// An inverse instrument on an account mounted on a linear one (`vike_model::MoneyModelRefusal::Kind`).
        KindInverseOnLinear { name: String } => "deribit.foreign.kind_inverse_on_linear":
            "{name} is INVERSE (its amount counts US dollars) but this account is mounted on a LINEAR (its amount \
             counts the base coin) instrument, and one account trades one money model; use an account mounted on a \
             INVERSE (its amount counts US dollars) instrument",
        /// A linear instrument on an account mounted on an inverse one (`vike_model::MoneyModelRefusal::Kind`).
        KindLinearOnInverse { name: String } => "deribit.foreign.kind_linear_on_inverse":
            "{name} is LINEAR (its amount counts the base coin) but this account is mounted on a INVERSE (its amount \
             counts US dollars) instrument, and one account trades one money model; use an account mounted on a \
             LINEAR (its amount counts the base coin) instrument",
        /// A linear instrument settling in `theirs` on an account whose linear mount settles in `mounted`
        /// (`vike_model::MoneyModelRefusal::SettleCoin`).
        SettleCoinOnLinear { name: String, theirs: String, mounted: String } =>
            "deribit.foreign.settle_coin_on_linear":
            "{name} settles in {theirs} but this account's linear instrument settles in {mounted}: one wallet, one \
             settlement currency; use an account mounted on a {theirs} instrument",
        /// [`RefusalDeribitForeign::SettleCoinOnLinear`] on an inverse mount.
        SettleCoinOnInverse { name: String, theirs: String, mounted: String } =>
            "deribit.foreign.settle_coin_on_inverse":
            "{name} settles in {theirs} but this account's inverse instrument settles in {mounted}: one wallet, one \
             settlement currency; use an account mounted on a {theirs} instrument",
        /// The venue answered the row of `listed` when `name` was asked.
        RowOfAnother { listed: String, name: String } => "deribit.foreign.row_of_another":
            "the venue answered the row of `{listed}` when `{name}` was asked",
        /// The row publishes no usable tick size or minimum amount.
        NoGrid { listed: String } => "deribit.foreign.no_grid":
            "{listed}: the instrument row publishes no tick size or no minimum amount",
        /// The row of `name` could not be read (`crate::execution::rest::InstrumentRows`).
        RowUnread { name: String } => "deribit.foreign.row_unread":
            "the instrument row of `{name}` could not be read from the testnet (it is not listed, or the venue could \
             not be reached)",
    }
}

vike_errors::error_enum! {
    /// Why a USER name has no kept deribit row (`crate::names::venue_name_of`, decision 0290).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDeribitName with ids RefusalDeribitNameId {
        /// The catalog's own refusal of the name (`vike_catalog::kept_raw_of_user_name`, `vike_catalog::door_symbol`).
        NotKept { why: String } => outcome NotSent, "deribit.name.not_kept": "deribit: {why}; nothing was sent",
    }
}

vike_errors::error_enum! {
    /// Why an operator's READ of the account has no answer (`crate::adapter::VenueAdapterDeribit`'s `venue_read`,
    /// `crate::reconcile::venue_read`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDeribitVenueRead with ids RefusalDeribitVenueReadId {
        /// A `live` account: this bridge reaches only the testnet.
        LiveTierNotWired => "deribit.venue_read.live_tier_not_wired":
            "this bridge reaches only deribit's testnet, so an account on the live tier has no host to read; \
             nothing was asked",
        /// The account holds no key pair.
        Unconfigured => "deribit.venue_read.unconfigured":
            "the account holds no deribit API_KEY and API_SECRET pair; nothing was asked",
        /// The authed socket could not be opened (the dial's or the auth's own words).
        Unconnected { why: String } => "deribit.venue_read.unconnected": "{why}",
        /// One private read failed.
        Unread { method: String, code: i64, msg: String } => "deribit.venue_read.unread":
            "deribit {method} could not be read: [{code}] {msg}",
        /// The account summaries list no wallet.
        NoWallet => "deribit.venue_read.no_wallet": "deribit's get_account_summaries answer lists no wallet",
        /// A wallet with no balance figure (never read as zero).
        NoBalance { asset: String } => "deribit.venue_read.no_balance":
            "deribit states no balance for its `{asset}` wallet",
        /// An answer that should be a list is not one.
        NotAList { answer: &'static str } => "deribit.venue_read.not_a_list":
            "deribit's {answer} answer is not a list",
        /// The open orders could not be parsed (the parser's own words).
        Unparsed { why: String } => "deribit.venue_read.unparsed": "{why}",
    }
}

vike_errors::error_enum! {
    /// Why the server-time read measured nothing (`crate::adapter`'s clock leg).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDeribitClock with ids RefusalDeribitClockId {
        /// The host that answered is mainnet's, not the testnet every exec spawn site binds.
        WrongHost => "deribit.clock.wrong_host":
            "the deribit host answered testnet=false, but every exec spawn site binds testnet — this reading is \
             against the wrong host",
        /// The answer carries no stamp (`vike_bridge_core::venue_adapter::missing_time_field`'s words).
        NoStamp { why: String } => "deribit.clock.no_stamp": "{why}",
    }
}

vike_errors::error_enum! {
    /// Why a history fetch (bars, the DVOL index, funding, option trades) answers no rows (`crate::history`,
    /// `crate::option_trades`): a request refused before the venue is asked, the venue's own error, or an answer
    /// that cannot be read whole (a short answer would be stored).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDeribitHistory with ids RefusalDeribitHistoryId {
        /// An interval the venue's resolution table has no code for: no `4h`, and none of the venue's 3h-and-longer
        /// resolutions, which it cuts from its 08:00 UTC settlement hour (`crate::history::resolution_code`).
        UnsupportedInterval { interval: String } => "deribit.history.unsupported_interval":
            "deribit: unsupported interval {interval:?}: its bars on the UTC grid stop at 2h. Deribit has no 4h, and \
             it cuts its 3h, 6h, 12h and daily bars from 08:00 UTC, its settlement hour, not on the UTC day. Take \
             1h and build the longer frame from it: a strategy adds it to `run.timeframes`, and the chart builds it \
             from 1h when zoomed out",
        /// An interval the DVOL index serves no bars of.
        DvolInterval { interval: String } => "deribit.history.dvol_interval":
            "deribit: the DVOL index has no {interval:?} bars (it serves 1s, 1m, 1h, 12h and 1d); nothing was sent",
        /// Funding asked of a symbol that is no perpetual.
        FundingNotPerpetual { user: String } => "deribit.history.funding_not_perpetual":
            "deribit: {user:?} is not a perpetual, and funding is a perpetual's series (`BTCUSD.P`, `ETHUSDC.P`)",
        /// A currency that is no venue word (it is put into a URL).
        NotACurrencyWord { currency: String } => "deribit.history.not_a_currency_word":
            "deribit: {currency:?} is not a deribit currency word (upper-case letters: `BTC`, `ETH`, `USDC`); \
             nothing was sent",
        /// The venue's JSON-RPC error envelope; `what` names the endpoint (`deribit chart`).
        VenueError { what: &'static str, code: i64, msg: String } => "deribit.history.venue_error":
            "{what} error {code}: {msg}",
        /// The same, with the venue's `error.data.reason`.
        VenueErrorWithReason { what: &'static str, code: i64, msg: String, reason: String } =>
            "deribit.history.venue_error_with_reason":
            "{what} error {code}: {msg} ({reason})",
        /// The DVOL endpoint's error envelope.
        DvolVenueError { msg: String, reason: String } => "deribit.history.dvol_venue_error":
            "deribit dvol error: {msg} ({reason})",
        /// The body or the page could not be read (the reader's own words).
        Unread { why: String } => "deribit.history.unread": "{why}",
        /// A chart answer with no `result`.
        ChartMissingResult => "deribit.history.chart_missing_result": "deribit chart: missing result",
        /// A chart answer whose `status` is neither `ok` nor `no_data`.
        ChartStatus { status: String } => "deribit.history.chart_status": "deribit chart status {status:?}",
        /// A chart answer without one of its columns.
        ChartMissingColumn { name: String } => "deribit.history.chart_missing_column":
            "deribit chart: missing column {name:?}",
        /// A chart cell that is no number.
        ChartNotANumber { name: String, index: usize } => "deribit.history.chart_not_a_number":
            "deribit chart: column {name}[{index}] not a number",
        /// A chart `ticks` cell that is no integer.
        ChartNotAnInteger { name: String, index: usize } => "deribit.history.chart_not_an_integer":
            "deribit chart: column {name}[{index}] not an integer",
        /// Chart columns of different lengths (zipping them would fabricate a gap).
        ChartRagged { ticks: usize, name: &'static str, len: usize } => "deribit.history.chart_ragged":
            "deribit chart: ragged columns (ticks={ticks}, {name}={len})",
        /// A DVOL answer with no `result.data`.
        DvolMissingData => "deribit.history.dvol_missing_data": "deribit dvol: missing result.data",
        /// A DVOL row that is not five numbers.
        DvolRow { row: String } => "deribit.history.dvol_row":
            "deribit dvol: a row that is not [timestamp, open, high, low, close]: {row}",
        /// A funding answer with no `result` array.
        FundingMissingResult => "deribit.history.funding_missing_result":
            "deribit funding: missing result array",
        /// An option-trades answer without one of its parts (`result`, `result.trades`, `result.has_more`).
        OptionTradesMissing { what: &'static str } => "deribit.history.option_trades_missing":
            "deribit option trades: missing {what}",
        /// An option trade of the page a row cannot be made of.
        OptionTradesBadTrade { currency: String, why: Box<RefusalDeribitHistory> } =>
            "deribit.history.option_trades_bad_trade":
            "deribit option trades ({currency}): {why}",
        /// A trade without one of its numbers.
        TradeWithoutNumber { key: String, trade: String } => "deribit.history.trade_without_number":
            "trade without a number `{key}`: {trade}",
        /// A trade without one of its fields.
        TradeWithoutField { field: &'static str, trade: String } => "deribit.history.trade_without_field":
            "trade without `{field}`: {trade}",
        /// A trade whose instrument is no deribit option name.
        NotAnOptionName { instrument: String } => "deribit.history.not_an_option_name":
            "`{instrument}` is not a deribit option name",
        /// A trade whose direction is neither `buy` nor `sell`.
        TradeDirection { direction: Option<String>, trade: String } => "deribit.history.trade_direction":
            "trade with direction {direction:?}: {trade}",
        /// An empty option-trades page that says it has more.
        OptionTradesEmptyPage { from: String } => "deribit.history.option_trades_empty_page":
            "deribit option trades: from {from}, an empty page said it has more; the fetch stopped and answers \
             nothing",
        /// A full option-trades page that did not move past its first millisecond.
        OptionTradesPageStuck { from: String } => "deribit.history.option_trades_page_stuck":
            "deribit option trades: from {from}, a full page did not move past its first millisecond (more \
             trades in one millisecond than a page holds?); the fetch stopped and answers nothing",
    }
}

vike_errors::error_enum! {
    /// Why the market-data feed refuses a subscription before any stream opens (`crate::feed`'s
    /// `DeribitBus`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDeribitFeed with ids RefusalDeribitFeedId {
        /// A bars interval the `chart.trades` resolution table has no code for (owner ruling B-22); `why` is the
        /// table's own refusal, which says why and what to take instead.
        BarsIntervalUnserved { interval: String, why: RefusalDeribitHistory } =>
            "deribit.feed.bars_interval_unserved":
            "deribit streams no {interval:?} bars on `chart.trades`, so the bar lane is not started (a lane that \
             set a status line and exited would close no bar, and closed bars are what fire the margin-call \
             watchdog and the drawdown latch). {why}",
        /// A mark lane: deribit pairs none with a bars subscription.
        NoMarkStream => "deribit.feed.no_mark_stream": "deribit pairs no mark stream",
    }
}

vike_errors::error_enum! {
    /// Why the options lane answers no listing, chain or feed (`crate::options::OptionsSpecDeribit`,
    /// `crate::feed::options::chain::DeribitOptionsProvider`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDeribitOptions with ids RefusalDeribitOptionsId {
        /// An address row the lane needs was refused at construction (the row's own refusal).
        RowRefused { why: String } => "deribit.options.row_refused":
            "deribit options: {why}; nothing was asked of the venue",
        /// The listing a feed open checks names against could not be read.
        ListingUnread { why: Box<RefusalDeribitOptions> } => "deribit.options.listing_unread":
            "deribit options: the venue's option listing could not be read ({why}); nothing was subscribed",
        /// An index of no underlying the daemon serves; `served` is the listing.
        IndexNotServed { index: String, served: String } => "deribit.options.index_not_served":
            "deribit options: `{index}` is not an index of an underlying this daemon serves (an index is \
             `<underlying>_<settlement>`, e.g. `btc_usd`; served: [{served}]); nothing was subscribed",
        /// An instrument that is no option of an underlying the daemon serves.
        InstrumentNotServed { name: String, served: String } => "deribit.options.instrument_not_served":
            "deribit options: `{name}` is not an option instrument of an underlying this daemon serves (served: \
             [{served}]); nothing was subscribed",
        /// An underlying the daemon does not serve.
        UnderlyingNotServed { underlying: String, served: String } => "deribit.options.underlying_not_served":
            "deribit options: `{underlying}` is not an underlying this daemon serves (served: [{served}]); \
             nothing was asked of the venue",
        /// The instrument index of one kind could not be read (the catalog's own words).
        InstrumentsUnread { kind: String, why: String } => "deribit.options.instruments_unread":
            "deribit {kind} instruments: {why}",
        /// An underlying the venue lists no options on.
        NotListed { underlying: String, listed: String } => "deribit.options.not_listed":
            "deribit options: `{underlying}` is not an underlying the venue lists options on (listed: [{listed}])",
        /// No listing read has answered yet, and the next may not be asked yet.
        NoListingYet => "deribit.options.no_listing_yet":
            "deribit option instruments: no listing read has answered yet, and the next is allowed a minute after \
             the last",
        /// The book summary could not be asked.
        BookSummaryUnasked { why: String } => "deribit.options.book_summary_unasked":
            "deribit book summary: {why}",
        /// The book summary's body could not be read.
        BookSummaryBody { why: String } => "deribit.options.book_summary_body":
            "deribit book summary read: {why}",
        /// The book summary's body is no JSON.
        BookSummaryJson { why: String } => "deribit.options.book_summary_json":
            "deribit book summary json: {why}",
        /// A listing answer with no `result` list.
        NoResultList => "deribit.options.no_result_list":
            "deribit option instruments: the answer carries no `result` list",
        /// A listing answer whose rows name no option underlying.
        NoUnderlying { rows: usize } => "deribit.options.no_underlying":
            "deribit option instruments: {rows} rows list no option underlying",
        /// The listing read failed (the reader's own words).
        ListingRead { why: String } => "deribit.options.listing_read": "{why}",
    }
}

vike_errors::error_enum! {
    /// Why a reconcile trade read is refused rather than reported as complete (`crate::reconcile`'s trade pages).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDeribitReconcile with ids RefusalDeribitReconcileId {
        /// A page that says there is more brought no new trade.
        NoNewTrade { scope: String, rows: usize } => "deribit.reconcile.no_new_trade":
            "{scope} says it has more trades after {rows} rows, and its next page brought no new one: the read is \
             refused rather than reported as complete",
        /// The page cap was reached with the venue still paging.
        PageCap { pages: usize, count: usize } => "deribit.reconcile.page_cap":
            "still paging after {pages} pages of {count} trades: the read is refused rather than reported as \
             complete",
    }
}

#[cfg(feature = "execution")]
vike_errors::error_enum! {
    /// Why an order, a modify or an order the venue ended is refused, in this bridge's own words
    /// (`crate::execution::rest`, `crate::execution::event_mapper`, `crate::execution::resync`; decision 0319): an
    /// event's `error` is the refusal's `checked_error()`. The
    /// venue's own words, with no sentence of ours around them, are `vike_bridge_core::refusals::RefusalBridgeCoreOrder`'s
    /// `Said`.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalDeribitOrder with ids RefusalDeribitOrderId {
        /// A single order of a kind no wire type is built for (`kind_refusal`).
        KindNotBuilt { order_type: vike_model::OrderType } => outcome NotSent, "deribit.order.kind_not_built":
            "deribit builds no `{order_type}` order; refused, never sent as a market order",
        /// A combo that asks to show only part of itself: the combo params carry no `display_amount`.
        ComboNoDisplay => outcome NotSent, "deribit.order.combo_no_display":
            "deribit shows no part of a combo order (no `display_amount` on a combo); refused, never sent at its \
             full size",
        /// A limit combo with no net price.
        ComboLimitNoPrice => outcome NotSent, "deribit.order.combo_limit_no_price":
            "deribit: a `limit` combo order names no net price; refused, never sent as a combo market order",
        /// A combo that is neither a market nor a limit.
        ComboKindNotBuilt { order_type: vike_model::OrderType } => outcome NotSent,
            "deribit.order.combo_kind_not_built":
            "deribit builds no `{order_type}` combo order; refused, never sent as a market order",
        /// A name (an order's or a combo leg's) with no kept row (`crate::names::venue_name_of`).
        NameNotKept { why: RefusalDeribitName } => carries why, outcome NotSent, "deribit.order.name_not_kept":
            "{why}",
        /// A combo leg of another settlement currency than the account's (decision 0258).
        ComboLegSettle { leg: vike_marketdata::Symbol, settles: String, currency: String }
            => outcome NotSent, "deribit.order.combo_leg_settle":
            "deribit: the combo leg `{leg}` settles in {settles} but this account's instrument settles in \
             {currency}: one wallet, one settlement currency, so every leg of a combo settles in it; refused, \
             nothing sent",
        /// A trailing order stating an activation, which the venue's `trailing_stop` has none of.
        TrailingActivation { at: f64 } => outcome NotSent, "deribit.order.trailing_activation":
            "deribit's trailing_stop has no activation price; this trailing order states one ({at}): refused, \
             nothing sent",
        /// A trail under the instrument's tick.
        TrailUnderTick { trail: f64, tick: f64 } => outcome NotSent, "deribit.order.trail_under_tick":
            "deribit: the trail {trail} is under the instrument's tick {tick}; refused, nothing sent",
        /// A trailing order with no trail above zero.
        TrailNotPositive => outcome NotSent, "deribit.order.trail_not_positive":
            "deribit trailing needs a trail above zero",
        /// A trigger order with no positive trigger price.
        TriggerNotPositive { order_type: vike_model::OrderType } => outcome NotSent,
            "deribit.order.trigger_not_positive": "deribit {order_type} needs a positive trigger price",
        /// A stop-limit with no positive limit price.
        StopLimitNoPrice => outcome NotSent, "deribit.order.stop_limit_no_price":
            "deribit stop_limit needs a positive limit price",
        /// A trigger order on an option: trigger orders exist for futures and perpetuals only.
        TriggerOnOption { order_type: vike_model::OrderType } => outcome NotSent,
            "deribit.order.trigger_on_option":
            "deribit takes no {order_type} order on an option (trigger orders exist for futures and perpetuals \
             only)",
        /// A display quantity on an order that is not a plain limit.
        DisplayNotLimit { order_type: vike_model::OrderType } => outcome NotSent,
            "deribit.order.display_not_limit":
            "deribit shows part of a limit order only (`display_amount`); a {order_type} order with a display \
             quantity is refused, never sent at its full size",
        /// A display quantity that is no positive number.
        DisplayNotPositive { shown: f64 } => outcome NotSent, "deribit.order.display_not_positive":
            "deribit needs a positive display quantity, not {shown}",
        /// An iceberg on an option.
        DisplayOnOption => outcome NotSent, "deribit.order.display_on_option":
            "deribit takes no iceberg (`display_amount`) on an option; refused, never sent at its full size",
        /// An OPENING order inside a dated contract's last 24 h (decision 0233).
        OpeningInsideWindow { name: String, hours: i64 } => outcome NotSent,
            "deribit.order.opening_inside_window":
            "deribit: {name} is delivered in {hours} h and takes no OPENING order inside its last 24 h: the venue \
             settles a position at the delivery and the engine books no settlement, so it would hold a position \
             the venue closed. A reduce-only order is still taken; trade a later expiry",
        /// An order on a dated contract already delivered.
        Delivered { name: String } => outcome NotSent, "deribit.order.delivered":
            "deribit: {name} was delivered at its expiry (08:00 UTC of the day in its name) and no longer \
             trades; the order was not sent",
        /// An order on another instrument than the mounted one, from a client that signs on its own alone.
        MountedOnly { mounted: String, symbol: String } => outcome NotSent, "deribit.order.mounted_only":
            "this deribit client signs on its mounted instrument `{mounted}` only (it cannot sign on \
             `{symbol}`: no foreign-instrument source, or its own row could not be read)",
        /// A foreign instrument whose row could not be read or is not one this account trades; `why` travels as its own
        /// error.
        CannotSign { symbol: String, why: RefusalDeribitForeign } => outcome NotSent, "deribit.order.cannot_sign":
            "cannot sign on `{symbol}`: {why}",
        /// `private/create_combo` failed: the venue's (or the transport's) words and code.
        CreateComboFailed { words: String, code: i64 } => outcome NotSent, "deribit.order.create_combo_failed":
            "create_combo failed: {words} ({code})",
        /// The venue's combo could not be reconciled with the requested one
        /// (`crate::execution::combo::ComboMapError`).
        ComboUnmapped { why: crate::execution::combo::ComboMapError } => carries why, outcome NotSent,
            "deribit.order.combo_unmapped": "{why}",
        /// A modify of a combo order.
        ModifyCombo => outcome NotSent, "deribit.order.modify_combo":
            "deribit modify does not edit a combo order (cancel and re-submit instead)",
        /// A modify of a kind `private/edit` does not take here.
        ModifyKind => outcome NotSent, "deribit.order.modify_kind":
            "deribit modify edits a resting limit, stop or stop_limit order only (a take-profit or a market order \
             is cancelled and re-submitted instead)",
        /// A modify to no positive finite quantity or price.
        ModifyTerms => outcome NotSent, "deribit.order.modify_terms":
            "deribit modify needs a positive finite quantity and price (a stop's trigger)",
        /// A modify of an order the venue holds none of under its label.
        ModifyNoOrder => "deribit.order.modify_no_order":
            "the venue holds no order under this order client id, so there is nothing to edit",
        /// A modify whose label lookup failed before any edit was written; `words` the lookup's error.
        ModifyLookupFailed { words: String } => outcome NotSent, "deribit.order.modify_lookup_failed":
            "deribit modify could not look the order up by its label: {words}",
        /// A cancel (or a modify's lookup) of an empty or blank order client id: an empty label matches any order, so
        /// no lookup is asked and nothing is sent (`crate::execution::rest`'s `find_order_id_by_label`).
        CancelEmptyLabel => outcome NotSent, "deribit.order.cancel_empty_label":
            "cancel refused: empty order client id (an empty label matches any order)",
        /// A cancel whose label lookup failed before any cancel was written; `words` the lookup's error, verbatim
        /// (a lost or empty answer to it, or a send that never left: code `0`).
        CancelLookupFailed { words: String } => outcome NotSent, "deribit.order.cancel_lookup_failed":
            "{words}",
        /// [`RefusalDeribitOrder::CancelLookupFailed`] for a lookup the VENUE refused by its code
        /// (`crate::execution::rest`'s `cancel`): its events said `order.venue_refused`
        /// (`VenueApiError::refusal`), so it is the venue's refusal, the same words.
        CancelLookupRefused { words: String } => "deribit.order.cancel_lookup_refused": "{words}",
        /// An edit the venue refused with no words, by its code alone.
        EditRefusedNoWords { code: i64 } => "deribit.order.edit_refused_no_words":
            "deribit refused the edit (code {code})",
        /// A refused post-only edit whose order could not be re-read: `words` the venue's refusal, `why` the read's
        /// error.
        EditRefusedUnread { words: String, why: String } => "deribit.order.edit_refused_unread":
            "{words}; the order could not be re-read ({why}), so it is UNKNOWN whether it still rests (the next \
             reconcile pass settles it)",
        /// [`RefusalDeribitOrder::EditRefusedUnread`] for a refusal with no words.
        EditRefusedNoWordsUnread { code: i64, why: String } => "deribit.order.edit_refused_no_words_unread":
            "deribit refused the edit (code {code}); the order could not be re-read ({why}), so it is UNKNOWN \
             whether it still rests (the next reconcile pass settles it)",
        /// An edit whose reply was lost and whose order could not be re-read.
        EditLostUnread => outcome OutcomeUnknown, "deribit.order.edit_lost_unread":
            "deribit modify: the reply was lost and the order could not be re-read, so it is UNKNOWN whether the \
             edit landed (the next reconcile pass settles it)",
        /// An edit whose reply was lost and whose order, read back, is not at the requested terms.
        EditLostNotApplied => "deribit.order.edit_lost_not_applied":
            "deribit modify: the reply was lost and the order is not at the requested terms (it is untouched or \
             filled), so the edit did not take effect",
        /// The venue cancelled an order it had taken; `why` its `cancel_reason`.
        /// shortcut: a row that states no reason carries our "no reason given" as `why`; give it a variant when a
        /// screen must tell the two apart.
        CancelledOrder { why: String } => "deribit.order.cancelled_order": "deribit cancelled the order: {why}",
        /// The venue cancelled a stop while it waited.
        CancelledStop { why: String } => "deribit.order.cancelled_stop": "deribit cancelled the stop: {why}",
        /// The venue cancelled the order a fired stop placed.
        CancelledFired { why: String } => "deribit.order.cancelled_fired":
            "deribit cancelled the order a stop fired: {why}",
        /// The venue refused an order it had taken; `why` its `reject_reason`.
        RejectedOrder { why: String } => "deribit.order.rejected_order": "deribit rejected the order: {why}",
        /// The venue refused a stop it had taken.
        RejectedStop { why: String } => "deribit.order.rejected_stop": "deribit rejected the stop: {why}",
        /// The venue refused the order a fired stop placed.
        RejectedFired { why: String } => "deribit.order.rejected_fired":
            "deribit rejected the order a stop fired: {why}",
        /// The reconnect replay found a stop the venue refused after taking it.
        StopRejectedInGap => "deribit.order.stop_rejected_in_gap":
            "reconcile: the stop was rejected during reconnect gap",
        /// The reconnect replay found the order a fired stop placed refused.
        FiredRejectedInGap => "deribit.order.fired_rejected_in_gap":
            "reconcile: the order a stop fired was rejected during reconnect gap",
        /// The reconnect replay found an order the venue refused after taking it.
        OrderRejectedInGap => "deribit.order.order_rejected_in_gap":
            "reconcile: the order was rejected during reconnect gap",
    }
}

#[path = "refusals_tests.rs"]
#[cfg(all(test, feature = "execution"))]
mod refusals_tests;
