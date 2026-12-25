//! The socket reconcile client's reads: its connection kept and paced, the order, fill, position and balance reports
//! fetched over it, and the `ReconcileClient` seam they answer.

use super::*;

impl ReconcileClientIbkrSocket {
    /// Connect to the exec's gateway (`config.host:config.port`) under `config.reconcile_client_id`, require the
    /// login to manage `config.account` ([`require_managed_account`]) and pin `symbol`'s conId with
    /// `contract_details`. Refused: a cpapi config (its reconcile is
    /// `crate::reconcile::cpapi::ReconcileClientIbkrCpapi`, on the CP Gateway session), an unmappable symbol, a
    /// recon client id equal to the exec's or the data connection's ([`require_distinct_reconcile_id`]:
    /// the gateway would refuse the second connection), an unreachable gateway, an account the
    /// login does not manage, and a conId that is absent or not unique. `sessions` is the host's order table every
    /// report's order client id is parsed into.
    pub fn connect(
        config: &IbkrConfig,
        symbol: &str,
        sessions: Arc<OrderSessions>,
    ) -> Result<ReconcileClientIbkrSocket, IbkrError> {
        Self::connect_within(config, symbol, OPEN_DEADLINE, sessions)
    }

    /// [`Self::connect`] with the network half (the dial, `managed_accounts`, `contract_details`: `ibapi`
    /// waits with no timeout of their own) under a `within` bound
    /// (`GatewayGate::dial`); the refusals above it dial nothing and stay unbounded.
    pub(crate) fn connect_within(
        config: &IbkrConfig,
        symbol: &str,
        within: Duration,
        sessions: Arc<OrderSessions>,
    ) -> Result<ReconcileClientIbkrSocket, IbkrError> {
        if config.backend == IbkrBackend::Cpapi {
            return Err(IbkrError::Unsupported(
                "the socket reconcile client does not dial a cpapi config: its reconcile is the \
                 Client Portal one, on the exec's own CP Gateway session"
                    .to_string(),
            ));
        }
        let contract = contract_of_user_name(symbol).map_err(IbkrError::Unsupported)?;
        require_distinct_reconcile_id(config).map_err(IbkrError::Unsupported)?;
        let (config, symbol) = (config.clone(), symbol.to_string());
        // One dial at a time per gateway, spaced after the previous one (`GatewayGate::dial`).
        let gate = gate_for(&format!("{}:{}", config.host, config.port));
        gate.dial("recon connect", within, move || {
            // Refuses an account the login does not manage BEFORE `contract_details` is asked.
            let link = connect_link(&config, &contract.currency)?;
            let details =
                link.client.contract_details(&build_contract(&contract)).fetch().map_err(|e| {
                    IbkrError::Connect(format!("recon contract_details {symbol}: {e}"))
                })?;
            let conid = resolve_conid(&details, &symbol).map_err(IbkrError::Unsupported)?;
            let client = ReconcileClientIbkrSocket {
                conn: Arc::new(Mutex::new(ReconcileConnection {
                    link: Some(Arc::new(link)),
                    pace: Pace::default(),
                    last_err: String::new(),
                })),
                orders_turn: Arc::default(),
                account: config.account.clone(),
                execution_client_id: config.client_id,
                currency: contract.currency.clone(),
                config,
                symbol,
                conid,
                admitted: ReconcileAdmittedSymbols::default(),
                resolved: Mutex::new(HashMap::new()),
                sessions,
            };
            crate::reconcile::venue_read::lend(&client);
            Ok(client)
        })
        .0
    }

    /// The connection now in use, or a re-dial of a lost one when its schedule allows ([`Pace`]).
    pub(super) fn link(&self) -> Result<Arc<ReconcileLink>, String> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        if conn.link.is_none() {
            self.dial(&mut conn)?;
        }
        conn.link.clone().ok_or_else(|| LOST_WORDS.to_string())
    }

    /// The ibapi client of the connection now in use ([`Self::link`]).
    pub(super) fn client(&self) -> Result<Arc<Client>, String> {
        Ok(Arc::clone(&self.link()?.client))
    }

    /// One re-dial of the reconcile connection, through the gate's turn (after the previous dial, spaced by its gap,
    /// bounded by [`OPEN_DEADLINE`]) and on [`Pace`]'s schedule. On `Ok` `conn.link` is the new connection. Not made
    /// while the gate's rebuild schedule of a lost gateway link is armed: that schedule is the link watchdog's.
    pub(super) fn dial(&self, conn: &mut ReconcileConnection) -> Result<(), String> {
        let lost = |why: &str| format!("{LOST_WORDS} ({why})");
        if conn.pace.due(Instant::now()).is_err() {
            return Err(lost(&conn.last_err));
        }
        let gate = gate_for(&format!("{}:{}", self.config.host, self.config.port));
        if gate.permit_data().is_err() {
            return Err(lost("the Gateway has no link to IBKR and its rebuild is on a schedule"));
        }
        let (config, currency) = (self.config.clone(), self.currency.clone());
        let (dialled, _) =
            gate.dial("recon re-dial", OPEN_DEADLINE, move || connect_link(&config, &currency));
        match dialled {
            Ok(link) => {
                conn.pace.dialled(Instant::now(), true);
                conn.last_err.clear();
                conn.link = Some(Arc::new(link));
                tracing::info!(
                    target: "vike_ibkr::reconcile",
                    "reconcile connection re-dialled: a new session, so the account-summary allowance starts again"
                );
                Ok(())
            }
            Err(e) => {
                conn.pace.dialled(Instant::now(), false);
                conn.last_err = e.to_string();
                tracing::warn!(
                    target: "vike_ibkr::reconcile", error = %e,
                    "reconcile connection re-dial failed; reads fail until the next try (1, 2, then 5 minutes)"
                );
                Err(lost(&conn.last_err))
            }
        }
    }

    /// A pass found the summary feed of `spent` with no request left ([`LedgerBalance::spent`]): replace its whole
    /// connection, so the NEXT pass opens the first request of a new session. Does nothing when another pass already
    /// replaced it, when [`Pace`] says a dial is not due yet, or while the gateway's rebuild schedule is armed. The old
    /// client is CLOSED first (IB refuses a second client under an id in use, error 326; `Client::disconnect` ends it
    /// even while a read thread an earlier deadline abandoned still holds the client), and a re-dial that then fails
    /// leaves the client without a connection until [`Self::link`]'s next try.
    fn rebuild_spent(&self, spent: &Arc<ReconcileLink>) {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        if !conn.link.as_ref().is_some_and(|current| Arc::ptr_eq(current, spent)) {
            return;
        }
        let gate = gate_for(&format!("{}:{}", self.config.host, self.config.port));
        if conn.pace.due(Instant::now()).is_err() || gate.permit_data().is_err() {
            return;
        }
        tracing::warn!(
            target: "vike_ibkr::reconcile",
            "reconcile connection: the account-summary allowance of this session is spent; closing it and dialling a new session"
        );
        let old = Arc::clone(&spent.client);
        let closed =
            bounded("recon disconnect", CLOSE_DEADLINE, Some(gate.settling()), move || {
                old.disconnect();
                Ok(())
            });
        if let Err(e) = closed {
            tracing::warn!(target: "vike_ibkr::reconcile", error = %e, "closing the spent reconcile connection did not return in time");
        }
        conn.link = None;
        // The failure, if any, is the next read's to report ([`LOST_WORDS`]); this pass answers its own.
        let _ = self.dial(&mut conn);
    }

    /// The stamp the ledger rows are read under first ([`ledger_account_for`]): `All` on a login that manages only the
    /// configured account, else the account's own number (then the balance is reported as none, by design). The live
    /// smoke reads it to know whether a balance must be there. Empty while the connection is closed for a re-dial.
    pub fn ledger_account(&self) -> String {
        self.link().map(|link| link.balance.ledger_account.clone()).unwrap_or_default()
    }

    /// The executions IB shows THIS connection today, counted per placing client id, with NO
    /// client filter: the read-only probe for the module doc's question 1. A map holding the exec
    /// client id after a fill means a non-master client id sees the exec's executions; a map
    /// holding only other ids (or none) after one means it does not.
    pub fn executions_by_client_id(&self) -> Result<BTreeMap<i32, usize>, String> {
        let filter = ExecutionFilter { account: self.account.clone(), ..Default::default() };
        let rows = self.executions(filter)?;
        let mut seen = BTreeMap::new();
        for row in &rows {
            if let Executions::ExecutionData(ed) = row {
                *seen.entry(ed.execution.client_id).or_insert(0) += 1;
            }
        }
        Ok(seen)
    }

    pub(super) fn executions(&self, filter: ExecutionFilter) -> Result<Vec<Executions>, String> {
        let client = self.client()?;
        let sub = client.executions(filter).map_err(|e| format!("ibkr executions: {e}"))?;
        drain(|t| sub.next_timeout(t), READ_DEADLINE, "executions", EndsBy::Close, |_| false)
            .map_err(|e| e.to_string())
    }

    /// The instruments the next pass reads ([`plan_targets`]): the mounted one, then each admitted one.
    pub(super) fn targets(&self) -> Result<Vec<Target>, String> {
        plan_targets((self.conid, &self.symbol), &self.admitted.symbols(), |symbol| {
            self.conid_of(symbol)
        })
    }

    /// The conId of an admitted `symbol`, asked of the gateway on first use (`admit_symbol` never touches the
    /// network) and kept. Bounded like every read here: `ibapi`'s `contract_details` wait has no timeout of its
    /// own, and the thread of one the deadline won is abandoned.
    fn conid_of(&self, symbol: &str) -> Result<i32, String> {
        let known =
            self.resolved.lock().unwrap_or_else(PoisonError::into_inner).get(symbol).copied();
        if let Some(conid) = known {
            return Ok(conid);
        }
        let contract = contract_of_user_name(symbol)?;
        let (client, asked) = (self.client()?, build_contract(&contract));
        let details =
            bounded(&format!("recon contract_details {symbol}"), READ_DEADLINE, None, move || {
                client
                    .contract_details(&asked)
                    .fetch()
                    .map_err(|e| IbkrError::DataUnavailable(e.to_string()))
            })
            .map_err(|e| e.to_string())?;
        let conid = resolve_conid(&details, symbol)?;
        self.resolved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(symbol.to_string(), conid);
        Ok(conid)
    }
}

impl ReconcileClient for ReconcileClientIbkrSocket {
    /// `_since` is a no-op: `all_open_orders` answers the CURRENTLY open set. ONE account-wide read, parsed
    /// per instrument the pass reads (the mounted one and each admitted one); a symbol that cannot be pinned
    /// fails the whole fetch.
    fn fetch_order_status_reports(&self, _since: i64) -> Result<Vec<OrderStatusReport>, String> {
        let targets = self.targets()?;
        let _turn = self.orders_turn.lock().unwrap_or_else(PoisonError::into_inner);
        let client = self.client()?;
        let sub = client.all_open_orders().map_err(|e| format!("ibkr open orders: {e}"))?;
        let rows =
            drain(|t| sub.next_timeout(t), READ_DEADLINE, "open orders", EndsBy::Close, |_| false)
                .map_err(|e| e.to_string())?;
        Ok(order_reports_for(&rows, &self.account, &targets, &self.sessions))
    }

    /// `_since` is a no-op: IB serves only the current day's executions.
    fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<FillReport>, String> {
        let targets = self.targets()?;
        let filter = ExecutionFilter {
            client_id: Some(self.execution_client_id),
            account: self.account.clone(),
            ..Default::default()
        };
        let rows = self.executions(filter)?;
        Ok(fill_reports_for(
            &rows,
            self.execution_client_id,
            &self.account,
            &targets,
            vike_model::now_ms(),
            &self.sessions,
        ))
    }

    /// Never empty: an absent symbol is the flat row (`parse_socket_position_reports`), one per instrument the
    /// pass reads.
    fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
        let targets = self.targets()?;
        let client = self.client()?;
        let positions = positions_read(&client, READ_DEADLINE)?;
        position_reports_for(&positions, &self.account, &targets)
    }

    /// The engine admitted `symbol` (any-symbol, decision 0173): every later pass reads its orders, fills and
    /// position too, pinned to its conId on the first pass. Idempotent, never touches the network; the list
    /// is bounded by the engine's own cap and keeps the engine's spelling (upper-cased).
    fn admit_symbol(&self, symbol: &str) {
        self.admitted.admit_logged(symbol, &self.symbol, VENUE.word(), "a symbol");
    }

    /// The engine gave `symbol` back (decision 0205): the next pass stops reading it.
    fn forget_symbol(&self, symbol: &str) {
        self.admitted.forget_logged(symbol, VENUE.word(), "a symbol");
    }

    fn admitted_symbols(&self) -> Option<Vec<String>> {
        Some(self.admitted.symbols())
    }

    /// The mounted contract's currency cash (`parse_socket_balance`), read under the stamp the Gateway puts on the
    /// ledger rows (`All`, on a login that manages only this account: `ledger_account_for`), else under the account's own
    /// number: all of it in `LedgerBalance`. **Not reported once the engine holds a
    /// stock quoted in another currency** (`holds_foreign_stock`): the figure is one currency's `CashBalance` row, and a
    /// foreign stock settles in ITS currency's cash, so the cash the ledger counts in (the account's) is no longer
    /// this row alone. Answered `None` ("not reported") BEFORE any read, so the pass folds no balance and raises no
    /// drift, and nothing is spent. The core is venue-free (it adopts a venue's balance for a foreign-quoted ledger,
    /// the owner's ruling of 2026-10-19); this client withholds ITSELF, off the symbols it was told the engine
    /// admitted ([`ReconcileClient::admit_symbol`]).
    ///
    /// **Read from ONE kept `$LEDGER:ALL` subscription** (`crate::reconcile::summary`), not a request per pass: the
    /// Gateway answered a burst of `[322] Maximum number of account summary requests exceeded` at its nightly `[1102]`
    /// for as many requests as the connection had ever made, and it allows a SESSION two requests in all, a cancelled
    /// one included. The first pass opens it (and waits for its dump); every later pass folds what IB pushed meanwhile
    /// and answers at once, however quiet the account. While the figure is withheld the subscription is kept and
    /// folded, never cancelled. A session whose two requests are spent is replaced by a new connection
    /// (`rebuild_spent`), after the pass that found it spent.
    ///
    /// Its failure is the socket session's text, so it reads unclassified; only the node logs it.
    fn fetch_balance(&self) -> Result<Option<f64>, ReconcileFetchError> {
        let link = self.link().map_err(ReconcileFetchError::unclassified)?;
        let got = link.balance.fetch(&self.admitted.symbols());
        // A session with no summary request left can serve no balance again (`SPENT_WORDS`): replace the connection,
        // so the NEXT pass opens the first request of a new session. This pass has no figure either way.
        if got.is_err() && link.balance.spent() {
            self.rebuild_spent(&link);
        }
        got.map_err(ReconcileFetchError::unclassified)
    }
}
