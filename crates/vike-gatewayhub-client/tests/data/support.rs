//! The helpers more than one `data` member shares, compiled once in the group binary (`tests/data.rs`).

use std::sync::Arc;
use std::time::Duration;

use vike_data::{DataClientSink, RecordingSink};
use vike_gatewayhub_client::client::GatewayLink;
use vike_gatewayhub_client::opener::StreamOpenerGateway;
use vike_log::poll::wait_until;
use vike_market_stream::market::DataClientStream;

/// A real `DataClientStream` for `binance` over `link` whose first session is OPEN, and the recording sink it
/// delivers into. The engine lets a fresh client's first `subscribe_*` (and `set_delivery`) wait for the dial in
/// flight only a bounded time (`crates/vike-market-stream/src/market.rs`'s `first_dial_wait`) and then answers a
/// transient `NotNow` ("not dialled yet"), by design: the broker's mutex is never held on a stalled dial. A test
/// whose subject is not the first dial waits for the session itself, an event, and races no bound at all.
pub(crate) fn client(link: GatewayLink) -> (DataClientStream, Arc<RecordingSink>) {
    let (c, sink) = fresh_client(link);
    assert!(wait_until(Duration::from_secs(8), || c.is_up()), "the first session never opened");
    (c, sink)
}

/// As [`client`], returned at once: its first dial may still be in flight.
pub(crate) fn fresh_client(link: GatewayLink) -> (DataClientStream, Arc<RecordingSink>) {
    let sink = Arc::new(RecordingSink::default());
    let dyn_sink: Arc<dyn DataClientSink> = sink.clone();
    (
        DataClientStream::new(StreamOpenerGateway::new(link), "binance", dyn_sink)
            .expect("the reader thread"),
        sink,
    )
}
