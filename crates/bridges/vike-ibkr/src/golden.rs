//! **The order-id goldens' transcript** (plan D's N5″-4, Phase 1): a scenario run through the real exec loop, step by
//! step, as ONE text: what each step wrote to the venue (`> …`) and the venue events it produced (`< …`, each
//! [`Event`](vike_model::events::Event)'s `Debug`), checked against the golden the test states. The goldens pin
//! today's order-id handling byte for byte, so the keyed rework after them (`OrderIdKey` inside, text only at the
//! venue) must leave every one as it is.
//!
//! A run of 12 or more digits (a wall-clock epoch-ms stamp) reads `<ms>`. A step waits for as many events as its golden
//! lists ([`EVENTS_WITHIN`]), then for a quiet ([`QUIET`]) in which any further event is still heard, so an extra one
//! fails too. A step the golden does not state yet waits a longer quiet ([`CAPTURE_QUIET`], past a 2 s resync), and a
//! failed check prints the whole transcript, paste-ready. An event's order key reads as the text it names, rendered by
//! the process's test table (`vike_order_sessions::test_support::table`, the one the test doors build on): the golden
//! pins the id the venue saw, not the key's numbers. Test-only.

use std::time::{Duration, Instant};

use vike_execution::Ingest;
use vike_model::events::Event;

/// How long a step waits for the events its golden lists.
pub const EVENTS_WITHIN: Duration = Duration::from_secs(10);
/// The quiet after the last event of a step in which a further one is still heard.
pub const QUIET: Duration = Duration::from_millis(500);
/// The quiet of a step the golden does not state: long enough for a cancel's read back (`CANCEL_READ_AFTER`, 2 s).
pub const CAPTURE_QUIET: Duration = Duration::from_secs(4);

/// A scenario's transcript, checked against its golden by [`Transcript::check`].
pub struct Transcript {
    golden: &'static str,
    lines: Vec<String>,
}

impl Transcript {
    /// An empty transcript, to be checked against `golden` (one line per entry; blank lines and indentation ignored).
    pub fn new(golden: &'static str) -> Self {
        Self { golden, lines: Vec::new() }
    }

    /// Opens the step `name`, unique in the scenario.
    pub fn step(&mut self, name: &str) {
        self.lines.push(format!("# {name}"));
    }

    /// What the step wrote to the venue (its trailing whitespace dropped, as the golden's lines are trimmed).
    pub fn wrote(&mut self, wire: &str) {
        self.lines.push(format!("> {}", masked(wire.trim_end())));
    }

    /// The venue events of the step, read off `next` (an ingest lane's `|| rx.try_recv().ok()`).
    pub fn heard(&mut self, mut next: impl FnMut() -> Option<Ingest>) {
        let (want, quiet) = self.golden_events().map_or((0, CAPTURE_QUIET), |n| (n, QUIET));
        let began = Instant::now();
        let (mut heard, mut last) = (0, began);
        loop {
            if let Some(ingest) = next() {
                if let Some(event) = ingest.venue_event() {
                    self.lines.push(format!("< {}", masked(&in_text(event))));
                    heard += 1;
                    last = Instant::now();
                }
                continue;
            }
            let now = Instant::now();
            if (heard >= want && now - last >= quiet) || now - began >= EVENTS_WITHIN + quiet {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Fails unless the transcript is the golden, printing the transcript paste-ready.
    pub fn check(&self) {
        let actual = self.lines.join("\n");
        assert!(
            actual == self.golden_lines().join("\n"),
            "the order-id transcript is not its golden; the transcript, paste-ready:\n{actual}\n"
        );
    }

    fn golden_lines(&self) -> Vec<&'static str> {
        self.golden.lines().map(str::trim).filter(|l| !l.is_empty()).collect()
    }

    /// How many events the golden lists for the step opened last, `None` when it does not state the step.
    fn golden_events(&self) -> Option<usize> {
        let step = self.lines.iter().rev().find(|l| l.starts_with("# "))?;
        let mut lines = self.golden_lines().into_iter().skip_while(|l| l != step);
        lines.next()?;
        Some(lines.take_while(|l| !l.starts_with("# ")).filter(|l| l.starts_with("< ")).count())
    }
}

/// `event`'s `Debug` with its order key (every place it appears: a partial fill names it twice) read as its text's
/// `Debug`, as the `OrderClientId` it was printed.
fn in_text(event: &Event) -> String {
    let debug = format!("{event:?}");
    match event.order_client_id() {
        Some(key) => debug.replace(
            &format!("{key:?}"),
            &format!("{:?}", vike_order_sessions::test_support::table().render(*key)),
        ),
        None => debug,
    }
}

/// `text` with every run of 12 or more digits (a wall-clock epoch-ms stamp) read `<ms>`.
pub fn masked(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut digits = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        out.push_str(if digits.len() >= 12 { "<ms>" } else { &digits });
        digits.clear();
        out.push(c);
    }
    out.push_str(if digits.len() >= 12 { "<ms>" } else { &digits });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_is_masked_and_an_id_is_not() {
        assert_eq!(
            masked("Fill { order_id: 1911375756, timestamp: 1765000000123 }"),
            "Fill { order_id: 1911375756, timestamp: <ms> }"
        );
        assert_eq!(masked("ts 1765000000123"), "ts <ms>");
    }

    #[test]
    fn a_step_waits_for_the_events_its_golden_lists() {
        let mut t = Transcript::new("# a\n> w\n< e1\n< e2\n# b\n");
        t.step("a");
        assert_eq!(t.golden_events(), Some(2));
        t.step("b");
        assert_eq!(t.golden_events(), Some(0));
        t.step("c");
        assert_eq!(t.golden_events(), None, "a step the golden does not state");
    }
}
