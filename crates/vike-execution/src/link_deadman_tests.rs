//! The link dead-man's latch (`DeadManLink`) unit-tested alone: one link, per source, a window's life, the venue halt.

use super::*;

fn config(grace_ms: u64, venues: &[&str]) -> DeadManLinkConfig {
    DeadManLinkConfig {
        grace: Duration::from_millis(grace_ms),
        action: DeadManAction::CancelAllAndHalt,
        venues: venues.iter().map(|v| Venue::from_word(v).expect("a venue's word")).collect(),
        clock: None,
    }
}

fn latch(grace_ms: u64, venues: &[&str]) -> DeadManLink {
    DeadManLink::new(&config(grace_ms, venues))
}

/// No venue is idle: every armed venue's windows count (every core but a price-only one).
fn none() -> Vec<Venue> {
    Vec::new()
}

/// `check` reduced to the `(venue, symbol)` keys as words, in order, one per tripped WINDOW.
fn keys(dm: &mut DeadManLink, now_ms: i64) -> Vec<(String, String)> {
    dm.check(now_ms, &none())
        .into_iter()
        .map(|t| (t.venue.word().to_string(), t.symbol.to_string()))
        .collect()
}

/// `check` reduced to `(venue, symbol, source)`, the names as words.
fn trips(dm: &mut DeadManLink, now_ms: i64) -> Vec<(String, String, DeadManLinkSource)> {
    dm.check(now_ms, &none())
        .into_iter()
        .map(|t| (t.venue.word().to_string(), t.symbol.to_string(), t.source))
        .collect()
}

#[path = "link_deadman_tests/one_link.rs"]
#[cfg(test)]
mod one_link;

#[path = "link_deadman_tests/per_source.rs"]
#[cfg(test)]
mod per_source;

#[path = "link_deadman_tests/window_life.rs"]
#[cfg(test)]
mod window_life;

#[path = "link_deadman_tests/venue_halt.rs"]
#[cfg(test)]
mod venue_halt;
