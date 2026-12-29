//! The paper book itself: `ExecutionClientPaper`, the constructors and the HALT seam. Each fill it
//! books is captured as a `vike_model::Fill` (the r7 gate compares these against the engine's fills).

mod armed;
mod book_fill;
mod combo;
mod commissions;
mod contingency;
mod exec;
mod expiry;
mod fill;
mod in_bar;
mod judge;
mod latency;
mod maker;
mod models;
mod modify;
mod reach;
mod restore;
mod slippage;
mod stale;
mod watched;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;

use vike_execution::{BookEvent, BookEventKind, ContingencyKeyBook, OrderCoreId, Polled};
use vike_fills::fill_model::post_only_reference;
use vike_marketdata::{Bar, BarSides, Symbol};
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{CommissionSchedule, ContractValue, Fill, OrderCommissions};
use vike_model::{OrderRequest, OrderResting};
use vike_order_sessions::OrderSessions;

use crate::refusals::RefusalPaperOrder;
use combo::{LegMark, RestingCombo};
use commissions::{OwnFacts, UnderlyingSource};
use expiry::OrderExpiry;
use slippage::PaperImpact;
use watched::{BUSY_REACH, BUSY_STALE, BUSY_TERMS, Watched};

/// **Why a paper book refuses an order on `symbol` of `venue`**, or `None`: the symbol is quoted in a fiat
/// currency other than the book's one dollar ledger (`vike_model::DEFAULT_CURRENCY`), and a paper book has no
/// rate source (decision 0183 items 7 and 13), so accepting it would book yen or pounds as dollars at par. (The one
/// symbol a book accepts past this answer is its OWN, as an own-mark pair of the account currency its mount told
/// it: [`ExecutionClientPaper::with_account_currency`], or as a symbol its run converts:
/// [`ExecutionClientPaper::with_converted_quote`].) The quote
/// is its KEPT row's where the row states a fiat code (`vike_catalog::kept_fiat_quote` over
/// `vike_catalog::kept_row_of`, the datahub's list as this process reads it), else its NAME's. A broker's symbol
/// (an FX or CFD broker, ibkr) whose currency neither states (`vike_model::FiatQuote::Unknown`: an IG index epic with
/// no row), and a row quoted in a minor unit (`vike_model::FiatQuote::Minor`: dukascopy's `GBX`), are refused in the
/// same words, never booked at par; on any other venue a symbol that states no fiat quote is never refused (crypto, a
/// US share, a bare coin). The refusal is the order's rejection error (`RefusalPaperOrder::QuoteForeign`,
/// `QuoteUnknown`), and `vike-tradehub-core` says its words again at the paper start.
#[must_use]
pub fn foreign_quote_refusal(
    venue: vike_model::Venue,
    symbol: Symbol,
) -> Option<RefusalPaperOrder> {
    use vike_model::{Asset, DEFAULT_CURRENCY, FiatQuote};
    let row = vike_catalog::kept_row_of(venue.word(), &symbol);
    let quote = match vike_catalog::kept_fiat_quote(venue.word(), &symbol, row.as_ref())? {
        FiatQuote::Code(quote) if quote == DEFAULT_CURRENCY => return None,
        FiatQuote::Code(quote) => Asset::from_word(quote),
        FiatQuote::Unknown | FiatQuote::Minor(_) => None,
    };
    // a fiat code is three letters, always an `Asset`; one that were not is refused as the unknown currency it is
    Some(match quote {
        Some(quote) => RefusalPaperOrder::QuoteForeign { symbol, quote },
        None => RefusalPaperOrder::QuoteUnknown { symbol, venue },
    })
}

/// **The quote currency of `symbol` when it is `account`'s OWN-MARK pair on `venue`**, or `None` (decision 0243
/// item 5): [`foreign_quote_refusal`] refuses it for ANOTHER fiat quote, and its name is `account` then that quote
/// and nothing else (`vike_model::AccountPerQuoteLeg::AccountIsBase`: `USDJPY`, `USD_JPY` for `USD`), so the pair's
/// own price is the rate between the two. `None` for a symbol quoted in the ledger's dollars (nothing to convert), a
/// cross (`EURJPY`), a name that is no pair of the two codes (an IG epic), and an unknown or minor-unit quote. The
/// ONE answer a book told its account's currency takes its own symbol by
/// ([`ExecutionClientPaper::with_account_currency`]) and `vike-tradehub-core`'s `paper_engine` declares the mount
/// by, so the book and its engine cannot disagree. How often: once per book and once per paper start.
#[must_use]
pub fn own_mark_quote(
    venue: vike_model::Venue,
    symbol: Symbol,
    account: vike_model::Asset,
) -> Option<vike_model::Asset> {
    use vike_model::AccountPerQuoteLeg;
    let RefusalPaperOrder::QuoteForeign { quote, .. } = foreign_quote_refusal(venue, symbol)?
    else {
        return None;
    };
    (AccountPerQuoteLeg::of_pair_name(symbol.as_str(), quote.word(), account.word())
        == Some(AccountPerQuoteLeg::AccountIsBase))
    .then_some(quote)
}

/// **Why a paper book costed at `schedule` refuses an order on `symbol` while nothing prices its UNDERLYING**,
/// or `None`: deribit charges an option a share of its underlying ([`CommissionSchedule::PercentOfUnderlying`],
/// `min(0.03 % × underlying, 12.5 % × premium)`), and without the underlying's price a book could only charge
/// the premium, 41 times too little on a measured fill (0.0057 where the venue charged 0.2318). The backtest
/// refuses the same run; the book refuses the order (`RefusalPaperOrder::OptionCommissionUnpriced`) unless its underlying
/// source prices the symbol, and `vike-tradehub-core` says its words again at the paper start. Only a deribit option
/// names its underlyings (`vike_catalog::option_underlyings`), which is why the refusal's words name deribit.
#[must_use]
pub fn unpriced_option_refusal(
    venue: vike_model::Venue,
    symbol: Symbol,
    schedule: Option<CommissionSchedule>,
) -> Option<RefusalPaperOrder> {
    if !matches!(schedule, Some(CommissionSchedule::PercentOfUnderlying { .. })) {
        return None;
    }
    let [perp, spot] = vike_catalog::option_underlyings(venue.word(), &symbol)?;
    Some(RefusalPaperOrder::OptionCommissionUnpriced {
        symbol,
        perp: Symbol::new(&perp),
        spot: Symbol::new(&spot),
    })
}

/// **What one unit of `symbol` on `venue` is worth to a paper book, or why the book refuses it**: the one
/// answer the book's commissions read and `vike-tradehub-core` builds a paper engine's grid from, so the two
/// cannot disagree. The answer is the catalog's (`vike_catalog::kept_contract_value`, the value each live
/// bridge's rows are held to), over the symbol's KEPT row as this process reads it (`vike_catalog::kept_row_of`,
/// the datahub's `<project>/instruments/<venue>.json`: a binance COIN-M or okx inverse face is the row's
/// `contract_size` alone):
///
/// - the catalog's value where it gives one: linear 1.0, `Inverse(1.0)` on a deribit or bybit
///   coin-margined contract, the value its live mount books by (decision 0170), and a binance COIN-M or
///   okx inverse contract at the face its kept row states (`Inverse(100.0)` on `BTCUSD_PERP.P`);
/// - a venue with no bridge (`user`, `sim`: a test's or a replay's book, which no account reaches): the
///   default, linear 1.0, what the book always booked;
/// - every other symbol is refused in words, never booked at a guessed unit: an inverse contract whose
///   face only its row states and no kept row of it is read (binance COIN-M `contractSize`, okx
///   `ctVal`), a deribit coin-settled option
///   (its premium is coin, and the live mount refuses it in the same words), and an ibkr, ig or fxcm
///   symbol whose unit only its row states (a future's multiplier, an epic's contract size, a CFD's
///   `ContractMultiplier`).
///
/// An ig epic's words are the owner's (2026-11-16): its size is a fact of ig's DEMO login, which the
/// node reads and the engine states to the book (`ExecutionClient::on_contract_value`), and the book
/// then values the epic at it; this answer is the name's alone, so it stays the refusal
/// ([`vike_venues::venue_paper_unit::unit_stated_over_demo_login`]).
pub fn paper_contract_value(
    venue: vike_model::Venue,
    symbol: Symbol,
) -> Result<ContractValue, RefusalPaperOrder> {
    let word = venue.word();
    let name = symbol.as_str();
    let row = vike_catalog::kept_row_of(word, name);
    if let Some(value) = vike_catalog::kept_contract_value(word, name, row.as_ref()) {
        return Ok(value);
    }
    if !venue.has_bridge() {
        return Ok(ContractValue::default());
    }
    Err(if vike_catalog::kept_is_inverse_contract(word, name, row.as_ref()) {
        RefusalPaperOrder::InverseUnitUnknown { symbol, venue }
    } else if vike_venues::venue_paper_unit::unit_stated_over_demo_login(venue) {
        RefusalPaperOrder::IgNoDemoLogin { symbol }
    } else if vike_catalog::is_coin_settled_option(word, name)
        && let Some(coin) = vike_model::Asset::from_word(
            &name.split('-').next().unwrap_or(name).to_ascii_uppercase(),
        )
    {
        RefusalPaperOrder::CoinOption { symbol, coin }
    } else {
        // shortcut: a coin option whose coin is no asset word (an empty one: `-5OCT26-74000-C`, which deribit lists
        // under no name) is refused as a contract of unknown unit, in those words; upgrade if one is ever listed.
        RefusalPaperOrder::ContractUnitUnknown { symbol, venue }
    })
}

/// The id `ids` (a book's `ExecutionClientPaper::ids`, ascending by key) holds for the order `qid`.
fn id_in(ids: &[(u64, OrderIdKey, Option<OrderCoreId>, i64)], qid: u64) -> Option<OrderIdKey> {
    let at = ids.binary_search_by_key(&qid, |e| e.0).ok()?;
    Some(ids[at].1)
}

/// The last bar of a paper book's own symbol, as the book keeps it (`ExecutionClientPaper::last_bar`): each price
/// `(for a buy, for a sell)`, both the bar's own except on a bar with quote sides, where each is its side's (a sell
/// meets the bid, `vike_fills::fill_model::side_bar`). Its three parts are made together, by [`LastBar::of`].
#[derive(Clone, Copy, Debug)]
struct LastBar {
    /// The close: the price a trailing order submitted after it trails from (`submit`), as the simulator's trails
    /// from its mark, and the one `fill_at_close` fills at.
    close: (f64, f64),
    /// The open: the one `fill_at_open` fills at, a rebalance's released increases at the open its reductions filled
    /// at.
    open: (f64, f64),
    /// The START of its window: its sides' stamp (a side path is stamped with its window's start, whatever stamp
    /// the bar beside it carries), else the bar's own stamp (a venue candle is stamped at its start).
    /// `fill_at_close` stamps a fill at this plus the bar's width: the bar's END on a start-stamped candle and on a
    /// synthesizer's end-stamped bar alike; `fill_at_open` stamps one at this.
    window_start: i64,
}

impl LastBar {
    /// `bar` (with its quote `sides`, if any) as the book keeps it: the same paths decided once, a bar with no sides
    /// read once for both (F0).
    fn of(bar: &Bar, sides: Option<&BarSides>) -> Self {
        match sides {
            None => LastBar {
                close: (bar.close, bar.close),
                open: (bar.open, bar.open),
                window_start: bar.timestamp,
            },
            Some(s) => LastBar {
                close: (s.ask.close, s.bid.close),
                open: (s.ask.open, s.bid.open),
                window_start: s.ask.timestamp,
            },
        }
    }
}

/// What the market offers on `bar` (with its quote `sides`, if any): the post-only reference `(for a buy, for a sell)`
/// ([`vike_fills::fill_model::post_only_reference`]), on a limit's path (`side_bar`: the ask's for a buy, the bid's
/// for a sell), its sides decided once: a bar with none is read once for both (F0).
fn taker_of(bar: &Bar, sides: Option<&BarSides>) -> (f64, f64) {
    match sides {
        None => (bar.close, bar.close),
        Some(_) => (post_only_reference(1, bar, sides), post_only_reference(-1, bar, sides)),
    }
}

/// **An IDLE book's last bar, its prices as they came** (`ExecutionClientPaper::kept`): a bar of the book's own symbol
/// with no quote sides and no quote since the bar before, met by a book with nothing resting, no held post-only order,
/// no combo, no deadline and no term its bars work by (`on_bar_sides`' first branch). Keeping them is that bar's one
/// write; the post-only reference and the [`LastBar`] are made from them where they are READ
/// (`ExecutionClientPaper::last_taker`, `ExecutionClientPaper::last_bar`), by the formulas the eager branch makes them
/// with ([`taker_of`], [`LastBar::of`]), on the same prices: the same bits. Only the next such bar replaces them, and
/// the eager branch would have written its references over these then too; any other write makes them eager first
/// (`settle_kept`). Not lazy equity: two prices a bar, nothing summed.
#[derive(Clone, Copy, Debug)]
struct KeptBar {
    timestamp: i64,
    open: f64,
    close: f64,
}

impl KeptBar {
    fn of(bar: &Bar) -> Self {
        KeptBar { timestamp: bar.timestamp, open: bar.open, close: bar.close }
    }

    /// The bar as `on_bar_sides` met it, in every field the references read ([`taker_of`]: `close`;
    /// [`LastBar::of`]: `close`, `open`, `timestamp`); the high, the low and the volume were not kept (NaN), and no
    /// reference reads them.
    fn bar(&self) -> Bar {
        Bar::ohlcv(self.timestamp, self.open, f64::NAN, f64::NAN, self.close, f64::NAN)
    }
}

/// The opt-in terms of a paper book, held behind [`ExecutionClientPaper`]'s one `terms` pointer: what a mount
/// hands it, never a constructor. The last three fields are facts of the book's money, read at a submit and a fill
/// alone (`ExecutionClientPaper::terms_facts_mut`); a book given any other term is marked `BUSY_TERMS`.
#[derive(Default)]
struct PaperTerms {
    /// The market-impact model a taker fill is charged by, with the bars it measures the market by
    /// (`client/slippage.rs`; [`ExecutionClientPaper::with_slippage_terms`]).
    impact: Option<PaperImpact>,
    /// The volume cap (the daemon run part's `exchange.volume_limit`, [`ExecutionClientPaper::with_volume_limit`]): at most this
    /// share of a bar's traded volume fills, by the simulator's own law (`vike_fills::fill_resolution::volume_cap`).
    volume_limit: Option<f64>,
    /// The traded volume of the last bar of the book's own symbol, what a fill at that bar's close is capped by
    /// (`fill_at_close`). Kept only while [`Self::volume_limit`] is set (`note_bar`).
    last_volume: Option<f64>,
    /// Walk each bar along its path ([`ExecutionClientPaper::with_path_walk`], the simulator's
    /// `vike_model::InBarRules::path_walk`): `client/in_bar.rs`.
    path_walk: bool,
    /// The in-bar rules that order the book the bars meet, and the core's facts they read
    /// ([`ExecutionClientPaper::with_in_bar`]): `client/in_bar.rs`.
    in_bar: Option<in_bar::InBarBook>,
    /// The book options (`client/book_fill.rs`: [`ExecutionClientPaper::with_book_walk`],
    /// [`ExecutionClientPaper::with_queue_model`]): the L2 book the core hands, the queue estimates, and the tick law
    /// the quotes and the trade prints judge the resting orders by.
    book: Option<book_fill::BookFill>,
    /// The order-latency gate on the quote clock ([`ExecutionClientPaper::with_latency_model`], `client/latency.rs`).
    latency: Option<Box<latency::PaperLatency>>,
    /// The stale-price wait ([`ExecutionClientPaper::with_price_staleness`], `client/stale.rs`).
    stale: Option<stale::StaleWait>,
    /// The maker law's quotes ([`ExecutionClientPaper::with_maker_law`], `client/maker.rs`).
    maker: Option<maker::MakerLaw>,
    /// What each order that filled in PART and still rests has filled and been charged so far, by its `qid`
    /// (`client/commissions.rs`'s `commission_in_pieces`), so a per-order minimum is charged once per order, as the
    /// simulator's `order_commissions` does. Only a book with terms can fill in pieces (the volume cap, the queue model).
    order_commissions: Vec<(u64, OrderCommissions)>,
    /// The currency the account's money is in, when the mount told the book
    /// ([`ExecutionClientPaper::with_account_currency`], decision 0243 item 5).
    account_currency: Option<vike_model::Asset>,
    /// The quote currency of the book's own symbol while the book accepts it as an OWN-MARK pair of
    /// [`Self::account_currency`] (`client/commissions.rs`'s `read_own_facts`), or as told
    /// ([`ExecutionClientPaper::with_converted_quote`], which the book then accepts by): what each of its fills states
    /// its commission in, so the engine converts the commission with the fill instead of booking it as ledger money.
    /// The account's own currency instead, booked as stated, for a book told
    /// [`Self::commission_in_account_currency`].
    commission_asset: Option<vike_model::Asset>,
    /// The account's currency, when the mount told the book its commission is a MONEY AMOUNT of it
    /// ([`ExecutionClientPaper::with_commission_in_account_currency`]). Read where the book would state the
    /// quote ([`Self::commission_asset`]), and nowhere else: alone it changes nothing.
    commission_in_account_currency: Option<vike_model::Asset>,
    /// The book's schedule as the venue states it, kept when a book told [`Self::commission_in_account_currency`]
    /// charges a schedule that is NOT a bare money amount (a rate with a minimum: ibkr's FX row). Its fills keep
    /// stating the quote, and the engine's rate rewrites the book's schedule from this one
    /// (`client/commissions.rs`'s `state_commission_in_quote`). `None`: a bare amount, booked as stated.
    commission_stated: Option<CommissionSchedule>,
}

/// The paper exchange behind the ExecutionClient seam. `submit` publishes
/// Submitted+Accepted and rests the order; `on_bar` (driven by the core on each closed
/// bar of the mounted series) fills the book with the engine's exact semantics —
/// next-open market fills, limit/stop triggers, adverse-first intrabar resolution,
/// slippage + maker/taker commissions. Where the venue's quotes reach it (`on_tick_quote_key`) they are the clock
/// instead, and `fill_at_close` fills a `fill = "close"` strategy's bar orders at that bar's close
/// (decision 0285's amendment of 2026-11-16).
pub struct ExecutionClientPaper {
    pub venue: vike_model::Venue,
    pub slippage: f64,
    pub maker_commission: f64,
    pub taker_commission: f64,
    pub multiplier: f64,
    /// The book's instrument, typed ONCE, at construction (it does not move for the book's life): what a bar's
    /// symbol is compared with by handle, what a fill names its symbol by, and the handle the multi-book router
    /// keys this book by ([`crate::ExecutionClientPaperMulti`]), so no bar or fill compares or interns a text.
    pub(crate) key: vike_model::InstrumentKey,
    /// Per-venue commission model (commission model 2/5). `None` (the `new` path) keeps the flat
    /// `maker_commission`/`taker_commission` × `ContractValue::fee` primitive byte-identical (the r7 gate + every
    /// existing caller). `Some` (the `with_commission_schedule` path) applies [`CommissionSchedule::commission`]
    /// instead — the per-venue schedule the mount looks up.
    commission_schedule: Option<CommissionSchedule>,
    /// Optional underlying/index-price source for the ACCURATE Deribit-options commission (commission model
    /// follow-up 2). `None` on every constructor today => byte-identical legacy commission. `Some`
    /// (via [`Self::with_underlying_source`]) routes a [`CommissionSchedule::PercentOfUnderlying`] fill
    /// through [`CommissionSchedule::commission_with_underlying`] when it prices `(venue, symbol, ts)`;
    /// see [`UnderlyingSource`] and [`Self::commission_for`].
    ///
    /// TODO(deribit-options-fee-wiring): no production caller supplies this yet — the seam is built
    /// and tested but `vike_tradehub_core::make_engine` does not thread an index-price feed into the paper
    /// Deribit book. Wiring the actual source (which index/mark feed, at what freshness) waits for the
    /// datahub lane work; until then the book REFUSES a Deribit USDC option order
    /// ([`unpriced_option_refusal`]) rather than charge it on the premium.
    underlying_source: Option<UnderlyingSource>,
    /// The resting orders, each named by its `OrderResting::qid` (`order_n`'s at its submit): the number the match
    /// reads. Its id is in `ids`.
    pending: Watched<Vec<OrderResting>>,
    /// The key of each resting order (its request's, under [`Self::sessions`]) by its `qid` (ascending: `qid`s are
    /// minted in order), what the book's events name it by, with the core's number of it when the core numbered it (a
    /// fill names its order by that number), and the core's clock when the book took it (its request's stamp), which
    /// keeps it out of a bar that closed before it (`hold_taken_after_close`; `i64::MIN` for an order no take holds: a
    /// restored one, one a pass put back). Here, never in the order: no record or snapshot carries it. An entry leaves
    /// with its order ([`Self::take_id`], [`Self::unrest`]).
    ids: Vec<(u64, OrderIdKey, Option<OrderCoreId>, i64)>,
    /// The keys (`qid`) this book has handed out, one per accepted order: the last.
    order_n: u64,
    /// The keys of the resting OTO exits the contingency book holds (`ContingencyBook::is_held` at their
    /// submit), so the match reads a number per order, not a name: refreshed from the resolver after each
    /// fill (`apply_contingency`), the one event that arms a held exit. Empty on every run without one.
    held: Vec<u64>,
    /// The two buffers a fill pass (`judge`) works in, EMPTY between passes: from the first order a pass takes out of
    /// the book, the orders behind it that rest on are pushed into `spare` and put back after it; the orders that fired
    /// go to `triggered`. Kept so that a pass allocates nothing once the book has held an order. When a book's one order
    /// fires, `spare`'s storage becomes the book's and the book's becomes `spare` (`judge`), so that order is not moved.
    spare: Vec<OrderResting>,
    triggered: Vec<(OrderResting, f64)>,
    /// OTO/OCO/OUO linkage (brackets, order lists, ladders), by the order's key — the shared
    /// [`vike_execution::ContingencyKeyBook`] resolver (ONE law for paper, the core and the backtest
    /// OrderBrokerSimulator). Entries exist ONLY for contingent legs, so plain orders are untouched
    /// (byte-identical r7 path). A held OTO exit awaits its parent fill; on a leg's fill its
    /// children arm, its OCO siblings cancel and its OUO siblings shrink in place. See
    /// `apply_contingency`.
    contingency: ContingencyKeyBook,
    /// Time-in-force deadlines, each under the order's `qid` (ascending: `qid`s are minted in order) with
    /// its id — present ONLY for orders submitted with an EXPIRING TIF (`Gtd`/`Day`). A `Gtc` order (the
    /// default everywhere) inserts nothing, so this stays empty, `expire_due` is a no-op and a fill or a
    /// cancel asks it nothing past one `is_empty` ⇒ the r7 gate and every existing caller are
    /// byte-identical. A fill finds its entry by the number (`qid`), never by the id's text. See
    /// [`OrderExpiry`].
    expiry: Watched<Vec<(u64, OrderIdKey, OrderExpiry)>, true>,
    /// The nearest deadline in `expiry` (`i64::MAX` when it holds none; `i64::MIN` while an unstamped `day` order
    /// waits for its first bar): `expire_due`'s one compare. Kept by every add (`keep_deadline`) and removal
    /// (`expiry::forget_deadline`) and by the sweep itself, never re-derived per bar.
    expiry_next: i64,
    /// Resting multi-leg combos, by the order's key (combo PR-3). EMPTY on every non-combo run — and
    /// the whole combo path is gated on it being non-empty, so the r7 gate, `leg_marks` and the
    /// single-symbol fill pass are byte-identical when combos are unused. See [`RestingCombo`].
    combos: Watched<Vec<(OrderIdKey, RestingCombo)>, true>,
    /// The table the keys are under: the engine's (`ExecutionClient::share_order_sessions`), a fresh one until it is
    /// shared (`vike_execution::execution_engine::new_order_sessions`). Every door names its order by key; the venue
    /// order id an answer carries is a key's text in it.
    sessions: Arc<OrderSessions>,
    /// Last observed bar per symbol — the per-leg mark source a combo prices its legs from.
    /// Recorded ONLY while a combo is resting (see `on_bar`), so a plain run allocates nothing —
    /// and DROPPED the moment the combo book empties (`drop_marks_if_idle`), so a combo submitted
    /// later can never price off a mark recorded during an earlier combo's life.
    ///
    /// A combo's legs are OTHER instruments than this book's own symbol (`key`), so the driver must feed
    /// this book symbol-tagged bars for every leg; `on_bar` never filters by symbol. A leg with no
    /// mark, or a mark older than [`Self::combo_mark_staleness_ms`] at trigger time, simply blocks
    /// the fill (all-or-none) — it never fills at a stale or guessed price.
    leg_marks: Watched<IndexMap<Symbol, LegMark>, true>,
    /// The unit of each combo leg's symbol a fill has read (`leg_inverse_unit`), kept once per symbol while the
    /// catalog admits it, as [`Self::own_facts`] keeps the book's own; dropped by a statement of a unit
    /// (`on_contract_value`). Empty on every run without a combo.
    leg_units: Vec<(Symbol, ContractValue)>,
    /// Freshness bound (ms) every leg's mark must satisfy at combo-TRIGGER time, mirroring the
    /// engine's `StrategyEngineConfig::max_price_staleness_ms` convention exactly (the shared
    /// [`vike_fills::staleness::is_stale`]: stale iff `pass_ts - mark.ts` STRICTLY exceeds the bound; a
    /// negative bound clamps to 0; a future-stamped mark is never stale).
    ///
    /// Default **0** — the strictest setting: every leg must have printed at the SAME ts as the
    /// triggering pass, so the net the trigger tests is one whose leg prices actually coexisted.
    /// Unlike the engine's knob this is NOT `Option` and has no off state, deliberately: "off"
    /// means a resting combo whose leg went dark keeps triggering off `A(t) + B(t−N)` — a net
    /// that never existed — and (with `leg_marks` retention) a later combo filling in full at
    /// arbitrarily old prices stamped with the current ts. A driver whose leg bar streams
    /// interleave across ts (e.g. per-leg feeds a few ms apart) widens this to its bar interval
    /// instead of turning the discipline off.
    pub combo_mark_staleness_ms: i64,
    /// The HALT sentinel this book consults at [`ExecutionClient::submit`], or `None` (the default
    /// on EVERY constructor) to consult none.
    ///
    /// ⚠ **Opt-in is the whole design, not caution.** This client wears two hats: it is the paper
    /// exchange a live DAEMON mounts (`vike_tradehub_core::make_engine`'s paper arms,
    /// `vike_tradehub_core::build_paper_strategy_core_with`), and it is the SIMULATION primitive
    /// `vike-simulator`'s `tests/r7_gate.rs` drives to prove backtest == paper bit-for-bit. Reading a
    /// process-wide sentinel unconditionally would make a backtest's fills depend on a file lying
    /// around in `<project>/settings/state/`, so a stray `HALT` on a dev box or a CI runner would
    /// silently change results and redden the equivalence gate for a reason no one would find. A
    /// MOUNT arms it; a simulation never does, and `None` is byte-identical to the behaviour before
    /// this field existed.
    ///
    /// See [`Self::with_halt_path`] for why a mount passes a resolved path rather than this crate
    /// resolving one itself.
    halt_path: Option<PathBuf>,
    /// The answers `poll_numbered` hands out: each event with the core's number of the order it names when the book
    /// knows it, and a typed answer where the book answers typed ([`Self::answering_typed`]). Pushed only through
    /// [`Self::emit`], [`Self::emit_numbered`] and [`Self::answer`].
    events: VecDeque<Polled>,
    /// Whether the book answers a numbered order's `Submitted` and `Accepted` typed ([`Self::answering_typed`]).
    typed: bool,
    /// The number of the order `submit_numbered` is submitting, while it does: every event the submit emits names that
    /// order, so [`Self::emit`] gives it the number. `None` outside a numbered submit.
    numbering: Option<OrderCoreId>,
    /// The order's interned symbol `submit_numbered` hands with it, while it submits: `submit` asks it whether the order
    /// is on the book's own symbol by handle (`key`), no text compared. `None` outside a numbered submit.
    submitting: Option<Symbol>,
    /// While `submit_born` submits (plan D's C2): `Some`, holding the last typed step the submit answered by return
    /// instead of queueing it ([`Self::answer`]), `None` before its first. `None` outside one, where every answer is
    /// queued.
    born: Option<Option<vike_model::LifecycleStep>>,
    /// What the other side of the market offered at the last bar this book saw: `(ask-or-close for
    /// a buy, bid-or-close for a sell)` — [`vike_fills::fill_model::post_only_reference`]. Read at
    /// `submit` ONLY by a post-only order (the one order whose fate depends on the price at
    /// arrival); `None` until the first bar, when a post-only order cannot be judged and rests.
    /// ⚠ Read through `Self::last_taker`, never here: after a KEPT bar (`kept`) this is `None` until a quote or an
    /// eager write takes its place, and the reference is that bar's, made where it is read.
    last_taker: Option<(f64, f64)>,
    /// The last bar of this book's own symbol ([`LastBar`]: its close and open per side and its window's start), one
    /// write a bar. `None` until the first such bar, when a trailing order is refused and nothing fills at a close or
    /// an open. ⚠ Read through `Self::last_bar`, never here: while a bar is KEPT (`kept`) it is that bar's, made where
    /// it is read, and this one is older.
    last_bar: Option<LastBar>,
    /// An idle book's last bar, its prices as they came ([`KeptBar`]: `on_bar_sides`' first branch): `None` before
    /// one, and once an eager write took its place (`settle_kept`).
    kept: Option<KeptBar>,
    /// The keys (`qid`) of resting POST-ONLY orders with a release, not judged yet: each is judged once,
    /// at the bar that releases it, against what the market offered as that bar arrived (`on_bar`).
    /// Empty on every run without one, so nothing else reads it.
    post_only_at_release: Watched<Vec<u64>, true>,
    /// The latest instant the core said bars had CLOSED at and wait for their live moment
    /// (`ExecutionClient::bars_closed`, the moments spec's §3.8), `i64::MIN` while it said none: every backtest and
    /// the r7 gate. An order submitted while it is set rests with a release no earlier than it (`submit`), so no
    /// bar that opened before it, whose path holds prices from before the order, judges it.
    closed_through: i64,
    /// The latest take of an order (the core's clock as `submit` took it, `ids`), `i64::MIN` before the first: an own
    /// bar that opened before it is the one bar asked whether an order was taken after it closed
    /// (`hold_taken_after_close`); a backtest's order is taken at its bar's close, the next bar's open, so no
    /// backtest bar is asked.
    taken_last: i64,
    /// Whether an order was taken INSIDE a bar's span, by the bars' own time: the core's clock is the bars', so a take
    /// after a bar's close means what it says. Until then no take holds an order (`hold_taken_after_close`): history
    /// replayed through a live core on the wall clock (the r7 gate) takes every order long after every bar closed.
    /// A combo's take teaches it as an order's does (`takes_after_close`, the one law of both).
    clock_agrees: bool,
    /// **What one unit of this book's OWN symbol is worth, as the engine stated it from the venue's facts**
    /// (`ExecutionClient::on_contract_value`, which only a paper engine's mounted admission sends, for the mounted
    /// symbol: the book's own), kept only when the symbol's NAME fixes no unit ([`paper_contract_value`] refuses
    /// it: an IG epic). `None` on every run that states none (every backtest, the r7 gate), so the book answers
    /// by the name alone, as it always did. A field, not a table: a book has one symbol, so a fill reads it with
    /// no lookup.
    stated_unit: Option<ContractValue>,
    /// The `OwnFacts` of the book's own symbol (`key`), once the catalog admits it (`Self::own_facts`); `None` before, while it is
    /// refused, and after a statement of a unit.
    own_facts: Option<OwnFacts>,
    /// The CURRENT quote of this book's symbol (`on_tick_quote_key`): `(bid, ask, timestamp)`, a side `None` when the
    /// last quote stated none (not a finite price above zero). `None` until the first, and on every run no
    /// quote reaches (every stored bar, the r7 gate).
    quote: Option<(Option<f64>, Option<f64>, i64)>,
    /// **Where a quote can move the resting book** (`client/reach.rs`): the prices each side's quote must reach before
    /// any resting order fires, triggers or changes, so the plain quote door (`quote_now`) skips the pass over the book
    /// for a quote that reaches none. Read again at the first quote after a change marked the idle word's
    /// `BUSY_REACH`; [`reach::QuoteReach::NONE`] on a new book, which rests nothing.
    reach: reach::QuoteReach,
    /// The quote reach is every price, always (`Self::judging_every_quote`, the equality proof's reference book):
    /// `false` on every constructor.
    every_quote: bool,
    /// **The idle word** (`client/watched.rs`'s law): `0` only when the idle bar's seven tests would hold
    /// (`Self::lists_idle`), so an idle own bar reads this one byte (`Self::keep_idle_bar`). Five bits:
    /// - `BUSY_QUOTED`, read through `Self::quoted`: a quote judged the book since its last own bar (decision 0285's
    ///   amendment of 2026-11-16): the quotes then ARE the clock, so that bar judges no order (its path holds prices
    ///   from before an order placed inside it), and a new order meets the standing quote at once (`submit`). Set by
    ///   `quote_now`, cleared by each own bar, so an order a strategy places on a bar waits for the next bar's first
    ///   quote, and a series no quote reaches fills on its bars exactly as before.
    /// - `BUSY_STALE`: a `Watched` state may hold something. Set at construction and by every `Watched::edit`,
    ///   cleared only by `Self::settle_idle`, which reads every state first.
    /// - `BUSY_REACH`: the quote reach (`reach`) must be read again. Set with `BUSY_STALE` by every `Watched::edit`,
    ///   cleared by that read and by `Self::settle_idle`, so it never makes the word non-zero on its own.
    /// - `BUSY_KIND_LISTS`: `expiry`, `combos`, `leg_marks` or `post_only_at_release` may hold something. Set with
    ///   `BUSY_STALE` by every `Watched::edit` of one of them (an inserter's door; a removal goes by
    ///   `Watched::edit_held`, which marks no empty list), cleared by the bar that finds all four empty
    ///   (`Self::on_bar_with_kind_lists`) and by `Self::settle_idle`; while it is clear a bar asks none of the four
    ///   (`Self::on_bar_eager`, `Self::lists_idle`).
    /// - `BUSY_KIND_RESTING`: an order that is neither a market nor a limit may rest in `pending`. Set where one
    ///   rests (`Self::submit_as`, `Self::rest_journaled`), cleared by the bar that leaves `pending` empty
    ///   (`Self::on_bar_eager`, `Self::on_bar_with_kind_lists`) and by `Self::settle_idle`; while it is clear the
    ///   bar's pass asks no resting order the kind tests (`Self::judge_order`), and while it alone is set the bar
    ///   runs the list-free body with them, in line.
    /// - `BUSY_TERMS`: the book holds a term its bars and quotes work by (`Self::terms_mut`), never cleared; while it
    ///   is set the book never idles and its bars take the terms body (`Self::on_bar_eager`). The facts of the book's
    ///   money alone (`Self::terms_facts_mut`) leave it clear.
    busy: u8,
    /// **The quote's one test** (F0): `true` while the book may hold a timed order (`expiry`) or holds an opt-in
    /// term its quotes work by (`BUSY_TERMS`), so `quote_now` reads this byte where its body read `expiry` before and a
    /// plain book pays nothing per quote for the terms. Set by every push to `expiry` and by `Self::terms_mut`;
    /// cleared only by `quote_now`'s cold door once it found neither, so it may say "cold" of a plain book, never
    /// "plain" of one holding either.
    quote_cold: bool,
    /// `true` while the core drains a `fill = "close"` strategy's bar orders (`hold_for_close`): `submit`
    /// then leaves a new order for `fill_at_close` instead of meeting it at the standing quote.
    held_for_close: bool,
    /// The trigger orders (`qid`s) placed while `held_for_close`: the next `fill_at_close` leaves them resting, as
    /// the core judges its arm from the next price (R22). Empty on every book no such order reaches.
    close_waits: Vec<u64>,
    /// The fixed price amount every fill no limit bounds moves against the trader, after `slippage`
    /// (`vike_fills::broker_sim::adverse_fill_amount`: a slippage table's `ticks` model, through
    /// [`Self::with_slippage_terms`]). `0.0` on every constructor, which returns the price untouched.
    slippage_amount: f64,
    /// The opt-in terms a mount hands the book ([`Self::with_slippage_terms`]'s impact model,
    /// [`Self::with_volume_limit`]'s cap), behind ONE pointer: `None` on every constructor, so a plain book carries
    /// 8 bytes for them and reads this one pointer a fill (`emit_fill`'s impact, `judge`'s cap), keeps no bar, and
    /// fills as it always did, byte for byte. A bar and a quote ask the idle word's `BUSY_TERMS` instead, so the facts
    /// of the book's money alone (a converted symbol's quote) cost a bar nothing. Boxed so the hot struct did not grow
    /// for the cap (F0; `client/tests/volume_cap.rs`'s size check).
    terms: Watched<Option<Box<PaperTerms>>>,
    /// signed position tracked locally (resolve_intrabar_fills needs it for brackets)
    position: f64,
    /// The size grid the engine holds [`Self::position`] on (`ExecutionClient::on_lot`), `0.0` until it states one:
    /// each fill's sum is put on it as the account's is (`vike_model::position_on_lot`).
    lot: f64,
    /// Whether a reduce-only order may rest: set by its `submit`, cleared by R33b's sweep (`judge.rs`'s
    /// `end_reduce_only_exits`) when it leaves none. Every fill pass of such a book takes `judge_reduce_only`.
    reduce_only_rests: bool,
    /// `reduce_only_rests` as the count `judge` compares a pass's fired orders with, where it compared with 1 before
    /// R33: 1, or 0 while a reduce-only order may rest, so a pass of one order on such a book leaves the plain path
    /// too. Its own field so that compare reads it in place and a book that holds no reduce-only order pays nothing a
    /// pass (F0).
    lone_pass_max: usize,
    fill_n: u64,
    /// every fill in emit order — the r7 gate's comparison stream (shared: the
    /// client moves into the core thread; the test keeps a clone)
    pub fills: Arc<Mutex<Vec<Fill>>>,
    /// Whether [`Self::fills`] is kept: on, unless a history driver that never reads it turns it off
    /// ([`Self::without_fill_capture`]).
    capture_fills: bool,
}

impl ExecutionClientPaper {
    pub fn new(
        venue: vike_model::Venue,
        symbol: &str,
        slippage: f64,
        maker_commission: f64,
        taker_commission: f64,
    ) -> Self {
        ExecutionClientPaper {
            venue,
            slippage,
            maker_commission,
            taker_commission,
            multiplier: 1.0,
            key: vike_model::InstrumentKey::new(venue, symbol),
            commission_schedule: None,
            underlying_source: None,
            pending: Watched::empty(),
            ids: Vec::new(),
            order_n: 0,
            held: Vec::new(),
            spare: Vec::new(),
            triggered: Vec::new(),
            contingency: ContingencyKeyBook::default(),
            expiry: Watched::empty(),
            expiry_next: i64::MAX,
            combos: Watched::empty(),
            // a fresh table until the engine's is shared; a test build's is the test table, so a test's `key("x")` and
            // the book's render agree
            sessions: <OrderSessions as vike_model::orders::client_id::OrderSessionsNew>::new_order_sessions(),
            leg_marks: Watched::empty(),
            leg_units: Vec::new(),
            combo_mark_staleness_ms: 0,
            halt_path: None,
            events: VecDeque::new(),
            typed: false,
            numbering: None,
            submitting: None,
            born: None,
            last_taker: None,
            last_bar: None,
            kept: None,
            post_only_at_release: Watched::empty(),
            closed_through: i64::MIN,
            taken_last: i64::MIN,
            clock_agrees: false,
            stated_unit: None,
            own_facts: None,
            quote: None,
            reach: reach::QuoteReach::NONE,
            every_quote: false,
            busy: BUSY_STALE,
            quote_cold: false,
            held_for_close: false,
            close_waits: Vec::new(),
            slippage_amount: 0.0,
            terms: Watched::empty(),
            position: 0.0,
            lot: 0.0,
            reduce_only_rests: false,
            lone_pass_max: 1,
            fill_n: 0,
            fills: Arc::new(Mutex::new(Vec::new())),
            capture_fills: true,
        }
    }

    /// **A book that keeps no [`Self::fills`]**: for a history driver that never reads them (a history core's
    /// strategy hears its fills from the engine), so a run pays no lock, no row and no growing list per fill. Every
    /// fill, event and number is the same; only the capture is gone.
    #[must_use]
    pub fn without_fill_capture(mut self) -> Self {
        self.capture_fills = false;
        self
    }

    /// **A book whose quote reach is every price** (`client/reach.rs`): it judges the whole book on every two-sided
    /// quote, as every book did before the reach. The equality proof's reference: `crates/vike-paper/tests/quote_reach.rs`
    /// holds a book with the reach to it, event for event and state for state ([`Self::pass_state`]). No mount builds
    /// one.
    #[doc(hidden)]
    #[must_use]
    pub fn judging_every_quote(mut self) -> Self {
        self.every_quote = true;
        self.busy |= BUSY_STALE | BUSY_REACH;
        self
    }

    /// **Every state a fill pass may change, in words**, for the equality proof (`crates/vike-paper/tests/quote_reach.rs`)
    /// beside the events and the fills: the resting orders and their ids, the held exits and post-only orders, the
    /// position, the quote and the two references, the deadlines, the counters, and the idle word but its reach bit.
    /// No mount reads it.
    #[doc(hidden)]
    #[must_use]
    pub fn pass_state(&self) -> String {
        let book =
            (&*self.pending, &self.ids, &self.held, &*self.post_only_at_release, &*self.expiry);
        let market = (self.position, self.quote, self.last_taker(), self.last_bar(), self.kept);
        let counters = (self.order_n, self.fill_n, &self.close_waits, self.closed_through);
        let words =
            (self.reduce_only_rests, self.lone_pass_max, self.quote_cold, self.busy & !BUSY_REACH);
        format!("{book:?} {market:?} {counters:?} {words:?}")
    }

    /// Construct a paper book that computes commission from a per-venue [`CommissionSchedule`] instead of
    /// the flat `maker_commission`/`taker_commission` rates (commission model 2/5). `slippage` stays a SEPARATE cost
    /// (never folded into the commission model). Used by `vike_tradehub_core::make_engine` with
    /// `vike_venues::commission_schedule_for(venue)`; the r7 gate and unit tests keep using [`Self::new`]
    /// (the byte-identical flat-rate path).
    pub fn with_commission_schedule(
        venue: vike_model::Venue,
        symbol: &str,
        slippage: f64,
        commission_schedule: CommissionSchedule,
    ) -> Self {
        let mut c = Self::new(venue, symbol, slippage, 0.0, 0.0);
        c.commission_schedule = Some(commission_schedule);
        c
    }

    /// Thread an underlying/index-price source into this book so a Deribit-options
    /// [`CommissionSchedule::PercentOfUnderlying`] fill books the ACCURATE
    /// `min(0.03% × underlying, 12.5% × premium)` commission (commission model follow-up 2). Mirrors
    /// `vike_simulator::StrategyEngineConfig::properties`' `(venue, symbol, ts) -> Option<_>` seam.
    ///
    /// **This is a deliberate BEHAVIOR CHANGE, gated entirely on the presence of the source**: a
    /// `PercentOfUnderlying` fill whose `(venue, symbol, ts)` the source prices is charged
    /// ~20x more than the premium-only approximation (0.03%-of-UNDERLYING vs 0.03%-of-premium). With
    /// NO source (every constructor above), or when the source returns `None` at submit, an order on
    /// such an option is refused ([`unpriced_option_refusal`]); every other commission shape and symbol is
    /// byte-identical to before. See [`Self::commission_for`].
    pub fn with_underlying_source(mut self, source: UnderlyingSource) -> Self {
        self.underlying_source = Some(source);
        self
    }

    /// Price this book's fills by a slippage table (the slippage its strategy states, decision 0327), as a
    /// backtest prices a strategy's slippage: `terms` is
    /// `vike_fills::market_impact::slippage_terms`' answer, the ONE resolution both read. Its
    /// `fraction` replaces the constructor's `slippage`, its `amount` is the `ticks` model's fixed price
    /// move (every fill no limit bounds), and its `impact` arms the market-impact model on taker fills,
    /// measured over the last `window` bars of the fill's symbol that closed before it (`client/slippage.rs`).
    ///
    /// OPT-IN: a book never handed terms keeps no bar and fills as it always did. Terms of no table
    /// (`slippage_terms(None)`) are no slippage at all, `0.0`, which is NOT the paper mount's default
    /// flat figure: a mount hands terms only for a table it was given.
    pub fn with_slippage_terms(
        mut self,
        terms: vike_fills::market_impact::ProfileEngineSlippageTerms,
    ) -> Self {
        self.slippage = terms.fraction;
        self.slippage_amount = terms.amount;
        match terms.impact {
            Some((model, window)) => {
                self.terms_mut().impact = Some(PaperImpact::new(model, window))
            }
            None => {
                if let Some(held) = self.terms.edit(&mut self.busy).as_mut() {
                    held.impact = None;
                }
            }
        }
        self
    }

    /// Cap this book's fills by the volume they meet (the daemon run part's `exchange.volume_limit`, a share in
    /// (0, 1]), as a backtest's `exchange.volume_limit` caps the simulator's, by the one law
    /// (`vike_fills::fill_resolution::volume_cap`): a fill judged on a BAR takes at most `limit` of that bar's traded
    /// volume, and a fill at a bar's close (`fill_at_close`) of that bar's. A QUOTE states no traded volume, so a fill
    /// on one is never cut. What the cap cuts off goes by `vike_fills::fill_resolution::volume_cap_rest`: an
    /// all-or-none order rests whole, a market-to-limit rests its rest as the `Limit` at its fill's price, and every
    /// other kind's rest ends `OrderCanceled` in `VOLUME_CAP_REASON`'s words, never silently.
    ///
    /// OPT-IN: a book never given one fills whole, byte for byte. An inverse order on bars that count the settle coin
    /// (deribit's) is compared in the coin it is worth at the fill price, the simulator's `coin_volume` conversion and
    /// `client/slippage.rs`'s impact charge's one rule (`coin_counted`).
    pub fn with_volume_limit(mut self, limit: f64) -> Self {
        self.terms_mut().volume_limit = Some(limit);
        self
    }

    /// Walk each bar along its path, as the simulator's in-bar rule `vike_model::InBarRules::path_walk` does (the
    /// daemon run part's `exchange.in_bar.path_walk`, decision 0327): the resting book is judged on the bar's four
    /// stretches in turn (`vike_fills::bar_walk::walk_of`: the open, the nearer extreme, the farther extreme, the
    /// close), each stamped with the bar and carrying its volume, so the orders fill in the order the path reaches
    /// them and not by the one bar's adverse-first resolution (`client/in_bar.rs`'s module doc has the law and its
    /// residual). OPT-IN: a book never given it judges each bar whole, byte for byte.
    pub fn with_path_walk(mut self) -> Self {
        self.terms_mut().path_walk = true;
        self
    }

    /// Order the book the bars meet by the simulator's in-bar rules beyond the walk (decision 0327), each by the one
    /// law of `vike_fills::in_bar`: `price_order` with `ties_in_placement_order`, `queue_order`, `committed_stops` and
    /// `trail_from_fill` of `rules` (`client/in_bar.rs`'s module doc has the laws and their residuals). A book given
    /// one asks the core for the facts they read (`ExecutionClient::wants_in_bar_facts`). The walk is
    /// [`Self::with_path_walk`]'s, and the close (`fill_at_close`) and the reduce-only law at the fill
    /// (`reduce_only_at_fill`) are the core's, so `rules` stating none of the four hands the book nothing. OPT-IN: a
    /// book never given one is byte for byte the book it was.
    pub fn with_in_bar(mut self, rules: vike_model::InBarRules) -> Self {
        if rules.price_order || rules.queue_order || rules.committed_stops || rules.trail_from_fill
        {
            self.terms_mut().in_bar = Some(in_bar::InBarBook::new(rules));
        }
        self
    }

    /// Delay what the strategy sends on the QUOTE clock, and what it hears of a fill made there, by `model`: the
    /// simulator's tick-lane latency (`vike_fills::latency::LatencyGate`, its one in-flight queue;
    /// `client/latency.rs`'s module doc). `None` (both `[exchange]` latencies 0) adds nothing: the book is byte for
    /// byte the one built without it. The bar clock never consults it, as the simulator's bar lane does not.
    pub fn with_latency_model(
        mut self,
        model: Option<vike_fills::latency::LatencyModelKind>,
    ) -> Self {
        if let Some(model) = model {
            self.terms_mut().latency = Some(Box::new(latency::PaperLatency::new(&model)));
        }
        self
    }

    /// Hold a market, market-on-close or market-to-limit order while this book's last fresh print is older than
    /// `bound_ms` (`vike_fills::staleness`, the simulator's `StrategyEngineConfig::max_price_staleness_ms`;
    /// `client/stale.rs`). `None` adds nothing: the book is byte for byte the one built without it.
    pub fn with_price_staleness(mut self, bound_ms: Option<i64>) -> Self {
        if let Some(bound) = bound_ms {
            self.terms_mut().stale = Some(stale::StaleWait::new(bound));
        }
        self
    }

    /// Fill a plain limit by the MAKER LAW (`[exchange] quotes.maker`, the simulator's
    /// `StrategyEngineConfig::quotes_maker`; `client/maker.rs`): whole at the touch, outside the volume cap, in
    /// book order. `false` adds nothing: the book is byte for byte the one built without it.
    pub fn with_maker_law(mut self, maker: bool) -> Self {
        if maker {
            self.terms_mut().maker = Some(maker::MakerLaw::default());
        }
        self
    }

    /// **Tell the book the currency its account's money is in** (decision 0243 item 5; `vike-tradehub-core`'s
    /// `paper_engine`, for an account whose row states it). A book told nothing is the one dollar ledger it always
    /// was. A book told `currency` accepts its OWN symbol when the symbol is that currency's own-mark pair
    /// ([`own_mark_quote`]: `USDJPY` for `USD`), and states each fill's `commission_asset` as that quote (unless
    /// told its commission is the account's money, [`Self::with_commission_in_account_currency`]): the
    /// ENGINE books the fill and its commission through the pair's rate (the mount declares the quote,
    /// `Engine::declare_mount_quote_currency`), the book prices nothing in the account's money. Every other symbol
    /// [`foreign_quote_refusal`] refuses stays refused: a cross (`EURJPY`), a symbol whose name is no pair of the
    /// two codes (an IG epic), an unknown or minor-unit quote, and any symbol that is not the book's own.
    ///
    /// How often: once, at the mount. A fact of the book's money (`terms_facts_mut`): its submits and fills read it,
    /// its bars and quotes keep the plain doors, and a book told nothing pays nothing for it.
    #[must_use]
    pub fn with_account_currency(mut self, currency: vike_model::Asset) -> Self {
        self.terms_facts_mut().account_currency = Some(currency);
        self
    }

    /// **Tell the book the MONEY AMOUNT of its commission is `account`'s, the account's currency**: the ONE door,
    /// for an amount the run states (`per_order`, `per_contract`: the mount asks
    /// `vike_model::Commission::is_in_account_currency` of the costs it charges) and for a venue table row that
    /// names its amount's currency (`vike_venues::commission_currency_for_row`, the owner's word of 2026-12-27).
    /// Where the book states a commission currency at all (an own-mark pair, [`Self::with_account_currency`]; a
    /// converted symbol, [`Self::with_converted_quote`]; told in either order):
    ///
    /// - a schedule that is a bare amount: its fills state `account`, so the engine books the fill law's number as
    ///   stated and no rate touches it;
    /// - a schedule with a rate beside the amount (ibkr's FX row, 0.2 bps and never below 2.00): its fills keep
    ///   stating the quote, and the engine's rate writes the amount in quote money where it changes
    ///   (`ExecutionClient::on_quote_rate`, `vike_model::CommissionSchedule::in_quote`), so the fill law still reads
    ///   one schedule and the engine books its answer times the rate: the minimum lands on the stated amount.
    ///
    /// Told this alone, a book is what it was: it states a currency only where it already stated one, and accepts
    /// no symbol it refused.
    ///
    /// How often: once, at the book's build. A fact of the book's money (`terms_facts_mut`): its bars and quotes keep
    /// the plain doors.
    #[must_use]
    pub fn with_commission_in_account_currency(mut self, account: vike_model::Asset) -> Self {
        let stated = self
            .commission_schedule
            .filter(|s| !vike_model::Commission::Schedule(*s).is_in_account_currency());
        let terms = self.terms_facts_mut();
        terms.commission_in_account_currency = Some(account);
        terms.commission_stated = stated;
        self
    }

    /// **Tell the book its OWN symbol is booked through a conversion rate into `quote`'s units** (decision 0243 phase
    /// 3, a run on the core: `vike-backtest`'s core route, for each slot a conversion series books). The book accepts
    /// its own symbol whatever [`foreign_quote_refusal`] says of it (a cross, `BTCJPY`, as well as an own-mark pair),
    /// and states each fill's `commission_asset` as `quote` (unless told its commission is the account's money,
    /// [`Self::with_commission_in_account_currency`]): the ENGINE books the fill and its commission through the
    /// rate its history core admits (`Engine::admit_quote_rate`), the book prices nothing in the account's money. Every
    /// other symbol stays as [`foreign_quote_refusal`] answers it.
    ///
    /// How often: once, at the book's build. A fact of the book's money (`terms_facts_mut`): its fills state it, its
    /// bars and quotes keep the plain doors (a run's ordinary bar is the plain book's, idle one included), and a book
    /// told nothing pays nothing for it.
    #[must_use]
    pub fn with_converted_quote(mut self, quote: vike_model::Asset) -> Self {
        self.terms_facts_mut().commission_asset = Some(quote);
        self
    }

    /// The book's opt-in terms, made on the first builder that sets one: a term its bars and quotes work by, so from
    /// now on they take the terms' cold doors (`BUSY_TERMS`, `quote_cold`).
    fn terms_mut(&mut self) -> &mut PaperTerms {
        self.quote_cold = true;
        self.busy |= BUSY_TERMS;
        self.terms_facts_mut()
    }

    /// The book's opt-in terms for a FACT of its money alone (the account's currency, the currency its fills state
    /// their commission in): read at a submit and a fill, never on a bar or a quote, so the book keeps the plain doors
    /// ([`Self::terms_mut`] is every other term's). How often: once per builder, at the book's build.
    fn terms_facts_mut(&mut self) -> &mut PaperTerms {
        self.terms.edit(&mut self.busy).get_or_insert_with(Box::default)
    }

    /// Arm the operator HALT kill switch on this book: while `path` EXISTS (or cannot be checked), a
    /// submit that opens or adds risk is refused with a terminal `OrderRejected`
    /// ([`vike_execution::halt::HALT_REJECT_REASON`]), and a `reduce_only` submit still passes
    /// ([`vike_risk::trading_status_admits`] at [`vike_execution::halt::halt_file_status`] with
    /// no position — the same predicate the venue adapters use, so paper
    /// and live cannot disagree about what a halt lets out).
    ///
    /// **Only a MOUNT calls this**, and that is the point. A paper daemon is where an operator
    /// REHEARSES the kill switch, and before this existed `touch <project>/settings/state/HALT` on a paper mount
    /// did nothing at all, silently — the switch appeared armed and was not. A switch that works on
    /// some mounts and not others is worse than one that works nowhere, because the operator cannot
    /// tell which they have. `vike-backtest` and the r7 gate never call this, so the equivalence law
    /// is untouched (see [`Self::halt_path`]'s field doc).
    ///
    /// ⚠ It takes a RESOLVED path instead of resolving one here, for two reasons. This
    /// workspace's standing rule is that libraries take configuration as parameters and only
    /// binaries read the environment (`crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s `LIBRARY_PIN`
    /// ratchets that down and would refuse a new library read); and the resolution is not a plain
    /// variable lookup but a precedence (the declared project, else the exe directory) with an
    /// armability probe and a once-per-process report, which lives — deliberately, once — in
    /// `crates/vike-boot/src/halt.rs`'s `halt_path_from_env`. The mount, which owns that module,
    /// passes its answer in, so both mounts and every venue adapter consult ONE path.
    pub fn with_halt_path(mut self, path: PathBuf) -> Self {
        self.halt_path = Some(path);
        self
    }

    /// The book's own symbol, interned once at construction (`key`).
    pub fn symbol(&self) -> Symbol {
        self.key.symbol
    }

    /// **How many fills this book has made**: the counter its fills' trade ids are numbered by (`fill_n`), one more
    /// for every fill, each one the [`Self::fills`] capture keeps when it is on, and moved past a restored order's
    /// journaled fills (`rest_restored`). So it moves whenever the capture grows: a reader holding the capture's
    /// handle locks it only when this moved since its last look. A read of one field, no lock.
    ///
    /// How often: once per step of a run on the core, per slot (`vike-backtest`'s step sampler).
    #[inline]
    pub fn fills_made(&self) -> u64 {
        self.fill_n
    }

    /// Whether an event waits for `poll_events` (`ExecutionClientPaperMulti` lists the books that hold one).
    #[inline]
    pub(crate) fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    /// Queue `event` for `poll_events`, with the number of the order a numbered submit is submitting
    /// ([`Self::numbering`]).
    fn emit(&mut self, event: Event) {
        self.events.push_back(Polled::Event(event, self.numbering));
    }

    /// Queue `event`, which names the order numbered `order` (`None`: a number the book does not know).
    fn emit_numbered(&mut self, event: Event, order: Option<OrderCoreId>) {
        self.events.push_back(Polled::Event(event, order));
    }

    /// Queue the step `kind` of the order `request` submits: typed when the book answers typed and the core numbered
    /// the order ([`Self::numbering`]), else the `Event` (`event`, built only then) that says it. A typed step of a
    /// submit answered by return (`submit_born`, [`Self::born`]) is handed back instead of queued.
    fn answer(
        &mut self,
        kind: BookEventKind,
        request: &OrderRequest,
        event: impl FnOnce() -> Event,
    ) {
        match self.numbering.filter(|_| self.typed) {
            Some(order) => match self.born.as_mut() {
                Some(last) => *last = Some(kind.step()),
                None => {
                    self.events.push_back(Polled::Book(BookEvent {
                        order,
                        at: request.timestamp,
                        kind,
                    }));
                }
            },
            None => {
                let event = event();
                self.emit(event);
            }
        }
    }

    /// **A book that answers typed** (decision 0310): a numbered order's `Submitted` and `Accepted`, and a resting
    /// numbered order's fill (`emit_fill`: its bare fill and wrap as one), are queued as `vike_execution::BookEvent`s, no
    /// text in them, for a core that drains the book through `ExecutionClient::poll_numbered` (the core folds them,
    /// `Engine::fold_book`, and writes their `Event`s where bytes are needed, `Engine::book_event_as_events`). Every
    /// other answer (a combo's fills among them), and every answer to an order no core numbered,
    /// is the `Event` it was. Off on every constructor: a book read by `ExecutionClient::poll_events` (its own tests,
    /// any reader of its events) keeps answering in events.
    #[must_use]
    pub fn answering_typed(mut self) -> Self {
        self.typed = true;
        self
    }

    /// The id of the order `qid`, which is resting or in a fill pass's hands (so it has one).
    fn id_of(&self, qid: u64) -> OrderIdKey {
        let id = id_in(&self.ids, qid);
        debug_assert!(id.is_some(), "the order {qid} has no id");
        id.unwrap_or(OrderIdKey::EMPTY)
    }

    /// The id of the order `qid` and the core's number of it, as the order leaves the book: its entry goes with it.
    fn take_id(&mut self, qid: u64) -> (OrderIdKey, Option<OrderCoreId>) {
        match self.ids.binary_search_by_key(&qid, |e| e.0) {
            Ok(at) => {
                let (_, id, number, _) = self.ids.remove(at);
                (id, number)
            }
            Err(_) => {
                debug_assert!(false, "the order {qid} has no id");
                (OrderIdKey::EMPTY, None)
            }
        }
    }

    /// `order` rests again under `id` (numbered `number`), after a fill pass took its id ([`Self::take_id`]): it took
    /// part in that pass, or lands from the latency gate on the quote clock, so no take holds it from here on.
    fn rest_again(&mut self, order: OrderResting, id: OrderIdKey, number: Option<OrderCoreId>) {
        let at = self.ids.partition_point(|e| e.0 < order.qid);
        self.ids.insert(at, (order.qid, id, number, i64::MIN));
        self.pending.edit(&mut self.busy).push(order);
    }

    /// The first resting order keyed `order`, in the book's order.
    fn resting(&self, order: OrderIdKey) -> Option<&OrderResting> {
        let ids = &self.ids;
        self.pending.iter().find(|o| id_in(ids, o.qid) == Some(order))
    }

    /// [`Self::resting`], to change it in place.
    fn resting_mut(&mut self, order: OrderIdKey) -> Option<&mut OrderResting> {
        let ids = &self.ids;
        self.pending.edit(&mut self.busy).iter_mut().find(|o| id_in(ids, o.qid) == Some(order))
    }

    /// Whether an order the core numbered `order` rests in this book under that number (the multi-symbol book finds
    /// the book of a numbered order by it, `crate::ExecutionClientPaperMulti`).
    pub(crate) fn rests_numbered(&self, order: OrderCoreId) -> bool {
        self.ids.iter().any(|e| e.2 == Some(order))
    }

    /// The core's number of the resting order `qid`, `None` for one it did not number.
    fn number_of(&self, qid: u64) -> Option<OrderCoreId> {
        let at = self.ids.binary_search_by_key(&qid, |e| e.0).ok()?;
        self.ids[at].2
    }

    /// Take every resting order keyed `order` out of the book, with its id and its deadline (found by the order's
    /// number): `Some` when one rested, with the core's number of the first.
    fn unrest(&mut self, order: OrderIdKey) -> Option<Option<OrderCoreId>> {
        // the commission the orders it takes out kept (`client/commissions.rs`'s `forget_commission_named`), out of the retain
        self.forget_commission_named(order);
        let mut rested_as = None;
        let pending = self.pending.edit(&mut self.busy);
        // only a book that holds a deadline has one to forget (`Watched::edit_held`: a cancel marks no kind list)
        let mut deadlines = self.expiry.edit_held(&mut self.busy);
        let next = &mut self.expiry_next;
        self.ids.retain(|(qid, id, number, _)| {
            *id != order || {
                let at = pending.iter().position(|o| o.qid == *qid);
                let rested = at.map(|i| pending.remove(i)).is_some();
                if rested {
                    rested_as.get_or_insert(*number);
                    if let Some(deadlines) = &mut deadlines {
                        expiry::forget_deadline(deadlines, next, *qid);
                    }
                }
                !rested
            }
        });
        rested_as
    }

    /// [`Self::unrest`] of the resting order the core numbered `order`, by the number: whether it rested. One order has
    /// one number, so it takes out what [`Self::unrest`] takes out by its name.
    fn unrest_numbered(&mut self, order: OrderCoreId) -> Option<OrderIdKey> {
        let &(qid, key, _, _) = self.ids.iter().find(|e| e.2 == Some(order))?;
        self.unrest_key(qid).map(|_| key)
    }

    /// [`Self::unrest`] of the resting order keyed `qid`, by the key: `Some` when it rested, with the core's number of
    /// it. One order has one key and one name, so it takes out what [`Self::unrest`] takes out by its name.
    fn unrest_key(&mut self, qid: u64) -> Option<Option<OrderCoreId>> {
        let at = self.ids.binary_search_by_key(&qid, |e| e.0).ok()?;
        let resting = self.pending.iter().position(|o| o.qid == qid)?;
        self.pending.edit(&mut self.busy).remove(resting);
        let (_, _, number, _) = self.ids.remove(at);
        if !self.expiry.is_empty() {
            expiry::forget_deadline(self.expiry.edit(&mut self.busy), &mut self.expiry_next, qid);
        }
        self.forget_commission(qid);
        Some(number)
    }

    /// The sentinel this book was armed with, or `None` when it is a simulation.
    ///
    /// Exists so a MOUNT SEAM can be gated on having armed one, on the CONSTRUCTED book: "every
    /// mount arms the kill switch" is otherwise a property held only by each call site remembering
    /// to — which is exactly how the paper mount came to observe no HALT file at all — and reading
    /// the source text cannot tell an armed construction from an unarmed one.
    ///
    /// ⚠ **A per-seam assertion is not a gate over the SET of seams, and this doc used to claim it
    /// was.** It said `vike_tradehub_core::paper_client` and `vike_run::paper_client_for` "each assert on
    /// this, so adding a third mount seam that forgets would fail" — while
    /// `crates/vike-tradehub-core/src/xemm/paper.rs`'s `build_paper_xemm_core` was ALREADY that third seam, unarmed.
    /// An assertion inside seam A is evidence about A. Nothing was looking at the set, so nothing
    /// could fail. The two halves now in place:
    ///
    /// - **the roster gate** — `crates/vike-ops/tests/architecture/paper_mount_arming_gate.rs` walks every
    ///   crate's `src/` for calls to this client's constructors and fails on a file it does not
    ///   classify as MOUNT (must arm) or SIMULATION (must not). A FOURTH seam reddens there before
    ///   anyone has to notice it is a mount;
    /// - **the per-seam assertions**, which answer the question the roster gate cannot — is THIS
    ///   book armed: `vike_tradehub_core`'s `the_paper_fallback_every_venue_arm_uses_is_halt_armed`,
    ///   `vike_tradehub_core`'s `the_paper_maker_mount_is_halt_armed_on_both_commission_paths` and
    ///   `the_xemm_paper_mount_arms_both_books`.
    pub fn halt_path(&self) -> Option<&Path> {
        self.halt_path.as_deref()
    }

    /// True when this book has an armed sentinel and it is ENGAGED now ⇒ new order placement must be
    /// refused. The answer is `vike_execution::halt::sentinel_engaged`'s, the one rule every enforcing
    /// client asks, so a sentinel that cannot be CHECKED counts as engaged here too (never `exists()`,
    /// which reads a permission or I/O error as "no file"). `None` (every non-mount caller)
    /// short-circuits without touching the filesystem, which is what keeps a backtest allocation- and
    /// syscall-free on this path, and without that function's "not wired" line: a simulation is not a
    /// mount that forgot its path.
    fn halt_engaged(&self) -> bool {
        self.halt_path.as_deref().is_some_and(|p| vike_execution::halt::sentinel_engaged(Some(p)))
    }
}

#[cfg(test)]
mod tests;
