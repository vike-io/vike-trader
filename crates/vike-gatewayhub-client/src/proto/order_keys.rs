//! **The trade lease's ORDER KEYS** (decision 0317's N5″ amendment; plan D's N5″-5, its second format step): every
//! order id a trade frame names crosses as its key ([`OrderIdKey`](vike_model::orders::client_id::OrderIdKey)) in the
//! SENDER's numbers, `[session, number, intent, role, generation]`, and no text beside it.
//!
//! # Declared once per connection
//!
//! A key's session row and a foreign key's number are its process's ([`OrderSessions`]): they mean nothing to the
//! peer until declared. A lease's writer ([`LeaseKeysOut`]) encodes each frame inside a lease scope
//! (`vike_model::orders::client_id::with_order_lease_naming`, its whole state moved in for the frame: one lock a frame,
//! none a key), where every key the frame holds, wherever it is (an order's own id, its parent, links and list, an
//! event's, a reconcile row's, a restored order's), serializes as its numbers and is noted first
//! (`vike_model::orders::client_id::OrderKeysOut`). Right before the first frame of the connection that names a row or
//! a foreign number not declared on it yet, the writer puts [`OrderKeyDeclarations`]: the row's prefix and form, the
//! foreign id's text (`TradeUp::OrderSessions`, `TradeDown::OrderSessions`), cut into several such frames when one
//! would pass [`DECLARATION_BUDGET_BYTES`]. Its reader ([`LeaseKeysIn`]) adds each declaration to its own table once
//! (`vike_model::orders::client_id::OrderKeysIn`; one hash of a text, at the boundary) and decodes every later frame
//! inside a lease scope that translates each key by array index. A key that names a row or a number not declared is a protocol violation: the
//! daemon ends the lease with `TradeBye::Protocol`, the client drops the connection and dials again. Both halves live
//! and die with their connection: a redial, a takeover or a reconnect starts empty on both sides and declares again.
//! The declaration and both halves' state are `vike_model::orders::client_id`'s; this module frames them.
//!
//! The empty id is foreign number 0 in every table: it crosses as zeros and needs no declaration.
//!
//! # Names are numbers too
//!
//! Both halves NUMBER NAMES (`vike_model::lease_names`; [`GATEWAYHUB_PROTO_VERSION`](super::GATEWAYHUB_PROTO_VERSION)
//! 4): inside the same scope a venue, an order's kind and lifetime, a fill's sides, an event's kind and every enum of
//! our vocabulary (the frames' own tags among them: `vike_model::lease_codes`) cross as their codes, and a symbol, an
//! account, an account label and an asset as this connection's numbers, declared in the same `OrderSessions` frame as
//! the keys (its `names`) and refused when never declared. The reader turns each declared word into its typed value
//! once, as it takes the declaration in: no frame after it is read by name.
//!
//! # Keys only
//!
//! A lease carries keys or nothing: the daemon advertises `gateway_trade_order_keys_only`, the client says
//! `trade_order_keys_only` in its `Reads` (`super::trade_order_keys`), and each side refuses a peer that does not by
//! name before any frame moves (the client at `crate::client::GatewayClient::open_trade`, the daemon at its
//! `serve`). The text that stays on the lease is the venue's own ids and words, the words a person reads, an operator's
//! venue read and a declaration's texts, which
//! [`MAX_DECLARED_TEXT_BYTES`](vike_model::orders::client_id::MAX_DECLARED_TEXT_BYTES) bounds.

use std::sync::{Arc, Mutex, PoisonError};

use vike_model::lease_names::{LeaseIn, LeaseOut, LeaseState};
use vike_model::orders::client_id::{OrderKeyDeclarations, with_order_lease_naming};
use vike_order_sessions::OrderSessions;

/// The most one declaration's estimate may weigh ([`LeaseKeysOut::write_frame`] cuts a longer one): the event
/// ceiling, which every frame either way may carry.
const DECLARATION_BUDGET_BYTES: usize = super::GATEWAY_TRADE_EVENT_FRAME_CEILING_BYTES as usize;

/// What one declared text weighs at most: JSON may write a byte as six (`\u001f`), and each entry's numbers and
/// brackets are under 32 bytes.
fn weight(text: &str) -> usize {
    text.len() * 6 + 32
}

/// **A lease writer's half** (one per connection, the module doc): what it declared on this connection, its keys and
/// its names, held whole (`vike_model::lease_names::LeaseOut`) and moved into the frame's scope while a frame is
/// written: one lock a frame, none a key or a name.
#[derive(Debug)]
pub struct LeaseKeysOut(Mutex<Option<LeaseState>>);

impl Default for LeaseKeysOut {
    fn default() -> Self {
        LeaseKeysOut(Mutex::new(Some(LeaseState::Out(Box::<LeaseOut>::default()))))
    }
}

impl LeaseKeysOut {
    /// **One frame written**: `frame` appends it to `out` inside this lease's scope in `sessions` (on `Err` it leaves
    /// `out` as it was), then the declarations its keys and names need are put before it, each
    /// [`DECLARATION_BUDGET_BYTES`] at most, by `declare` (one `OrderSessions` frame of `out`'s codec), written in the
    /// same scope, so a declaration's tag is its place as every lease frame's is. The declarations go even when `frame`
    /// fails: they are marked as they are noted. `frame`'s result, or `declare`'s first `Err`. `declare` must not
    /// write through this same half (its state is held for the call).
    pub fn write_frame<T, E>(
        &self,
        out: &mut Vec<u8>,
        sessions: &Arc<OrderSessions>,
        frame: impl FnOnce(&mut Vec<u8>) -> Result<T, E>,
        mut declare: impl FnMut(&mut Vec<u8>, OrderKeyDeclarations) -> Result<(), E>,
    ) -> Result<T, E> {
        let start = out.len();
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let wrote = with_order_lease_naming(sessions, &mut state, || frame(out));
        let due = match state.as_mut() {
            Some(LeaseState::Out(written)) => written.take_due(),
            _ => OrderKeyDeclarations::default(),
        };
        if due.is_empty() {
            return wrote;
        }
        let mut head = Vec::new();
        with_order_lease_naming(sessions, &mut state, || {
            cut(due).into_iter().try_for_each(|part| declare(&mut head, part))
        })?;
        drop(state);
        out.splice(start..start, head);
        wrote
    }
}

/// `due` cut into declarations of at most [`DECLARATION_BUDGET_BYTES`] each (one text is far under it).
fn cut(due: OrderKeyDeclarations) -> Vec<OrderKeyDeclarations> {
    let (mut parts, mut part) = (Vec::new(), OrderKeyDeclarations::default());
    let mut left = DECLARATION_BUDGET_BYTES;
    // the part being filled closes when `text` would pass the budget, and a new one opens
    let mut room =
        |text: &str, part: &mut OrderKeyDeclarations, parts: &mut Vec<OrderKeyDeclarations>| {
            if left < weight(text) {
                parts.push(std::mem::take(part));
                left = DECLARATION_BUDGET_BYTES;
            }
            left = left.saturating_sub(weight(text));
        };
    for row in due.rows {
        room(&row.1, &mut part, &mut parts);
        part.rows.push(row);
    }
    for id in due.foreign {
        room(id.1.as_str(), &mut part, &mut parts);
        part.foreign.push(id);
    }
    for name in due.names {
        room(&name.2, &mut part, &mut parts);
        part.names.push(name);
    }
    parts.push(part);
    parts
}

/// **A lease reader's half** (one per connection, the module doc): the peer's declarations, as this process's rows,
/// keys and names, held whole (`vike_model::lease_names::LeaseIn`) and moved into the frame's scope while a frame is
/// read.
#[derive(Debug)]
pub struct LeaseKeysIn(Mutex<Option<LeaseState>>);

impl Default for LeaseKeysIn {
    fn default() -> Self {
        LeaseKeysIn(Mutex::new(Some(LeaseState::In(Box::<LeaseIn>::default()))))
    }
}

impl LeaseKeysIn {
    /// `decode` (one frame read) inside this lease's scope in `sessions`: every key it holds is the peer's numbers
    /// translated into `sessions`, every name the one the peer declared, and one the peer did not declare fails the
    /// decode.
    pub fn read_frame<R>(&self, sessions: &Arc<OrderSessions>, decode: impl FnOnce() -> R) -> R {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        with_order_lease_naming(sessions, &mut state, decode)
    }

    /// The peer's declaration, added to `sessions` and to this connection's translation
    /// (`vike_model::lease_names::LeaseIn::take`); the words of a protocol violation for one out of bounds.
    pub fn take(
        &self,
        declared: OrderKeyDeclarations,
        sessions: &OrderSessions,
    ) -> Result<(), String> {
        match self.0.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            Some(LeaseState::In(read)) => read.take(declared, sessions),
            // not-a-refusal: a reader's state is moved out only while it reads a frame (a bug), no person's input
            _ => Err("a lease reader's state is not at hand".into()),
        }
    }
}

#[cfg(test)]
#[path = "order_keys_tests.rs"]
mod tests;
