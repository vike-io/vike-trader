use super::*;
use vike_data::{DataClientError, DataClientSubscriptionId, live::SymbolResolverFixed};
use vike_marketdata::Symbol;

/// A client that accepts every lane but bars and emits nothing — `AssembledFeed`'s own logic never
/// calls it, so these tests need only something that type-checks as a `DataClient + Send`.
struct NullClient;

impl DataClient for NullClient {
    fn subscribe_bars(
        &mut self,
        _: vike_marketdata::Symbol,
        _: vike_marketdata::interval::BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Unsupported("test"))
    }
    fn subscribe_quotes(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Ok(DataClientSubscriptionId(0))
    }
    fn subscribe_trades(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Ok(DataClientSubscriptionId(0))
    }
    fn subscribe_book(&mut self, _: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        Ok(DataClientSubscriptionId(0))
    }
    fn unsubscribe(&mut self, _: DataClientSubscriptionId) {}
    fn shutdown(&mut self) {}
}

fn feed(book_carries_quotes: bool) -> AssembledFeed {
    AssembledFeed::new(
        "v",
        book_carries_quotes,
        Box::new(SymbolResolverFixed::new(["A"])),
        Box::new(NullClient),
    )
}

/// An explicit symbol list names no group, so it records per-symbol series — whichever venue's
/// constructor built the feed (this was the binance and polymarket modules' own test until both
/// became constructors of this one type).
#[test]
fn an_explicit_symbol_list_has_no_family() {
    let mut f = feed(false);
    assert_eq!(f.family(), None);
    assert_eq!(f.desired(0).unwrap().len(), 1);
}

/// `Depth` passes through either way: a venue that serves none is told so by its own client, and
/// `SubscriptionSet` learns `Unsupported` once rather than `narrow` having to know about it. Only
/// the book-implies-quotes overlap is the feed's business, and only where the venue declared it.
#[test]
fn book_supersedes_quotes_only_where_the_book_carries_them() {
    assert_eq!(
        feed(true).narrow(&StreamLabel::ALL),
        vec![StreamLabel::Trades, StreamLabel::Book, StreamLabel::Depth]
    );
    assert_eq!(feed(false).narrow(&StreamLabel::ALL), StreamLabel::ALL.to_vec());
}

/// A feed that chose `[Quotes]` asks for the quote stream and for nothing else, whatever was requested
/// (decision 0193: OANDA serves quotes alone, and a probe of any other stream is a refusal logged every tick
/// once the venue's stream ceiling is full); one that chose nothing keeps the whole request.
#[test]
fn a_quotes_only_feed_asks_for_quotes_and_nothing_else() {
    let quotes = || Some(vec![StreamLabel::Quotes]);
    assert_eq!(feed(false).streams(quotes()).narrow(&StreamLabel::ALL), vec![StreamLabel::Quotes]);
    assert_eq!(
        feed(true).streams(quotes()).narrow(&[StreamLabel::Trades, StreamLabel::Book]),
        Vec::<StreamLabel>::new()
    );
    assert_eq!(
        feed(false).streams(None).narrow(&StreamLabel::ALL),
        StreamLabel::ALL.to_vec(),
        "the default is untouched"
    );
}

/// **A subscription's chosen streams are the request ∩ the choice** (decision 0334), in the request's order, and the
/// book-carries-quotes rule still applies to what is left: a polymarket `book` beside `quotes` asks for the book
/// alone, which writes the derived quotes itself.
#[test]
fn the_chosen_streams_narrow_the_request_and_the_book_rule_still_applies() {
    let chosen = Some(vec![StreamLabel::Depth, StreamLabel::Quotes]);
    assert_eq!(
        feed(false).streams(chosen).narrow(&StreamLabel::ALL),
        vec![StreamLabel::Quotes, StreamLabel::Depth]
    );
    let both = Some(vec![StreamLabel::Quotes, StreamLabel::Book]);
    assert_eq!(feed(true).streams(both).narrow(&StreamLabel::ALL), vec![StreamLabel::Book]);
    let quotes = Some(vec![StreamLabel::Quotes, StreamLabel::Trades]);
    assert_eq!(
        feed(true).streams(quotes).narrow(&StreamLabel::ALL),
        vec![StreamLabel::Quotes, StreamLabel::Trades],
        "without book the quote pump is what was chosen"
    );
}

/// Without `Book`, the cheaper quote-only pump is exactly what was asked for.
#[test]
fn quotes_alone_survive_without_a_book() {
    assert_eq!(
        feed(true).narrow(&[StreamLabel::Quotes, StreamLabel::Trades]),
        vec![StreamLabel::Quotes, StreamLabel::Trades]
    );
}
