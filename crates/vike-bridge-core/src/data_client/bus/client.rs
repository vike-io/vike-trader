//! **A session's `DataClient` over its venue's market-data engine** ([`DataClientBusClient`]), and the two holders the
//! engine serves: a client lane ([`DataClientBusLane`]) and a tick pump ([`DataClientBusTicks`], `hold_ticks`).
//!
//! The client is a THIN holder: every subscribe holds the engine's one stream of its key (shared with every other
//! session and the pump), every unsubscribe lets it go, and the engine stops the stream when its last holder leaves.
//! What every session's lanes share, once:
//!
//! - **The refusals, on the caller's thread**: the venue's caps row first (`vike_data::require_live_verb`), then a
//!   bars interval the venue refuses ([`DataClientBusClientVenue::refuse_bars`]).
//! - **The one sink emission** (`emit`: the bar-close cache, the trade guard, the quote stamp, the mark and its
//!   funding), under the lane's own typed key, made once at the subscribe.
//! - **The mark pairing**: a perp's bars subscription holds the venue's mark stream, once per symbol per client
//!   (`crate::mark_stream::MarkPairings`), on the venue's `mark_streams` row.
//! - **The per-holder warm-up**: a bars lane's REST seed and a trade tape's REST warm-up run when the lane's stream is
//!   first open, on a thread of their own, while the lane BUFFERS what the stream delivers; then the seed, then the
//!   buffer (a trade tape's spliced by id: what the warm-up already holds is dropped). A reconnect does not warm up
//!   again. A holder joining a running stream warms up alone; the others are not touched. A venue with no REST bars
//!   (`SEEDS_BARS`) starts the lane at its first live bar. A quotes lane of a venue that `SEEDS_QUOTES` asks its first
//!   quote from REST at the subscribe, beside the open, and writes it only when no live quote came first.
//! - **The bars fill** (a venue that `FILLS_BARS`, decision 0344): a drop of a bars lane that has handed a close arms
//!   a FILL in its warm-up slot, run at the next open with the same buffering. It asks the venue's `bars_seed` ONCE on
//!   the engine's seed worker (its pool's gate, the ledger's charge; once more after `FILL_RETRY_AFTER` when the
//!   period after the newest closed bar it holds closed under `FILL_LAG_MS` ago: a venue's REST may lag its socket),
//!   all within `FILL_TIMEOUT`, and hands the bars that opened after the lane's last handed close and closed by the
//!   engine's clock as ONE `fill_bars`, which moves no price slot; then the buffer. A lane hands no close at or before
//!   the newest bar a fill handed, in that buffer or however late it comes (the venue's stored bar wins over a live or
//!   truncated one); a forming bar goes on. No missed bar: nothing is handed or said. A failed fill lets the buffer go
//!   as it is and says one WARN. A drop while a warm-up runs is filled after it, from the close then handed last.
//! - **The status line** (`DataClientContext`'s words): `Connected` with the venue's one healthy text on each session's
//!   first confirmed frame and on a bars seed, `Error` on a session's end or a failed warm-up.
//! - **The health words**: a top stream's on `quotes` and as the quote tape's hole, a bars stream's (where the venue's
//!   voice gives it one) on its interval, a trades stream's (where the venue's voice gives it one: polymarket) on
//!   `trades`, a book's on `book` or `depth`.
//! - **The book's grid**: a book or depth subscription holds the book stream on the grid its venue answers for the
//!   symbol ([`DataClientBusClientVenue::book_grid`], asked on the caller's thread; a refusal refuses the subscribe),
//!   else on the grid the seed infers.
//! - **The DOM**: a depth subscription holds the book stream and publishes its top levels
//!   (`crate::feed_ctx::publish_top`), its health on the `depth` stream; what the book says beside it (a record, a
//!   derived quote: [`DataClientBusVenue::book_events`]) is the whole-book lane's alone.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use vike_data::market_data_limits::MarketDataClass;
use vike_data::{
    DataClient, DataClientError, DataClientSink, DataClientSubscriptionId, require_live_verb,
};
use vike_execution::TickSender;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, Symbol, TickQuote, TickTrade};
use vike_model::feed_status::{DataClientConnectionState, DataClientStatus};
use vike_model::{DataLane, InstrumentKey, SeriesKey, StreamLabel, StreamWord, now_ms};
use vike_utility::errors::CarriedRefusal;
use vike_utility::mutex::lock;

use super::engine::{
    DataClientBusEngine, DataClientBusHolder, DataClientBusHolderEvent, DataClientBusLease,
    DataClientBusStream, DataClientBusVenue,
};
use super::seed::DataClientBusPriority;
use crate::data_client::event::{
    BarKline, DataClientBook, DataClientBookUpdate, DataClientEvent, DataClientMark,
};
use crate::depth::{FeedTickSender, stamp_quote};
use crate::feed_ctx::{live_status, publish_top, set_status};
use crate::mark_stream::MarkPairings;

/// What a venue adds for its session clients: its words and its lanes' warm-ups.
pub trait DataClientBusClientVenue: DataClientBusVenue {
    /// The display name the status line speaks: `connecting to {DISPLAY}…`, `LIVE · {DISPLAY}`.
    const DISPLAY: &'static str;
    /// Whether a perp's mark stream runs when the venue's `mark_streams` row says nothing (decision 0095).
    const MARK_STREAMS_DEFAULT_ON: bool;
    /// Whether the newest bar of the REST seed is still FORMING (it then goes to the forming lane).
    const SEED_LAST_BAR_FORMING: bool = true;
    /// Whether a bars lane starts from [`Self::bars_seed`]'s REST bars; `false`: from its first live bar.
    const SEEDS_BARS: bool = true;
    /// Whether a bars lane fills the hole a drop of its connection left from [`Self::bars_seed`]'s REST bars (the
    /// module doc's bars fill); `false`: the bars the drop lost stay lost.
    const FILLS_BARS: bool = false;
    /// How many levels a side the DOM receives.
    const DEPTH_LEVELS: usize;
    /// Whether a quotes lane also asks [`Self::quote_seed`] for its first quote, beside the stream's open.
    const SEEDS_QUOTES: bool = false;
    /// Whether a quotes lane is the venue's PRICE lane, served though its caps row states no live data on purpose (fxcm,
    /// dukascopy: no profile feed venue, decision 0193): `subscribe_quotes` then asks no caps row. Every other lane asks it.
    const PRICE_LANE: bool = false;
    /// Whether a bar is also the series' last-price snapshot (`DataClientSink::bar_close_tick`, a venue with no mark of
    /// its own); `false`: its bars reach the bar lanes alone (ctrader: its spots price it).
    const BAR_CLOSE_TICK: bool = true;

    /// Whether a bars subscription on `symbol` also holds the venue's mark stream (its perp naming).
    fn pairs_mark(&self, _symbol: &str) -> bool {
        false
    }

    /// A bars `interval` the venue cannot serve, refused on the caller's thread: the venue's refusal, its id kept.
    ///
    /// # Errors
    /// The venue does not serve `interval`.
    fn refuse_bars(&self, _interval: &str) -> Result<(), CarriedRefusal> {
        Ok(())
    }

    /// The REST bars `symbol`'s `interval` lane starts from, ts-ascending (read only where `SEEDS_BARS`).
    ///
    /// # Errors
    /// The fetch failed, in its words.
    fn bars_seed(&self, _symbol: Symbol, _interval: BarInterval) -> Result<Vec<Bar>, String> {
        Ok(Vec::new())
    }

    /// The trade tape's REST warm-up of `symbol`: the newest prints, ascending, each with its id in the live stream's
    /// id space; none (the default) for a venue whose tape is live-only (bybit, okx).
    ///
    /// # Errors
    /// The fetch failed, in its words.
    fn trades_warmup(&self, _symbol: Symbol) -> Result<Vec<(TickTrade, u64)>, String> {
        Ok(Vec::new())
    }

    /// A first quote of `symbol` from the venue's REST (blocking, bounded by the venue), asked on a thread of its own
    /// when a quotes lane subscribes, beside its stream's open (a stream host that hangs an open must not hold the
    /// first price: oanda's). Written only when the stream delivered no quote first; `None`: no fresh, tradeable one
    /// (nothing is made up).
    ///
    /// # Errors
    /// The fetch failed, in its words (the stream's quotes come all the same).
    fn quote_seed(&self, _symbol: Symbol) -> Result<Option<TickQuote>, String> {
        Ok(None)
    }

    /// The grid a book or DOM lane of `symbol` holds its book on, asked on the subscribing caller's thread at each such
    /// subscribe (it may read the venue, bounded by the venue: polymarket's REST-read tick, the tick its feed read
    /// before the engine). `None` (the default): the grid the book's seed infers. A refusal refuses the subscribe in
    /// the venue's words: a venue that knows no grid for a book never has it folded on a guessed one.
    ///
    /// # Errors
    /// The venue knows no grid for `symbol`'s book.
    fn book_grid(&self, _symbol: Symbol) -> Result<Option<f64>, CarriedRefusal> {
        Ok(None)
    }
}

/// What a lane does with the book of its stream.
#[derive(Clone, Copy)]
enum LaneBook {
    /// No book (a non-book stream).
    None,
    /// The DOM's top levels and its health on the `depth` stream.
    Dom(usize),
    /// The lossless whole book on the `book` stream.
    Whole,
}

/// The bound of one bars fill, end to end (the module doc): its REST read behind the seed worker's queue and gate (a
/// venue's agent bounds a read: binance's 10 s), and its one retry; the lane's live events wait in its buffer meanwhile.
const FILL_TIMEOUT: Duration = Duration::from_secs(20);

/// How recently the period after a fill's newest closed bar may have closed for the fill to ask once more (ms): a
/// venue's REST may not hold a bar its socket closed a moment ago.
const FILL_LAG_MS: i64 = 5_000;

/// How long a fill waits before it asks once more.
const FILL_RETRY_AFTER: Duration = Duration::from_secs(2);

/// A warm-up a lane runs when its stream first opens.
type Warmup = Box<dyn FnOnce(&DataClientBusLane) + Send>;

/// A bars lane's fill ([`DataClientBusClientVenue::FILLS_BARS`]), armed as a warm-up at each drop.
type Fill = Arc<dyn Fn(&DataClientBusLane) + Send + Sync>;

/// A lane's warm-up state.
#[derive(Default)]
struct Warm {
    /// The warm-up, until the stream first opens; a bars fill a drop armed, until the stream opens again.
    pending: Option<Warmup>,
    /// `Some` while a warm-up runs: what the stream delivered meanwhile (and, after a drop while it ran, what came
    /// after the drop, until the fill that drop armed runs).
    buffer: Option<Vec<(DataClientEvent, u64)>>,
    /// The stream delivered a quote: a first-quote seed that answers later writes nothing.
    quoted: bool,
    /// A warm-up's thread runs.
    running: bool,
    /// The stream is open: an `Open`, and no `Down` since.
    open: bool,
    /// A drop came while a warm-up ran, after the buffer's first `n` events.
    hole_at: Option<usize>,
}

/// One client lane: a holder that writes a session's sink (the module doc).
pub struct DataClientBusLane {
    me: Weak<DataClientBusLane>,
    sink: Arc<dyn DataClientSink>,
    wake: Arc<dyn Fn() + Send + Sync>,
    venue: &'static str,
    instrument: InstrumentKey,
    series: Option<SeriesKey>,
    book: LaneBook,
    /// The client's status line and the lane's key in its words (`None`: the lane writes none).
    status: Option<(Arc<Mutex<DataClientStatus>>, &'static str, String)>,
    warm: Mutex<Warm>,
    /// Raised when the lane is let go: a warm-up that answers later writes nothing.
    gone: AtomicBool,
    /// [`DataClientBusClientVenue::BAR_CLOSE_TICK`].
    bar_close_tick: bool,
    /// A bars lane's fill; `None` on every other lane and where the venue does not fill.
    fill: Option<Fill>,
    /// The open of the newest closed bar the lane handed (a close, an inferred close, a seed's, a fill's); `i64::MIN`:
    /// none yet. A fill asks for the bars after it.
    last_close: AtomicI64,
    /// The open of the newest closed bar a FILL handed; `i64::MIN`: none yet. A close at or before it is never handed.
    fill_close: AtomicI64,
}

impl DataClientBusLane {
    fn set(&self, state: DataClientConnectionState, text: String) {
        if let Some((status, _, _)) = &self.status {
            set_status(status, &*self.wake, self.venue, DataClientStatus::new(state, text));
        }
    }

    fn key(&self) -> &str {
        self.status.as_ref().map_or("", |(_, _, key)| key.as_str())
    }

    fn healthy(&self) {
        if let Some((_, display, _)) = &self.status {
            self.set(DataClientConnectionState::Connected, live_status(display));
        }
    }

    /// One event to the sink, its tick labelled with the lane's own symbol (a stream's frame is shared by holders that
    /// may spell the instrument apart). A close of a period a fill handed is dropped, whenever it comes.
    fn emit(&self, mut event: DataClientEvent) {
        let handed = match &event {
            DataClientEvent::BarSeed(bars) => bars.last().map(|b| b.timestamp),
            DataClientEvent::BarFill(bars) => bars.last().map(|b| b.timestamp).inspect(|&last| {
                self.fill_close.fetch_max(last, Ordering::Relaxed);
            }),
            other => {
                let open = closed_open(other);
                // The venue's stored bar wins over a live close of its period (a whole one, a truncated one).
                if open.is_some_and(|open| open <= self.fill_close.load(Ordering::Relaxed)) {
                    return;
                }
                open
            }
        };
        if let Some(open) = handed {
            self.last_close.fetch_max(open, Ordering::Relaxed);
        }
        let symbol = self.instrument.symbol;
        match &mut event {
            DataClientEvent::Quote(quote) => quote.symbol = symbol,
            DataClientEvent::Trade(trade) => trade.symbol = symbol,
            DataClientEvent::Trades(trades) => trades.iter_mut().for_each(|t| t.symbol = symbol),
            _ => {}
        }
        if !self.bar_close_tick
            && let DataClientEvent::Bar(BarKline { bar, closed }) = event
        {
            // A bar that is no last-price snapshot reaches the bar lane alone.
            if let Some(series) = self.series {
                if closed {
                    self.sink.close_bar(series, bar);
                } else {
                    self.sink.forming_bar(series, bar);
                }
                (self.wake)();
            }
            return;
        }
        emit(&*self.sink, &*self.wake, self.venue, self.instrument, self.series, event);
    }

    /// The warm-up answered: what it wrote is written, then the buffer, and the lane is live.
    /// After a drop while it ran, only what came before the drop: what came after waits for the fill that drop armed,
    /// run now when the stream is open again, else at its next open.
    fn warmed(&self, keep: impl Fn(u64) -> bool) {
        let mut warm = lock(&self.warm);
        let mut buffer = warm.buffer.take().unwrap_or_default();
        let after_drop = warm.hole_at.take().map(|at| buffer.split_off(at));
        for (event, seq) in buffer {
            if keep(seq) && !self.gone.load(Ordering::Relaxed) {
                self.emit(event);
            }
        }
        warm.running = false;
        warm.buffer = after_drop;
        if warm.open
            && warm.buffer.is_some()
            && let Some(fill) = warm.pending.take()
        {
            self.start(&mut warm, fill);
        }
    }

    /// Run `warmup` on a thread of its own while the stream's events wait in the buffer (one a drop carried over is
    /// kept). No thread, no warm-up: the buffer goes out and the lane streams live from here.
    fn start(&self, warm: &mut Warm, warmup: Warmup) {
        warm.buffer.get_or_insert_with(Vec::new);
        let me = self.me.clone();
        let spawned = std::thread::Builder::new().name("gw-md-warm".into()).spawn(move || {
            if let Some(lane) = me.upgrade() {
                warmup(&lane);
            }
        });
        warm.running = spawned.is_ok();
        if !warm.running {
            for (event, _) in warm.buffer.take().unwrap_or_default() {
                self.emit(event);
            }
        }
    }

    /// The connection dropped: a lane that fills and has handed a close arms its fill in the warm-up slot, once per
    /// hole; a warm-up running now keeps what it buffered before the drop apart from what comes after.
    fn mark_hole(&self, warm: &mut Warm) {
        let Some(fill) = &self.fill else { return };
        if warm.pending.is_some() || self.last_close.load(Ordering::Relaxed) == i64::MIN {
            return;
        }
        let fill = Arc::clone(fill);
        warm.pending = Some(Box::new(move |lane: &DataClientBusLane| fill(lane)));
        warm.hole_at = warm.buffer.as_ref().map(Vec::len);
    }
}

/// The open of the closed bar `event` hands (a close, an inferred close); `None` for any other event.
fn closed_open(event: &DataClientEvent) -> Option<i64> {
    match event {
        DataClientEvent::Bar(BarKline { bar, closed: true })
        | DataClientEvent::InferredClose(bar) => Some(bar.timestamp),
        _ => None,
    }
}

impl DataClientBusHolder for DataClientBusLane {
    fn event(&self, stream: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        match event {
            // A DOM writes the book's top levels alone, never what the book says beside it (its record, a quote).
            DataClientBusHolderEvent::Data(..) if matches!(self.book, LaneBook::Dom(_)) => {}
            DataClientBusHolderEvent::Data(data, seq) => {
                let mut warm = lock(&self.warm);
                if matches!(data, DataClientEvent::Quote(_)) {
                    warm.quoted = true;
                }
                match warm.buffer.as_mut() {
                    Some(buffer) => buffer.push((data.clone(), seq)),
                    None => self.emit(data.clone()),
                }
            }
            DataClientBusHolderEvent::Book(book) => match self.book {
                LaneBook::Dom(levels) => publish_top(
                    &*self.sink,
                    &*self.wake,
                    self.venue,
                    self.instrument.symbol.as_str(),
                    book,
                    levels,
                ),
                LaneBook::Whole => self.sink.book(self.instrument, Arc::clone(book)),
                LaneBook::None => {}
            },
            DataClientBusHolderEvent::Health(status) => {
                let symbol = self.instrument.symbol.as_str();
                let (label, tape) = match (self.book, stream) {
                    (LaneBook::Dom(_), _) => (StreamLabel::Depth, false),
                    (LaneBook::Whole, _) => (StreamLabel::Book, false),
                    // A top-of-book outage is the quote TAPE's hole too, which the recorder stores only under its
                    // own word, never `quotes` (`StreamWord::TapeHole`, decision 0193).
                    (LaneBook::None, DataClientBusStream::Top(_)) => (StreamLabel::Quotes, true),
                    // A trades stream's health, where its venue's voice gives it one (polymarket's), on `trades`.
                    (LaneBook::None, DataClientBusStream::Trades(_)) => {
                        (StreamLabel::Trades, false)
                    }
                    // A bars stream's health is said on its interval (a venue whose voice gives it one: oanda, ig).
                    (LaneBook::None, DataClientBusStream::Bars(_, interval)) => {
                        let word = StreamWord::Bars(*interval);
                        self.sink.stream_status(self.venue, symbol, word, status);
                        return;
                    }
                    (LaneBook::None, _) => return,
                };
                self.sink.stream_status(self.venue, symbol, StreamWord::Lane(label), status);
                if tape {
                    self.sink.stream_status(self.venue, symbol, StreamWord::TapeHole, status);
                }
            }
            DataClientBusHolderEvent::Open => {
                let mut warm = lock(&self.warm);
                warm.open = true;
                if !warm.running
                    && let Some(warmup) = warm.pending.take()
                {
                    self.start(&mut warm, warmup);
                }
            }
            DataClientBusHolderEvent::Live => self.healthy(),
            DataClientBusHolderEvent::Down(why) => {
                let key = self.key().to_string();
                self.set(
                    DataClientConnectionState::Error,
                    format!("{key} ws error (reconnecting): {why}"),
                );
                let mut warm = lock(&self.warm);
                warm.open = false;
                self.mark_hole(&mut warm);
            }
        }
    }
}

/// A subscription of the client: its lane's lease, and the lane (a bars lane's mark pairing names it).
struct Held {
    lease: DataClientBusLease,
    lane: Arc<DataClientBusLane>,
}

/// A session's `DataClient` over `V`'s engine (the module doc). `begin_shutdown` lets every stream go and keeps the
/// client usable; `shutdown` lets go of the engine too, so an engine only this client held ends with it (a borrowed
/// hand closes its connection: ibkr's data client and supervisor, ctrader's data-only actor), and any subscribe after it
/// is refused.
pub struct DataClientBusClient<V: DataClientBusClientVenue> {
    /// `None` once shut down.
    engine: Option<Arc<DataClientBusEngine<V>>>,
    sink: Arc<dyn DataClientSink>,
    wake: Arc<dyn Fn() + Send + Sync>,
    status: Arc<Mutex<DataClientStatus>>,
    mark_streams: bool,
    held: HashMap<DataClientSubscriptionId, Held>,
    mark_pairings: MarkPairings<DataClientSubscriptionId>,
    next_id: u64,
}

impl<V: DataClientBusClientVenue> DataClientBusClient<V> {
    /// A client of `engine` writing to `sink`; `wake` is the GUI repaint nudge (`|| {}` headless).
    pub fn new(
        engine: Arc<DataClientBusEngine<V>>,
        sink: Arc<dyn DataClientSink>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            engine: Some(engine),
            sink,
            wake: Arc::new(wake),
            status: Arc::new(Mutex::new(DataClientStatus::new(
                DataClientConnectionState::Connecting,
                format!("connecting to {}…", V::DISPLAY),
            ))),
            mark_streams: V::MARK_STREAMS_DEFAULT_ON,
            held: HashMap::new(),
            mark_pairings: MarkPairings::default(),
            next_id: 0,
        }
    }

    /// Apply the venue's `mark_streams` row (decision 0095); `None` keeps the venue's default.
    #[must_use]
    pub fn with_mark_streams(mut self, stored: Option<bool>) -> Self {
        self.mark_streams = stored.unwrap_or(V::MARK_STREAMS_DEFAULT_ON);
        self
    }

    /// The client's one status line, as its lanes last wrote it.
    #[must_use]
    pub fn status(&self) -> DataClientStatus {
        lock(&self.status).clone()
    }

    /// How many subscriptions the client holds (a paired mark included).
    #[must_use]
    pub fn held(&self) -> usize {
        self.held.len()
    }

    /// The engine, until the client is shut down.
    fn engine(&self) -> Result<&Arc<DataClientBusEngine<V>>, DataClientError> {
        self.engine.as_ref().ok_or_else(|| {
            let venue = V::VENUE.word();
            // not-a-refusal: a subscribe after the shutdown is the caller's own bug, said in words
            DataClientError::Subscribe(
                format!("{venue}: the market-data client is shut down").into(),
            )
        })
    }

    /// Hold `stream` with a lane of `book` shape, `warmup` and `fill`, keyed `key` in its words.
    fn hold(
        &mut self,
        stream: DataClientBusStream,
        series: Option<SeriesKey>,
        book: LaneBook,
        key: String,
        warmup: Option<Warmup>,
        fill: Option<Fill>,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let instrument = InstrumentKey { venue: V::VENUE, symbol: stream.symbol() };
        let lane = Arc::new_cyclic(|me| DataClientBusLane {
            me: me.clone(),
            sink: Arc::clone(&self.sink),
            wake: Arc::clone(&self.wake),
            venue: V::VENUE.word(),
            instrument,
            series,
            book,
            status: Some((Arc::clone(&self.status), V::DISPLAY, key)),
            warm: Mutex::new(Warm { pending: warmup, ..Warm::default() }),
            gone: AtomicBool::new(false),
            bar_close_tick: V::BAR_CLOSE_TICK,
            fill,
            last_close: AtomicI64::new(i64::MIN),
            fill_close: AtomicI64::new(i64::MIN),
        });
        let engine = self.engine()?;
        // A book lane holds its book on the grid its venue answers for the symbol.
        let grid = match stream {
            DataClientBusStream::Book(symbol) => {
                engine.venue().book_grid(symbol).map_err(DataClientError::Subscribe)?
            }
            _ => None,
        };
        let lease = engine.hold(
            stream,
            Arc::clone(&lane) as Arc<dyn DataClientBusHolder>,
            grid,
            DataClientBusPriority::Other,
        )?;
        self.next_id += 1;
        let id = DataClientSubscriptionId(self.next_id);
        self.held.insert(id, Held { lease, lane });
        Ok(id)
    }

    /// A tick lane: the caps row (a venue's price lane asks none), then the stream.
    fn tick(
        &mut self,
        label: StreamLabel,
        stream: DataClientBusStream,
        book: LaneBook,
        warmup: Option<Warmup>,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        if !(V::PRICE_LANE && label == StreamLabel::Quotes) {
            require_live_verb(V::VENUE, DataLane::Tick(label))?;
        }
        let key = format!("{} {}", stream.symbol().as_str(), label.word());
        self.hold(stream, None, book, key, warmup, None)
    }

    /// Let `id` go: its lease, and the lane's late warm-up.
    fn release(&mut self, id: DataClientSubscriptionId) {
        if let Some(held) = self.held.remove(&id) {
            held.lane.gone.store(true, Ordering::Relaxed);
            held.lease.release();
        }
    }
}

/// A bars lane's warm-up: the seed, its newest bar forming where the venue's is, the healthy text; then the buffer.
fn bars_warmup<V: DataClientBusClientVenue>(
    engine: Arc<DataClientBusEngine<V>>,
    symbol: Symbol,
    interval: BarInterval,
) -> Warmup {
    Box::new(move |lane: &DataClientBusLane| {
        match engine.venue().bars_seed(symbol, interval) {
            Ok(mut bars) if !lane.gone.load(Ordering::Relaxed) => {
                if let Some(series) = lane.series {
                    let forming =
                        if V::SEED_LAST_BAR_FORMING && bars.len() > 1 { bars.pop() } else { None };
                    if let Some(last) = bars.last() {
                        lane.last_close.fetch_max(last.timestamp, Ordering::Relaxed);
                    }
                    lane.sink.seed_bars(series, bars);
                    if let Some(f) = forming {
                        lane.sink.bar_close_tick(series.instrument, f.close, f.timestamp);
                        lane.sink.forming_bar(series, f);
                    }
                }
                lane.healthy();
            }
            Ok(_) => {}
            Err(e) => {
                let key = lane.key().to_string();
                lane.set(DataClientConnectionState::Error, format!("{key} seed error: {e}"));
            }
        }
        lane.warmed(|_| true);
    })
}

/// A bars lane's fill of `symbol`'s `interval`, `step_ms` wide (the module doc's bars fill): the venue's `bars_seed`
/// asked on `engine`'s seed worker, the bars after the lane's last handed close that closed by the engine's clock
/// handed as ONE `fill_bars`, then the buffer (the lane's `emit` drops each close the fill holds, buffered or later). A
/// failed fill lets the buffer go as it is and says one WARN.
fn bars_fill<V: DataClientBusClientVenue>(
    engine: &Arc<DataClientBusEngine<V>>,
    symbol: Symbol,
    interval: BarInterval,
    step_ms: i64,
) -> Fill {
    let (engine, clock) = (Arc::downgrade(engine), engine.clock());
    Arc::new(move |lane: &DataClientBusLane| {
        let after = lane.last_close.load(Ordering::Relaxed);
        let deadline = Instant::now() + FILL_TIMEOUT;
        let fetched = ask_fill(&engine, symbol, interval, deadline).and_then(|bars| {
            let now = clock();
            let closed = bars.iter().filter(|b| b.closed_at(step_ms, now)).map(|b| b.timestamp);
            let newest = closed.fold(after, i64::max);
            // The period after the newest closed bar the answer holds closed a moment ago: asked once more.
            if (0..FILL_LAG_MS).contains(&(now - (newest + 2 * step_ms))) {
                std::thread::sleep(
                    FILL_RETRY_AFTER.min(deadline.saturating_duration_since(Instant::now())),
                );
                return ask_fill(&engine, symbol, interval, deadline);
            }
            Ok(bars)
        });
        match fetched {
            Ok(bars) => {
                let now = clock();
                let bars: Vec<Bar> = bars
                    .into_iter()
                    .filter(|b| b.timestamp > after && b.closed_at(step_ms, now))
                    .collect();
                if !bars.is_empty() && !lane.gone.load(Ordering::Relaxed) {
                    lane.emit(DataClientEvent::BarFill(bars));
                }
            }
            Err(e) => {
                if !lane.gone.load(Ordering::Relaxed) {
                    tracing::warn!(
                        venue = lane.venue,
                        series = lane.key(),
                        after_open_ms = after,
                        error = %e,
                        "a bars lane's fill after its connection's drop failed: the live bars go on, and the bars \
                         after its last close stay missing"
                    );
                }
            }
        }
        lane.warmed(|_| true);
    })
}

/// One ask of a fill on `engine`'s seed worker ([`DataClientBusEngine::request_fill`]), its answer waited for until
/// `deadline`.
fn ask_fill<V: DataClientBusClientVenue>(
    engine: &Weak<DataClientBusEngine<V>>,
    symbol: Symbol,
    interval: BarInterval,
    deadline: Instant,
) -> Result<Vec<Bar>, String> {
    let (answer, answered) = channel();
    let Some(engine) = engine.upgrade() else {
        // not-a-refusal: a fill's outcome for the gatewayhub's log, answering nobody
        return Err("the market-data engine is gone".to_string());
    };
    engine.request_fill(
        &DataClientBusStream::Bars(symbol, interval),
        move |venue: &V| venue.bars_seed(symbol, interval),
        move |bars| {
            let _ = answer.send(bars);
        },
    );
    drop(engine);
    match answered.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(bars) => bars,
        // not-a-refusal: a fill's outcome for the gatewayhub's log, answering nobody
        Err(RecvTimeoutError::Timeout) => Err(format!("no answer within {FILL_TIMEOUT:?}")),
        // not-a-refusal: a fill's outcome for the gatewayhub's log, answering nobody
        Err(RecvTimeoutError::Disconnected) => Err("the market-data engine is gone".to_string()),
    }
}

/// The ONE place a decoded event reaches the sink, through the TYPED tick verbs under the lane's `instrument` (the
/// series symbol, keyed once per lane) and, for a bar, the lane's `series` (keyed once per bars lane; `None` on every
/// other lane, which decodes no bar). A bar ticks the bar-close cache, then lands on the closed (lossless) or forming
/// (conflating) lane, and a close the decoder inferred from its successor's push lands on the closed lane alone (that
/// push ticks the cache); a print passes the one trade guard ([`emit_trade`]); a quote takes its receive time, and a
/// quote with no venue time takes it as its `ts` too (`crate::depth::stamp_quote`, the A1 rule, B-21); a book a lane
/// folds itself lands whole on the lossless `book` lane, and a full-depth snapshot on the DOM's `l2_snapshot`. Every
/// event that reached the sink fires the wake nudge once, a funding rate and an inferred close excepted (each rides a
/// frame whose mark or forming bar wakes).
fn emit(
    sink: &dyn DataClientSink,
    wake: &(dyn Fn() + Send + Sync),
    venue: &str,
    instrument: InstrumentKey,
    series: Option<SeriesKey>,
    event: DataClientEvent,
) {
    match event {
        DataClientEvent::Bar(BarKline { bar, closed }) => {
            // A candle close is not the venue mark: it feeds the bar-close cache, never `mark_tick`.
            sink.bar_close_tick(instrument, bar.close, bar.timestamp);
            match series {
                Some(series) if closed => sink.close_bar(series, bar),
                Some(series) => sink.forming_bar(series, bar),
                None => {}
            }
        }
        DataClientEvent::InferredClose(bar) => {
            if let Some(series) = series {
                sink.close_bar(series, bar);
            }
            return;
        }
        DataClientEvent::BarSeed(bars) => {
            if let Some(series) = series {
                sink.seed_bars(series, bars);
            }
        }
        // A fill moves no price slot, as a seed.
        DataClientEvent::BarFill(bars) => {
            if let Some(series) = series {
                sink.fill_bars(series, bars);
            }
        }
        // What the venue said of the stream, under its own word: written as it is.
        DataClientEvent::Delay(word, delay) => {
            sink.data_delay(venue, instrument.symbol.as_str(), word, delay);
            return;
        }
        DataClientEvent::Status(word, status) => {
            sink.stream_status(venue, instrument.symbol.as_str(), word, status);
            return;
        }
        DataClientEvent::Book(DataClientBook(book)) => sink.book(instrument, book),
        DataClientEvent::BookUpdate(DataClientBookUpdate(update)) => {
            sink.book_update(instrument, update);
        }
        DataClientEvent::DepthSnapshot { tick_size, bids, asks, ts } => {
            sink.l2_snapshot(venue, instrument.symbol.as_str(), tick_size, bids, asks, ts);
        }
        DataClientEvent::Mark(DataClientMark { px, ts }) => sink.mark_tick(instrument, px, ts),
        DataClientEvent::Funding(funding) => {
            sink.funding(instrument, funding);
            return;
        }
        DataClientEvent::Quote(mut quote) => {
            stamp_quote(&mut quote);
            sink.quote(instrument, quote);
        }
        DataClientEvent::Trade(trade) => {
            if !emit_trade(sink, instrument, trade) {
                return;
            }
        }
        DataClientEvent::Trades(trades) => {
            for trade in trades {
                emit_trade(sink, instrument, trade);
            }
        }
        // A tick pump's book words: the engine publishes the book it folds, and a lane that folds its own hands it
        // over as `Book`.
        DataClientEvent::BookUpdated { .. }
        | DataClientEvent::Resync
        | DataClientEvent::Ignored => {
            return;
        }
    }
    wake();
}

/// One print to the sink: refused by the one trade guard (a price or size that is not finite and
/// positive), else stamped with its receive time. `false` when it was refused.
fn emit_trade(sink: &dyn DataClientSink, instrument: InstrumentKey, mut trade: TickTrade) -> bool {
    if !crate::is_valid_trade(trade.price, trade.size) {
        return false;
    }
    trade.local_timestamp = now_ms();
    sink.trade(instrument, trade);
    true
}

/// A quotes lane's first-quote seed ([`DataClientBusClientVenue::quote_seed`]), on a thread of its own from the
/// subscribe, beside the stream's open: its quote is written only when the stream delivered none first, so a seed
/// never lands after a live quote. No thread, or a failed fetch: the stream's quotes alone, as without a seed.
fn quote_seed<V: DataClientBusClientVenue>(
    engine: Arc<DataClientBusEngine<V>>,
    lane: Arc<DataClientBusLane>,
    symbol: Symbol,
) {
    let _ = std::thread::Builder::new().name("gw-md-warm".into()).spawn(move || {
        let Ok(Some(quote)) = engine.venue().quote_seed(symbol) else { return };
        let warm = lock(&lane.warm);
        if !warm.quoted && !lane.gone.load(Ordering::Relaxed) {
            lane.emit(DataClientEvent::Quote(quote));
        }
    });
}

/// A trade tape's warm-up: the newest prints, then the buffered live ones past the warm-up's last id.
fn trades_warmup<V: DataClientBusClientVenue>(
    engine: Arc<DataClientBusEngine<V>>,
    symbol: Symbol,
) -> Warmup {
    Box::new(move |lane: &DataClientBusLane| {
        let warm = engine.venue().trades_warmup(symbol).unwrap_or_else(|e| {
            // An empty seed, not a reconnect: the buffered live prints are still good data.
            let key = lane.key().to_string();
            lane.set(DataClientConnectionState::Error, format!("{key} warmup error: {e}"));
            Vec::new()
        });
        // No warm-up print, no splice: every buffered live print stays (a live-only tape's prints carry no id).
        let last = warm.last().map(|(_, id)| *id);
        {
            let _order = lock(&lane.warm);
            if !lane.gone.load(Ordering::Relaxed) {
                for (mut trade, _) in warm {
                    trade.symbol = lane.instrument.symbol;
                    emit_trade(&*lane.sink, lane.instrument, trade);
                }
                (lane.wake)();
            }
        }
        lane.warmed(|id| last.is_none_or(|last| id > last));
    })
}

impl<V: DataClientBusClientVenue> DataClient for DataClientBusClient<V> {
    fn subscribe_bars(
        &mut self,
        symbol: Symbol,
        interval: BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        require_live_verb(V::VENUE, DataLane::Bars(interval))?;
        let word = interval.to_string();
        let engine = Arc::clone(self.engine()?);
        engine.venue().refuse_bars(&word).map_err(DataClientError::Subscribe)?;
        let series = SeriesKey { instrument: InstrumentKey { venue: V::VENUE, symbol }, interval };
        let warmup = V::SEEDS_BARS.then(|| bars_warmup(Arc::clone(&engine), symbol, interval));
        // A series with no fixed width (`1w`, a trade count) is never filled.
        let fill = (interval.step_ms())
            .filter(|_| V::FILLS_BARS)
            .map(|step| bars_fill(&engine, symbol, interval, step));
        let key = format!("{}@{word}", symbol.as_str());
        let id = self.hold(
            DataClientBusStream::Bars(symbol, interval),
            Some(series),
            LaneBook::None,
            key,
            warmup,
            fill,
        )?;
        // At most ONE mark stream per symbol per client, ref-counted. Fail-soft: a mark the engine refuses leaves
        // the bars live and valuation on the bar-close rung.
        let pair = self.mark_streams && engine.venue().pairs_mark(symbol.as_str());
        if !self.mark_pairings.attach(id, symbol.as_str(), pair) {
            let key = format!("{} mark", symbol.as_str());
            if let Ok(mark) =
                self.hold(DataClientBusStream::Mark(symbol), None, LaneBook::None, key, None, None)
            {
                self.mark_pairings.record(id, symbol.as_str(), mark);
            }
        }
        Ok(id)
    }

    fn subscribe_quotes(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let id =
            self.tick(StreamLabel::Quotes, DataClientBusStream::Top(symbol), LaneBook::None, None)?;
        if V::SEEDS_QUOTES
            && let (Some(held), Some(engine)) = (self.held.get(&id), &self.engine)
        {
            quote_seed(Arc::clone(engine), Arc::clone(&held.lane), symbol);
        }
        Ok(id)
    }

    fn subscribe_trades(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let warmup = trades_warmup(Arc::clone(self.engine()?), symbol);
        self.tick(
            StreamLabel::Trades,
            DataClientBusStream::Trades(symbol),
            LaneBook::None,
            Some(warmup),
        )
    }

    fn subscribe_book(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.tick(StreamLabel::Book, DataClientBusStream::Book(symbol), LaneBook::Whole, None)
    }

    fn subscribe_depth(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.tick(
            StreamLabel::Depth,
            DataClientBusStream::Book(symbol),
            LaneBook::Dom(V::DEPTH_LEVELS),
            None,
        )
    }

    /// Let exactly the stream `id` names go, and its paired mark when this was the last bars subscription holding it.
    /// An unknown id is a no-op. Never blocks: the engine stops a stream nobody holds on its own thread.
    fn unsubscribe(&mut self, id: DataClientSubscriptionId) {
        if let Some(mark) = self.mark_pairings.detach(id) {
            self.release(mark);
        }
        self.release(id);
    }

    /// Let every stream go at once (nothing here joins anything); the client may subscribe again.
    fn begin_shutdown(&mut self) {
        self.mark_pairings.clear();
        let ids: Vec<DataClientSubscriptionId> = self.held.keys().copied().collect();
        for id in ids {
            self.release(id);
        }
    }

    /// Let every stream go, then the engine (the type's doc).
    fn shutdown(&mut self) {
        self.begin_shutdown();
        self.engine = None;
    }
}

impl<V: DataClientBusClientVenue> Drop for DataClientBusClient<V> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// A tick pump: the holder that writes a pump's tick lane (`crate::depth::FeedTickSender`). Its book is the shallow
/// book stream's on the pump's grid, its link the BOOK stream's health (the reconcile gate's evidence); a top-of-book or
/// trades connection's reset shows on the quotes and trades alone, which resume after the row's backoff.
///
/// **A push that finds the core gone ends the hold** (`CoreGone`: the lane's consumer has exited): the pump pushes
/// nothing more and lets its three streams go through their own leases, on a thread of its own (a holder never calls
/// the engine from its `event`), so the engine stops each stream it was the last holder of. A push that fails before
/// [`hold_ticks`] has handed the leases in ends nothing: the next one does.
pub struct DataClientBusTicks {
    pump: FeedTickSender,
    symbol: Symbol,
    /// The pump's leases, once all three streams are held: a `Weak`, so the owner's drop still lets them go.
    hold: OnceLock<Weak<[DataClientBusLease]>>,
    /// Raised by the push that ended the hold: nothing is pushed after it.
    ended: AtomicBool,
}

impl DataClientBusTicks {
    /// The core is gone: let the pump's streams go, once. Only the `Weak` crosses to the thread, so no lease is ever
    /// dropped (and released) here, under the connection's lock.
    fn end(&self) {
        let Some(hold) = self.hold.get() else { return };
        if self.ended.swap(true, Ordering::Relaxed) {
            return;
        }
        let hold = Weak::clone(hold);
        let spawned = std::thread::Builder::new().name("gw-md-gone".into()).spawn(move || {
            if let Some(leases) = hold.upgrade() {
                leases.iter().for_each(DataClientBusLease::release);
            }
        });
        if let Err(e) = spawned {
            tracing::error!(
                symbol = %self.symbol, error = %e,
                "a tick pump whose core is gone pushes nothing more, but its streams stay held until its owner lets \
                 them go: no thread to let them go on"
            );
        }
    }
}

impl DataClientBusHolder for DataClientBusTicks {
    fn event(&self, stream: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        if self.ended.load(Ordering::Relaxed) {
            return;
        }
        let pushed = match event {
            DataClientBusHolderEvent::Book(book) => self.pump.book(book),
            DataClientBusHolderEvent::Health(status) if stream.class() == MarketDataClass::Book => {
                self.pump.link(status);
                Ok(())
            }
            // What a book says beside itself (a record, a derived quote) is the book lane's; the pump's quotes and
            // trades are its own streams'.
            DataClientBusHolderEvent::Data(..) if stream.class() == MarketDataClass::Book => Ok(()),
            DataClientBusHolderEvent::Data(DataClientEvent::Quote(quote), _) => {
                let mut quote = quote.clone();
                quote.symbol = self.symbol;
                self.pump.quote(quote)
            }
            DataClientBusHolderEvent::Data(DataClientEvent::Trade(trade), _) => {
                let mut trade = trade.clone();
                trade.symbol = self.symbol;
                self.pump.trade(trade)
            }
            DataClientBusHolderEvent::Data(DataClientEvent::Trades(trades), _) => {
                trades.iter().try_for_each(|trade| {
                    let mut trade = trade.clone();
                    trade.symbol = self.symbol;
                    self.pump.trade(trade)
                })
            }
            _ => Ok(()),
        };
        if pushed.is_err() {
            self.end();
        }
    }
}

/// A pump's hold on its three streams (book, top, trades): dropping it, or [`DataClientBusTickLease::stop`], lets
/// them go, and so does a push that finds the core gone ([`DataClientBusTicks`]). Never blocks.
#[derive(Debug)]
pub struct DataClientBusTickLease {
    /// The book's lease first, then the top's and the trades'.
    leases: Arc<[DataClientBusLease]>,
}

impl DataClientBusTickLease {
    /// Let every stream of the pump go now.
    pub fn stop(&self) {
        self.leases.iter().for_each(DataClientBusLease::release);
    }

    /// Move the pump's book onto the `tick` grid (its symbol's grid moved, G4-b): the book alone, its quotes and trades
    /// untouched ([`DataClientBusLease::regrid`]).
    pub fn regrid(&self, tick: f64) {
        if let Some(book) = self.leases.first() {
            book.regrid(tick);
        }
    }
}

/// Hold `symbol`'s pump on `engine`: its shallow book on the `grid` tick (the symbol's grid cell's, G4-b; `None`: the
/// grid its seed infers), its seeds first in the queue (a trading holder's), its top of book and its trades, into
/// `ticks`. The hold ends on its own when a push finds `ticks`' core gone ([`DataClientBusTicks`]).
///
/// # Errors
/// A stream the engine refused, in its words.
pub fn hold_ticks<V: DataClientBusVenue>(
    engine: &DataClientBusEngine<V>,
    symbol: &str,
    grid: Option<f64>,
    ticks: TickSender,
) -> Result<DataClientBusTickLease, String> {
    let pump = FeedTickSender::new(V::VENUE, symbol, ticks);
    let symbol = Symbol::new(symbol);
    let ticks = Arc::new(DataClientBusTicks {
        pump,
        symbol,
        hold: OnceLock::new(),
        ended: AtomicBool::new(false),
    });
    let holder = Arc::clone(&ticks) as Arc<dyn DataClientBusHolder>;
    let mut leases = Vec::with_capacity(3);
    for (stream, grid) in [
        (DataClientBusStream::ShallowBook(symbol), grid),
        (DataClientBusStream::Top(symbol), None),
        (DataClientBusStream::Trades(symbol), None),
    ] {
        let lease = engine
            .hold(stream, Arc::clone(&holder), grid, DataClientBusPriority::Trading)
            .map_err(|e| e.to_string())?;
        leases.push(lease);
    }
    let leases: Arc<[DataClientBusLease]> = leases.into();
    let _ = ticks.hold.set(Arc::downgrade(&leases));
    Ok(DataClientBusTickLease { leases })
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod client_tests;

#[cfg(test)]
#[path = "client_fill_tests.rs"]
mod client_fill_tests;
