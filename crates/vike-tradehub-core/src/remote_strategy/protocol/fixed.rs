//! **The FIXED layout of the pipe's hot messages** (the owner's yes of 2026-12-16): the event a hook sends the child and
//! the child's reply to it, laid out as `#[repr(C)]` records of little-endian fields that are read IN PLACE, where
//! msgpack decodes one value after another. The records are `zerocopy`'s (no `unsafe` here), each `Unaligned`, so a
//! body read at any address is read as it lies. Every other message, and a hot one this layout cannot carry, crosses
//! as msgpack; a frame says which by its first byte ([`child_pipe::FIXED_BODY`]), so either end reads both.
//!
//! - **An event** is fixed when its hook is a start, a stop, a bar, a quote, a trade, a mark, a reference quote or a
//!   flow reading, and its view is a CHANGE of rows ([`View::places`]) that tells no name, no universe, no closed
//!   trade and no perp metrics, names each series' bars by one symbol, and holds no status but `Active` (a cause
//!   crosses as msgpack). Its body: [`EventHead`], the hook's record, a [`RowRecord`] per changed row, then a
//!   [`SeriesRecord`] per series (the bars', then the inputs'), each followed by its [`BarRecord`]s.
//! - **A reply** is fixed when each of its calls is a place, a modify or a cancel: [`ReplyHead`], a [`CallRecord`] per
//!   call, then each place's label in call order, as UTF-8.
//! - Each count is in its head, and each section starts where the one before it ends, so a section's offset is the sum
//!   of the lengths before it; every section is read with zerocopy's checked prefix reads, and the body must end where
//!   its last section does.
//! - ⚠ **The HOST reads the child's bytes as untrusted**: a reply's records are VALIDATED as they are read
//!   (`TryFromBytes`: a call's kind, its placement's kind and its flag outside their values are refused), each count is
//!   read against the bytes that are there, a label must be UTF-8, an order id not zero, and nothing may follow the
//!   last label. A malformed body is [`io::ErrorKind::InvalidData`], which the supervisor answers as any undecodable
//!   frame (the child is restarted), never a panic. The child reads the host's event as carefully.

use std::io::{self, Read, Write};

use vike_hub_protocol::child_pipe::{self, FIXED_BODY};
use vike_marketdata::{Bar, TickQuote, TickTrade};
use vike_model::{
    ContractValue, FlowToxicity, Grid, LeverageCeiling, MarketDayKind, NotionalKind,
    OrderPegAnchor, OrderPlacement, OrderStrategyId, StreamDelay, TickMark, TradingStatus, Venue,
};
use zerocopy::byteorder::little_endian::{F64, I32, I64, U16, U32, U64};
use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout, TryFromBytes, Unaligned};

use super::{
    BrokerCall, CHILD_MAX_FRAME_LEN, Event, FromChild, Hook, PipeStatus, SeriesDelta, ToChild,
    View, ViewRow,
};

/// A fixed body's second byte: the message it is.
const EVENT: u8 = 1;
const REPLY: u8 = 2;

/// [`EventHead::flags`]: which of its optional fields hold a value.
const FLOOR: u8 = 1;
const SYMBOL: u8 = 2;
const LEVERAGE_MOUNT: u8 = 4;
const LEVERAGE_ACCOUNT: u8 = 8;

/// A hook's index, as `codes` writes it (its place in [`Hook`]'s declaration).
const START: u8 = 0;
const STOP: u8 = 1;
const BAR: u8 = 2;
const QUOTE: u8 = 3;
const TRADE: u8 = 4;
const MARK: u8 = 9;
const REFERENCE: u8 = 10;
const FLOW: u8 = 11;

/// [`RowRecord::present`]: which of its optional fields hold a value.
const DELAY: u16 = 1;
const DELAY_LAG: u16 = 2;
const GRID: u16 = 4;
const TICK: u16 = 8;
const LOT: u16 = 16;
const MIN_NOTIONAL: u16 = 32;
const MIN_QTY: u16 = 64;
const CONTRACT: u16 = 128;

/// [`CallRecord::present`]: a modify's three options, and a place's second price when it is optional.
const QTY: u8 = 1;
const PRICE: u8 = 2;
const TRIGGER: u8 = 4;
const SECOND: u8 = 8;

/// The head of a fixed event: the event's numbers, the view's, and the counts of the sections after it.
#[derive(FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct EventHead {
    mark: u8,
    form: u8,
    hook: u8,
    flags: u8,
    sequence: U64,
    order_ids_floor: U64,
    symbol: U32,
    seq: U32,
    rows: U32,
    bars: U32,
    inputs: U32,
    equity: F64,
    index: U64,
    now: I64,
    closed_from: U64,
    leverage_mount: F64,
    leverage_account: F64,
    status: StatusRecord,
}

/// An `Active` status with its route as two numbers ([`PipeStatus`]).
#[derive(FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct StatusRecord {
    since_ms: I64,
    route_label: U32,
    route_venue: u8,
}

#[derive(FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct BarRecord {
    timestamp: I64,
    open: F64,
    high: F64,
    low: F64,
    close: F64,
    volume: F64,
}

#[derive(FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct QuoteRecord {
    timestamp: I64,
    local_timestamp: I64,
    bid: F64,
    ask: F64,
    bid_size: F64,
    ask_size: F64,
}

#[derive(FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct TradeRecord {
    timestamp: I64,
    local_timestamp: I64,
    price: F64,
    size: F64,
    is_buyer_maker: u8,
}

#[derive(FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct MarkRecord {
    price: F64,
    timestamp: I64,
}

#[derive(FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct ReferenceRecord {
    venue: u8,
    quote: QuoteRecord,
}

#[derive(FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct FlowRecord {
    bid: F64,
    ask: F64,
    timestamp: I64,
}

/// One changed row at its place: every field, an absent optional one zero and its bit off in `present`.
#[derive(FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct RowRecord {
    place: U32,
    present: U16,
    delay: u8,
    market_day: u8,
    contract_kind: u8,
    position: F64,
    price: F64,
    average_price: F64,
    lag_ms: U64,
    tick_size: F64,
    lot_size: F64,
    min_notional: F64,
    min_qty: F64,
    per_unit: F64,
    status: StatusRecord,
}

/// The head of one series' change ([`SeriesDelta`]), its bars after it.
#[derive(FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct SeriesRecord {
    place: U32,
    from: U64,
    bars: U32,
    has_symbol: u8,
    symbol: U32,
}

/// The head of a fixed reply.
#[derive(TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct ReplyHead {
    mark: u8,
    form: u8,
    sequence: U64,
    calls: U32,
}

/// A call's verb, at [`BrokerCall`]'s index.
#[derive(Clone, Copy, TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
enum CallKind {
    Place = 0,
    Modify = 2,
    Cancel = 3,
}

/// A place's order kind, at [`OrderPlacement`]'s index.
#[derive(Clone, Copy, TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
enum PlacementKind {
    Market = 0,
    Limit = 1,
    Stop = 2,
    StopLimit = 3,
    TakeProfit = 4,
    Trailing = 5,
    Pegged = 6,
    Iceberg = 7,
}

/// One call. `id` is a place's own id, a modify's and a cancel's order; `qty` a place's quantity or a modify's new one;
/// `a` and `b` a place's prices in its kind's order (a peg's offset) or a modify's new price and trigger; `label` the
/// length of a place's label among the labels after the records.
#[derive(TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
struct CallRecord {
    kind: CallKind,
    placement: PlacementKind,
    reduce_only: bool,
    present: u8,
    anchor: u8,
    side: I32,
    symbol: U32,
    id: U64,
    qty: F64,
    a: F64,
    b: F64,
    label: U32,
}

/// Write `event` to the child: fixed when the layout carries it (the module doc), msgpack otherwise.
///
/// # Errors
/// The write's own, or a body over the frame's cap ([`child_pipe::write_message`]'s).
pub fn write_event<W: Write>(w: &mut W, event: Event) -> io::Result<()> {
    match event_body(&event) {
        Some(frame) => child_pipe::write_fixed(w, frame),
        None => child_pipe::write_message(w, &ToChild::Event(Box::new(event))),
    }
}

/// Read the tradehub's next message, fixed or msgpack.
///
/// # Errors
/// [`child_pipe::read_message`]'s; a fixed body that is no event of this layout ([`io::ErrorKind::InvalidData`]).
pub fn read_to_child<R: Read>(r: &mut R) -> io::Result<ToChild> {
    decode_to_child(&child_pipe::read_body(r)?)
}

/// The tradehub's message a frame's BODY holds, fixed or msgpack: [`read_to_child`]'s decode, for a body that came by
/// the shared ring (a slot carries the body without the frame's length).
///
/// # Errors
/// [`read_to_child`]'s, but for the read.
pub fn decode_to_child(body: &[u8]) -> io::Result<ToChild> {
    if body.first() != Some(&FIXED_BODY) {
        return child_pipe::decode(body);
    }
    read_event(body).map(|event| ToChild::Event(Box::new(event)))
}

/// `event` as [`write_event`] frames it, not written: its four length bytes reserved, then its body (fixed when the
/// layout carries it). The shared ring carries the bytes after the four; a body too long for a slot crosses the socket
/// as this frame.
///
/// # Errors
/// An encoding failure ([`io::ErrorKind::InvalidData`]).
pub fn event_frame(event: Event) -> io::Result<Vec<u8>> {
    match event_body(&event) {
        Some(frame) => Ok(frame),
        None => child_pipe::message_frame(&ToChild::Event(Box::new(event))),
    }
}

/// The reply to hook `sequence` as [`write_reply`] frames it, not written ([`event_frame`]'s twin).
///
/// # Errors
/// An encoding failure ([`io::ErrorKind::InvalidData`]).
pub fn reply_frame(sequence: u64, calls: Vec<BrokerCall>) -> io::Result<Vec<u8>> {
    match reply_body(sequence, &calls) {
        Some(frame) => Ok(frame),
        None => child_pipe::message_frame(&FromChild::Reply { sequence, calls }),
    }
}

/// Write the reply to hook `sequence`: fixed when each call is a place, a modify or a cancel, msgpack otherwise.
///
/// # Errors
/// [`write_event`]'s.
pub fn write_reply<W: Write>(w: &mut W, sequence: u64, calls: Vec<BrokerCall>) -> io::Result<()> {
    match reply_body(sequence, &calls) {
        Some(frame) => child_pipe::write_fixed(w, frame),
        None => child_pipe::write_message(w, &FromChild::Reply { sequence, calls }),
    }
}

/// Read the child's next message, fixed or msgpack, as UNTRUSTED bytes (the module doc): its frame through the capped
/// read, so a length over [`CHILD_MAX_FRAME_LEN`] is refused before anything is allocated, whichever form follows.
///
/// # Errors
/// [`child_pipe::read_message_capped`]'s; a fixed body that is no reply of this layout, or one whose records, counts,
/// labels or ids do not hold ([`io::ErrorKind::InvalidData`]).
pub fn read_from_child<R: Read>(r: &mut R) -> io::Result<FromChild> {
    let mut body = Vec::new();
    child_pipe::read_body_capped(r, CHILD_MAX_FRAME_LEN, &mut body)?;
    decode_from_child(&body)
}

/// The child's message a body holds, fixed or msgpack, read as UNTRUSTED bytes: [`read_from_child`]'s decode, for a body
/// copied out of the shared ring (at most a slot's payload, so no cap is needed past the slot's).
///
/// # Errors
/// [`read_from_child`]'s, but for the read.
pub fn decode_from_child(body: &[u8]) -> io::Result<FromChild> {
    if body.first() != Some(&FIXED_BODY) {
        return child_pipe::decode(body);
    }
    read_reply(body)
}

/// A fixed body's refusal, in words.
fn bad(why: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("a fixed body: {why}"))
}

/// The value of an optional field and its bit in a record's `present`.
fn opt(value: Option<f64>, bit: u8) -> (F64, u8) {
    (F64::new(value.unwrap_or(0.0)), if value.is_some() { bit } else { 0 })
}

/// The optional field a record holds when `bit` is on in `present`.
fn held<T: Copy>(present: u16, bit: u16, value: T) -> Option<T> {
    (present & bit != 0).then_some(value)
}

/// `count` as a length.
fn count(n: U32) -> io::Result<usize> {
    usize::try_from(n.get()).map_err(|_| bad("a count past this machine's lengths"))
}

impl StatusRecord {
    /// `pipe`'s record, `None` for a status that is not `Active` (it crosses as msgpack) or one whose route was not
    /// taken out.
    fn of(pipe: &PipeStatus) -> Option<StatusRecord> {
        let status = pipe.status;
        (status.cause().is_none() && status.route().is_none()).then(|| StatusRecord {
            since_ms: I64::new(status.since_ms()),
            route_label: U32::new(pipe.route_label),
            route_venue: pipe.route_venue,
        })
    }

    fn status(&self) -> PipeStatus {
        PipeStatus {
            status: TradingStatus::active(None, self.since_ms.get()),
            route_venue: self.route_venue,
            route_label: self.route_label.get(),
        }
    }
}

impl BarRecord {
    /// `bar`'s record, `None` for a bar that still names its symbol (it crosses as an index, never dropped here).
    fn of(bar: &Bar) -> Option<BarRecord> {
        let Bar { timestamp, open, high, low, close, volume, symbol } = *bar;
        symbol.is_none().then(|| BarRecord {
            timestamp: I64::new(timestamp),
            open: F64::new(open),
            high: F64::new(high),
            low: F64::new(low),
            close: F64::new(close),
            volume: F64::new(volume),
        })
    }

    fn bar(&self) -> Bar {
        let (open, high, low, close) =
            (self.open.get(), self.high.get(), self.low.get(), self.close.get());
        Bar::ohlcv(self.timestamp.get(), open, high, low, close, self.volume.get())
    }
}

impl QuoteRecord {
    /// `quote`'s record, `None` for one that still names its symbol.
    fn of(quote: &TickQuote) -> Option<QuoteRecord> {
        let TickQuote { timestamp, local_timestamp, bid, ask, bid_size, ask_size, symbol } = quote;
        symbol.is_empty().then(|| QuoteRecord {
            timestamp: I64::new(*timestamp),
            local_timestamp: I64::new(*local_timestamp),
            bid: F64::new(*bid),
            ask: F64::new(*ask),
            bid_size: F64::new(*bid_size),
            ask_size: F64::new(*ask_size),
        })
    }

    fn quote(&self) -> TickQuote {
        TickQuote {
            timestamp: self.timestamp.get(),
            local_timestamp: self.local_timestamp.get(),
            bid: self.bid.get(),
            ask: self.ask.get(),
            bid_size: self.bid_size.get(),
            ask_size: self.ask_size.get(),
            symbol: Default::default(),
        }
    }
}

impl RowRecord {
    /// Row `row` at `place`, `None` for one whose status is not `Active`.
    fn of(place: u32, row: &ViewRow) -> Option<RowRecord> {
        let ViewRow {
            position,
            price,
            average_price,
            data_delay,
            grid,
            contract_value,
            market_day,
            trading_status,
        } = *row;
        let status = StatusRecord::of(&trading_status)?;
        let (delay, lag) = match data_delay {
            None => (0, None),
            Some(StreamDelay::RealTime) => (0, None),
            Some(StreamDelay::Delayed { lag_ms }) => (1, lag_ms),
            Some(StreamDelay::Frozen) => (2, None),
        };
        let grid_bits = |g: &Grid| {
            GRID | held_bit(g.tick_size, TICK)
                | held_bit(g.lot_size, LOT)
                | held_bit(g.min_notional, MIN_NOTIONAL)
                | held_bit(g.min_qty, MIN_QTY)
        };
        let present = data_delay.map_or(0, |_| DELAY)
            | lag.map_or(0, |_| DELAY_LAG)
            | grid.as_ref().map_or(0, grid_bits)
            | contract_value.map_or(0, |_| CONTRACT);
        let g = grid.unwrap_or(Grid {
            tick_size: None,
            lot_size: None,
            min_notional: None,
            min_qty: None,
        });
        let cv = contract_value.unwrap_or_default();
        Some(RowRecord {
            place: U32::new(place),
            present: U16::new(present),
            delay,
            market_day: market_day.code(),
            contract_kind: cv.kind as u8,
            position: F64::new(position),
            price: F64::new(price),
            average_price: F64::new(average_price),
            lag_ms: U64::new(lag.unwrap_or(0)),
            tick_size: F64::new(g.tick_size.unwrap_or(0.0)),
            lot_size: F64::new(g.lot_size.unwrap_or(0.0)),
            min_notional: F64::new(g.min_notional.unwrap_or(0.0)),
            min_qty: F64::new(g.min_qty.unwrap_or(0.0)),
            per_unit: F64::new(cv.per_unit),
            status,
        })
    }

    /// The row and its place.
    fn row(&self) -> io::Result<(u32, ViewRow)> {
        let present = self.present.get();
        if present >= CONTRACT << 1 {
            return Err(bad(format!("a row's fields {present:#x}")));
        }
        let data_delay = match (held(present, DELAY, self.delay), held(present, DELAY_LAG, ())) {
            (None, None) => None,
            (Some(0), None) => Some(StreamDelay::RealTime),
            (Some(1), lag) => {
                Some(StreamDelay::Delayed { lag_ms: lag.map(|()| self.lag_ms.get()) })
            }
            (Some(2), None) => Some(StreamDelay::Frozen),
            (delay, _) => {
                return Err(bad(format!("a row's delay {delay:?} with lag bit {present:#x}")));
            }
        };
        let grid = held(present, GRID, ()).map(|()| Grid {
            tick_size: held(present, TICK, self.tick_size.get()),
            lot_size: held(present, LOT, self.lot_size.get()),
            min_notional: held(present, MIN_NOTIONAL, self.min_notional.get()),
            min_qty: held(present, MIN_QTY, self.min_qty.get()),
        });
        let kind = match self.contract_kind {
            0 => NotionalKind::Linear,
            1 => NotionalKind::Inverse,
            other => return Err(bad(format!("a contract kind {other}"))),
        };
        let contract_value = held(present, CONTRACT, ())
            .map(|()| ContractValue { kind, per_unit: self.per_unit.get() });
        let market_day = MarketDayKind::from_code(self.market_day)
            .ok_or_else(|| bad(format!("a market day {}", self.market_day)))?;
        let row = ViewRow {
            position: self.position.get(),
            price: self.price.get(),
            average_price: self.average_price.get(),
            data_delay,
            grid,
            contract_value,
            market_day,
            trading_status: self.status.status(),
        };
        Ok((self.place.get(), row))
    }
}

/// `bit` when `value` holds one.
fn held_bit(value: Option<f64>, bit: u16) -> u16 {
    if value.is_some() { bit } else { 0 }
}

/// The hook's index and whether this layout carries it.
fn hook_index(hook: &Hook) -> Option<u8> {
    Some(match hook {
        Hook::Start => START,
        Hook::Stop => STOP,
        Hook::Bar(_) => BAR,
        Hook::TickQuote(_) => QUOTE,
        Hook::TickTrade(_) => TRADE,
        Hook::Mark(_) => MARK,
        Hook::ReferenceQuote { .. } => REFERENCE,
        Hook::Flow(_) => FLOW,
        _ => return None,
    })
}

/// `event` as a fixed body in a frame, or `None` when the layout does not carry it (the module doc).
fn event_body(event: &Event) -> Option<Vec<u8>> {
    let view = event.view.as_ref()?;
    let places = view.places.as_ref()?;
    let carried = event.names.is_empty()
        && view.universe.is_none()
        && view.closed.is_empty()
        && view.perp_metrics.is_empty()
        && view.bars.iter().chain(&view.inputs).all(|d| d.symbols.is_empty());
    if !carried || places.len() != view.rows.len() {
        return None;
    }
    let LeverageCeiling { mount, account } = view.leverage_ceiling;
    let (leverage_mount, mount_bit) = opt(mount, LEVERAGE_MOUNT);
    let (leverage_account, account_bit) = opt(account, LEVERAGE_ACCOUNT);
    let flags = event.order_ids_floor.map_or(0, |_| FLOOR)
        | event.symbol.map_or(0, |_| SYMBOL)
        | mount_bit
        | account_bit;
    let head = EventHead {
        mark: FIXED_BODY,
        form: EVENT,
        hook: hook_index(&event.hook)?,
        flags,
        sequence: U64::new(event.sequence),
        order_ids_floor: U64::new(event.order_ids_floor.map_or(0, OrderStrategyId::get)),
        symbol: U32::new(event.symbol.unwrap_or(0)),
        seq: U32::new(view.seq),
        rows: U32::new(u32::try_from(view.rows.len()).ok()?),
        bars: U32::new(u32::try_from(view.bars.len()).ok()?),
        inputs: U32::new(u32::try_from(view.inputs.len()).ok()?),
        equity: F64::new(view.equity),
        index: U64::new(u64::try_from(view.index).ok()?),
        now: I64::new(view.now),
        closed_from: U64::new(u64::try_from(view.closed_from).ok()?),
        leverage_mount,
        leverage_account,
        status: StatusRecord::of(&view.trading_status)?,
    };
    let mut frame = child_pipe::fixed_frame();
    frame.extend_from_slice(head.as_bytes());
    match &event.hook {
        Hook::Bar(bar) => frame.extend_from_slice(BarRecord::of(bar)?.as_bytes()),
        Hook::TickQuote(quote) => frame.extend_from_slice(QuoteRecord::of(quote)?.as_bytes()),
        Hook::TickTrade(trade) => {
            let TickTrade { timestamp, local_timestamp, price, size, is_buyer_maker, symbol } =
                trade;
            if !symbol.is_empty() {
                return None;
            }
            let record = TradeRecord {
                timestamp: I64::new(*timestamp),
                local_timestamp: I64::new(*local_timestamp),
                price: F64::new(*price),
                size: F64::new(*size),
                is_buyer_maker: u8::from(*is_buyer_maker),
            };
            frame.extend_from_slice(record.as_bytes());
        }
        Hook::Mark(TickMark { symbol, price, timestamp }) => {
            if !symbol.is_empty() {
                return None;
            }
            let record = MarkRecord { price: F64::new(*price), timestamp: I64::new(*timestamp) };
            frame.extend_from_slice(record.as_bytes());
        }
        Hook::ReferenceQuote { venue, quote } => {
            let record = ReferenceRecord { venue: venue.code(), quote: QuoteRecord::of(quote)? };
            frame.extend_from_slice(record.as_bytes());
        }
        Hook::Flow(FlowToxicity { bid, ask, timestamp }) => {
            let record = FlowRecord {
                bid: F64::new(*bid),
                ask: F64::new(*ask),
                timestamp: I64::new(*timestamp),
            };
            frame.extend_from_slice(record.as_bytes());
        }
        _ => {}
    }
    for (place, row) in places.iter().zip(&view.rows) {
        frame.extend_from_slice(RowRecord::of(*place, row)?.as_bytes());
    }
    for d in view.bars.iter().chain(&view.inputs) {
        let SeriesDelta { place, from, bars, symbol, symbols: _ } = d;
        let record = SeriesRecord {
            place: U32::new(*place),
            from: U64::new(u64::try_from(*from).ok()?),
            bars: U32::new(u32::try_from(bars.len()).ok()?),
            has_symbol: u8::from(symbol.is_some()),
            symbol: U32::new(symbol.unwrap_or(0)),
        };
        frame.extend_from_slice(record.as_bytes());
        for bar in bars {
            frame.extend_from_slice(BarRecord::of(bar)?.as_bytes());
        }
    }
    Some(frame)
}

/// Read one record of `T` off the front of `rest`.
fn take<'a, T: FromBytes + KnownLayout + Immutable>(
    rest: &mut &'a [u8],
    what: &str,
) -> io::Result<&'a T> {
    let (record, tail) =
        T::ref_from_prefix(rest).map_err(|_| bad(format!("{what} past the body's end")))?;
    *rest = tail;
    Ok(record)
}

/// Read `n` records of `T` off the front of `rest`.
fn take_n<'a, T: FromBytes + KnownLayout<PointerMetadata = usize> + Immutable + ?Sized>(
    rest: &mut &'a [u8],
    n: usize,
    what: &str,
) -> io::Result<&'a T> {
    let (records, tail) = T::ref_from_prefix_with_elems(rest, n)
        .map_err(|_| bad(format!("{n} {what} past the body's end")))?;
    *rest = tail;
    Ok(records)
}

/// The event a fixed body holds (`body` starts with [`FIXED_BODY`]).
fn read_event(body: &[u8]) -> io::Result<Event> {
    let mut rest = body;
    let head: &EventHead = take(&mut rest, "an event's head")?;
    if (head.mark, head.form) != (FIXED_BODY, EVENT) {
        return Err(bad(format!("form {} where an event goes", head.form)));
    }
    if head.flags & !(FLOOR | SYMBOL | LEVERAGE_MOUNT | LEVERAGE_ACCOUNT) != 0 {
        return Err(bad(format!("an event's flags {:#x}", head.flags)));
    }
    let hook = match head.hook {
        START => Hook::Start,
        STOP => Hook::Stop,
        BAR => Hook::Bar(take::<BarRecord>(&mut rest, "a bar")?.bar()),
        QUOTE => Hook::TickQuote(take::<QuoteRecord>(&mut rest, "a quote")?.quote()),
        TRADE => {
            let t: &TradeRecord = take(&mut rest, "a trade")?;
            let is_buyer_maker = match t.is_buyer_maker {
                0 => false,
                1 => true,
                other => return Err(bad(format!("a trade's side flag {other}"))),
            };
            Hook::TickTrade(TickTrade {
                timestamp: t.timestamp.get(),
                local_timestamp: t.local_timestamp.get(),
                price: t.price.get(),
                size: t.size.get(),
                is_buyer_maker,
                symbol: Default::default(),
            })
        }
        MARK => {
            let m: &MarkRecord = take(&mut rest, "a mark")?;
            Hook::Mark(TickMark {
                symbol: Default::default(),
                price: m.price.get(),
                timestamp: m.timestamp.get(),
            })
        }
        REFERENCE => {
            let r: &ReferenceRecord = take(&mut rest, "a reference quote")?;
            let venue = Venue::from_code(r.venue)
                .ok_or_else(|| bad(format!("a venue code {}", r.venue)))?;
            Hook::ReferenceQuote { venue, quote: r.quote.quote() }
        }
        FLOW => {
            let f: &FlowRecord = take(&mut rest, "a flow reading")?;
            Hook::Flow(FlowToxicity {
                bid: f.bid.get(),
                ask: f.ask.get(),
                timestamp: f.timestamp.get(),
            })
        }
        other => return Err(bad(format!("hook {other}, which this layout does not carry"))),
    };
    let records: &[RowRecord] = take_n(&mut rest, count(head.rows)?, "rows")?;
    let (mut places, mut rows) =
        (Vec::with_capacity(records.len()), Vec::with_capacity(records.len()));
    for record in records {
        let (place, row) = record.row()?;
        places.push(place);
        rows.push(row);
    }
    let mut series = |n: U32| -> io::Result<Vec<SeriesDelta>> {
        let n = count(n)?;
        // a count names records that must be there: never more room than the body could hold
        let mut out = Vec::with_capacity(n.min(rest.len() / size_of::<SeriesRecord>()));
        for _ in 0..n {
            let s: &SeriesRecord = take(&mut rest, "a series")?;
            let bars: &[BarRecord] = take_n(&mut rest, count(s.bars)?, "bars")?;
            let symbol = match s.has_symbol {
                0 => None,
                1 => Some(s.symbol.get()),
                other => return Err(bad(format!("a series' symbol flag {other}"))),
            };
            let from = usize::try_from(s.from.get())
                .map_err(|_| bad("a series' start past this machine's lengths"))?;
            let bars = bars.iter().map(BarRecord::bar).collect();
            out.push(SeriesDelta { place: s.place.get(), from, bars, symbol, symbols: Vec::new() });
        }
        Ok(out)
    };
    let bars = series(head.bars)?;
    let inputs = series(head.inputs)?;
    if !rest.is_empty() {
        return Err(bad(format!("{} bytes after an event's last series", rest.len())));
    }
    let flagged = |bit: u8| head.flags & bit != 0;
    let length = |n: U64, what: &str| {
        usize::try_from(n.get()).map_err(|_| bad(format!("{what} past this machine's lengths")))
    };
    let view = View {
        rows,
        places: Some(places),
        seq: head.seq.get(),
        equity: head.equity.get(),
        index: length(head.index, "an index")?,
        now: head.now.get(),
        bars,
        inputs,
        closed_from: length(head.closed_from, "a closed trade's row")?,
        closed: Vec::new(),
        closed_symbols: Vec::new(),
        trading_status: head.status.status(),
        leverage_ceiling: LeverageCeiling {
            mount: flagged(LEVERAGE_MOUNT).then(|| head.leverage_mount.get()),
            account: flagged(LEVERAGE_ACCOUNT).then(|| head.leverage_account.get()),
        },
        universe: None,
        perp_metrics: Vec::new(),
    };
    let order_ids_floor = if flagged(FLOOR) {
        let floor = OrderStrategyId::new(head.order_ids_floor.get());
        Some(floor.ok_or_else(|| bad("an order id floor of 0"))?)
    } else {
        None
    };
    Ok(Event {
        sequence: head.sequence.get(),
        hook,
        view: Some(view),
        order_ids_floor,
        symbol: flagged(SYMBOL).then(|| head.symbol.get()),
        names: Vec::new(),
    })
}

/// The reply to hook `sequence` as a fixed body in a frame, or `None` when a call is not a place, a modify or a
/// cancel.
fn reply_body(sequence: u64, calls: &[BrokerCall]) -> Option<Vec<u8>> {
    let head = ReplyHead {
        mark: FIXED_BODY,
        form: REPLY,
        sequence: U64::new(sequence),
        calls: U32::new(u32::try_from(calls.len()).ok()?),
    };
    let mut frame = child_pipe::fixed_frame();
    frame.extend_from_slice(head.as_bytes());
    for call in calls {
        frame.extend_from_slice(CallRecord::of(call)?.as_bytes());
    }
    for call in calls {
        if let BrokerCall::Place { label, .. } = call {
            frame.extend_from_slice(label.as_bytes());
        }
    }
    Some(frame)
}

impl CallRecord {
    /// `call`'s record, `None` for a verb this layout does not carry.
    fn of(call: &BrokerCall) -> Option<CallRecord> {
        let zero = F64::new(0.0);
        let mut record = CallRecord {
            kind: CallKind::Cancel,
            placement: PlacementKind::Market,
            reduce_only: false,
            present: 0,
            anchor: 0,
            side: I32::new(0),
            symbol: U32::new(0),
            id: U64::new(0),
            qty: zero,
            a: zero,
            b: zero,
            label: U32::new(0),
        };
        match call {
            BrokerCall::Place { id, symbol, label, side, qty, order, reduce_only } => {
                let (placement, a, b, second) = placement_parts(*order);
                record.kind = CallKind::Place;
                record.placement = placement;
                record.reduce_only = *reduce_only;
                (record.a, record.b, record.present) = (F64::new(a), F64::new(b), second);
                if let OrderPlacement::Pegged { peg } = order {
                    let anchor =
                        OrderPegAnchor::ALL.iter().position(|known| *known == peg.anchor)?;
                    record.anchor = u8::try_from(anchor).ok()?;
                }
                record.side = I32::new(*side);
                record.symbol = U32::new(*symbol);
                record.id = U64::new(id.get());
                record.qty = F64::new(*qty);
                record.label = U32::new(u32::try_from(label.len()).ok()?);
            }
            BrokerCall::Modify { order, new_qty, new_price, new_trigger } => {
                let ((qty, q), (a, p), (b, t)) =
                    (opt(*new_qty, QTY), opt(*new_price, PRICE), opt(*new_trigger, TRIGGER));
                record.kind = CallKind::Modify;
                (record.qty, record.a, record.b, record.present) = (qty, a, b, q | p | t);
                record.id = U64::new(order.get());
            }
            BrokerCall::Cancel { order } => record.id = U64::new(order.get()),
            _ => return None,
        }
        Some(record)
    }

    /// The call this record and its `label` hold, every field judged (the module doc).
    fn call(&self, label: String) -> io::Result<BrokerCall> {
        let id = OrderStrategyId::new(self.id.get()).ok_or_else(|| bad("an order id of 0"))?;
        let present = self.present;
        if present & !(QTY | PRICE | TRIGGER | SECOND) != 0 {
            return Err(bad(format!("a call's fields {present:#x}")));
        }
        let some = |bit: u8, value: F64| (present & bit != 0).then_some(value.get());
        Ok(match self.kind {
            CallKind::Place => {
                let (a, b, second) = (self.a.get(), self.b.get(), some(SECOND, self.b));
                let order = match self.placement {
                    PlacementKind::Market => OrderPlacement::Market,
                    PlacementKind::Limit => OrderPlacement::Limit { price: a },
                    PlacementKind::Stop => OrderPlacement::Stop { trigger: a },
                    PlacementKind::StopLimit => OrderPlacement::StopLimit { trigger: a, limit: b },
                    PlacementKind::TakeProfit => {
                        OrderPlacement::TakeProfit { trigger: a, limit: second }
                    }
                    PlacementKind::Trailing => {
                        OrderPlacement::Trailing { trail: a, activation: second }
                    }
                    PlacementKind::Pegged => {
                        let anchor = OrderPegAnchor::ALL
                            .get(usize::from(self.anchor))
                            .copied()
                            .ok_or_else(|| bad(format!("a peg anchor {}", self.anchor)))?;
                        OrderPlacement::Pegged { peg: vike_model::OrderPeg { anchor, offset: a } }
                    }
                    PlacementKind::Iceberg => OrderPlacement::Iceberg { price: a, display: b },
                };
                BrokerCall::Place {
                    id,
                    symbol: self.symbol.get(),
                    label,
                    side: self.side.get(),
                    qty: self.qty.get(),
                    order,
                    reduce_only: self.reduce_only,
                }
            }
            CallKind::Modify => BrokerCall::Modify {
                order: id,
                new_qty: some(QTY, self.qty),
                new_price: some(PRICE, self.a),
                new_trigger: some(TRIGGER, self.b),
            },
            CallKind::Cancel => BrokerCall::Cancel { order: id },
        })
    }
}

/// A placement's kind, its first and second price (`0.0` for none; a peg's offset first), and [`SECOND`] when its second
/// price is optional and held (a take-profit's limit, a trailing stop's activation).
fn placement_parts(order: OrderPlacement) -> (PlacementKind, f64, f64, u8) {
    let optional =
        |value: Option<f64>| (value.unwrap_or(0.0), if value.is_some() { SECOND } else { 0 });
    match order {
        OrderPlacement::Market => (PlacementKind::Market, 0.0, 0.0, 0),
        OrderPlacement::Limit { price } => (PlacementKind::Limit, price, 0.0, 0),
        OrderPlacement::Stop { trigger } => (PlacementKind::Stop, trigger, 0.0, 0),
        OrderPlacement::StopLimit { trigger, limit } => {
            (PlacementKind::StopLimit, trigger, limit, 0)
        }
        OrderPlacement::TakeProfit { trigger, limit } => {
            let (limit, bit) = optional(limit);
            (PlacementKind::TakeProfit, trigger, limit, bit)
        }
        OrderPlacement::Trailing { trail, activation } => {
            let (activation, bit) = optional(activation);
            (PlacementKind::Trailing, trail, activation, bit)
        }
        OrderPlacement::Pegged { peg } => (PlacementKind::Pegged, peg.offset, 0.0, 0),
        OrderPlacement::Iceberg { price, display } => (PlacementKind::Iceberg, price, display, 0),
    }
}

/// The reply a fixed body holds, read as UNTRUSTED bytes (the module doc).
fn read_reply(body: &[u8]) -> io::Result<FromChild> {
    let (head, mut rest) = ReplyHead::try_ref_from_prefix(body)
        .map_err(|_| bad("a reply's head past the body's end or malformed"))?;
    if (head.mark, head.form) != (FIXED_BODY, REPLY) {
        return Err(bad(format!("form {} where a reply goes", head.form)));
    }
    let n = count(head.calls)?;
    let (records, tail) =
        <[CallRecord]>::try_ref_from_prefix_with_elems(rest, n).map_err(|_| {
            bad(format!(
                "{n} calls past the body's end, or a call's kind or flag out of its values"
            ))
        })?;
    rest = tail;
    let mut calls = Vec::with_capacity(records.len());
    for record in records {
        let len = count(record.label)?;
        if len > 0 && !matches!(record.kind, CallKind::Place) {
            return Err(bad("a label on a call that is not a place"));
        }
        let (label, tail) =
            rest.split_at_checked(len).ok_or_else(|| bad("a label past the body's end"))?;
        rest = tail;
        let label = std::str::from_utf8(label)
            .map_err(|e| bad(format!("a label that is not UTF-8: {e}")))?;
        calls.push(record.call(label.to_owned())?);
    }
    if !rest.is_empty() {
        return Err(bad(format!("{} bytes after a reply's last label", rest.len())));
    }
    Ok(FromChild::Reply { sequence: head.sequence.get(), calls })
}

#[cfg(test)]
#[path = "fixed_tests.rs"]
mod fixed_tests;
