use std::assert_matches;
use std::net::TcpListener;

use vike_hub_protocol::frame::write_frame;
use vike_marketdata::{L2BookLevel, TickTrade};

use super::*;
use vike_model::StreamLabel;

fn parse_of(args: &[&str]) -> Result<Args, args::Stop> {
    parse(&args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>(), None)
}

/// `--help` for one verb (or the group, for no verb), as an operator reads it: the page `clap`
/// renders, not a hand-kept copy.
fn help_of(args: &[&str]) -> String {
    let stop = parse_of(args).expect_err("--help is not an Args");
    assert!(stop.is_help(), "{args:?} must be a help request: {stop}");
    stop.text().to_string()
}

fn watch(extra: &[&str]) -> Vec<String> {
    let mut v = vec!["watch".to_string(), "binance:BTCUSDT".to_string()];
    v.extend(extra.iter().map(|s| (*s).to_string()));
    v
}

fn spec(lane: StreamLabel, depth: Option<u16>) -> MarketDataSpec {
    MarketDataSpec { venue: "binance".into(), symbol: "BTCUSDT".into(), lane, depth_levels: depth }
}

fn snapshot() -> BookSnapshot {
    BookSnapshot {
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        tick_size: 0.1,
        bids: vec![L2BookLevel::new(100.2, 3.0), L2BookLevel::new(100.1, 5.0)],
        asks: vec![L2BookLevel::new(100.3, 2.0)],
        venue_timestamp: 1_700_000_000_000,
        venue_sequence: 42,
        sequence: 7,
    }
}

fn row(frame: &MarketDataFrame) -> serde_json::Value {
    serde_json::from_str(&jsonl_row(frame)).expect("every row is one JSON document")
}

/// **ONE FACT, ONE SPELLING**: which verb emits ROWS is `crate::cmd::data`'s
/// [`super::super::ROW_VERB`], rendered by BOTH `--format` rosters.
///
/// ⚠ **The two copies had drifted and this is what stops them doing it again.** This group's
/// roster said `(P4)` — the surface design's §11 phase table — while the sibling one module over
/// said `(P2)` three times, about the same verb, on the same plane: `data history ls --format csv`
/// answered "same verb, same phase (P2)" and `data realtime watch … --format csv` answered
/// "`data history get` (P4)", and nothing compared them.
///
/// ⚠ **The PHASE left the fact when the verb SHIPPED, and this test's control changed with
/// it.** It used to assert the spelling contained `"(P"`, so that a const which lost its phase
/// could not leave the case passing on the verb name alone. That control is now the OPPOSITE:
/// a refusal naming a phase would send an operator to a plan instead of to a command line they
/// can run, which is the same defect the `(P2)` spelling had in the other direction.
#[test]
fn the_row_verbs_name_is_one_spelling_on_both_planes() {
    let here = parse_render("csv").expect_err("a frame is not a row");
    assert!(
        here.contains(super::super::ROW_VERB),
        "this group must RENDER the plane's spelling rather than type one: {here}"
    );
    // ...and the sibling group's refusal for the same value, reached through ITS own parser, so
    // a verb name typed into either message reddens here.
    let there = super::super::parse_format("csv").expect_err("designed, not built");
    assert!(there.contains(super::super::ROW_VERB), "{there}");
    // The anti-vacuity control, both directions: the spelling is a COMMAND LINE — it names the
    // verb, and it names no phase.
    assert!(
        super::super::ROW_VERB.contains("data history get"),
        "the one spelling names the verb: {}",
        super::super::ROW_VERB
    );
    assert!(
        !super::super::ROW_VERB.contains("(P"),
        "…and no longer a PHASE, because the verb ships: {}",
        super::super::ROW_VERB
    );
}

#[path = "tests/bound.rs"]
#[cfg(test)]
mod bound;
#[path = "tests/disclosures.rs"]
#[cfg(test)]
mod disclosures;
#[path = "tests/grammar.rs"]
#[cfg(test)]
mod grammar;
#[path = "tests/rendering.rs"]
#[cfg(test)]
mod rendering;
#[path = "tests/status.rs"]
#[cfg(test)]
mod status;
