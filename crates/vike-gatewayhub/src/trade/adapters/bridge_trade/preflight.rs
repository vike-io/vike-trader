//! The per-read preflight verbs (plan, clock, credential, network) and the quiet arming table.

use super::*;

impl TradeLaneBridge {
    /// **The preflight's venue lists**: the declared clock risk of each venue in `clock_venues` that
    /// has a wired clock endpoint, how many of them there are (they buy time budget), and the venues
    /// a credential read was built for. Builds the credential probes [`TradeLaneBridge::authed_read`] then
    /// answers from.
    pub fn preflight_plan(&self, clock_venues: &[Venue]) -> PreflightPlan {
        // The credential probes are built FIRST, as the preflight always did: a ctrader probe is
        // lazy, an alpaca/binance one eager, and the tier interlock logs here.
        let probes = authed_read_probes(
            self.registry,
            &self.vars,
            Some(self.snapshot()),
            self.fx_clock.as_ref(),
        );
        // The CREDENTIAL leg's list IS the authed-readable set (the startup module doc's INVARIANT).
        let mut credential_venues: Vec<String> = probes.keys().cloned().collect();
        credential_venues.sort();
        let clock_risks = clock_risks(self.registry, clock_venues);
        // The budget is DERIVED from how many venues are actually READ (only wired ones buy time).
        let wired_clock_reads = clock_venues
            .iter()
            .filter(|v| {
                matches!(
                    server_time::clock_declaration(self.registry, v.word()),
                    Some(ClockDeclaration::Wired { .. })
                )
            })
            .count();
        *self.credential_reader.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(Box::new(authed_read_probe(probes)));
        PreflightPlan { clock_risks, wired_clock_reads, credential_venues }
    }

    /// ONE venue clock read as an ABSOLUTE epoch-ms stamp, bounded (a wedged name resolution is
    /// abandoned at `CLOCK_PROBE_TIMEOUT`); the gaps are the preflight's four outcomes.
    pub fn server_time_ms(&self, venue: &str, tier: AccountTier) -> Result<i64, ServerTimeGap> {
        bounded_server_time_ms(self.registry, venue, &self.vars, tier, &self.snapshot)
    }

    /// ONE bounded credential read (a cheap authenticated balance fetch, retried once after an
    /// ANSWERED error, never after a silence) for a venue [`TradeLaneBridge::preflight_plan`] listed.
    pub fn authed_read(&self, venue: &str) -> Result<(), CredentialGap> {
        let guard = self.credential_reader.lock().unwrap_or_else(PoisonError::into_inner);
        match guard.as_ref() {
            Some(read) => read(venue),
            None => {
                Err(CredentialGap::Rejected(format!("no credential probe was planned for {venue}")))
            }
        }
    }

    /// ONE clock read of `venue` as the wire's leg: the reading with the daemon's clock at its end and the
    /// round trip, or the reason there is none. Only a venue whose default account would start a venue
    /// client is read (its row states a tier); one that states none is `NotChecked`.
    pub(super) fn clock_leg_of(&self, venue: Venue) -> PreflightLegWire {
        let read_started = vike_model::now_ms();
        let read = match vike_config::account_arming::venue_tier(
            Some(&self.snapshot().accounts),
            venue.word(),
        ) {
            Some(tier) => self.server_time_ms(venue.word(), tier),
            None => Err(ServerTimeGap::NotChecked(
                "the account does not run: no account row states its tier",
            )),
        };
        let read_ended = vike_model::now_ms();
        let rtt_ms = u64::try_from(read_ended.saturating_sub(read_started)).unwrap_or(0);
        clock_result(venue, read, read_ended, rtt_ms)
    }

    /// ONE credential read of `venue` as the wire's leg (the default account's: the probes are built for
    /// it alone). The probes are built first when no plan was asked since this lane started, so a read
    /// never answers "no probe was planned" for a venue that has one.
    pub(super) fn credential_leg_of(&self, venue: Venue) -> PreflightLegWire {
        let planned =
            self.credential_reader.lock().unwrap_or_else(PoisonError::into_inner).is_some();
        // A credential read of an FX venue is a login, and none is made while the FX market is closed: a WARN that
        // never demotes, never a FAIL (owner ruling 2026-11-13).
        if let Some(words) = self.fx_closed_words(venue.word()) {
            let detail = format!("not read: {words}");
            return credential_result(
                venue,
                AccountLabel::Default,
                Err(CredentialGap::Unanswered { waited_ms: 0, detail }),
            );
        }
        if !planned {
            let _ = self.preflight_plan(&[]);
        }
        credential_result(venue, AccountLabel::Default, self.authed_read(venue.word()))
    }

    /// The network liveness reading the preflight's network leg shows: a probe is spawned, waited on
    /// for a bounded first round, read and dropped.
    pub fn net_reading(&self) -> NetReading {
        let thread = spawn_net_probe(DEFAULT_NET_PROBE_WAIT);
        let reading = net_reading_of(&thread.handle());
        // Signals stop without joining — see `NetProbeThread`'s `Drop` doc.
        drop(thread);
        reading
    }

    /// **Let each bridge speak for the accounts of `venue` the fan-out will never start** (a stored
    /// key set that is unused or incomplete), once over rows already computed; it cannot change which
    /// account starts. `TradeLane` has no verb for it: [`TradeLane::arming_table`] says it, once per
    /// process, for every roster venue.
    pub fn report_not_running(&self, venue: &str, rows: &[ArmingAccount]) {
        contract::report_not_running_accounts(
            self.registry,
            venue,
            rows,
            &self.vars,
            Some(self.snapshot()),
        );
    }

    /// **The arming table without the not-running report**: what [`TradeLane::arming_table`] serves,
    /// minus the once-per-process lines the bridges say about accounts that will not start. For a
    /// caller that says those itself at its own place in the sequence (the in-process roster tests).
    #[must_use]
    pub fn arming_table_quiet(&self) -> ArmingTableWire {
        let mut table = arming::arming_table(self.registry, &self.vars, self.snapshot());
        table.key_changed = self.started_keys.changed(&self.snapshot().accounts);
        table.start_inputs =
            self.started_keys.start_inputs(&table.rows, self.snapshot(), &self.vars);
        table
    }

    /// The arming rows (`ArmingAccount` plus the book) of every roster venue, preflight stop NOT applied.
    #[must_use]
    pub fn arming_rows(&self) -> Vec<(ArmingAccount, Option<vike_model::BookId>)> {
        arming::arming_rows(self.registry, &self.vars, self.snapshot())
    }

    /// Say, once per process, what each bridge has to say about accounts that will not start. The
    /// tradehub's fan-out said it once per assembly, from the same rows; with the venue half in the
    /// daemon, the first arming table it serves is the nearest equivalent.
    pub(super) fn say_not_running_once(&self) {
        if self.not_running_said.swap(true, Ordering::SeqCst) {
            return;
        }
        let rows = self.arming_rows();
        for venue in vike_model::VENUES {
            let venue_rows: Vec<ArmingAccount> = rows
                .iter()
                .filter(|(r, _)| r.venue.word() == *venue)
                .map(|(r, _)| r.clone())
                .collect();
            self.report_not_running(venue, &venue_rows);
        }
    }
}
