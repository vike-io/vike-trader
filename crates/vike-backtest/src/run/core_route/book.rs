//! **The paper book a run on the core fills through**: one [`ExecutionClientPaper`] a symbol, under the run's costs
//! (the commission and the slippage the bar lane resolved into its configuration) and the `[exchange]` keys the
//! paper book honours, through the one door such a key reaches a book (`vike_paper::exchange_terms`).
//!
//! The book answers the core typed (`ExecutionClientPaper::answering_typed`, decision 0310) and keeps the fills it
//! makes (its capture, on by default): the run's fills are read from there (the core-route plan's D3), so its caller
//! keeps a handle on them before the book moves into its engine. A symbol a conversion series books (decision 0243)
//! is a book told so (`ExecutionClientPaper::with_converted_quote`): it fills in the pair's quote currency and says so
//! on each fill, and its engine books it through the run's rate. Its commission alone is the account's dollars, said
//! so on each fill and booked as stated, when the run states it as a money amount
//! (`StrategyEngineConfig::commission_in_account_currency`, `ExecutionClientPaper::with_commission_in_account_currency`).
//! The same door takes a slot whose venue table row names the dollar for its money amount
//! (`StrategyEngineConfig::commission_schedules_in_account_currency`, ibkr's FX minimum): the book writes that amount
//! in quote money at each rate its engine states, as the simulator does where its rate moves.

use std::sync::{Arc, Mutex};

use vike_model::{Fill, ProfileExchange};
use vike_paper::ExecutionClientPaper;
use vike_simulator::StrategyEngineConfig;

/// `symbol`'s paper book on `venue` under `params`' costs and `exchange`'s keys, and the handle on the fills it
/// captures.
pub(crate) fn paper_book_of(
    params: &StrategyEngineConfig,
    venue: vike_model::Venue,
    symbol: &str,
    exchange: &ProfileExchange,
) -> (ExecutionClientPaper, Arc<Mutex<Vec<Fill>>>) {
    // the slot's own schedule, else the run's schedule, else its flat rate on every fill, as the simulator charges it
    let slot = params.fee_schedules.iter().find(|(name, _)| name == symbol).map(|(_, s)| *s);
    let book = match slot.or(params.commission_schedule) {
        Some(schedule) => {
            ExecutionClientPaper::with_commission_schedule(venue, symbol, 0.0, schedule)
        }
        None => ExecutionClientPaper::new(
            venue,
            symbol,
            0.0,
            params.commission_rate,
            params.commission_rate,
        ),
    };
    let book = book.with_slippage_terms(vike_fills::market_impact::ProfileEngineSlippageTerms {
        fraction: params.slippage,
        amount: params.slippage_amount,
        impact: params.impact.clone().map(|model| (model, params.impact_window)),
    });
    // the maker law the bar lane resolved: `[exchange.quotes]`, else what the strategy file declares
    let book = vike_paper::exchange_terms(book, exchange, params.quotes_maker).answering_typed();
    // a slot a conversion series books: its fills in the pair's quote, which its engine converts (`super`'s `drive`);
    // a money amount the run states is the account's dollars already, so the book says so and no rate touches it,
    // and so is the amount of a table row that names the dollar (ibkr's FX minimum), which the book writes in quote
    // money at each rate its engine states: the one door for both
    let dollars = params.commission_in_account_currency
        || (slot.is_some()
            && params.commission_schedules_in_account_currency.iter().any(|s| s == symbol));
    let book = match params.conversions.iter().find(|c| c.symbols.iter().any(|s| s == symbol)) {
        Some(series) if dollars => book
            .with_converted_quote(series.quote_currency)
            .with_commission_in_account_currency(vike_model::Asset::USD),
        Some(series) => book.with_converted_quote(series.quote_currency),
        None => book,
    };
    let fills = Arc::clone(&book.fills);
    (book, fills)
}
