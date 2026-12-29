//! **The order keys a connection declares** (decision 0317's N5″ amendment): inside a lease scope
//! ([`with_order_lease`](super::with_order_lease)) a key crosses as its SENDER's numbers, and its session row and a
//! foreign key's number are the sender's process's (`vike_order_sessions::OrderSessions`): they mean nothing to the peer until declared.
//!
//! - [`OrderKeyDeclarations`] is what is declared: a row's prefix and form, a foreign id's text.
//! - [`OrderKeysOut`] is one connection's writer state (its scope's [`OrderKeyLease`]): it notes each key a frame
//!   writes, and keeps what this connection declared and what is due before the frame.
//! - [`OrderKeysIn`] is one connection's reader state: it holds the peer's declarations as this process's rows and
//!   keys, and translates every key it reads by array index. A key that names a row or a number not declared is a
//!   protocol violation.
//!
//! Both live and die with their connection: a new one starts empty on both sides and declares again. The empty id is
//! foreign number 0 in every table: it crosses as zeros and needs no declaration. The trade lease frames them (when a
//! declaration is written, its budget, what a violation ends): `crates/vike-gatewayhub-client/src/proto/order_keys.rs`'s
//! module doc. ⚠ [`OrderKeyDeclarations`]' serde IS that lease's `OrderSessions` frame (`fixtures/gatewayhub_wire/`).
//! A scope that numbers names (the trade lease's, `crate::lease_names`) declares its names in the same frame
//! ([`OrderKeyDeclarations::names`]); every other scope (the observe stream's) declares none.

use serde::{Deserialize, Serialize};

use super::{
    FULL_U_WIDTH, OrderClientId, OrderIdKey, OrderKeyLease, OrderSessionsRead, OrderSessionsRender,
};

/// What a connection's writer declares before the first key that names it: session rows as (the writer's row, prefix,
/// form) and foreign ids as (the writer's foreign number, text), and in a scope that numbers names the names as (the
/// writer's number, the kind, the word).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderKeyDeclarations {
    /// (the writer's row, the text before the number, the number's form).
    pub rows: Vec<(u32, String, u8)>,
    /// (the writer's foreign number, the id).
    pub foreign: Vec<(u64, OrderClientId)>,
    /// (the writer's number, the kind, the word): `crate::lease_names::LeaseName`'s. Empty where no scope numbers
    /// names, and then absent from the frame, so such a declaration keeps its bytes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<(u32, u8, String)>,
}

impl OrderKeyDeclarations {
    /// Whether it declares nothing.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.foreign.is_empty() && self.names.is_empty()
    }
}

/// The longest text a declaration may carry, a row's prefix or a foreign id: the one bound on an order id's text on the
/// lease (a key has no length). A writer refuses a frame whose key would need a longer one.
pub const MAX_DECLARED_TEXT_BYTES: usize = 256;

/// The highest row number a reader takes from its peer: its rows are an array by the peer's row, so a number past
/// this is refused rather than sized for. A process's table holds tens of rows.
const MAX_LEASE_SESSION_ROWS: u32 = 1 << 20;

/// A set of small numbers, one bit each.
#[derive(Debug, Default)]
struct Bits(Vec<u64>);

impl Bits {
    fn contains(&self, n: u64) -> bool {
        usize::try_from(n / 64)
            .ok()
            .and_then(|at| self.0.get(at))
            .is_some_and(|word| word & (1 << (n % 64)) != 0)
    }

    fn insert(&mut self, n: u64) {
        let Ok(at) = usize::try_from(n / 64) else { return };
        if self.0.len() <= at {
            self.0.resize(at + 1, 0);
        }
        self.0[at] |= 1 << (n % 64);
    }
}

/// **A connection writer's state** (the module doc): what this connection declared, and what is due before the next
/// frame.
#[derive(Debug, Default)]
pub struct OrderKeysOut {
    rows: Bits,
    foreign: Bits,
    due: OrderKeyDeclarations,
}

impl OrderKeysOut {
    /// What is due before the frame the keys were noted for, taken: the writer puts it ahead of that frame.
    pub fn take_due(&mut self) -> OrderKeyDeclarations {
        std::mem::take(&mut self.due)
    }
}

impl OrderKeyLease for OrderKeysOut {
    /// `key`'s row or foreign id added to what is due when this connection has not declared it, and marked: the writer
    /// puts what is due before this frame's bytes, whether or not the frame goes. `Err` (nothing marked) for one that
    /// cannot be declared.
    fn write(&mut self, key: OrderIdKey, sessions: &dyn OrderSessionsRender) -> Result<(), String> {
        if key.is_ours() {
            let row = key.session();
            if self.rows.contains(u64::from(row)) {
                return Ok(());
            }
            let Some((prefix, form)) =
                sessions.row_of(row).filter(|(p, _)| p.len() <= MAX_DECLARED_TEXT_BYTES)
            else {
                // not-a-refusal: a program wrote a key of a row its table does not hold (a bug), no person's input
                return Err(format!("an order key of session row {row} that cannot be declared"));
            };
            self.rows.insert(u64::from(row));
            self.due.rows.push((row, prefix.into(), form));
        } else {
            let number = key.number();
            if self.foreign.contains(number) {
                return Ok(());
            }
            let Some(text) =
                sessions.foreign_of(number).filter(|t| t.len() <= MAX_DECLARED_TEXT_BYTES)
            else {
                // not-a-refusal: an id with no text in its table or over the lease's bound, no person's input
                return Err(format!("a foreign order key {number} that cannot be declared"));
            };
            self.foreign.insert(number);
            self.due.foreign.push((number, text));
        }
        Ok(())
    }

    fn read(&mut self, _key: OrderIdKey) -> Result<OrderIdKey, String> {
        // not-a-refusal: a program read a frame through a lease's writer (a bug), no person's input
        Err("a lease's writer reads no order key".into())
    }
}

/// **A connection reader's state** (the module doc): the peer's declarations, as this process's rows and keys.
#[derive(Debug, Default)]
pub struct OrderKeysIn {
    /// By the peer's row: this process's row and the row's form; `(0, _)` for a row not declared.
    rows: Vec<(u32, u8)>,
    /// The peer's foreign numbers and this process's key of each, sorted by the peer's number.
    foreign: Vec<(u64, OrderIdKey)>,
}

impl OrderKeysIn {
    /// The peer's declaration, added to `sessions` and to this connection's translation; the words of a protocol
    /// violation for one out of bounds.
    pub fn take(
        &mut self,
        declared: OrderKeyDeclarations,
        sessions: &dyn OrderSessionsRead,
    ) -> Result<(), String> {
        for (peer, prefix, form) in declared.rows {
            let row_ok = peer != 0 && peer < MAX_LEASE_SESSION_ROWS;
            if !row_ok || form > FULL_U_WIDTH || prefix.len() > MAX_DECLARED_TEXT_BYTES {
                // not-a-refusal: a peer program broke the key protocol, no person's input
                return Err(format!("a declared session row {peer} of form {form} out of bounds"));
            }
            let at = peer as usize;
            if self.rows.len() <= at {
                self.rows.resize(at + 1, (0, 0));
            }
            self.rows[at] = (sessions.row(&prefix, form), form);
        }
        for (peer, text) in declared.foreign {
            if peer == 0 || text.len() > MAX_DECLARED_TEXT_BYTES {
                // not-a-refusal: a peer program broke the key protocol, no person's input
                return Err(format!("a declared foreign order key {peer} of {} bytes", text.len()));
            }
            let own = sessions.parse(text.as_str());
            match self.foreign.binary_search_by_key(&peer, |(n, _)| *n) {
                Ok(at) => self.foreign[at].1 = own,
                Err(at) => self.foreign.insert(at, (peer, own)),
            }
        }
        Ok(())
    }
}

impl OrderKeyLease for OrderKeysIn {
    fn write(
        &mut self,
        _key: OrderIdKey,
        _sessions: &dyn OrderSessionsRender,
    ) -> Result<(), String> {
        // not-a-refusal: a program wrote a frame through a lease's reader (a bug), no person's input
        Err("a lease's reader writes no order key".into())
    }

    /// The peer's `key` as this process's: two array reads. A row or a foreign number the peer did not declare, or a
    /// number past its row's form, is a protocol violation.
    fn read(&mut self, key: OrderIdKey) -> Result<OrderIdKey, String> {
        if !key.is_ours() {
            return self
                .foreign
                .binary_search_by_key(&key.number(), |(n, _)| *n)
                .map(|at| self.foreign[at].1)
                // not-a-refusal: a peer program broke the key protocol, no person's input
                .map_err(|_| {
                    format!("a foreign order key {} that was not declared", key.number())
                });
        }
        let (row, form) = usize::try_from(key.session())
            .ok()
            .and_then(|at| self.rows.get(at))
            .copied()
            .filter(|(row, _)| *row != 0)
            // not-a-refusal: a peer program broke the key protocol, no person's input
            .ok_or_else(|| {
                format!("an order key of session row {} that was not declared", key.session())
            })?;
        if form != 0 && key.number() >= 36u64.pow(u32::from(form)) {
            // not-a-refusal: a peer program broke the key protocol, no person's input
            return Err(format!(
                "an order key's number {} past its row's form {form}",
                key.number()
            ));
        }
        Ok(key.in_row(row))
    }
}
