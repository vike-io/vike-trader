use super::*;
use crate::cmd::trade::help_of;
use crate::exit::Exit;
use vike_tradehub_client::wire::CommandWire;

/// `trade order <args…>` read through the plane's one parser; a `Stop` is a refusal (or help).
fn parsed(args: &[&str]) -> Result<OrderVerb, args::Stop> {
    let argv = std::iter::once("order").chain(args.iter().copied()).map(String::from);
    match crate::cmd::trade::parse(argv)?.sub {
        Some(crate::cmd::trade::Sub::Order { verb }) => Ok(verb),
        other => panic!("`trade order` did not read as the order group: {other:?}"),
    }
}

/// `trade order ls <args…>`, through the parser and `ls`'s own rules.
fn ls(args: &[&str]) -> Result<selector::LsArgs, String> {
    let line: Vec<&str> = std::iter::once("ls").chain(args.iter().copied()).collect();
    match parsed(&line).map_err(|stop| stop.to_string())? {
        OrderVerb::Ls(cmd) => cmd.into_args(None),
        other => unreachable!("`ls` read as {other:?}"),
    }
}

fn submit_of(argv: &[&str]) -> Verb {
    parse_submit_args(argv).unwrap_or_else(|e| panic!("{argv:?}: {}", e.message))
}

fn request_of(argv: &[&str]) -> OrderRequestWire {
    match submit_of(argv) {
        Verb::Submit(o) => o,
        other => panic!("expected a Submit, got {other:?}"),
    }
}

#[path = "order_tests/after_reason.rs"]
#[cfg(test)]
mod after_reason;
#[path = "order_tests/attributes.rs"]
#[cfg(test)]
mod attributes;
#[path = "order_tests/bracket.rs"]
#[cfg(test)]
mod bracket;
#[path = "order_tests/grammar.rs"]
#[cfg(test)]
mod grammar;
#[path = "order_tests/lifetime.rs"]
#[cfg(test)]
mod lifetime;
#[path = "order_tests/triggers.rs"]
#[cfg(test)]
mod triggers;
