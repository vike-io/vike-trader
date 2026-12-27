//! The real session: `IbkrApiSession` over `ibapi`'s blocking client, and the bounded read of a snapshot to its end.

use super::*;

// ---- the real session ----------------------------------------------------------------------------

impl Notices for NoticesSocket {
    fn next(&mut self) -> Option<(i32, String)> {
        std::iter::from_fn(|| self.0.try_next()).find_map(notice_code)
    }
}

impl IbkrApiSessionClient {
    pub(super) fn new(client: Client, notices: NoticeStream) -> Self {
        Self(Arc::new(client), Mutex::new(Some(notices)))
    }
}

impl IbkrApiSession for IbkrApiSessionClient {
    fn notices(&self) -> Option<Box<dyn Notices>> {
        let taken = self.1.lock().unwrap_or_else(PoisonError::into_inner).take();
        taken.map(|n| Box::new(NoticesSocket(n)) as Box<dyn Notices>)
    }

    fn connected(&self) -> bool {
        self.0.is_connected()
    }

    fn close(&self) {
        self.0.disconnect();
    }

    fn local_next_order_id(&self) -> i32 {
        self.0.next_order_id()
    }

    fn next_valid_order_id(&self) -> Result<i32, String> {
        self.0.next_valid_order_id().map_err(|e| e.to_string())
    }

    fn submit_order(
        &self,
        order_id: i32,
        contract: &Contract,
        order: &Order,
    ) -> Result<(), String> {
        self.0.submit_order(order_id, contract, order).map_err(|e| e.to_string())
    }

    fn cancel_order(&self, order_id: i32) -> Result<(), String> {
        self.0.cancel_order(order_id).map(drop).map_err(|e| e.to_string())
    }

    fn all_open_orders(&self) -> Result<Box<dyn SnapshotHandle>, String> {
        let subscription = self.0.all_open_orders().map_err(|e| e.to_string())?;
        Ok(self.snapshot(move |step| classify(subscription.next_timeout(step))))
    }

    fn executions(
        &self,
        client_id: i32,
        mut rows: Box<dyn FnMut(OrderUpdate) + Send>,
    ) -> Result<Box<dyn SnapshotHandle>, String> {
        let filter = ExecutionFilter { client_id: Some(client_id), ..Default::default() };
        let subscription = self.0.executions(filter).map_err(|e| e.to_string())?;
        Ok(self.snapshot(move |step| reply_read(subscription.next_timeout(step), &mut *rows)))
    }

    fn order_updates(&self) -> Result<Box<dyn Updates>, String> {
        let stream = self.0.order_update_stream().map_err(|e| e.to_string())?;
        Ok(Box::new(UpdatesSocket(stream)))
    }

    // The parsers are `crate::reconcile::socket`'s, which only the two-backend build compiles.
    #[cfg(feature = "ibkr")]
    fn held_position(&self, contract: &Contract, account: &str) -> Result<f64, String> {
        crate::reconcile::socket::held_on(&self.0, contract, account, HELD_READ_WAIT)
    }

    #[cfg(feature = "ibkr")]
    fn contract_id(&self, contract: &Contract) -> Result<i32, String> {
        let details = self
            .0
            .contract_details(contract)
            .fetch()
            .map_err(|e| format!("ibkr contract details: {e}"))?;
        crate::reconcile::socket::resolve_conid(&details, &contract.symbol.to_string())
    }

    fn lot_size(&self, contract: &Contract) -> Result<Option<f64>, String> {
        let details = self
            .0
            .contract_details(contract)
            .fetch()
            .map_err(|e| format!("ibkr contract details: {e}"))?;
        Ok(lot_of(details.iter().map(|d| d.suggested_size_increment)))
    }
}

impl IbkrApiSessionClient {
    /// A snapshot handle over `read`, which also asks THIS client whether it is still connected: ibapi
    /// answers a read of a subscription whose channel was torn down exactly like one that ended, so an
    /// "end" is only believed while the session is up (review 18, R6).
    pub(super) fn snapshot(
        &self,
        read: impl FnMut(Duration) -> Wait + Send + 'static,
    ) -> Box<dyn SnapshotHandle> {
        let client = Arc::clone(&self.0);
        Box::new(SnapshotRead { read, connected: Arc::new(move || client.is_connected()) })
    }
}

impl Updates for UpdatesSocket {
    fn poll(&mut self, within: Duration) -> Polled {
        loop {
            let began = Instant::now();
            return match self.0.next_timeout(within) {
                Some(Ok(SubscriptionItem::Data(update))) => Polled::Update(Box::new(update)),
                Some(Ok(SubscriptionItem::Notice(n))) => polled_notice(n),
                // ibapi 6 tells this stream that it re-dialled the gateway socket (`Gap::Reconnected`; 5.x told only the
                // notice stream). It carries no row, so it is read past, as 5.x had nothing here to read: the link watch
                // folds the same re-dial off the notice stream (`link_watch::notice_code`).
                Some(Ok(SubscriptionItem::Gap(gap))) => {
                    tracing::warn!(%gap, "ibkr order-update stream: a gap (nothing the venue sent meanwhile is replayed)");
                    continue;
                }
                Some(Err(e)) => Polled::Failed(e.to_string()),
                // `None` is a timeout OR the end of the stream, and ibapi does not say which: a stream
                // that ended answers at once.
                None => {
                    if ended_early(began, within) {
                        Polled::Closed
                    } else {
                        Polled::Idle
                    }
                }
            };
        }
    }
}

/// Whether a `next_timeout(within)` that returned `None` returned before its timeout: the library
/// answers a subscription that has ENDED immediately, so that is how an end is told from a quiet wait.
fn ended_early(began: Instant, within: Duration) -> bool {
    began.elapsed() + Duration::from_millis(5) < within
}

/// One notice of the order-update stream as the pump reads it: the order its `request_id` names (0 when it names
/// none) and IB's own words, code included (`Notice`'s `[code] text`), so a refusal reaches the order as IB said it.
pub(crate) fn polled_notice(n: Notice) -> Polled {
    Polled::Notice { code: n.code, order_id: n.request_id.unwrap_or(0), message: n.to_string() }
}

impl<R: FnMut(Duration) -> Wait + Send> SnapshotHandle for SnapshotRead<R> {
    fn wait(mut self: Box<Self>, within: Duration) -> bool {
        wait_for_end(within, &mut self.read, &*self.connected)
    }
}

/// One read of an `executions()` reply: a row is handed to `rows` as the update the order-update stream carries, then
/// read as a row. ibapi 6 delivers a reply's executions and their commission reports to the request ALONE (5.x copied
/// them onto the order-update stream first), so this is the only way the replay reaches the mapper; the end marker is
/// queued after the waiter returns, so it still comes behind every row.
pub(super) fn reply_read(
    item: Option<Result<SubscriptionItem<Executions>, ibapi::Error>>,
    rows: &mut dyn FnMut(OrderUpdate),
) -> Wait {
    match item {
        Some(Ok(SubscriptionItem::Data(row))) => {
            rows(match row {
                Executions::ExecutionData(e) => OrderUpdate::ExecutionData(e),
                Executions::CommissionAndFeesReport(c) => OrderUpdate::CommissionAndFeesReport(c),
            });
            Wait::Row
        }
        other => classify(other),
    }
}

/// One read of a snapshot subscription, by what it found. `None` is a timeout, the END of the request, or a
/// channel torn down: [`wait_for_end`] tells them apart.
pub(super) fn classify<I, E>(item: Option<Result<I, E>>) -> Wait {
    match item {
        Some(Ok(_)) => Wait::Row,
        Some(Err(_)) => Wait::Failed,
        None => Wait::NoneYet,
    }
}

/// Read a snapshot subscription until it ends, fails, or `within` passes. `read(step)` is one bounded
/// read of at most `step`.
pub(super) fn wait_for_end(
    within: Duration,
    mut read: impl FnMut(Duration) -> Wait,
    connected: impl Fn() -> bool,
) -> bool {
    const STEP: Duration = Duration::from_millis(250);
    let deadline = Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        let step = left.min(STEP);
        let began = Instant::now();
        match read(step) {
            Wait::Row => {}
            Wait::Failed => return false,
            Wait::NoneYet => {
                if ended_early(began, step) {
                    // The library answers a subscription whose channel was torn down exactly like one
                    // that ENDED: only an end seen while the session is still up is an end.
                    return connected();
                }
            }
        }
    }
}
