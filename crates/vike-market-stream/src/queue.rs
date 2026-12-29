//! The per-session BOUNDED outgoing queue, and the overflow policy that makes a laggard's losses honest.
//!
//! # Why this is not the market data mailbox
//!
//! `crates/vike-datahub/src/market_data/mailbox.rs`'s `MarketDataMailbox` is the model. It was re-implemented here, not
//! imported, because both crates were layer 65 and `crates/vike-ops/tests/architecture/layer_gate.rs`
//! refuses an edge between siblings; the queue now sits below both (the data-plane tier, decision 0167).
//! The mailbox does NOT move onto it: the twin test (`crates/vike-datahub/src/market_data/mailbox_twin_tests.rs`)
//! shows the two policies differ, and the owner ruled on 2026-11-15 to keep the mailbox its own queue.
//! The shape is borrowed (bytes first and frames second, a reserved control lane that is never
//! evicted, supersede only where the contract says it is not a loss, a gap synthesized by the WRITER
//! immediately before the next post-hole frame) and the policy is this wire's own: the
//! lossless / conflatable / control split the sink's documented contracts draw
//! (`crates/vike-data/src/live.rs`'s `DataClientSink`).
//!
//! # The three classes, and what each does on overflow
//!
//! | class | verbs | on overflow |
//! |---|---|---|
//! | lossless | `Seed`, `BarClose`, `Quote`, `Trade`, `Book`, `BookDelta` (and `Depth` on a lane a subscriber raised) | **evict the OLDEST queued frame of the pushing key** (the key that is filling the queue pays) when it has older frames queued, else the globally oldest lossless frame; a frame bigger than the whole bound is refused alone; every eviction is counted and OWES a `Gap` |
//! | conflatable | `Forming`, `Mark`, `BarCloseTick`, `Funding`, `Depth` (unless raised) | **supersede the unsent frame of that slot** - by the sink's own contract latest-wins is not a loss. The slot is `(k, verb)` and, for `Forming`, the bar INTERVAL as well: a forming bar is latest-wins per `(symbol, interval)`, and one symbol key carries every interval, so a 5m snapshot must never supersede an unsent 1m one |
//! | control | `SubscribeOk`, `SubscribeError`, `Key`, `Status`, `Delay`, `DataClientSinkDelivery` | **never evicted**; a separate bound; if even it cannot be filled the session is closed (`ControlLaneOverflow`) |
//!
//! `Gap` and `Heartbeat` and `Bye` are not queued at all: the writer synthesizes them.
//!
//! # A subscriber can RAISE a class (`Depth`), and a raise is the lossless rule whole
//!
//! The table above is each verb's OWN class (`vike_data::delivery`'s, read through [`StreamQueueVerb::base`]).
//! A subscriber that cannot take a superseded frame (a recorder writing `l2_snapshot` rows into a
//! tape) declares a FLOOR for a key's lane ([`StreamQueue::set_floor`]); the class a `(k, verb)` runs at is
//! the stronger of its own and the floor, and only a verb with a wire name ([`StreamQueueVerb::gap_verb`]) can be
//! raised. Today that is `Depth`: with its floor at lossless a depth frame is queued, evicted, numbered
//! and disclosed exactly as a `Quote` is. ⚠ **Not "stop superseding"**: a depth frame that survives but
//! is still conflatable by position would make room by evicting lossless quotes and trades, so the
//! raised verb joins the lossless index, the ledger and the `Gap` machinery in full.
//!
//! The class is decided PER FRAME when it is pushed and travels with the entry (`Entry::lossless`), so a
//! change never re-files a frame already queued: a conflatable depth frame queued before a raise is
//! still superseded by a later conflatable one and still counted as such, a lossless one queued before
//! a relax is still evictable with a `Gap`. The change itself is announced in the control lane's
//! emission order ([`StreamQueueControl::Delivery`]), which is what lets the receiver restart its `seq` check at
//! exactly the frame where the rule changed.
//!
//! # `seq` is assigned BEFORE any drop decision
//!
//! Every data frame takes the next number of its `(k, verb)` sequence the instant it is pushed, so a
//! hole in the numbers IS the loss, and nothing downstream can renumber it away. Sequences start at 1,
//! so `0` is "nothing delivered yet". The six lossless verbs are continuous on the wire except across a
//! `Gap`; the four conflatable verbs may skip, which is not a loss.
//!
//! # A `Gap` rides the first POST-HOLE frame, and the tail is flushed
//!
//! An eviction records a hole in a per-`(k, verb)` ledger, not a queued frame, so the marker lands
//! exactly between the last frame delivered before the hole and the first surviving frame after it -
//! never ahead of queued frames that precede the hole (the `CTRL`-lane defect the market data mailbox's module doc
//! rejects). A hole with NO surviving frame after it (the newest frames were the ones dropped) is
//! disclosed as soon as the queue has nothing else for that `(k, verb)`: `StreamQueue::tail_gaps` hands the
//! writer a `Gap` whose `to_sequence` is the number the NEXT frame will carry, so the consumer learns of the
//! loss when the writer goes idle and not only when more data happens to arrive.
//!
//! # A `Gap` carries WHEN the hole opens
//!
//! The consumer files its `GapStart` under a time, and replay orders rows by `(ts, seq)`
//! (`crates/vike-store/src/datafusion_hist/codec/book.rs`'s `sort_key`; the recorder's marker has `seq`
//! 0 and lands under `at_timestamp_ms`). A marker stamped with the CLIENT's arrival clock would sort after
//! every survivor still queued behind a slow reader and un-anchor the replayed book too late. So the
//! ledger remembers the stamp of every frame it delivers and the first lost frame's stamp, and a `Gap`
//! names `from_timestamp_ms`: the last delivered frame's stamp, or with none delivered the first lost
//! frame's. A payload with no stamp of its own (`StreamQueuePayload::Book`) is stamped with the daemon's clock
//! when it is pushed.
//!
//! # One ordered sequence, and a held key
//!
//! The classes share one emission order (a stamp per entry), so a `Status` is never delivered ahead of
//! the data queued before it and a superseding frame takes the POSITION of its own emission (a
//! `Forming` snapshot of bar t+1 never overtakes the `BarClose` of bar t). The one exception is the
//! HELD key: a key a `Subscribe` is still starting ([`StreamQueue::hold`]) has its frames queued but not
//! delivered until the writer dequeues that key's `SubscribeOk`, which is what makes "`SubscribeOk` before any frame
//! carrying that `k`" true even when a venue client emits a seed from inside `subscribe_*`.
//!
//! # The books are found by NUMBER
//!
//! Everything kept per key and per `(k, verb)` (its numbers, floor, ledger, queued lossless frames, conflatable slots
//! and the name the sink bound) is one `KeyRow`, holding one `VerbRow` per verb at the verb's index. The sink holds
//! each key as a [`StreamQueueKey`] (its wire id and its row, from [`StreamQueue::bind`]), so a frame it pushes finds
//! its books by index and hashes nothing; a queued entry carries its row. ⚠ **A row is reused, a wire id never is.**
//! The id is the sink's (`crates/vike-market-stream/src/sink.rs`'s `alloc_k` counts up and never hands one out twice:
//! the receiver's `crates/vike-market-stream/src/market.rs`'s `Keys` and its keyed ticks rest on it), while a freed
//! key's row goes back to a free list, so the table is as big as the most keys held at once, whatever the churn. The
//! methods named by `k` (the tests', and the control path's) reach the row through `StreamQueue::row_of`.
//!
//! # Entries stay where they were queued
//!
//! A queued entry is written once into a slot of `StreamQueue::entries` and leaves it once; nothing moves it in between.
//! The emission order is a ring of handles (`StreamQueue::order`: the stamp and the slot), and the lossless entries
//! have a second ring in the same order whose front is the globally oldest one (the eviction's victim). An entry
//! that leaves from the middle (superseded, evicted, purged) leaves its handle behind until the handle reaches the
//! front; a ring that holds more than `2 × queued + RING_SLACK` handles is compacted at once. **That is the bound**,
//! held while a key is HELD at the front for its subscription and while the writer takes nothing at all: a ring is
//! never longer than twice the queue's own bounds plus `RING_SLACK`, and `entries` never holds more slots than the
//! most entries queued at once. At the bound nothing is dropped and no order changes: one pass keeps the live
//! handles in their order. `queue_tests.rs`'s `the_order_ring_stays_bounded_while_a_key_is_held` and
//! `the_order_ring_stays_bounded_while_the_writer_takes_nothing` pin it.
//!
//! # A frame is small to move
//!
//! A payload is moved from the sink into the queue and out to the writer, and every move of a value over 128 bytes is
//! a `memmove` call where a smaller one is a few register moves. The rare large payloads are therefore boxed (a
//! `Bar`, an `L2BookUpdate`, a `FundingRate`), so a quote no longer travels in a payload sized for a bar.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::BuildHasherDefault;
use std::sync::Arc;

use vike_data::delivery::{DataClientSinkDelivery, DataClientSinkVerb, lane_verbs, stronger};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{
    Bar, FundingRate, L2Book, L2BookLevel, L2BookUpdate, Symbol, TickQuote, TickTrade, WordHash,
};
use vike_model::{StreamDelay, StreamLabel, StreamStatus};

use crate::wire::{StreamDown, StreamGapVerb, StreamSubscriptionErrorKind, StreamWordWire};

/// The eleven sequenced data verbs of a stream (the fourteen framed sink verbs less `stream_status` and
/// `data_delay`, which ride the control lane, and `fill_bars`, which takes `close_bar`'s sequence;
/// `top_of_book_tick` is never framed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StreamQueueVerb {
    /// `seed_bars`. Lossless.
    Seed,
    /// `close_bar`. Lossless.
    BarClose,
    /// `forming_bar`. Conflatable.
    Forming,
    /// `mark_tick`. Conflatable.
    Mark,
    /// `bar_close_tick`. Conflatable.
    BarCloseTick,
    /// `l2_snapshot`. Conflatable, and lossless on a lane a subscriber raised ([`StreamQueue::set_floor`]).
    Depth,
    /// `quote`. Lossless.
    Quote,
    /// `trade`. Lossless.
    Trade,
    /// `book`. Lossless.
    Book,
    /// `book_update`. Lossless.
    BookDelta,
    /// `funding`. Conflatable. ⚠ The LAST variant: `VERBS` counts from it, so a new verb goes before it.
    Funding,
}

/// How many [`StreamQueueVerb`]s there are: a `KeyRow` holds a `VerbRow` for each, at `StreamQueueVerb::index`.
const VERBS: usize = StreamQueueVerb::Funding as usize + 1;

impl StreamQueueVerb {
    /// The verb's place in a `KeyRow`.
    const fn index(self) -> usize {
        self as usize
    }

    /// Every verb that CAN be lossless: the six whose own class is, and `Depth`, which a subscriber may
    /// raise. Exactly the verbs [`StreamQueueVerb::gap_verb`] names.
    pub const GAPPABLE: [StreamQueueVerb; 7] = [
        StreamQueueVerb::Seed,
        StreamQueueVerb::BarClose,
        StreamQueueVerb::Quote,
        StreamQueueVerb::Trade,
        StreamQueueVerb::Book,
        StreamQueueVerb::BookDelta,
        StreamQueueVerb::Depth,
    ];

    /// The sink verb this queue verb is a frame of. Exhaustive: a queue verb is a role in the
    /// `vike_data::delivery` table, and the table is where its class is read from.
    pub const fn sink_verb(self) -> DataClientSinkVerb {
        match self {
            StreamQueueVerb::Seed => DataClientSinkVerb::SeedBars,
            StreamQueueVerb::BarClose => DataClientSinkVerb::CloseBar,
            StreamQueueVerb::Forming => DataClientSinkVerb::FormingBar,
            StreamQueueVerb::Mark => DataClientSinkVerb::MarkTick,
            StreamQueueVerb::BarCloseTick => DataClientSinkVerb::BarCloseTick,
            StreamQueueVerb::Depth => DataClientSinkVerb::L2Snapshot,
            StreamQueueVerb::Quote => DataClientSinkVerb::Quote,
            StreamQueueVerb::Trade => DataClientSinkVerb::Trade,
            StreamQueueVerb::Book => DataClientSinkVerb::Book,
            StreamQueueVerb::BookDelta => DataClientSinkVerb::BookUpdate,
            StreamQueueVerb::Funding => DataClientSinkVerb::Funding,
        }
    }

    /// The queue verb of a sink verb, `None` for the two control verbs (`stream_status`, `data_delay`),
    /// which are not sequenced data frames, and for `top_of_book_tick`, which no tube carries. Exhaustive.
    pub const fn from_sink_verb(verb: DataClientSinkVerb) -> Option<StreamQueueVerb> {
        match verb {
            // A trade-count verb rides its time twin's frame, its close beside the bar.
            DataClientSinkVerb::SeedBars | DataClientSinkVerb::SeedCountBars => {
                Some(StreamQueueVerb::Seed)
            }
            // ...and so does a fill: one number of its series' close sequence, ordered and holed with the closes.
            DataClientSinkVerb::CloseBar
            | DataClientSinkVerb::CloseCountBar
            | DataClientSinkVerb::FillBars => Some(StreamQueueVerb::BarClose),
            DataClientSinkVerb::FormingBar => Some(StreamQueueVerb::Forming),
            DataClientSinkVerb::MarkTick => Some(StreamQueueVerb::Mark),
            DataClientSinkVerb::BarCloseTick => Some(StreamQueueVerb::BarCloseTick),
            DataClientSinkVerb::L2Snapshot => Some(StreamQueueVerb::Depth),
            DataClientSinkVerb::Quote => Some(StreamQueueVerb::Quote),
            DataClientSinkVerb::Trade => Some(StreamQueueVerb::Trade),
            DataClientSinkVerb::Book => Some(StreamQueueVerb::Book),
            DataClientSinkVerb::BookUpdate => Some(StreamQueueVerb::BookDelta),
            DataClientSinkVerb::Funding => Some(StreamQueueVerb::Funding),
            DataClientSinkVerb::StreamStatus | DataClientSinkVerb::DataDelay => None,
            // The tradehub price tap's in-process top of book (decision 0208's amendment): never a tube frame.
            DataClientSinkVerb::TopOfBookTick => None,
        }
    }

    /// The verb's own class, before any subscriber's floor: `vike_data::delivery`'s table, the one
    /// every tube reads.
    pub const fn base(self) -> DataClientSinkDelivery {
        self.sink_verb().base()
    }

    /// The wire's name for a verb that can be lossless, `None` for one that never is. Exhaustive.
    /// ⚠ `Some` does not say the verb IS lossless on a given key (`Depth` is not, until a subscriber
    /// raises it): the class of a key is [`StreamQueue::is_lossless`].
    pub const fn gap_verb(self) -> Option<StreamGapVerb> {
        match self {
            StreamQueueVerb::Seed => Some(StreamGapVerb::Seed),
            StreamQueueVerb::BarClose => Some(StreamGapVerb::BarClose),
            StreamQueueVerb::Quote => Some(StreamGapVerb::Quote),
            StreamQueueVerb::Trade => Some(StreamGapVerb::Trade),
            StreamQueueVerb::Book => Some(StreamGapVerb::Book),
            StreamQueueVerb::BookDelta => Some(StreamGapVerb::BookDelta),
            StreamQueueVerb::Depth => Some(StreamGapVerb::Depth),
            StreamQueueVerb::Forming
            | StreamQueueVerb::Mark
            | StreamQueueVerb::BarCloseTick
            | StreamQueueVerb::Funding => None,
        }
    }
}

/// What a data frame carries, kept TYPED in the queue so the writer thread (not the venue pump)
/// builds and serializes the frame.
#[derive(Debug)]
pub enum StreamQueuePayload {
    /// `seed_bars`, and `seed_count_bars` with its closes.
    Seed {
        /// The bar interval.
        interval: BarInterval,
        /// The seed, ts-ascending.
        bars: Vec<Bar>,
        /// A trade-count seed's closes, index for index; empty for a time seed.
        closes: Vec<i64>,
    },
    /// `close_bar`, and `close_count_bar` with its close.
    BarClose {
        /// The bar interval.
        interval: BarInterval,
        /// The closed bar, boxed with the other large payloads (the module doc's "A frame is small to move").
        bar: Box<Bar>,
        /// A trade-count bar's close; `None` for a time bar.
        close_ms: Option<i64>,
    },
    /// `fill_bars`, on the `BarClose` verb's sequence (one number for the whole fill).
    BarFill {
        /// The bar interval.
        interval: BarInterval,
        /// The missed closes, oldest first.
        bars: Vec<Bar>,
    },
    /// `forming_bar`.
    Forming {
        /// The bar interval.
        interval: BarInterval,
        /// The latest snapshot, boxed.
        bar: Box<Bar>,
    },
    /// `mark_tick`.
    Mark {
        /// The mark price.
        price: f64,
        /// The stamp, epoch-ms.
        timestamp: i64,
    },
    /// `bar_close_tick`.
    BarCloseTick {
        /// The candle-close price.
        price: f64,
        /// The stamp, epoch-ms.
        timestamp: i64,
    },
    /// `l2_snapshot`.
    Depth {
        /// The feed's price grid, `0.0` when unknown.
        tick_size: f64,
        /// Bids, best first.
        bids: Vec<L2BookLevel>,
        /// Asks, best first.
        asks: Vec<L2BookLevel>,
        /// The venue/receipt stamp, epoch-ms.
        timestamp: i64,
    },
    /// `quote`.
    Quote(TickQuote),
    /// `trade`.
    Trade(TickTrade),
    /// `book`. Held behind the feed's own `Arc` until the writer clones it into the frame, so the
    /// copy is the writer thread's cost and not the pump's.
    Book(Arc<L2Book>),
    /// `book_update`, boxed (its frame, `StreamDown::BookDelta`, holds it boxed too).
    BookDelta(Box<L2BookUpdate>),
    /// `funding`, boxed.
    Funding(Box<FundingRate>),
}

/// A rough per-frame fixed cost (tags, the key, the sequence number, queue bookkeeping) added to every
/// payload's size. A bound, not a measurement.
const FRAME_OVERHEAD: usize = 96;

impl StreamQueuePayload {
    /// The verb this payload is a frame of.
    pub fn verb(&self) -> StreamQueueVerb {
        match self {
            StreamQueuePayload::Seed { .. } => StreamQueueVerb::Seed,
            StreamQueuePayload::BarClose { .. } | StreamQueuePayload::BarFill { .. } => {
                StreamQueueVerb::BarClose
            }
            StreamQueuePayload::Forming { .. } => StreamQueueVerb::Forming,
            StreamQueuePayload::Mark { .. } => StreamQueueVerb::Mark,
            StreamQueuePayload::BarCloseTick { .. } => StreamQueueVerb::BarCloseTick,
            StreamQueuePayload::Depth { .. } => StreamQueueVerb::Depth,
            StreamQueuePayload::Quote(_) => StreamQueueVerb::Quote,
            StreamQueuePayload::Trade(_) => StreamQueueVerb::Trade,
            StreamQueuePayload::Book(_) => StreamQueueVerb::Book,
            StreamQueuePayload::BookDelta(_) => StreamQueueVerb::BookDelta,
            StreamQueuePayload::Funding(_) => StreamQueueVerb::Funding,
        }
    }

    /// What the queue's byte bound counts this frame as: its in-memory size, not its JSON size. A tick's
    /// symbol is an interned `vike_marketdata::Symbol` (one pointer, no heap of its own), so a quote or a
    /// trade costs its row's size alone.
    pub fn cost(&self) -> usize {
        use std::mem::size_of;
        FRAME_OVERHEAD
            + match self {
                StreamQueuePayload::Seed { bars, closes, .. } => {
                    bars.len() * size_of::<Bar>() + closes.len() * size_of::<i64>()
                }
                StreamQueuePayload::BarFill { bars, .. } => bars.len() * size_of::<Bar>(),
                StreamQueuePayload::BarClose { .. } | StreamQueuePayload::Forming { .. } => {
                    size_of::<Bar>()
                }
                StreamQueuePayload::Mark { .. } | StreamQueuePayload::BarCloseTick { .. } => 0,
                StreamQueuePayload::Depth { bids, asks, .. } => {
                    (bids.len() + asks.len()) * size_of::<L2BookLevel>()
                }
                StreamQueuePayload::Quote(_) => size_of::<TickQuote>(),
                StreamQueuePayload::Trade(_) => size_of::<TickTrade>(),
                StreamQueuePayload::Book(b) => {
                    (b.bid_levels() + b.ask_levels()) * (size_of::<L2BookLevel>() + 16)
                }
                StreamQueuePayload::BookDelta(u) => {
                    size_of::<L2BookUpdate>()
                        + (u.bids.len() + u.asks.len()) * size_of::<L2BookLevel>()
                        + u.symbol.len()
                }
                StreamQueuePayload::Funding(f) => size_of::<FundingRate>() + f.symbol.len(),
            }
    }

    /// The stream word a `Gap` over this payload's verb names: the interval for a bar verb, the lane
    /// for a tick verb. (Meaningful for the six lossless verbs.)
    pub fn stream(&self) -> StreamWordWire {
        match self {
            StreamQueuePayload::Seed { interval, .. }
            | StreamQueuePayload::BarClose { interval, .. }
            | StreamQueuePayload::BarFill { interval, .. }
            | StreamQueuePayload::Forming { interval, .. } => StreamWordWire::Bar(*interval),
            StreamQueuePayload::Quote(_) => StreamWordWire::Lane(StreamLabel::Quotes),
            StreamQueuePayload::Trade(_) => StreamWordWire::Lane(StreamLabel::Trades),
            StreamQueuePayload::Book(_) | StreamQueuePayload::BookDelta(_) => {
                StreamWordWire::Lane(StreamLabel::Book)
            }
            StreamQueuePayload::Depth { .. } => StreamWordWire::Lane(StreamLabel::Depth),
            StreamQueuePayload::Mark { .. }
            | StreamQueuePayload::BarCloseTick { .. }
            | StreamQueuePayload::Funding(_) => StreamWordWire::Link,
        }
    }

    /// The stamp (epoch-ms) the frame's own payload carries, `None` for the folded `Book` (an
    /// `L2Book` has no time). A seed is stamped by its newest bar; one with no bars has none.
    pub fn stamp(&self) -> Option<i64> {
        match self {
            StreamQueuePayload::Seed { bars, .. } | StreamQueuePayload::BarFill { bars, .. } => {
                bars.last().map(|b| b.timestamp)
            }
            StreamQueuePayload::BarClose { bar, .. } | StreamQueuePayload::Forming { bar, .. } => {
                Some(bar.timestamp)
            }
            StreamQueuePayload::Mark { timestamp: ts, .. }
            | StreamQueuePayload::BarCloseTick { timestamp: ts, .. }
            | StreamQueuePayload::Depth { timestamp: ts, .. } => Some(*ts),
            StreamQueuePayload::Quote(q) => Some(q.timestamp),
            StreamQueuePayload::Trade(t) => Some(t.timestamp),
            StreamQueuePayload::Book(_) => None,
            StreamQueuePayload::BookDelta(u) => Some(u.timestamp),
            StreamQueuePayload::Funding(f) => Some(f.timestamp),
        }
    }

    /// The sub-dimension of this payload's conflation slot: the bar interval for a `Forming` snapshot
    /// (latest-wins per `(symbol, interval)`), `None` for every verb whose slot is just `(k, verb)`.
    /// Exhaustive: a new conflatable verb must say whether its key carries a dimension.
    fn slot_dimension(&self) -> Option<BarInterval> {
        match self {
            StreamQueuePayload::Forming { interval, .. } => Some(*interval),
            StreamQueuePayload::Seed { .. }
            | StreamQueuePayload::BarClose { .. }
            | StreamQueuePayload::BarFill { .. }
            | StreamQueuePayload::Mark { .. }
            | StreamQueuePayload::BarCloseTick { .. }
            | StreamQueuePayload::Depth { .. }
            | StreamQueuePayload::Quote(_)
            | StreamQueuePayload::Trade(_)
            | StreamQueuePayload::Book(_)
            | StreamQueuePayload::BookDelta(_)
            | StreamQueuePayload::Funding(_) => None,
        }
    }

    /// Whether every float the frame carries is finite. A non-finite `f64` serializes to `null` and
    /// the client cannot decode the frame (it ends the session), so the sink refuses such a row
    /// instead of sending it - and discloses it when it is a lossless one.
    pub fn is_finite(&self) -> bool {
        let bar_ok = |b: &Bar| {
            b.open.is_finite()
                && b.high.is_finite()
                && b.low.is_finite()
                && b.close.is_finite()
                && b.volume.is_finite()
        };
        let levels_ok =
            |l: &[L2BookLevel]| l.iter().all(|x| x.price.is_finite() && x.qty.is_finite());
        match self {
            StreamQueuePayload::Seed { bars, .. } | StreamQueuePayload::BarFill { bars, .. } => {
                bars.iter().all(bar_ok)
            }
            StreamQueuePayload::BarClose { bar, .. } | StreamQueuePayload::Forming { bar, .. } => {
                bar_ok(bar.as_ref())
            }
            StreamQueuePayload::Mark { price: px, .. }
            | StreamQueuePayload::BarCloseTick { price: px, .. } => px.is_finite(),
            StreamQueuePayload::Depth { tick_size, bids, asks, .. } => {
                tick_size.is_finite() && levels_ok(bids) && levels_ok(asks)
            }
            StreamQueuePayload::Quote(q) => {
                q.bid.is_finite()
                    && q.ask.is_finite()
                    && q.bid_size.is_finite()
                    && q.ask_size.is_finite()
            }
            StreamQueuePayload::Trade(t) => t.price.is_finite() && t.size.is_finite(),
            // The whole folded state: the grid AND every resting quantity, read through `top_n` over
            // every level (the book's maps are private to `vike-marketdata`, whose published surface
            // this daemon does not widen: it sits in the latency-measured closure). One non-finite
            // level would serialize as `null`, and a client that cannot decode a frame ends its
            // session, so the book is refused as a hole instead and the NEXT book (the next fold)
            // crosses.
            StreamQueuePayload::Book(b) => {
                let (bids, asks) = b.top_n(b.bid_levels().max(b.ask_levels()));
                b.tick_size.is_finite() && levels_ok(&bids) && levels_ok(&asks)
            }
            StreamQueuePayload::BookDelta(u) => {
                u.tick_size.is_finite() && levels_ok(&u.bids) && levels_ok(&u.asks)
            }
            StreamQueuePayload::Funding(f) => {
                f.rate.is_finite() && f.predicted.is_none_or(f64::is_finite)
            }
        }
    }
}

/// A control frame: carried in order, never evicted.
#[derive(Debug)]
pub enum StreamQueueControl {
    /// The stream started. Dequeuing it RELEASES a held key.
    SubscribeOk {
        /// The client's subscription id.
        sid: u64,
        /// The key the symbol is bound to.
        k: u32,
    },
    /// The stream did not start.
    SubscribeError {
        /// The client's subscription id.
        sid: u64,
        /// Why.
        err: StreamSubscriptionErrorKind,
    },
    /// Bind `k` to `symbol` without a subscription.
    Key {
        /// The key.
        k: u32,
        /// The venue's own spelling.
        symbol: String,
    },
    /// `stream_status`.
    Status {
        /// The key.
        k: u32,
        /// Which lane.
        stream: StreamWordWire,
        /// The transition, verbatim.
        status: StreamStatus,
    },
    /// `data_delay`.
    Delay {
        /// The key.
        k: u32,
        /// Which lane.
        stream: StreamWordWire,
        /// The label, verbatim.
        delay: StreamDelay,
    },
    /// The class of a key's lane changed (a subscriber raised or relaxed it): queued in the control
    /// lane's emission order, so it lands between the frames queued under the old class and the ones
    /// queued under the new ([`StreamDown::Delivery`]).
    Delivery {
        /// The key.
        k: u32,
        /// The lane whose class changed.
        lane: StreamLabel,
        /// The lane's class from here on.
        class: DataClientSinkDelivery,
    },
    /// The datahub recorded a grid change of `venue` ([`StreamDown::GridMoved`]): bound to no key.
    GridMoved {
        /// The venue.
        venue: vike_model::Venue,
        /// The symbols whose rows moved; empty: every symbol of the venue.
        symbols: Vec<String>,
        /// When, epoch ms.
        stamp: i64,
    },
}

/// One queued frame.
#[derive(Debug)]
pub enum StreamQueueItem {
    /// A sequenced data frame.
    Data {
        /// The key.
        k: u32,
        /// The `(k, verb)` sequence number.
        sequence: u64,
        /// The payload.
        payload: StreamQueuePayload,
    },
    /// A control frame.
    Control(StreamQueueControl),
}

impl StreamQueueItem {
    /// The key a frame carries, for the held-key rule and a purge. `SubscribeOk`, `SubscribeError` and `Key` are
    /// not "frames carrying a key" in that sense: the first releases it and the others bind it.
    fn key(&self) -> Option<u32> {
        match self {
            StreamQueueItem::Data { k, .. } => Some(*k),
            StreamQueueItem::Control(
                StreamQueueControl::Status { k, .. }
                | StreamQueueControl::Delay { k, .. }
                | StreamQueueControl::Delivery { k, .. },
            ) => Some(*k),
            StreamQueueItem::Control(
                StreamQueueControl::SubscribeOk { .. }
                | StreamQueueControl::SubscribeError { .. }
                | StreamQueueControl::Key { .. }
                | StreamQueueControl::GridMoved { .. },
            ) => None,
        }
    }

    /// The wire frame. Done by the WRITER, outside the queue's lock.
    pub fn into_frame(self) -> StreamDown {
        match self {
            StreamQueueItem::Data { k, sequence: seq, payload } => match payload {
                StreamQueuePayload::Seed { interval, bars, closes } => {
                    StreamDown::Seed { k, sequence: seq, interval, bars, closes }
                }
                StreamQueuePayload::BarClose { interval, bar, close_ms } => {
                    StreamDown::BarClose { k, sequence: seq, interval, bar: *bar, close_ms }
                }
                // One frame; the writer splits a fill over its ceiling into parts (`crate::writer`).
                StreamQueuePayload::BarFill { interval, bars } => {
                    StreamDown::BarFill { k, sequence: seq, interval, bars, more: false }
                }
                StreamQueuePayload::Forming { interval, bar } => {
                    StreamDown::Forming { k, sequence: seq, interval, bar: *bar }
                }
                StreamQueuePayload::Mark { price: px, timestamp: ts } => {
                    StreamDown::Mark { k, sequence: seq, price: px, timestamp: ts }
                }
                StreamQueuePayload::BarCloseTick { price: px, timestamp: ts } => {
                    StreamDown::BarCloseTick { k, sequence: seq, price: px, timestamp: ts }
                }
                StreamQueuePayload::Depth { tick_size, bids, asks, timestamp: ts } => {
                    StreamDown::Depth { k, sequence: seq, tick_size, bids, asks, timestamp: ts }
                }
                StreamQueuePayload::Quote(quote) => StreamDown::Quote { k, sequence: seq, quote },
                StreamQueuePayload::Trade(trade) => StreamDown::Trade { k, sequence: seq, trade },
                StreamQueuePayload::Book(book) => {
                    StreamDown::Book { k, sequence: seq, book: Box::new((*book).clone()) }
                }
                StreamQueuePayload::BookDelta(update) => {
                    StreamDown::BookDelta { k, sequence: seq, update }
                }
                StreamQueuePayload::Funding(funding) => {
                    StreamDown::Funding { k, sequence: seq, funding: *funding }
                }
            },
            StreamQueueItem::Control(StreamQueueControl::SubscribeOk { sid, k }) => {
                StreamDown::SubscribeOk { sid, k }
            }
            StreamQueueItem::Control(StreamQueueControl::SubscribeError { sid, err }) => {
                err.into_frame(sid)
            }
            StreamQueueItem::Control(StreamQueueControl::Key { k, symbol }) => {
                StreamDown::Key { k, symbol }
            }
            StreamQueueItem::Control(StreamQueueControl::Status { k, stream, status }) => {
                StreamDown::Status { k, stream, status }
            }
            StreamQueueItem::Control(StreamQueueControl::Delay { k, stream, delay }) => {
                StreamDown::Delay { k, stream, delay }
            }
            StreamQueueItem::Control(StreamQueueControl::Delivery { k, lane, class }) => {
                StreamDown::Delivery { k, lane, class }
            }
            StreamQueueItem::Control(StreamQueueControl::GridMoved { venue, symbols, stamp }) => {
                StreamDown::GridMoved { venue, symbols, stamp }
            }
        }
    }
}

/// The bounds of one queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamQueueLimits {
    /// Bytes of data frames (the first bound).
    pub bytes: usize,
    /// Data frames (the second).
    pub frames: usize,
    /// Control frames (the reserved lane).
    pub control_frames: usize,
}

/// What the queue has done, for the session's closing log line and the tests.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StreamQueueStatistics {
    /// Conflatable frames replaced by a newer one (not a loss).
    pub superseded: u64,
    /// Lossless frames evicted (each owes a disclosure).
    pub lossless_evicted: u64,
    /// Conflatable frames evicted as a last resort, with nothing lossless left to give.
    pub conflatable_evicted: u64,
    /// Frames refused because a float was not finite (lossless ones owe a disclosure).
    pub nonfinite: u64,
    /// Frames the writer could not send (over the frame ceiling); lossless ones owe a disclosure.
    pub unsendable: u64,
}

/// What a push did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamQueuePush {
    /// Queued.
    Queued,
    /// A conflatable frame replaced this slot's unsent one.
    Superseded,
    /// The frame was queued and `n` lossless frames (possibly itself) were evicted to fit.
    Evicted(usize),
    /// The frame carried a non-finite float and was refused (and disclosed, when lossless).
    Refused,
}

/// A contiguous run of lost frames of one `(k, verb)`.
#[derive(Debug)]
struct Hole {
    /// The highest lost `seq` of the run; a surviving frame with a higher `seq` is on its far side.
    last_missing: u64,
    dropped: u64,
    stream: StreamWordWire,
    /// The stamp of the FIRST frame of the run (epoch-ms): where the hole opens when nothing was
    /// delivered before it.
    first_timestamp: i64,
}

#[derive(Debug, Default)]
struct Ledger {
    /// The `seq` of the last frame HANDED to the writer, `None` before the first.
    last_delivered: Option<u64>,
    /// The stamp (epoch-ms) of that frame: where the next hole opens.
    last_delivered_timestamp: Option<i64>,
    /// Holes in ascending `seq` order.
    holes: Vec<Hole>,
    /// Every frame this lane has LOST since the key was bound, delivered holes included: never reset
    /// by a disclosure, so a poller that remembers the last figure it saw learns of a loss the `Gap`
    /// already carried to the wire ([`StreamQueue::lost`]).
    lost: u64,
}

impl Ledger {
    fn add_hole(&mut self, seq: u64, stream: StreamWordWire, ts: i64) {
        self.lost += 1;
        if let Some(last) = self.holes.last_mut()
            && last.last_missing + 1 == seq
            && last.stream == stream
        {
            last.last_missing = seq;
            last.dropped += 1;
            return;
        }
        self.holes.push(Hole { last_missing: seq, dropped: 1, stream, first_timestamp: ts });
    }

    /// Drain the holes that lie before a surviving frame of `seq`.
    fn take_before(&mut self, seq: u64) -> Vec<Hole> {
        let n = self.holes.partition_point(|h| h.last_missing < seq);
        self.holes.drain(..n).collect()
    }
}

/// Where a run of `holes` opens: the stamp of the last frame delivered before them, else the first
/// lost frame's (`from_timestamp_ms` on the wire). `holes` are in ascending `seq` order and never empty here.
fn opens_at(last_delivered_timestamp: Option<i64>, holes: &[Hole]) -> i64 {
    last_delivered_timestamp
        .or_else(|| holes.first().map(|h| h.first_timestamp))
        .unwrap_or_default()
}

/// The `Gap` frames for `holes` (one per distinct stream), spanning `from` (the last frame delivered
/// before them, `0` when none) to `to` (the number of the first frame after them), opening at `from_timestamp`.
fn gaps_for(
    k: u32,
    verb: StreamQueueVerb,
    from: u64,
    to: u64,
    from_timestamp: i64,
    holes: Vec<Hole>,
) -> Vec<StreamDown> {
    let Some(gap_verb) = verb.gap_verb() else { return Vec::new() };
    let mut groups: Vec<(StreamWordWire, u64)> = Vec::new();
    for hole in holes {
        match groups.iter_mut().find(|(s, _)| *s == hole.stream) {
            Some(group) => group.1 += hole.dropped,
            None => groups.push((hole.stream, hole.dropped)),
        }
    }
    groups
        .into_iter()
        .map(|(stream, dropped)| StreamDown::Gap {
            k,
            verb: gap_verb,
            stream,
            dropped,
            from_sequence: from,
            to_sequence: to,
            from_timestamp_ms: from_timestamp,
        })
        .collect()
}

/// Where a queued entry lies: the stamp it was queued under (its place in the emission order) and its slot in
/// `StreamQueue::entries`. A handle is LIVE while that slot holds the entry of that stamp, so a handle kept after its
/// entry left (in a ring, until the ring drops it) never names a later entry queued into the same slot. Ordered by
/// stamp, which is the emission order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Handle {
    stamp: u64,
    slot: u32,
}

struct Entry {
    item: StreamQueueItem,
    /// The stamp it was queued under: what makes a [`Handle`] to it live.
    stamp: u64,
    /// The key row the entry counts against (`StreamQueue::rows`); `None` for a frame that carries no key
    /// (`SubscribeOk`, `SubscribeError`, `Key`).
    row: Option<u32>,
    cost: usize,
    /// The frame's stamp (epoch-ms): its payload's own, else the push clock. Meaningful for a
    /// lossless data frame, which is what the ledger tracks.
    timestamp: i64,
    /// Whether the frame was queued under the LOSSLESS rule: its verb's class and the key's floor AT
    /// THE TIME OF THE PUSH (`StreamQueue::is_lossless`). Decided once and carried, so the books (the
    /// lossless index or the conflatable slot) are balanced by the rule the frame entered under even
    /// when the key's floor changed while it waited.
    lossless: bool,
}

/// What the writer needs to take back a frame it turned out unable to send.
#[derive(Debug)]
pub struct StreamQueueUndo {
    k: u32,
    verb: StreamQueueVerb,
    sequence: u64,
    previous: Option<u64>,
    previous_timestamp: Option<i64>,
    stream: StreamWordWire,
    timestamp: i64,
}

/// One dequeued frame, with the gaps that precede it.
#[derive(Debug)]
pub struct StreamQueueTake {
    /// `Gap` frames to write BEFORE `item` (empty almost always).
    pub gaps: Vec<StreamDown>,
    /// The frame.
    pub item: StreamQueueItem,
    /// Present for a lossless data frame: how to un-deliver it if it cannot be written.
    pub undo: Option<StreamQueueUndo>,
    /// The data frame's key's name while the key is bound ([`StreamQueue::bind`]; `None` once it was released, and for
    /// a key no sink named): what the writer may leave out of a keyed tick that names exactly it. The sink clears it
    /// on a session that did not ask for keyed ticks.
    pub name: Option<Symbol>,
}

/// A key as the SINK holds it ([`StreamQueue::bind`]): its wire id `k`, and the row the queue keeps its books at. A
/// row is reused once its key is freed, an id never is, so the row is how the sender's table stays as small as the keys
/// it holds while the wire keeps its never-reused ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamQueueKey {
    k: u32,
    row: u32,
}

impl StreamQueueKey {
    /// The key's wire id.
    pub fn k(self) -> u32 {
        self.k
    }
}

/// What the queue keeps for one `(k, verb)`: the `VerbRow` of its verb in key `k`'s `KeyRow`.
#[derive(Default)]
struct VerbRow {
    /// The last `seq` assigned, `0` before the first.
    sequence: u64,
    /// The subscriber's class FLOOR where it is stronger than the verb's own (only a verb with a wire name is ever
    /// raised: [`StreamQueue::set_floor`]). `None` = the verb's own class.
    floor: Option<DataClientSinkDelivery>,
    /// Its queued lossless frames, oldest first.
    lossless: VecDeque<Handle>,
    /// The conflatable slots by slot dimension (the bar interval for `Forming`, `None` otherwise): the slot's unsent
    /// frame, `None` once it was taken. A dimension stays listed while the key lives, so refilling a slot allocates
    /// nothing.
    slots: Vec<(Option<BarInterval>, Option<Handle>)>,
    ledger: Ledger,
}

/// What the queue keeps for one key: a row of `StreamQueue::rows`.
struct KeyRow {
    /// The key's wire id.
    k: u32,
    /// The name the sink bound the key to, until it is released ([`StreamQueueTake::name`]).
    name: Option<Symbol>,
    /// One per verb, at `StreamQueueVerb::index`.
    verbs: [VerbRow; VERBS],
    /// How many queued entries mention the key (so a released key is freed once it drains).
    queued: usize,
    /// The key is no longer bound ([`StreamQueue::release_key`]): its row goes once `queued` is 0.
    released: bool,
}

impl KeyRow {
    fn new(k: u32) -> Self {
        Self { k, name: None, verbs: Default::default(), queued: 0, released: false }
    }
}

/// Whether `handle` still names an entry of `entries`.
fn live(entries: &[Option<Entry>], handle: Handle) -> bool {
    entries
        .get(handle.slot as usize)
        .and_then(Option::as_ref)
        .is_some_and(|e| e.stamp == handle.stamp)
}

/// Drop the handles that left off the front of `ring`, and keep only the live ones once the ring holds more than
/// `2 × queued + 64` (the module doc's "Entries stay where they were queued").
fn trim(ring: &mut VecDeque<Handle>, entries: &[Option<Entry>], queued: usize) {
    while ring.front().is_some_and(|h| !live(entries, *h)) {
        ring.pop_front();
    }
    if ring.len() > 2 * queued + RING_SLACK {
        ring.retain(|h| live(entries, *h));
    }
}

/// How many handles of left entries a ring may hold beyond twice its live ones before it is compacted.
const RING_SLACK: usize = 64;

/// The bounded queue. See the module doc. Not synchronized: the sink wraps it in its own lock.
pub struct StreamQueue {
    limits: StreamQueueLimits,
    stamp: u64,
    /// The queued entries, each at the slot it was queued into until it leaves (the module doc's "Entries stay where
    /// they were queued").
    entries: Vec<Option<Entry>>,
    /// The free slots of `entries`.
    free_entries: Vec<u32>,
    /// Every queued entry's handle in emission order; one that left stays until it reaches the front or the ring is
    /// compacted.
    order: VecDeque<Handle>,
    /// The queued lossless entries' handles in emission order, kept the same way: its front is the globally oldest.
    lossless_order: VecDeque<Handle>,
    /// Lossless entries queued.
    lossless_queued: usize,
    data_bytes: usize,
    data_frames: usize,
    control_frames: usize,
    /// Each held key's books, at a row reused once the key is freed (the module doc's "The books are found by NUMBER").
    rows: Vec<Option<Box<KeyRow>>>,
    /// The free rows.
    free_rows: Vec<u32>,
    /// Each held key's row by its wire id, for the methods named by `k`; a frame the sink pushes names its row.
    row_of: HashMap<u32, u32, BuildHasherDefault<WordHash>>,
    /// The `(k, verb)` pairs whose ledger holds a hole, in key order: the order [`StreamQueue::tail_gaps`] discloses them.
    holey: BTreeSet<(u32, StreamQueueVerb)>,
    pending: HashSet<u32>,
    stats: StreamQueueStatistics,
}

impl StreamQueue {
    /// An empty queue at `limits`.
    pub fn new(limits: StreamQueueLimits) -> Self {
        Self {
            limits,
            stamp: 0,
            entries: Vec::new(),
            free_entries: Vec::new(),
            order: VecDeque::new(),
            lossless_order: VecDeque::new(),
            lossless_queued: 0,
            data_bytes: 0,
            data_frames: 0,
            control_frames: 0,
            rows: Vec::new(),
            free_rows: Vec::new(),
            row_of: HashMap::default(),
            holey: BTreeSet::new(),
            pending: HashSet::new(),
            stats: StreamQueueStatistics::default(),
        }
    }

    /// Key `k`'s row, named `name`: what a sink calls when it hands the id out, and keeps to push the key's frames
    /// with ([`StreamQueue::push_data_at`]).
    pub fn bind(&mut self, k: u32, name: Symbol) -> StreamQueueKey {
        let key = self.key_of(k);
        if let Some(row) = self.row_mut(key.row) {
            row.name = Some(name);
        }
        key
    }

    /// Key `k`'s row, made (unnamed, at a free row) if it has none.
    fn key_of(&mut self, k: u32) -> StreamQueueKey {
        if let Some(&row) = self.row_of.get(&k) {
            return StreamQueueKey { k, row };
        }
        let fresh = Some(Box::new(KeyRow::new(k)));
        let row = match self.free_rows.pop() {
            Some(row) => {
                self.rows[row as usize] = fresh;
                row
            }
            None => {
                self.rows.push(fresh);
                (self.rows.len() - 1) as u32
            }
        };
        self.row_of.insert(k, row);
        StreamQueueKey { k, row }
    }

    /// The row `key` names, made again if the key was freed since the sink was handed it.
    fn row_for(&mut self, key: StreamQueueKey) -> u32 {
        match self.row(key.row) {
            Some(row) if row.k == key.k => key.row,
            _ => self.key_of(key.k).row,
        }
    }

    fn row_index(&self, k: u32) -> Option<u32> {
        self.row_of.get(&k).copied()
    }

    fn row(&self, row: u32) -> Option<&KeyRow> {
        self.rows.get(row as usize)?.as_deref()
    }

    fn row_mut(&mut self, row: u32) -> Option<&mut KeyRow> {
        self.rows.get_mut(row as usize)?.as_deref_mut()
    }

    fn verb(&self, row: u32, verb: StreamQueueVerb) -> Option<&VerbRow> {
        Some(&self.row(row)?.verbs[verb.index()])
    }

    fn verb_mut(&mut self, row: u32, verb: StreamQueueVerb) -> Option<&mut VerbRow> {
        Some(&mut self.row_mut(row)?.verbs[verb.index()])
    }

    /// The rows the queue holds, free ones included: the sender's table, as big as the most keys held at once.
    #[cfg(test)]
    pub(crate) fn key_rows(&self) -> usize {
        self.rows.len()
    }

    /// What the queue has done so far.
    pub fn stats(&self) -> StreamQueueStatistics {
        self.stats
    }

    /// Data frames queued.
    pub fn data_frames(&self) -> usize {
        self.data_frames
    }

    /// Bytes of data frames queued.
    pub fn data_bytes(&self) -> usize {
        self.data_bytes
    }

    /// Control frames queued.
    pub fn control_frames(&self) -> usize {
        self.control_frames
    }

    /// Whether nothing at all is queued.
    pub fn is_empty(&self) -> bool {
        self.data_frames + self.control_frames == 0
    }

    /// A new stamp and a free slot of `entries` for the entry about to be queued ([`StreamQueue::place`]).
    fn next_handle(&mut self) -> Handle {
        self.stamp += 1;
        let slot = match self.free_entries.pop() {
            Some(slot) => slot,
            None => {
                self.entries.push(None);
                (self.entries.len() - 1) as u32
            }
        };
        Handle { stamp: self.stamp, slot }
    }

    /// Put `entry` at its handle's slot, last in the emission order.
    fn place(&mut self, handle: Handle, entry: Entry) {
        self.entries[handle.slot as usize] = Some(entry);
        self.order.push_back(handle);
    }

    fn entry(&self, handle: Handle) -> Option<&Entry> {
        self.entries.get(handle.slot as usize)?.as_ref().filter(|e| e.stamp == handle.stamp)
    }

    /// Hold `k`: its frames queue but are not delivered until its `SubscribeOk` is dequeued.
    pub fn hold(&mut self, k: u32) {
        self.pending.insert(k);
    }

    /// Whether `k` is held.
    pub fn is_held(&self, k: u32) -> bool {
        self.pending.contains(&k)
    }

    fn assign_sequence(&mut self, row: u32, verb: StreamQueueVerb) -> u64 {
        match self.verb_mut(row, verb) {
            Some(books) => {
                books.sequence += 1;
                books.sequence
            }
            None => 1,
        }
    }

    fn note_unqueued(&mut self, row: u32) {
        if let Some(books) = self.row_mut(row) {
            books.queued = books.queued.saturating_sub(1);
        }
    }

    /// Free a RELEASED key's row once nothing queued mentions it. Called after the work that might have
    /// needed its ledger (a dequeue), never from inside `unlink`.
    fn sweep(&mut self, row: u32) {
        if self.row(row).is_some_and(|books| books.released && books.queued == 0) {
            self.free_row(row);
        }
    }

    /// Remove an entry and every index that points at it. The one place the books are balanced.
    fn unlink(&mut self, handle: Handle) -> Option<Entry> {
        let entry =
            self.entries.get_mut(handle.slot as usize)?.take_if(|e| e.stamp == handle.stamp)?;
        self.free_entries.push(handle.slot);
        match &entry.item {
            StreamQueueItem::Control(_) => self.control_frames -= 1,
            StreamQueueItem::Data { payload, .. } => {
                self.data_frames -= 1;
                self.data_bytes -= entry.cost;
                let verb = payload.verb();
                if entry.lossless {
                    self.lossless_queued -= 1;
                    if let Some(books) = entry.row.and_then(|row| self.verb_mut(row, verb)) {
                        let d = &mut books.lossless;
                        if d.front() == Some(&handle) {
                            d.pop_front();
                        } else {
                            d.retain(|h| *h != handle);
                        }
                    }
                } else if let Some(row) = entry.row {
                    self.slot_release(row, verb, payload.slot_dimension(), handle);
                }
            }
        }
        if let Some(row) = entry.row {
            self.note_unqueued(row);
        }
        trim(&mut self.order, &self.entries, self.data_frames + self.control_frames);
        trim(&mut self.lossless_order, &self.entries, self.lossless_queued);
        Some(entry)
    }

    /// Point the conflatable slot `(row, verb, dimension)` at `handle`; the entry it held before, if any.
    fn slot_replace(
        &mut self,
        row: u32,
        verb: StreamQueueVerb,
        dimension: Option<BarInterval>,
        handle: Handle,
    ) -> Option<Handle> {
        let slots = &mut self.verb_mut(row, verb)?.slots;
        match slots.iter_mut().find(|slot| slot.0 == dimension) {
            Some(slot) => slot.1.replace(handle),
            None => {
                slots.push((dimension, Some(handle)));
                None
            }
        }
    }

    /// Forget the slot `(row, verb, dimension)` if it still names `handle` (a newer frame may have taken it).
    fn slot_release(
        &mut self,
        row: u32,
        verb: StreamQueueVerb,
        dimension: Option<BarInterval>,
        handle: Handle,
    ) {
        let Some(books) = self.verb_mut(row, verb) else { return };
        if let Some(slot) = books.slots.iter_mut().find(|slot| slot.0 == dimension)
            && slot.1 == Some(handle)
        {
            slot.1 = None;
        }
    }

    /// Queue one data frame of key `k`. Never blocks and never fails: it either queues, supersedes,
    /// evicts, or refuses a row that cannot cross (and discloses that).
    pub fn push_data(&mut self, k: u32, payload: StreamQueuePayload) -> StreamQueuePush {
        let finite = payload.is_finite();
        self.push_data_checked(k, payload, finite)
    }

    /// [`StreamQueue::push_data`] with the finite scan already done: `finite` MUST be
    /// `payload.is_finite()`. The scan of a folded `Book` walks every level, so the sink does it
    /// BEFORE it takes the session lock that guards this queue and passes the answer in.
    pub fn push_data_checked(
        &mut self,
        k: u32,
        payload: StreamQueuePayload,
        finite: bool,
    ) -> StreamQueuePush {
        let key = self.key_of(k);
        self.push_data_at(key, payload, finite)
    }

    /// [`StreamQueue::push_data_checked`] for a key the sink holds ([`StreamQueue::bind`]): its books are found at
    /// its row, with no lookup by id. The sink's path for every frame.
    pub fn push_data_at(
        &mut self,
        key: StreamQueueKey,
        payload: StreamQueuePayload,
        finite: bool,
    ) -> StreamQueuePush {
        let row = self.row_for(key);
        let k = key.k;
        let verb = payload.verb();
        let seq = self.assign_sequence(row, verb);
        let lossless = self.is_lossless_at(row, verb);
        // The frame's time, for the ledger of a lossless verb: where a hole it falls into opens.
        let ts_ms = if lossless { payload.stamp().unwrap_or_else(vike_model::now_ms) } else { 0 };
        if !finite {
            self.stats.nonfinite += 1;
            if lossless {
                self.add_hole(k, row, verb, seq, payload.stream(), ts_ms);
            }
            return StreamQueuePush::Refused;
        }
        let cost = payload.cost();
        if cost > self.limits.bytes {
            // Bigger than the whole bound: it could only ever evict itself AND everything else, so it
            // is refused alone. A lossless frame owes the disclosure; a conflatable one is latest-wins.
            if lossless {
                self.add_hole(k, row, verb, seq, payload.stream(), ts_ms);
                self.stats.lossless_evicted += 1;
                return StreamQueuePush::Evicted(1);
            }
            self.stats.conflatable_evicted += 1;
            return StreamQueuePush::Refused;
        }
        let handle = self.next_handle();
        let replaced = if lossless {
            if let Some(books) = self.verb_mut(row, verb) {
                books.lossless.push_back(handle);
            }
            self.lossless_order.push_back(handle);
            self.lossless_queued += 1;
            None
        } else {
            // The slot is `(k, verb)` and, for a forming bar, its interval (`slot_dimension`).
            self.slot_replace(row, verb, payload.slot_dimension(), handle)
        };
        if let Some(books) = self.row_mut(row) {
            books.queued += 1;
        }
        let mut superseded = false;
        if let Some(old) = replaced {
            // Latest-wins: the older unsent frame of the slot goes, and the survivor takes the
            // position of its own emission. (`unlink` leaves the new slot mapping alone because it
            // only removes a mapping that still names the entry being unlinked.)
            self.unlink(old);
            superseded = true;
            self.stats.superseded += 1;
        }
        let item = StreamQueueItem::Data { k, sequence: seq, payload };
        let entry =
            Entry { item, stamp: handle.stamp, row: Some(row), cost, timestamp: ts_ms, lossless };
        self.place(handle, entry);
        self.data_frames += 1;
        self.data_bytes += cost;
        let evicted = self.enforce_bounds(row);
        if evicted > 0 {
            StreamQueuePush::Evicted(evicted)
        } else if superseded {
            StreamQueuePush::Superseded
        } else {
            StreamQueuePush::Queued
        }
    }

    /// Queue one control frame. `false` when the reserved lane is full: the caller ends the session.
    pub fn push_control(&mut self, control: StreamQueueControl) -> bool {
        if self.control_frames >= self.limits.control_frames {
            return false;
        }
        let handle = self.next_handle();
        let item = StreamQueueItem::Control(control);
        let row = item.key().map(|k| self.key_of(k).row);
        if let Some(books) = row.and_then(|row| self.row_mut(row)) {
            books.queued += 1;
        }
        self.place(
            handle,
            Entry { item, stamp: handle.stamp, row, cost: 0, timestamp: 0, lossless: false },
        );
        self.control_frames += 1;
        true
    }

    /// The class `key` runs at right now: the verb's own, or the subscriber's floor if that is stronger.
    pub fn class_of(&self, key: (u32, StreamQueueVerb)) -> DataClientSinkDelivery {
        match self.row_index(key.0) {
            Some(row) => self.class_at(row, key.1),
            None => key.1.base(),
        }
    }

    fn class_at(&self, row: u32, verb: StreamQueueVerb) -> DataClientSinkDelivery {
        stronger(
            verb.base(),
            self.verb(row, verb)
                .and_then(|books| books.floor)
                .unwrap_or(DataClientSinkDelivery::Conflatable),
        )
    }

    /// Whether a frame of `key` pushed now is queued under the LOSSLESS rule: evictable only with a
    /// disclosed hole, numbered into the ledger. A data verb at [`DataClientSinkDelivery::Control`] is queued like a
    /// lossless one (the reserved control lane is for the wire's own frames; a data frame under it
    /// would be unbounded).
    pub fn is_lossless(&self, key: (u32, StreamQueueVerb)) -> bool {
        self.class_of(key) >= DataClientSinkDelivery::Lossless
    }

    fn is_lossless_at(&self, row: u32, verb: StreamQueueVerb) -> bool {
        self.class_at(row, verb) >= DataClientSinkDelivery::Lossless
    }

    /// Set the class FLOOR of `lane` on key `k` to `floor` (the weakest, [`DataClientSinkDelivery::Conflatable`],
    /// clears it). The floor applies to every verb of the lane (`vike_data::delivery::lane_verbs`) that
    /// has a wire name ([`StreamQueueVerb::gap_verb`]) and whose own class is weaker; every other verb keeps its
    /// own, so a floor is never a weakening and a lane of already-lossless verbs is unchanged.
    ///
    /// Returns the lane's class from now on (the strongest over its verbs) when it CHANGED, else
    /// `None`: the caller announces a change ([`StreamQueueControl::Delivery`]) and says nothing about a no-op.
    /// Frames already queued keep the rule they entered under (`Entry::lossless`).
    pub fn set_floor(
        &mut self,
        k: u32,
        lane: StreamLabel,
        floor: DataClientSinkDelivery,
    ) -> Option<DataClientSinkDelivery> {
        let mut before = DataClientSinkDelivery::Conflatable;
        let mut after = DataClientSinkDelivery::Conflatable;
        for sink_verb in lane_verbs(lane) {
            let Some(verb) = StreamQueueVerb::from_sink_verb(*sink_verb) else { continue };
            let key = (k, verb);
            before = stronger(before, self.class_of(key));
            if verb.gap_verb().is_some() && floor > verb.base() {
                let row = self.key_of(k).row;
                if let Some(books) = self.verb_mut(row, verb) {
                    books.floor = Some(floor);
                }
            } else if let Some(books) = self.row_index(k).and_then(|row| self.verb_mut(row, verb)) {
                books.floor = None;
            }
            after = stronger(after, self.class_of(key));
        }
        (after != before).then_some(after)
    }

    /// The floor `lane` of key `k` runs under: the strongest over its verbs, [`DataClientSinkDelivery::Conflatable`]
    /// when none is raised.
    pub fn floor_of(&self, k: u32, lane: StreamLabel) -> DataClientSinkDelivery {
        let Some(row) = self.row_index(k) else { return DataClientSinkDelivery::Conflatable };
        lane_verbs(lane)
            .iter()
            .filter_map(|v| StreamQueueVerb::from_sink_verb(*v))
            .filter_map(|verb| self.verb(row, verb)?.floor)
            .fold(DataClientSinkDelivery::Conflatable, stronger)
    }

    fn add_hole(
        &mut self,
        k: u32,
        row: u32,
        verb: StreamQueueVerb,
        seq: u64,
        stream: StreamWordWire,
        ts: i64,
    ) {
        if let Some(books) = self.verb_mut(row, verb) {
            books.ledger.add_hole(seq, stream, ts);
            self.holey.insert((k, verb));
        }
    }

    /// How many frames of lane `(k, verb)` have been lost (evicted, refused or unsendable) since the
    /// key was bound: a figure that only grows while the key lives, for a sender that must know its
    /// receiver's state has diverged (`crate::sink::DataClientSinkStream::book_losses`).
    pub fn lost(&self, k: u32, verb: StreamQueueVerb) -> u64 {
        self.row_index(k).and_then(|row| self.verb(row, verb)).map_or(0, |books| books.ledger.lost)
    }

    /// [`StreamQueue::lost`] for a key the sink holds: found at its row, with no lookup by id.
    pub fn lost_at(&self, key: StreamQueueKey, verb: StreamQueueVerb) -> u64 {
        match self.row(key.row) {
            Some(books) if books.k == key.k => books.verbs[verb.index()].ledger.lost,
            _ => self.lost(key.k, verb),
        }
    }

    fn oldest_lossless_of(&self, row: u32) -> Option<Handle> {
        let books = self.row(row)?;
        StreamQueueVerb::GAPPABLE
            .iter()
            .filter_map(|v| books.verbs[v.index()].lossless.front().copied())
            .min()
    }

    /// The globally oldest queued lossless entry.
    fn oldest_lossless(&mut self) -> Option<Handle> {
        trim(&mut self.lossless_order, &self.entries, self.lossless_queued);
        self.lossless_order.front().copied()
    }

    fn enforce_bounds(&mut self, pusher: u32) -> usize {
        let mut evicted = 0;
        while self.data_bytes > self.limits.bytes || self.data_frames > self.limits.frames {
            // The key that is FILLING the queue pays: with older frames of its own queued, its oldest
            // goes. A key whose only queued frame is the one it just pushed (a quiet key into a queue
            // others filled) must not lose that frame to its neighbours' burst, so the globally oldest
            // lossless frame goes instead.
            let own: usize = self.row(pusher).map_or(0, |books| {
                StreamQueueVerb::GAPPABLE
                    .iter()
                    .map(|v| books.verbs[v.index()].lossless.len())
                    .sum()
            });
            let victim =
                if own > 1 { self.oldest_lossless_of(pusher) } else { self.oldest_lossless() };
            if let Some(handle) = victim {
                match self.unlink(handle) {
                    Some(Entry {
                        item: StreamQueueItem::Data { k, sequence: seq, payload },
                        timestamp: ts,
                        row: Some(row),
                        ..
                    }) => {
                        self.add_hole(k, row, payload.verb(), seq, payload.stream(), ts);
                        self.stats.lossless_evicted += 1;
                        evicted += 1;
                        self.sweep(row);
                    }
                    // An index that named a frame the queue does not hold: unreachable by the books'
                    // construction, but a loop that made no progress would spin the pump's thread, so
                    // the stale handle is dropped and the loop goes on.
                    _ => {
                        debug_assert!(false, "a lossless index named a missing entry");
                        for books in self.rows.iter_mut().flatten() {
                            for verb in &mut books.verbs {
                                verb.lossless.retain(|h| *h != handle);
                            }
                        }
                        self.lossless_order.retain(|h| *h != handle);
                    }
                }
                continue;
            }
            // Nothing lossless left to give. Conflatable frames are bounded by their slots, so this is
            // reached only if a single frame outgrows the bound: shed the oldest, counted.
            let oldest_data = self.order.iter().copied().find(|h| {
                self.entry(*h).is_some_and(|e| matches!(e.item, StreamQueueItem::Data { .. }))
            });
            match oldest_data {
                Some(handle) => {
                    self.unlink(handle);
                    self.stats.conflatable_evicted += 1;
                }
                None => break,
            }
        }
        evicted
    }

    fn first_deliverable(&mut self) -> Option<Handle> {
        trim(&mut self.order, &self.entries, self.data_frames + self.control_frames);
        if self.pending.is_empty() {
            return self.order.front().copied();
        }
        self.order.iter().copied().find(|h| {
            self.entry(*h).is_some_and(|e| e.item.key().is_none_or(|k| !self.pending.contains(&k)))
        })
    }

    /// The next frame to write, with the `Gap`s that precede it.
    pub fn take(&mut self) -> Option<StreamQueueTake> {
        let handle = self.first_deliverable()?;
        let Entry { item, row, timestamp: frame_ts, lossless, .. } = self.unlink(handle)?;
        match item {
            StreamQueueItem::Control(control) => {
                if let StreamQueueControl::SubscribeOk { k, .. } = &control {
                    self.pending.remove(k);
                }
                if let Some(row) = row {
                    self.sweep(row);
                }
                Some(StreamQueueTake {
                    gaps: Vec::new(),
                    item: StreamQueueItem::Control(control),
                    undo: None,
                    name: None,
                })
            }
            StreamQueueItem::Data { k, sequence: seq, payload } => {
                let verb = payload.verb();
                let mut gaps = Vec::new();
                let mut undo = None;
                let mut name = None;
                if let Some(row) = row {
                    name = self.row(row).and_then(|books| books.name);
                    if lossless && let Some(books) = self.verb_mut(row, verb) {
                        let stream = payload.stream();
                        let ledger = &mut books.ledger;
                        let previous = ledger.last_delivered;
                        let previous_timestamp = ledger.last_delivered_timestamp;
                        let holes = ledger.take_before(seq);
                        let drained = ledger.holes.is_empty();
                        ledger.last_delivered = Some(seq);
                        ledger.last_delivered_timestamp = Some(frame_ts);
                        if !holes.is_empty() {
                            // `holey` names exactly the pairs with a hole: only a frame that took the last one clears it.
                            if drained {
                                self.holey.remove(&(k, verb));
                            }
                            let opens = opens_at(previous_timestamp, &holes);
                            gaps = gaps_for(k, verb, previous.unwrap_or(0), seq, opens, holes);
                        }
                        undo = Some(StreamQueueUndo {
                            k,
                            verb,
                            sequence: seq,
                            previous,
                            previous_timestamp,
                            stream,
                            timestamp: frame_ts,
                        });
                    }
                    self.sweep(row);
                }
                Some(StreamQueueTake {
                    gaps,
                    item: StreamQueueItem::Data { k, sequence: seq, payload },
                    undo,
                    name,
                })
            }
        }
    }

    /// `Gap`s for every hole that no queued frame will carry: the newest frames of a `(k, verb)` were
    /// the ones lost, so the writer discloses the loss now, naming the number the NEXT frame will
    /// carry as `to_sequence`. Held keys wait for their `SubscribeOk`.
    pub fn tail_gaps(&mut self) -> Vec<StreamDown> {
        if self.holey.is_empty() {
            return Vec::new();
        }
        let due: Vec<(u32, StreamQueueVerb)> = self
            .holey
            .iter()
            .filter(|(k, verb)| {
                !self.pending.contains(k)
                    && self
                        .row_index(*k)
                        .and_then(|row| self.verb(row, *verb))
                        .is_none_or(|books| books.lossless.is_empty())
            })
            .copied()
            .collect();
        let mut out = Vec::new();
        for key in due {
            if let Some(books) = self.row_index(key.0).and_then(|row| self.verb_mut(row, key.1)) {
                // The number the next frame will carry.
                let to = books.sequence + 1;
                let ledger = &mut books.ledger;
                let holes = std::mem::take(&mut ledger.holes);
                let opens = opens_at(ledger.last_delivered_timestamp, &holes);
                let from = ledger.last_delivered.unwrap_or(0);
                out.extend(gaps_for(key.0, key.1, from, to, opens, holes));
            }
            self.holey.remove(&key);
        }
        out
    }

    /// Take back a lossless frame the writer could not send: it never reached the peer, so it is a
    /// hole (disclosed with the next survivor or at the tail) and not a delivery.
    pub fn note_unsendable(&mut self, undo: StreamQueueUndo) {
        let StreamQueueUndo {
            k,
            verb,
            sequence: seq,
            previous,
            previous_timestamp,
            stream,
            timestamp: ts,
        } = undo;
        self.stats.unsendable += 1;
        // A key that was freed while the frame was in the writer's hands has no reader left to tell.
        let Some(row) = self.row_index(k) else { return };
        let Some(books) = self.verb_mut(row, verb).filter(|books| books.sequence > 0) else {
            return;
        };
        books.ledger.last_delivered = previous;
        books.ledger.last_delivered_timestamp = previous_timestamp;
        self.add_hole(k, row, verb, seq, stream, ts);
    }

    /// Forget a key whose subscription failed to start: its held frames, its numbers and its holes.
    /// The client never learned the key, so nothing about it may reach the wire.
    pub fn purge(&mut self, k: u32) {
        self.pending.remove(&k);
        let handles: Vec<Handle> = self
            .order
            .iter()
            .copied()
            .filter(|h| self.entry(*h).is_some_and(|e| e.item.key() == Some(k)))
            .collect();
        for handle in handles {
            self.unlink(handle);
        }
        if let Some(row) = self.row_index(k) {
            self.free_row(row);
        }
    }

    /// The key is no longer bound (its last subscription ended): its name goes now, its numbers and holes once nothing
    /// queued mentions it.
    pub fn release_key(&mut self, k: u32) {
        let Some(row) = self.row_index(k) else { return };
        if let Some(books) = self.row_mut(row) {
            books.released = true;
            books.name = None;
        }
        self.sweep(row);
    }

    /// Forget a key's row and let a later key have it; the key's id is never handed out again (the sink's `alloc_k`).
    fn free_row(&mut self, row: u32) {
        let Some(books) = self.rows.get_mut(row as usize).and_then(Option::take) else { return };
        self.free_rows.push(row);
        self.row_of.remove(&books.k);
        self.holey.retain(|key| key.0 != books.k);
    }
}

#[cfg(test)]
#[path = "queue_tests.rs"]
pub(crate) mod queue_tests;

#[cfg(test)]
#[path = "queue_oracle_tests.rs"]
mod queue_oracle_tests;
