//! **The paper book's own refusals** (decision 0319; the errors plan's PR E): [`RefusalPaperOrder`], each literal the
//! words its `format!` wrote, so an event's `error` is the refusal's `checked_error()`, whose words are its `Display`
//! byte for byte ([`refusal_error`]); the event carries no words of its own. A refusal a shared rule makes
//! (`vike_model::RefusalOrderTerms`) is that rule's value, never a variant here; an ordinary cancel (OCO, OUO, a parent
//! ended, the user's) is no refusal: its `CancelCause` says it.
//!
//! **Every param is typed** (the owner's «yes» to the strings audit's P10, 2026-12-13): a symbol, a venue, an asset, a
//! price, never words a check built. The five variants that carried such words (`Unpriced`, `TermsUnheld`,
//! `NoQuoteSide`, `PostOnlyCross`, `PostOnlyCrossAtRelease`, each `{ why: String }`) are RETIRED: nothing builds one,
//! and each keeps its id and its `{why}` template only so an error an older build journaled or sent (that id and one
//! text param) still renders its words (`vike-errors-table` is generated from these declarations). Their typed
//! successors took NEW ids: a new id's params are new, and an old record's one text param read under a typed id's
//! template would render nothing. Each successor renders the sentence its check's `format!` wrote, byte for byte
//! (`refusals_tests.rs`).

use vike_marketdata::Symbol;
use vike_model::{Asset, ComboError, OrderClientId, OrderType, TimeInForce, Venue};

vike_errors::error_enum! {
    /// An order or a modify this paper book refuses in its own words (the module doc). Each `outcome` is what the
    /// `RefusalOrderId` set beside it said: `order.venue_refused` on an order, `order.venue_capability` on a modify.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalPaperOrder with ids RefusalPaperOrderId {
        /// An order with no size to fill: not a finite quantity above zero.
        QtyNotFinite { qty: f64 } => "paper.order.qty_not_finite":
            "the quantity {qty} is not a finite number above zero",
        /// A combo carrying contingency links, which this book would record and never enforce.
        ComboNoContingency => "paper.order.combo_no_contingency":
            "combo orders do not support contingency links (OTO/OCO)",
        /// A combo with a release: the combo book holds no order back.
        ComboRelease => "paper.order.combo_release":
            "a combo order with a release: the paper combo book holds no order back, refused, nothing rests",
        /// A combo the shared combo rule refuses for this book (`vike_model::OrderCombo::book_refusal`).
        ComboRefused { refusal: ComboError } => "paper.order.combo_refused": "{refusal}: refused, nothing rests",
        /// An order on a symbol no book of the multi-symbol router holds.
        NoBook { symbol: Symbol } => "paper.order.no_book": "no paper book for symbol {symbol}",
        /// A pegged order: the node emulates one, so a peg never reaches this book.
        Pegged => "paper.order.pegged":
            "a paper book holds no pegged order (the venue keeps one priced off its book); the node emulates it, so \
             a peg never reaches this book: order refused",
        /// A trailing kind with no activation, before this book has seen a price to trail from.
        TrailingNoPrice { kind: OrderType } => "paper.order.trailing_no_price":
            "a {kind} order trails from the last price, and this paper book has seen no price yet: refused, nothing \
             rests",
        /// An auction lifetime: this book has no session calendar.
        AuctionNoCalendar { tif: TimeInForce } => "paper.order.auction_no_calendar":
            "time in force `{tif}` waits for a session's auction, and a paper book has no session calendar to find \
             one: refused, nothing rests",
        /// A price modify of a resting trailing order (`vike_execution::execution_engine::TRAILING_MODIFY_REASON`'s
        /// words).
        TrailingModify => outcome NotSent, "paper.modify.trailing":
            "a resting trailing order is not changed in place, and placing it again would restart its trail, so \
             nothing was sent and the order keeps its terms: cancel it and place a new one",
        /// A price modify of an adjustable stop (`vike_execution::execution_engine::ADJUSTABLE_MODIFY_REASON`'s words).
        AdjustableModify => outcome NotSent, "paper.modify.adjustable":
            "an adjustable stop's price is not changed: its adjustment may already have made it another stop, a \
             stop-limit or a trailing stop, so nothing was sent and the order keeps its terms: cancel it and place \
             a new one",
        /// RETIRED (the module doc): an older build's refusal of a symbol it could not price or charge, in its
        /// check's words. Nothing builds it; its id renders an old record.
        Unpriced { why: String } => "paper.order.unpriced": "{why}",
        /// RETIRED (the module doc): an older build's refusal of terms it would never enforce, in its check's words.
        TermsUnheld { why: String } => "paper.order.terms_unheld": "{why}",
        /// RETIRED (the module doc): an older build's refusal of a market order whose side the quote did not state,
        /// in its check's words.
        NoQuoteSide { why: String } => "paper.order.no_quote_side": "{why}",
        /// A post-only order that is not a limit order with a price.
        PostOnlyNotLimit => "paper.order.post_only_not_limit":
            "post-only needs a limit order with a price (a market order would take liquidity)",
        /// RETIRED (the module doc): an older build's post-only cross at the submit, in its check's words.
        PostOnlyCross { why: String } => "paper.order.post_only_cross": "{why}: refused, nothing rests",
        /// RETIRED (the module doc): an older build's post-only cross at the order's release, in its check's words.
        PostOnlyCrossAtRelease { why: String } => "paper.cancel.post_only_cross_at_release":
            "{why}: canceled at its release",
        /// A symbol whose kept row or name states another fiat quote than this one-dollar ledger
        /// (`crate::foreign_quote_refusal`). `USD` is `vike_model::DEFAULT_CURRENCY`, spelled in the template (a hole
        /// naming a const renders nothing).
        QuoteForeign { symbol: Symbol, quote: Asset } => "paper.order.quote_foreign":
            "paper-quote-currency: {symbol} is quoted in {quote}, and a paper book is one USD ledger with no \
             {quote}/USD rate, so it would book {quote} amounts as USD. Paper a USD-quoted symbol, or use a demo \
             account, where the venue states the rate",
        /// A broker's symbol whose quote currency neither its kept row nor its name states, or a row quoted in a
        /// minor unit (`crate::foreign_quote_refusal`).
        QuoteUnknown { symbol: Symbol, venue: Venue } => "paper.order.quote_unknown":
            "paper-quote-currency: the currency {symbol} is quoted in is not known (no kept instrument row of it on \
             this box states one, and its name names none), and a paper book is one USD ledger, so it would book an \
             unknown currency as USD. Refresh {venue}'s instrument list, or use a demo account, where the venue \
             states the currency",
        /// A deribit option a `PercentOfUnderlying` schedule charges on an underlying no source prices
        /// (`crate::unpriced_option_refusal`, which answers on deribit alone, so the template names it).
        OptionCommissionUnpriced { symbol: Symbol, perp: Symbol, spot: Symbol } => "paper.order.option_fee_unpriced":
            "paper-option-fee: {symbol} is an option, and deribit charges its commission on the UNDERLYING ({perp} or \
             {spot}); this paper book has no price for it, so it would charge the premium instead, about the \
             underlying-to-premium ratio too little. Trade it on a demo account, where the venue charges its own commission",
        /// A coin-margined contract whose face only a kept row states, and no kept row of it is read
        /// (`crate::paper_contract_value`).
        InverseUnitUnknown { symbol: Symbol, venue: Venue } => "paper.order.inverse_unit_unknown":
            "paper-inverse-unit: {symbol} is a coin-margined contract on {venue}, and only the venue's instrument row \
             states what one contract is worth (100 dollars on BTC, 10 on most other coins). No kept instrument list \
             on this box carries its row (the datahub's <project>/instruments/{venue}.json), so a paper book would \
             book a guessed unit. Refresh {venue}'s instrument list, or paper a linear symbol of this venue",
        /// An ig epic whose size no running ig demo login has stated (`crate::paper_contract_value`; the owner's
        /// words, 2026-11-16).
        IgNoDemoLogin { symbol: Symbol } => "paper.order.ig_no_demo_login":
            "no price: no demo login for ig: one unit of the epic {symbol} is its `contractSize`, which only ig \
             states, over a running ig DEMO account's login; none has stated it to this paper book, so it refuses the \
             order rather than book 1 where IG books that figure. Run an ig demo account on this node \
             (`account.active = 1` on its `demo` row): its login states the size, and the book then fills on ig's bid \
             and ask",
        /// A deribit coin-settled option, its premium quoted in `coin` (`crate::paper_contract_value`).
        CoinOption { symbol: Symbol, coin: Asset } => "paper.order.coin_option":
            "paper-coin-option: {symbol} is a coin-settled option: its premium is quoted in {coin}, so its notional \
             and PnL are coin amounts that an account's one-currency ledger would book as dollars. Trade the \
             USDC-settled options of the same underlying",
        /// A contract whose unit only the venue's instrument row states (`crate::paper_contract_value`).
        ContractUnitUnknown { symbol: Symbol, venue: Venue } => "paper.order.contract_unit_unknown":
            "paper-contract-unit: {symbol} on {venue} is a contract whose unit only the venue's instrument row states \
             (a future's or an option's multiplier, an epic's contract size, a CFD's multiplier), and a paper book \
             holds no row, so it would book 1 where the venue books the row's figure. Paper a symbol whose unit is \
             one: on ibkr a stock, an ETF, a pair or a coin by its user name (AAPL, USDJPY) over the operator's kept \
             ibkr row of it (`vike-trader data instruments add --venue ibkr`), on fxcm a currency pair (EURUSD); ig has \
             none",
        /// A release whose price condition reads `read`, another symbol than this book's `own`, on its own venue.
        ReleaseReadsOtherSymbol { read: Symbol, own: Symbol } => "paper.order.release_reads_other_symbol":
            "the release's price condition reads {read}, and this paper book reads only {own}'s price: refused, \
             nothing rests",
        /// A release whose price condition reads `read` on another `venue`.
        ReleaseReadsOtherVenue { read: Symbol, venue: Venue, own: Symbol }
            => "paper.order.release_reads_other_venue":
               "the release's price condition reads {read} on {venue}, and this paper book reads only {own}'s price \
                on its own venue: refused, nothing rests",
        /// An OUO link between `order` and `other`, one of them a combo, which this book never resizes. Each id is
        /// boxed (refused once, at most, an order), so the refusal stays the size its other variants are.
        OuoComboLink { order: Box<OrderClientId>, other: Box<OrderClientId> } => "paper.order.ouo_combo_link":
            "an OUO link between {order} and {other}, one of them a combo order: this paper book never resizes a \
             combo, so the link would never be enforced: refused, nothing rests",
        /// A market BUY that would meet the current quote of `symbol`, which states no ask (at the submit; a resting
        /// one ends in a cancel carrying it).
        NoQuoteAsk { symbol: Symbol } => "paper.order.no_quote_ask":
            "no ask: the current quote of {symbol} states no ask, and a paper market buy fills at the current ask or \
             not at all: refused",
        /// [`Self::NoQuoteAsk`]'s twin: a market SELL, and a quote that states no bid.
        NoQuoteBid { symbol: Symbol } => "paper.order.no_quote_bid":
            "no bid: the current quote of {symbol} states no bid, and a paper market sell fills at the current bid or \
             not at all: refused",
        /// A post-only BUY at `limit` that would take the `ask` the last bar offered.
        PostOnlyBuyCross { limit: f64, ask: f64 } => "paper.order.post_only_buy_cross":
            "post-only buy at {limit} would take liquidity (the ask is {ask}): refused, nothing rests",
        /// A post-only SELL at `limit` that would take the `bid` the last bar offered.
        PostOnlySellCross { limit: f64, bid: f64 } => "paper.order.post_only_sell_cross":
            "post-only sell at {limit} would take liquidity (the bid is {bid}): refused, nothing rests",
        /// A post-only BUY with a release that would take the `ask` at the bar that releases it: cancelled there (it
        /// was accepted).
        PostOnlyBuyCrossAtRelease { limit: f64, ask: f64 } => "paper.cancel.post_only_buy_cross_at_release":
            "post-only buy at {limit} would take liquidity (the ask is {ask}): canceled at its release",
        /// [`Self::PostOnlyBuyCrossAtRelease`]'s twin for a SELL and the `bid`.
        PostOnlySellCrossAtRelease { limit: f64, bid: f64 } => "paper.cancel.post_only_sell_cross_at_release":
            "post-only sell at {limit} would take liquidity (the bid is {bid}): canceled at its release",
    }
}

impl RefusalPaperOrder {
    /// A market order of `side` (above zero a buy) that the current quote of `symbol` cannot meet: it states no ask
    /// for a buy, no bid for a sell.
    pub(crate) fn no_quote_side(side: i32, symbol: Symbol) -> Self {
        if side > 0 { Self::NoQuoteAsk { symbol } } else { Self::NoQuoteBid { symbol } }
    }

    /// A post-only order of `side` at `limit` that would take `taker` (the ask a buy meets, the bid a sell meets):
    /// at the submit, or `at_release`, at the bar that releases it.
    pub(crate) fn post_only_cross(side: i32, limit: f64, taker: f64, at_release: bool) -> Self {
        match (side > 0, at_release) {
            (true, false) => Self::PostOnlyBuyCross { limit, ask: taker },
            (false, false) => Self::PostOnlySellCross { limit, bid: taker },
            (true, true) => Self::PostOnlyBuyCrossAtRelease { limit, ask: taker },
            (false, true) => Self::PostOnlySellCrossAtRelease { limit, bid: taker },
        }
    }
}

/// A refusal's `error` as an event carries it: none when that error does not render back to its words (the event then
/// carries no words either). Out of line: built in a door's frame, an `ErrorCode` grew `submit`'s frame and spilled its
/// accepted path (+14 instructions an order).
#[cold]
#[inline(never)]
pub(crate) fn refusal_error(why: &dyn vike_errors::ErrorEnum) -> Option<vike_errors::NestedError> {
    vike_errors::ErrorEnum::checked_error(why).map(vike_errors::NestedError::new)
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;
