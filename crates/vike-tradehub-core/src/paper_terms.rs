//! **What a paper book takes from the daemon's run part and from the strategies it serves** (decision 0327).
//!
//! - **The run part's `[exchange]`** (`vike_config::ProfileRun::exchange`, the backtest profile's own table type
//!   `vike_model::ProfileExchange`): only the keys the paper book honours load (`vike_model::PAPER_EXCHANGE_KEYS`;
//!   the daemon's loader refuses every other by name), and `vike_paper::exchange_terms` is the ONE place a key
//!   reaches a book (it lives below the daemon, so the backtest's paper book reads the same keys the same way). The
//!   two paper paths below call it; a key the book learns is a row of that table and a line there, none here.
//! - **Each paper account's costs** (`vike_model::Costs`): its strategies' cost params read by the backtest's one
//!   grammar (`vike_fills::costs::costs_of`, at the root's mount resolution), equal across the mounts of one
//!   account (the root refuses a start whose mounts on one paper account differ). The commission law
//!   (`vike_fills::costs::commission_schedule_of`, read once a symbol through `crate::engine`'s
//!   `kept_commission_schedule`) and [`with_slippage`] are the ONE rule a paper book is priced by: the commission
//!   they state, else the venue's commission table by the symbol's KEPT row, else none (the owner's law of
//!   2026-12-25: no name is read); the slippage they state, else NONE. ⚠ Paper's old default of 2 basis points
//!   (`DEFAULT_PAPER_SLIPPAGE`, and the `config.paper_slippage*` rows) is gone: a strategy that states no slippage
//!   fills with none on paper, as its backtest does.
//!
//! Both paper paths read them through the same functions: a `paper` account's engine on the live node
//! (`crate::paper_engine`, from [`crate::AdapterPolicy::paper`]) and the daemon's own paper arm
//! (`crate::build_paper_strategy_core_with` and its multi twin, from `StrategyCorePaperConfig::exchange` and each
//! mount's `MountPlacement::costs`).

use std::collections::{HashMap, HashSet};

use vike_model::accounts::account_keys::AccountRef;
use vike_model::{Costs, ProfileExchange};
use vike_paper::ExecutionClientPaper;

/// The run part's `[exchange]` and each paper account's costs, as the root resolved them: what a `paper` account's
/// engine prices and caps its books by. [`Default`] is a node whose run part states no `[exchange]` key and whose
/// strategies state no cost: every book at its venue's commission table by its kept row, no slippage, no cap.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaperBookTerms {
    /// The run part's `[exchange]`: only the keys the paper book honours reach here (`vike_paper::exchange_terms`).
    pub exchange: ProfileExchange,
    /// Each paper account's costs, by the account (`crate::paper_account_of` of the mounts on it): what its
    /// strategies state. An account absent here charges its venue's commission table by each symbol's kept row
    /// (none without one) and no slippage.
    pub costs: HashMap<AccountRef, Costs>,
    /// The paper accounts whose mounts' strategy files declare optimistic quotes (`[strategy] quotes_maker`,
    /// `MountPlacement::quotes_maker`): their books fill a tagged limit by the maker law when the run part states
    /// no `[exchange.quotes]`, as a backtest of those files does. The root refuses a start whose mounts on one paper
    /// account declare differently.
    pub quotes_maker: HashSet<AccountRef>,
}

/// `book` priced by the slippage `costs` state, through the backtest's one resolution
/// (`vike_fills::market_impact::slippage_terms`, `vike_paper::ExecutionClientPaper::with_slippage_terms`); `book`
/// untouched when they state none. The table was judged when the costs were read (the root refuses a mount whose
/// slippage that resolution refuses), so a refusal here is costs no root produced: it is said, and the book keeps
/// the slippage it was built with.
#[must_use]
pub(crate) fn with_slippage(
    book: ExecutionClientPaper,
    costs: Option<&Costs>,
) -> ExecutionClientPaper {
    let Some(table) = costs.and_then(|c| c.slippage.as_ref()) else { return book };
    match vike_fills::market_impact::slippage_terms(Some(table)) {
        Ok(terms) => book.with_slippage_terms(terms),
        Err(why) => {
            tracing::error!(
                venue = %book.venue,
                symbol = %book.symbol(),
                "the strategy's slippage is refused ({why}); this paper book keeps the slippage it was built with"
            );
            book
        }
    }
}

/// The account a mount's paper book is: its venue and its account label (the default account when it names none).
#[must_use]
pub fn paper_account_of(spec: &crate::MountPlacement) -> AccountRef {
    AccountRef { venue: spec.venue, label: spec.account.unwrap_or_default() }
}

#[path = "paper_terms_tests.rs"]
#[cfg(test)]
mod paper_terms_tests;
