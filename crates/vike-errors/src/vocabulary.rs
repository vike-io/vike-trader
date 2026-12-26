//! [`Vocabulary`]: a closed set of words whose values a param carries as NUMBERS, so the number crosses the journal,
//! the wires and the strategy boundary and the word is written by a renderer alone.
//!
//! A [`ParamValue::Venue`](crate::ParamValue::Venue) is a venue's code (`vike_model::Venue::code`), and a
//! [`ParamValue::Enum`](crate::ParamValue::Enum) is an enum value's [`EnumCode`]: its vocabulary's number and its code
//! in it. This crate links no `vike-*` crate, so it holds no word of either. The crate that owns the type declares its
//! vocabulary as a `static` [`Vocabulary`] (its number, and the word of each code, which is the value's `Display`) and
//! TEACHES it to the process where it makes a param of it ([`Vocabulary::teach`], one atomic load once taught); a
//! screen's directory (`vike-errors-table`) teaches every vocabulary it knows before it renders. [`word_of`] reads a
//! taught one. A vocabulary this process was never taught writes nothing for its hole (`render_template` answers
//! `None`), so the screen shows the text the record holds, never a guess.
//!
//! A vocabulary's number and every code in it are stable: a code may only be ADDED, never moved or reused, since an
//! older journal holds them. Two vocabularies of one number in one process are a bug of their owner's table (the
//! first taught answers); `vike_model`'s `param_vocabularies` holds every number of the workspace in one list.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{PoisonError, RwLock};

use serde::{Deserialize, Serialize};

/// The number of the venue vocabulary, which every [`ParamValue::Venue`](crate::ParamValue::Venue) is worded by.
pub const VENUE_VOCABULARY: u16 = 0;

/// An enum value as a param carries it: `.0` its vocabulary's number ([`Vocabulary::ty`]), `.1` its code there. On a
/// serde wire the pair `[ty, code]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct EnumCode(pub u16, pub u16);

/// One closed vocabulary (the module doc): its number and the word of each code, `None` for a code it does not hold.
pub struct Vocabulary {
    ty: u16,
    word: fn(u16) -> Option<String>,
    taught: AtomicBool,
}

impl Vocabulary {
    /// The vocabulary numbered `ty` whose code `c` reads `word(c)`.
    #[must_use]
    pub const fn new(ty: u16, word: fn(u16) -> Option<String>) -> Self {
        Vocabulary { ty, word, taught: AtomicBool::new(false) }
    }

    /// Its number.
    #[must_use]
    pub const fn ty(&self) -> u16 {
        self.ty
    }

    /// The word of `code`, read from the vocabulary itself (taught or not).
    #[must_use]
    pub fn word(&self, code: u16) -> Option<String> {
        (self.word)(code)
    }

    /// Teach it to this process, so [`word_of`] reads it: one atomic load once it is taught.
    #[inline]
    pub fn teach(&'static self) {
        if !self.taught.load(Ordering::Acquire) {
            learn(self);
        }
    }
}

/// Every vocabulary this process was taught.
static TAUGHT: RwLock<Vec<&'static Vocabulary>> = RwLock::new(Vec::new());

#[cold]
fn learn(vocabulary: &'static Vocabulary) {
    let mut taught = TAUGHT.write().unwrap_or_else(PoisonError::into_inner);
    if !taught.iter().any(|known| known.ty == vocabulary.ty) {
        taught.push(vocabulary);
    }
    vocabulary.taught.store(true, Ordering::Release);
}

/// The word of `code` in the vocabulary numbered `ty`, `None` when this process was never taught that vocabulary or
/// it holds no such code (a newer build's).
#[must_use]
pub fn word_of(ty: u16, code: u16) -> Option<String> {
    let taught = TAUGHT.read().unwrap_or_else(PoisonError::into_inner);
    taught.iter().find(|known| known.ty == ty).and_then(|known| known.word(code))
}
