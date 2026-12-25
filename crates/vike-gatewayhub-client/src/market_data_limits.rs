//! **The ONE market-data limits table** (`docs/decisions/0333-every-venues-market-data-runs-through-one-engine-and-every-book-seed-through-one-budget-per-ip.md`):
//! one [`MarketDataLimits`] row per venue, the row TYPE's own doc (`crates/vike-data/src/market_data_limits.rs`) says
//! what each column means. Both daemons read it: the gatewayhub hands a venue's row to the market-data engine
//! (`vike_bridge_core::data_client::bus::engine`) and to the credentialed session guard, the datahub's broker counts a
//! row's stream ceiling ([`crate::credentialed_limits::stream_limits_for`]). A value edit here fires no latency gate,
//! which is why the values live in this crate and not in `vike-venues` (decision 0193 verdict 6).
//!
//! **Every row is TODAY's behaviour written as numbers.** A venue lands on the engine with the numbers it ran with
//! before (a connection per stream where it had one), and sharing is switched on later by editing ONE number per venue
//! and class, measured. A venue's row joins this table with its move onto the engine; the credentialed venues' rows are
//! here already because their stream ceilings (`credentialed_limits`' named constants, the same numbers) are columns of
//! them.

use std::time::Duration;

use vike_data::market_data_limits::{
    MarketDataLimits, MarketDataOwnership, MarketDataPacing, MarketDataPoll, MarketDataSeed,
    MarketDataSubscribe,
};
use vike_venues::venue_rate_limits::{ASTER_SPOT, BINANCE_SPOT, VenueRateLimitsMeter};

/// A venue whose subscribe messages share its per-connection message cap (the binance family): the engine paces them
/// at that row's admitted rate, its spot row's (the stricter), for every connection together.
const fn pacing_of(meter: VenueRateLimitsMeter) -> Option<MarketDataPacing> {
    Some(MarketDataPacing { messages: meter.admitted(), window: meter.window() })
}

use crate::credentialed_limits::{CTRADER, DUKASCOPY, FXCM, IBKR, IG, OANDA};

/// The binance family's row shape at today's numbers: every subscription its own socket in all four classes (`1`), no
/// connection cap the venue publishes, no dial pacing (none ran before), one stream per in-place message paced at the
/// venue's spot message cap (`vike_venues::venue_rate_limits::BINANCE_SPOT`'s `websocket_sends`), and the REST depth
/// snapshot as the book's seed with a quarter of the per-IP weight pool for every seed together.
const BINANCE_FAMILY: MarketDataLimits = MarketDataLimits {
    venue: "binance",
    ownership: MarketDataOwnership::Owned,
    subscribe: MarketDataSubscribe::InPlace,
    streams_per_connection: [Some(1), Some(1), Some(1), Some(1)],
    max_connections: None,
    max_subscriptions: None,
    ceiling: None,
    dial_spacing: Duration::ZERO,
    args_per_op: 1,
    subscribe_pacing: pacing_of(BINANCE_SPOT.websocket_sends),
    seed: MarketDataSeed::Rest,
    seed_budget_percent: 25,
    reseed_window: Duration::ZERO,
    poll: None,
};

/// Binance (spot, USDⓈ-M, COIN-M): [`BINANCE_FAMILY`].
pub const BINANCE: MarketDataLimits = BINANCE_FAMILY;

/// Aster (spot, perp): the binance family's grammar, the same numbers today, its subscribes paced at its own spot
/// cap (5 a second, gated at 4: `vike_venues::venue_rate_limits::ASTER_SPOT`). The venue's own cap of 200 streams per
/// connection bounds the number this row may be raised to.
pub const ASTER: MarketDataLimits = MarketDataLimits {
    venue: "aster",
    subscribe_pacing: pacing_of(ASTER_SPOT.websocket_sends),
    ..BINANCE_FAMILY
};

/// Deribit (mainnet's public market data, every class): a connection per stream (`1`), as each lane had its own
/// socket, under the venue's 32 connections per IP; no dial pacing (none ran before). A subscribe names up to 20
/// channels (the venue publishes no limit: a start value, which counts only once a connection carries more than one
/// stream), and every subscribe and unsubscribe message goes at the SUBSCRIBE's rate: a `public/subscribe` costs 3,000
/// credits of the 10,000 the pool refills a second (3.3 a second, ending the session with 10028 past it), gated ~10 %
/// under at 9 per 3 s. That rate is this row's alone: the order socket keeps its own 18 a second
/// (`vike_venues::venue_rate_limits::DERIBIT`'s `websocket_sends`), never slowed by a market-data cost. A book seeds from its own
/// re-subscribe (the venue's snapshot frame), and only on a gap: its `prev_change_id` chain catches every dropped
/// frame, so no timer re-seeds it (the owner's «да» to the plan's question 4) and it spends no REST.
pub const DERIBIT: MarketDataLimits = MarketDataLimits {
    venue: "deribit",
    ownership: MarketDataOwnership::Owned,
    subscribe: MarketDataSubscribe::InPlace,
    streams_per_connection: [Some(1), Some(1), Some(1), Some(1)],
    max_connections: Some(32),
    max_subscriptions: None,
    ceiling: None,
    dial_spacing: Duration::ZERO,
    args_per_op: 20,
    subscribe_pacing: Some(MarketDataPacing { messages: 9, window: Duration::from_secs(3) }),
    seed: MarketDataSeed::Resubscribe,
    seed_budget_percent: 0,
    reseed_window: Duration::ZERO,
    poll: None,
};

/// Hyperliquid (each network's public market data): a connection per stream (`1`), as each lane had its own socket.
/// The venue allows 10 WebSocket connections and 1,000 subscriptions per IP, its exec side's user-data sockets
/// included, and those COUNT in the same budget (`vike_hyperliquid::feed::ip_budget`), so the engine refuses in words a
/// stream that would carry the IP past either. One subscription per message (the venue's `subscribe` names one), unpaced
/// (the venue's 2,000 messages a minute per IP was never gated); no dial pacing (none ran before). Every `l2Book` frame
/// is a whole book, which seeds the book on its own stream (a `Resubscribe` row's whole-book frame): no REST, no gap, no
/// timer.
pub const HYPERLIQUID: MarketDataLimits = MarketDataLimits {
    venue: "hyperliquid",
    ownership: MarketDataOwnership::Owned,
    subscribe: MarketDataSubscribe::InPlace,
    streams_per_connection: [Some(1), Some(1), Some(1), Some(1)],
    max_connections: Some(10),
    max_subscriptions: Some(1000),
    ceiling: None,
    dial_spacing: Duration::ZERO,
    args_per_op: 1,
    subscribe_pacing: None,
    seed: MarketDataSeed::Resubscribe,
    seed_budget_percent: 0,
    reseed_window: Duration::ZERO,
    poll: None,
};

/// Bybit (spot, linear, inverse) at today's numbers: a connection per stream (`1`) in every class (the top of book is
/// `orderbook.1`, a whole level-1 book every frame), no connection cap the venue publishes, no dial pacing (none ran
/// before). The book seeds on its own stream (`orderbook.<depth>`'s snapshot frame, re-subscribed in place, no REST);
/// a message names at most 10 topics (spot's published cap on one subscribe, held for every category).
pub const BYBIT: MarketDataLimits = MarketDataLimits {
    venue: "bybit",
    ownership: MarketDataOwnership::Owned,
    subscribe: MarketDataSubscribe::InPlace,
    streams_per_connection: [Some(1), Some(1), Some(1), Some(1)],
    max_connections: None,
    max_subscriptions: None,
    ceiling: None,
    dial_spacing: Duration::ZERO,
    args_per_op: 10,
    subscribe_pacing: None,
    seed: MarketDataSeed::Resubscribe,
    seed_budget_percent: 0,
    reseed_window: Duration::ZERO,
    poll: None,
};

/// OKX at today's numbers: a connection per stream (`1`) in every class (the candles ride the BUSINESS socket, the rest
/// the public one), no dial pacing (none ran before). The book seeds on its own stream (`books`' snapshot frame,
/// re-subscribed in place; `books5` is a whole book every frame). Its timed re-seeds are BATCHED: a connection's books
/// re-seed in 20 s windows, 100 instIds a message (the venue caps a message at 64 KB, not at a count), so 300 books on
/// one connection spend at most 432 of the venue's 480 subscribe operations an hour per connection (15 windows, each an
/// unsubscribe and a subscribe per 100 books, every 300 s), however the phases spread
/// (`crates/vike-bridge-core/src/data_client/bus/seed_tests.rs`'s
/// `windowed_phases_batch_three_hundred_re_seeds_inside_okxs_operation_budget`).
pub const OKX: MarketDataLimits = MarketDataLimits {
    venue: "okx",
    ownership: MarketDataOwnership::Owned,
    subscribe: MarketDataSubscribe::InPlace,
    streams_per_connection: [Some(1), Some(1), Some(1), Some(1)],
    max_connections: None,
    max_subscriptions: None,
    ceiling: None,
    dial_spacing: Duration::ZERO,
    args_per_op: 100,
    subscribe_pacing: None,
    seed: MarketDataSeed::Resubscribe,
    seed_budget_percent: 0,
    reseed_window: Duration::from_secs(20),
    poll: None,
};

/// Polymarket's market channel: up to 50 tokens a connection in each of its three classes (the book, the top, the
/// trades; no bars), as its shards carried them (`venue.polymarket.ws_tokens_per_socket`, read by the gatewayhub, sets
/// another number). The venue publishes NO cap on its `/ws/market` path (`docs.polymarket.com`'s rate limits: "No
/// application-level connection limit"); **measured from the Dublin host 2026-07-22: one socket subscribed to 500 token
/// ids delivered data for all 500** over 25 s (3,362 frames, no foreign `asset_id`, no error, no close), 200 the same.
/// 50 is an order of magnitude inside that, and bounds what one connection's drop gaps. A token joins and leaves an
/// open connection by message (one message names every token of an open, `args_per_op` 50), unpaced; a book seeds from
/// the snapshot its subscribe brings, with no timed re-seed (a `book` frame is a whole book after every trade).
pub const POLYMARKET: MarketDataLimits = MarketDataLimits {
    venue: "polymarket",
    ownership: MarketDataOwnership::Owned,
    subscribe: MarketDataSubscribe::InPlace,
    streams_per_connection: [Some(50), Some(50), Some(50), None],
    max_connections: None,
    max_subscriptions: None,
    ceiling: None,
    dial_spacing: Duration::ZERO,
    args_per_op: 50,
    subscribe_pacing: None,
    seed: MarketDataSeed::Resubscribe,
    seed_budget_percent: 0,
    reseed_window: Duration::ZERO,
    poll: None,
};

/// A credentialed venue whose quotes ride a connection its exec side owns: the engine borrows it (`max_connections` 1)
/// and every key it counts shares it.
const fn borrowed(
    venue: &'static str,
    ceiling: vike_data::market_data_limits::StreamCeiling,
) -> MarketDataLimits {
    MarketDataLimits {
        venue,
        ownership: MarketDataOwnership::Borrowed,
        subscribe: MarketDataSubscribe::InPlace,
        streams_per_connection: [None, Some(ceiling.max_streams), None, None],
        max_connections: Some(1),
        max_subscriptions: None,
        ceiling: Some(ceiling),
        dial_spacing: Duration::ZERO,
        args_per_op: 1,
        subscribe_pacing: None,
        seed: MarketDataSeed::Snapshot,
        seed_budget_percent: 0,
        reseed_window: Duration::ZERO,
        poll: None,
    }
}

/// A class a borrowed venue states no limit for and the day's code counted nothing of: the engine counts none.
const UNCOUNTED: usize = usize::MAX;

/// cTrader: the exec actor's one TCP socket per account carries spots and trend bars (no trades or book lane), the
/// engine borrowing it (`vike_ctrader::feed`). Today's numbers: the spot streams the quote keys ask for count against
/// the ceiling's thirty-two, and the trend-bar streams are UNCOUNTED, as they were (neither the vendor nor the proto
/// states a limit, and the session guard counted quote keys alone); the spots a bar key stands on count toward nothing.
pub const CTRADER_ROW: MarketDataLimits = MarketDataLimits {
    streams_per_connection: [None, Some(CTRADER.max_streams), None, Some(UNCOUNTED)],
    ..borrowed("ctrader", CTRADER)
};

/// The most subscriptions IG serves on one Lightstreamer connection (its streaming guide: 40); the link refuses the
/// 41st in words, never dials a second socket.
const IG_SUBSCRIPTIONS_PER_CONNECTION: usize = 40;

/// IG: the engine owns its one Lightstreamer link (decision 0202), quotes and candles on it (the venue's
/// `ONE_CONNECTION`), each class on its own number: the quotes' sixteen (`IG.max_streams`, the session guard's and the
/// datahub's ceiling, which counts quote keys only) and the candles' rest of IG's forty. One connection per key, since
/// a second may get the key suspended. No book and no seed.
pub const IG_ROW: MarketDataLimits = MarketDataLimits {
    ownership: MarketDataOwnership::Owned,
    streams_per_connection: [
        None,
        Some(IG.max_streams),
        None,
        Some(IG_SUBSCRIPTIONS_PER_CONNECTION - IG.max_streams),
    ],
    dial_spacing: IG.min_open_spacing,
    ..borrowed("ig", IG)
};

/// Alpaca at today's numbers: its market data authenticates (the account's OAuth Bearer), so the gatewayhub keeps one
/// engine per account. ONE connection per key per stream route (a second gets `406 connection limit exceeded`), bars,
/// quotes and trades of a route on it (the venue's `ONE_CONNECTION`), two routes (crypto, equities): two connections.
/// Every key of the route rides it, as every lane of the route's one socket did (no number of the venue's; a key a
/// frame); no subscribe pacing (none ran before), no dial pacing, no book and no seed.
pub const ALPACA_ROW: MarketDataLimits = MarketDataLimits {
    venue: "alpaca",
    ownership: MarketDataOwnership::Owned,
    subscribe: MarketDataSubscribe::InPlace,
    streams_per_connection: [None, Some(usize::MAX), Some(usize::MAX), Some(usize::MAX)],
    max_connections: Some(2),
    max_subscriptions: None,
    ceiling: None,
    dial_spacing: Duration::ZERO,
    args_per_op: 1,
    subscribe_pacing: None,
    seed: MarketDataSeed::Snapshot,
    seed_budget_percent: 0,
    reseed_window: Duration::ZERO,
    poll: None,
};

/// OANDA (one engine per account: its market data is credentialed): ONE chunked-HTTP pricing stream carries every
/// quote stream of the account, up to the ceiling's streams, and its instrument list is fixed at open, so a pair that
/// joins or leaves re-opens it make before break (`Reopen`), new dials the ceiling's spacing apart. Bars are a REST poll
/// (`Poll` pace: oanda paces each series itself, a twelfth of its interval, so the row's numbers are its floor), one
/// series a poll; no connection cap here, since a poll is no stream and the session guard counts the quote keys
/// against the ceiling as before.
pub const OANDA_ROW: MarketDataLimits = MarketDataLimits {
    ownership: MarketDataOwnership::Owned,
    subscribe: MarketDataSubscribe::Reopen,
    streams_per_connection: [None, Some(OANDA.max_streams), None, Some(1)],
    max_connections: None,
    dial_spacing: OANDA.min_open_spacing,
    poll: Some(MarketDataPoll {
        every: Duration::from_secs(5),
        closed_every: Duration::from_secs(60),
    }),
    ..borrowed("oanda", OANDA)
};

/// IBKR: the gateway session's one data connection (decision 0140), quotes only.
pub const IBKR_ROW: MarketDataLimits = borrowed("ibkr", IBKR);

/// Dukascopy: the JForex sidecar the exec client starts, quotes only.
pub const DUKASCOPY_ROW: MarketDataLimits = borrowed("dukascopy", DUKASCOPY);

/// FXCM: a poll of the Offers table on the account's reconcile session, quotes only (`vike_fxcm::feed`'s module doc):
/// one request at a time, two seconds of quiet after each whatever the number of pairs, half a minute while every held
/// pair's market reads closed (a weekend); its sixteen pairs on the one session (`max_connections` 1) are the cap.
pub const FXCM_ROW: MarketDataLimits = MarketDataLimits {
    ownership: MarketDataOwnership::Poll,
    poll: Some(MarketDataPoll {
        every: Duration::from_secs(2),
        closed_every: Duration::from_secs(30),
    }),
    ..borrowed("fxcm", FXCM)
};

// vike:new-venue:note do NOT give `{venue}` a row here by copying a neighbour: a row states the venue's DOCUMENTED caps (streams per connection for each class, connections, ownership, the seed, the subscribe pacing), which only a reading of the venue's documentation can give, so a generated row would be numbers nobody read. Add the row, and grow the array's length, in the PR that moves the venue's market data onto the one engine: crates/vike-gatewayhub-client/src/market_data_limits.rs's `MARKET_DATA_LIMITS`
/// The one table: every venue that has a row (the module doc says when a venue joins).
pub const MARKET_DATA_LIMITS: [MarketDataLimits; 14] = [
    BINANCE,
    ASTER,
    BYBIT,
    OKX,
    DERIBIT,
    HYPERLIQUID,
    POLYMARKET,
    CTRADER_ROW,
    IG_ROW,
    ALPACA_ROW,
    OANDA_ROW,
    IBKR_ROW,
    DUKASCOPY_ROW,
    FXCM_ROW,
];

/// `venue`'s row, `None` for a venue that has none yet.
#[must_use]
pub fn market_data_limits_for(venue: &str) -> Option<&'static MarketDataLimits> {
    MARKET_DATA_LIMITS.iter().find(|row| row.venue == venue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_data::market_data_limits::MarketDataClass;

    /// Every row is its own venue's, once, and a real one.
    #[test]
    fn every_row_is_a_venue_once() {
        for (i, row) in MARKET_DATA_LIMITS.iter().enumerate() {
            assert!(vike_model::VENUES.contains(&row.venue), "`{}` is not a venue", row.venue);
            assert!(
                !MARKET_DATA_LIMITS[..i].iter().any(|earlier| earlier.venue == row.venue),
                "`{}` has two rows",
                row.venue
            );
            assert_eq!(market_data_limits_for(row.venue), Some(row));
        }
    }

    /// The binance family lands on the engine with today's numbers: a connection per stream in every class.
    #[test]
    fn the_binance_family_runs_a_connection_per_stream_today() {
        for row in [BINANCE, ASTER] {
            for class in MarketDataClass::ALL {
                assert_eq!(row.per_connection(class), Some(1), "{} {class:?}", row.venue);
            }
            assert_eq!(row.seed, MarketDataSeed::Rest);
            assert_eq!(row.seed_budget_percent, 25, "{}: a quarter of the per-IP pool", row.venue);
            assert_eq!(row.ceiling, None, "{}: no ceiling is counted yet", row.venue);
        }
    }

    /// Bybit and OKX land on the engine with today's numbers: a connection per stream in every class, the book seeded
    /// on its own stream.
    #[test]
    fn bybit_and_okx_run_a_connection_per_stream_today() {
        for row in [BYBIT, OKX] {
            for class in MarketDataClass::ALL {
                assert_eq!(row.per_connection(class), Some(1), "{} {class:?}", row.venue);
            }
            assert_eq!(row.seed, MarketDataSeed::Resubscribe, "{}: no REST seed", row.venue);
            assert_eq!(row.seed_budget_percent, 0, "{}: no seed spends REST weight", row.venue);
        }
    }

    /// Deribit and hyperliquid land on the engine with today's numbers (a connection per stream in every class) under
    /// their venues' per-IP ceilings, seeded from the stream itself.
    #[test]
    fn deribit_and_hyperliquid_run_a_connection_per_stream_under_their_ip_ceilings() {
        for row in [DERIBIT, HYPERLIQUID] {
            for class in MarketDataClass::ALL {
                assert_eq!(row.per_connection(class), Some(1), "{} {class:?}", row.venue);
            }
            assert_eq!(row.seed_budget_percent, 0, "{}: no REST seed", row.venue);
        }
        assert_eq!((DERIBIT.max_connections, DERIBIT.max_subscriptions), (Some(32), None));
        assert_eq!(DERIBIT.seed, MarketDataSeed::Resubscribe);
        assert_eq!(
            (HYPERLIQUID.max_connections, HYPERLIQUID.max_subscriptions),
            (Some(10), Some(1000))
        );
        assert_eq!((HYPERLIQUID.seed, HYPERLIQUID.args_per_op), (MarketDataSeed::Resubscribe, 1));
    }

    /// **A subscribe is paced by the market-data row, never by an order-path row**: deribit's public subscribes go at
    /// the subscribe's 3,000-credit rate (9 per 3 s) while the venue's order-path row keeps its 18 a second; the binance
    /// family's go at its spot message cap.
    #[test]
    fn subscribes_are_paced_by_the_market_data_row() {
        let pacing =
            |messages, secs| Some(MarketDataPacing { messages, window: Duration::from_secs(secs) });
        assert_eq!(DERIBIT.subscribe_pacing, pacing(9, 3));
        let orders = vike_venues::venue_rate_limits::DERIBIT.websocket_sends;
        assert_eq!(
            (orders.admitted(), orders.window()),
            (18, Duration::from_secs(1)),
            "the order socket's"
        );
        assert_eq!(BINANCE.subscribe_pacing, pacing(4, 1));
        assert_eq!(ASTER.subscribe_pacing, pacing(4, 1), "aster spot's 5 a second, gated at 4");
        assert_eq!(HYPERLIQUID.subscribe_pacing, None);
    }

    /// IG and alpaca land on the engine with today's numbers: one connection per key (ig's link) or per stream route
    /// (alpaca's two), every class but the book on it, each on its own number (ig's forty together: IG's per
    /// connection), no seed.
    #[test]
    fn ig_and_alpaca_ride_one_connection_a_key_or_a_route() {
        assert_eq!(
            (IG_ROW.ownership, IG_ROW.max_connections),
            (MarketDataOwnership::Owned, Some(1))
        );
        assert_eq!(IG_ROW.per_connection(MarketDataClass::Book), None);
        assert_eq!(IG_ROW.per_connection(MarketDataClass::Trades), None);
        let (quotes, candles) = (
            IG_ROW.per_connection(MarketDataClass::Top).expect("quotes"),
            IG_ROW.per_connection(MarketDataClass::BarsMark).expect("candles"),
        );
        assert_eq!((quotes, quotes + candles), (IG.max_streams, IG_SUBSCRIPTIONS_PER_CONNECTION));
        assert_eq!(IG_ROW.ceiling, Some(IG), "the session guard's ceiling stays the column it was");
        assert_eq!(ALPACA_ROW.max_connections, Some(2), "one per route: crypto and equities");
        assert_eq!(ALPACA_ROW.per_connection(MarketDataClass::Book), None);
        for row in [IG_ROW, ALPACA_ROW] {
            assert_eq!(row.seed, MarketDataSeed::Snapshot, "{}: no book, no seed", row.venue);
        }
    }

    /// **The order side's pacing is untouched by the market-data engine** (decision 0333): neither ig's order path nor
    /// alpaca's paces anything of its own (their rate rows declare none, `vike_venues::venue_rate_limits`'s `IG` and
    /// `ALPACA`), and their market-data rows pace no subscribe either, so no market-data cost can reach an order call.
    #[test]
    fn the_order_sockets_request_pacing_is_unchanged_by_the_market_data_engine() {
        use vike_venues::venue_rate_limits::{ALPACA, IG as IG_RATES, VenueRateLimits};
        assert_eq!(IG_RATES, VenueRateLimits::NOT_DECLARED);
        assert_eq!(ALPACA, VenueRateLimits::NOT_DECLARED);
        assert_eq!((IG_ROW.subscribe_pacing, ALPACA_ROW.subscribe_pacing), (None, None));
    }

    /// **fxcm and dukascopy land on the engine with today's numbers** (decision 0333 step 7): fxcm a `Poll` of its
    /// sixteen pairs on one session, a request two seconds after the last and half a minute while every market is
    /// closed; dukascopy its sidecar's eight quotes, borrowed. Neither has a book, a seed or a connection to dial.
    #[test]
    fn fxcm_polls_at_its_old_cadence_and_dukascopy_borrows_its_sidecars_eight() {
        assert_eq!(FXCM_ROW.ownership, MarketDataOwnership::Poll);
        let pace = FXCM_ROW.poll.expect("a poll pace");
        assert_eq!(
            (pace.every, pace.closed_every),
            (Duration::from_secs(2), Duration::from_secs(30))
        );
        assert_eq!(DUKASCOPY_ROW.ownership, MarketDataOwnership::Borrowed);
        assert_eq!(DUKASCOPY_ROW.poll, None);
        for (row, cap) in [(FXCM_ROW, FXCM.max_streams), (DUKASCOPY_ROW, DUKASCOPY.max_streams)] {
            assert_eq!(row.streams_per_connection, [None, Some(cap), None, None], "{}", row.venue);
            assert_eq!(
                row.max_connections,
                Some(1),
                "{}: one session, so its cap is the symbols'",
                row.venue
            );
            assert_eq!(row.seed, MarketDataSeed::Snapshot, "{}", row.venue);
        }
    }

    /// OANDA lands on the engine with one pricing stream per account (every quote stream up to the ceiling, re-opened
    /// make before break, dials the ceiling's spacing apart) and a poll per bars series; no book, no trades, no
    /// connection cap (a poll is no stream).
    #[test]
    fn oanda_runs_one_pricing_stream_per_account_and_a_poll_per_series() {
        assert_eq!(
            (OANDA_ROW.ownership, OANDA_ROW.subscribe),
            (MarketDataOwnership::Owned, MarketDataSubscribe::Reopen)
        );
        assert_eq!(OANDA_ROW.per_connection(MarketDataClass::Top), Some(OANDA.max_streams));
        assert_eq!(OANDA_ROW.per_connection(MarketDataClass::BarsMark), Some(1));
        assert_eq!(OANDA_ROW.per_connection(MarketDataClass::Book), None);
        assert_eq!(OANDA_ROW.per_connection(MarketDataClass::Trades), None);
        assert_eq!(OANDA_ROW.max_connections, None);
        assert_eq!(OANDA_ROW.dial_spacing, OANDA.min_open_spacing);
        assert_eq!(OANDA_ROW.seed, MarketDataSeed::Snapshot);
        let pace =
            MarketDataPoll { every: Duration::from_secs(5), closed_every: Duration::from_secs(60) };
        assert_eq!(OANDA_ROW.poll, Some(pace));
    }

    /// Polymarket lands on the engine with its shards' number: 50 tokens a connection in each of its three classes,
    /// no bars, every token of an open in one message, the book seeded by its subscribe's snapshot.
    #[test]
    fn polymarket_carries_fifty_tokens_a_connection_in_each_of_its_classes() {
        for class in [MarketDataClass::Book, MarketDataClass::Top, MarketDataClass::Trades] {
            assert_eq!(POLYMARKET.per_connection(class), Some(50), "{class:?}");
        }
        assert_eq!(POLYMARKET.per_connection(MarketDataClass::BarsMark), None);
        assert_eq!((POLYMARKET.args_per_op, POLYMARKET.max_connections), (50, None));
        assert_eq!(
            (POLYMARKET.seed, POLYMARKET.subscribe),
            (MarketDataSeed::Resubscribe, MarketDataSubscribe::InPlace)
        );
        // The settings row that sets another number documents this one as its default.
        let field = vike_venues::venue_fields::venue_field(
            "polymarket",
            &vike_venues::venue_fields::WS_TOKENS_PER_SOCKET,
        )
        .expect("polymarket declares ws_tokens_per_socket");
        assert_eq!(field.default, "50");
    }

    /// A row's ceiling is the credentialed venue's named constant, the same numbers (decision 0193 verdict 6).
    #[test]
    fn the_credentialed_ceilings_are_columns_of_the_one_table() {
        for (venue, ceiling) in [
            ("ctrader", CTRADER),
            ("ig", IG),
            ("oanda", OANDA),
            ("ibkr", IBKR),
            ("dukascopy", DUKASCOPY),
            ("fxcm", FXCM),
        ] {
            assert_eq!(market_data_limits_for(venue).and_then(|row| row.ceiling), Some(ceiling));
        }
    }
}
