//! **The execution stream's NAMES, declared once per connection** (the owner's rule of 2026-12-02: our wires carry
//! numbers; decision 0323's numbered form is the pattern). In a msgpack frame a name (a symbol, an account, a mount, an
//! asset) crosses as its number on the connection, and an order client id as its key's numbers
//! (`vike_model::orders::client_id::OrderIdKey`, `[session, number, intent, role, generation]`, as the gatewayhub's
//! trade lease writes it). What a frame names that the connection was not told yet is declared by an
//! [`ExecutionStreamUp::Names`] frame put right BEFORE it: each name with its number, each order key's session row and
//! foreign id as the lease declares them
//! ([`OrderKeyDeclarations`](vike_model::orders::client_id::OrderKeyDeclarations)).
//!
//! - **The writer** ([`ExecutionNamesOut`], the tradehub's, one per connection) encodes each frame inside its scope,
//!   where a name field writes its number (giving the next one, from 1, to a name it meets first) and an order id its
//!   key (parsed in the publisher's own table, which rendered it); what it gave is declared first
//!   ([`ExecutionNamesOut::write_frame`]).
//! - **The reader** ([`ExecutionNamesIn`], the datahub's, one per connection) takes each declaration once
//!   ([`ExecutionNamesIn::take`]) and decodes every frame inside its scope ([`ExecutionNamesIn::decode`]), where a
//!   number turns back into its name and a key into its text through the reader's own table. A number it was not told
//!   is a PROTOCOL VIOLATION: the frame does not decode and the datahub ends the connection, saying why. A name is
//!   never guessed.
//! - Both halves live and die with their connection: a reconnect starts empty on both sides and declares again, and a
//!   `Resend` on the same connection reuses what was declared.
//! - A JSON frame (a golden, a datahub that negotiated no msgpack) carries every name as its text and needs no
//!   declaration; so does a msgpack frame written outside a writer's scope (a size estimate). A name too long to declare
//!   ([`EXECUTION_STREAM_STRING_CEILING_BYTES`]) or past [`EXECUTION_STREAM_MAX_NAMES`], and an order id the lease's
//!   bound refuses, cross as their text too, and a reader takes a text wherever it takes a number.
//!
//! The scopes are this thread's, as the order keys' are (`vike_model::orders::client_id::with_order_lease`): serde
//! passes a field codec no state.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::Arc;

use serde::de::{self, Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize, Serializer};
use vike_hub_protocol::frame::{
    BodyCodec, decode_body, encode_frame, write_frame_as, write_frame_reserved,
};
use vike_model::orders::client_id::{
    OrderIdKey, OrderIdSuffix, OrderKeyLease, OrderKeysIn, OrderKeysOut,
};
use vike_order_sessions::OrderSessions;

use super::{ExecutionNamesWire, ExecutionStreamUp};
use crate::proto::{EXECUTION_STREAM_FRAME_CEILING_BYTES, EXECUTION_STREAM_STRING_CEILING_BYTES};

/// The most names one connection declares: a reader refuses a number past it, a writer sends a name past it as its text.
/// A tradehub's symbols, accounts, mounts and assets together are thousands at most.
pub const EXECUTION_STREAM_MAX_NAMES: u32 = 1 << 16;

/// The most one `Names` frame's entries weigh ([`ExecutionNamesOut::take_due`] cuts a longer declaration): the frame
/// ceiling less an envelope. An entry weighs its text plus [`ENTRY_OVERHEAD`].
const DECLARATION_BUDGET: usize = EXECUTION_STREAM_FRAME_CEILING_BYTES as usize - 4096;

/// What a declared entry weighs past its text in msgpack at most: its array, its numbers, its string header.
const ENTRY_OVERHEAD: usize = 16;

/// **A connection writer's half** (the module doc): the names it numbered, and what is due before the next frame.
#[derive(Debug, Default)]
pub struct ExecutionNamesOut {
    numbers: HashMap<String, u32>,
    keys: OrderKeysOut,
    due: Vec<(u32, String)>,
}

impl ExecutionNamesOut {
    /// **One frame written**: `frame` encoded in `codec` inside this writer's scope over `sessions` (the table its order
    /// ids were rendered by), then the `Names` frames its new names need, then the frame itself. In JSON nothing is
    /// numbered, so nothing is declared. A write that fails leaves the connection unusable: the caller drops it.
    ///
    /// # Errors
    /// An encode or a write failed.
    pub fn write_frame<W: Write>(
        &mut self,
        w: &mut W,
        codec: BodyCodec,
        frame: &ExecutionStreamUp,
        sessions: &Arc<OrderSessions>,
    ) -> io::Result<()> {
        let encoded = self.scoped(sessions, || encode_frame(codec, frame))?;
        for names in self.take_due() {
            write_frame_as(w, codec, &ExecutionStreamUp::Names(names))?;
        }
        write_frame_reserved(w, encoded)
    }

    /// `f` inside this writer's scope over `sessions`: every msgpack name field it serializes is numbered (and noted as
    /// due), every order id written as its key. What [`Self::write_frame`] encodes in; a test probes a frame in it.
    pub fn scoped<R>(&mut self, sessions: &Arc<OrderSessions>, f: impl FnOnce() -> R) -> R {
        let state = std::mem::take(self);
        let (out, back) = within(Scope::Out(state, Arc::clone(sessions)), f);
        if let Some(Scope::Out(state, _)) = back {
            *self = state;
        }
        out
    }

    /// What is due, taken, as `Names` frames of at most a frame's ceiling each (an empty list when nothing is).
    pub fn take_due(&mut self) -> Vec<ExecutionNamesWire> {
        let orders = self.keys.take_due();
        let names = std::mem::take(&mut self.due);
        if names.is_empty() && orders.is_empty() {
            return Vec::new();
        }
        let mut parts = vec![ExecutionNamesWire::default()];
        let mut left = DECLARATION_BUDGET;
        let mut room = |text: &str, parts: &mut Vec<ExecutionNamesWire>| {
            let weight = text.len() + ENTRY_OVERHEAD;
            if left < weight {
                parts.push(ExecutionNamesWire::default());
                left = DECLARATION_BUDGET;
            }
            left = left.saturating_sub(weight);
            parts.len() - 1
        };
        for name in names {
            let at = room(&name.1, &mut parts);
            parts[at].names.push(name);
        }
        for row in orders.rows {
            let at = room(&row.1, &mut parts);
            parts[at].orders.rows.push(row);
        }
        for id in orders.foreign {
            let at = room(id.1.as_str(), &mut parts);
            parts[at].orders.foreign.push(id);
        }
        parts
    }

    /// `name`'s number on this connection, given it (and noted as due) when it has none; `None` for a name that
    /// crosses as its text.
    fn number(&mut self, name: &str) -> Option<u32> {
        if let Some(&n) = self.numbers.get(name) {
            return Some(n);
        }
        let n = u32::try_from(self.numbers.len() + 1).ok()?;
        if name.len() > EXECUTION_STREAM_STRING_CEILING_BYTES || n > EXECUTION_STREAM_MAX_NAMES {
            return None;
        }
        self.numbers.insert(name.to_owned(), n);
        self.due.push((n, name.to_owned()));
        Some(n)
    }

    /// The key `text` crosses as, its row or foreign id noted as due when this connection has not declared it; `None`
    /// for an id the lease cannot declare (it crosses as its text).
    fn key(&mut self, text: &str, sessions: &OrderSessions) -> Option<OrderIdKey> {
        if text.is_empty() {
            // foreign number 0 in every table: zeros, declared by none
            return Some(OrderIdKey::EMPTY);
        }
        let key = sessions.parse(text);
        self.keys.write(key, sessions).ok().map(|()| key)
    }
}

/// **A connection reader's half** (the module doc): the names it was told, and its own table of the order keys'
/// rows and foreign ids.
#[derive(Debug, Default)]
pub struct ExecutionNamesIn {
    /// By number less one.
    names: Vec<String>,
    sessions: OrderSessions,
    keys: OrderKeysIn,
}

impl ExecutionNamesIn {
    /// The peer's declaration, taken: each name must be the next number, under the bounds. The words of a protocol
    /// violation otherwise (the caller ends the connection).
    ///
    /// # Errors
    /// A number out of order, a name too long, a connection past [`EXECUTION_STREAM_MAX_NAMES`], an order key's
    /// declaration out of the lease's bounds.
    pub fn take(&mut self, declared: ExecutionNamesWire) -> Result<(), String> {
        for (n, name) in declared.names {
            let next = self.names.len() + 1;
            let in_bounds = usize::try_from(n).is_ok_and(|n| n == next)
                && n <= EXECUTION_STREAM_MAX_NAMES
                && name.len() <= EXECUTION_STREAM_STRING_CEILING_BYTES;
            if !in_bounds {
                // not-a-refusal: a peer program broke the names protocol, no person's input
                return Err(format!(
                    "a declared name number {n} of {} bytes out of order or bounds (the next is {next})",
                    name.len()
                ));
            }
            self.names.push(name);
        }
        self.keys.take(declared.orders, &self.sessions)
    }

    /// One frame body decoded inside this reader's scope: every number turned back into the name it was declared as.
    ///
    /// # Errors
    /// The body does not decode, or it names a number this connection was not told (a protocol violation).
    pub fn decode(&mut self, body: &[u8]) -> io::Result<ExecutionStreamUp> {
        let state = std::mem::take(self);
        let (out, back) = within(Scope::In(state), || decode_body::<ExecutionStreamUp>(body));
        if let Some(Scope::In(state)) = back {
            *self = state;
        }
        out
    }

    fn name(&self, n: u64) -> Result<String, String> {
        usize::try_from(n)
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|at| self.names.get(at))
            .cloned()
            // not-a-refusal: a peer program broke the names protocol, no person's input
            .ok_or_else(|| format!("a name number {n} that was not declared on this connection"))
    }

    fn order_text(&mut self, key: OrderIdKey) -> Result<String, String> {
        if key.is_empty() {
            return Ok(String::new());
        }
        let own = self.keys.read(key)?;
        Ok(self.sessions.render(own).as_str().to_owned())
    }
}

/// A connection half in scope on this thread.
enum Scope {
    Out(ExecutionNamesOut, Arc<OrderSessions>),
    In(ExecutionNamesIn),
}

thread_local! {
    /// The scope a name field's serde goes through on this thread; `None` outside every scope.
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

/// `f` with `scope` as this thread's, and the scope after it; the one before is back after, a panic included.
fn within<R>(scope: Scope, f: impl FnOnce() -> R) -> (R, Option<Scope>) {
    struct Restore(Option<Scope>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            SCOPE.with(|s| *s.borrow_mut() = before);
        }
    }
    let restore = Restore(SCOPE.with(|s| s.replace(Some(scope))));
    let out = f();
    let back = SCOPE.with(|s| s.borrow_mut().take());
    drop(restore);
    (out, back)
}

/// `f` of the writer in scope; `None` outside a writer's scope.
fn writing<R>(f: impl FnOnce(&mut ExecutionNamesOut, &OrderSessions) -> Option<R>) -> Option<R> {
    SCOPE.with(|s| match s.borrow_mut().as_mut() {
        Some(Scope::Out(out, sessions)) => f(out, sessions),
        _ => None,
    })
}

/// `f` of the reader in scope; the refusal of a number read outside one.
fn reading<R>(f: impl FnOnce(&mut ExecutionNamesIn) -> Result<R, String>) -> Result<R, String> {
    SCOPE.with(|s| match s.borrow_mut().as_mut() {
        Some(Scope::In(names)) => f(names),
        // not-a-refusal: a program decoded a numbered frame outside a connection's scope (a bug)
        _ => Err("an execution-stream name number read outside a connection's scope".into()),
    })
}

/// A `String` holding a NAME: its number in a msgpack frame inside a writer's scope, its text otherwise.
pub(crate) mod name {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(text: &str, s: S) -> Result<S::Ok, S::Error> {
        if !s.is_human_readable()
            && let Some(n) = writing(|out, _| out.number(text))
        {
            return s.serialize_u32(n);
        }
        s.serialize_str(text)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        if d.is_human_readable() {
            return String::deserialize(d);
        }
        d.deserialize_any(NameVisitor)
    }

    struct NameVisitor;

    impl Visitor<'_> for NameVisitor {
        type Value = String;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a declared name's number or its text")
        }

        fn visit_u64<E: de::Error>(self, n: u64) -> Result<String, E> {
            reading(|names| names.name(n)).map_err(E::custom)
        }

        fn visit_str<E: de::Error>(self, text: &str) -> Result<String, E> {
            Ok(text.to_owned())
        }

        fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<String, E> {
            std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))
        }
    }

    /// One name, as [`serialize`] writes it.
    pub(super) struct Out<'a>(pub(super) &'a str);

    impl Serialize for Out<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            serialize(self.0, s)
        }
    }

    /// One name, as [`deserialize`] reads it.
    pub(super) struct In(pub(super) String);

    impl<'de> Deserialize<'de> for In {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            deserialize(d).map(In)
        }
    }
}

/// An `Option<String>` holding a name.
pub(crate) mod name_option {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(text: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
        text.as_deref().map(name::Out).serialize(s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        Ok(Option::<name::In>::deserialize(d)?.map(|name| name.0))
    }
}

/// A `String` holding an ORDER CLIENT ID: its key's numbers in a msgpack frame inside a writer's scope, its text
/// otherwise.
pub(crate) mod order_id {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(text: &str, s: S) -> Result<S::Ok, S::Error> {
        if !s.is_human_readable()
            && let Some(key) = writing(|out, sessions| out.key(text, sessions))
        {
            let OrderIdSuffix { intent, role, generation } = key.suffix();
            return (key.session(), key.number(), intent, role, generation).serialize(s);
        }
        s.serialize_str(text)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        if d.is_human_readable() {
            return String::deserialize(d);
        }
        d.deserialize_any(KeyVisitor)
    }

    struct KeyVisitor;

    impl<'de> Visitor<'de> for KeyVisitor {
        type Value = String;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an order key's numbers or an order client id's text")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<String, A::Error> {
            // not-a-refusal: a peer program wrote a short key, no person's input
            let short = || <A::Error as de::Error>::custom("an order key is five numbers");
            let session: u32 = seq.next_element()?.ok_or_else(short)?;
            let number: u64 = seq.next_element()?.ok_or_else(short)?;
            let intent: u8 = seq.next_element()?.ok_or_else(short)?;
            let role: u8 = seq.next_element()?.ok_or_else(short)?;
            let generation: u8 = seq.next_element()?.ok_or_else(short)?;
            let suffix = OrderIdSuffix { intent, role, generation };
            let key = OrderIdKey::from_numbers(session, number, suffix).ok_or_else(|| {
                // not-a-refusal: a peer program wrote a suffix no mint writes, no person's input
                <A::Error as de::Error>::custom("an order key whose suffix no mint writes")
            })?;
            reading(|names| names.order_text(key)).map_err(de::Error::custom)
        }

        fn visit_str<E: de::Error>(self, text: &str) -> Result<String, E> {
            Ok(text.to_owned())
        }

        fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<String, E> {
            std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))
        }
    }

    /// One order id, as [`serialize`] writes it.
    pub(super) struct Out<'a>(pub(super) &'a str);

    impl Serialize for Out<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            serialize(self.0, s)
        }
    }

    /// One order id, as [`deserialize`] reads it.
    pub(super) struct In(pub(super) String);

    impl<'de> Deserialize<'de> for In {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            deserialize(d).map(In)
        }
    }
}

/// A `Vec<String>` of order client ids.
pub(crate) mod order_id_vec {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(ids: &[String], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(ids.iter().map(|id| order_id::Out(id.as_str())))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
        Ok(Vec::<order_id::In>::deserialize(d)?.into_iter().map(|id| id.0).collect())
    }
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;
