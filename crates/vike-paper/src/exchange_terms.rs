//! **What a paper book takes from an `[exchange]` table** (decision 0327): [`exchange_terms`] is the ONE place a key of
//! `vike_model::ProfileExchange` reaches an [`ExecutionClientPaper`], for every caller that builds a paper book from
//! one: the daemon's paper paths (`vike_tradehub_core`'s `paper_terms`: a `paper` account's engine and the daemon's own
//! paper arm) and the backtest on the core. It sits here, below both, so they cannot disagree about what a key means.
//!
//! The keys it reads are `vike_model::PAPER_EXCHANGE_KEYS` (the daemon's loader refuses every other by name); a key the
//! paper book learns is a row of that table and a line of [`exchange_terms`], and
//! `crates/vike-paper/tests/exchange_terms.rs` holds each row to its builder. Beside them it reads the in-bar rules
//! that order the book (`ExecutionClientPaper::with_in_bar`), which only a backtest on the core states
//! (`vike_backtest`'s core route lets them through; the daemon's loader refuses them), so they are no row of that
//! table.
//!
//! It is a free function and not a constructor: it takes a built book and returns it with its terms, so the one
//! `impl ExecutionClientPaper` block of `client.rs` that `crates/vike-ops/tests/architecture/paper_mount_arming_gate.rs`'s
//! `derived_constructors` reads stays what it was.

use vike_model::ProfileExchange;

use crate::ExecutionClientPaper;

/// `book` given the `[exchange]` keys the paper book honours (`vike_model::PAPER_EXCHANGE_KEYS`; the daemon's loader
/// refused every other key): the ONE place such a key reaches a book. Each line is the backtest's own reading of its
/// key; a key not stated hands the book nothing, so the book stays byte for byte the plain one
/// ([`ExecutionClientPaper::armed_terms`]). `optimistic_by_file` is what the book's strategy files declare
/// (`[strategy] quotes_maker`), the maker law's word when `[exchange.quotes]` is not stated, as the backtest's
/// `quotes_maker` resolves it. A word the loader refused never reaches here; one that did would hand its option
/// nothing.
#[must_use]
pub fn exchange_terms(
    book: ExecutionClientPaper,
    exchange: &ProfileExchange,
    optimistic_by_file: bool,
) -> ExecutionClientPaper {
    // the volume cap, by the simulator's one law (`vike_fills::fill_resolution::volume_cap`)
    let book = match exchange.volume_limit {
        Some(limit) => book.with_volume_limit(limit),
        None => book,
    };
    // the in-bar path walk, by the simulator's walk (`vike_fills::bar_walk`)
    let book = match exchange.in_bar {
        Some(rules) if rules.path_walk => book.with_path_walk(),
        _ => book,
    };
    // the in-bar rules that order the book, by the simulator's laws (`vike_fills::in_bar`): a backtest on the core's
    // alone, the daemon's loader refusing them by name
    let book = match exchange.in_bar {
        Some(rules) => book.with_in_bar(rules),
        None => book,
    };
    // the order and fill latencies, on the quote clock: the backtest's one constant model, ms to ns
    // (`vike_backtest`'s tick dispatch builds it so), none while both are 0
    let latency = (exchange.order_latency_ms > 0 || exchange.fill_latency_ms > 0).then(|| {
        vike_fills::latency::LatencyModelKind::constant(
            exchange.order_latency_ms.saturating_mul(1_000_000),
            exchange.fill_latency_ms.saturating_mul(1_000_000),
        )
    });
    let book = book.with_latency_model(latency);
    // the maker law: the run part's `[exchange.quotes]`, else what the strategy files declare
    let book = book.with_maker_law(exchange.quotes.map_or(optimistic_by_file, |q| q.maker));
    // the L2 book walk (`fill_model = "l2book"`)
    let book = if exchange.book_walk() == Ok(true) { book.with_book_walk() } else { book };
    // the queue model of a resting limit, seeded `queue_seed_depth` deep where no book has shown its level
    match exchange.queue_model_word() {
        Ok(Some(word)) => {
            book.with_queue_model(word.into(), exchange.queue_seed_depth.unwrap_or(0.0))
        }
        _ => book,
    }
}
