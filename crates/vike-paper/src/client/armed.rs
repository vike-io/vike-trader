//! What a book's opt-in terms arm, by name ([`ExecutionClientPaper::armed_terms`]): the one read a mount's caller
//! asks to know which of the simulator's models its book was given (the daemon's run part, decision 0327), never a
//! field of the book.

use super::{ExecutionClientPaper, PaperTerms};

impl ExecutionClientPaper {
    /// The opt-in terms this book was given, each by its builder's word, in a fixed order: `impact`
    /// (`with_slippage_terms` with a model), `volume_limit`, `path_walk`, `in_bar`, `book_walk`, `queue_model`,
    /// `latency`, `stale`, `maker_law`. Empty for a book given none: its one `terms` pointer is empty and the book is byte for
    /// byte the plain one. The destructuring is exhaustive, so a term added is a compile error here until it is named.
    #[must_use]
    pub fn armed_terms(&self) -> Vec<&'static str> {
        let Some(terms) = self.terms.as_ref() else { return Vec::new() };
        let PaperTerms {
            impact,
            volume_limit,
            last_volume: _,
            path_walk,
            in_bar,
            book,
            latency,
            stale,
            maker,
            order_commissions: _,
            account_currency: _,
            commission_asset: _,
            commission_in_account_currency: _,
            commission_stated: _,
        } = &**terms;
        [
            ("impact", impact.is_some()),
            ("volume_limit", volume_limit.is_some()),
            ("path_walk", *path_walk),
            ("in_bar", in_bar.is_some()),
            ("book_walk", book.as_ref().is_some_and(|b| b.walks())),
            ("queue_model", book.as_ref().is_some_and(|b| b.queues())),
            ("latency", latency.is_some()),
            ("stale", stale.is_some()),
            ("maker_law", maker.is_some()),
        ]
        .into_iter()
        .filter_map(|(word, armed)| armed.then_some(word))
        .collect()
    }
}
