//! **The order-id goldens' transcript** (plan D, N5″-4 phase 1): what this bridge makes of an order id, written one line
//! at a time and held against a committed fixture under `tests/fixtures/order_id_goldens/`, byte for byte.
//!
//! The FIXTURE is the golden: the translation of the bridge's id handling from text to `vike_model::OrderIdKey` must
//! leave every fixture unedited (the drivers beside it may follow a signature, never a case or a line). Each event or
//! report is written as its own serde JSON (the form the core and the journal read), never through a `serde_json::Value`
//! (whose key order hangs on a feature). A clock stamp (a whole number after a key within a day of the run's own
//! clock) reads `"<now>"`; every other stamp is the case's own, so a case states its stamps far from today.
//!
//! A mismatch prints the whole transcript between `BEGIN ORDER-ID GOLDEN <name>` and `END ORDER-ID GOLDEN <name>`: that
//! text is what the fixture held when it was first written from today's behaviour.

use vike_model::events::Event;

/// One golden's lines, in the order the cases wrote them.
#[derive(Default)]
pub(crate) struct Transcript(String);

impl Transcript {
    /// Open a case: a blank line between cases, then `== <name>`.
    pub(crate) fn case(&mut self, name: &str) {
        if !self.0.is_empty() {
            self.0.push('\n');
        }
        self.0.push_str("== ");
        self.0.push_str(name);
        self.0.push('\n');
    }

    /// One line of the case, its clock stamps normalized.
    pub(crate) fn say(&mut self, line: &str) {
        self.0.push_str(&normalized(line));
        self.0.push('\n');
    }

    /// `<what> <json>`: one value as serde writes it.
    pub(crate) fn json(&mut self, what: &str, serialized: serde_json::Result<String>) {
        let json = serialized.expect("every pinned value serializes");
        self.say(&format!("{what} {json}"));
    }

    /// Every event `evs` holds, one `<what> <json>` line each, or `<what> (none)`: each order key written as its text in
    /// the process's test table (`vike_order_sessions::test_support::table`).
    pub(crate) fn events(&mut self, what: &str, evs: &[Event]) {
        if evs.is_empty() {
            self.say(&format!("{what} (none)"));
        }
        for event in evs {
            self.json(what, serialized(event));
        }
    }

    /// Hold the transcript against `golden` (the fixture's text; a checkout's CRLF reads as LF).
    pub(crate) fn assert_matches(&self, name: &str, golden: &str) {
        let want = golden.replace("\r\n", "\n");
        assert!(
            self.0 == want,
            "the order-id golden `{name}` changed; today's transcript:\nBEGIN ORDER-ID GOLDEN {name}\n{}END ORDER-ID \
             GOLDEN {name}",
            self.0
        );
    }
}

/// `event` as serde writes it, its order key as its text in the process's test table.
pub(crate) fn serialized(event: &Event) -> serde_json::Result<String> {
    let table = vike_order_sessions::test_support::table();
    vike_model::orders::client_id::with_order_table(&table, || serde_json::to_string(event))
}

/// How near the run's own clock a stamp must be to be the clock's: a day either side.
const NOW_WINDOW_MS: i64 = 86_400_000;

/// `line` with every clock stamp (a whole number right after `":` within [`NOW_WINDOW_MS`] of now) written `"<now>"`.
fn normalized(line: &str) -> String {
    let now = vike_model::now_ms();
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find("\":") {
        let (head, tail) = rest.split_at(at + 2);
        out.push_str(head);
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        let stamp = tail[..digits].parse::<i64>().ok();
        if stamp.is_some_and(|ms| (ms - now).abs() < NOW_WINDOW_MS) {
            out.push_str("\"<now>\"");
            rest = &tail[digits..];
        } else {
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

#[test]
fn only_a_clock_stamp_is_normalized() {
    let now = vike_model::now_ms();
    assert_eq!(
        normalized(&format!(
            r#"{{"timestamp":{now},"ts":42,"opened":1678881600000,"qty":1000.0,"id":"{now}"}}"#
        )),
        format!(
            r#"{{"timestamp":"<now>","ts":42,"opened":1678881600000,"qty":1000.0,"id":"{now}"}}"#
        )
    );
}
