//! **A connection the venue's exec side owns: the engine BORROWS it** (a `Borrowed` row: ctrader's actor socket, ibkr's
//! gateway data session, dukascopy's JForex sidecar; decision 0333 verdict 4). The engine never dials, reads, backs off
//! or closes that connection and runs no thread on it: the venue's hand opens it, subscribes and unsubscribes through
//! the venue's own handle, and the venue's own thread pushes every decoded event in ([`DataClientBusPush`]). What the
//! engine keeps of it, once for every such venue:
//!
//! - **The streams and their holders**, one stream per wire name however many hold it, on ONE connection carrying every
//!   class. The hand's subscribe ([`DataClientBusVenue::borrow_subscribe`]) goes out at a stream's first holder and,
//!   `joining`, at every later one (a venue that answers each holder: ctrader's trend-bar seed per subscribe), on the
//!   caller's thread, outside every engine lock but the hand's own (a venue may wait for its answer: dukascopy's
//!   `tick-acks`); its unsubscribe at its last holder. A subscribe the hand refuses is that hold's error in the venue's
//!   words: nothing is held, and the connection is never touched (a refusal is no transport end: ctrader's is the
//!   ORDER socket).
//! - **The lazy open**: the hand opens at the first stream held, on that caller's thread
//!   ([`DataClientBusVenue::borrow_open`]: ibkr dials through its gateway gate). An open that failed is REMEMBERED for the
//!   venue's session backoff: every hold inside it answers the same words and asks the venue nothing (ibkr's
//!   `REDIAL_AFTER`: a burst of orders is no burst of dials).
//! - **Dependent streams** ([`DataClientBusVenue::requires`]): a stream that stands on another of the wire (ctrader's
//!   trend bars on their symbol's spots) holds that one first, as a holder that takes nothing, so its subscribe goes out
//!   first and its unsubscribe only after the dependant's.
//! - **The cap**: a stream past its class's number on the row, counting the places the venue's own readers hold
//!   ([`DataClientBusVenue::places_in_use`]) and no stream only a dependant holds, is refused by its symbols
//!   (`RefusalDataClientBus::SymbolsFull`).
//! - **The pushed events**, in the bus's own vocabulary (`crate::data_client::bus::DataClientBusSpecEvent`), each
//!   routed to its stream by its symbol and class, never by the connection: a quote passes the one price check (owner
//!   ruling B-11); a bar seed reaches only the holders whose subscribe asked one, a bars fill every holder of its
//!   series; a delay label reaches the holders when
//!   first known and when it changes, and a later holder at once; a stream status reaches them as the venue said it,
//!   under its own word (ctrader's tape hole, ibkr's persistent refusal `GapStart`, decision 0220): never an engine
//!   rule.
//! - **The outage voice, the venue's** (`Down` and `Up`): `Down` opens ONE gap, at its time, on every held stream whose
//!   voice says gaps ([`DataClientBusVenue::voice`]) and has none open; `Up` closes each with `Live`; a holder that
//!   leaves a stream in a gap hears its `Live` (a window nobody closes trips the link dead-man). A venue whose outage is
//!   the recorder's alone (ctrader) gives its streams no gaps and says its tape holes itself.
//!   [`DataClientBusPush::reopened`] asks every held stream again through the hand, the streams others stand on first:
//!   the replay onto a connection the venue dialled again, or a sidecar that attached again.
//! - **A hand-off that never blocks the venue's reader** ([`DataClientBusVenue::PUSH_QUEUE`]): the events wait in a
//!   bounded queue one engine thread drains to the holders; a quote or a trade past the bound is dropped and counted,
//!   said once a minute, and every other event waits for room.
//!
//! Not served on a borrowed connection: a book, and the freshness and stall watches (each needs a connection thread).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use vike_data::DataClientError;
use vike_data::market_data_limits::MarketDataClass;
use vike_marketdata::{Bar, Symbol, TickQuote, TickTrade};
use vike_model::{SeriesKey, StreamDelay, StreamLabel, StreamStatus, StreamWord, Venue};
use vike_utility::errors::CarriedRefusal;
use vike_utility::mutex::lock;
use vike_venues::reconnect::ReconnectBackoff;

use super::{
    DataClientBusConnection, DataClientBusEngine, DataClientBusHolder, DataClientBusHolderEvent,
    DataClientBusLease, DataClientBusStream, DataClientBusVenue, DataClientBusWire, Inner,
    RefusalDataClientBus, duration_ms,
};
use crate::data_client::bus::{
    DataClientBusSpecDeliver, DataClientBusSpecEvent, quote_prices_hold,
};
use crate::data_client::event::{BarKline, DataClientEvent};
use crate::depth::FAULT_LOG_EVERY;

/// The name of the thread that drains a borrowed connection's hand-off ([`DataClientBusVenue::PUSH_QUEUE`]).
const DRAIN_THREAD: &str = "gw-md-drain";

/// What a holder of a borrowed stream is told when the venue says its connection is down.
const DOWN: &str = "the venue's connection is down";

/// The venue's way in to its engine (the module doc), handed to [`DataClientBusVenue::borrow_open`]; clone it freely.
/// Once the engine is gone it delivers nothing.
#[derive(Clone)]
pub struct DataClientBusPush {
    to: Weak<dyn Pushes>,
}

impl DataClientBusPush {
    /// One event of the venue's connection, routed to its stream (the module doc). A book is dropped: no borrowed
    /// connection serves one.
    pub fn deliver(&self, event: DataClientBusSpecEvent<'_>) {
        if let (Some(to), Some(event)) = (self.to.upgrade(), Pushed::of(event)) {
            to.push(event);
        }
    }

    /// [`Self::deliver`] as the bus's deliver, for a venue whose source writes a fixed sink
    /// (`crate::data_client::bus::DataClientBusSink`: its `attach` takes this).
    pub fn deliver_fn(&self) -> DataClientBusSpecDeliver {
        let push = self.clone();
        Box::new(move |event| push.deliver(event))
    }

    /// The venue's connection is back on a new handle (ibkr's re-dial, dukascopy's next sidecar): every held stream is
    /// asked again through the hand, the streams others stand on first, before this returns.
    ///
    /// ⚠ Never from the thread that answers a subscribe: the replay would wait for itself.
    ///
    /// # Errors
    /// The first subscribe the hand refused (the streams after it are not asked).
    pub fn reopened(&self) -> Result<(), DataClientError> {
        match self.to.upgrade() {
            Some(to) => to.replay(),
            None => Ok(()),
        }
    }
}

/// The engine end of a [`DataClientBusPush`], without its venue type.
trait Pushes: Send + Sync {
    /// One event, inline or through the hand-off.
    fn push(&self, event: Pushed);
    /// One event to its stream's holders, now.
    fn pushed(&self, event: Pushed);
    /// [`DataClientBusPush::reopened`].
    fn replay(&self) -> Result<(), DataClientError>;
}

/// A pushed event, owned (it may wait in the hand-off).
enum Pushed {
    Quote(Symbol, TickQuote),
    Trade(Symbol, TickTrade),
    Seed(SeriesKey, Vec<Bar>),
    Bar(SeriesKey, Bar, bool),
    Fill(SeriesKey, Vec<Bar>),
    Delay(Symbol, StreamWord, StreamDelay),
    Status(Symbol, StreamWord, StreamStatus),
    Down(i64),
    Up,
}

impl Pushed {
    fn of(event: DataClientBusSpecEvent<'_>) -> Option<Self> {
        Some(match event {
            DataClientBusSpecEvent::Quote { symbol, quote } => Pushed::Quote(symbol, quote),
            DataClientBusSpecEvent::Trade { symbol, trade } => Pushed::Trade(symbol, trade),
            DataClientBusSpecEvent::BarSeed { key, bars } => Pushed::Seed(key, bars),
            DataClientBusSpecEvent::Bar { key, bar, closed } => Pushed::Bar(key, bar, closed),
            DataClientBusSpecEvent::BarFill { key, bars } => Pushed::Fill(key, bars),
            DataClientBusSpecEvent::Delay { symbol, stream, delay } => {
                Pushed::Delay(Symbol::new(symbol), stream, delay)
            }
            DataClientBusSpecEvent::Status { symbol, stream, status } => {
                Pushed::Status(Symbol::new(symbol), stream, status)
            }
            DataClientBusSpecEvent::Down { at_ms } => Pushed::Down(at_ms),
            DataClientBusSpecEvent::Up => Pushed::Up,
            DataClientBusSpecEvent::Book { .. } | DataClientBusSpecEvent::BookUpdate { .. } => {
                return None;
            }
        })
    }

    /// A tick a full hand-off may drop (the next one is as good); every other event waits for room.
    fn droppable(&self) -> bool {
        matches!(self, Pushed::Quote(..) | Pushed::Trade(..))
    }
}

/// What the engine of a `Borrowed` row keeps (the module doc).
pub(super) struct Borrowed {
    /// The hand's calls (its open, subscribes, unsubscribes and replay), one at a time, and whether it is open.
    hand: Mutex<Hand>,
    /// The one connection's streams.
    link: Mutex<Link>,
    /// The hand-off ([`DataClientBusVenue::PUSH_QUEUE`]); `None`: the venue's thread delivers inline.
    queue: Option<SyncSender<Pushed>>,
    /// The hand-off's far end, until its drain starts.
    drained: Mutex<Option<Receiver<Pushed>>>,
    /// The drain thread.
    drain: Mutex<Option<JoinHandle<()>>>,
    stop: Arc<AtomicBool>,
    /// Ticks the full hand-off dropped since the journal last said so, and when it did.
    dropped: Mutex<(u64, Option<i64>)>,
}

/// The hand's state.
struct Hand {
    open: bool,
    /// The last open that failed: when, its words, and how long they stand (ms).
    failed: Option<(i64, CarriedRefusal, i64)>,
    backoff: ReconnectBackoff,
}

/// The borrowed connection's streams.
#[derive(Default)]
struct Link {
    streams: HashMap<String, Held>,
    /// Each held stream as a holder spelled it, to its wire name: a pushed event is routed by its own stream.
    names: HashMap<DataClientBusStream, String>,
    /// The connection's route, as its first stream named it.
    route: String,
    /// The venue said its connection is down (`Down`), and no `Up` since.
    down: bool,
}

/// One held stream.
struct Held {
    /// The stream, as its first holder spelled it: what the hand subscribed.
    stream: DataClientBusStream,
    class: MarketDataClass,
    holders: Vec<Holder>,
    /// Whether it says the connection's gaps ([`DataClientBusVenue::voice`]), and when its open one began.
    gaps: bool,
    gap: Option<i64>,
    /// The delay label last told, under the venue's word for the stream.
    label: Option<(StreamWord, StreamDelay)>,
    /// The hold on the stream this one stands on ([`DataClientBusVenue::requires`]), let go after its unsubscribe.
    needs: Option<DataClientBusLease>,
}

struct Holder {
    id: u64,
    stream: DataClientBusStream,
    holder: Arc<dyn DataClientBusHolder>,
    /// A dependant's hold: it takes nothing and counts toward no cap.
    dependant: bool,
    /// A bars holder whose subscribe asked a seed not answered yet.
    awaits_seed: bool,
}

/// The holder a dependant keeps on the stream it stands on: it takes nothing.
struct Takes;

impl DataClientBusHolder for Takes {
    fn event(&self, _: &DataClientBusStream, _: DataClientBusHolderEvent<'_>) {}
}

impl Borrowed {
    /// The borrowed connection of a venue whose session backoff is `backoff` and whose hand-off holds `queue` events
    /// (`0`: none).
    pub(super) fn new(backoff: ReconnectBackoff, queue: usize) -> Self {
        let (queue, drained) = match queue {
            0 => (None, None),
            n => {
                let (tx, rx) = sync_channel(n);
                (Some(tx), Some(rx))
            }
        };
        Self {
            hand: Mutex::new(Hand { open: false, failed: None, backoff }),
            link: Mutex::default(),
            queue,
            drained: Mutex::new(drained),
            drain: Mutex::new(None),
            stop: Arc::new(AtomicBool::new(false)),
            dropped: Mutex::new((0, None)),
        }
    }

    /// The one connection, while it carries a stream.
    pub(super) fn connection(&self) -> Option<DataClientBusConnection> {
        let link = lock(&self.link);
        let class = link.streams.values().next()?.class;
        let mut streams: Vec<String> = link.streams.keys().cloned().collect();
        streams.sort();
        Some(DataClientBusConnection { class, route: link.route.clone(), streams })
    }

    /// The one connection's streams of each class, in [`MarketDataClass::index`] order.
    pub(super) fn held_per_class(&self) -> [usize; 4] {
        let mut held = [0; 4];
        for stream in lock(&self.link).streams.values() {
            held[stream.class.index()] += 1;
        }
        held
    }
}

impl<V: DataClientBusVenue> Inner<V> {
    /// Start the hand-off's drain, where the venue asks one.
    ///
    /// # Errors
    /// The OS refused its thread.
    pub(super) fn start_drain(self: &Arc<Self>) -> Result<(), String> {
        let Some(borrowed) = &self.borrowed else { return Ok(()) };
        let Some(events) = lock(&borrowed.drained).take() else { return Ok(()) };
        let to = Arc::downgrade(self) as Weak<dyn Pushes>;
        let stop = Arc::clone(&borrowed.stop);
        let thread = std::thread::Builder::new()
            .name(DRAIN_THREAD.to_string())
            .spawn(move || drain(&to, &events, &stop))
            // not-a-refusal: the OS refused a thread at the engine's construction, the gatewayhub's own fault to report
            .map_err(|e| format!("{}: the market-data hand-off could not start: {e}", V::VENUE))?;
        *lock(&borrowed.drain) = Some(thread);
        Ok(())
    }

    /// The engine is going: the hand closes (the venue stops pushing) and the drain is joined.
    pub(super) fn close_borrowed(&self) {
        let Some(borrowed) = &self.borrowed else { return };
        if std::mem::take(&mut lock(&borrowed.hand).open) {
            self.venue.borrow_close();
        }
        borrowed.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = lock(&borrowed.drain).take() {
            let _ = thread.join();
        }
    }

    /// Open the hand if it is not (the module doc's lazy open), or answer the failure it remembers.
    fn open_hand(
        self: &Arc<Self>,
        hand: &mut Hand,
        stream: &DataClientBusStream,
    ) -> Result<(), DataClientError> {
        if hand.open {
            return Ok(());
        }
        let now = self.now();
        if let Some((at, refusal, stands)) = &hand.failed
            && now.saturating_sub(*at) < *stands
        {
            return Err(DataClientError::Subscribe(refusal.clone()));
        }
        let push = DataClientBusPush { to: Arc::downgrade(self) as Weak<dyn Pushes> };
        match self.venue.borrow_open(push) {
            Ok(()) => {
                hand.open = true;
                hand.failed = None;
                hand.backoff.reset();
                Ok(())
            }
            Err(failure) => {
                let symbol = stream.symbol().as_str().to_string();
                let refusal = RefusalDataClientBus::NoConnection {
                    venue: V::VENUE,
                    symbol,
                    why: failure.why,
                }
                .carried();
                let stands = duration_ms(hand.backoff.failed());
                hand.failed = Some((now, refusal.clone(), stands));
                Err(DataClientError::Subscribe(refusal))
            }
        }
    }

    /// A holder of the borrowed `wire` leaves: the stream's unsubscribe when it was its last, then the stream it stood
    /// on let go (its own unsubscribe, when that was its last).
    pub(super) fn release_borrowed(&self, wire: &DataClientBusWire, id: u64) {
        let Some(borrowed) = &self.borrowed else { return };
        // Declared before the hand's guard, so it is let go after it (its release takes the hand).
        let needs;
        {
            let _hand = lock(&borrowed.hand);
            let gone = lock(&borrowed.link).leave(&wire.name, id);
            let Some(gone) = gone else { return };
            self.venue.borrow_unsubscribe(&gone.stream, &wire.name);
            needs = gone.needs;
        }
        drop(needs);
    }
}

impl<V: DataClientBusVenue> DataClientBusEngine<V> {
    /// [`Self::hold`] on a `Borrowed` row (the module doc); `dependant`: the hold a stream keeps on the one it stands on.
    pub(super) fn hold_borrowed(
        &self,
        stream: DataClientBusStream,
        holder: Arc<dyn DataClientBusHolder>,
        dependant: bool,
    ) -> Result<DataClientBusLease, DataClientError> {
        let inner = &self.inner;
        let Some(borrowed) = &inner.borrowed else {
            // not-a-refusal: the engine dispatches a borrowed hold only on a borrowed row
            return Err(DataClientError::Unsupported("the engine borrows no connection"));
        };
        let class = stream.class();
        let Some(per) = inner.limits.per_connection(class) else {
            // not-a-refusal: a verb the caps row serves reaches here only when the limits row disagrees, a table bug
            return Err(DataClientError::Unsupported(
                "the venue's market-data engine serves no stream of this class",
            ));
        };
        let wire = inner.venue.wire(&stream).map_err(DataClientError::Subscribe)?;
        // The stream it stands on, held first, outside the hand (that hold takes the hand itself). Every lease declared
        // before the hand's guard is let go after it, on every path out.
        let held_now = lock(&borrowed.link).streams.contains_key(&wire.name);
        let needs = match inner.venue.requires(&stream) {
            Some(needed) if !held_now => Some(self.hold_borrowed(needed, Arc::new(Takes), true)?),
            _ => None,
        };
        let spare: Option<DataClientBusLease>;
        let id = inner.next_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut hand = lock(&borrowed.hand);
            inner.open_hand(&mut hand, &stream)?;
            let entry = Holder {
                id,
                stream,
                holder,
                dependant,
                awaits_seed: matches!(stream, DataClientBusStream::Bars(..)),
            };
            let mut link = lock(&borrowed.link);
            // A cap counts a stream a holder asked for; one only a dependant holds does not count yet.
            let counted = link
                .streams
                .get(&wire.name)
                .is_some_and(|held| held.holders.iter().any(|h| !h.dependant));
            if !dependant && !counted {
                let open = link.counted(class) + inner.venue.places_in_use(class);
                if open >= per {
                    let (venue, class, stream) = (V::VENUE, class.word(), wire.name.clone());
                    let full =
                        RefusalDataClientBus::SymbolsFull { venue, open, class, max: per, stream };
                    return Err(DataClientError::Cap(full.carried()));
                }
            }
            let gaps = inner.venue.voice(&stream).gaps;
            let (spared, joining) = link.place(&wire, entry, needs, gaps);
            spare = spared;
            drop(link);
            // The hand's subscribe, under the hand alone (a venue may wait for its answer).
            if let Err(refused) = inner.venue.borrow_subscribe(&stream, &wire.name, joining) {
                let gone = lock(&borrowed.link).leave(&wire.name, id);
                drop(hand);
                drop(gone);
                drop(spare);
                return Err(refused);
            }
        }
        drop(spare);
        let weak: Weak<dyn super::Release> = Arc::downgrade(inner) as Weak<dyn super::Release>;
        Ok(DataClientBusLease {
            release: Mutex::new(Some(Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.release(&wire, id);
                }
            }))),
            regrid: None,
        })
    }
}

impl Link {
    /// The streams of `class` a holder asked for (a stream only a dependant holds is not one).
    fn counted(&self, class: MarketDataClass) -> usize {
        self.streams
            .values()
            .filter(|held| held.class == class && held.holders.iter().any(|h| !h.dependant))
            .count()
    }

    /// `entry` holds the stream `wire`: it joins a held one (told the connection's state, its label and an open gap at
    /// once), or starts it, carrying `needs` (a stream started while the connection is down opens its gap at the
    /// venue's next `Down`, at the venue's time). `true` with a join; the lease it did not need.
    fn place(
        &mut self,
        wire: &DataClientBusWire,
        entry: Holder,
        needs: Option<DataClientBusLease>,
        gaps: bool,
    ) -> (Option<DataClientBusLease>, bool) {
        let down = self.down;
        let say = |held: &Held, h: &Holder| {
            h.holder.event(&h.stream, DataClientBusHolderEvent::Open);
            if !down {
                h.holder.event(&h.stream, DataClientBusHolderEvent::Live);
            }
            if let Some((word, delay)) = held.label {
                let label = DataClientEvent::Delay(word, delay);
                h.holder.event(&h.stream, DataClientBusHolderEvent::Data(&label, 0));
            }
            if let Some(at) = held.gap {
                let gap = StreamStatus::GapStart { at_timestamp_ms: at };
                h.holder.event(&h.stream, DataClientBusHolderEvent::Health(gap));
            }
        };
        self.names.insert(entry.stream, wire.name.clone());
        if self.streams.is_empty() {
            self.route.clone_from(&wire.route);
        }
        if let Some(held) = self.streams.get_mut(&wire.name) {
            say(&*held, &entry);
            held.holders.push(entry);
            return (needs, true);
        }
        let held = Held {
            stream: entry.stream,
            class: entry.stream.class(),
            holders: Vec::new(),
            gaps,
            gap: None,
            label: None,
            needs,
        };
        say(&held, &entry);
        let held = self.streams.entry(wire.name.clone()).or_insert(held);
        held.holders.push(entry);
        (None, false)
    }

    /// Holder `id` leaves the stream `name` (hearing `Live` when the stream is in a gap): the stream, when it was its
    /// last holder (it is no longer held).
    fn leave(&mut self, name: &str, id: u64) -> Option<Held> {
        let held = self.streams.get_mut(name)?;
        let at = held.holders.iter().position(|h| h.id == id)?;
        let gone = held.holders.remove(at);
        if let Some(started) = held.gap {
            let live = StreamStatus::Live { gap_started_timestamp_ms: Some(started) };
            gone.holder.event(&gone.stream, DataClientBusHolderEvent::Health(live));
        }
        if !held.holders.is_empty() {
            // Its spelling goes with it, but the one the hand subscribed, which the venue pushes in, stays.
            if gone.stream != held.stream && !held.holders.iter().any(|h| h.stream == gone.stream) {
                self.names.remove(&gone.stream);
            }
            return None;
        }
        let held = self.streams.remove(name)?;
        self.names.retain(|_, held_name| held_name != name);
        Some(held)
    }

    /// The stream a pushed event of `stream` belongs to.
    fn held(&mut self, stream: &DataClientBusStream) -> Option<&mut Held> {
        let name = self.names.get(stream)?;
        self.streams.get_mut(name)
    }

    /// A decoded event of `stream`, to every holder.
    fn data(&mut self, stream: &DataClientBusStream, event: &DataClientEvent) -> bool {
        let Some(held) = self.held(stream) else { return false };
        for h in &held.holders {
            h.holder.event(&h.stream, DataClientBusHolderEvent::Data(event, 0));
        }
        true
    }

    /// The venue's connection is down from `at`: its holders are told once, and every stream that says gaps opens
    /// one (none is nested).
    fn down(&mut self, at: i64) {
        let told = std::mem::replace(&mut self.down, true);
        for held in self.streams.values_mut() {
            if !told {
                for h in &held.holders {
                    h.holder.event(&h.stream, DataClientBusHolderEvent::Down(DOWN));
                }
            }
            if held.gaps && held.gap.is_none() {
                held.gap = Some(at);
                let gap = StreamStatus::GapStart { at_timestamp_ms: at };
                for h in &held.holders {
                    h.holder.event(&h.stream, DataClientBusHolderEvent::Health(gap));
                }
            }
        }
    }

    /// The venue's connection is back: every open gap closes with `Live`, and its holders are told.
    fn up(&mut self) {
        let was_down = std::mem::replace(&mut self.down, false);
        for held in self.streams.values_mut() {
            if let Some(started) = held.gap.take() {
                let live = StreamStatus::Live { gap_started_timestamp_ms: Some(started) };
                for h in &held.holders {
                    h.holder.event(&h.stream, DataClientBusHolderEvent::Health(live));
                }
            }
            if was_down {
                for h in &held.holders {
                    h.holder.event(&h.stream, DataClientBusHolderEvent::Live);
                }
            }
        }
    }
}

/// The stream a status or a label of `symbol` under `word` speaks of: a tape hole is the quote tape's.
fn word_stream(symbol: Symbol, word: StreamWord) -> Option<DataClientBusStream> {
    Some(match word {
        StreamWord::Lane(StreamLabel::Quotes) | StreamWord::TapeHole => {
            DataClientBusStream::Top(symbol)
        }
        StreamWord::Lane(StreamLabel::Trades) => DataClientBusStream::Trades(symbol),
        StreamWord::Lane(StreamLabel::Book | StreamLabel::Depth) => {
            DataClientBusStream::Book(symbol)
        }
        StreamWord::Bars(interval) => DataClientBusStream::Bars(symbol, interval),
        StreamWord::TradeLink | StreamWord::StrategyLink | StreamWord::TickLink => return None,
    })
}

/// The bars stream of `key`.
fn bars(key: SeriesKey) -> DataClientBusStream {
    DataClientBusStream::Bars(key.instrument.symbol, key.interval)
}

impl<V: DataClientBusVenue> Pushes for Inner<V> {
    fn push(&self, event: Pushed) {
        let Some(borrowed) = &self.borrowed else { return };
        match &borrowed.queue {
            None => self.pushed(event),
            Some(queue) if event.droppable() => {
                if let Err(TrySendError::Full(_)) = queue.try_send(event) {
                    borrowed.dropped(V::VENUE, self.now());
                }
            }
            Some(queue) => {
                let _ = queue.send(event);
            }
        }
    }

    fn pushed(&self, event: Pushed) {
        let Some(borrowed) = &self.borrowed else { return };
        let mut link = lock(&borrowed.link);
        let routed = match event {
            // Owner ruling B-11: a crossed, one-sided or non-finite quote reaches no holder.
            Pushed::Quote(symbol, quote) => {
                !quote_prices_hold(&quote)
                    || link.data(&DataClientBusStream::Top(symbol), &DataClientEvent::Quote(quote))
            }
            Pushed::Trade(symbol, trade) => {
                link.data(&DataClientBusStream::Trades(symbol), &DataClientEvent::Trade(trade))
            }
            Pushed::Bar(key, bar, closed) => {
                link.data(&bars(key), &DataClientEvent::Bar(BarKline { bar, closed }))
            }
            Pushed::Fill(key, fill) => link.data(&bars(key), &DataClientEvent::BarFill(fill)),
            // A seed answers the holders whose subscribe asked it, and no other (a seed REPLACES a series).
            Pushed::Seed(key, seed) => match link.held(&bars(key)) {
                Some(held) => {
                    let seed = DataClientEvent::BarSeed(seed);
                    for h in held.holders.iter_mut().filter(|h| h.awaits_seed) {
                        h.awaits_seed = false;
                        h.holder.event(&h.stream, DataClientBusHolderEvent::Data(&seed, 0));
                    }
                    true
                }
                None => false,
            },
            Pushed::Delay(symbol, word, delay) => {
                match word_stream(symbol, word).and_then(|stream| link.held(&stream)) {
                    Some(held) => {
                        if held.label.map(|(_, told)| told) != Some(delay) {
                            held.label = Some((word, delay));
                            let label = DataClientEvent::Delay(word, delay);
                            for h in &held.holders {
                                h.holder
                                    .event(&h.stream, DataClientBusHolderEvent::Data(&label, 0));
                            }
                        }
                        true
                    }
                    None => false,
                }
            }
            Pushed::Status(symbol, word, status) => {
                let said = DataClientEvent::Status(word, status);
                word_stream(symbol, word).is_some_and(|stream| link.data(&stream, &said))
            }
            Pushed::Down(at) => {
                link.down(at);
                true
            }
            Pushed::Up => {
                link.up();
                true
            }
        };
        if !routed {
            // An event of no held stream (a tick still in flight after its unsubscribe): dropped and counted.
            self.unroutable.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn replay(&self) -> Result<(), DataClientError> {
        let Some(borrowed) = &self.borrowed else { return Ok(()) };
        let _hand = lock(&borrowed.hand);
        let mut held: Vec<(DataClientBusStream, String)> = lock(&borrowed.link)
            .streams
            .iter()
            .map(|(name, held)| (held.stream, name.clone()))
            .collect();
        // The streams others stand on go first.
        held.sort_by_key(|(stream, _)| self.venue.requires(stream).is_some());
        for (stream, name) in held {
            self.venue.borrow_subscribe(&stream, &name, false)?;
        }
        Ok(())
    }
}

impl Borrowed {
    /// The full hand-off dropped a tick of `venue`: counted, and said at most once a minute.
    fn dropped(&self, venue: Venue, now: i64) {
        let mut dropped = lock(&self.dropped);
        dropped.0 += 1;
        let every = duration_ms(FAULT_LOG_EVERY);
        if dropped.1.is_none_or(|at| now.saturating_sub(at) >= every) {
            tracing::warn!(
                venue = venue.word(),
                dropped = dropped.0,
                "market-data engine: the venue's connection pushed ticks faster than its holders took them; the \
                 hand-off is full and dropped these (its reader is never held back)"
            );
            *dropped = (0, Some(now));
        }
    }
}

/// The hand-off's drain: every event to its stream's holders, in order, until the engine goes.
fn drain(to: &Weak<dyn Pushes>, events: &Receiver<Pushed>, stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        match events.recv_timeout(Duration::from_millis(100)) {
            Ok(event) => match to.upgrade() {
                Some(to) => to.pushed(event),
                None => return,
            },
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
#[path = "borrowed_tests.rs"]
mod borrowed_tests;
