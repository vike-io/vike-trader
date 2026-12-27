//! The SOCKET backend of the any-symbol lookup (`crate::instrument::any_symbol`): the three requests over one ibapi
//! connection of the logged-in IB Gateway, and the [`IbkrPropertiesSource`] the gatewayhub asks.
//!
//! # ONE data connection per gateway session, shared with the price stream, through the DATA lane of the gate
//!
//! A lookup takes a lease on the session's connection under the account's `data_client_id`
//! (`crate::feed::price::session`), asks the three requests on it, and gives the lease back:
//!
//! * a connection **the price stream (its socket backend) or another lookup already holds is JOINED**, with no dial at
//!   all: IB refuses a second client under an id in use (error 326), so a lookup that dialled its own beside a
//!   live stream would answer "unavailable" for every name. The stream and this module meet in ONE process-wide
//!   session table (`crate::feed::price::session`'s `SESSIONS`, keyed by gateway address and `data_client_id`), and both
//!   run inside the gatewayhub, so the join is real;
//! * otherwise the lease **dials once** through `feed::socket::dial_data_client`, i.e. the gate's data turn
//!   (`GatewayGate::dial_data`), which **can never delay an order-lane dial** (the exec connect, the grid
//!   pre-fetch, the reconcile connect): refused at once, nothing dialled, while any dial holds the turn or an
//!   order-lane dial waits, while the rebuild schedule is armed, and while the data lane's backoff runs; it
//!   gives way the moment an order-lane dial arrives;
//! * that dial **spends the data lane's budget unless the gateway answers it at once, up to a ceiling**
//!   (`DataDials::settle`): the gate allows `MAX_ATTEMPTS_PER_HOUR` (6) data connects an hour per gateway, and this lane (`DataDialLane::Lookup`) may
//!   spend at most four of them (`LANE_RESERVE` keeps two for the stream's re-dial). The lane above keeps an answer
//!   for ten minutes and a refusal for thirty seconds, so a name asked twice costs one dial, and none while the
//!   stream is up. That floor is the gate's, not this module's, and it is the price of never touching the order lane;
//! * **one ask is one [`FactsScope`]**: an ask that reads several things (a stock's facts, the account's base
//!   currency, a forex rate) takes the connection ONCE and every read of the ask rides it, so the ask costs at
//!   most one dial, and a new foreign stock costs two in all (the ask's and the stream's first). A read that
//!   needs no connection (a stock in the base currency already known, a rate read less than [`RATE_KEEP`] ago)
//!   takes none and spends nothing;
//! * the connection is **closed when the last lease is dropped**: a lookup alone closes it right after its
//!   answer (so it never overlaps the contract pre-fetch that shares the `data_client_id`, which also joins a live
//!   one), a lookup beside a stream leaves it to the stream. The requests run on a bounded thread (they
//!   have no timeout of their own), so a gateway that stops answering is "unavailable" within the bound of the
//!   read ([`LOOKUP_DEADLINE`], [`RATE_DEADLINE`]).
//!   `HistoricalFetcher` still dials its own connection under the id (error 326 beside a live stream).
//!
//! The matching request is paced by the gateway (the research notes say 1 s apart); one lookup makes one,
//! and the gate spaces the dials by `CONNECT_GAP`. A cpapi account is REFUSED by name: the Client Portal
//! has `secdef/search` and `info-and-rules`, neither of which this module reads, and a cpapi box opens no
//! ibapi socket (decision 0140).

use std::cell::RefCell;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ibapi::client::blocking::Client;
use ibapi::contracts::{
    Contract, ContractDescription, ContractDetails, Currency, Exchange, MarketRule, SecurityType,
    Symbol,
};
use vike_bridge_core::quote_rate::{QuoteRateMemory, QuoteRateMemoryConfig};
use vike_model::{
    AccountCurrency, DEFAULT_CURRENCY, QuoteRate, QuoteRateError, currency_code, same_currency,
};

use crate::instrument::any_symbol::{
    ContractLookup, DetailsRow, IbkrPropertiesError, IbkrPropertiesStock, MatchRow, PriceBand,
    ROUTE, checked_name, parse_stock_name, stock_facts, stock_facts_any_currency,
};
use ibapi::contracts::tick_types::TickType;
use ibapi::market_data::realtime::TickTypes;
use ibapi::orders::{Action, Order, OrderType, PlaceOrder};
use ibapi::subscriptions::SubscriptionItem;

use crate::account::quote_rate::socket::{FxQuotesSocket, base_currency, price_from};
use crate::account::quote_rate::{check_against_previous, minor_unit_refusal, quote_rate};
use crate::config::IbkrConfig;
use crate::feed::price::session::{Hold, session_for};
use crate::feed::socket::{apply_data_type, dial_data_client_by, refuse_cpapi};
use crate::instrument::any_symbol::forex_future::{
    ClassLookup, ClassName, ClassRow, IbkrPropertiesForex, IbkrPropertiesFuture, WhatIfRow,
    forex_facts, future_facts,
};
use crate::instrument::contract::IbkrContract;
use crate::refusals::RefusalIbkrSymbol;
use crate::transport::gateway_gate::{AskDeadline, DataDialLane};
use crate::transport::socket::{OPEN_DEADLINE, bounded, build_contract};

/// How long one lookup may take end to end, connect included. Above the gate's usual 15 s open bound: it is
/// four requests, not one.
pub const LOOKUP_DEADLINE: Duration = Duration::from_secs(25);

/// The IDEALPRO forex contract `base.quote`: `symbol` is the BASE currency and `currency` the QUOTE, so its
/// price is quote units per base unit. The one spelling of it: `crate::account::quote_rate::socket`'s rate reads send it, and
/// the forex probe (`crates/bridges/vike-ibkr/tests/ibkr_smokes/ibkr_forex_futures_probe.rs`) asks the
/// gateway about it.
pub fn fx_contract(base: &str, quote: &str) -> Contract {
    Contract {
        symbol: Symbol::from(base),
        security_type: Some(SecurityType::ForexPair),
        exchange: Exchange::from("IDEALPRO"),
        currency: Currency::from(quote),
        ..Contract::default()
    }
}

/// The lookup over one connected ibapi client.
struct ContractLookupSocket<'a> {
    client: &'a Client,
}

/// How long a facts ask waits for a price to read the band of the grid tick off ([`ContractLookup::reference_price`]).
/// Delayed quotes arrive in about a second or three on the paper gateway; a stock that sends none in this time is
/// admitted on its finest band.
pub const PRICE_READ_WAIT: Duration = Duration::from_secs(4);

/// The price the band of a grid tick is read off ([`ContractLookup::reference_price`]): an admitted stock's facts read
/// it here, within [`PRICE_READ_WAIT`].
pub(crate) fn band_price(client: &Client, asked: &Contract) -> Option<f64> {
    let sub = client.market_data(asked).streaming().subscribe().ok()?;
    // Dropping `sub` on return cancels the line, which frees one of the account's market-data lines.
    price_from(|t| sub.next_timeout(t), PRICE_READ_WAIT)
}

/// Market rule `id` in the seam's words: every lookup of this crate reads a rule here.
pub(crate) fn rule_bands(client: &Client, id: i32) -> Result<Vec<PriceBand>, String> {
    let rule = client.market_rule(id).map_err(|e| e.to_string())?;
    Ok(price_bands(&rule))
}

impl ContractLookup for ContractLookupSocket<'_> {
    fn reference_price(&self, contract: &MatchRow) -> Option<f64> {
        let asked = Contract {
            contract_id: contract.conid,
            symbol: Symbol::from(contract.symbol.as_str()),
            security_type: Some(SecurityType::Stock),
            exchange: Exchange::from(ROUTE),
            currency: Currency::from(contract.currency.as_str()),
            ..Contract::default()
        };
        band_price(self.client, &asked)
    }

    fn matching_symbols(&self, pattern: &str) -> Result<Vec<MatchRow>, String> {
        let rows = self.client.matching_symbols(pattern).map_err(|e| e.to_string())?;
        Ok(rows.iter().map(match_row).collect())
    }

    fn contract_details(&self, contract: &MatchRow) -> Result<Vec<DetailsRow>, String> {
        let asked = Contract {
            contract_id: contract.conid,
            symbol: Symbol::from(contract.symbol.as_str()),
            security_type: Some(SecurityType::Stock),
            exchange: Exchange::from(ROUTE),
            currency: Currency::from(contract.currency.as_str()),
            ..Contract::default()
        };
        let rows = self.client.contract_details(&asked).fetch().map_err(|e| e.to_string())?;
        Ok(rows.iter().map(details_row).collect())
    }

    fn market_rule(&self, id: i32) -> Result<Vec<PriceBand>, String> {
        rule_bands(self.client, id)
    }
}

/// One matching-symbols row in the seam's words.
pub(crate) fn match_row(row: &ContractDescription) -> MatchRow {
    MatchRow {
        conid: row.contract.contract_id,
        symbol: row.contract.symbol.0.clone(),
        sec_type: text_of(row.contract.security_type.as_ref()),
        primary_exchange: row.contract.primary_exchange.0.clone(),
        currency: row.contract.currency.0.clone(),
    }
}

/// One contract-details row in the seam's words.
pub(crate) fn details_row(row: &ContractDetails) -> DetailsRow {
    DetailsRow {
        conid: row.contract.contract_id,
        symbol: row.contract.symbol.0.clone(),
        sec_type: text_of(row.contract.security_type.as_ref()),
        currency: row.contract.currency.0.clone(),
        multiplier: text_of(row.contract.multiplier.as_ref()),
        price_magnifier: row.price_magnifier,
        min_tick: row.min_tick,
        size_increment: row.size_increment,
        min_size: row.min_size,
        market_rule_ids: rule_words(&row.market_rule_ids),
        routed_rule_id: row.market_rule_id(ROUTE),
    }
}

/// An optional field of an ibapi 6 row in the seam's TEXT, exactly as ibapi 5.x decoded it: `Display` of the value
/// (`STK`, `100`, `20261218`), and `""` for one the gateway did not send, which every reader of the seam already
/// takes as "not stated" (an empty multiplier is a share's, an empty expiry no day, an empty class no class).
pub(crate) fn text_of<T: std::fmt::Display>(value: Option<&T>) -> String {
    value.map_or_else(String::new, T::to_string)
}

/// A details row's market-rule ids in the seam's words (`crate::instrument::any_symbol`'s `grid_tick_of` reads them).
/// ibapi 6 parses the comma list itself and fails the whole reply on a word that is not a number, where 5.x handed
/// the word on for `grid_tick_of` to refuse: the same name now reads "unavailable" instead of refused.
pub(crate) fn rule_words(ids: &[i32]) -> Vec<String> {
    ids.iter().map(i32::to_string).collect()
}

/// A market rule's bands in the seam's words.
pub(crate) fn price_bands(rule: &MarketRule) -> Vec<PriceBand> {
    rule.price_increments
        .iter()
        .map(|b| PriceBand { low_edge: b.low_edge, increment: b.increment })
        .collect()
}

/// How long the forex and futures facts of ONE name may take end to end, connect included: the details, a market rule,
/// at most [`QUOTE_BOUND`] for a reference price and [`WHAT_IF_BOUND`] for each of up to three what-if orders.
pub const CLASS_DEADLINE: Duration = Duration::from_secs(45);

/// How long a reference quote of a future is waited for.
const QUOTE_BOUND: Duration = Duration::from_secs(5);

/// How long one what-if order is waited for. The paper gateway answered one in well under a second (2026-10-30).
const WHAT_IF_BOUND: Duration = Duration::from_secs(6);

/// The forex and futures facts of a name (`crate::instrument::any_symbol::forex_future`), in one value.
#[derive(Debug, Clone, PartialEq)]
pub enum IbkrPropertiesClass {
    /// A forex pair.
    Forex(IbkrPropertiesForex),
    /// A dated future.
    Future(IbkrPropertiesFuture),
}

/// The lookup of `crate::instrument::any_symbol::forex_future` over one connected ibapi client. `account` is the configured
/// account, stamped on a what-if order like on every order this crate sends.
struct ClassLookupSocket<'a> {
    client: &'a Client,
    account: String,
}

/// A row of contract details in the words of the forex and futures seam.
pub(crate) fn class_row(row: &ContractDetails) -> ClassRow {
    ClassRow {
        conid: row.contract.contract_id,
        symbol: row.contract.symbol.0.clone(),
        sec_type: text_of(row.contract.security_type.as_ref()),
        exchange: row.contract.exchange.0.clone(),
        currency: row.contract.currency.0.clone(),
        multiplier: text_of(row.contract.multiplier.as_ref()),
        real_expiration: text_of(row.real_expiration_date.as_ref()),
        // ibapi 6 keeps only the DATE here (the time went to `last_trade_time`); `last_trade_day` reads the first
        // eight digits, which are the same.
        last_trade: text_of(row.contract.last_trade_date_or_contract_month.as_ref()),
        price_magnifier: row.price_magnifier,
        min_tick: row.min_tick,
        size_increment: row.size_increment,
        min_size: row.min_size,
        market_rule_ids: rule_words(&row.market_rule_ids),
    }
}

/// The contract a details row names, pinned by its id (a forex pair or a future).
fn pinned(row: &ClassRow) -> Result<Contract, String> {
    let security_type = match row.sec_type.as_str() {
        "CASH" => SecurityType::ForexPair,
        "FUT" => SecurityType::Future,
        other => return Err(format!("a {other} contract has no what-if or quote here")),
    };
    Ok(Contract {
        contract_id: row.conid,
        symbol: Symbol::from(row.symbol.as_str()),
        security_type: Some(security_type),
        exchange: Exchange::from(row.exchange.as_str()),
        currency: Currency::from(row.currency.as_str()),
        ..Contract::default()
    })
}

/// A reference price out of a contract's ticks: the mid of a positive, uncrossed bid and ask, else the last trade;
/// delayed ticks count as their real-time twins (the label is not this function's business: the price only sizes a
/// margin rate). A close is NOT a reference: it belongs to a previous session.
pub(crate) fn price_of(ticks: &[TickTypes]) -> Option<f64> {
    let (mut bid, mut ask, mut last) = (None, None, None);
    for tick in ticks {
        let (kind, price) = match tick {
            TickTypes::Price(p) => (&p.tick_type, p.price),
            TickTypes::PriceSize(p) => (&p.price_tick_type, p.price),
            _ => continue,
        };
        if !(price.is_finite() && price > 0.0) {
            continue;
        }
        match kind {
            TickType::Bid | TickType::DelayedBid => bid = Some(price),
            TickType::Ask | TickType::DelayedAsk => ask = Some(price),
            TickType::Last | TickType::DelayedLast => last = Some(price),
            _ => {}
        }
    }
    match (bid, ask) {
        (Some(b), Some(a)) if a >= b => Some((a + b) / 2.0),
        _ => last,
    }
}

impl ClassLookup for ClassLookupSocket<'_> {
    fn details_of(&self, contract: &IbkrContract) -> Result<Vec<ClassRow>, String> {
        let rows = self
            .client
            .contract_details(&build_contract(contract))
            .fetch()
            .map_err(|e| e.to_string())?;
        Ok(rows.iter().map(class_row).collect())
    }

    fn market_rule(&self, id: i32) -> Result<Vec<PriceBand>, String> {
        rule_bands(self.client, id)
    }

    fn what_if(&self, row: &ClassRow, buy: bool, qty: f64) -> Result<WhatIfRow, String> {
        let contract = pinned(row)?;
        let order = Order {
            action: if buy { Action::Buy } else { Action::Sell },
            total_quantity: qty,
            order_type: Some(OrderType::Market),
            account: self.account.trim().to_string(),
            what_if: true,
            ..Order::default()
        };
        let id = self.client.next_order_id();
        let sub = self.client.place_order(id, &contract, &order).map_err(|e| e.to_string())?;
        let end = Instant::now() + WHAT_IF_BOUND;
        let mut last_notice = String::new();
        while Instant::now() < end {
            match sub.next_timeout(Duration::from_millis(250)) {
                Some(Ok(SubscriptionItem::Data(PlaceOrder::OpenOrder(o)))) => {
                    let s = &o.order_state;
                    return Ok(WhatIfRow {
                        initial_margin_change: s.initial_margin_change,
                        maintenance_margin_change: s.maintenance_margin_change,
                        margin_currency: s.margin_currency.clone(),
                        commission: s.commission_and_fees,
                        commission_currency: s.commission_and_fees_currency.clone(),
                        warning_text: s.warning_text.clone(),
                    });
                }
                Some(Ok(SubscriptionItem::Notice(n))) => {
                    last_notice = format!("[{}] {}", n.code, n.message);
                }
                Some(Err(e)) => return Err(e.to_string()),
                Some(Ok(_)) | None => {}
            }
        }
        Err(format!("no answer in {} s (last notice: {last_notice:?})", WHAT_IF_BOUND.as_secs()))
    }

    fn reference_price(&self, row: &ClassRow) -> Result<Option<f64>, String> {
        let contract = pinned(row)?;
        let sub = self.client.market_data(&contract).subscribe().map_err(|e| e.to_string())?;
        let end = Instant::now() + QUOTE_BOUND;
        let mut ticks: Vec<TickTypes> = Vec::new();
        while Instant::now() < end {
            match sub.next_timeout(Duration::from_millis(250)) {
                Some(Ok(SubscriptionItem::Data(tick))) => {
                    ticks.push(tick);
                    if let Some(price) = price_of(&ticks) {
                        return Ok(Some(price));
                    }
                }
                // A refusal of the subscription ([354], [10089]) is "no quote", not a failure of the facts.
                Some(Err(_)) => return Ok(None),
                Some(Ok(_)) | None => {}
            }
        }
        Ok(price_of(&ticks))
    }
}

/// How long a read base currency is kept before it is read again (on a connection the ask holds anyway). An
/// account's base currency is a setting of the account, not a market: asking again at every rate would spend a
/// request for the same word. The value read is REMEMBERED for the life of the source whatever its age
/// ([`IbkrPropertiesSource::remembered_base`]): a stock quoted in it needs no connection, and a read that comes back
/// different is refused (the engine's ledger was anchored to the first).
pub const BASE_KEEP: Duration = Duration::from_secs(600);

/// How long a read rate is reused for the same currency, by every ask and every stock quoted in it: one forex
/// read per currency, not per symbol. Shorter than the node's once-a-minute refresh of a held position, so each
/// refresh reads afresh, and well inside the engine's 120 s window.
pub const RATE_KEEP: Duration = Duration::from_secs(30);

/// How long one rate read may take end to end, connect included: the base currency (when not kept) and at
/// most two forex pairs, each bounded apart ([`crate::account::quote_rate::socket::SUMMARY_DEADLINE`], [`crate::account::quote_rate::socket::BOOK_DEADLINE`]).
pub const RATE_DEADLINE: Duration = Duration::from_secs(35);

/// How long a rate read that FAILED is remembered, per quote currency: the next ask for the same currency inside it
/// gets the same answer at once. A pair that says nothing costs a read [`crate::account::quote_rate::socket::BOOK_DEADLINE`] (6 s), and
/// the six held stocks of one currency would otherwise cost the node's rate tick 36 s of them; the node itself waits
/// 10 s before it retries a failed rate (`RATE_RETRY_AFTER`), so a longer keep here would only hide a recovery.
pub const RATE_FAIL_KEEP: Duration = Duration::from_secs(10);

/// The source's memory of the rates it read ([`RATE_KEEP`]); it is told no failure.
const RATES_KEPT: QuoteRateMemoryConfig =
    QuoteRateMemoryConfig { reuse: RATE_KEEP, failed: Duration::ZERO, remember_no_pair: false };

/// The source's memory of the rate reads that came back unavailable ([`RATE_FAIL_KEEP`]); it is told no rate.
const FAILURES_KEPT: QuoteRateMemoryConfig = QuoteRateMemoryConfig {
    reuse: Duration::ZERO,
    failed: RATE_FAIL_KEEP,
    remember_no_pair: false,
};

/// The base currency kept, when, and how it is known: STATED by the venue, or only ASSUMED (the summary was silent, so
/// the owner's ruling filled in `vike_model::DEFAULT_CURRENCY`, decision 0189; the gatewayhub's start assumes the same
/// default) ([`BASE_KEEP`]).
type KeptBase = Mutex<Option<(Instant, AccountCurrency)>>;

/// **One ask's use of the session's data connection** ([`IbkrPropertiesSource::scope`]): the connection is joined or
/// dialled by the ask's first read that needs one and every later read of the ask rides it, so the ask costs at
/// most one dial of the data lane's hourly budget however many things it reads. Dropping the scope gives the
/// connection back (the last hold closes it). Not shared between threads: one ask, one thread.
pub struct FactsScope<'a> {
    config: &'a IbkrConfig,
    hold: RefCell<Hold<Client>>,
}

impl<'a> FactsScope<'a> {
    fn new(config: &'a IbkrConfig) -> Self {
        Self { config, hold: RefCell::new(Hold::new(session_for(config))) }
    }

    /// Run `work` on the ask's connection, bounded by `within` END TO END: the wait for another asker's dial of
    /// the session, the gate's waits for the settling threads and the connect gap, the dial itself (when this read
    /// makes it) and the request all draw on the one bound ([`AskDeadline`]), so the caller's bound is the most the
    /// call takes, and a dial that would leave the read less than a quarter of it is not made (it would spend one of
    /// the lane's hourly dials for nothing). The connection is joined without a dial when the price stream (or an
    /// earlier read of this ask) holds it, else dialled once inside the gate's data turn. A cpapi account is
    /// REFUSED by name before any dial. A read that outlives its bound is abandoned and the connection is given
    /// back at once, so the abandoned request cannot keep it open under the next one.
    fn run<T: Send + 'static>(
        &self,
        what: &'static str,
        within: Duration,
        work: impl FnOnce(&Client) -> Result<T, IbkrPropertiesError> + Send + 'static,
    ) -> Result<T, IbkrPropertiesError> {
        refuse_cpapi(self.config, &format!("the {what}"))
            .map_err(|why| IbkrPropertiesError::Refused(RefusalIbkrSymbol::CpapiBackend { why }))?;
        let ask = AskDeadline::within(within);
        let config = self.config;
        let client = self
            .hold
            .borrow_mut()
            .client(Some(ask.by()), || {
                dial_data_client_by(
                    config,
                    DataDialLane::Lookup,
                    what,
                    ask.left().min(OPEN_DEADLINE),
                    Some(ask),
                )
            })
            .map_err(|why| {
                IbkrPropertiesError::Unavailable(RefusalIbkrSymbol::DataConnection { why })
            })?;
        // A connection JOINED (not dialled) may be one `ibapi` rebuilt after a socket loss, a new gateway session whose
        // market-data type is the real-time default: the ask's quote reads (a forex rate, a stock's price) would end
        // `[354]` on a delayed-only account. Said again, once per ask (`apply_data_type`).
        apply_data_type(&client, self.config.market_data_type, what);
        // The requests have no timeout of their own: they run on a thread this waits on for what is left of
        // `within`.
        let answer = bounded(what, ask.left(), None, move || Ok(work(&client)));
        match answer {
            Ok(done) => done,
            Err(why) => {
                self.hold.borrow_mut().release();
                Err(IbkrPropertiesError::Unavailable(RefusalIbkrSymbol::DataConnection { why }))
            }
        }
    }
}

/// What a rate read found: the account's base currency and, for a stock quoted in another currency, the rate
/// that books it in the base ([`crate::account::quote_rate`]). `rate` is `None` exactly when the stock is quoted in the base.
#[derive(Debug, Clone, PartialEq)]
pub struct RateAnswer {
    /// The account's base currency (upper case), as its `NetLiquidation` summary row states it.
    pub base: String,
    /// The conversion, read just now, and beside it the IBKR pair its mid was read from (`BASE.QUOTE` as
    /// listed, `USD.JPY`: for a log line and a test).
    pub rate: Option<(QuoteRate, String)>,
}

/// What the gatewayhub asks for the facts of one stock of ONE account's gateway session.
pub struct IbkrPropertiesSource {
    config: IbkrConfig,
    /// The account's base currency, when read, and when ([`BASE_KEEP`]), and whether it is only ASSUMED
    /// ([`assume_base`]). Never cleared: a STATED value is the source's memory of what the engine's ledger was
    /// anchored to ([`Self::remembered_base`]); an assumed one is replaced by the first statement.
    base: Arc<KeptBase>,
    /// The rates read, by quote currency ([`RATE_KEEP`]), each with the base currency it is expressed in.
    rates: Arc<QuoteRateMemory<(String, (QuoteRate, String))>>,
    /// The rate reads that came back unavailable, by quote currency ([`RATE_FAIL_KEEP`]). A memory apart from
    /// `rates`: a rate kept by a read its ask gave up on (it ends on its own thread, after the ask was answered
    /// with the failure) leaves the failure as it was.
    failures: QuoteRateMemory<()>,
}

impl std::fmt::Debug for IbkrPropertiesSource {
    /// Names the gateway only: the config carries the IB account number, which a derived `Debug` would print.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "IbkrPropertiesSource(gateway={}:{})", self.config.host, self.config.port)
    }
}

impl IbkrPropertiesSource {
    /// A source over `config` (the account's resolved connection: gateway, ids, account).
    #[must_use]
    pub fn new(config: IbkrConfig) -> Self {
        Self {
            config,
            base: Arc::default(),
            rates: Arc::new(QuoteRateMemory::new(RATES_KEPT)),
            failures: QuoteRateMemory::new(FAILURES_KEPT),
        }
    }

    /// **A new ask**: the reads made through the returned scope ([`Self::facts_any_currency_in`],
    /// [`Self::rate_for_in`]) share one connection and cost at most one dial. A scope takes nothing until a read
    /// needs the connection, so an ask answered from what is kept costs nothing.
    #[must_use]
    pub fn scope(&self) -> FactsScope<'_> {
        FactsScope::new(&self.config)
    }

    /// The account's base currency as this source last read it, whatever its age: what the engine's ledger was
    /// anchored to. `None` until a read succeeds. The gatewayhub falls back to it when a start cannot read the
    /// currency live, so a restart's engine is anchored to the currency it ran under.
    #[must_use]
    pub fn remembered_base(&self) -> Option<String> {
        known_base(&self.base)
    }

    /// Whether this source was built for `config`'s gateway, client ids and account, so the caller keeps it
    /// across asks and builds a new one when the account's rows change.
    #[must_use]
    pub fn serves(&self, config: &IbkrConfig) -> bool {
        let mine = &self.config;
        mine.backend == config.backend
            && mine.host == config.host
            && mine.port == config.port
            && mine.account == config.account
            && mine.client_id == config.client_id
            && mine.data_client_id == config.data_client_id
    }

    /// The facts of the stock `name` (`TICKER.SMART.CCY`) in an account whose money is `account_currency`.
    ///
    /// # Errors
    /// [`IbkrPropertiesError::Refused`] for a name or backend this lookup does not admit (decided before any dial),
    /// and every verdict of [`stock_facts`]; [`IbkrPropertiesError::Unavailable`] when the data lane of the gate
    /// refused the dial or the gateway did not answer within [`LOOKUP_DEADLINE`].
    pub fn facts(
        &self,
        name: &str,
        account_currency: &str,
    ) -> Result<IbkrPropertiesStock, IbkrPropertiesError> {
        self.facts_within(name, account_currency, LOOKUP_DEADLINE)
    }

    /// [`Self::facts`] under a `within` bound (a test shortens it).
    pub(crate) fn facts_within(
        &self,
        name: &str,
        account_currency: &str,
        within: Duration,
    ) -> Result<IbkrPropertiesStock, IbkrPropertiesError> {
        let _ = checked_name(name, account_currency)?;
        let (name, currency) = (name.to_string(), account_currency.to_string());
        self.scope().run("any-symbol lookup", within, move |client| {
            stock_facts(&ContractLookupSocket { client }, &name, &currency)
        })
    }

    /// The facts of the stock `name` in ANY currency, for an account that converts a quote currency (decision
    /// 0183): [`Self::facts`] without the currency fence. Whether the name's currency is the ledger's own or needs
    /// a rate is [`Self::rate_for`]'s answer, read apart and fresh. A scope of its own; an ask that also reads the
    /// rate uses [`Self::facts_any_currency_in`] so both ride one connection.
    ///
    /// # Errors
    /// As [`Self::facts`], minus the currency fence.
    pub fn facts_any_currency(
        &self,
        name: &str,
    ) -> Result<IbkrPropertiesStock, IbkrPropertiesError> {
        self.facts_any_currency_in(&self.scope(), name)
    }

    /// [`Self::facts_any_currency`] on the connection of `scope`'s ask.
    ///
    /// # Errors
    /// As [`Self::facts_any_currency`].
    pub fn facts_any_currency_in(
        &self,
        scope: &FactsScope<'_>,
        name: &str,
    ) -> Result<IbkrPropertiesStock, IbkrPropertiesError> {
        self.facts_any_currency_within(scope, name, LOOKUP_DEADLINE)
    }

    /// [`Self::facts_any_currency_in`] under a `within` bound (a test shortens it).
    pub(crate) fn facts_any_currency_within(
        &self,
        scope: &FactsScope<'_>,
        name: &str,
        within: Duration,
    ) -> Result<IbkrPropertiesStock, IbkrPropertiesError> {
        let _ = parse_stock_name(name).map_err(IbkrPropertiesError::Refused)?;
        let name = name.to_string();
        scope.run("any-symbol lookup", within, move |client| {
            stock_facts_any_currency(&ContractLookupSocket { client }, &name)
        })
    }

    /// **The facts of a forex pair or a dated future** (`crate::instrument::any_symbol::forex_future`, decision 0234) on the
    /// connection of `scope`'s ask: the details, a market rule and, for a future, a reference quote and two what-if
    /// orders (nothing reaches the market). The pair's quote currency (and a future's settlement currency) against the
    /// account's base is the caller's: [`Self::rate_for_in`] on the same scope. A future is admitted only on a root of
    /// `cash_settled_roots` (the caller's `ibkr_cash_settled_root` rows; unread for a pair).
    ///
    /// # Errors
    /// [`IbkrPropertiesError::Refused`] for a cpapi account and every verdict of the forex and futures facts;
    /// [`IbkrPropertiesError::Unavailable`] when the data lane refused the dial or the gateway did not answer within
    /// [`CLASS_DEADLINE`].
    pub fn class_facts_in(
        &self,
        scope: &FactsScope<'_>,
        name: &ClassName,
        cash_settled_roots: Vec<String>,
    ) -> Result<IbkrPropertiesClass, IbkrPropertiesError> {
        let (name, account) = (name.clone(), self.config.account.clone());
        scope.run("any-symbol lookup", CLASS_DEADLINE, move |client| {
            let lookup = ClassLookupSocket { client, account };
            match &name {
                ClassName::Forex(pair) => {
                    forex_facts(&lookup, pair).map(IbkrPropertiesClass::Forex)
                }
                ClassName::Future(future) => {
                    future_facts(&lookup, future, vike_model::now_ms(), &cash_settled_roots)
                        .map(IbkrPropertiesClass::Future)
                }
            }
        })
    }

    /// **The account's base currency, and the rate that books a stock quoted in `quote_ccy` in it** ([`RateAnswer`]).
    /// The base is the currency of the account summary's `NetLiquidation` row (kept [`BASE_KEEP`], remembered for
    /// the life of the source); the rate is the mid of a live forex quote ([`crate::account::quote_rate`]) read on the
    /// session's data connection, reused for [`RATE_KEEP`] by every ask for the same currency. A stock quoted in
    /// the base currency already known, and a rate read less than [`RATE_KEEP`] ago, need no connection at all.
    /// A scope of its own; an ask that also reads the stock's facts uses [`Self::rate_for_in`].
    ///
    /// **A summary that states no base is the owner's USD default** (decision 0189): on a connection the ask holds,
    /// when the account summary has no `NetLiquidation` row to read and no base was ever STATED, the rate is
    /// expressed in an ASSUMED USD (`assume_base`, said at `warn` once) instead of refusing the stock; a base the
    /// venue stated before is never replaced by an assumption, and a statement that comes later replaces the
    /// assumption with no refusal (`keep_base`). A refused or silent DIAL still answers unavailable: the rate needs
    /// the same connection.
    ///
    /// # Errors
    /// [`IbkrPropertiesError::Refused`] for a currency this adapter refuses by name (a minor-unit currency, decided before
    /// any dial), a currency with no forex pair against the base, a base the summary does not state singly and a
    /// STATED base that differs from the one the source read before; [`IbkrPropertiesError::Unavailable`] when the data lane
    /// refused the dial, the gateway did not answer within [`RATE_DEADLINE`], or the quote is not a rate
    /// (delayed, one-sided, crossed, wide).
    pub fn rate_for(&self, quote_ccy: &str) -> Result<RateAnswer, IbkrPropertiesError> {
        self.rate_for_in(&self.scope(), quote_ccy)
    }

    /// [`Self::rate_for`] on the connection of `scope`'s ask.
    ///
    /// # Errors
    /// As [`Self::rate_for`].
    pub fn rate_for_in(
        &self,
        scope: &FactsScope<'_>,
        quote_ccy: &str,
    ) -> Result<RateAnswer, IbkrPropertiesError> {
        self.rate_for_within(scope, quote_ccy, RATE_DEADLINE)
    }

    /// [`Self::rate_for_in`] under a `within` bound (a test shortens it).
    pub(crate) fn rate_for_within(
        &self,
        scope: &FactsScope<'_>,
        quote_ccy: &str,
        within: Duration,
    ) -> Result<RateAnswer, IbkrPropertiesError> {
        let quote = quote_ccy.trim().to_ascii_uppercase();
        // Before any dial, and whether or not the quote is the base's own: a stock priced in a minor unit is
        // not admitted at all (`fx_rate`'s module doc).
        if let Some(why) = minor_unit_refusal(&quote) {
            return Err(IbkrPropertiesError::Refused(why));
        }
        // What needs no connection: a stock quoted in the base currency (the account's own money, nothing to
        // convert) and a rate another ask read a moment ago.
        if let Some(base) = known_base(&self.base) {
            if base.eq_ignore_ascii_case(&quote) {
                return Ok(RateAnswer { base, rate: None });
            }
            if let Some(rate) = fresh_rate(&self.rates, &base, &quote) {
                return Ok(RateAnswer { base, rate: Some(rate) });
            }
        }
        // A read of this currency failed a moment ago: the same answer, with no dial and no wait.
        if let Some(why) = recent_failure(&self.failures, &quote) {
            return Err(IbkrPropertiesError::Unavailable(why));
        }
        let (account, kept, rates, asked) = (
            self.config.account.clone(),
            Arc::clone(&self.base),
            Arc::clone(&self.rates),
            quote.clone(),
        );
        let got = scope.run("fx rate read", within, move |client| {
            let base = base_of(client, &account, &kept)?;
            if base.eq_ignore_ascii_case(&asked) {
                return Ok(RateAnswer { base, rate: None });
            }
            let rate = quote_rate(&FxQuotesSocket { client }, &base, &asked, vike_model::now_ms())?;
            // The sanity gate (vendor-doc V1): a read that moved by more than the engine's step since the one
            // this source accepted a moment ago is not a rate. The refused one is NOT kept as the reference.
            if let Some((age, (was_base, previous))) = rates.last_rate(&asked)
                && was_base == base
            {
                check_against_previous(&previous, age, &rate)?;
            }
            rates.note(&asked, &Ok((base.clone(), rate.clone())));
            Ok(RateAnswer { base, rate: Some(rate) })
        });
        note_rate_outcome(&self.failures, &quote, &got);
        got
    }

    /// **The account's base currency**, read from the gateway unless a read less than [`BASE_KEEP`] old is kept:
    /// what the gatewayhub hands the node at an adapter's start, so the engine's ledger is anchored to a currency
    /// the VENUE stated and not to a default. A read at a start REPLACES a different value the source held (the
    /// new engine is anchored to what the venue says now, said at `warn`).
    ///
    /// # Errors
    /// As [`Self::rate_for`], for the base alone.
    pub fn account_base_currency(&self) -> Result<String, IbkrPropertiesError> {
        self.account_base_currency_in(&self.scope())
    }

    /// [`Self::account_base_currency`] on the connection of `scope`'s ask.
    ///
    /// # Errors
    /// As [`Self::account_base_currency`].
    pub fn account_base_currency_in(
        &self,
        scope: &FactsScope<'_>,
    ) -> Result<String, IbkrPropertiesError> {
        self.read_base(scope, RATE_DEADLINE)
    }

    /// [`Self::account_base_currency`] under a `within` bound, the dial and the read together (an adapter's
    /// start bounds it tightly: the start holds the account's adapter lock while it waits).
    ///
    /// # Errors
    /// As [`Self::account_base_currency`].
    pub fn account_base_currency_within(
        &self,
        within: Duration,
    ) -> Result<String, IbkrPropertiesError> {
        self.read_base(&self.scope(), within)
    }

    fn read_base(
        &self,
        scope: &FactsScope<'_>,
        within: Duration,
    ) -> Result<String, IbkrPropertiesError> {
        if let Some(base) = fresh_base(&self.base, BASE_KEEP) {
            return Ok(base);
        }
        let (account, kept) = (self.config.account.clone(), Arc::clone(&self.base));
        scope.run("account summary read", within, move |client| {
            keep_base(&kept, base_currency(client, &account)?, true)
        })
    }
}

/// The base currency the VENUE STATED, kept in `kept`, when it was read less than `keep` ago. An assumed one is
/// not a statement and is never returned here ([`fresh_assumed`]).
fn fresh_base(kept: &KeptBase, keep: Duration) -> Option<String> {
    let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    kept.as_ref()
        .filter(|(at, base)| !base.is_assumed() && at.elapsed() < keep)
        .map(|(_, base)| base.code().to_string())
}

/// The base currency the rate path ASSUMED less than `keep` ago ([`assume_base`]): a silent summary is not asked
/// again inside the keep, because every request spends one of the session's two summary requests.
fn fresh_assumed(kept: &KeptBase, keep: Duration) -> Option<String> {
    let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    kept.as_ref()
        .filter(|(at, base)| base.is_assumed() && at.elapsed() < keep)
        .map(|(_, base)| base.code().to_string())
}

/// The base currency the VENUE STATED, kept in `kept`, whatever its age. An assumption is never remembered as the
/// engine's anchor: the gatewayhub's start would take it for a statement.
fn known_base(kept: &KeptBase) -> Option<String> {
    let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    kept.as_ref().filter(|(_, base)| !base.is_assumed()).map(|(_, base)| base.code().to_string())
}

/// Keep `read` as the account's base currency. A STATED value that differs from the one already kept means the
/// account's currency changed under an engine whose ledger was anchored to the first: refused (every rate would be
/// expressed in a currency the engine does not count in), unless `restart` says this read IS a new anchor (an
/// adapter's start), which replaces the old value and says so. An ASSUMED value ([`assume_base`]) is no anchor of
/// the venue's saying: any statement replaces it, with no refusal.
fn keep_base(kept: &KeptBase, read: String, restart: bool) -> Result<String, IbkrPropertiesError> {
    // The summary's own rows are upper case already (`base_currency_of`); kept in that one spelling.
    let read = currency_code(&read).unwrap_or_default();
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    let was = kept
        .as_ref()
        .filter(|(_, was)| !was.is_assumed())
        .map(|(_, was)| was.code().to_string())
        .filter(|was| !same_currency(was, &read));
    if let Some(was) = was {
        if !restart {
            return Err(IbkrPropertiesError::Refused(RefusalIbkrSymbol::BaseCurrencyChanged {
                read,
                was,
            }));
        }
        tracing::warn!(
            "ibkr: the account's base currency is {read} now, it was {was}: the account's new engine is \
             anchored to {read}"
        );
    }
    if let Some((_, was @ AccountCurrency::Assumed { .. })) = kept.as_ref() {
        tracing::info!(
            "ibkr: the account's base currency is stated now ({read}); the assumed {} is replaced by it (an \
             engine anchored to the assumption takes it at its next start)",
            was.code()
        );
    }
    // An empty read is no currency to keep (the summary's rows never are).
    if let Some(code) = vike_model::currency_asset(&read) {
        *kept = Some((Instant::now(), AccountCurrency::Stated(code)));
    }
    Ok(read)
}

/// **The owner's USD default on the rate path** (decision 0189: "if the API does not state it, or the read fails:
/// USD"): the account summary stated no base currency (`why`), so the base is `vike_model::DEFAULT_CURRENCY`, kept as
/// ASSUMED and said at `warn` once while the assumption stands. Never over a base the venue STATED: that one is believed
/// (the gatewayhub's `assumed_currency` rule, "a stated currency is never downgraded"), and the read stays "not now".
fn assume_base(kept: &KeptBase, why: RefusalIbkrSymbol) -> Result<String, IbkrPropertiesError> {
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    match kept.as_ref() {
        Some((_, AccountCurrency::Stated(_))) => {
            return Err(IbkrPropertiesError::Unavailable(why));
        }
        Some((_, AccountCurrency::Assumed { .. })) => {}
        None => tracing::warn!(
            "ibkr: the account's base currency could not be read ({why}): assuming {DEFAULT_CURRENCY} for the rates of \
             foreign-quoted stocks. An engine whose start read none is anchored to the same assumption; a statement \
             that comes later replaces it and takes effect at the account's next start"
        ),
    }
    *kept = Some((Instant::now(), AccountCurrency::Assumed { why: why.carried() }));
    Ok(DEFAULT_CURRENCY.to_string())
}

/// What the rate path makes of one read of the account summary (`read`): a base the venue states is kept
/// ([`keep_base`], a differing stated one is refused), a summary that states none is the assumption
/// ([`assume_base`]), and a refusal stays a refusal.
fn base_or_assumed(
    kept: &KeptBase,
    read: Result<String, IbkrPropertiesError>,
) -> Result<String, IbkrPropertiesError> {
    match read {
        Ok(read) => keep_base(kept, read, false),
        Err(IbkrPropertiesError::Unavailable(why)) => assume_base(kept, why),
        Err(refused) => Err(refused),
    }
}

/// The base currency kept in `kept` while fresh (stated or assumed), else read off `client`'s account summary and
/// kept ([`base_or_assumed`]).
fn base_of(client: &Client, account: &str, kept: &KeptBase) -> Result<String, IbkrPropertiesError> {
    if let Some(base) = fresh_base(kept, BASE_KEEP).or_else(|| fresh_assumed(kept, BASE_KEEP)) {
        return Ok(base);
    }
    base_or_assumed(kept, base_currency(client, account))
}

/// The rate (with its pair) for `quote` expressed in `base` that `kept` still hands out.
fn fresh_rate(
    kept: &QuoteRateMemory<(String, (QuoteRate, String))>,
    base: &str,
    quote: &str,
) -> Option<(QuoteRate, String)> {
    kept.fresh_rate(quote).filter(|(was_base, _)| was_base == base).map(|(_, rate)| rate)
}

/// The words of a failed read of `quote` that `kept` still remembers, for the ask that would repeat it.
fn recent_failure(kept: &QuoteRateMemory<()>, quote: &str) -> Option<RefusalIbkrSymbol> {
    kept.recent_failure(quote).map(|(age, why)| RefusalIbkrSymbol::RateReadFailedRecently {
        why: why.to_string(),
        age_secs: age.as_secs(),
        keep_secs: RATE_FAIL_KEEP.as_secs(),
    })
}

/// Remember a read of `quote` that was UNAVAILABLE (a refusal is a verdict, cheap, and not repeated by anyone),
/// and forget the failure of one that answered.
fn note_rate_outcome(
    kept: &QuoteRateMemory<()>,
    quote: &str,
    got: &Result<RateAnswer, IbkrPropertiesError>,
) {
    match got {
        Ok(_) => kept.forget_failure(quote),
        Err(IbkrPropertiesError::Unavailable(why)) => {
            kept.note(quote, &Err(QuoteRateError::Unavailable(why.to_string())));
        }
        Err(IbkrPropertiesError::Refused(_)) => {}
    }
}

#[path = "socket_tests.rs"]
#[cfg(test)]
mod socket_tests;
