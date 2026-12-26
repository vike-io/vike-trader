//! [`ReconcileClientFxcm`]'s behaviour: the drop order, the attempt that opens it and the reconcile reads it serves.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use vike_bridge_core::reconcile_admitted::ReconcileAdmittedSymbols;
use vike_bridge_core::transport::ErrorKind;
use vike_execution::recon::{ReconcileClient, ReconcileFetchError};
use vike_model::orders::client_id::OrderSessions;
use vike_model::{FillReport, OrderStatusReport, PositionStatusReport};

use crate::account::reads::SessionReads;
use crate::config::FxcmConfig;

use super::port::{Port, Query, Reply, Request};
use super::{
    ReconcileClientFxcm, VENUE, parse_fills, parse_orders, parse_positions, run_session,
    with_open_times,
};

impl Drop for ReconcileClientFxcm {
    fn drop(&mut self) {
        // 0. Leave the registry: the facts lane must not be handed a port whose session is going away.
        if let Some((account, entry)) = self.registered.take() {
            crate::account::reads::unregister(&account, &entry);
        }
        // 1. Drop the sender so `run_session`'s `rx.recv()` fails and the loop leaves — which is
        //    what drops `FxcmSession` and calls `forex_connect_logout`. Joining before this deadlocks.
        self.port.close();
        // 2. THEN wait for that logout to finish, so ForexConnect's own worker threads are stopped
        //    before this process can reach `__cxa_finalize`. See the type doc for the backtrace.
        //    A panicked session thread is reported and otherwise ignored: the caller is already
        //    dropping this client, and there is nothing left to fail.
        if let Some(handle) = self.session.take()
            && handle.join().is_err()
        {
            tracing::warn!(
                venue = VENUE.word(),
                "the fxcm reconcile session thread panicked; its ForexConnect logout may not \
                     have completed"
            );
        }
    }
}

impl ReconcileClientFxcm {
    /// Spawn the dedicated session thread (which logs in) and validate the login with a balance
    /// probe. `None` when the thread failed to spawn, or the probe fails because login failed / no
    /// shim is loaded — reconcile stays unwired for this venue-symbol, exec unaffected (the same
    /// graceful degradation the exec half's own login uses as the live gate). `sessions` is the host's order table
    /// (`AdapterInputs::order_sessions`) the reports' order client ids are parsed into.
    pub fn connect(
        config: &FxcmConfig,
        symbol: &str,
        sessions: Arc<OrderSessions>,
    ) -> Option<ReconcileClientFxcm> {
        Self::open(config, symbol, None, false, crate::account::reads::next_generation(), sessions)
            .ok()
    }

    /// [`Self::connect`] for the account labelled `account` (`""` = the default account): the client also
    /// registers its session's read port in [`crate::account::reads`] under that label, so the gatewayhub's facts lane
    /// can ask this SAME session for the account's currency and the current Offers table (decision 0183)
    /// instead of opening another login. The registration ends when the client is dropped.
    pub fn connect_for(
        config: &FxcmConfig,
        symbol: &str,
        account: &str,
        sessions: Arc<OrderSessions>,
    ) -> Option<ReconcileClientFxcm> {
        Self::open(
            config,
            symbol,
            Some(account),
            false,
            crate::account::reads::next_generation(),
            sessions,
        )
        .ok()
    }

    /// One attempt. `retry`: this is a later attempt of [`reconcile_client_redialing_for`], so a failed
    /// login is a `warn` line (the first failure was the `error`). `generation`: the start's
    /// ([`crate::account::reads::next_generation`]), under which the session registers: a start newer than this one
    /// that registered meanwhile keeps its place, and this client then simply stays unregistered.
    ///
    /// # Errors
    /// The failure's kind: `ErrorKind::Auth` when the venue REFUSED the login credentials (`FxcmError::CredentialsRefused`),
    /// which no retry cures; the failed login's own kind otherwise (`crate::transport::sys::FxcmError::kind`), and
    /// `ErrorKind::Unknown` for a thread that did not start or a probe that failed on a session that opened.
    pub(super) fn open(
        config: &FxcmConfig,
        symbol: &str,
        account: Option<&str>,
        retry: bool,
        generation: u64,
        sessions: Arc<OrderSessions>,
    ) -> Result<ReconcileClientFxcm, ErrorKind> {
        let (tx, rx) = mpsc::channel::<Request>();
        let (failed_tx, failed) = mpsc::channel::<ErrorKind>();
        let owned_config = config.clone();
        // ⚠ The `JoinHandle` is KEPT, not discarded. It used to be `.spawn(…).ok()?`, which left the
        // ForexConnect session thread detached and let the process reach its static destructors
        // while that thread was still inside `forex_connect_logout` — see the SIGSEGV backtrace on
        // [`ReconcileClientFxcm`].
        let session = std::thread::Builder::new()
            .name("fxcm-recon".into())
            .spawn(move || run_session(owned_config, rx, retry, failed_tx))
            .map_err(|_| ErrorKind::Unknown)?;
        let mut client = ReconcileClientFxcm {
            port: Arc::new(Port { tx: Mutex::new(Some(tx)) }),
            session: Some(session),
            symbol: symbol.to_string(),
            registered: None,
            admitted: ReconcileAdmittedSymbols::default(),
            sessions,
        };
        // Probe: a balance query round-trips only if the session thread logged in. A disconnected
        // reply channel (thread already exited) → `Err` → `None`. Mirrors oanda's `/summary` probe.
        if client.query(Query::Balance).is_err() {
            // The thread reports its failed login's kind BEFORE it ends, which is what made the probe fail; a
            // session that opened and failed the probe reported nothing.
            return Err(failed.try_recv().unwrap_or(ErrorKind::Unknown));
        }
        // The session is up. Offer it to the facts lane, and decide the account's currency NOW so that
        // how it is known (the venue's word, or the ruling's assumed USD) is said once, at the start.
        if let Some(account) = account {
            let reads: Arc<dyn SessionReads> = Arc::clone(&client.port) as Arc<dyn SessionReads>;
            match crate::account::reads::register_generation(account, reads, generation) {
                Some(entry) => {
                    if let Err(why) = entry.account_currency() {
                        tracing::warn!(venue = VENUE.word(), "{why}");
                    }
                    client.registered = Some((account.to_string(), entry));
                }
                None => tracing::warn!(
                    venue = VENUE.word(),
                    "fxcm reconcile: the session opened after a NEWER start of this account had already \
                     registered its own, so this one stays unregistered (it reconciles, and is dropped \
                     with its start)"
                ),
            }
        }
        Ok(client)
    }

    /// Send one query to the session thread and block for its reply. `Err` when the session thread is
    /// gone (login failed / no shim / dropped) — the caller (a `fetch_*` method) surfaces it as a
    /// failed pass, never a panic.
    fn query(&self, query: Query) -> Result<Reply, String> {
        self.port.query(query)
    }

    /// A table-snapshot query, unwrapping the [`Reply::Json`] string (a balance reply here is a
    /// protocol bug, surfaced as `Err` rather than silently mis-parsed).
    fn table_json(&self, query: Query) -> Result<String, String> {
        match self.query(query)? {
            Reply::Json(s) => Ok(s),
            Reply::Balance(_) | Reply::Missing(_) | Reply::Subscribed(_) | Reply::Failed(_) => {
                Err("fxcm reconcile: expected a table snapshot, got something else".into())
            }
        }
    }
}

impl ReconcileClientFxcm {
    /// The mounted symbol, then every admitted one: the pairs each pass parses a table body for.
    fn read_symbols(&self) -> Vec<String> {
        std::iter::once(self.symbol.clone()).chain(self.admitted.symbols()).collect()
    }

    /// `parse` over `body` once per symbol this client reads, the reports in that order. The body is read ONCE
    /// (a whole-account snapshot), so no per-symbol read can fail separately: one failure is the whole fetch's. A
    /// symbol no kept row names fails it too (decision 0290): which rows are its is the row's to say, and a report
    /// that read it as flat, or as holding no order, would set the venue's holding against nothing.
    fn parse_each<T>(
        &self,
        body: &str,
        parse: impl Fn(&str, &str) -> Result<Vec<T>, String>,
    ) -> Result<Vec<T>, String> {
        let mut out = Vec::new();
        for symbol in self.read_symbols() {
            crate::instrument::names::wire_name(&symbol).map_err(|why| {
                format!("fxcm recon: {why}, so the orders, fills and position of {symbol} cannot be read")
            })?;
            out.extend(parse(body, &symbol)?);
        }
        Ok(out)
    }
}

impl ReconcileClient for ReconcileClientFxcm {
    /// `_since` is a no-op — the Orders table is the current resting set (see the module doc). The mounted pair's
    /// orders and every admitted pair's.
    fn fetch_order_status_reports(&self, _since: i64) -> Result<Vec<OrderStatusReport>, String> {
        self.parse_each(&self.table_json(Query::Orders)?, |body, symbol| {
            parse_orders(body, symbol, &self.sessions)
        })
    }

    /// `_since` is a no-op — the Trades table is the current open set. Each open trade is one fill,
    /// keyed by the same `trade_id` the live fill lane reports (so the reconcile dedup aligns) and stamped with its
    /// open time from a second read (`with_open_times`). The mounted pair's and every admitted pair's.
    ///
    /// The second read failing does not fail the pass (positions and orders still reconcile): every row is then
    /// unstamped and [`parse_fills`] reports none of them, in words.
    fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<FillReport>, String> {
        let trades = self.table_json(Query::Trades)?;
        let open = self.table_json(Query::OpenTrades);
        let stamped = open.and_then(|open| with_open_times(&trades, &open));
        let body = match stamped {
            Ok(body) => body,
            Err(why) => {
                tracing::warn!(
                    venue = VENUE.word(),
                    "fxcm reconcile: the open trades' times could not be read ({why}), so no fill \
                     row is reported this pass"
                );
                trades
            }
        };
        self.parse_each(&body, |body, symbol| parse_fills(body, symbol, &self.sessions))
    }

    /// The Trades table net-folded per symbol read (the mounted pair, then each admitted one); no matched row
    /// synthesizes a flat row for that symbol (see [`parse_positions`]).
    fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
        self.parse_each(&self.table_json(Query::Trades)?, parse_positions)
    }

    /// The engine admitted `symbol` on demand (any-symbol, decision 0173): every pass reads it too, with the
    /// request shape the mounted pair already uses (the same whole-table read). Idempotent, append-only, bounded
    /// by the engine's own cap, never fetches (it may be called from a thread that must not wait on a venue).
    fn admit_symbol(&self, symbol: &str) {
        self.admitted.admit_logged(symbol, &self.symbol, VENUE.word(), "a pair");
    }

    /// The engine gave `pair` back (decision 0205): the next pass stops listing it as read.
    fn forget_symbol(&self, symbol: &str) {
        self.admitted.forget_logged(symbol, VENUE.word(), "a pair");
    }

    /// The pairs this client reads beyond the mounted one: a CLAIM (an empty list is "told nothing"), because the
    /// whole-table read really spans every symbol it was told.
    fn admitted_symbols(&self) -> Option<Vec<String>> {
        Some(self.admitted.symbols())
    }

    /// The tradable account's home-currency balance (`forex_connect_account`) — the realized cash truth
    /// `recon::diff_balance` reconciles against.
    ///
    /// Its failure is the SDK session's text, so it reads unclassified; only the node logs it.
    fn fetch_balance(&self) -> Result<Option<f64>, ReconcileFetchError> {
        match self.query(Query::Balance).map_err(ReconcileFetchError::unclassified)? {
            Reply::Balance(b) => Ok(Some(b)),
            Reply::Json(_) | Reply::Missing(_) | Reply::Subscribed(_) | Reply::Failed(_) => {
                Ok(None)
            }
        }
    }
}
