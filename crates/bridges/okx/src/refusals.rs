//! okx's refusals, declared once (`vike_errors::error_enum!`, decision 0301): each has its id and its ONE text,
//! and code and tests decide on the variant, never on the words. Every id is published in the workspace's
//! `refusals.json` (`crates/vike-backend/tests/refusal_catalog.rs`).
//!
//! A refusal leaves this crate as its text where the shared seam carries a `String`
//! (`vike_bridge_core::symbol_properties::SymbolPropertiesError`, `vike_data::source::SourceError`,
//! `vike_bridge_core::leverage_read::LeverageReader`, `vike_bridge_core::venue_adapter::ModeHealOutcome`, a venue
//! read's `Err`): its `Display`, byte for byte the words it had before it was typed. The venue's OWN words (its codes
//! and messages, `crate::transport::error_codes`) are not here: they are the venue's, read where they arrive.
//!
//! An ORDER record's refusal is [`RefusalOkxOrder`]'s: the record's `error` is the variant's `checked_error()`
//! (decision 0319); the venue's own bare words are
//! `vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said`.

use vike_model::{OrderType, RefusalOrderTerms};

vike_errors::error_enum! {
    /// Why this bridge refuses an order, a modify or a stop in its OWN words, or a venue refusal in this bridge's
    /// sentence: each literal is the text the record always carried.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalOkxOrder with ids RefusalOkxOrderId {
        /// A modify the venue took and then failed (`amendResult` `-1`) with no `msg`
        /// (`crate::execution::event_mapper::MODIFY_FAILED_REASON`).
        ModifyFailed => "okx.order.modify_failed":
            "the venue accepted the modify and then failed it (amendResult -1): the order keeps its terms",
        /// A trigger that fired and whose order the venue refused (`state` `order_failed`); `fail_code` is the venue's.
        AlgoFailed { fail_code: String } => "okx.order.algo_failed":
            "algo order failed at the trigger (failCode {fail_code})",
        /// A batch row refused with a code and no `sMsg`.
        BatchReject => "okx.order.batch_reject": "batch reject",
        /// The venue's `posSide` refusal (`msg`) on the main network: the bridge changes no live account's mode
        /// (`crate::account::modes::explain_refusal`).
        PosSideLive { msg: String } => "okx.order.pos_side_live":
            "{msg} (usually the account is in long/short position mode and this adapter orders net \
             positions; the bridge changes no LIVE account's mode: switch the account to Net mode \
             in OKX's trading settings, Position mode, which OKX allows only while the account \
             holds no position and no order, then send the order again)",
        /// The same on the demo network, where the start switches a flat account to net.
        PosSideTestnet { msg: String } => "okx.order.pos_side_testnet":
            "{msg} (usually the account is in long/short position mode and this adapter orders net \
             positions; the bridge switches the account to net mode when its engine starts while the \
             account is flat, so close the positions, cancel the orders and switch this account off \
             and on)",
        /// A spot order refused for its `tdMode` as cross and refused again as cash: `again` is the second answer's
        /// words, `first` the first's (`crate::execution::rest::class`'s `post_order_params`).
        CashRetryRefused { again: String, first: String } => "okx.order.cash_retry_refused":
            "{again} (the same order as tdMode cross: {first})",
        /// [`RefusalOkxOrder::CashRetryRefused`]'s words when the second try never left this host (its error coded
        /// `0`): the first was refused and the second not sent, so nothing was placed
        /// (`crate::account::modes::explain_refusal`).
        CashRetryRefusedNotSent { again: String, first: String } => outcome NotSent,
            "okx.order.cash_retry_refused_not_sent": "{again} (the same order as tdMode cross: {first})",
        /// A dated future past its delivery (`crate::instrument::expiry_refusal`).
        Delivered { symbol: String } => outcome NotSent, "okx.order.delivered":
            "okx: {symbol} was delivered at its expiry (08:00 UTC of the date in its name) and no \
             longer trades; the order was not sent",
        /// An opening order on a dated future inside its last 24 h; `hours` is what is left.
        DeliveryWindow { symbol: String, hours: i64 } => outcome NotSent, "okx.order.delivery_window":
            "okx: {symbol} is delivered in {hours} h and takes no OPENING order inside the last 24 h: \
             the venue settles a position at the delivery and the engine books no settlement, so it \
             would hold a position the venue closed. A reduce-only order is still taken; open the next \
             expiry instead",
        /// `margin_mode=Cash` on a SWAP or a future (`crate::execution::rest::swap_td_mode`).
        CashOnSwap => outcome NotSent, "okx.order.cash_on_swap":
            "okx: margin_mode=Cash denied — tdMode \"cash\" is spot-only, this adapter trades SWAP (cross/isolated)",
        /// `margin_mode=Isolated` on a spot pair.
        IsolatedOnSpot => outcome NotSent, "okx.order.isolated_on_spot":
            "okx: margin_mode=Isolated is denied on a spot pair: isolated spot margin borrows, \
             and the engine books a spot pair fully funded (cross or cash)",
        /// A kind the regular order endpoint has no word for.
        NotMarketOrLimit { kind: OrderType } => outcome NotSent, "okx.order.not_market_or_limit":
            "okx's order endpoint takes market and limit orders only; a {kind} order is not \
             built here",
        /// A limit-bounded trigger with a time in force other than GTC; `tif` is its word.
        ConditionalLifetime { kind: OrderType, tif: &'static str } => outcome NotSent,
            "okx.order.conditional_lifetime":
            "okx places a {kind} as a conditional algo order whose triggered order is a \
             good-till-cancel limit; time in force `{tif}` cannot be written",
        /// A `trailing_limit`: okx's trailing order fires a market order.
        NoTrailingLimit => outcome NotSent, "okx.order.no_trailing_limit":
            "okx has no trailing limit order: its trailing order (move_order_stop) places a market \
             order when it fires; a trailing_limit is refused",
        /// A price trail the tick grid rounds to nothing.
        TrailBelowTick { trail: f64, tick: f64 } => outcome NotSent, "okx.order.trail_below_tick":
            "okx: the trail {trail} rounds to nothing on the {tick} price grid; a trailing order \
             needs a trail of at least one tick",
        /// A trailing order with a trigger source okx cannot state; `source` is its `Debug` word.
        TrailTriggerSource { source: String } => outcome NotSent, "okx.order.trail_trigger_source":
            "okx's trailing order states no trigger-price type (it tracks the market price); \
             trigger_by {source} cannot be written",
        /// A spot BUY trailing order.
        SpotBuyTrailing => outcome NotSent, "okx.order.spot_buy_trailing":
            "okx counts a spot market buy's size in the quote coin and documents `tgtCcy` (the base) for \
             conditional orders only; a spot BUY trailing order is refused",
        /// A modify of a trailing kind; `order` is the order client id it is sent under.
        TrailingModify { kind: OrderType, order: String } => outcome NotSent, "okx.order.trailing_modify":
            "okx cannot modify a {kind} order in place (amend-algos excludes move_order_stop); \
             cancel it and place a new one (order {order})",
        /// A modify on `amend-algos` of a kind that is no trigger order.
        NotTriggerModify { kind: OrderType } => outcome NotSent, "okx.order.not_trigger_modify":
            "okx's amend-algos modifies trigger orders; a {kind} order is not one",
        /// A limit move on a market-if-touched take-profit.
        TakeProfitNoLimit { order: String } => outcome NotSent, "okx.order.take_profit_no_limit":
            "okx: this take_profit is market-if-touched (no limit price), so it has no limit to move; \
             cancel it and place a limit-if-touched (order {order})",
        /// Terms a modify would leave that the shared order-terms rule refuses.
        ModifiedTerms { why: RefusalOrderTerms } => outcome NotSent, "okx.order.modified_terms":
            "okx: the modified order cannot be written: {why}",
        /// A stop's cancel that `cancel-algos` did not know while `order-algo` holds it in `state` (`(none)` when the
        /// row states none): not cancelled (`crate::execution::rest::stop_algo`'s `ALGO_NOT_CANCELED`).
        AlgoNotCanceled { order: String, state: String } => "okx.order.algo_not_canceled":
            "stop {order} was not cancelled: cancel-algos did not know it but order-algo holds it in state {state}",
    }
}

vike_errors::error_enum! {
    /// Why a symbol the gatewayhub asks this venue's facts of is not admitted
    /// (`crate::symbol_properties::SymbolPropertiesListSpecOkx`, decision 0232).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalOkxProperties with ids RefusalOkxPropertiesId {
        /// A dated future past its delivery: the engine books no settlement.
        FutureDelivered { symbol: String } => "okx.properties.future_delivered":
            "okx: {symbol} is delivered already (08:00 UTC of the date in its name); the venue settles a position at \
             the delivery and the engine books no settlement, so a future is admitted only until its delivery. Trade \
             the next expiry",
        /// A spot pair quoted in another asset than the USDT ledger.
        SpotNotUsdtQuoted { symbol: String, quote: String } => "okx.properties.spot_not_usdt_quoted":
            "okx: {symbol} is quoted in {quote}, and the engine's ledger is USDT, so only a USDT-quoted pair is \
             admitted (a pair quoted in another asset would be valued at par)",
        /// An option: the engine has no option payoff or margin model.
        OptionNotAdmitted { symbol: String } => "okx.properties.option_not_admitted":
            "okx: {symbol} is an option, which the gatewayhub does not admit: its premium is quoted in the \
             underlying coin (tick 0.0001 BTC on the demo's BTC-USD family) and a contract is 0.01 of it, so the \
             engine's quantity times price would value it in the wrong money, and the engine has no option payoff \
             or short-option margin model. The venue also wants options trading activated by hand on its app or web \
             before it takes an order (code 51198)",
        /// An instrument of a class the gatewayhub does not trade; `class` is its asset class's word.
        ClassNotTraded { symbol: String, class: &'static str } => "okx.properties.class_not_traded":
            "okx: {symbol} is a {class} instrument, which the gatewayhub does not trade (spot pairs, SWAPs and dated \
             futures only)",
        /// A contract that is neither linear nor coin-margined (a quanto); `kind` is the row's contract type.
        NotLinear { symbol: String, kind: String } => "okx.properties.not_linear":
            "okx: {symbol} is {kind}, neither a linear nor a coin-margined perpetual or future, so its notional is \
             not valued",
        /// A coin-margined contract counted in anything but US dollars.
        InverseNotUsd { symbol: String, currency: String } => "okx.properties.inverse_not_usd":
            "okx: {symbol} is coin-margined and its contract is counted in {currency}, not in US dollars, so its \
             notional is not valued",
        /// The row carries no usable contract size.
        NoContractSize { symbol: String } => "okx.properties.no_contract_size":
            "okx: instrument {symbol}: the venue's instrument list carries no contract size (missing or zero)",
        /// Neither a SWAP nor a dated future, where one is needed.
        NotSwapOrFuture { symbol: String } => "okx.properties.not_swap_or_future":
            "okx: {symbol} is not a SWAP perpetual or a dated future",
        /// A linear contract settled in anything but USDT.
        SettleNotUsdt { symbol: String, settle: String } => "okx.properties.settle_not_usdt":
            "okx: {symbol} settles in {settle}; the gatewayhub admits USDT-settled swaps and futures only for now",
        /// A linear contract counted in another asset than its base.
        NotCountedInBase { symbol: String, currency: String, base: String } =>
            "okx.properties.not_counted_in_base":
            "okx: {symbol}: a contract is counted in {currency}, not in the base asset {base}",
    }
}

vike_errors::error_enum! {
    /// Why a candle or funding history read (`crate::history`) has no answer: a request this source cannot express,
    /// or a page the venue answered with an error or a shape it does not document.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalOkxHistory with ids RefusalOkxHistoryId {
        /// An interval okx has no `bar` code for: the venue is not asked.
        UnsupportedInterval { interval: String } => "okx.history.unsupported_interval":
            "okx: unsupported interval {interval:?}",
        /// A non-zero `code` in the envelope: `what` names the read (`okx candles`, `okx funding`), `code` and `msg`
        /// are the venue's.
        VenueCode { what: &'static str, code: String, msg: String } => "okx.history.venue_code":
            "{what} code {code}: {msg}",
        /// An envelope with no `data` array.
        MissingData { what: &'static str } => "okx.history.missing_data": "{what}: missing data",
        /// A candle row that is not an array.
        RowNotArray => "okx.history.row_not_array": "okx candle row not array",
        /// A candle row the shared row mapper could not read; `why` is its words.
        RowUnread { why: String } => "okx.history.row_unread": "{why}",
        /// A body that is no JSON; `why` is the parser's words.
        NotJson { why: String } => "okx.history.not_json": "{why}",
        /// The latest-candles read answered a non-2xx status; `head` is the body's head.
        Http { status: u16, head: String } => "okx.history.http": "okx candles HTTP {status}: {head}",
        /// A funding read of a name that is no perpetual swap: only a swap has funding, and nothing is asked.
        FundingNotASwap { user: String } => "okx.history.funding_not_a_swap":
            "okx: {user:?} is not a perpetual swap, and funding is a swap's series (`BTCUSDT.P`, `BTCUSD.P`)",
    }
}

vike_errors::error_enum! {
    /// Why a name cannot be signed or read as an okx instrument (`crate::instrument`): no kept row names it, or its
    /// instId is of no class this adapter knows. Nothing was sent.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalOkxInstrument with ids RefusalOkxInstrumentId {
        /// No kept row (or two) answers the USER name (decision 0290); `why` is the kept list's words.
        NoKeptRow { why: String } => outcome NotSent, "okx.instrument.no_kept_row": "okx: {why}; nothing was sent",
        /// An instId of no known form: its class is never guessed (OKX-1).
        UnknownForm { inst_id: String } => outcome NotSent, "okx.instrument.unknown_form":
            "okx: `{inst_id}` is no instrument id of a spot pair, a SWAP or a dated future (`BASE-QUOTE`, \
             `BASE-QUOTE-SWAP`, `BASE-QUOTE-YYMMDD`); its class is not guessed and nothing was sent",
    }
}

vike_errors::error_enum! {
    /// Why an instrument other than the mounted one gets no signing client (`crate::execution`'s `foreign_rest` and
    /// `coin_fence`): the order, cancel or modify routed to it is refused in these words and nothing is sent. Each
    /// literal is the text the record always carried.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalOkxSign with ids RefusalOkxSignId {
        /// No `public/instruments` row of a spot pair or a dated future; `class` is the instId's `instType` word.
        NoClassRow { instrument: String, class: &'static str } => outcome NotSent, "okx.sign.no_class_row":
            "okx: cannot sign {instrument:?}: public/instruments lists no {class} row for it (unknown, not live on \
             this network, or the list was unreachable); the order was not sent",
        /// No `public/instruments` row of a SWAP.
        NoSwapRow { instrument: String } => outcome NotSent, "okx.sign.no_swap_row":
            "okx: cannot sign {instrument:?}: no SWAP instrument row for it (unknown instrument, not a SWAP — this \
             adapter trades SWAP only — or public/instruments was unreachable); the order was not sent",
        /// A row whose `instType` (`word`) is not the class the instId's shape names (`class`).
        TypeMismatch { instrument: String, class: &'static str, word: String } => outcome NotSent,
            "okx.sign.type_mismatch":
            "okx: cannot sign {instrument:?}: its name reads as a {class} instrument and the venue's row says \
             {word}; the order was not sent",
        /// A spot or future row that states no `instType` (only a SWAP row may omit it).
        NoInstType { instrument: String } => outcome NotSent, "okx.sign.no_inst_type":
            "okx: cannot sign {instrument:?}: the venue's row states no instType; the order was not sent",
        /// A spot pair or a dated future the venue lists in a `state` other than `live`.
        NotLive { instrument: String, state: String } => outcome NotSent, "okx.sign.not_live":
            "okx: cannot sign {instrument:?}: the venue lists it as {state}, not live; the order was not sent",
        /// A spot pair quoted in another money (`quote`, `no currency` when the row states none) than the ledger's.
        QuotedOff { instrument: String, quote: String, ledger: String } => outcome NotSent, "okx.sign.quoted_off":
            "okx: cannot sign {instrument:?}: it is quoted in {quote}, and the engine's ledger is {ledger}, so only a \
             {ledger}-quoted pair is traded; the order was not sent",
        /// A dated future settled in another money (`settle`, `no currency` when the row states none) than the
        /// ledger's.
        SettlesOff { instrument: String, settle: String, ledger: String } => outcome NotSent, "okx.sign.settles_off":
            "okx: cannot sign {instrument:?}: it settles in {settle}, and only a {ledger}-settled future is traded \
             (the engine's ledger is {ledger}); the order was not sent",
        /// A row whose `ctVal`, `lotSz` or `tickSz` is not a positive number: every order would size 0.
        NoUsableGrid { instrument: String, ct_val: f64, lot: f64, tick: f64 } => outcome NotSent,
            "okx.sign.no_usable_grid":
            "okx: cannot sign {instrument:?}: its instrument row has no usable ctVal/lotSz/tickSz \
             ({ct_val}/{lot}/{tick}); the order was not sent",
        /// A row whose contract multiplier is not 1: the wire size divides by `ctVal` alone.
        Multiplied { instrument: String, ct_mult: f64 } => outcome NotSent, "okx.sign.multiplied":
            "okx: cannot sign {instrument:?}: its contract multiplier ctMult is {ct_mult} (this adapter sizes a \
             contract by ctVal alone); the order was not sent",
        /// An instrument besides the mount of an engine on a coin-margined contract that is no coin-margined
        /// contract of its `coin` (decision 0258): `kind` says what it is, `settles` its settle coin.
        OtherCoin { instrument: String, coin: String, kind: String, settles: String } => outcome NotSent,
            "okx.sign.other_coin":
            "okx: cannot sign {instrument:?} on this engine: it is mounted on a coin-margined contract and keeps its \
             books in {coin}, and {instrument} is {kind} settled in {settles}; one engine holds one settle coin of \
             one kind (decision 0258). Trade it from an account mounted on it; the order was not sent",
    }
}

vike_errors::error_enum! {
    /// Why the account cannot be asked for what an operator or the gatewayhub's lane wants of it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalOkxAccount with ids RefusalOkxAccountId {
        /// The account holds no complete key trio: a leverage write or a mode heal is refused.
        NoKeySet => "okx.account.no_key_set":
            "the account holds no complete okx key set (key, secret, passphrase)",
        /// The same, for an operator's read of the account: nothing was asked.
        NoKeySetNothingAsked => "okx.account.no_key_set_nothing_asked":
            "the account holds no complete okx key set (key, secret, passphrase); nothing was asked",
        /// One of the account-wide open-order lists of an operator's read failed; `list` names it
        /// (`orders-pending`, `orders-algo-pending (conditional)`), `why` is the read's words.
        OpenOrdersUnread { list: String, why: String } => "okx.account.open_orders_unread":
            "okx {list} could not be read: {why}",
    }
}

vike_errors::error_enum! {
    /// Why the gatewayhub's leverage lane cannot read or write a figure on this account (`crate::account::leverage`,
    /// decision 0182): a mode the engine does not model, an answer of a shape the reader does not know, or a read that
    /// failed.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalOkxLeverage with ids RefusalOkxLeverageId {
        /// `acctLv` 1: no swap margin.
        AccountSpotOnly => "okx.leverage.account_spot_only":
            "the account is spot-only (acctLv 1): it has no swap margin",
        /// `acctLv` 4: no cross swap leverage.
        AccountPortfolioMargin => "okx.leverage.account_portfolio_margin":
            "the account is in portfolio margin (acctLv 4), which cannot set or read a cross swap leverage",
        /// An `acctLv` the reader does not know.
        AccountLevelUnknown { level: String } => "okx.leverage.account_level_unknown":
            "the account level acctLv {level} is not one this reader knows",
        /// `account/config` states no `acctLv`.
        AccountLevelAbsent => "okx.leverage.account_level_absent":
            "account/config carries no acctLv, so the account level is unknown",
        /// A position mode other than `net_mode`.
        PositionModeNotNet { mode: String } => "okx.leverage.position_mode_not_net":
            "the account's position mode is {mode:?}; this adapter orders net positions (posSide net)",
        /// `account/config` states no `posMode`.
        PositionModeAbsent => "okx.leverage.position_mode_absent":
            "account/config carries no posMode, so the position mode is unknown",
        /// `account/config` answered no row.
        ConfigNoRow => "okx.leverage.config_no_row": "account/config answered no row",
        /// An answer with no `data` array; `what` names the read.
        NoDataArray { what: &'static str } => "okx.leverage.no_data_array": "{what} carries no data array",
        /// No leverage row for the instrument.
        NoLeverageRow { symbol: String } => "okx.leverage.no_leverage_row":
            "the venue answered no leverage row for {symbol}",
        /// Several leverage rows: a long/short account.
        SeveralLeverageRows { count: usize, symbol: String } => "okx.leverage.several_leverage_rows":
            "the venue answered {count} leverage rows for {symbol}: a long/short account, and this adapter orders \
             net positions",
        /// The one leverage row is a long/short side's.
        LeverageRowNotNet => "okx.leverage.leverage_row_not_net":
            "the leverage row is for a long/short side, not net",
        /// The one leverage row is not cross.
        LeverageRowNotCross => "okx.leverage.leverage_row_not_cross": "the leverage row is not for cross margin",
        /// The leverage row carries no figure of at least 1.
        LeverageRowNoLever => "okx.leverage.leverage_row_no_lever": "the leverage row carries no usable lever",
        /// A position row of the instrument with no usable size: never read as flat.
        PositionNoSize { symbol: String } => "okx.leverage.position_no_size":
            "the {symbol} position row carries no usable pos",
        /// An open position on a long/short side.
        PositionNotNet { symbol: String } => "okx.leverage.position_not_net":
            "an open {symbol} position is a long/short side, not net",
        /// An open isolated position.
        PositionIsolated { symbol: String } => "okx.leverage.position_isolated":
            "an open {symbol} position is isolated; the engine models cross margin",
        /// `public/instruments` lists no SWAP of the instrument.
        NoSwapRow { symbol: String } => "okx.leverage.no_swap_row": "public/instruments lists no SWAP {symbol}",
        /// A contract that is not linear.
        NotLinear { symbol: String, kind: String } => "okx.leverage.not_linear":
            "{symbol} is a {kind} contract; this adapter trades linear swaps only",
        /// A spot pair holds no leverage (the reader's word).
        SpotHoldsNone { symbol: String } => "okx.leverage.spot_holds_none":
            "{symbol} is a spot pair and has no leverage to hold",
        /// A spot pair holds no leverage (the write's word): nothing was sent.
        SpotWriteRefused { symbol: String } => "okx.leverage.spot_write_refused":
            "okx: {symbol} is a spot pair, which holds no leverage; nothing was sent",
        /// A read the reader asked failed; `what` names it, `why` is the transport's or the envelope's words.
        Unread { what: &'static str, why: String } => "okx.leverage.unread": "{what} could not be read: {why}",
    }
}

vike_errors::error_enum! {
    /// What the start's account-mode probe (`crate::account::modes`) says when it cannot settle the account's modes,
    /// or names a level the venue may refuse orders on.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalOkxMode with ids RefusalOkxModeId {
        /// A read of the probe failed; `path` names it, `why` is the transport's or the envelope's words.
        Unread { path: &'static str, why: String } => "okx.mode.unread": "{path} could not be read: {why}",
        /// `account/config` answered no row.
        ConfigNoRow { path: &'static str } => "okx.mode.config_no_row": "{path} answered no row",
        /// A `posMode` word the adapter does not know: not guessed at.
        PositionModeUnknown { word: String } => "okx.mode.position_mode_unknown":
            "account/config answers posMode {word:?}, a word this adapter does not know",
        /// `account/config` states no `posMode`.
        PositionModeAbsent => "okx.mode.position_mode_absent": "account/config carries no posMode",
        /// A long/short account the bridge could not switch to net; `blocker` is what stopped it.
        LongShortBlocked { blocker: RefusalOkxModeSwitch } => "okx.mode.long_short_blocked":
            "the account is in long/short position mode and this adapter orders net positions, so OKX refuses its \
             orders; the bridge switches the account to net mode only while it is flat, and could not: {blocker}. \
             Close the positions and cancel the orders, then switch this account's engine off and on \
             (account.active) and the bridge switches the mode",
        /// `acctLv` 1 (Simple mode): named, never written.
        SimpleModeLevel => "okx.mode.simple_mode_level":
            "the account is in Simple mode (acctLv 1), which OKX may refuse swap orders on. This bridge does not \
             change an account level: choose single-currency or multi-currency margin mode in the OKX app or web \
             (Settings, Account mode), then restart this account's engine",
    }
}

vike_errors::error_enum! {
    /// What kept a long/short account from being switched to net ([`RefusalOkxMode::LongShortBlocked`]).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalOkxModeSwitch with ids RefusalOkxModeSwitchId {
        /// A flat-check read failed, so the account is not shown flat; `why` is that read's refusal.
        FlatUnread { why: Box<RefusalOkxMode> } => "okx.mode.blocker.flat_unread":
            "{why}, so the account cannot be shown flat",
        /// What the account holds (`1 open position(s) (BTC-USDT-SWAP); 2 resting order(s)`).
        NotFlat { found: String } => "okx.mode.blocker.not_flat": "it is not flat: {found}",
        /// The venue refused the write.
        WriteRefused { code: i64, msg: String } => "okx.mode.blocker.write_refused":
            "OKX refused set-position-mode (code {code}: {msg})",
        /// The write answered success and the read-back still says another mode.
        NotSwitched { mode: String } => "okx.mode.blocker.not_switched":
            "set-position-mode answered success but the account still reads posMode {mode:?}",
        /// The write was sent and the read-back failed.
        ReadBackFailed { why: Box<RefusalOkxMode> } => "okx.mode.blocker.read_back_failed":
            "set-position-mode was sent but the account could not be read back: {why}",
    }
}

vike_errors::error_enum! {
    /// Why the start does not mount its symbol (`crate::execution::mount_money`): the account is NOT RUNNING, with this
    /// reason, until the row can be read or the contract is one this adapter sizes.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalOkxMount with ids RefusalOkxMountId {
        /// A linear contract with a multiplier: every order would be the multiplier's times its size.
        LinearMultiplied { symbol: String, ct_mult: String } => outcome NotSent, "okx.mount.linear_multiplied":
            "okx exec REFUSES {symbol:?}: its contract multiplier ctMult is {ct_mult} and this adapter sizes a linear \
             contract by ctVal alone, so every order would be the multiplier's times its size; nothing is being sent",
        /// A coin-margined name whose row could not be read.
        InverseRowUnread { symbol: String } => outcome NotSent, "okx.mount.inverse_row_unread":
            "okx exec REFUSES {symbol:?}: it is a coin-margined contract and its instrument row could not be \
             fetched, so its contract value and settle coin are unknown; nothing is being sent until the row can be \
             read",
        /// A coin-margined row with no settle coin.
        InverseNoSettleCoin { symbol: String } => outcome NotSent, "okx.mount.inverse_no_settle_coin":
            "okx exec REFUSES {symbol:?}: its coin-margined row names no settle currency (settleCcy)",
        /// A coin-margined row with no usable contract value.
        InverseNoContractValue { symbol: String, ct_val: String } => outcome NotSent,
            "okx.mount.inverse_no_contract_value":
            "okx exec REFUSES {symbol:?}: its coin-margined row has no usable contract value (ctVal {ct_val})",
        /// A linear mount whose row could not be fetched: its `ctType` is unknown
        /// (`crate::execution::inverse_swap_refusal`, fail closed).
        LinearRowUnread { symbol: String } => outcome NotSent, "okx.mount.linear_row_unread":
            "okx exec REFUSES {symbol:?}: the instrument row could not be fetched, so its ctType is \
             unknown and an inverse swap (a contract counted in USD) would be sized in the wrong \
             unit — nothing is being sent until the row can be read",
        /// A contract the venue reports as not linear on a USDT ledger; `ct_type` is the venue's word.
        NotLinearContract { symbol: String, ct_type: String } => outcome NotSent, "okx.mount.not_linear_contract":
            "okx exec REFUSES {symbol:?}: the venue reports ctType {ct_type:?}, a contract counted in \
             the QUOTE currency (`ctVal` is USD on an inverse swap) and settled in the COIN (MEASURED on \
             the demo account, 2026-10-30: a BTC-USD-SWAP round trip paid its commission in BTC and moved the \
             account's BTC balance while its USDT balance did not move at all). This engine's ledger \
             and the balance the reconcile pass seeds it from are USDT, so the PnL of such a contract \
             would never reach the engine's equity — nothing is being sent. The market-data side of \
             this instrument works. Trading it needs an engine whose ledger is that coin (decision \
             0170's inverse engine, mounted on the inverse contract), not an admission into a USDT one.",
    }
}

/// The text of an instrument refusal, where the order path's and the reads' `String` errors carry it.
impl From<RefusalOkxInstrument> for String {
    fn from(refusal: RefusalOkxInstrument) -> Self {
        refusal.to_string()
    }
}

/// The text of a leverage refusal, where `vike_bridge_core::leverage_read::LeverageReader` carries it.
impl From<RefusalOkxLeverage> for String {
    fn from(refusal: RefusalOkxLeverage) -> Self {
        refusal.to_string()
    }
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;
