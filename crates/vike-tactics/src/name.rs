//! [`Name`], what a rule names an order, its lots, an exit or a group by: a TYPE, never text (the owner's ruling of
//! 2026-12-02: "strategy has to operate by own internal id, label is just string to let user easier see"). As an
//! order since sdk-8 is its id with a label beside it (decision 0313), a name is a 64-bit number the language
//! compares, with the label a person sees. Nothing inside the language compares text.
//!
//! - **`Long` and `Short` are built in, and they ARE the side**: every verb takes `impl Into<Name>`, so
//!   `vike_model::OrderSide` is a name (`t.entry(Long)` buys, `t.entry(side)` takes a variable side).
//! - **More of one side**: `Long.part(2)` ([`Part`] on a side, [`Name::part`] on a name), labelled "Long 2". Its id is
//!   mixed from the base's id and the number, so no text is read; the label is built only when an order is sent.
//! - **A concept beyond a side** (a guard, a group): [`crate::names!`]`(Guard)` declares typed constants, each
//!   labelled by its identifier and numbered by a `const fn` hash of it ([`vike_utility::fnv::Fnv1a64`], the
//!   seedless FNV-1a 64 `vike_marketdata::Symbol` stores too), so the id is a compile-time constant. A declared name
//!   has no side: an entry or a free order under one is refused by name.
//!
//! **One id, one label.** A run registers each name on its first sight of it (`crate::book::Books::register`): an id
//! it knows arriving with another label (another number, length or text) is refused, the verb that brought it denied
//! in words naming both (`vike_model::OrderBroker::deny`), so two names are never merged. The label is `&'static`, so a
//! later call is a pointer and length test; the text is compared once per new label address only (one text two
//! crates compiled apart).

use std::borrow::Cow;
use std::fmt;

use vike_model::OrderSide;
use vike_utility::fnv::Fnv1a64;

use crate::saved::SavedName;

/// A name of the order language: its id, compared, and its label, shown (the module doc).
#[derive(Clone, Copy)]
pub struct Name {
    /// The base's hash, mixed with the number when there is one ([`Name::part`]).
    id: u64,
    /// The label of the base: an identifier, `"Long"`, `"Short"`, or `""` for no name.
    base: &'static str,
    part: Option<u32>,
    /// The side an entry or a free order under it takes; `None` for a declared name.
    side: Option<OrderSide>,
}

/// The FNV-1a 64 of `text`, at compile time for a constant.
const fn hash(text: &str) -> u64 {
    let mut h = Fnv1a64::new();
    h.write(text.as_bytes());
    h.finish()
}

/// What the number `n` mixes into a base's id: odd-multiplied, so two numbers of one base never share an id, and
/// reversible, so a numbered name finds its base's id again ([`Name::part`] on a numbered name).
const fn mix(n: Option<u32>) -> u64 {
    match n {
        None => 0,
        Some(n) => (n as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15),
    }
}

impl Name {
    /// The built-in long side.
    const LONG: Name =
        Name { id: hash("Long"), base: "Long", part: None, side: Some(OrderSide::Long) };
    /// The built-in short side.
    const SHORT: Name =
        Name { id: hash("Short"), base: "Short", part: None, side: Some(OrderSide::Short) };
    /// No name: the lots a fill no named order made (the engine's margin call), and what a close of the whole
    /// position or the fills-a-day cap closes.
    pub(crate) const NONE: Name = Name::declared("");
    /// The fills-a-day cap's close (`crate::RuleRun::fills_a_day`).
    pub(crate) const CAP_CLOSE: Name = Name::declared("cap close");

    /// The name [`crate::names!`] declares: labelled `label`, its id a compile-time hash of it, no side. Not for a
    /// rule to call with text of its own: `names!(Guard)` is the spelling.
    #[doc(hidden)]
    pub const fn declared(label: &'static str) -> Name {
        Name { id: hash(label), base: label, part: None, side: None }
    }

    /// Part `n` of this name, labelled "<name> <n>" (`Long.part(2)` is "Long 2"), with this name's side: one more
    /// entry of a side, a second exit of one lots. A distinct name for every `n`; a numbered name numbered again
    /// takes the new number in place of its own.
    pub fn part(self, n: u32) -> Name {
        let stem = self.id ^ mix(self.part);
        Name { id: stem ^ mix(Some(n)), part: Some(n), ..self }
    }

    /// The name of a close of the lots this name names (`crate::Tactics::close`): another id, its label
    /// this name's, so a close of `Long` is not an order under `Long` (`cancel(Long)` leaves it, as it
    /// left `"drop long"`). The order is shown as `drop <lots>`.
    pub(crate) fn dropping(self) -> Name {
        /// What a close's id differs from its lots' by: a fixed odd word, no text.
        const DROP: u64 = 0xd1b5_4a32_d192_ed03;
        Name { id: self.id ^ DROP, side: None, ..self }
    }

    /// The side an entry or a free order under this name takes: its own for `Long`, `Short` and their numbers,
    /// `None` for a declared name.
    pub fn side(self) -> Option<OrderSide> {
        self.side
    }

    /// The label an order under this name is sent with, unless it states its own: the base, then the number.
    pub(crate) fn label(self) -> Cow<'static, str> {
        match self.part {
            None => Cow::Borrowed(self.base),
            Some(n) => Cow::Owned(format!("{} {n}", self.base)),
        }
    }

    /// Whether `other` is this name as a person reads it: the same number and the same label, by its address and
    /// length first, its text only when the addresses differ.
    pub(crate) fn same_label(self, other: Name) -> bool {
        self.part == other.part && (std::ptr::eq(self.base, other.base) || self.base == other.base)
    }

    /// Whether the label is at `other`'s address: the test every call after a name's first takes.
    pub(crate) fn same_address(self, other: Name) -> bool {
        self.part == other.part && std::ptr::eq(self.base, other.base)
    }

    pub(crate) fn id(self) -> u64 {
        self.id
    }

    /// The name as a saved book keeps it (`crate::saved`): its id, its label's text, its number and its side.
    pub(crate) fn saved(self) -> SavedName {
        let side = self.side.map(i32::from);
        SavedName { id: self.id, base: self.base.to_string(), part: self.part, side }
    }

    /// The name `saved` kept: the same id, so it is the name the rule names, and its label's text as the `&'static`
    /// every label is: interned by text, so a process leaks each distinct label once, whatever it loads.
    pub(crate) fn restored(saved: &SavedName) -> Name {
        static LABELS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
        let mut labels = LABELS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let base = match labels.iter().find(|label| **label == saved.base) {
            Some(label) => *label,
            None => {
                let label: &'static str = Box::leak(saved.base.clone().into_boxed_str());
                labels.push(label);
                label
            }
        };
        Name { id: saved.id, base, part: saved.part, side: saved.side.map(OrderSide::of) }
    }
}

impl From<OrderSide> for Name {
    fn from(side: OrderSide) -> Name {
        match side {
            OrderSide::Long => Name::LONG,
            OrderSide::Short => Name::SHORT,
        }
    }
}

/// `Long.part(2)`: the numbered name of a side, [`Name::part`] of it.
pub trait Part {
    /// Part `n` of this side ([`Name::part`]).
    fn part(self, n: u32) -> Name;
}

impl Part for OrderSide {
    fn part(self, n: u32) -> Name {
        Name::from(self).part(n)
    }
}

/// By the id alone: a run refuses two labels of one id (the module doc).
impl PartialEq for Name {
    fn eq(&self, other: &Name) -> bool {
        self.id == other.id
    }
}

impl Eq for Name {}

/// A lot's name against a side: `lot.name == Long`.
impl PartialEq<OrderSide> for Name {
    fn eq(&self, side: &OrderSide) -> bool {
        *self == Name::from(*side)
    }
}

impl std::hash::Hash for Name {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_u64(self.id);
    }
}

/// The label.
impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.part {
            None => f.write_str(self.base),
            Some(n) => write!(f, "{} {n}", self.base),
        }
    }
}

/// The label, quoted as a text prints.
impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.label(), f)
    }
}

/// Declares names a rule's verbs take beside the built-in `Long` and `Short`, each a constant of [`Name`] whose
/// label is its identifier and whose id is a compile-time hash of it: `names!(Guard, Target);`, then
/// `t.exit(Guard).from(Long)`. A visibility may lead: `names!(pub(crate) Guard);`. Keep it for what is not a side:
/// more of a side is `Long.part(2)`.
#[macro_export]
macro_rules! names {
    ($vis:vis $($name:ident),+ $(,)?) => {
        $(
            // a name is spelled as the label a person reads (`Guard`), not as a constant's SHOUT
            #[allow(non_upper_case_globals, clippy::allow_attributes)]
            $vis const $name: $crate::Name = $crate::Name::declared(stringify!($name));
        )+
    };
}

#[cfg(test)]
#[path = "name_tests.rs"]
mod name_tests;
