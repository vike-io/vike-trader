//! `server::symbol_admission` — the control door lets an order name ANY symbol of its exchange: it
//! spells the symbol the venue's way, resolves the symbol's facts, and hands the engine an
//! `AdmitSymbol` ahead of the order (decision 0173; owner ruling 2026-10-03/04: an ACCOUNT trades
//! any symbol of its exchange at any time, no symbol glued to an account or a mount).
//!
//! # The four classes of venue, one explicit table
//!
//! [`SYMBOL_RULES`] says, per roster venue, what its adapter does with an order's symbol (read in
//! each adapter's order builder):
//!
//! * **[`VenueSymbolRule::Admits`]: bybit, binance, aster, okx, hyperliquid, deribit, alpaca, ctrader, oanda, ig, ibkr, dukascopy, fxcm, polymarket.** The adapter signs each order
//!   on the ORDER's symbol, on that symbol's own grid (`crates/vike-bridge-core/src/per_symbol.rs`'s
//!   `VenueRestPerSymbol`; okx's also on that instrument's own contract size; hyperliquid's through its loaded
//!   `Symbology`, which keys the asset index by the order's coin; deribit's through one client that
//!   resolves each instrument's row on first use), so the door admits the symbol into the engine first.
//!   **deribit admits PERPETUALS, DATED FUTURES and USDC OPTIONS of the engine's own money model only**
//!   (`money_model_refusal`, by the kept rows of the mount and the symbol): an engine counts money one way, so an inverse
//!   engine (an amount of US dollars) takes other inverse futures and a linear one (an amount of the base
//!   coin) other linear futures and USDC options; a coin-settled option and a spot pair are refused by name
//!   (decision 0233 says why and what lifting each would take; `docs/ops/deribit-any-symbol-plan.md`).
//!   **alpaca admits
//!   equities and crypto pairs**: every instrument is a USD-quoted share or coin
//!   with a multiplier of 1, so the engine's `qty x price` is the real USD exposure whatever the symbol;
//!   its facts are read with the account's own credentials (`docs/ops/any-symbol-remaining-venues-plan.md`).
//!   **ctrader admits FOREX PAIRS and the CFD classes whose unit of volume was measured** (metals, indices,
//!   oil and commodities, crypto: `vike_ctrader::catalog::MEASURED_CFD_CLASSES`; the broker's own name is its kept row's
//!   wire, its bridge's alone): the
//!   adapter resolves each order's symbol in the account's own symbol list and snaps it on that symbol's
//!   volume grid. An instrument quoted in the account's deposit currency is admitted as it is; one quoted in another
//!   currency is admitted for a `demo` account with an account-wide ceiling armed, with the conversion the
//!   facts carry (decision 0183: the gatewayhub reads the rate from a one-shot session of the account's own,
//!   `ctrader_listed_facts`). What a share, a bond or a dated-futures CFD's unit means is unmeasured, so the gatewayhub's facts (read
//!   from the account's own demo session, `ctrader_listed_facts`) refuse every other instrument by name. Its price handle is its MOUNT's
//!   `StrategyLanesLive::Ctrader` or, on a box that mounts no ctrader, the PRICE-ONLY feed
//!   (`crate::feeds::wire_price_only_feeds`), and its reconcile client reads every admitted symbol.
//!   **oanda admits instruments QUOTED IN THE ACCOUNT'S CURRENCY** (the
//!   gatewayhub's plain facts refuse any other, because at par a USDJPY position on a USD account would be
//!   valued about 150 times too high; since decision 0183 an account on the `demo` tier with an account-wide
//!   exposure ceiling is the exception, `quote_conversion_refusal`: its node asks for OANDA's own
//!   conversion rate and the engine books the pair's money through it), whose unit step is 1 (the
//!   adapter rounds to whole units) and, for a currency pair, whatever price precision its own row states
//!   (the adapter writes exactly that many decimals: five for EURUSD, three for a JPY pair; any other class
//!   keeps the five decimals the adapter was proven on); its price handle is its MOUNT's
//!   `StrategyLanesLive::Oanda` or, on a box that mounts no OANDA market, the PRICE-ONLY feed
//!   (`crate::feeds::wire_price_only_feeds`; without it an unmounted account would lose every foreign
//!   pair), and its reconcile client reads every admitted instrument.
//!   **ig admits an epic of a measured type (a currency pair, an index, a commodity, a coin, a bond future, dated
//!   or not) quoted in a USD account's currency** (by its user name, `EURUSD`, the epic being its kept row's; and, for a
//!   `demo` account with an account-wide ceiling armed, in another currency too, converted at the rate
//!   IG's market details state and a price confirms: its `vike_venues::venue_currency` row, decision 0183): the facts
//!   (`vike_ig::instrument`, over the account's own login) refuse by name a share, an option and a spread bet,
//!   and admit an epic only when its own payload agrees about the contract multiplier; its price handle is its MOUNT's `StrategyLanesLive::Ig` or, on a box that
//!   mounts no ig, the PRICE-ONLY feed (a quote lane per admitted epic, at most `vike_gatewayhub_client::credentialed_limits::IG`), and its reconcile client reads every
//!   admitted epic.
//!   **ibkr admits a stock, a forex pair or a dated future by its user name** (`AAPL`, `USDJPY`, `ES_261218`: decision
//!   0290 over 0234; the operator's kept row states its exchange and currency, and an option is refused by its shape): IBKR
//!   publishes no instrument list, so the gatewayhub asks the account's gateway (a symbol search, contract
//!   details, market rules) and refuses an ambiguous ticker, another currency than the engine's, and every other
//!   kind of contract by name. Its price lane is a price-only feed (`feeds/ibkr.rs`) whose tap prices a two-sided quote of
//!   any LABELLED stream, a delayed or frozen one included (decision 0140's amendment of 2026-10-26: the label is
//!   recorded with the order, never a gate), and with no ibkr lane on the datahub the door answers `no price feed`
//!   to an opening order on a new stock. ⚠ The node's own door has run end to end on the paper gateway for a new
//!   stock in the base currency (2026-10-27); a FROZEN label has not been seen, and a stock in another currency is
//!   refused at the rate (`docs/ops/ibkr-socket-gateway.md`, "Delayed data prices a new stock").
//!   A `demo` account with an account-wide ceiling armed, whose ledger the engine's assembly anchored to the
//!   base currency IBKR states (decision 0183, `unanchorable_mount`), is also admitted a stock of ANOTHER
//!   currency, with the conversion the facts carry (`stock_conversion_missing`).
//!   **dukascopy admits a currency PAIR** (an FX or metal row of its kept list; quoted in the engine's own money, or
//!   in another one for a converting `demo` account, below):
//!   its facts are the committed JForex SDK table's (static, offline: `crates/bridges/dukascopy/src/instrument/any_symbol.rs`'s
//!   `instrument_facts`); a metal (`XAUUSD`) or a CFD, spelled with the SDK's slashed name (`COPPER.CMD/USD`, never the
//!   enum-style `COPPERCMDUSD`), is answered on the venue's OWN terms of it, which the converting lane reads off the
//!   sidecar (`instrument_facts_quoted` and `facts_from_terms` in that file), and a coin, a CFD in pence and
//!   every name the table lacks is refused by name there. Its price lane is a
//!   price-only feed (`feeds/dukascopy.rs`) over the quotes of the JForex sidecar the gatewayhub already runs: a
//!   pair is priced only while a sidecar whose jar announces `ticks` is up, from a real-time two-sided quote,
//!   and with none the door answers `cannot subscribe dukascopy's prices for ...: ...` (or `no price feed` when
//!   the datahub advertises no dukascopy lane). It has run on the JForex demo login since the drills of 2026-10-26
//!   and 10-27: the node admitted USDJPY, priced it from the sidecar's ticks and traded it
//!   (`docs/ops/known-limitations-2026-10.md`, the dukascopy rows); its tick cadence is still unmeasured.
//!   A pair quoted in ANOTHER money (`USDJPY`, `EURGBP`) is admitted for a `demo` account with an account-wide
//!   ceiling armed (decision 0183), only with the currency and the rate the facts state: the gatewayhub prices
//!   it from the sidecar's own ticks of the conversion pair, and the fence above is what that relaxes.
//!   **fxcm admits a regular forex PAIR** (as dukascopy) under the SAME fence: its facts are the account's own running reconcile session's Offers table
//!   (`vike_fxcm::symbol_properties`, which the gatewayhub calls; no second login), which also admits every other class the SDK names (a metal,
//!   an index, a commodity, a CFD: any name the venue's table lists, found by its upper-case spelling without a
//!   slash, and judged by its instrument type; such a name is not a six-letter pair, so the pair fence below does
//!   not read it and its facts alone state its currency and rate), and a
//!   pair quoted in another currency than the ENGINE's carries FXCM's own conversion rate, admitted only for a
//!   `demo` account with an account-wide exposure ceiling armed ([`quote_conversion_refusal`]). A pair in the
//!   account's own money is still refused into an engine whose mounted pair counts another money (the facts
//!   state no currency for it, and `foreign_money` below demands one). Its price lane is a price-only feed
//!   (`feeds/fxcm.rs`) over the same session's Offers table, polled for the pairs asked and no others: a pair is
//!   priced only from a live two-sided quote of an open market no older than two minutes by its own time, and
//!   with no reconcile session the door answers `cannot subscribe fxcm's prices for ...: ...` (or `no price feed`
//!   when the datahub advertises no fxcm lane). Only a `demo` account runs (the adapter dials the demo login
//!   alone); a `paper` engine is refused and a `live` one does not exist. ⚠ Nothing of it has run against a
//!   ForexConnect session. Its reconcile client reads every admitted pair (it parses the whole-account Orders and
//!   Trades snapshots once per told pair: `RECONCILE_READS_ADMITTED` names the venue).
//!   **polymarket admits an outcome TOKEN, typed as its id or as a market NAME** ([`VenueSymbolSpelling::OutcomeToken`]): the
//!   adapter signs each order on the order's token (it resolves the NegRisk domain and the tick per token), and
//!   the engine of a Polymarket account is mounted on NO symbol (an account-wide mount: `VENUE_WIRING`'s `EngineMount::Account`, an empty
//!   symbol), so EVERY token is one the door admits first, [`account_wide`] being the one place the planner reads
//!   an empty engine symbol as "no mount" instead of "not said". The token id (20 or more digits) is the one name:
//!   fills, positions and every order carry it. What an operator may type instead (`slug:Outcome`, or the market's
//!   polymarket.com address) is turned into it by [`SymbolAdmitter::resolve`], which the production source asks of the
//!   gatewayhub over the account's trade lease: Gamma is a venue socket, and this node opens none. The facts (the
//!   market's tick and minimum size in shares, the share lot, the NegRisk flag) are the gatewayhub's, from Gamma's
//!   point lookup by token (`crates/vike-gatewayhub/src/trade/adapters/symbol_facts.rs`), and a market that
//!   takes no orders is refused by name. Its price lane is a price-only feed (`feeds.rs`'s
//!   `PRICE_ONLY_ARMS`, a quote subscription per token over the strategy lane), on a box that mounts no
//!   Polymarket token; its reconcile client is account-wide (`RECONCILE_READS_ADMITTED` names the venue). ⚠ Offline
//!   tests only: nothing of it has run against the live CLOB.
//! * **[`VenueSymbolRule::MountedOnly`]: no roster venue today.** An adapter that signs EVERY order on the
//!   symbol its engine was mounted on, whatever the order names, has this row: the door REFUSES an
//!   order on any other symbol, with the row's reason, until that adapter is finished. Deleting a row
//!   here is the whole change that opens a venue, once its adapter reads the order's symbol (deribit's
//!   row was the last one).
//! * **[`VenueSymbolRule::PerOrder`]: no roster venue today** (polymarket's was the last, until it became `Admits`).
//!   An adapter that already reads the order's own symbol, whose engine judges it well enough, has this row;
//!   the door says nothing about WHICH symbol.
//!   `per_order_refusal` keeps two fences for a symbol other than the engine's own, for a venue that
//!   would hold this row (oanda did, until it became `Admits`): a paper account is refused (one book,
//!   fills stamped with the mounted symbol), and an opening order with no limit price is refused (no
//!   price watcher, so the engine would judge it at notional 0). A reduce-only order is not touched.
//! * **[`VenueSymbolRule::PerOrderUnsafe`]: no roster venue today** (fxcm's was the last, until its price lane).
//!   An adapter that reads the order's symbol but whose ENGINE cannot judge a foreign one (it rounds on the
//!   mounted symbol's grid, knows no multiplier or has no price) has this row: the door REFUSES a foreign
//!   symbol with the row's reason until admission supports the venue (an interim fence; deleting the row
//!   opens it).
//!
//! # What the door does for an `Admits` venue ([`plan_submit_symbol`])
//!
//! 1. The engine's OWN symbol, spelled as the engine spells it, passes UNTOUCHED: no extra command,
//!    byte-identical, no price asked and no wait, with ONE exception: an OPENING order with no price of its own on a
//!    `demo`/`live` engine that no strategy mount prices is held for the symbol's first price, and refused by name if
//!    none comes ([`own_first_price`]; the owner's ruling, "we cant trade until we get price": at notional zero every
//!    cap passes, on a grid with no `min_notional` nothing else stops it). Since decision 0197 a COMMITTING surface
//!    also tells the source the engine's own symbol is being ordered in ([`keep_own_lane`],
//!    [`SymbolAdmitter::hold_lane`]): the source keeps that symbol's price lane open while the engine holds something
//!    in it, off the order's thread. A declared leg or an earlier admission (this run's, or a restored one) passes
//!    the spelling and admission steps but still asks the price lane (step 6) on a `demo`/`live` engine.
//! 2. Otherwise the symbol is read as its USER name (decision 0290, `vike_catalog::door_user_symbol`, which
//!    `vike-trader account set-symbol` reads too): the typed text trimmed and upper-cased, a name refused by its
//!    shape alone (an option off deribit, a deribit coin-settled option, hyperliquid's `@N` wire name) refused in its
//!    words, then resolved through the venue's KEPT row ([`SymbolAdmitter::kept_rows`]): one grammar per class on
//!    every venue (FX `USDJPY`, spot `BTCUSDT`, perpetual `BTCUSDT.P`, dated `BTCUSDT_261225`, stock `AAPL`, stock CFD
//!    `AAPL.CFD`), and the row's canonical user name is what the order and the admission carry. No list (its words name
//!    the refresh that keeps one), no row or two rows is a refusal; an old spelling (`BTC-PERPETUAL`, `EUR_USD`,
//!    `AAPL.SMART.USD`) names no row. The venue's own spelling is its bridge's. One instrument is one user name in any
//!    case, so the engine's own symbol or one it trades, typed in another case, is that symbol on every tier.
//! 3. Only a `demo` or `live` engine takes a foreign symbol: a paper engine is one book.
//! 4. A binance or aster engine is ONE lane (spot or USDⓈ-M perp, by its mounted symbol): a symbol of
//!    the other lane is refused here, by name, instead of by a late `OrderRejected` (only the mounted
//!    lane has a user-data stream, so its fills would never arrive).
//! 5. The facts come from the [`SymbolAdmitter`] the surface was given, off the fold thread. Nothing is
//!    ever guessed: a symbol the venue does not list, a failed lookup, a grid without a tick or a lot,
//!    a surface with no source and a 17th extra symbol are each a refusal naming the cause. An OPENING
//!    order for a venue this node holds no price watcher for ([`SymbolAdmitter::price_source`]) is refused
//!    BEFORE the lookup (ibkr's lookup is a budgeted data connect), in step 6's words.
//!    The facts also state the symbol's contract KIND (linear or inverse); an engine counts money ONE way, so
//!    a symbol of the other kind than the engine's mounted symbol is refused by name ([`contract_kind_refusal`]),
//!    for every venue: admitting it would make the engine drop the fills of the other kind. An engine also refuses
//!    a contract of its kind that settles in another coin ([`settle_coin_refusal`], decision 0258: one settle coin
//!    per engine, linear engines included), both coins read off the kept rows by `vike_model::MoneyModel`, for every
//!    venue.
//! 6. An OPENING order on a symbol other than the engine's own needs a PRICE (the collar, the exposure
//!    caps and the account margin are judged at the mark). Asking [`SymbolAdmitter::price`] subscribes the
//!    symbol's quote feed the first time; the door holds the order up to [`PRICE_WAIT`] for the first
//!    price and refuses it, naming the cause, if none arrives. A reduce-only order is never held up.
//!
//! A LABELLED account (`bybit#DEMO`) is admitted a symbol exactly like the default one, under its own
//! route key: the core fans a venue's quote, trade and book out to every engine admitted the symbol
//! (`vike-core`'s `CoreCold::admitted_fanout`), where it used to reach the default engine only, so
//! the door no longer refuses it by name.
//!
//! A runtime MOUNT (`CommandWire::MountStrategy`) on a symbol its `demo` or `live` engine does not trade is a
//! declared intent to trade it (the owner's ruling behind decision 0173: an account trades any symbol of its exchange),
//! so it is planned as the opening order its strategy will send there, by every step above but an order's own: a
//! mount carries no quantity (no grid step) and places no order now (`accept_command` holds it for no price). The
//! admission then rides the lane ahead of the mount, as a late mount's legs do (`LegAdmitter`); what the plan refuses
//! is refused as the MOUNT, the opening order's refusal carried whole as its reason
//! (`crate::refusals::RefusalTradehubMountVerb::SymbolUnadmittable`). A mount on a symbol
//! its engine trades, or on any other engine (a paper book, a block naming no tier), passes untouched; the core judges
//! it (`vike_core`'s mount symbol refusal, the fail-closed backstop).
//!
//! The verdict is a [`SymbolPlan`]: `accept_command` sends the admission, then the order, on the one
//! command lane; the Preview surfaces call [`submit_symbol_refusal`] and see the same refusal.

use std::sync::Arc;

// The door's reading of a symbol and its rule table are vike-catalog's, shared with `vike-trader account set-symbol`.
use vike_catalog::{SYMBOL_RULES, VenueSymbolRule, VenueSymbolSpelling, is_outcome_token};
use vike_execution::{MAX_EXTRA_SYMBOLS, SymbolAdmission, VenueBlock};
use vike_gatewayhub_client::credentialed_limits::CredentialedStreamLogin;
use vike_gatewayhub_client::trade::SymbolPropertiesRequestError;
use vike_hub_protocol::refusal::HubRefusal;
use vike_model::accounts::account_keys::{
    AccountLabel, AccountRef, RESERVED_DEFAULT_LABEL, parse_wire_account,
};
use vike_model::{AccountTier, OrderClientId, OrderType, Venue, VenueRead, VenueReadKind};
use vike_model::{AssetClass, Contract, ContractCfdUnderlying, Instrument};
use vike_order_sessions::OrderSessions;
use vike_tradehub_client::wire::{
    CommandWire, PriceLinkDownWire, TradeLinkDownWire, VenueLinkDownWire,
};
use vike_utility::errors::CarriedRefusal;
use vike_venues::venue_currency::{
    VENUE_CURRENCY, VenueCurrencyRead, VenueEngineMoney, VenueQuoteConversion,
    VenueRateLedgerStamp, venue_currency_for,
};

use crate::refusals::RefusalTradehubSymbol;

#[cfg(doc)]
use self::{
    already_trading::keep_own_lane,
    currency::quote_conversion_refusal,
    held_grid::{held_grid_refusal, rounding_note},
    lane_twin::lane_addressed,
    money_model::{contract_kind_refusal, settle_coin_refusal},
    paper::{paper_market_closed_refusal, paper_without_bars, paper_without_demo_login},
    plan::{SymbolPlan, plan_submit_symbol},
    preview_words::submit_symbol_refusal,
    price_wait::{PRICE_WAIT, await_price, own_first_price},
};

mod already_trading;
pub(crate) mod currency;
pub(super) mod held_grid;
pub(super) mod lane_twin;
mod money_model;
pub(crate) mod paper;
pub(crate) mod plan;
pub(super) mod preview_words;
pub(crate) mod price_wait;
pub(super) mod sizing;

/// What the door knows of an account whose engine has not been given the venue's balance
/// ([`AccountReadiness::awaiting_balance`]): how long it has waited and why the leg's pass has not answered, in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BalanceWait {
    /// Since the start (the boot's or the account's) announced the wait.
    pub since: std::time::Duration,
    /// The last thing the reconcile leg said: not reached yet, not ready, a failed fetch, a suppressed feed.
    pub why: String,
}

/// **Why the balance gate holds an account's venue balance back, as a frame carries it**
/// ([`AccountReadiness::balance_held`]): the short words the gate wrote, and beside them the code of its note
/// ([`crate::refusals::NoteTradehubBalanceHold`]) when that code renders back to exactly those words. A hold the
/// catalog cannot say (a currency word no `vike_model::Asset` holds) is its words alone, as the gate wrote them.
/// `Display` writes the words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BalanceHoldReason {
    /// What an operator surface shows: `assumed USD`, `stated EUR not anchored`, `untold foreign stock`.
    pub words: String,
    /// The note's code, kept by value; `None` when the words are not a note's or do not render back.
    pub says: Option<vike_errors::KeptError>,
}

impl From<crate::refusals::NoteTradehubBalanceHold> for BalanceHoldReason {
    /// The note's words, and its code when that renders back to them (`checked_error`).
    fn from(note: crate::refusals::NoteTradehubBalanceHold) -> Self {
        let says = note.checked_error().map(vike_errors::KeptError::from);
        BalanceHoldReason { words: note.to_string(), says }
    }
}

impl From<String> for BalanceHoldReason {
    /// Words the catalog cannot say: no code.
    fn from(words: String) -> Self {
        BalanceHoldReason { words, says: None }
    }
}

impl std::fmt::Display for BalanceHoldReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.words)
    }
}

/// **Why an account's last adapter start was refused, as a frame carries it** ([`AccountReadiness::start_refusal`]):
/// the words, and beside them the code of the node's own sentence ([`crate::refusals::RefusalTradehubAdapterStart`])
/// when that code renders back to exactly those words. The gatewayhub's and a bridge's words are words alone: the
/// lease frames that bring them carry no code yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartRefusal {
    /// What an operator surface shows behind `adapter failed`.
    pub words: String,
    /// The node's sentence as its code, kept by value; `None` for another party's words, or words that do not render
    /// back.
    pub error: Option<vike_errors::KeptError>,
}

impl From<crate::refusals::RefusalTradehubAdapterStart> for StartRefusal {
    /// The node's words, and their code when it renders back to them (`checked_error`).
    fn from(refusal: crate::refusals::RefusalTradehubAdapterStart) -> Self {
        let error = refusal.checked_error().map(vike_errors::KeptError::from);
        StartRefusal { words: refusal.to_string(), error }
    }
}

impl From<String> for StartRefusal {
    /// Another party's words (the gatewayhub's, a bridge's): no code.
    fn from(words: String) -> Self {
        StartRefusal { words, error: None }
    }
}

/// **Where a surface gets the FACTS of a symbol its engine was not mounted on, its PRICE, and its ADMISSION**: the
/// lookup, the price lane, the commit to the daemon and the give-back. Blocking (a lookup may cross the network), so
/// it is called on a connection thread, never on the core's fold; a production source caches. An admission is
/// judged against the account it goes into (a live account's ceiling, a lane twin's identity), so an admitter is
/// also the [`AccountReadiness`] of its accounts.
///
/// The venue is TYPED: a verb about an account reads it off the route key (`route_key.venue`), so the two can never
/// disagree, and a verb about a venue alone takes a [`Venue`]. The door reads the command's venue word once
/// ([`account_of`]); a word this build does not know reaches no verb here (the plan passes the order untouched).
pub trait SymbolAdmitter: AccountReadiness + Send + Sync {
    /// Whether this node can price ANY symbol of `venue` at all (a price watcher exists for it), judged
    /// WITHOUT a network call. `Err` is the reason, in an operator's words. The door asks it BEFORE a facts
    /// lookup for an opening order on a new symbol: a lookup can cost a real connect (ibkr's data
    /// connection is budgeted per hour), and an order no price can ever back must not spend it. The default
    /// answers `Ok`: a source that does not know does not block ([`Self::price`] still refuses later).
    fn price_source(&self, _venue: Venue) -> Result<(), String> {
        Ok(())
    }

    /// **The canonical symbol of what the operator TYPED, for a venue whose symbols also have NAMES** (polymarket:
    /// `slug:Outcome`, or the market's polymarket.com address, for the outcome's 20-or-more-digit token id). The
    /// resolution is a venue read (Gamma's), and this node opens no venue socket, so a production source asks the
    /// gatewayhub over the account's trade lease; the answer is the venue's one spelling, which the door then
    /// plans as if the operator had typed it (the same facts, the same admission, the same order). `Err` is the
    /// reason, in an operator's words: a slug Gamma does not list, a market with several outcomes (the refusal
    /// lists the spellings that name one), a closed market. The door asks it only for [`VenueSymbolSpelling::OutcomeToken`],
    /// and only for text that is not already a token id. The default answers the text itself: a source that
    /// resolves nothing leaves the canonical spelling to refuse it.
    fn resolve(&self, _route_key: AccountRef, typed: &str) -> Result<String, String> {
        Ok(typed.to_string())
    }

    /// **`venue`'s KEPT rows**, the list a typed symbol's user name is resolved through (decision 0290), `None` when
    /// none is kept. The default is this process's read of the datahub's lists ([`door_kept_rows`]), which every
    /// production source answers with; a test source holds its own.
    fn kept_rows(&self, venue: Venue) -> Option<Arc<Vec<Instrument>>> {
        door_kept_rows(venue.word())
    }

    /// The admission that puts `symbol` (already canonical for the route key's venue) into the engine addressed by
    /// `route_key`: its `grid` from the venue's own instrument row and its contract value (`None` for
    /// the default). `Err` is the reason, in words an operator reads verbatim: an unknown symbol, an
    /// unreachable venue, an adapter that answers nothing; a refusal of the gatewayhub's carries its CODE
    /// ([`SymbolPropertiesRequestError::code`]), which is what a caller decides by, never the words.
    fn admission(
        &self,
        route_key: AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError>;

    /// The latest price this node holds for `symbol`. With `subscribe`, the first ask starts the
    /// subscription that delivers one (an admitted symbol has no feed until then); WITHOUT it the ask
    /// is a read and starts nothing (the Preview surfaces: a control peer must not be able to open
    /// price subscriptions by previewing). `Ok(None)` is "none yet"; `Err` is the reason no price can
    /// come. Never holds a lock across a network call, so a slow lookup does not queue other orders.
    fn price(
        &self,
        route_key: AccountRef,
        symbol: &str,
        subscribe: bool,
    ) -> Result<Option<f64>, String>;

    /// **When the price [`Self::price`] answered as `px` was MADE**, epoch ms on this node's clock: the venue's own
    /// time where its lane states one, else when the price reached this node. `None` when the source does not know,
    /// or holds another price for `symbol` now (a newer tick is never paired with an older price). A READ that
    /// starts nothing. An admission carries it as its first mark's time (`SymbolAdmission::initial_mark_ms`); the
    /// default knows nothing, and the engine then stamps that mark when the admission folds.
    fn price_made_ms(&self, _venue: Venue, _symbol: &str, _price: f64) -> Option<i64> {
        None
    }

    /// **The best bid and best ask the venue last stated for `symbol`**, as `(bid, ask)`, or `None` when this node
    /// holds no real top of book for it (no two-sided quote or book arrived lately, or only trade prints did: a
    /// mid or a last price is never turned into one). A READ that starts nothing, like [`Self::price`] without
    /// `subscribe`. The door's post-only check meets a limit price with it
    /// (`crates/vike-tradehub/src/server/post_only_door.rs`'s `post_only_cross_refusal`); `None` leaves the order
    /// to the venue's own post-only guard. The default is a source that holds no book.
    fn top_of_book(&self, _route_key: AccountRef, _symbol: &str) -> Option<(f64, f64)> {
        None
    }

    /// **The last trade print the venue's lane delivered for `symbol`**, or `None` when none arrived lately. A READ
    /// that starts nothing. A `Price` alert compares against it where the core holds no bar series of the pair
    /// (`crate::alerts`). The default is a source that holds no lane.
    fn last_trade(&self, _venue: Venue, _symbol: &str) -> Option<f64> {
        None
    }

    /// **Open the bar lane of each `(venue, symbol, interval)` in `wanted` the node does not hear yet**, the way a
    /// mount the boot did not wire gets its candles (decision 0245): a `Price` alert asks it for its pair, so the
    /// alert reads the bar close the chart draws (`crate::alerts`). Idempotent, never blocks. The default opens nothing.
    fn keep_bars(&self, _wanted: &[vike_model::SeriesKey]) {}

    /// **The grid this source already HOLDS for `symbol`, asking nobody**: what the account's start stated for the
    /// symbol it mounted, or a facts answer still in the cache. The door and the Previews judge an order on a symbol
    /// the engine already trades with it ([`held_grid_refusal`], [`rounding_note`]). `None` refuses nothing and says
    /// nothing: asking here would put a venue round trip (on ibkr a rationed connect) in front of every order on a
    /// mounted symbol. The default holds nothing. ⚠ A wrapper must forward this verb like every other.
    fn held_grid(&self, _route_key: AccountRef, _symbol: &str) -> Option<vike_model::SymbolGrid> {
        None
    }

    /// The door sent `AdmitSymbol` for `symbol` (or the boot did): the source may now keep its price
    /// subscription for good and refresh its facts later ([`Self::refresh`]).
    fn admitted(&self, _route_key: AccountRef, _symbol: &str) {}

    /// **The door sent the engine a statement that GIVES `symbol` BACK** (`SymbolAdmission::release`, decision
    /// 0205), and the source is to watch for the engine to let go of it and forget everything it kept for it: the
    /// facts, the price lane, the idle stamps and the gatewayhub's reconcile read (`TradeLeaseRegistry::settle_releases`).
    /// The engine decides (it refuses a symbol it still holds a position or an order in), so nothing is dropped
    /// here and now; a source that finds the symbol still listed after a wait drops the request instead. The default
    /// is a source that kept nothing.
    fn release_requested(&self, _route_key: AccountRef, _symbol: &str) {}

    /// The door gave up on `symbol` BEFORE admitting it (no price came): drop the price subscription
    /// [`Self::price`] opened for it. A no-op for a symbol that was admitted meanwhile.
    fn release(&self, _route_key: AccountRef, _symbol: &str) {}

    /// **An order names the engine's OWN symbol** (decision 0197): keep that symbol's price lane open while the
    /// engine holds a position or an order in it. The engine's own symbol is mounted, so the door asks no price
    /// for it ([`plan_submit_symbol`] passes it), and nothing else subscribes it unless a strategy is mounted
    /// there. A source that holds the lane opens it off the caller's thread: this call NEVER WAITS for a price,
    /// and never refuses (a limit order a closed market accepts must stay accepted; an opening market order's wait
    /// for a first price is the plan's, [`own_first_price`]). Called only for a committing surface, a `demo`/`live`
    /// engine and an order that names the symbol; idempotent. The default is a source that holds no lanes.
    fn hold_lane(&self, _route_key: AccountRef, _symbol: &str) {}

    /// **Whether a `demo` account of `venue` runs here with an open lease**: the DEMO LOGIN a `paper` account of a
    /// venue priced through it (`crate::feeds::paper_quotes_through_demo`) is priced and filled by (the owner's ruling
    /// of 2026-11-16). With none, every order of such a paper account is refused in [`no_demo_login`]'s words. The
    /// default is a source that does not know, which does not block.
    fn demo_login(&self, _venue: Venue) -> bool {
        true
    }

    /// **Whether a bar series of `symbol` on `venue` reaches this node**: a boot strategy mount's feed, or a bar lane
    /// opened for a mount since (the bar keeper). A `paper` account fills on its symbol's closed bars, so one no series
    /// reaches is refused in [`paper_without_bars`]' words instead of resting silent. The default is a source that
    /// does not know, which does not block.
    fn bar_series(&self, _venue: Venue, _symbol: &str) -> bool {
        true
    }

    /// **Whether a strategy mount of this boot prices `symbol` of `venue`**: its feed marks the engine, on a lane
    /// the door's tap may never see (a mount that runs on candle closes alone), so no hold for a first price applies
    /// ([`own_first_price`]). The default is a source that knows of no mount. ⚠ A wrapper must forward this verb
    /// like every other.
    fn priced_by_mount(&self, _venue: Venue, _symbol: &str) -> bool {
        false
    }

    /// A FRESH admission for a symbol this source admitted earlier, when what it holds is older than
    /// its refresh interval (a venue changes a tick or lot rarely, and announces it): the door sends
    /// it as an ordinary `AdmitSymbol` refresh ahead of the order. `None` when nothing is due or the
    /// lookup failed (the engine keeps the grid it has).
    fn refresh(&self, _route_key: AccountRef, _symbol: &str) -> Option<SymbolAdmission> {
        None
    }

    /// **A fresh RATE for the engine's OWN symbol, when the engine books it through one and the rate has aged**
    /// (decision 0183, the mounted-symbol amendment): an order that names the symbol the engine was started on
    /// (declared quoted in another currency than the ledger's, `foreign_mount_money`) rides an ordinary
    /// `AdmitSymbol` of it ahead of the order, so a rate that stopped being renewed is renewed at the door
    /// instead of denying the order `quote-rate-stale`. `engine` is the engine's published block, whose
    /// `quote_rates` row for the mount's currency says how old the engine's rate is. `None` when the engine
    /// books its own symbol at par (every account but a non-USD one on a USD-quoted mount), the rate is fresh, or
    /// the lookup failed (the engine then fails closed by its own staleness lane, which a covered reduce passes).
    /// A look at the facts, never a commit: the symbol is not an admission of the door (no slot, no price lane, the
    /// daemon is told nothing). Called only by a committing surface. The default is a source that rates nothing.
    fn own_symbol_rate(
        &self,
        _route_key: AccountRef,
        _symbol: &str,
        _engine: &VenueBlock,
    ) -> Option<SymbolAdmission> {
        None
    }

    /// Whether the door may hold an order for a price ([`await_price`]). Every production source holds
    /// (the default); a source that answers `false` gets one look and a prompt "no price yet, retry"
    /// instead, which the door's tests use to skip the hold.
    fn waits(&self) -> bool {
        true
    }

    /// **The price lane's own verdict on `symbol`, when it has one and it is not "no quote yet"**: the venue's
    /// stream for the symbol is in a GAP (the venue refused the subscription, or dropped the connection and the
    /// bridge has not got it back), in an operator's words. The door asks it when its hold for a first price
    /// ran out ([`await_price`]) and says it instead of "retry in a moment": a retry cannot help while the
    /// stream is down, and an asynchronous refusal after the subscribe call (IG's `REQERR`) reaches the door
    /// only as this gap. `None` is "nothing to add": the lane is up (or this source cannot tell) and the first
    /// quote simply has not come. The default is a source that cannot tell.
    fn lane_verdict(&self, _route_key: AccountRef, _symbol: &str) -> Option<String> {
        None
    }

    /// **Tell the daemon again that this node admitted the symbol** and SAY whether it took: what
    /// [`Self::admitted`] does for the daemon, with the commit's outcome returned instead of warned
    /// about. Idempotent, and it sends the engine nothing. The boot's retry calls it for a symbol whose
    /// admission was sent but whose commit may have stalled, and counts the symbol healed only on `Ok`.
    /// The default is a source with no daemon to tell.
    fn tell_daemon(&self, route_key: AccountRef, symbol: &str) -> Result<(), String> {
        self.admitted(route_key, symbol);
        Ok(())
    }

    /// **The leverage the VENUE was SEEN holding for `symbol`** when this source last committed the
    /// admission to the daemon ([`Self::admitted`], [`Self::tell_daemon`]) and the daemon made the venue
    /// hold the account's figure for it (decision 0182's per-symbol twin: bybit, okx, binance). Only a
    /// COMMIT can bring one: a look ([`Self::admission`]) writes nothing to an exchange. `None` is
    /// "nothing confirmed" (a spot symbol, a refusal at the venue, no figure asked, an older daemon), and
    /// the symbol then stays at the engine's own rate, exactly as before. The default is a source that
    /// confirms nothing.
    fn confirmed_leverage(&self, _route_key: AccountRef, _symbol: &str) -> Option<f64> {
        None
    }
}

/// **What a source knows of an ACCOUNT, by its route key**: its exposure ceiling, its wait for the venue balance, what
/// its lane twin is, which accounts are configured, its engine's generation, the balance held back from it and why its
/// last start was refused.
pub trait AccountReadiness: Send + Sync {
    /// Whether the account `route_key` runs with an ACCOUNT-wide exposure ceiling armed
    /// (`policy.account_positions_value_max`, or the account's own `max_exposure` row). `max_total_exposure`
    /// bounds ONE symbol, so a live account holding seventeen would carry seventeen times it; the door
    /// admits a symbol into a `live` account only when this is `true`. The default answers `true`: a
    /// source that does not know does not block (the production source answers from the settings).
    fn exposure_cap_armed(&self, _route_key: AccountRef) -> bool {
        true
    }

    /// **Whether the account `route_key` is still waiting for its venue balance** (decisions 0169 and 0246):
    /// `Some(how long since the start, and why the leg's pass has not answered)` while its engine judges
    /// orders on the seed cash instead of what the venue holds, `None` once the balance landed and for every
    /// account that never waits (a `paper` account, a venue with no reconcile leg). It covers the boot's
    /// engines and a hot start's alike; the start waits a bounded time for the answer first, so `Some` here
    /// is the account the venue did not answer in time. The door refuses a strategy MOUNT for such an
    /// account ([`super::refusal::awaiting_balance_refusal`]); its opening orders are the core's to refuse.
    /// The default is `None`: a source that does not
    /// know holds nothing.
    fn awaiting_balance(&self, _route_key: AccountRef) -> Option<BalanceWait> {
        None
    }

    /// The account's ENGINE GENERATION: moves whenever the node starts or stops the account's engine.
    /// Work done on an engine's behalf later than the engine's own start (the boot's retry of the
    /// symbols it missed) captures it and ends when it moves. A source that never sees an engine
    /// change answers a constant. REQUIRED, no default: an implementor that forgot it would silently
    /// switch the retry's guard off.
    fn generation(&self, route_key: AccountRef) -> u64;

    /// **Whether the engine under `route_key` is an operator's REAL account that spells a lane twin's label**
    /// (`vike_venues::lane_twin`), as the account watcher last read the rows. The published block cannot say:
    /// a real `PERP` account mounted on `BTCUSDT.P` has the derived twin's label, symbol and (at the demo tier)
    /// tier, and `derive_lane_twins` stands down for it. The door must not treat such an engine as the twin
    /// ([`lane_addressed`] would send the default account's perpetual orders to another account's keys). The
    /// default is `false`: a source that does not know leaves the judgement to the block alone.
    fn real_account_under_twin_label(&self, _route_key: AccountRef) -> bool {
        false
    }

    /// **Whether the engine under `route_key` is a lane twin this node DERIVED and runs**, as the account
    /// watcher last said (`crate::account_follow`): the POSITIVE evidence a `live` engine needs before the door
    /// treats it as the twin ([`lane_addressed`] rewrites the default account's perpetual orders onto it). The
    /// published block cannot say it, and "no real account was reported under the label" is an absence: at
    /// `live` an older real `PERP` account mounted on `BTCUSDT.P` has the derived twin's label, symbol and tier
    /// to the letter, and its orders would fill on a DIFFERENT real account's keys. The demo tier keeps the
    /// absence rule (it always had it). The default is `false`: a source that does not know never makes a
    /// `live` engine the twin.
    fn derived_lane_twin(&self, _route_key: AccountRef) -> bool {
        false
    }

    /// **The route key of every account CONFIGURED for `venue`, running or not**, as the account watcher last read
    /// the rows (decision 0254; a derived lane twin is no row, so it is none), or why the rows could not be read.
    /// `None`: this source follows no rows, and the door counts what the node itself lists.
    fn configured_accounts(&self, _venue: Venue) -> Option<Result<Vec<AccountRef>, String>> {
        None
    }

    /// **Whether the lane twin `route_key` is kept up only to be CLOSED**: its derived row is gone (the margin
    /// leverage is no longer stated) while it still holds a position or an order, so the watcher does not stop
    /// it ([`crate::account_follow`]'s `follow_lane_twins`). It takes no new position: the door refuses an
    /// opening order for it ([`super::refusal::lane_twin_closing_refusal`]) and lets every reducing one through.
    /// The default is `false`.
    fn lane_twin_closing_only(&self, _route_key: AccountRef) -> bool {
        false
    }

    /// **The accounts whose venue balance this node HOLDS BACK from their engine** (the node-side balance gate,
    /// `venue_backend::gateway::balance_gate`), as `(route key, short reason)` in route-key order: the reason is the
    /// words an operator surface shows (`assumed USD`, `stated EUR not anchored`, `untold foreign stock`) with its
    /// note's code when it has one ([`BalanceHoldReason`]). The publisher stamps both on every frame
    /// ([`vike_tradehub_client::wire::CoreSnapshotWire::balance_withheld`]). The default is none: a source with no
    /// reconcile gate holds nothing.
    fn balance_held(&self) -> Vec<(AccountRef, BalanceHoldReason)> {
        Vec::new()
    }

    /// **Why the last start of the account `route_key` was refused**, in the refusal's own words with the node's code
    /// when the words are its own ([`StartRefusal`]): the cause behind the one word `adapter failed`
    /// ([`vike_tradehub_client::wire::ArmingNotRunningViewWire::detail_error`]). The default is
    /// none. ⚠ A wrapper must forward this verb like every other.
    fn start_refusal(&self, _route_key: AccountRef) -> Option<StartRefusal> {
        None
    }
}

/// **The node's links, as the publisher stamps them on every frame**: the accounts whose venue path is down or up, the
/// trade links to the gatewayhub and the price lanes to the datahub that are lost, and the price dials that hold a
/// session. A READING: no order, cancel or halt follows from it.
pub trait LinkHealth: Send + Sync {
    /// **The accounts whose VENUE PATH is down right now**, as the gatewayhub's status report last said it
    /// (`TradeStatusReport::venue_link`, polled by the lease's worker: `venue_backend::gateway::reteach`), in route-key
    /// order. The publisher stamps it on every frame
    /// ([`vike_tradehub_client::wire::CoreSnapshotWire::venue_link_down`]) and `trade health`'s engine row reads it. The
    /// default is none: a source with no lease reports no path. ⚠ A wrapper must forward this verb like every
    /// other, or the production source answers the default.
    fn venue_link_down(&self) -> Vec<VenueLinkDownWire> {
        Vec::new()
    }

    /// **The accounts whose venue path the gatewayhub said is up, on a fresh answer**, in route-key order
    /// ([`vike_tradehub_client::wire::CoreSnapshotWire::venue_path_up`]). The default is none: not known, never down.
    /// ⚠ A wrapper must forward this verb like every other.
    fn venue_path_up(&self) -> Vec<vike_model::accounts::account_keys::AccountNamed> {
        Vec::new()
    }

    /// **How many price dials hold a session with the datahub now**
    /// ([`vike_tradehub_client::wire::CoreSnapshotWire::price_dials_up`]). The default is `None`: not said, never zero.
    /// ⚠ A wrapper must forward this verb like every other.
    fn price_dials_up(&self) -> Option<u32> {
        None
    }

    /// **The open leases whose trade link to the gatewayhub is not up** (redialling, or closed for good), in
    /// route-key order. The publisher stamps it on every frame, for the accounts that run
    /// ([`vike_tradehub_client::wire::CoreSnapshotWire::trade_link_down`]). The default is none: a source with no lease
    /// has no link to lose. ⚠ A wrapper must forward this verb like every other.
    fn trade_link_down(&self) -> Vec<TradeLinkDownWire> {
        Vec::new()
    }

    /// **The price feeds whose strategy lane to the datahub is lost**, in venue order
    /// ([`vike_tradehub_client::wire::CoreSnapshotWire::price_link_down`]). The default is none: a source with no feed
    /// has no lane to lose. ⚠ A wrapper must forward this verb like every other.
    fn price_link_down(&self) -> Vec<PriceLinkDownWire> {
        Vec::new()
    }
}

/// **An operator's READ of an account at its venue, over the account's open trade lease** (`Request::VenueRead`,
/// `crate::server::venue_read`): the read, and the wire ids that let it name our own orders by our ids.
pub trait VenueReads: Send + Sync {
    /// **An operator's READ of the account `route_key` at its venue** (`Request::VenueRead`): its balance, or the
    /// venue's own list of its open orders, asked over the account's OPEN trade lease. Blocking (a venue round
    /// trip), so it runs on a connection thread. `Err` is the operator's sentence: no lease (the account is not
    /// running here), the bridge offers no such read, asked too soon, the venue's refusal, under the bridge's id
    /// when it declares one. It writes nothing at the venue and folds nothing into any book. The default is a
    /// source with no lease to ask through.
    /// ⚠ A wrapper must forward this verb like every other, or the production source answers the default.
    fn venue_read(
        &self,
        route_key: AccountRef,
        _kind: VenueReadKind,
    ) -> Result<VenueRead, CarriedRefusal> {
        Err(format!(
            "{route_key}: this node holds no trade lease registry (it is not running behind a gatewayhub), \
             so there is no path to the venue to read"
        )
        .into())
    }

    /// **`(order client id, wire id)` for each of `order_client_ids` the venue of `route_key` names by an id that is not the order client id**
    /// (hyperliquid's cloid), asked over the account's open lease (`TradeUp::WireIds`): what lets a venue read name
    /// our own orders by our order client id (`crate::server::venue_read`). The default is none: a source with no lease
    /// translates nothing. ⚠ A wrapper must forward this verb like every other.
    fn wire_ids(
        &self,
        _route_key: AccountRef,
        _order_client_ids: &[OrderClientId],
    ) -> Result<Vec<(OrderClientId, String)>, String> {
        Ok(Vec::new())
    }
}

/// **The one source behind the control door, a field per trait** (production: the gatewayhub backend, `TradeLeaseRegistry`,
/// one `Arc` cast to each by [`Self::of`]): each holder keeps the faces it reads. A `None` field is a node with no
/// such source (no gatewayhub lease to ask).
#[derive(Clone, Default)]
pub struct SymbolSources {
    /// The door's facts, prices and admissions (and, through it, its accounts' readiness).
    pub admitter: Option<Arc<dyn SymbolAdmitter>>,
    /// What the publisher stamps of each account (`balance_withheld`, `start_refusal`).
    pub readiness: Option<Arc<dyn AccountReadiness>>,
    /// What the publisher stamps of the node's links.
    pub link_health: Option<Arc<dyn LinkHealth>>,
    /// An operator's venue reads.
    pub venue_reads: Option<Arc<dyn VenueReads>>,
}

impl SymbolSources {
    /// One source that is all four traits, cast to each.
    pub fn of<S: SymbolAdmitter + LinkHealth + VenueReads + 'static>(source: Arc<S>) -> Self {
        SymbolSources {
            admitter: Some(source.clone()),
            readiness: Some(source.clone()),
            link_health: Some(source.clone()),
            venue_reads: Some(source),
        }
    }
}

/// **Whether `rule` is a venue whose engine is mounted on NO symbol by design**: polymarket's account-wide mount
/// (`vike_venues::venue_wiring::EngineMount::Account`; exec, the fill pump and reconcile key off the wallet, not a market). For every
/// other venue an engine block with an empty symbol means "this node did not say what it trades" and the planner
/// leaves the order alone; for this one it means "every token is foreign", so each is admitted first.
fn account_wide(rule: VenueSymbolRule) -> bool {
    matches!(rule, VenueSymbolRule::Admits(VenueSymbolSpelling::OutcomeToken))
}

/// The venues the door admits symbols for (the `Admits` rows): the root hands them to the mount as
/// `AdapterPolicy::fail_closed_symbol_venues`, so exactly these engines deny a symbol they were never
/// told about.
pub fn admitting_venues() -> Vec<String> {
    SYMBOL_RULES
        .iter()
        .filter(|(_, rule)| matches!(rule, VenueSymbolRule::Admits(_)))
        .map(|(venue, _)| (*venue).to_string())
        .collect()
}

fn rule_of(venue: &str) -> Option<VenueSymbolRule> {
    SYMBOL_RULES.iter().find(|(v, _)| *v == venue).map(|(_, rule)| *rule)
}

/// **The account a command's text names**: its venue's word read once (`vike_model::Venue::from_word`, exact) and the
/// label the door already parsed. `None` for a venue word this build does not know: no engine of the node runs under
/// it, so every gate that looks an engine up by the key finds none, as it did by the text.
pub(crate) fn account_of(venue: &str, label: AccountLabel) -> Option<AccountRef> {
    vike_model::Venue::from_word(venue).map(|venue| AccountRef { venue, label })
}

/// **`venue`'s kept rows as this process reads them, for a door** (`vike_catalog::kept_list`), read from its file again
/// when the last read found none: a list the datahub has just written counts at the next ask, with no restart, so a
/// symbol refused for want of a list is admitted once the refresh its words name has run.
pub(crate) fn door_kept_rows(venue: &str) -> Option<Arc<Vec<Instrument>>> {
    // This lib's unit tests all read one fixture set of kept lists (`crate::testutil::door_rows`).
    #[cfg(test)]
    crate::testutil::hold_door_lists();
    vike_catalog::kept_list(venue).or_else(|| vike_catalog::kept_list_now(venue))
}

/// **The words a `paper` account of a venue priced through its demo login says when no demo login runs** (the owner's
/// ruling of 2026-11-16): on the refusal of each of its orders ([`paper_without_demo_login`]) and, through the account's
/// venue-path statement, in `trade health` (`TradeLeaseRegistry::sync_paper_quotes`).
#[must_use]
pub fn no_demo_login(venue: &str) -> String {
    format!("no price: no demo login for {venue}")
}

/// **The words a `paper` account waiting for its venue's market to open says**
/// (`vike_venues::session::paper_waits_for_open`, `open_ms` its next open): the live accounts' own sentence for the
/// closed FX week (`vike_venues::session::fx_login_closed_words`), then why it binds a paper account. The door's refusal
/// of its orders ([`paper_market_closed_refusal`]), its venue-path statement in `trade health`
/// (`TradeLeaseRegistry::sync_paper_quotes`), the ig unit stater's one line (`TradeLeaseRegistry::state_paper_units`)
/// and the boot's line for each symbol it holds back to the open (`crate::readmit::targets_at_open`) all say it.
#[must_use]
pub fn paper_market_closed(venue: &str, open_ms: i64) -> String {
    format!(
        "{}: a paper account of {venue} follows {venue}'s market clock and trades only while that market is open (no \
         price of {venue} reaches it before the open)",
        vike_venues::session::fx_login_closed_words(open_ms)
    )
}
