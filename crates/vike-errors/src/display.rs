//! **The display scope** (the refusal frame's spec, §4.6): where a code written through [`crate::code_serde`] is
//! written as its WORDS ([`within_words`], a display edge's answer: the door, the CLI's `--json`, vike-mcp,
//! vike-telegram) and where as its NUMBER ([`within_wire`], a wire or store writer).
//!
//! [`crate::display_edge`] arms a process-global flag once; the scope itself is THREAD-LOCAL (as
//! `crates/vike-tradehub-client/src/observe_names.rs`'s `NUMBERED`), so one connection's thread never sees another's.
//! A process never armed (every hub) pays one `Relaxed` load per code and writes its number. In an armed process a
//! code written outside both scopes is a slip: a `debug_assert!` fails it in tests, and in release it writes its
//! number and counts in [`MISSED`], which the edge logs once at its end (the kit links no tracing). Every code-holding
//! serde field writes through `code_serde`: the codes have no serde of their own.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::HubKey;

static EDGE: AtomicBool = AtomicBool::new(false);

/// How many codes an armed display edge wrote outside both scopes (each as its number).
pub static MISSED: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
enum Scope {
    Words(HubKey),
    Wire,
}

thread_local! {
    static SCOPE: Cell<Option<Scope>> = const { Cell::new(None) };
}

pub(crate) fn arm() {
    EDGE.store(true, Ordering::Relaxed);
}

/// `write` with every code it writes through [`crate::code_serde`] written as its words, rendered under `key`.
pub fn within_words<T>(key: HubKey, write: impl FnOnce() -> T) -> T {
    within(Scope::Words(key), write)
}

/// `write` with every code it writes through [`crate::code_serde`] written as its number: a wire or a store.
pub fn within_wire<T>(write: impl FnOnce() -> T) -> T {
    within(Scope::Wire, write)
}

fn within<T>(scope: Scope, write: impl FnOnce() -> T) -> T {
    struct Restore(Option<Scope>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SCOPE.with(|slot| slot.set(self.0));
        }
    }
    let _restore = Restore(SCOPE.with(|slot| slot.replace(Some(scope))));
    write()
}

/// The key a code is written in words under now, or `None` to write its number.
pub(crate) fn words_key() -> Option<HubKey> {
    if !EDGE.load(Ordering::Relaxed) {
        return None;
    }
    let scope = SCOPE.with(Cell::get);
    debug_assert!(scope.is_some(), "a display edge wrote a code outside both scopes");
    match scope {
        Some(Scope::Words(key)) => Some(key),
        Some(Scope::Wire) => None,
        None => {
            MISSED.fetch_add(1, Ordering::Relaxed);
            None
        }
    }
}
