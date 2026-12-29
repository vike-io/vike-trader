//! **IBKR's refusals, declared once** (`vike_errors::error_enum!`, decision 0301): each has a stable id and ONE
//! text, and code and tests decide on the variant, never on the words.
//!
//! - [`RefusalIbkrSymbol`]: the answers to the gatewayhub's facts of a name (a stock, a forex pair, a dated
//!   future), the grammar of a contract name, the kept row a user name reads, the conversion rate and the account's
//!   base currency. [`crate::instrument::any_symbol::IbkrPropertiesError`] carries one in either outcome (a verdict
//!   or a "not now").
//! - [`RefusalIbkrVenueRead`]: an operator's `venue_read` of the account.
//! - [`RefusalIbkrConfig`]: the tier's gateway address rows, the login's accounts and the gateway the gatewayhub
//!   watches, the reasons an account does NOT RUN.
//! - [`RefusalIbkrRead`]: a bounded read of one `ibapi` subscription (`crate::reconcile::socket`'s `drain`), the error a
//!   reconcile pass and the operator's read carry.
//!
//! Every text is byte for byte the sentence the bridge said before it had an id. The seams of `vike-bridge-core`
//! (`SymbolPropertiesError`, `VenueAdapter::venue_read`) are handed the refusal with its id (`carried()`); the id does
//! not cross the String seams of `vike-execution`'s `ReconcileClient` or the rate errors (`QuoteRateError`): there the
//! bridge hands over the bare text (`Display`), never `rendered()`, so what another crate reads is unchanged.

use vike_venues::venue_urls::UrlRefusal;

use crate::transport::error_codes::IbkrError;

/// A wait in whole milliseconds, as the texts print it: a `u64`, never `Duration::as_millis`' `u128`, whose 16-byte
/// alignment would make every facts error too large to return (clippy's `result_large_err`).
#[must_use]
pub fn millis_of(wait: std::time::Duration) -> u64 {
    u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)
}

vike_errors::error_enum! {
    /// Why IBKR gives no facts for a name, or no rate for its currency.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalIbkrSymbol with ids RefusalIbkrSymbolId {
        // --- the grammar of a contract name (`crate::instrument::contract`'s `parse_simplified`)
        ContractNameTooShort { canonical: String } => "ibkr.symbol.contract_name.too_few_fields":
            "IBKR symbol {canonical:?}: expected at least SYMBOL.EXCHANGE.CURRENCY with no empty \
             field (a symbol or exchange code containing a '.' cannot be written in this grammar)",
        UnknownEquityExchange { canonical: String, exchange: String, currency: String } =>
            "ibkr.symbol.contract_name.unknown_equity_exchange":
            "IBKR symbol {canonical:?}: the three-field form SYMBOL.EXCHANGE.CURRENCY means a CASH \
             EQUITY, and {exchange:?} is not a known cash-equity exchange — it is refused rather than \
             defaulted, because reading a derivatives exchange as equity places the order in the wrong \
             instrument. Name the security type: SYMBOL.{exchange}.{currency}.STK|CASH|IND|CRYPTO, \
             SYMBOL.{exchange}.{currency}.FUT.YYYYMMDD[.MULTIPLIER], or \
             SYMBOL.{exchange}.{currency}.OPT.YYYYMMDD.STRIKE.C|P[.MULTIPLIER]",
        UnknownSecurityType { canonical: String, claim: String, accepted: String } =>
            "ibkr.symbol.contract_name.unknown_security_type":
            "IBKR symbol {canonical:?}: {claim:?} is not a security type this venue accepts in a \
             canonical — one of {accepted} (an unrecognised code is refused rather than forwarded, because \
             the wire would take it and mean something by it)",
        FutureWithoutExpiry { canonical: String } => "ibkr.symbol.contract_name.future_without_expiry":
            "IBKR symbol {canonical:?}: a FUT canonical is \
             SYMBOL.EXCHANGE.CURRENCY.FUT.YYYYMMDD[.MULTIPLIER] — a futures contract \
             without its expiry names a whole ladder of contracts rather than one, and the \
             exchange's own month code (the Z5 in ESZ5) is NOT decoded because its \
             single-digit year is ambiguous across decades",
        OptionWithoutTerms { canonical: String } => "ibkr.symbol.contract_name.option_without_terms":
            "IBKR symbol {canonical:?}: an OPT canonical is \
             SYMBOL.EXCHANGE.CURRENCY.OPT.YYYYMMDD.STRIKE.C|P[.MULTIPLIER] — expiry, \
             strike and right are all required, because any two of them name many contracts",
        StockTrailingFields { canonical: String, extra: usize } =>
            "ibkr.symbol.contract_name.stock_trailing_fields":
            "IBKR symbol {canonical:?}: a STK canonical is SYMBOL.EXCHANGE.CURRENCY.STK[.CONID] — \
             at most one field after the security type, the contract id (got {extra} extra)",
        ClaimTakesNoField { canonical: String, claim: String, extra: usize } =>
            "ibkr.symbol.contract_name.claim_takes_no_field":
            "IBKR symbol {canonical:?}: a {claim} canonical takes no field after the \
             security type (got {extra} extra) — only FUT and OPT do",
        NotACurrencyCode { canonical: String, currency: String } =>
            "ibkr.symbol.contract_name.not_a_currency_code":
            "IBKR symbol {canonical:?}: {currency:?} is not a three-letter currency code (IBKR names \
             the settlement currency, e.g. USD / EUR / GBP) — check the field order",
        ExpiryNotADate { canonical: String, expiry: String } => "ibkr.symbol.contract_name.expiry_not_a_date":
            "IBKR symbol {canonical:?}: expiry {expiry:?} is not YYYYMM or YYYYMMDD. The \
             exchange's month code (Z5, H6, …) is deliberately NOT accepted: its single-digit year \
             names December 2025, 2035 and 2015 alike, and guessing which is how an order lands on \
             the wrong contract",
        StrikeNotPositive { canonical: String, strike: String } =>
            "ibkr.symbol.contract_name.strike_not_positive":
            "IBKR symbol {canonical:?}: strike {strike:?} is not a positive decimal number",
        OptionRightUnknown { canonical: String, right: String } =>
            "ibkr.symbol.contract_name.option_right_unknown":
            "IBKR symbol {canonical:?}: option right {right:?} must be C / CALL or P / PUT",
        ContractIdNotPositive { canonical: String, id: String } =>
            "ibkr.symbol.contract_name.contract_id_not_positive":
            "IBKR symbol {canonical:?}: contract id {id:?} must be a positive whole number (IBKR's conId, \
             e.g. 265598 for AAPL)",
        MultiplierNotWhole { canonical: String, multiplier: String } =>
            "ibkr.symbol.contract_name.multiplier_not_whole":
            "IBKR symbol {canonical:?}: multiplier {multiplier:?} must be a whole number of units (IBKR sends \
             it as a numeric string, e.g. 50 for the E-mini or 100 for a listed option)",

        // --- the kept row a user name reads (`crate::instrument::contract`'s `operator_row_of`, `contract_of_row`)
        /// A WIRE name typed where a user name belongs.
        WireNameTyped { typed: String, name: String } => "ibkr.symbol.kept_row.wire_name_typed":
            "ibkr: `{typed}` is the venue's spelling of `{name}`: an instrument is named by its user name, \
             `{name}` (decision 0290)",
        /// `why` is `vike_catalog::kept_row_of_user_name`'s sentence.
        NoKeptRow { why: String } => "ibkr.symbol.kept_row.missing":
            "ibkr: {why}. IBKR lists nothing, so an instrument is the operator's row: `vike-trader data \
             instruments add --venue ibkr <SYMBOL.EXCHANGE.CURRENCY> --asset-class equity|fx|future --base <BASE> \
             --quote <CCY> --tick <T> --point-scale <1/T>`",
        /// No ibkr list is kept in this process: `why` is `vike_catalog::kept_row_of_user_name`'s sentence.
        NoKeptList { why: String } => "ibkr.symbol.kept_row.no_list": "ibkr: {why}",
        /// `stated` is what the row says it is, `read` what its name reads as.
        KeptRowDisagrees { wire: String, stated: String, read: String } => "ibkr.symbol.kept_row.disagrees":
            "ibkr: the kept row `{wire}` says it is {stated}, and its name reads as {read}: the row is refused \
             until the operator states it again (`vike-trader data instruments rm --venue ibkr {wire}`, then `add`)",

        // --- a stock by name (`crate::instrument::any_symbol`)
        // The stock rows write `crate::instrument::any_symbol`'s `STOCK_NAME_HINT` (and `FOREX_REFUSAL`) out, so each
        // renders back to its words; `refusals_tests` holds them to the consts.
        ForexIsNotAStock { name: String } => "ibkr.symbol.stock.forex_is_not_a_stock":
            "`{name}` is not an IBKR stock name (an IBKR stock is admitted as `TICKER.SMART.CCY`, e.g. \
             `AAPL.SMART.USD` (a ticker of letters and digits, `_` for the space of a class share such as `BRK_B`, \
             routed SMART, with its currency; pin one contract with `TICKER.SMART.CCY.STK.<conId>`, e.g. \
             `AAPL.SMART.USD.STK.265598`; forex, futures, options and an explicit exchange are not admitted by \
             name)). an IBKR forex pair is a CASH position: buying it changes the account's cash balances in two \
             currencies and books no margin profit, which this engine's margin-account model does not hold, so it \
             is refused and not converted",
        StockContractIdNotPositive { name: String, id: String } =>
            "ibkr.symbol.stock.contract_id_not_positive":
            "`{name}` is not an IBKR stock name: the contract id {id:?} is not a positive whole \
             number (an IBKR stock is admitted as `TICKER.SMART.CCY`, e.g. `AAPL.SMART.USD` (a ticker of letters \
             and digits, `_` for the space of a class share such as `BRK_B`, routed SMART, with its currency; pin \
             one contract with `TICKER.SMART.CCY.STK.<conId>`, e.g. `AAPL.SMART.USD.STK.265598`; forex, futures, \
             options and an explicit exchange are not admitted by name))",
        NotAStockName { name: String } => "ibkr.symbol.stock.not_a_stock_name":
            "`{name}` is not an IBKR stock name (an IBKR stock is admitted as `TICKER.SMART.CCY`, e.g. \
             `AAPL.SMART.USD` (a ticker of letters and digits, `_` for the space of a class share such as `BRK_B`, \
             routed SMART, with its currency; pin one contract with `TICKER.SMART.CCY.STK.<conId>`, e.g. \
             `AAPL.SMART.USD.STK.265598`; forex, futures, options and an explicit exchange are not admitted by \
             name))",
        StockOfAnotherCurrency { name: String, currency: String, account_currency: String } =>
            "ibkr.symbol.stock.another_currency":
            "`{name}` is a {currency} stock and this account's money is {account_currency}: the \
             ledger is one currency and nothing converts, so only a {account_currency} stock is admitted",
        NoContractForTicker { name: String, ticker: String } => "ibkr.symbol.stock.no_contract":
            "{name}: the gateway's symbol search names no contract with the ticker {ticker}",
        /// `kinds` is the secType words the ticker names, joined.
        TickerNamesNoStock { name: String, ticker: String, kinds: String } => "ibkr.symbol.stock.no_stock":
            "{name}: the ticker {ticker} names only {kinds} contracts here and no stock; this adapter \
             admits a stock by name",
        StockInOtherCurrencies { name: String, ticker: String, others: String, currency: String } =>
            "ibkr.symbol.stock.listed_in_other_currencies":
            "{name}: the stock {ticker} is listed here in {others} only, not in {currency}; a stock of \
             another currency is another contract and is not admitted",
        /// `first` is the lowest conId, the example spelled.
        AmbiguousStock { name: String, ticker: String, count: usize, currency: String, listed: String, first: i32 } =>
            "ibkr.symbol.stock.ambiguous":
            "{name} is ambiguous: the ticker {ticker} names {count} stocks in {currency} ({listed}); an order on it \
             would draw TWS error 200, so it is refused and not picked from. Name the one you mean by its \
             contract id: `{ticker}.SMART.{currency}.STK.<conId>`, for example `{ticker}.SMART.{currency}.STK.{first}`",
        NoStockDetails { name: String, conid: i32 } => "ibkr.symbol.stock.no_details":
            "{name}: the gateway returned no contract details for conId {conid}",
        StockDetailsDisagree { name: String, row: String, conid: i32, chosen: i32 } =>
            "ibkr.symbol.stock.details_disagree":
            "{name}: the contract details name {row} (conId {conid}) and not the stock the search \
             chose (conId {chosen}); nothing is admitted on a disagreement",
        StockMultiplier { name: String, multiplier: String } => "ibkr.symbol.stock.multiplier":
            "{name}: the contract carries a multiplier of {multiplier}, and the engine books a \
             share as quantity times price",
        NoSizeRules { name: String } => "ibkr.symbol.stock.no_size_rules":
            "{name}: size rules unavailable (the contract details carry neither a minimum size nor a \
             size increment), so the order size grid and minimum are unknown",
        StockNoSizeIncrement { name: String } => "ibkr.symbol.stock.no_size_increment":
            "{name}: the contract details carry no size increment (missing or zero), so the order \
             size grid is unknown",
        /// Judged for a FOREIGN-currency stock only (`crate::instrument::any_symbol`'s `price_magnifier_refusal`).
        ForeignPriceMagnifier { name: String, magnifier: i32, currency: String } =>
            "ibkr.symbol.stock.foreign_price_magnifier":
            "ibkr: {name}: the contract carries a price magnifier of {magnifier} (a share quoted in whole {currency} \
             units carries 1), so the unit its prices are reported in is not known and a price in a minor unit \
             (pence, cents, agorot) would be booked 100 times too high: a stock of another currency than the \
             account's is not admitted on it",
        PriceMagnifierNotRead { name: String } => "ibkr.symbol.stock.price_magnifier_not_read":
            "ibkr: {name}: the contract's price magnifier was not read, so the unit its prices are reported in \
             is not known and a stock of another currency than the account's is not admitted on it",

        // --- the grid of any class (`crate::instrument::any_symbol`'s `grid_tick_of`) and its size rules
        NoMinimumTick { name: String } => "ibkr.symbol.grid.no_minimum_tick":
            "{name}: the contract details carry no minimum tick (missing or zero)",
        MarketRuleIdNotANumber { name: String, word: String } => "ibkr.symbol.grid.market_rule_id_not_a_number":
            "{name}: the market rule id {word:?} is not a number",
        NoMarketRule { name: String, min_tick: f64 } => "ibkr.symbol.grid.no_market_rule":
            "{name}: the contract names no market rule, so the price bands behind its minimum tick \
             ({min_tick}) cannot be read",
        TooManyMarketRules { name: String, count: usize } => "ibkr.symbol.grid.too_many_market_rules":
            "{name}: the contract names {count} distinct market rules (more than 4); \
             its price grid is not read",
        MarketRuleNoBand { name: String, id: i32 } => "ibkr.symbol.grid.market_rule_no_band":
            "{name}: market rule {id} has no price band",
        MarketRuleIncrement { name: String, id: i32, increment: f64 } =>
            "ibkr.symbol.grid.market_rule_increment":
            "{name}: market rule {id} has a band with an increment of {increment}",
        MarketRuleLowEdge { name: String, id: i32, low_edge: f64 } => "ibkr.symbol.grid.market_rule_low_edge":
            "{name}: market rule {id} has a band with a low edge of {low_edge}",
        RulesDoNotNestAtPrice { name: String, price: f64, increment: f64, coarsest: f64 } =>
            "ibkr.symbol.grid.rules_do_not_nest_at_price":
            "{name}: the market rules of its exchanges do not nest at the price {price} ({increment} does \
             not divide {coarsest}), so no single tick is valid at every exchange",
        BandsDoNotNest { name: String, finest: f64, increment: f64 } => "ibkr.symbol.grid.bands_do_not_nest":
            "{name}: the price bands of its market rules do not nest ({finest} does not divide \
             {increment}), so the finest band's grid is not a grid of the others",
        NoSizeIncrement { name: String } => "ibkr.symbol.grid.no_size_increment":
            "{name}: the contract details carry no size increment, so the order size grid is unknown",
        MinimumSize { name: String, min_qty: f64 } => "ibkr.symbol.grid.minimum_size":
            "{name}: the contract details carry a minimum size of {min_qty}",

        // --- a forex pair or a dated future by name (`crate::instrument::any_symbol::forex_future`)
        OptionNotAdmitted { name: String } => "ibkr.symbol.class.option":
            "`{name}`: an IBKR option is not admitted: this engine has no option payoff and no short-option margin \
             model (a long option's premium is its whole cost and a short one's margin is the venue's portfolio \
             figure), so it is refused by name and never booked as a share",
        /// `sec_type` is IB's word for the class the name claims.
        ClassNotAdmitted { name: String, sec_type: String } => "ibkr.symbol.class.not_admitted":
            "`{name}` is a {sec_type} contract and this adapter admits a stock, a forex pair on IDEALPRO or a dated \
             cash-settled future by name",
        ForexNotOnIdealpro { name: String, exchange: String } => "ibkr.symbol.forex.not_on_idealpro":
            "`{name}`: a forex pair is admitted on IDEALPRO only, not on {exchange}",
        NotAForexPair { name: String } => "ibkr.symbol.forex.not_a_pair":
            "`{name}` is not a forex pair: a pair is two different three-letter currencies, `EUR.USD.IDEALPRO`",
        FutureNamesNoExpiry { name: String } => "ibkr.symbol.future.no_expiry":
            "`{name}`: a future names its expiry, `ES.CME.USD.FUT.20261218`",
        NotAFuturesRoot { name: String, root: String } => "ibkr.symbol.future.not_a_root":
            "`{name}`: {root:?} is not a futures root",
        NoDetails { name: String } => "ibkr.symbol.class.no_details":
            "{name}: the gateway returned no contract details",
        DetailsNameAnotherKind { name: String, sec_type: String, conid: i32, wanted: String } =>
            "ibkr.symbol.class.another_kind":
            "{name}: the contract details name a {sec_type} contract (conId {conid}) and not a {wanted}",
        /// `listed` names each contract, at most eight.
        AmbiguousContract { name: String, count: usize, listed: String } => "ibkr.symbol.class.ambiguous":
            "{name} is ambiguous: it names {count} contracts ({listed}); state the one you mean (a future's multiplier \
             as the last field of its name)",
        PriceMagnifierUnknown { name: String, magnifier: i32 } => "ibkr.symbol.class.price_magnifier":
            "{name}: the contract carries a price magnifier of {magnifier}, so the unit its prices are reported in is not known",
        /// `pair` is the details' `SYMBOL.CURRENCY`.
        PairDisagrees { name: String, pair: String, conid: i32 } => "ibkr.symbol.forex.details_disagree":
            "{name}: the contract details name {pair} (conId {conid}) and not the pair asked for; nothing is admitted on a disagreement",
        IdealproMinimumCurrency { name: String, size: f64, currency: String, base: String } =>
            "ibkr.symbol.forex.idealpro_minimum_currency":
            "{name}: the venue states its IdealPro minimum as {size} {currency}, which is not the pair's base currency {base}; the order size floor is unknown",
        /// `roots` is the operator's `ibkr_cash_settled_root` rows, joined.
        RootNotCashSettled { name: String, root: String, roots: String } => "ibkr.symbol.future.root_not_cash_settled":
            "{name}: the root {root} is not admitted: only the cash-settled equity-index futures ({roots}) are, because \
             IB closes a position in a future that settles by delivery before its last trading day, at prices the \
             engine would carry as a position the venue no longer holds",
        NoLastTradingDay { name: String, conid: i32 } => "ibkr.symbol.future.no_last_trading_day":
            "{name}: the contract details state no last trading day (conId {conid}), so its expiry cannot be guarded",
        LastTradesAnotherDay { name: String, day: String, conid: i32, expiry: String } =>
            "ibkr.symbol.future.last_trades_another_day":
            "{name}: the contract of that name last trades on {day} (conId {conid}), not on {expiry}",
        LastTradingDayNotADay { name: String, day: String } => "ibkr.symbol.future.last_trading_day_not_a_day":
            "{name}: the last trading day {day} is not a calendar day",
        FutureDelivered { name: String, day: String } => "ibkr.symbol.future.delivered":
            "{name}: the contract last traded on {day}, which has begun or passed, and a future at its last trading \
             day is not admitted (nothing in the engine rolls or closes it at expiry); name the next month",
        NoUsableMultiplier { name: String, multiplier: String } => "ibkr.symbol.future.no_usable_multiplier":
            "{name}: the contract carries no usable multiplier ({multiplier:?}), so what one contract is worth is unknown",
        MultiplierDisagrees { name: String, claimed: f64, multiplier: f64 } =>
            "ibkr.symbol.future.multiplier_disagrees":
            "{name}: the name claims a multiplier of {claimed} and the contract carries {multiplier}",
        /// `typed` is the name as asked, `symbol` the one this contract is named by.
        NotTheCanonicalName { typed: String, symbol: String } => "ibkr.symbol.future.not_the_canonical_name":
            "{typed}: this contract is named `{symbol}` here (the venue's exchange and its last trading day): \
             spell it that way, so that one position has one name",
        /// A node that converts nothing (`crate::symbol_properties`'s `ledger_refusal`).
        LedgerCurrency { name: String, money: String } => "ibkr.symbol.ledger_currency":
            "ibkr: `{name}` counts its money in {money} and this account's ledger is \
             USD: only a node that converts a quote currency admits it",

        // --- the gateway, not answering (a "not now")
        /// `what` names the request, `why` the gateway's error.
        DidNotAnswer { what: String, why: String } => "ibkr.symbol.gateway.did_not_answer":
            "ibkr: {what} did not answer: {why}",
        /// A cpapi account opens no ibapi socket: refused by name before any dial.
        CpapiBackend { why: IbkrError } => "ibkr.symbol.gateway.cpapi_backend": "{why}",
        /// The data lane refused the dial, or the read outlived its bound.
        DataConnection { why: IbkrError } => "ibkr.symbol.gateway.data_connection": "{why}",

        // --- the conversion rate (`crate::account::quote_rate`)
        MinorUnitCurrency { listing: String, minor: String, currency: String, major: String } =>
            "ibkr.symbol.rate.minor_unit_currency":
            "ibkr: IBKR is known to quote {listing} stocks in {minor} while the contract says {currency}, and which \
             listings and whether this adapter's prices are in that minor unit is not measured: a rate for \
             {major} would value such a stock 100 times too high, so a {currency} stock is not admitted",
        RateCodeNotACurrency { code: String } => "ibkr.symbol.rate.not_a_currency_code":
            "`{code}` is not a currency code",
        RateOfTheLedgersOwn { currency: String } => "ibkr.symbol.rate.ledger_own_currency":
            "{currency} is the ledger's own currency: nothing converts",
        /// `why` is the pair read's own words.
        PairReadFailed { base: String, counter: String, why: String } => "ibkr.symbol.rate.pair_read_failed":
            "{base}.{counter}: {why}",
        NoForexPair { quote: String, account: String, base: String, counter: String } =>
            "ibkr.symbol.rate.no_forex_pair":
            "IBKR lists no forex pair between {quote} and {account} (neither {base}.{counter} \
             nor {counter}.{base}), so there is no rate to convert {quote} into {account}",
        QuoteNotRealTime { pair: String, delay: String } => "ibkr.symbol.rate.quote_not_real_time":
            "the {pair} quote is {delay} data, not real-time, so it is not a rate",
        QuoteNotTwoSided { pair: String, bid: f64, ask: f64 } => "ibkr.symbol.rate.quote_not_two_sided":
            "the {pair} quote has no usable two-sided price (bid {bid}, ask {ask})",
        BookCrossed { pair: String, bid: f64, ask: f64 } => "ibkr.symbol.rate.book_crossed":
            "the {pair} book is crossed (bid {bid} above ask {ask})",
        SpreadTooWide { pair: String, bid: f64, ask: f64, percent: f64 } => "ibkr.symbol.rate.spread_too_wide":
            "the {pair} spread ({bid} / {ask}) is wider than {percent}% of the mid, which is not a market",
        /// `per_quote` is the rate the mid gave.
        MidGivesNoRate { pair: String, mid: f64, per_quote: f64 } => "ibkr.symbol.rate.mid_gives_no_rate":
            "the {pair} mid {mid} gives no usable rate ({per_quote})",
        /// The sanity gate (`crate::account::quote_rate`'s `check_against_previous`).
        RateMovedTooFar {
            pair: String,
            now: f64,
            currency: String,
            age_secs: u64,
            was: f64,
            previous_pair: String,
            step: f64,
        } => "ibkr.symbol.rate.moved_too_far":
            "the {pair} read gives {now} ledger units per {currency} where the read {age_secs} s ago gave {was} \
             ({previous_pair}): a move of {step:.1} times in one read is past the engine's 1.5x \
             step, so it is a flipped or frozen quote and not a rate",
        NoTwoSidedQuote { millis: u64 } => "ibkr.symbol.rate.no_two_sided_quote":
            "no two-sided quote arrived within {millis} ms",
        QuoteLinkGone { code: i32, message: String } => "ibkr.symbol.rate.link_gone":
            "the gateway's link is gone (notice {code}: {message})",
        QuoteStreamSilent { millis: u64 } => "ibkr.symbol.rate.quote_stream_silent":
            "the quote stream ended or stayed silent for {millis} ms with no two-sided price",
        /// A failed read remembered (`crate::instrument::any_symbol::socket`'s `RATE_FAIL_KEEP`): `why` is its words.
        RateReadFailedRecently { why: String, age_secs: u64, keep_secs: u64 } =>
            "ibkr.symbol.rate.failed_recently":
            "{why} (the same read failed {age_secs} s ago and is not asked again for {keep_secs} s)",
        /// The rate's failure as the node reads it (`crate::symbol_properties`' `rate_refusal`).
        NoRateIn { currency: String, base: String, why: String } => "ibkr.symbol.rate.none_in_base":
            "no rate for {currency} in {base} ({why})",
        NoRate { currency: String, why: String } => "ibkr.symbol.rate.none": "no rate for {currency} ({why})",

        // --- the account's base currency (the account summary's `NetLiquidation` rows)
        SummaryCurrencyNotACode { tag: String, currency: String } => "ibkr.symbol.base.not_a_currency_code":
            "ibkr: the account summary's {tag} row names `{currency}` as its currency, which is no \
             currency code, so the account's base currency is not known",
        SummaryNoRow { tag: String } => "ibkr.symbol.base.no_row":
            "ibkr: the account summary carries no {tag} row for the configured account, so its base \
             currency is not known",
        SummaryManyCurrencies { count: usize, currencies: String, tag: String } =>
            "ibkr.symbol.base.many_currencies":
            "ibkr: the account summary states {count} different currencies ({currencies}) for {tag}, so no single \
             base currency is known",
        SummaryDidNotEnd { millis: u64 } => "ibkr.symbol.base.summary_did_not_end":
            "ibkr: the account summary did not end within {millis} ms",
        /// `why` is `ibapi`'s error.
        SummaryFailed { why: String } => "ibkr.symbol.base.summary_failed": "ibkr: the account summary: {why}",
        SummaryCut => "ibkr.symbol.base.summary_cut": "ibkr: the account summary ended before its end marker",
        BaseCurrencyChanged { read: String, was: String } => "ibkr.symbol.base.changed":
            "ibkr: the account's base currency reads {read} where this gatewayhub read {was} before, and \
             the engine's ledger is anchored to {was}: no rate is stated until the account is started \
             again (set its `account.active` off and on)",
    }
}

vike_errors::error_enum! {
    /// Why an operator's `venue_read` of an IBKR account lists nothing (`crate::adapter`'s `venue_read`,
    /// `crate::reconcile::venue_read`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalIbkrVenueRead with ids RefusalIbkrVenueReadId {
        AccountDoesNotArm => "ibkr.venue_read.account_does_not_arm":
            "the account does not arm here (`vike-trader trade health` says \
             why), so it has no reconcile connection to read on; nothing was asked",
        CpapiBackend => "ibkr.venue_read.cpapi_backend":
            "not offered by ibkr on the cpapi backend: only the socket \
             backend's reconcile connection lists the open orders",
        NoReconcileConnection => "ibkr.venue_read.no_reconcile_connection":
            "ibkr: this account's reconcile connection is not running in this daemon \
             (reconciliation off, the cpapi backend, or its connect failed), and this read opens no IB Gateway \
             connection of its own (each one takes an API client id); read it while the account's reconcile runs",
        /// `why` is `ibapi`'s error.
        AskFailed { why: String } => "ibkr.venue_read.ask_failed": "ibkr open orders: {why}",
        /// Shown under the read refusal's own id (`carries why`).
        Read { why: RefusalIbkrRead } => carries why, "ibkr.venue_read.read_failed": "{why}",
        ConnectionClosed => "ibkr.venue_read.connection_closed":
            "ibkr: the reconcile connection closed during the read; nothing is listed",
    }
}

vike_errors::error_enum! {
    /// Why an IBKR account does NOT RUN on its configuration: the tier's gateway rows (`crate::config`'s
    /// `gateway_addresses`, and the gateway the gatewayhub watches, `crate::gateway_watch`) and the login's accounts
    /// (`crate::config`'s `account_from_gateway`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalIbkrConfig with ids RefusalIbkrConfigId {
        /// The `venue_url` row's own refusal (missing, plaintext, a demo row that is the live one).
        AddressRow { refusal: UrlRefusal } => "ibkr.config.address_row": "{refusal}",
        /// `tier` is the row's type word (`demo`, `live`).
        SocketRowNotHostPort { tier: String, socket: String } => "ibkr.config.socket_row_not_host_port":
            "ibkr: the {tier} trade socket gateway row `{socket}` is not host:port",
        /// `count` is how many accounts the login manages, never their numbers.
        NoAccountStored { count: usize } => "ibkr.config.no_account_stored":
            "the IB Gateway login manages {count} account(s) and this ibkr account stores no `ACCOUNT` \
             field, so nothing says which one to trade and none is: the `ACCOUNT` field picks one \
             (`vike-trader secrets set --id <id> ACCOUNT`, the number on stdin)",
        /// The gatewayhub's watch of the gateway (`crate::gateway_watch`'s `IbkrGateway::supervised`).
        BackendWordUnknown { tier: String, word: String } => "ibkr.config.backend_word_unknown":
            "venue.ibkr.{tier}.backend `{word}` is none of socket, cpapi, oauth",
        GatewayAddressNotHostPort { socket: String } => "ibkr.config.gateway_address_not_host_port":
            "the ibkr gateway address `{socket}` is not host:port",
        AccountNotManaged { count: usize } => "ibkr.config.account_not_managed":
            "the IB Gateway login does not manage this ibkr account's `ACCOUNT` (the login manages {count} \
             account(s)), so nothing is traded: the `ACCOUNT` field must name one of the login's \
             accounts, or stay unset on a login that manages exactly one",
    }
}

vike_errors::error_enum! {
    /// Why one bounded read of an `ibapi` subscription gave no whole answer (`crate::reconcile::socket`'s `drain`): a
    /// list that stopped early is never read as the venue's whole answer.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalIbkrRead with ids RefusalIbkrReadId {
        /// `what` names the read (`positions`, `open orders`).
        NoEnd { what: String, deadline: std::time::Duration } => "ibkr.read.no_end":
            "ibkr {what}: no end of the reply within {deadline:?}",
        /// `why` is `ibapi`'s error.
        Failed { what: String, why: String } => "ibkr.read.failed": "ibkr {what}: {why}",
        CutBeforeMarker { what: String } => "ibkr.read.cut_before_marker":
            "ibkr {what}: the stream ended before its end marker",
    }
}

vike_errors::error_enum! {
    /// Why an order, a cancel or a modify of this venue was refused, not sent, or ended in doubt: each literal the words
    /// its event always carried (decision 0319). IB's own words with nothing of ours around them are
    /// `vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said`, never a variant here; `words` is IB's or the
    /// transport's sentence inside one of ours. A refusal of a cancel or a place says its record's catalog id through
    /// its outcome ([`RefusalIbkrOrder::refusal`]).
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalIbkrOrder with ids RefusalIbkrOrderId {
        // --- the submit gate (`crate::execution`'s `submit_refusal`) and the loop's own refusals
        /// The order-update stream is dead (`words`: why it died).
        StreamDead { words: String } => outcome NotSent, "ibkr.order.stream_dead":
            "ibkr order-update stream is DEAD ({words}) — the venue accepts no further orders on this mount; restart \
             it to reconnect",
        /// The gateway says it has no link to IBKR's servers.
        NoServerLink => outcome NotSent, "ibkr.order.no_server_link":
            "ibkr: IB Gateway says it has no link to IBKR's servers right now (1100/2110), so this order was NOT sent; \
             send it again when the link is back",
        StreamDiedInHandshake { words: String } => outcome NotSent, "ibkr.order.stream_died_in_handshake":
            "ibkr order-update stream died during the handshake ({words})",
        /// No `nextValidId` and/or account list within `wait_s` seconds.
        HandshakeIncomplete { wait_s: u64 } => outcome NotSent, "ibkr.order.handshake_incomplete":
            "ibkr venue handshake incomplete after {wait_s}s (no nextValidId and/or no account list) — refusing \
             rather than placing an order under a guessed order id",
        /// A submit while the connection does not know the venue's open orders (one plain line:
        /// `the_unlearned_refusal_is_one_plain_line`).
        Unlearned => outcome NotSent, "ibkr.order.unlearned":
            "ibkr: this connection has not learned the orders this client already has at the venue, so an order id \
             handed out now could be a resting order's and would modify it; the order was NOT sent. If the learning \
             is still running, retry when the connection reports itself up; if it FAILED (the journal has an ibkr \
             error line saying why) it stays closed to orders: clear foreign or stale orders in TWS, then restart \
             the gatewayhub to rebuild the session",
        /// A cancel or modify of an order client id this connection does not know.
        UnknownOrder => outcome NotSent, "ibkr.order.unknown_order":
            "ibkr: no venue order is known for this order client id on this connection (it did not rest here, it \
             finished, or the connection has not learned the venue's open orders); the request was NOT sent",
        CancelStreamDead => outcome NotSent, "ibkr.order.cancel_stream_dead":
            "ibkr: the order-update stream is dead, so this cancel was NOT sent; the order's venue state is unknown, \
             check it in TWS",
        /// A cancel written that IB had not answered when the stream died (`words`: why it died).
        CancelStreamDied { words: String } => outcome OutcomeUnknown, "ibkr.order.cancel_stream_died":
            "cancel outcome unknown (the venue may have cancelled it; the order stays live until the venue's word or \
             a read by its order client id ends it): ibkr: the order-update stream died ({words}) after this cancel \
             was written and before IB answered it; check the order in TWS",
        /// The doors' order-terms rules, asked again here.
        OrderTerms { why: vike_model::RefusalOrderTerms } => carries why, outcome NotSent, "ibkr.order.order_terms":
            "ibkr: {why}; nothing was sent",
        /// The order, or a modify's new terms, has no lent grid to sign on (`vike_bridge_core::grid_cell::GridBookLent`).
        Grid { why: vike_bridge_core::refusals::RefusalBridgeCoreOrder } => carries why, outcome NotSent,
            "ibkr.order.grid": "{why}",
        /// A submit whose symbol does not name one contract (`crate::instrument::contract`'s
        /// `typed_contract_of_user_name`), in the symbol refusal's words alone: NOT SENT (`order.not_sent`), where the
        /// symbol refusal itself stays a facts verdict (`Refused`).
        SubmitContractNotOne { why: Box<RefusalIbkrSymbol> } => carries why, outcome NotSent,
            "ibkr.order.submit_contract_not_one": "{why}",
        // --- a close that waited (`crate::execution`'s `size_late_close`)
        LateClose { why: vike_bridge_core::refusals::RefusalBridgeCoreOrder } => carries why, outcome NotSent,
            "ibkr.order.late_close": "{why}",
        /// The shared refusal of a close, with what is held and what is still on its way.
        LateCloseWithOut { why: vike_bridge_core::refusals::RefusalBridgeCoreOrder, held: f64, out: f64 } =>
            carries why, outcome NotSent, "ibkr.order.late_close_with_out":
            "{why} (held {held}, {out} already on its way)",
        /// `why` is the last thing that stopped it (this loop's words around a read's).
        NeverSized { why: String, symbol: String } => outcome NotSent, "ibkr.order.close_never_sized":
            "ibkr: this close was NOT sent and what it was closing is STILL OPEN: it waited behind earlier calls to \
             the gateway and could not be sized against the position ({why}), and IB's order has no reduce-only \
             word, so sent blind it could open a position the other way. Check {symbol} in TWS and close it there, \
             or send the close again",
        OrderIdsSpent => outcome NotSent, "ibkr.order.order_ids_spent":
            "ibkr: this connection has used every order id it can allocate; restart it",
        // --- an order priced off delayed data (`crate::execution::delayed_order`); `word` and `age` are its label's
        DelayedPegged { symbol: String, word: String, age: String, band: f64 } => outcome NotSent,
            "ibkr.order.delayed_pegged":
            "ibkr: a PEGGED order on {symbol} is refused: its price is {word} data{age}, and the venue keeps a pegged \
             order at a live quote nobody here can see, whatever its anchor, whether it opens or closes a position. \
             Send a LIMIT order priced within {band:.0} percent of the {word} price",
        /// `kind` is `MARKET` or `MARKET-TO-LIMIT`.
        DelayedMarket { kind: String, symbol: String, word: String, age: String, band: f64 } => outcome NotSent,
            "ibkr.order.delayed_market":
            "ibkr: a {kind} order on {symbol} is refused: its price is {word} data{age}, so a market order would \
             trade at a price nobody here can see. Send a LIMIT order priced within {band:.0} percent of the {word} \
             price (an order that only closes a position, reduce-only, is never refused for this)",
        DelayedOffBand { off: f64, symbol: String, percent: f64, word: String, mark: f64, age: String, band: f64 } =>
            outcome NotSent, "ibkr.order.delayed_off_band":
            "ibkr: the price {off} of the order on {symbol} is refused: it is {percent:.1} percent from the {word} \
             price {mark}{age}, outside the {band:.0} percent band this node allows on {word} data. Correct the price",
        /// A price that is not a number, so how far it is is not.
        DelayedOffBandUnknown { off: f64, symbol: String, word: String, mark: f64, age: String, band: f64 } =>
            outcome NotSent, "ibkr.order.delayed_off_band_unknown":
            "ibkr: the price {off} of the order on {symbol} is refused: it is an unknown percent from the {word} \
             price {mark}{age}, outside the {band:.0} percent band this node allows on {word} data. Correct the price",
        // --- the venue's price grid for an order's distances (`crate::instrument::tick_grid`; a PRICE off its band is the
        // core gate's `execution.risk.price_off_band`)
        PegOffsetOffGrid { offset: f64, symbol: String, step: f64 } => outcome NotSent,
            "ibkr.order.peg_offset_off_grid":
            "ibkr: the peg offset {offset} of the order on {symbol} rounds to nothing on the venue's price grid (IB's \
             market rule steps by {step} there): an offset is a whole number of steps, so send 0 or at least {step}; \
             nothing was sent",
        /// `what` names the distance (a discretionary amount, a trail, ...).
        DistanceOffGrid { what: String, distance: f64, symbol: String, step: f64 } => outcome NotSent,
            "ibkr.order.distance_off_grid":
            "ibkr: the {what} {distance} of the order on {symbol} rounds to nothing on the venue's price grid (IB's \
             market rule steps by {step} there): it is a whole number of steps, so send at least {step}; nothing was \
             sent",
        // --- a dated future's delivery guard (`crate::instrument::any_symbol::forex_future`)
        DeliveryOpeningInWindow { symbol: String, days: i64 } => outcome NotSent,
            "ibkr.order.delivery_opening_in_window":
            "ibkr: {symbol} takes no OPENING order inside its last {days} days before its last trading day: IB's own \
             close-out starts days before it, and nothing in the engine rolls or closes a position at expiry. A \
             reduce-only order is still taken; name the next month; nothing was sent",
        DeliveryPastLastDay { symbol: String } => outcome NotSent, "ibkr.order.delivery_past_last_day":
            "ibkr: {symbol} is at or past its last trading day and takes no order; nothing was sent",
        // --- the IB order this bridge builds (`crate::execution::order::map_order_request`): each refuses before
        // anything is sent, a submit's and a modify's alike (`order.venue_capability`)
        /// A key the loop's table did not give.
        OrderKey { why: vike_execution::execution_engine::RefusalExecutionOrder } => carries why, outcome NotSent,
            "ibkr.order.order_key": "{why}",
        /// `tif` is the lifetime's word, `kind` the order's.
        AuctionKind { tif: String, kind: String } => outcome NotSent, "ibkr.order.auction_kind":
            "ibkr: the time in force `{tif}` belongs to a market or a limit order (at-open: or a market_to_limit \
             one); this is a {kind} order; nothing was sent",
        /// `product` is IB's security type code.
        AuctionProduct { tif: String, product: String } => outcome NotSent, "ibkr.order.auction_product":
            "ibkr: IB takes an auction order (`{tif}`) on a stock or a future only; this contract is a {product}; \
             nothing was sent",
        LimitOnOpenProduct { product: String } => outcome NotSent, "ibkr.order.limit_on_open_product":
            "ibkr: IB lists a limit-on-open order (`LMT` with TIF `OPG`) for a stock, not a {product}; nothing was \
             sent",
        TrailingActivation => outcome NotSent, "ibkr.order.trailing_activation":
            "ibkr: a trailing order's activation is IB's price condition, and IB did not answer one on the paper \
             gateway 2026-11-09 (a `TRAIL` behind its condition got no order status in 20 s; the same `TRAIL` with \
             none was accepted at once): until a paper run shows IB takes it, this bridge refuses an activation; \
             place the trailing order without one; nothing was sent",
        /// `what` names the attribute.
        StockOnly { what: String, product: String } => outcome NotSent, "ibkr.order.stock_only":
            "ibkr: IB takes {what} on a stock only; this contract is a {product}; nothing was sent",
        MarketToLimitProduct { product: String } => outcome NotSent, "ibkr.order.market_to_limit_product":
            "ibkr: IB takes no market-to-limit (`MTL`) order on a {product} contract; nothing was sent",
        /// `code` is `TRAIL LIMIT` or `TRAIL LIT`.
        NoStartingStop { code: String } => outcome NotSent, "ibkr.order.no_starting_stop":
            "ibkr: IB's `{code}` needs a starting stop price (`trailStopPrice`; on the paper gateway 2026-11-09 IB \
             refused one sent without it: [321] \"Please enter a stop price\"), which is the market price less or \
             plus the trail, and this bridge has no market price when it builds the order; a trailing order with no \
             limit offset (`TRAIL`, `TRAIL MIT`) needs none; nothing was sent",
        PegMissing => outcome NotSent, "ibkr.order.peg_missing": "ibkr: a pegged order needs its peg; nothing was sent",
        /// `what` names the peg, `seen` what the paper gateway did with one.
        PegUnproven { what: String, seen: String } => outcome NotSent, "ibkr.order.peg_unproven":
            "ibkr: IB's {what} is not proven: on the paper gateway 2026-11-09 {seen}; until a paper run shows IB \
             takes it this bridge refuses it (a mid peg, `PEG MID`, works); nothing was sent",
        KindNotBuilt { kind: String } => outcome NotSent, "ibkr.order.kind_not_built":
            "ibkr: the order kind `{kind}` is not one this bridge builds (market, limit, stop, stop_limit, \
             take_profit, market_to_limit, trailing, trailing_limit, pegged, trailing_take_profit); nothing was sent",
        /// `tif` is the TIF table's word (`vike_venues::venue_time_in_force`'s ibkr row) that names no IB lifetime.
        TimeInForceNotBuilt { tif: String } => outcome NotSent, "ibkr.order.time_in_force_not_built":
            "ibkr: the time in force `{tif}` is not one this bridge builds an IB order for (GTC, DAY, IOC, FOK, GTD, \
             OPG, AUC); nothing was sent",
        /// `what` is a hidden order or a display size; `order_type` IB's code; `in_auction` ` in an auction` or empty.
        DisplayNotOnPlainLimit { what: String, order_type: String, in_auction: String } => outcome NotSent,
            "ibkr.order.display_not_on_plain_limit":
            "ibkr: {what} is sent on a plain limit order only; this is IB's `{order_type}`{in_auction}; nothing was \
             sent",
        DisplaySizeNotWhole { shown: f64 } => outcome NotSent, "ibkr.order.display_size_not_whole":
            "ibkr: the display size {shown} is not a whole number of units of at least 1 (IB's `displaySize`), nor 0 \
             (a hidden order); nothing was sent",
        AttributeNotOnPlainLimit { order_type: String, in_auction: String } => outcome NotSent,
            "ibkr.order.attribute_not_on_plain_limit":
            "ibkr: an order attribute (all-or-none, sweep-to-fill, discretion) is sent on a plain limit order only; \
             this is IB's `{order_type}`{in_auction}; nothing was sent",
        AdjustNotOnStop { order_type: String } => outcome NotSent, "ibkr.order.adjust_not_on_stop":
            "ibkr: an adjustment is sent on a stop or a stop-limit order only (IB's adjustable stop); this is IB's \
             `{order_type}`; nothing was sent",
        AdjustTrailMissing => outcome NotSent, "ibkr.order.adjust_trail_missing":
            "ibkr: an adjustment to a trailing stop needs its trail; nothing was sent",
        ReleaseWithPrice => outcome NotSent, "ibkr.order.release_with_price":
            "ibkr: a release with a price condition is held by the core and never sent to IB (its `goodAfterTime` is \
             a time alone); this one reached the bridge; nothing was sent",
        GtdWithoutExpiry => outcome NotSent, "ibkr.order.gtd_without_expiry":
            "ibkr: a good-till-date order needs its expiry (IB's `goodTillDate`); nothing was sent",
        // --- a modify (`crate::execution`'s `modify`, `crate::execution::modify::PendingModifies`)
        ModifyStreamDead => outcome NotSent, "ibkr.order.modify_stream_dead":
            "ibkr: the order-update stream is dead, so this modify was NOT sent; the order's venue state is unknown, \
             check it in TWS",
        ModifyMarket => "ibkr.order.modify_market": "ibkr: a market order has no resting terms to modify",
        // A capability's refusal: nothing sent (`order.venue_capability`).
        ModifyAdjustableStop => outcome NotSent, "ibkr.order.modify_adjustable_stop":
            "ibkr: an adjustable stop cannot be modified: a modify re-sends the order whole with its adjustment, \
             which IB may already have made; cancel it and place a new one. Nothing was sent",
        ModifyStopLimitTermsUnknown => "ibkr.order.modify_stop_limit_terms_unknown":
            "ibkr: this stop-limit order cannot be modified in place: a modify re-sends it whole, and the platform \
             does not hold both its limit and its trigger price (restored from the venue without them); modify it in \
             TWS. Nothing was sent",
        ModifyMarketToLimit => outcome NotSent, "ibkr.order.modify_market_to_limit":
            "ibkr: a market-to-limit order cannot be modified here: the limit its remainder rests at is the price of \
             its first fill, which the venue set and the platform does not hold; modify it in TWS. Nothing was sent",
        ModifyTakeProfitTermsUnknown => "ibkr.order.modify_take_profit_terms_unknown":
            "ibkr: this take-profit (if-touched) order cannot be modified in place: a modify re-sends it whole, and \
             the platform does not hold its trigger price, or its limit (restored from the venue without them); \
             modify it in TWS. Nothing was sent",
        /// `kind` is the order type as Rust's `Debug` writes it: a limit or a stop whose price is not a number (the
        /// order's own refusal, `order.amend_refused`).
        ModifyTermsUnknown { kind: String } => "ibkr.order.modify_terms_unknown":
            "ibkr: this order cannot be modified in place: only a limit or stop order whose price and time in force \
             the platform holds can be (this one is {kind}); modify it in TWS. Nothing was sent",
        /// [`RefusalIbkrOrder::ModifyTermsUnknown`]'s words for a kind `crate::execution`'s `modify` modifies in no
        /// case (a trailing or a pegged order): a capability, nothing sent (`order.venue_capability`).
        ModifyTermsUnknownNotSent { kind: String } => outcome NotSent, "ibkr.order.modify_terms_unknown_not_sent":
            "ibkr: this order cannot be modified in place: only a limit or stop order whose price and time in force \
             the platform holds can be (this one is {kind}); modify it in TWS. Nothing was sent",
        ModifyTermsUnknownRestored { kind: String } => "ibkr.order.modify_terms_unknown_restored":
            "ibkr: this order cannot be modified in place: only a limit or stop order whose price and time in force \
             the platform holds can be (this one is {kind}, restored from the venue without its price); modify it in \
             TWS. Nothing was sent",
        /// [`RefusalIbkrOrder::ModifyTermsUnknownRestored`]'s words for a kind `crate::execution`'s `modify` modifies
        /// in no case: a capability, nothing sent (`order.venue_capability`).
        ModifyTermsUnknownRestoredNotSent { kind: String } => outcome NotSent,
            "ibkr.order.modify_terms_unknown_restored_not_sent":
            "ibkr: this order cannot be modified in place: only a limit or stop order whose price and time in force \
             the platform holds can be (this one is {kind}, restored from the venue without its price); modify it in \
             TWS. Nothing was sent",
        ModifyNoTrigger { kind: String } => outcome NotSent, "ibkr.order.modify_no_trigger":
            "ibkr: a {kind} order has no trigger to modify apart from its price; nothing was sent",
        ModifyMarketIfTouchedLimit => outcome NotSent, "ibkr.order.modify_market_if_touched_limit":
            "ibkr: this market-if-touched order (a take-profit with no limit) has no limit price to modify; its size \
             and its trigger can be modified. Nothing was sent",
        ModifyContractNotOne { why: Box<RefusalIbkrSymbol> } => outcome NotSent, "ibkr.order.modify_contract_not_one":
            "ibkr: the symbol does not name one contract ({why}); the resting order is UNCHANGED",
        /// A backend with no modify (`crate::transport::IbkrTransport::modify_order`'s default).
        ModifyNotSupported => outcome NotSent, "ibkr.order.modify_not_supported":
            "this IBKR backend has no way to modify a resting order",
        ModifyStillWaiting => "ibkr.order.modify_still_waiting":
            "ibkr: an earlier modify of this order is still waiting for TWS's confirmation, so this one was NOT sent \
             (the order keeps the terms it has); modify again once that one is answered",
        /// `words` is IB's id-less rejection, taken for the modify's.
        ModifyRefusalUnattributed { words: String } => "ibkr.order.modify_refusal_unattributed":
            "ibkr: TWS sent an order rejection that names no order while this modify was in flight and nothing else \
             was waiting, so it is taken for the modify's refusal: {words}. The order keeps its old terms in the \
             platform; if TWS did apply the modify, check it there",
        ModifyRefusedByTws { words: String } => "ibkr.order.modify_refused_by_tws":
            "ibkr: TWS refused the modify: {words}",
        /// No echo of the new terms within `wait_s` seconds.
        ModifyUnconfirmed { wait_s: i64 } => outcome OutcomeUnknown, "ibkr.order.modify_unconfirmed":
            "ibkr: TWS did not confirm the modify within {wait_s}s (no openOrder echo with the new terms, and no \
             refusal it could attribute to this order). The order may still have been modified: check it in TWS; \
             the platform keeps its old terms",
        // --- IB's status word ending an order (`crate::execution::event_mapper`'s `on_order_status`)
        /// `word` is IB's `Inactive` or `Rejected`.
        IbOrderOver { word: String } => "ibkr.order.ib_order_over":
            "IB says this order is {word}: it is no longer active, rejected or cancelled at the venue",
        IbOrderOverUndocumented { word: String } => "ibkr.order.ib_order_over_undocumented":
            "IB reports this order as {word:?}, a word nobody documents: it is read as over, not as resting",
        // --- the socket backend (`crate::transport::socket`)
        /// `what` names the attribute IB refuses with `includeOvernight`.
        OvernightRefused { what: String } => outcome NotSent, "ibkr.order.overnight_refused":
            "ibkr: this account's extended-hours switch (`venue.ibkr.<tier>.extended_hours`) sends a stock limit with \
             includeOvernight, and IB refuses {what} there (paper, 2026-11-09: [201] \"... not supported for this \
             combination of exchange and security type\"); place it without that term or with the switch off; \
             nothing was sent",
        DisplayNotLotMultiple { shown: i32, symbol: String, lot: f64 } => outcome NotSent,
            "ibkr.order.display_not_lot_multiple":
            "ibkr: the display size {shown} is not a multiple of {symbol}'s round lot {lot} (IB's \
             `suggestedSizeIncrement` in its contract details; a US stock's round lot is 100, 40, 10 or 1 shares by \
             its price since 2025-11-03; on the paper gateway 2026-11-09 IB ended an iceberg of display 1 with [201] \
             \"Display size should be a multiple of lot size\"); show a multiple of {lot}; nothing was sent",
        /// `words`: why the contract id was not read.
        ActivationNoContractId { words: String } => outcome NotSent, "ibkr.order.activation_no_contract_id":
            "ibkr: a trailing order's activation is IB's price condition, which names the contract id, and none was \
             read ({words}); nothing was sent",
        /// The order's write failed (`words`: the session's): no whole frame went out.
        SubmitWriteFailed { words: String } => outcome NotSent, "ibkr.order.submit_write_failed":
            "submit_order failed: {words}",
        ModifyWriteFailed { words: String } => outcome NotSent, "ibkr.order.modify_write_failed":
            "ibkr: the modify could not be written: {words}",
        CancelWriteFailed { words: String } => outcome NotSent, "ibkr.order.cancel_write_failed":
            "ibkr: the cancel could not be written: {words}",
        // --- the Client Portal backend (`crate::transport::cpapi`): an order body it cannot write
        CpapiNoOrderType { code: String } => outcome NotSent, "ibkr.order.cpapi_no_order_type":
            "cpapi: IBKR's Web API order ticket names no `{code}` order type (its list is MKT, LMT, STP, STOP_LIMIT, \
             MIDPRICE, TRAIL, TRAILLMT); this order goes through the socket backend only. Nothing was sent",
        CpapiTrailing { code: String } => outcome NotSent, "ibkr.order.cpapi_trailing":
            "cpapi: IBKR's Web API order ticket takes a trailing order (`{code}`) only with its starting stop price \
             in `auxPrice` (required there), which this order does not state, and has no limit offset field; this \
             order goes through the socket backend only. Nothing was sent",
        CpapiIceberg => outcome NotSent, "ibkr.order.cpapi_iceberg":
            "cpapi: IBKR's Web API order ticket has no display size field, so an iceberg would rest with its whole \
             size shown; it goes through the socket backend only. Nothing was sent",
        CpapiNoField { what: String } => outcome NotSent, "ibkr.order.cpapi_no_field":
            "cpapi: IBKR's Web API order ticket has no field for {what}, so the order would go without it; it goes \
             through the socket backend only. Nothing was sent",
        // --- a cpapi place
        /// The order POST could not end inside the `hold_s` seconds a place may take: not made.
        CpapiPostOutOfHold { hold_s: u64 } => outcome NotSent, "ibkr.order.cpapi_post_out_of_hold":
            "cpapi: this order was NOT placed: the order POST could not end inside the {hold_s} s a place may take, \
             so it was not made and the gateway holds no order. Send it again if it is still wanted.",
        /// The POST went; the next confirmation reply could not end inside the hold, so the gateway placed nothing.
        CpapiReplyOutOfHold { hold_s: u64 } => "ibkr.order.cpapi_reply_out_of_hold":
            "cpapi: this order was NOT placed: the next confirmation reply could not end inside the {hold_s} s a \
             place may take, so it was not made and the gateway holds no order. Send it again if it is still wanted.",
        /// The POST provably never left (`words`: the transport's).
        CpapiPlaceNotSent { words: String } => outcome NotSent, "ibkr.order.cpapi_place_not_sent":
            "cpapi: {words}",
        /// The gateway refused the place (`words`: its).
        CpapiPlaceRefused { words: String } => "ibkr.order.cpapi_place_refused": "cpapi: {words}",
        CpapiReplyHopsExceeded => "ibkr.order.cpapi_reply_hops_exceeded":
            "cpapi: cpapi reply-confirmation exceeded MAX_REPLY_HOPS: the last question was left unanswered, so the \
             order was not placed",
        // --- a cpapi cancel
        CpapiCancelNoGatewayId => outcome NotSent, "ibkr.order.cpapi_cancel_no_gateway_id":
            "cpapi cancel NOT sent: the Client Portal's own id of this order is not known (no accept for it was seen \
             on this connection and the gateway's order list did not name it), and the gateway does not know the \
             order by ours; the order may still rest, check it in the client portal",
        /// A 2xx answer that states an `error` (`words`).
        CpapiCancelRefused { words: String } => "ibkr.order.cpapi_cancel_refused":
            "cpapi cancel refused by the gateway: {words}",
        /// `key` is the gateway's id of the order.
        CpapiCancelUnknown { key: String, words: String } => outcome OutcomeUnknown,
            "ibkr.order.cpapi_cancel_unknown":
            "cancel outcome unknown (the venue may have cancelled it; the order stays live until the venue's word or \
             a read by its order client id ends it): cpapi cancel (key {key}): {words}",
        CpapiCancelNotSent { words: String } => outcome NotSent, "ibkr.order.cpapi_cancel_not_sent":
            "cpapi cancel NOT sent: {words}",
        /// `code` is the HTTP status.
        CpapiCancelRefusedCoded { code: i64, words: String } => "ibkr.order.cpapi_cancel_refused_coded":
            "cpapi cancel refused by the gateway ({code}): {words}",
        // --- a cpapi modify
        CpapiModifyNoGatewayId => outcome NotSent, "ibkr.order.cpapi_modify_no_gateway_id":
            "cpapi modify NOT sent: the Client Portal's own id of this order is not known (no accept for it was seen \
             on this connection and the gateway's order list did not name it), and the gateway does not know the \
             order by ours; the order may still rest, check it in the client portal",
        /// The reply was lost and the order list does not show the asked terms.
        CpapiModifyUnknown { key: String, words: String } => outcome OutcomeUnknown,
            "ibkr.order.cpapi_modify_unknown":
            "modify outcome unknown (timed out after send; the venue may have applied it): cpapi modify (key {key}): \
             {words}; the order list does not show the asked terms, so the platform keeps the old ones - check it in \
             the client portal",
        CpapiModifyNotSent { words: String } => outcome NotSent, "ibkr.order.cpapi_modify_not_sent":
            "cpapi modify NOT sent: {words}",
        CpapiModifyRefusedCoded { code: i64, words: String } => "ibkr.order.cpapi_modify_refused_coded":
            "cpapi modify refused by the gateway ({code}): {words}",
        /// The gateway's success named another order or no working status (`transport::cpapi`'s `modify_outcome_of`),
        /// or named it working while the order list did not show the asked terms (its `modify_order`).
        CpapiModifyUnconfirmed => outcome OutcomeUnknown, "ibkr.order.cpapi_modify_unconfirmed":
            "cpapi modify unconfirmed: the gateway accepted the request but this bridge has not seen the order \
             hold the asked terms (the reply carries none, and the order list shows only a limit order's), so the \
             platform keeps the old terms; the order may nevertheless have been modified - check it in the client portal",
        CpapiModifyRefused { words: String } => "ibkr.order.cpapi_modify_refused":
            "cpapi modify refused: {words}",
        /// `response` is the gateway's whole answer.
        CpapiModifyQuestion { response: String } => "ibkr.order.cpapi_modify_question":
            "cpapi answered the modify with a confirmation question this bridge does not answer for modifies: \
             {response}",
        CpapiModifyUnreadable { answer: String } => outcome OutcomeUnknown, "ibkr.order.cpapi_modify_unreadable":
            "cpapi modify unconfirmed: the gateway answered in a shape this bridge cannot read ({answer}), so the \
             platform keeps the old terms; the order may nevertheless have been modified - check it in the client \
             portal",
        /// Every order of a cpapi LIVE mount (`crate::adapter`'s order hold, decision 0140's stage A).
        CpapiLiveHeld => outcome NotSent, "ibkr.order.cpapi_live_held":
            "ibkr: cpapi LIVE orders are held — the Client Portal stream has no observed live fill path, so a real \
             order's fill could go unseen; nothing was sent (decision 0140, stage A)",
    }
}

impl RefusalIbkrOrder {
    /// The catalog id of the record that answers a place or a cancel refused with this, by its outcome:
    /// `vike_bridge_core::transport::VenueApiError::refusal`'s rule (NOT SENT, OUTCOME UNKNOWN, else the venue's
    /// refusal). A modify states its own ([`crate::transport::ModifyOutcome::Refused`]).
    #[must_use]
    pub fn refusal(&self) -> vike_model::RefusalOrderId {
        use vike_utility::errors::FailureOutcome;
        match self.id().failure_outcome() {
            FailureOutcome::NotSent => vike_model::RefusalOrderId::NotSent,
            FailureOutcome::OutcomeUnknown => vike_model::RefusalOrderId::OutcomeUnknown,
            FailureOutcome::NotNow | FailureOutcome::Refused => {
                vike_model::RefusalOrderId::VenueRefused
            }
        }
    }
}

vike_errors::error_enum! {
    /// **What the link watchdog says of IB Gateway's link on the account's cell** (`crate::transport::link_watch`'s
    /// `Watch`): which parts are broken, why the connection is dead, and what each costs the orders. A note, not a
    /// refusal (decision 0319, the observe spec's §3 row L). The broken parts and a dead connection's reason are words
    /// the watch and the pump built, riding as a `Text` param.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteIbkrLink with ids NoteIbkrLinkId {
        /// The counted parts that are broken now, each in the watch's words, joined by `; `.
        Broken { parts: String } => "ibkr.link.broken": "{parts}",
        /// The connection is dead: the outage's reason, the order-update stream's end or its pump's panic.
        Ended { words: String } => "ibkr.link.ended": "{words}",
        /// What a broken server link costs: the submit gate refuses every order (`RefusalIbkrOrder::NoServerLink`).
        RefusedUntilBack => "ibkr.link.refused_until_back":
            "every order is refused, not sent, until IB Gateway says its link to IBKR is back (1101/1102); after 5 \
             minutes the bridge closes this connection",
        /// What a down socket or an unanswered snapshot costs: nothing refuses the order, nothing proves it arrives.
        MayNotReach => "ibkr.link.may_not_reach":
            "orders are not refused here but may not reach IBKR: one the socket cannot write comes back rejected, one \
             the gateway never answers is ended by the stuck-order ladder; after 5 minutes the bridge closes this \
             connection",
        /// What a dead order-update stream costs: the submit gate refuses every order on this connection.
        RefusedUntilRebuilt => "ibkr.link.refused_until_rebuilt":
            "every order is refused until this connection is built again",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The texts are the sentences the bridge said before they had ids**, byte for byte, shown under their id: the
    /// stock-name hint (a `const` hole), the minor-unit sentence (its `ibkr: ` once added at every call site), the
    /// operator read's "not running" and the login's account count.
    #[test]
    fn each_text_is_the_old_sentence_under_its_id() {
        assert_eq!(
            RefusalIbkrSymbol::NotAStockName { name: "AAPL.SMART.US.EXTRA".into() }.rendered(),
            "error [ibkr.symbol.stock.not_a_stock_name]: `AAPL.SMART.US.EXTRA` is not an IBKR stock name (an \
             IBKR stock is admitted as `TICKER.SMART.CCY`, e.g. `AAPL.SMART.USD` (a ticker of letters and digits, \
             `_` for the space of a class share such as `BRK_B`, routed SMART, with its currency; pin one \
             contract with `TICKER.SMART.CCY.STK.<conId>`, e.g. `AAPL.SMART.USD.STK.265598`; forex, futures, \
             options and an explicit exchange are not admitted by name))"
        );
        assert_eq!(
            crate::account::quote_rate::minor_unit_refusal(" gbp ")
                .map(|r| r.to_string())
                .as_deref(),
            Some(
                "ibkr: IBKR is known to quote London stocks in pence (GBX) while the contract says GBP, and which \
                 listings and whether this adapter's prices are in that minor unit is not measured: a rate for \
                 pounds would value such a stock 100 times too high, so a GBP stock is not admitted"
            )
        );
        assert_eq!(
            RefusalIbkrVenueRead::NoReconcileConnection.to_string(),
            "ibkr: this account's reconcile connection is not running in this daemon (reconciliation off, the \
             cpapi backend, or its connect failed), and this read opens no IB Gateway connection of its own (each \
             one takes an API client id); read it while the account's reconcile runs"
        );
        assert_eq!(
            RefusalIbkrConfig::NoAccountStored { count: 2 }.to_string(),
            "the IB Gateway login manages 2 account(s) and this ibkr account stores no `ACCOUNT` field, so nothing \
             says which one to trade and none is: the `ACCOUNT` field picks one (`vike-trader secrets set --id \
             <id> ACCOUNT`, the number on stdin)"
        );
        assert_eq!(
            RefusalIbkrRead::NoEnd {
                what: "positions".into(),
                deadline: std::time::Duration::from_secs(10)
            }
            .to_string(),
            "ibkr positions: no end of the reply within 10s"
        );
    }
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;
