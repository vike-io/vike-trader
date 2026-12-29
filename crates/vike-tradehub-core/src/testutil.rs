//! The one venue-client double only this crate's unit tests use: [`DetachProbe`]. The shared ones
//! (`NoopClient`, `EmptyReconcile`, `empty_report_fetches!`) are `crate::test_support::doubles`, which the
//! gatewayhub's venue-half unit tests also name.

/// An `ExecutionClient` that records its two teardown phases, in order, into a log the test keeps: what a
/// start the shared tail REFUSED must have called on the client it was handed (`begin_detach`, `detach`).
pub(crate) struct DetachProbe(pub(crate) std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>);
impl vike_execution::ExecutionClient for DetachProbe {
    type Sessions = vike_order_sessions::OrderSessions;

    fn submit(
        &mut self,
        _request: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<vike_order_sessions::OrderSessions>,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &std::sync::Arc<vike_order_sessions::OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn begin_detach(&mut self) {
        self.0.lock().expect("the log").push("begin_detach");
    }
    fn detach(&mut self) {
        self.0.lock().expect("the log").push("detach");
    }
}
