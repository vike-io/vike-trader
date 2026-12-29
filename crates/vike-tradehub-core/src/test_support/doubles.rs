//! The venue-client doubles the fold's tests hand an engine, here and in the gatewayhub's venue-half unit
//! tests: a client that does nothing ([`NoopClient`]) and a reconcile client with nothing to report
//! ([`EmptyReconcile`], or [`crate::empty_report_fetches`] inside a client that answers ONE optional fetch
//! itself). A planted `VenueAdapter` stays beside its test, since each scripts its own defect.

/// An `ExecutionClient` whose `submit` and `cancel` do nothing: a live outcome's client where the
/// test judges the fold, never an order.
pub struct NoopClient;
impl vike_execution::ExecutionClient for NoopClient {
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
}

/// The three report fetches every `ReconcileClient` must spell, each answering `Ok(vec![])`. A test
/// client that answers one OPTIONAL fetch itself (`fetch_balance`, `fetch_commission_rates`) invokes this
/// inside its `impl` block and spells only that method.
#[macro_export]
macro_rules! empty_report_fetches {
    () => {
        fn fetch_order_status_reports(
            &self,
            _since: i64,
        ) -> Result<Vec<vike_model::OrderStatusReport>, String> {
            Ok(vec![])
        }
        fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<vike_model::FillReport>, String> {
            Ok(vec![])
        }
        fn fetch_position_status_reports(
            &self,
        ) -> Result<Vec<vike_model::PositionStatusReport>, String> {
            Ok(vec![])
        }
    };
}

/// A `ReconcileClient` with no reports; every optional fetch keeps the trait's `Ok(None)` default.
pub struct EmptyReconcile;
impl vike_execution::recon::ReconcileClient for EmptyReconcile {
    crate::empty_report_fetches!();
}
