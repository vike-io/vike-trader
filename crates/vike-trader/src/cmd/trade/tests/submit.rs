//! Why a write is refused, the REPL's order grammar, and the unsizeable orders all three refuse.

use super::*;

fn submit(v: Verb) -> OrderRequestWire {
    match v {
        Verb::Submit(o) => o,
        other => panic!("expected Submit, got {other:?}"),
    }
}

#[path = "submit/first_line.rs"]
#[cfg(test)]
mod first_line;
#[path = "submit/repl_grammar.rs"]
#[cfg(test)]
mod repl_grammar;
#[path = "submit/repl_verbs.rs"]
#[cfg(test)]
mod repl_verbs;
#[path = "submit/trigger_and_account.rs"]
#[cfg(test)]
mod trigger_and_account;
#[path = "submit/unsizeable.rs"]
#[cfg(test)]
mod unsizeable;
#[path = "submit/writes_disabled.rs"]
#[cfg(test)]
mod writes_disabled;
