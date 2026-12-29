//! The unit-test pins every venue's live market feed shares, written once (test-support only). Each
//! venue keeps its `#[test]` and hands in its facts, so every venue stays proven and only the
//! assertions are shared: the declared refusals, the br7 subscribe-ack watchdog on the venue's real
//! pump row and the `mark_streams` knob's declared default (decision 0095).

use vike_data::{DataClient, DataClientError};

use crate::sub_ack::WebsocketSessionSubscribeAck;
use vike_marketdata::Symbol;

/// A feed whose declared row serves no lossless book refuses it.
pub fn refuses_book(mut feeds: impl DataClient, symbol: &str) {
    assert!(matches!(
        feeds.subscribe_book(Symbol::new(symbol)),
        Err(DataClientError::Unsupported(_))
    ));
}

/// The br7 subscribe-ack watchdog on `venue`'s REAL pump row: it trips one ms past the declared
/// window with no ack/data (the attributable error the shared driver returns), not at it, and a
/// confirmed subscribe never trips. The caller first pins that its router reads the venue's ack
/// frame as `FeedFrame::Ack`, the confirm this disarms on.
pub fn ack_watchdog(venue: &str) {
    let sub_ack_timeout = crate::websocket_session::spec::row(venue)
        .ack_timeout
        .unwrap_or_else(|| panic!("{venue} declares the br7 ack watchdog"));
    let timeout_ms = sub_ack_timeout.as_millis() as i64;
    let armed_at = 1_000; // scripted "subscribe sent" wall-clock ms
    let ack = WebsocketSessionSubscribeAck::new(armed_at, timeout_ms);
    assert!(!ack.overdue(armed_at + timeout_ms), "at the deadline, not yet overdue (strict >)");
    assert!(
        ack.overdue(armed_at + timeout_ms + 1),
        "one ms past the {}s window with no ack/data → attributable error",
        sub_ack_timeout.as_secs()
    );
    let mut acked = WebsocketSessionSubscribeAck::new(armed_at, timeout_ms);
    acked.confirm();
    assert!(!acked.overdue(armed_at + timeout_ms * 100), "a confirmed subscribe never trips");
}

/// The default a feed runs and the one `config show` prints are ONE fact: `charter_on` is
/// `venue.<venue>.mark_streams`'s declared default.
pub fn charter_default_is_declared(venue: &str, charter_on: bool) {
    let declared =
        vike_venues::venue_fields::venue_field(venue, &vike_venues::venue_fields::MARK_STREAMS)
            .expect("declared")
            .default;
    assert_eq!(charter_on, declared == "1", "declared {declared:?}");
}
