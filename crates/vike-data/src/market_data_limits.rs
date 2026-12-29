//! **The ONE market-data limits row** (`docs/decisions/0333-every-venues-market-data-runs-through-one-engine-and-every-book-seed-through-one-budget-per-ip.md`): what a
//! venue's market data may open, as numbers, never as a code path. The VALUES are
//! `crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `MARKET_DATA_LIMITS`, one row per venue, which both
//! daemons read; the engine that obeys them is `vike_bridge_core::data_client::bus::engine`, handed its venue's row
//! by the gatewayhub.
//!
//! **Why the type lives HERE.** Both the engine (`vike-bridge-core`, layer 25) and the table (`vike-gatewayhub-client`,
//! layer 25) must name it, so it sits below both; `vike-data` is the data-client contract's crate and is outside the
//! live core's normal closure, so a row edit fires no latency gate (`vike-venues` would: the reason the credentialed
//! limits never lived there, decision 0193 verdict 6).
//!
//! **One number decides sharing**: [`MarketDataLimits::streams_per_connection`], per [`MarketDataClass`]. `1` gives every
//! stream its own connection; `N > 1` lets streams of one class share a connection up to `N`, then the next opens. The
//! engine's ONE placement rule serves both, so a venue's mode is a one-number edit.

use std::time::Duration;

/// A class of market-data stream: its own pool of connections, with its own [`MarketDataLimits::streams_per_connection`].
/// A connection never carries two classes, so a reset touches one class of at most `N` symbols, and a top-of-book
/// reset costs no book re-seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MarketDataClass {
    /// Book diffs (the folded L2 book).
    Book,
    /// Top of book (binance's `bookTicker`, okx's `bbo-tbt`, quotes).
    Top,
    /// Trade prints.
    Trades,
    /// Bars and the venue's mark (with the funding a mark frame states).
    BarsMark,
}

impl MarketDataClass {
    /// Every class, in [`MarketDataClass::index`] order.
    pub const ALL: [MarketDataClass; 4] = [
        MarketDataClass::Book,
        MarketDataClass::Top,
        MarketDataClass::Trades,
        MarketDataClass::BarsMark,
    ];

    /// The class's place in [`MarketDataLimits::streams_per_connection`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            MarketDataClass::Book => 0,
            MarketDataClass::Top => 1,
            MarketDataClass::Trades => 2,
            MarketDataClass::BarsMark => 3,
        }
    }

    /// The class's word, in the engine's journal lines.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            MarketDataClass::Book => "book",
            MarketDataClass::Top => "top",
            MarketDataClass::Trades => "trades",
            MarketDataClass::BarsMark => "bars+mark",
        }
    }
}

/// Who opens a venue's market-data connection: a fact of the venue's protocol, not a mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarketDataOwnership {
    /// The engine dials and supervises it (watchdogs, backoff, pacing).
    Owned,
    /// The venue's exec side owns it (ctrader's actor, dukascopy's sidecar, ibkr's gateway session): the engine sends
    /// through the venue's handle and never dials it.
    Borrowed,
    /// The venue has no stream for the lane: the engine owns the poll's cadence.
    Poll,
}

/// How a stream joins an open connection: a fact of the venue's protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarketDataSubscribe {
    /// A subscribe message on the open connection.
    InPlace,
    /// The stream set is fixed at open (oanda's `instruments=`): the engine re-opens make-before-break.
    Reopen,
}

/// What re-seeds one book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarketDataSeed {
    /// No seed and no timer: a borrowed connection's book or quotes, which the exec side's own session keeps (a channel
    /// whose every frame is a whole book is a snapshot stream of any row on the engine: okx's `books5`, hyperliquid's
    /// `l2Book`, the binance family's `@depth20@100ms`).
    Snapshot,
    /// A REST snapshot spliced onto the held diffs, through the venue's per-IP seed gate. Its weight is the venue
    /// endpoint's own fact, beside the URL it builds.
    Rest,
    /// The book channel's re-subscribe on the open connection: the venue answers a subscribe with a whole-book
    /// frame, which seeds the book (a channel whose every frame is a whole book, okx's `books5`, re-seeds on each).
    Resubscribe,
}

/// A venue's stream ceiling for all holders together, and the shortest span between two stream opens across sessions
/// (decision 0193 verdict 6: the credentialed venues' limits, now two columns of the one row, same numbers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamCeiling {
    /// The most venue STREAMS the venue's data session holds at once, for all holders together. A stream is a
    /// tick-lane key (venue, symbol, lane): a bar lane polls REST and is not counted.
    pub max_streams: usize,
    /// The shortest span between two stream opens of the venue, across sessions. A daemon restart opens every key at
    /// once, and the venue limits NEW connections per second.
    pub min_open_spacing: Duration,
}

/// How fast the engine may send a venue's subscribe and unsubscribe messages: `messages` per `window`, ONE gate for
/// every connection of the venue's engine. A market-data fact of its own: never the venue's order-path rate row, so a
/// costly subscribe (deribit's 3,000 credits) never slows an order socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarketDataPacing {
    pub messages: usize,
    pub window: Duration,
}

/// How a venue's POLL paces (a route the venue reads by a request where it has no stream: fxcm's Offers table,
/// oanda's candles). One poll at a time per connection, and this quiet after each, end to start: the load on the venue
/// is one request every `every` at most, whatever the number of streams. A failed poll waits the venue's session
/// backoff instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarketDataPoll {
    /// The quiet after a poll before the next (fxcm's 2 s); a poll the venue paces itself (oanda's cadence per
    /// interval) says its own.
    pub every: Duration,
    /// The quiet after a poll whose every wanted symbol's market was closed (fxcm's 30 s): a newly wanted stream ends it,
    /// still `every` after the last poll.
    pub closed_every: Duration,
}

/// One venue's market-data limits (the module doc).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarketDataLimits {
    /// The venue's `vike_model::VENUES` slug.
    pub venue: &'static str,
    /// Who opens the connection.
    pub ownership: MarketDataOwnership,
    /// How a stream joins an open connection.
    pub subscribe: MarketDataSubscribe,
    /// Streams per connection, by [`MarketDataClass::index`]: `Some(1)` a connection per stream, `Some(n)` shared up to
    /// `n`, `None` a class the venue does not serve on this engine.
    pub streams_per_connection: [Option<usize>; 4],
    /// The most connections the venue allows (per IP or per key), every class together, and the exec side's own sockets
    /// where the venue counts them in the same ceiling (hyperliquid); `None`: the venue publishes none.
    pub max_connections: Option<usize>,
    /// The most subscriptions the venue allows on all those connections together (hyperliquid: 1,000 per IP, its
    /// exec side's included); `None`: the venue publishes none.
    pub max_subscriptions: Option<usize>,
    /// The stream ceiling both daemons count; `None`: none is counted.
    pub ceiling: Option<StreamCeiling>,
    /// The shortest span between two NEW connections the engine dials for the venue (zero: unpaced).
    pub dial_spacing: Duration,
    /// The most streams one in-place subscribe or unsubscribe message names.
    pub args_per_op: usize,
    /// The pace of those messages, the venue's connections together; `None`: unpaced (the venue meters none).
    pub subscribe_pacing: Option<MarketDataPacing>,
    /// What re-seeds a book.
    pub seed: MarketDataSeed,
    /// The window the timed re-seeds of one connection are gathered in: each book's phase is floored to a multiple
    /// of it, so the books of one window re-seed together, `args_per_op` a message (okx's 480 subscribe operations
    /// an hour per connection). Zero: every book on its own instant.
    pub reseed_window: Duration,
    /// The share of the venue's per-IP REST weight pool every book seed together may spend, in percent: the rest is
    /// left to orders, reconcile and history.
    pub seed_budget_percent: u32,
    /// How the venue's polled routes pace; `None`: the venue polls nothing (it streams every class).
    pub poll: Option<MarketDataPoll>,
}

impl MarketDataLimits {
    /// `class`'s streams per connection; `None` for a class the venue does not serve.
    #[must_use]
    pub const fn per_connection(&self, class: MarketDataClass) -> Option<usize> {
        self.streams_per_connection[class.index()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_class_has_its_own_place() {
        for (i, class) in MarketDataClass::ALL.into_iter().enumerate() {
            assert_eq!(class.index(), i, "{class:?}");
        }
    }
}
