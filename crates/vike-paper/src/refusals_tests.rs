//! **Every paper refusal renders back to its words** (decision 0319): each [`RefusalPaperOrder`] variant, built at the
//! edges its holes take, has a `checked_error()`, and its `Display` is the sentence its `format!` wrote before.

use super::*;
use vike_execution::execution_engine::{ADJUSTABLE_MODIFY_REASON, TRAILING_MODIFY_REASON};

/// Figures a plain `{x}` hole must render as `Display` writes them.
const QTY: [f64; 8] = [0.0, -0.0, -3.0, 0.1, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

fn renders(refusal: &RefusalPaperOrder) {
    assert!(
        refusal.checked_error().is_some(),
        "{refusal:?} does not render back to {:?}",
        refusal.to_string()
    );
}

#[test]
fn every_paper_refusal_renders_back_to_its_words() {
    for qty in QTY {
        let r = RefusalPaperOrder::QtyNotFinite { qty };
        renders(&r);
        assert_eq!(r.to_string(), format!("the quantity {qty} is not a finite number above zero"));
    }
    for symbol in [
        Symbol::new("BTCUSDT"),
        Symbol::new("ETH/USD"),
        Symbol::new("ЖЁЛТЫЙ-PERP"),
        Symbol::new(""),
    ] {
        let r = RefusalPaperOrder::NoBook { symbol };
        renders(&r);
        assert_eq!(r.to_string(), format!("no paper book for symbol {symbol}"));
    }
    let mut kinds = OrderType::KNOWN.to_vec();
    kinds.push(OrderType::Unrecognized("ЖЁЛТЫЙ".into()));
    for kind in kinds {
        let r = RefusalPaperOrder::TrailingNoPrice { kind: kind.clone() };
        renders(&r);
        assert_eq!(
            r.to_string(),
            format!(
                "a {kind} order trails from the last price, and this paper book has seen no price yet: refused, \
                 nothing rests"
            )
        );
    }
    for &tif in TimeInForce::ALL {
        let r = RefusalPaperOrder::AuctionNoCalendar { tif };
        renders(&r);
        assert_eq!(
            r.to_string(),
            format!(
                "time in force `{}` waits for a session's auction, and a paper book has no session calendar to find \
                 one: refused, nothing rests",
                tif.as_word()
            )
        );
    }
    for (r, words) in [
        (
            RefusalPaperOrder::ComboNoContingency,
            "combo orders do not support contingency links (OTO/OCO)",
        ),
        (
            RefusalPaperOrder::ComboRelease,
            "a combo order with a release: the paper combo book holds no order back, refused, nothing rests",
        ),
        (
            RefusalPaperOrder::Pegged,
            "a paper book holds no pegged order (the venue keeps one priced off its book); the node emulates it, so \
             a peg never reaches this book: order refused",
        ),
        (RefusalPaperOrder::TrailingModify, TRAILING_MODIFY_REASON),
        (RefusalPaperOrder::AdjustableModify, ADJUSTABLE_MODIFY_REASON),
    ] {
        renders(&r);
        assert_eq!(r.to_string(), words);
    }
}

/// A combo the shared rule refuses carries that rule's refusal, which renders inside the book's words.
#[test]
fn a_refused_combo_carries_the_shared_rules_refusal() {
    let combo = vike_model::OrderCombo {
        venue: vike_model::Venue::Deribit,
        side: 1,
        qty: 1.0,
        legs: Vec::new(),
        net_limit: None,
        time_in_force: TimeInForce::Ioc,
        account: None,
        order_client_id: None,
    };
    let refusal = combo.book_refusal().expect("no legs, and a lifetime the book does not rest");
    let r = RefusalPaperOrder::ComboRefused { refusal: refusal.clone() };
    renders(&r);
    assert_eq!(r.to_string(), format!("{refusal}: refused, nothing rests"));
}

/// **An OLD record still renders** (the retired five, the module doc's): an error an older build wrote is its id and
/// ONE text param, the words its check gave. Each retired variant still makes exactly that code, the id's number and
/// the words as a `Text` param (so a reader of an old journal or wire decodes the code it always decoded), and still
/// renders it back to the words, braces and all, under the template `vike-errors-table` generates from this
/// declaration (`crates/vike-errors-table/src/lib_tests.rs`'s `an_old_paper_refusal_in_words_still_renders` renders
/// it through the screens' door).
#[test]
fn a_retired_refusal_in_its_checks_words_renders_back_to_them() {
    for why in [
        "USDJPY is quoted in JPY, and this paper book is one dollar ledger: refused, nothing rests",
        "the release's price condition reads ETHUSDT on binance, and this paper book reads only BTCUSDT's price on \
         its own venue: refused, nothing rests",
        "a {brace} and a } and ЖЁЛТЫЙ",
        "",
    ] {
        let old = why.to_string();
        for r in [
            RefusalPaperOrder::Unpriced { why: old.clone() },
            RefusalPaperOrder::TermsUnheld { why: old.clone() },
            RefusalPaperOrder::NoQuoteSide { why: old.clone() },
            RefusalPaperOrder::PostOnlyCross { why: old.clone() },
            RefusalPaperOrder::PostOnlyCrossAtRelease { why: old.clone() },
        ] {
            let number = vike_utility::fnv::fnv1a64(r.id().word().as_bytes());
            assert_eq!(
                r.error_code(),
                vike_errors::ErrorCode::of(
                    vike_errors::ErrorId(number),
                    [vike_errors::ParamValue::text(why)]
                ),
                "{r:?}: an old record's bytes"
            );
        }
        for r in [
            RefusalPaperOrder::Unpriced { why: old.clone() },
            RefusalPaperOrder::TermsUnheld { why: old.clone() },
            RefusalPaperOrder::NoQuoteSide { why: old.clone() },
        ] {
            renders(&r);
            assert_eq!(r.to_string(), old);
            assert_eq!(refusal_error(&r), r.checked_error().map(vike_errors::NestedError::new));
        }
        let r = RefusalPaperOrder::PostOnlyCross { why: old.clone() };
        renders(&r);
        assert_eq!(r.to_string(), format!("{old}: refused, nothing rests"));
        // the release's cancel: the words `judge` formatted before it was typed
        let r = RefusalPaperOrder::PostOnlyCrossAtRelease { why: old.clone() };
        renders(&r);
        assert_eq!(r.to_string(), format!("{old}: canceled at its release"));
    }
    let r = RefusalPaperOrder::PostOnlyNotLimit;
    renders(&r);
    assert_eq!(
        r.to_string(),
        "post-only needs a limit order with a price (a market order would take liquidity)"
    );
}

/// Symbols at the edges a hole takes: plain, punctuated, non-ASCII, empty, and one holding braces.
fn edge_symbols() -> [Symbol; 5] {
    [
        Symbol::new("BTCUSDT"),
        Symbol::new("BTC_USDC-25JUL26-60000-C"),
        Symbol::new("ЖЁЛТЫЙ-PERP"),
        Symbol::new(""),
        Symbol::new("a{b}c"),
    ]
}

/// **Each typed refusal renders TODAY's words, byte for byte** (P10): every variant that replaced a `{ why: String }`
/// one, built at the edges its holes take, renders back to its words (`checked_error()`), and those words are the
/// sentence the check's `format!` wrote before the change, reproduced here as it was written there (`fmt_*`).
#[test]
fn every_typed_refusal_renders_the_words_its_check_wrote() {
    use vike_model::{Asset, DEFAULT_CURRENCY, OrderClientId, Venue};
    // the old checks' `format!`s, verbatim (their `{DEFAULT_CURRENCY}`, `{venue}`, `{word}` holes included)
    let fmt_quote_foreign = |symbol: Symbol, quote: &str| {
        format!(
            "paper-quote-currency: {symbol} is quoted in {quote}, and a paper book is one {DEFAULT_CURRENCY} \
             ledger with no {quote}/{DEFAULT_CURRENCY} rate, so it would book {quote} amounts as \
             {DEFAULT_CURRENCY}. Paper a {DEFAULT_CURRENCY}-quoted symbol, or use a demo account, where the venue \
             states the rate"
        )
    };
    let fmt_quote_unknown = |symbol: Symbol, venue: Venue| {
        format!(
            "paper-quote-currency: the currency {symbol} is quoted in is not known (no kept instrument row of \
             it on this box states one, and its name names none), and a paper book is one {DEFAULT_CURRENCY} \
             ledger, so it would book an unknown currency as {DEFAULT_CURRENCY}. Refresh {venue}'s instrument \
             list, or use a demo account, where the venue states the currency"
        )
    };
    let fmt_option_commission = |symbol: Symbol, venue: Venue, perp: Symbol, spot: Symbol| {
        format!(
            "paper-option-fee: {symbol} is an option, and {venue} charges its commission on the UNDERLYING ({perp} \
             or {spot}); this paper book has no price for it, so it would charge the premium instead, about \
             the underlying-to-premium ratio too little. Trade it on a demo account, where the venue charges \
             its own commission"
        )
    };
    let fmt_inverse = |symbol: Symbol, venue: Venue| {
        format!(
            "paper-inverse-unit: {symbol} is a coin-margined contract on {venue}, and only the \
             venue's instrument row states what one contract is worth (100 dollars on BTC, 10 on \
             most other coins). No kept instrument list on this box carries its row (the \
             datahub's <project>/instruments/{venue}.json), so a paper book would book a guessed \
             unit. Refresh {venue}'s instrument list, or paper a linear symbol of this venue"
        )
    };
    let fmt_ig = |symbol: Symbol| {
        format!(
            "no price: no demo login for ig: one unit of the epic {symbol} is its `contractSize`, \
             which only ig states, over a running ig DEMO account's login; none has stated it to \
             this paper book, so it refuses the order rather than book 1 where IG books that \
             figure. Run an ig demo account on this node (`account.active = 1` on its `demo` row): \
             its login states the size, and the book then fills on ig's bid and ask"
        )
    };
    let fmt_coin = |symbol: Symbol, coin: &str| {
        format!(
            "paper-coin-option: {symbol} is a coin-settled option: its premium is quoted in {coin}, \
             so its notional and PnL are coin amounts that an account's one-currency ledger would \
             book as dollars. Trade the USDC-settled options of the same underlying"
        )
    };
    let fmt_unit = |symbol: Symbol, venue: Venue| {
        format!(
            "paper-contract-unit: {symbol} on {venue} is a contract whose unit only the venue's \
             instrument row states (a future's or an option's multiplier, an epic's contract size, \
             a CFD's multiplier), and a paper book holds no row, so it would book 1 where the venue \
             books the row's figure. Paper a symbol whose unit is one: on ibkr a stock, an ETF, a \
             pair or a coin by its user name (AAPL, USDJPY) over the operator's kept ibkr row of it \
             (`vike-trader data instruments add --venue ibkr`), on fxcm a currency pair (EURUSD); ig \
             has none"
        )
    };
    let fmt_release = |read: Symbol, venue: Option<Venue>, own: Symbol| {
        let (read, own_venue) = match venue {
            Some(v) => (format!("{read} on {v}"), " on its own venue"),
            None => (read.to_string(), ""),
        };
        format!(
            "the release's price condition reads {read}, and this paper book reads only {own}'s \
             price{own_venue}: refused, nothing rests"
        )
    };
    let fmt_ouo = |order: &str, other: &str| {
        format!(
            "an OUO link between {order} and {other}, one of them a combo order: this paper book \
             never resizes a combo, so the link would never be enforced: refused, nothing rests"
        )
    };
    let fmt_side = |side: i32, symbol: Symbol| {
        let (verb, word) = if side > 0 { ("buy", "ask") } else { ("sell", "bid") };
        format!(
            "no {word}: the current quote of {symbol} states no {word}, and a paper market {verb} fills \
             at the current {word} or not at all: refused"
        )
    };
    let fmt_cross = |side: i32, limit_px: f64, taker_price: f64| {
        let (word, taken) = if side > 0 { ("buy", "ask") } else { ("sell", "bid") };
        format!(
            "post-only {word} at {limit_px} would take liquidity (the {taken} is {taker_price})"
        )
    };
    let check = |r: RefusalPaperOrder, words: String| {
        renders(&r);
        assert_eq!(r.to_string(), words, "{r:?}");
    };
    let venues = [Venue::Ig, Venue::Binance, Venue::Deribit, Venue::Fxcm, Venue::Sim];
    for symbol in edge_symbols() {
        for quote in ["JPY", "GBP", "GBX", "ЖЁЛ", "a{b}"] {
            let asset = Asset::from_word(quote).expect("an asset word");
            check(
                RefusalPaperOrder::QuoteForeign { symbol, quote: asset },
                fmt_quote_foreign(symbol, quote),
            );
        }
        for venue in venues {
            check(
                RefusalPaperOrder::QuoteUnknown { symbol, venue },
                fmt_quote_unknown(symbol, venue),
            );
            check(
                RefusalPaperOrder::InverseUnitUnknown { symbol, venue },
                fmt_inverse(symbol, venue),
            );
            check(
                RefusalPaperOrder::ContractUnitUnknown { symbol, venue },
                fmt_unit(symbol, venue),
            );
        }
        for (perp, spot) in edge_symbols().into_iter().zip(edge_symbols().into_iter().rev()) {
            check(
                RefusalPaperOrder::OptionCommissionUnpriced { symbol, perp, spot },
                fmt_option_commission(symbol, Venue::Deribit, perp, spot),
            );
        }
        check(RefusalPaperOrder::IgNoDemoLogin { symbol }, fmt_ig(symbol));
        for coin in ["BTC", "ETH", "ЖЁЛТЫЙ-LONG-COIN-WORD"] {
            let asset = Asset::from_word(coin).expect("an asset word");
            check(RefusalPaperOrder::CoinOption { symbol, coin: asset }, fmt_coin(symbol, coin));
        }
        for own in edge_symbols() {
            check(
                RefusalPaperOrder::ReleaseReadsOtherSymbol { read: symbol, own },
                fmt_release(symbol, None, own),
            );
            for venue in venues {
                check(
                    RefusalPaperOrder::ReleaseReadsOtherVenue { read: symbol, venue, own },
                    fmt_release(symbol, Some(venue), own),
                );
            }
        }
        for side in [1, -1, 0, i32::MIN] {
            check(RefusalPaperOrder::no_quote_side(side, symbol), fmt_side(side, symbol));
        }
    }
    // the last one longer than an inline id (`vike_model::ORDER_CLIENT_ID_INLINE_LEN`): a foreign id on the heap
    let long = "x".repeat(40);
    for (order, other) in [("o-1", "combo-2"), ("", "ЖЁЛТЫЙ"), ("a{b}", "}"), (long.as_str(), "y")]
    {
        let r = RefusalPaperOrder::OuoComboLink {
            order: Box::new(OrderClientId::new(order)),
            other: Box::new(OrderClientId::new(other)),
        };
        check(r, fmt_ouo(order, other));
    }
    for side in [1, -1, 0] {
        for limit in QTY {
            for taker in QTY {
                let at_submit = RefusalPaperOrder::post_only_cross(side, limit, taker, false);
                check(
                    at_submit,
                    format!("{}: refused, nothing rests", fmt_cross(side, limit, taker)),
                );
                let at_release = RefusalPaperOrder::post_only_cross(side, limit, taker, true);
                check(
                    at_release,
                    format!("{}: canceled at its release", fmt_cross(side, limit, taker)),
                );
            }
        }
    }
}

/// What the write each paper refusal `id` refuses DID, with the `RefusalOrderId` the book sets beside it when it sets
/// one, one line of reason per row. The paper book is a paper account's venue, so its no is a venue's no.
/// ⚠ EXHAUSTIVE, no `_` arm: a new variant does not compile until it is judged here.
fn did(
    id: RefusalPaperOrderId,
) -> (vike_utility::errors::FailureOutcome, Option<vike_model::RefusalOrderId>) {
    use RefusalPaperOrderId as I;
    use vike_model::RefusalOrderId as R;
    use vike_utility::errors::FailureOutcome::{NotSent, Refused};
    match id {
        // the book refuses an order with no size to fill: nothing rests
        I::QtyNotFinite => (Refused, Some(R::VenueRefused)),
        // the combo book refuses contingency links it would never enforce
        I::ComboNoContingency => (Refused, Some(R::VenueRefused)),
        // the combo book holds no order back, so it refuses a release
        I::ComboRelease => (Refused, Some(R::VenueRefused)),
        // the combo book refuses a combo the shared combo rule refuses
        I::ComboRefused => (Refused, Some(R::VenueRefused)),
        // the router holds no book for the symbol: it refuses the order
        I::NoBook => (Refused, Some(R::VenueRefused)),
        // the book holds no pegged order
        I::Pegged => (Refused, Some(R::VenueRefused)),
        // the book has seen no price to trail from
        I::TrailingNoPrice => (Refused, Some(R::VenueRefused)),
        // the book has no session calendar to find an auction in
        I::AuctionNoCalendar => (Refused, Some(R::VenueRefused)),
        // RETIRED (an old record's): the one-dollar book could not price or charge the symbol
        I::Unpriced => (Refused, Some(R::VenueRefused)),
        // RETIRED (an old record's): terms the book would hold and never enforce
        I::TermsUnheld => (Refused, Some(R::VenueRefused)),
        // RETIRED (an old record's): a market order whose side the current quote did not state
        I::NoQuoteSide => (Refused, Some(R::VenueRefused)),
        // post-only that is no limit order with a price
        I::PostOnlyNotLimit => (Refused, Some(R::VenueRefused)),
        // RETIRED (an old record's): post-only that would take liquidity
        I::PostOnlyCross => (Refused, Some(R::VenueRefused)),
        // the one-dollar book cannot price or charge the symbol: another fiat quote, an unknown one, an option's commission,
        // a unit only a row states, a coin premium
        I::QuoteForeign
        | I::QuoteUnknown
        | I::OptionCommissionUnpriced
        | I::InverseUnitUnknown
        | I::IgNoDemoLogin
        | I::CoinOption
        | I::ContractUnitUnknown => (Refused, Some(R::VenueRefused)),
        // terms the book would hold and never enforce: a release read elsewhere, an OUO link with a combo
        I::ReleaseReadsOtherSymbol | I::ReleaseReadsOtherVenue | I::OuoComboLink => {
            (Refused, Some(R::VenueRefused))
        }
        // a market order whose side the current quote does not state (at the submit; a resting one is the cancel)
        I::NoQuoteAsk | I::NoQuoteBid => (Refused, Some(R::VenueRefused)),
        // post-only that would take liquidity: refused, nothing rests
        I::PostOnlyBuyCross | I::PostOnlySellCross => (Refused, Some(R::VenueRefused)),
        // the book cancels an accepted post-only order that would cross at its release: nothing rests
        I::PostOnlyBuyCrossAtRelease | I::PostOnlySellCrossAtRelease => (Refused, None),
        // a price modify of a resting trailing order: not sent, the order keeps its terms
        I::TrailingModify => (NotSent, Some(R::VenueCapability)),
        // a price modify of an adjustable stop: not sent, the order keeps its terms
        I::AdjustableModify => (NotSent, Some(R::VenueCapability)),
        // RETIRED (an old record's): the book cancelled an accepted post-only order that crossed at its release
        I::PostOnlyCrossAtRelease => (Refused, None),
    }
}

/// Every paper refusal declares what its write did ([`did`]), and where the book sets an `RefusalOrderId` beside it,
/// what that id said (`failure_outcome()`), so an error that stands alone means what the id meant. The shared terms
/// rule's refusals (`vike_model::RefusalOrderTerms`) are `NotSent` as every venue's are, though this book sets
/// `order.venue_refused` beside them: nothing rests either way.
#[test]
fn every_paper_refusal_declares_what_its_write_did() {
    for id in RefusalPaperOrderId::ALL {
        let (outcome, old) = did(id);
        assert_eq!(id.failure_outcome(), outcome, "{id:?}");
        if let Some(old) = old {
            assert_eq!(old.failure_outcome(), outcome, "{id:?} says what its old id said");
        }
    }
}
