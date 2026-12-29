//! The trade lease's COMPACT form: the six frames of an order's hot path (`TradeUp::Submit`, `TradeDown::CommandAck`
//! and a `TradeDown::Event` of `OrderSubmitted`, `OrderAccepted`, `Fill` or `OrderFilled`) as a fixed binary layout
//! with no field names, spoken ONLY between two processes that run the same program (decision 0107's amendment of
//! 2026-11-27, the owner's "4. ok").
//!
//! # Who speaks it
//!
//! The daemon advertises `trade_compact=<sha256 of the program it runs>`
//! ([`FEATURE_TRADE_COMPACT_PREFIX`](super::FEATURE_TRADE_COMPACT_PREFIX)); a client whose own program hashes the
//! same says that word in its `vike_hub_protocol::handshake::HandshakeFrame::Reads` right after its handshake
//! ([`trade_compact_word`](super::trade_compact_word)). That is the one decision, made once per connection: the
//! client writes the hot frames compact and the daemon, comparing the word with its own, writes them compact back.
//! Every other pair (a deploy between the two restarts, a client that states no build, a test peer, any other
//! reader of the wire) never sees this form: its lease is named msgpack, byte for byte what it was. The same bytes
//! of program mean the same layouts, so the form carries no version of its own, and it has no golden: its bytes may
//! change with any build, since no two builds ever speak it to each other.
//!
//! # Never misread
//!
//! A compact body opens with [`COMPACT_BODY_MAGIC`], a NUL that no JSON body opens with and four bytes that are
//! neither `vike_hub_protocol::frame`'s msgpack magic nor its LZ4 one, so a named reader (an older build's
//! `decode_body`) refuses it as undecodable and never reads a value out of it. The readers here take a compact body
//! only on a lease that agreed the form ([`decode_trade_up`]'s `compact`), and every other body through
//! `decode_body` as before; a compact body is read field by field through `vike_hub_protocol::frame::BodyReader`, so a
//! short one, one with bytes left over, an unknown kind or a bad tag is refused. Frames that are not hot, and a hot
//! frame whose value the layout does not hold (a lifetime outside `TimeInForce::ALL`) or that is over its ceiling,
//! stay named on a compact lease too: each body names its own form.
//!
//! # The layout
//!
//! The magic, a kind byte, then each field in declaration order: integers little-endian, an `f64` as its bits (a
//! NaN keeps its payload), a `bool` as `0`/`1`, a text (a venue's own id) as a `u32` length and its UTF-8, an `Option`
//! as a `0`/`1` tag and the value, a venue as its code byte (`vike_model::Venue::code`), an order's kind and lifetime
//! and a fill's liquidity and position side as their code bytes (the named form's, `vike_model::lease_names`; an
//! `Unrecognized` kind has none and its frame goes named), a symbol, an order's account label and a fill's commission asset
//! as the lease's `u32` numbers (`0` none), an order key (decision 0317's N5″ amendment, `super::order_keys`) as its
//! sender's numbers in fifteen bytes (the session row `u32`, the number `u64`, the suffix's three); numbers and keys
//! are noted, declared and translated by the lease as its named form's are. A fill's trade id is an `Option` of its
//! order's key, then its count for a paper id or its text for any other. The order's rarely set terms (the
//! contingency type, combo legs, margin mode, trigger source, delay label, release, peg, attributes and stop
//! adjustment) are a tag and, when set, the value's own named msgpack, so the layout never re-spells their shapes.
//! ⚠ **Every struct is destructured and built with every field named** (no `..`), so a field added to
//! `OrderRequest`, `FillEvent` or an event does not compile here until it has its place in both directions.
//!
//! # An event's account is the lease's, unsaid
//!
//! A lease is one account's, so an event's `account` is `0` when it is the account the lease's `TradeOpen` named (its
//! typed key, which both ends hold from the open: `crate::client::TradeOpenArgs::account`) and the reader puts that key
//! back. Any other account is its number on the lease, so a frame that names another account still arrives naming it,
//! and the client's misroute check (`TradeLeaseShared::deliver_event`) sees exactly what the named form would have shown it.

use std::io;
use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;
use vike_hub_protocol::frame::{BodyCodec, BodyReader, decode_body, encode_reply_into};
use vike_marketdata::Symbol;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::{
    Event, FillEvent, LiquiditySide, OrderAccepted, OrderFilled, OrderSubmitted, PositionSide,
    TradeId,
};
use vike_model::lease_names::{
    account_number, account_of, asset_number, asset_of, label_number, label_of, symbol_number,
    symbol_of,
};
use vike_model::orders::client_id::{OrderIdKey, OrderIdSuffix, lease_read, lease_write};
use vike_model::{OrderRequest, OrderType, TimeInForce, Venue};
use vike_order_sessions::OrderSessions;

use super::order_keys::LeaseKeysIn;
use super::trade::{TradeDown, TradeUp};

/// The first four bytes of a compact trade body: a NUL first (no JSON body has one), then `GWC`, which neither the
/// msgpack nor the LZ4 magic of `vike_hub_protocol::frame` spells.
pub const COMPACT_BODY_MAGIC: [u8; 4] = *b"\0GWC";

/// The kind byte after the magic. Up: [`SUBMIT`]; down: the rest.
const SUBMIT: u8 = 1;
const COMMAND_ACK: u8 = 2;
const ORDER_SUBMITTED: u8 = 3;
const ORDER_ACCEPTED: u8 = 4;
const FILL: u8 = 5;
const ORDER_FILLED: u8 = 6;

/// `frame` APPENDED to `buffer` as one whole compact frame (its big-endian length prefix, then the body) when it is
/// `TradeUp::Submit` and its body fits `ceiling`: `true`. `false` with `buffer` as it was for any other frame, or
/// one the layout does not hold: the caller writes that one named. Its order keys are written as numbers through the
/// lease in scope (`crate::proto::LeaseKeysOut::write_frame`); outside one the frame is not compact.
pub fn encode_compact_up(buffer: &mut Vec<u8>, frame: &TradeUp, ceiling: u32) -> bool {
    let TradeUp::Submit { command_sequence, order } = frame else {
        return false;
    };
    framed(buffer, ceiling, SUBMIT, |w| {
        put_u64(w, *command_sequence);
        put_order(w, order)
    })
}

/// [`encode_compact_up`] for a server frame: `TradeDown::CommandAck`, and a `TradeDown::Event` of
/// `OrderSubmitted`, `OrderAccepted`, `Fill` or `OrderFilled` on the lease of `lease` (the account its `TradeOpen`
/// named), its order keys as [`encode_compact_up`]'s, a paper trade id's among them.
pub fn encode_compact_down(
    buffer: &mut Vec<u8>,
    frame: &TradeDown,
    ceiling: u32,
    lease: AccountRef,
) -> bool {
    match frame {
        TradeDown::CommandAck { command_sequence } => framed(buffer, ceiling, COMMAND_ACK, |w| {
            put_u64(w, *command_sequence);
            Some(())
        }),
        TradeDown::Event { account, gateway_epoch, sequence, timestamp_ms, replayed, event } => {
            let kind = match event {
                Event::OrderSubmitted(_) => ORDER_SUBMITTED,
                Event::OrderAccepted(_) => ORDER_ACCEPTED,
                Event::Fill(_) => FILL,
                Event::OrderFilled(_) => ORDER_FILLED,
                _ => return false,
            };
            framed(buffer, ceiling, kind, |w| {
                // The lease's own account unsaid (`0`); any other by its number (the module doc).
                put_u32(w, if *account == lease { 0 } else { account_number(*account).ok()? });
                put_u64(w, *gateway_epoch);
                put_u64(w, *sequence);
                put_i64(w, *timestamp_ms);
                put_bool(w, *replayed);
                match event {
                    Event::OrderSubmitted(OrderSubmitted { order_client_id, timestamp }) => {
                        put_id(w, *order_client_id)?;
                        put_i64(w, *timestamp);
                    }
                    Event::OrderAccepted(OrderAccepted {
                        order_client_id,
                        venue_order_id,
                        timestamp,
                    }) => {
                        put_id(w, *order_client_id)?;
                        put_opt_str(w, venue_order_id.as_ref().map(|v| v.as_str()))?;
                        put_i64(w, *timestamp);
                    }
                    Event::Fill(fill) => put_fill(w, fill)?,
                    Event::OrderFilled(OrderFilled { order_client_id, fill, timestamp }) => {
                        put_id(w, *order_client_id)?;
                        put_fill(w, fill)?;
                        put_i64(w, *timestamp);
                    }
                    _ => return None,
                }
                Some(())
            })
        }
        _ => false,
    }
}

/// A lease's client frame out of `body`: the compact form when this lease agreed it (`compact`), every other body in
/// whichever codec it is written (`vike_hub_protocol::frame::decode_body`). A compact body on a lease that did not
/// agree the form, or one that does not read whole, is `InvalidData`, never a value. Its order keys are the peer's
/// numbers translated into `sessions`, the lease's table, by `keys` (`LeaseKeysIn::read_frame`), whichever form the
/// body is in: one the peer did not declare is `InvalidData` too.
pub fn decode_trade_up(
    body: &[u8],
    compact: bool,
    sessions: &Arc<OrderSessions>,
    keys: &LeaseKeysIn,
) -> io::Result<TradeUp> {
    keys.read_frame(sessions, || {
        let Some(mut r) = compact_body(body, compact)? else {
            return decode_body(body);
        };
        let frame = match r.u8()? {
            SUBMIT => TradeUp::Submit { command_sequence: r.u64()?, order: r.order()? },
            kind => {
                return Err(invalid(format!("compact kind {kind} is not a client trade frame")));
            }
        };
        r.done(frame)
    })
}

/// [`decode_trade_up`] for a server frame. `compact` is the lease's account (the one its `TradeOpen` named) when the
/// lease agreed the compact form, the key a compact event that names none is for; `None` when it did not. Its order
/// keys are read as [`decode_trade_up`]'s.
pub fn decode_trade_down(
    body: &[u8],
    compact: Option<AccountRef>,
    sessions: &Arc<OrderSessions>,
    keys: &LeaseKeysIn,
) -> io::Result<TradeDown> {
    keys.read_frame(sessions, || decode_down_in(body, compact))
}

/// [`decode_trade_down`] inside its lease's scope.
fn decode_down_in(body: &[u8], compact: Option<AccountRef>) -> io::Result<TradeDown> {
    // `compact_body` reads a compact body only when `compact` is `Some`, so a reader here always has its lease.
    let (Some(mut r), Some(lease)) = (compact_body(body, compact.is_some())?, compact) else {
        return decode_body(body);
    };
    let kind = r.u8()?;
    if kind == COMMAND_ACK {
        let frame = TradeDown::CommandAck { command_sequence: r.u64()? };
        return r.done(frame);
    }
    if !(ORDER_SUBMITTED..=ORDER_FILLED).contains(&kind) {
        return Err(invalid(format!("compact kind {kind} is not a server trade frame")));
    }
    let account = match r.u32()? {
        0 => lease,
        number => account_of(number).map_err(invalid)?,
    };
    let (gateway_epoch, sequence, timestamp_ms, replayed) =
        (r.u64()?, r.u64()?, r.i64()?, r.bool()?);
    let event = match kind {
        ORDER_SUBMITTED => {
            Event::OrderSubmitted(OrderSubmitted { order_client_id: r.id()?, timestamp: r.i64()? })
        }
        ORDER_ACCEPTED => Event::OrderAccepted(OrderAccepted {
            order_client_id: r.id()?,
            venue_order_id: r.opt_str()?.map(Into::into),
            timestamp: r.i64()?,
        }),
        FILL => Event::Fill(r.fill()?),
        _ => Event::OrderFilled(OrderFilled {
            order_client_id: r.id()?,
            fill: r.fill()?,
            timestamp: r.i64()?,
        }),
    };
    r.done(TradeDown::Event { account, gateway_epoch, sequence, timestamp_ms, replayed, event })
}

// ---- writing -------------------------------------------------------------------------------------------------

/// One frame appended to `buffer`: four bytes for the prefix, the magic, `kind`, then `body`'s fields. Kept when
/// `body` held the value and the body fits `ceiling`; otherwise `buffer` is cut back to where it was.
fn framed(
    buffer: &mut Vec<u8>,
    ceiling: u32,
    kind: u8,
    body: impl FnOnce(&mut Vec<u8>) -> Option<()>,
) -> bool {
    let start = buffer.len();
    buffer.extend_from_slice(&[0u8; 4]);
    buffer.extend_from_slice(&COMPACT_BODY_MAGIC);
    buffer.push(kind);
    let len = body(buffer).and_then(|()| u32::try_from(buffer.len() - start - 4).ok());
    match len.filter(|len| *len <= ceiling) {
        Some(len) => {
            buffer[start..start + 4].copy_from_slice(&len.to_be_bytes());
            true
        }
        None => {
            buffer.truncate(start);
            false
        }
    }
}

fn put_u64(w: &mut Vec<u8>, v: u64) {
    w.extend_from_slice(&v.to_le_bytes());
}

fn put_u32(w: &mut Vec<u8>, v: u32) {
    w.extend_from_slice(&v.to_le_bytes());
}

fn put_i64(w: &mut Vec<u8>, v: i64) {
    w.extend_from_slice(&v.to_le_bytes());
}

fn put_i32(w: &mut Vec<u8>, v: i32) {
    w.extend_from_slice(&v.to_le_bytes());
}

fn put_f64(w: &mut Vec<u8>, v: f64) {
    w.extend_from_slice(&v.to_bits().to_le_bytes());
}

fn put_bool(w: &mut Vec<u8>, v: bool) {
    w.push(u8::from(v));
}

/// A `u32` length and the text; `None` for a text no `u32` can measure (no frame could carry it either).
fn put_str(w: &mut Vec<u8>, v: &str) -> Option<()> {
    w.extend_from_slice(&u32::try_from(v.len()).ok()?.to_le_bytes());
    w.extend_from_slice(v.as_bytes());
    Some(())
}

fn put_opt_str(w: &mut Vec<u8>, v: Option<&str>) -> Option<()> {
    put_bool(w, v.is_some());
    v.map_or(Some(()), |v| put_str(w, v))
}

fn put_opt_f64(w: &mut Vec<u8>, v: Option<f64>) {
    put_bool(w, v.is_some());
    if let Some(v) = v {
        put_f64(w, v);
    }
}

fn put_opt_i64(w: &mut Vec<u8>, v: Option<i64>) {
    put_bool(w, v.is_some());
    if let Some(v) = v {
        put_i64(w, v);
    }
}

/// A rarely set term: a `0` tag, or a `1` tag, a `u32` length and the value's named msgpack (its own serde, so its
/// shape is never spelled twice). `None` when the value does not serialize.
fn put_rare<T: Serialize>(w: &mut Vec<u8>, v: Option<&T>) -> Option<()> {
    put_bool(w, v.is_some());
    let Some(v) = v else { return Some(()) };
    // `encode_reply_into` leaves four reserved bytes before the msgpack body: they become its length.
    let at = w.len();
    encode_reply_into(w, BodyCodec::Msgpack, v).ok()?;
    let len = u32::try_from(w.len() - at - 4).ok()?;
    w[at..at + 4].copy_from_slice(&len.to_le_bytes());
    Some(())
}

/// An order key as its numbers (the module doc), noted by the lease in scope first; `None` outside one or when the
/// lease refuses it.
fn put_id(w: &mut Vec<u8>, key: OrderIdKey) -> Option<()> {
    lease_write(key).ok()?;
    let OrderIdSuffix { intent, role, generation } = key.suffix();
    w.extend_from_slice(&key.session().to_le_bytes());
    put_u64(w, key.number());
    w.extend_from_slice(&[intent, role, generation]);
    Some(())
}

fn put_opt_id(w: &mut Vec<u8>, key: Option<OrderIdKey>) -> Option<()> {
    put_bool(w, key.is_some());
    key.map_or(Some(()), |key| put_id(w, key))
}

fn put_order(w: &mut Vec<u8>, order: &OrderRequest) -> Option<()> {
    let OrderRequest {
        order_client_id,
        venue,
        symbol,
        side,
        qty,
        order_type,
        price,
        trigger_price,
        reduce_only,
        time_in_force,
        gtd_expiry,
        timestamp,
        parent_order_id,
        linked_order_ids,
        order_list_id,
        contingency_type,
        weight,
        stop,
        trail,
        extreme,
        on_close,
        combo_legs,
        margin_mode,
        trigger_by,
        account,
        data_delay,
        display_quantity,
        release,
        limit_offset,
        peg,
        attributes,
        trail_percent,
        adjust,
    } = order;
    put_id(w, *order_client_id)?;
    w.push(venue.code());
    put_u32(w, symbol_number(*symbol).ok()?);
    put_i32(w, *side);
    put_f64(w, *qty);
    // An `Unrecognized` kind has no code: the frame goes named.
    w.push(order_type.code()?);
    put_opt_f64(w, *price);
    put_opt_f64(w, *trigger_price);
    put_bool(w, *reduce_only);
    w.push(time_in_force.code());
    put_opt_i64(w, *gtd_expiry);
    put_i64(w, *timestamp);
    put_opt_id(w, *parent_order_id)?;
    put_id_list(w, linked_order_ids)?;
    put_opt_id(w, *order_list_id)?;
    put_rare(w, contingency_type.as_ref())?;
    put_f64(w, *weight);
    put_opt_f64(w, *stop);
    put_opt_f64(w, *trail);
    put_opt_f64(w, *extreme);
    put_bool(w, *on_close);
    put_rare(w, (!combo_legs.is_empty()).then_some(combo_legs))?;
    put_rare(w, margin_mode.as_ref())?;
    put_rare(w, trigger_by.as_ref())?;
    put_u32(w, label_number(*account).ok()?);
    put_rare(w, data_delay.as_ref())?;
    put_opt_f64(w, *display_quantity);
    put_rare(w, release.as_ref())?;
    put_opt_f64(w, *limit_offset);
    put_rare(w, peg.as_ref())?;
    put_rare(w, attributes.as_ref())?;
    put_opt_f64(w, *trail_percent);
    put_rare(w, adjust.as_ref())
}

fn put_id_list(w: &mut Vec<u8>, v: &[OrderIdKey]) -> Option<()> {
    w.extend_from_slice(&u32::try_from(v.len()).ok()?.to_le_bytes());
    v.iter().try_for_each(|key| put_id(w, *key))
}

fn put_fill(w: &mut Vec<u8>, fill: &FillEvent) -> Option<()> {
    let FillEvent {
        trade_id,
        order_client_id,
        venue,
        symbol,
        side,
        last_qty,
        last_price,
        commission,
        commission_asset,
        liquidity_side,
        timestamp,
        mark_price,
        position_side,
    } = fill;
    // A paper id as its order's key and its count, any other as its text (the module doc).
    let paper = trade_id.paper_parts();
    put_opt_id(w, paper.map(|(order, _)| order))?;
    match paper {
        Some((_, n)) => put_u64(w, n),
        None => put_str(w, &trade_id.text())?,
    }
    put_id(w, *order_client_id)?;
    w.push(venue.code());
    put_u32(w, symbol_number(*symbol).ok()?);
    put_i32(w, *side);
    put_f64(w, *last_qty);
    put_f64(w, *last_price);
    put_f64(w, *commission);
    put_u32(w, asset_number(*commission_asset).ok()?);
    w.push(liquidity_side.code());
    put_i64(w, *timestamp);
    put_opt_f64(w, *mark_price);
    w.push(position_side.code());
    Some(())
}

// ---- reading -------------------------------------------------------------------------------------------------

fn invalid(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.into())
}

/// The reader of a compact `body` past its magic, `None` for a body in another form, or the refusal of a compact
/// body on a lease that did not agree it.
fn compact_body(body: &[u8], compact: bool) -> io::Result<Option<In<'_>>> {
    let Some(rest) = body.strip_prefix(&COMPACT_BODY_MAGIC[..]) else {
        return Ok(None);
    };
    if !compact {
        return Err(invalid(
            "a compact trade frame on a lease that did not agree the compact form (another build's peer)",
        ));
    }
    Ok(Some(In(BodyReader::new(rest))))
}

/// The compact body's cursor: every read is bounds-checked, and a read past the end is `InvalidData`. Its order keys
/// are translated by the lease in scope.
struct In<'a>(BodyReader<'a>);

impl<'a> In<'a> {
    fn short() -> io::Error {
        invalid("a compact trade frame that ends inside a field")
    }

    /// `frame`, if the body is read whole; bytes left over are a refusal.
    fn done<T>(self, frame: T) -> io::Result<T> {
        if self.0.is_done() {
            Ok(frame)
        } else {
            Err(invalid("a compact trade frame with bytes after its last field"))
        }
    }

    fn u8(&mut self) -> io::Result<u8> {
        self.0.u8().ok_or_else(Self::short)
    }

    fn u32(&mut self) -> io::Result<u32> {
        self.0.u32().ok_or_else(Self::short)
    }

    fn u64(&mut self) -> io::Result<u64> {
        self.0.u64().ok_or_else(Self::short)
    }

    fn i64(&mut self) -> io::Result<i64> {
        self.0.i64().ok_or_else(Self::short)
    }

    fn i32(&mut self) -> io::Result<i32> {
        self.0.array().map(i32::from_le_bytes).ok_or_else(Self::short)
    }

    fn f64(&mut self) -> io::Result<f64> {
        self.0.f64().ok_or_else(Self::short)
    }

    fn bool(&mut self) -> io::Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(invalid(format!("a compact tag of {other}, neither 0 nor 1"))),
        }
    }

    fn bytes(&mut self) -> io::Result<&'a [u8]> {
        let len = usize::try_from(self.u32()?).map_err(|_| Self::short())?;
        self.0.take(len).ok_or_else(Self::short)
    }

    fn str(&mut self) -> io::Result<&'a str> {
        std::str::from_utf8(self.bytes()?).map_err(|_| invalid("a compact text that is not UTF-8"))
    }

    /// [`put_id`]'s key, judged and translated as its named form is ([`lease_read`]).
    fn id(&mut self) -> io::Result<OrderIdKey> {
        let (session, number) = (self.u32()?, self.u64()?);
        let suffix = OrderIdSuffix { intent: self.u8()?, role: self.u8()?, generation: self.u8()? };
        lease_read(session, number, suffix).map_err(invalid)
    }

    /// A closed set's code byte, `what` naming it in the refusal of a code no member holds.
    fn code<T>(&mut self, from_code: fn(u8) -> Option<T>, what: &str) -> io::Result<T> {
        let code = self.u8()?;
        from_code(code).ok_or_else(|| invalid(format!("a compact {what} code {code}")))
    }

    /// A [`Venue`] as its code, a code no venue of this build holds refused.
    fn venue(&mut self) -> io::Result<Venue> {
        self.code(Venue::from_code, "venue")
    }

    /// A [`Symbol`] as its number on the lease, one the peer never declared refused.
    fn symbol(&mut self) -> io::Result<Symbol> {
        symbol_of(self.u32()?).map_err(invalid)
    }

    fn opt_str(&mut self) -> io::Result<Option<&'a str>> {
        if self.bool()? { self.str().map(Some) } else { Ok(None) }
    }

    fn opt_id(&mut self) -> io::Result<Option<OrderIdKey>> {
        if self.bool()? { self.id().map(Some) } else { Ok(None) }
    }

    fn opt_f64(&mut self) -> io::Result<Option<f64>> {
        if self.bool()? { self.f64().map(Some) } else { Ok(None) }
    }

    fn opt_i64(&mut self) -> io::Result<Option<i64>> {
        if self.bool()? { self.i64().map(Some) } else { Ok(None) }
    }

    fn rare<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        if self.bool()? { decode_body(self.bytes()?).map(Some) } else { Ok(None) }
    }

    fn id_list(&mut self) -> io::Result<Vec<OrderIdKey>> {
        // No capacity from the stated count: each key costs fifteen bytes, so a lying count runs out of body, never
        // out of memory.
        (0..self.u32()?).map(|_| self.id()).collect()
    }

    fn order(&mut self) -> io::Result<OrderRequest> {
        Ok(OrderRequest {
            order_client_id: self.id()?,
            venue: self.venue()?,
            symbol: self.symbol()?,
            side: self.i32()?,
            qty: self.f64()?,
            order_type: self.code(OrderType::from_code, "order kind")?,
            price: self.opt_f64()?,
            trigger_price: self.opt_f64()?,
            reduce_only: self.bool()?,
            time_in_force: self.code(TimeInForce::from_code, "lifetime")?,
            gtd_expiry: self.opt_i64()?,
            timestamp: self.i64()?,
            parent_order_id: self.opt_id()?,
            linked_order_ids: self.id_list()?,
            order_list_id: self.opt_id()?,
            contingency_type: self.rare()?,
            weight: self.f64()?,
            stop: self.opt_f64()?,
            trail: self.opt_f64()?,
            extreme: self.opt_f64()?,
            on_close: self.bool()?,
            combo_legs: self.rare()?.unwrap_or_default(),
            margin_mode: self.rare()?,
            trigger_by: self.rare()?,
            account: label_of(self.u32()?).map_err(invalid)?,
            data_delay: self.rare()?,
            display_quantity: self.opt_f64()?,
            release: self.rare()?,
            limit_offset: self.opt_f64()?,
            peg: self.rare()?,
            attributes: self.rare()?,
            trail_percent: self.opt_f64()?,
            adjust: self.rare()?,
        })
    }

    fn fill(&mut self) -> io::Result<FillEvent> {
        Ok(FillEvent {
            trade_id: match self.opt_id()? {
                Some(order) => TradeId::paper(order, self.u64()?),
                None => TradeId::new(self.str()?).map_err(|e| invalid(e.to_string()))?,
            },
            order_client_id: self.id()?,
            venue: self.venue()?,
            symbol: self.symbol()?,
            side: self.i32()?,
            last_qty: self.f64()?,
            last_price: self.f64()?,
            commission: self.f64()?,
            commission_asset: asset_of(self.u32()?).map_err(invalid)?,
            liquidity_side: self.code(LiquiditySide::from_code, "liquidity side")?,
            timestamp: self.i64()?,
            mark_price: self.opt_f64()?,
            position_side: self.code(PositionSide::from_code, "position side")?,
        })
    }
}

#[cfg(test)]
#[path = "compact_tests.rs"]
mod tests;
