//! **The paper book a run on the core fills through**: one [`ExecutionClientPaper`] a symbol, under the run's costs
//! (the commission and the slippage the bar lane resolved into its configuration) and the `[exchange]` keys the
//! paper book honours, through the one door such a key reaches a book (`vike_paper::exchange_terms`).
//!
//! The book answers the core typed (`ExecutionClientPaper::answering_typed`, decision 0310) and keeps the fills it
//! makes (its capture, on by default): the run's fills are read from there (the core-route plan's D3), so its caller
//! keeps a handle on them before the book moves into its engine.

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
    // the run's one commission: its schedule, else its flat rate on every fill, as the simulator charges it
    let book = match params.commission_schedule {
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
    let fills = Arc::clone(&book.fills);
    (book, fills)
}
