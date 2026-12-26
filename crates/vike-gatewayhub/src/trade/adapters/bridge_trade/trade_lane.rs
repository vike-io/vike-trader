//! `impl TradeLane for TradeLaneBridge`: the verbs the sessions drive, over wire values.

use super::*;

/// The wire's venue lists for a plan: each wired venue's risk class WITH the bridge's remedy sentence
/// (the thresholds are the tradehub's judgement over the class, never the daemon's).
fn lists_of(plan: &PreflightPlan) -> PreflightPlanWire {
    PreflightPlanWire {
        clock_risks: plan
            .clock_risks
            .iter()
            .map(|(venue, risk)| {
                (
                    venue.clone(),
                    ClockRiskInfoWire { class: *risk, remedy: risk.remedy().to_string() },
                )
            })
            .collect(),
        wired_clock_reads: u32::try_from(plan.wired_clock_reads).unwrap_or(u32::MAX),
        credential_venues: plan.credential_venues.clone(),
    }
}

impl TradeLane for TradeLaneBridge {
    fn venues(&self) -> Vec<Venue> {
        self.registry
            .iter()
            .filter(|row| matches!(row, VenueAdapterRow::Adapter(_)))
            .map(VenueAdapterRow::venue)
            .collect()
    }

    fn account_tier(&self, account: AccountRef) -> Result<AccountTier, ArmingBlock> {
        vike_config::account_arming::account_tier(
            Some(&self.snapshot().accounts),
            account.venue.word(),
            &account.label,
        )
    }

    fn row_of(&self, account: AccountRef, tier: AccountTier) -> Option<i64> {
        let (venue, accounts) = (account.venue.word(), &self.snapshot().accounts);
        if account.label.text().is_some_and(|text| accounts.is_derived_lane_twin(venue, text)) {
            return None;
        }
        accounts.account_row(venue, &account.label, tier).map(|row| row.id)
    }

    /// A row whose label the wire spelling does not admit is no account's row.
    fn row_label(&self, venue: Venue, row: i64) -> Option<AccountLabel> {
        let (venue, accounts) = (venue.word(), &self.snapshot().accounts);
        let row = accounts.rows()?.ok()?.known()?.iter().find(|r| {
            r.id == row
                && r.venue == venue
                && !r.label.as_deref().is_some_and(|l| accounts.is_derived_lane_twin(venue, l))
        })?;
        row.label.as_deref().map_or(Ok(AccountLabel::Default), parse_wire_account).ok()
    }

    /// Any row of the view, derived lane twins included: a twin carries its parent's id and signs with its keys.
    fn signs_with_row(&self, account: AccountRef, row: i64) -> bool {
        let find = || -> Option<bool> {
            let rows = self.snapshot().accounts.rows()?.ok()?.known()?;
            Some(rows.iter().any(|r| {
                r.id == row
                    && r.venue == account.venue.word()
                    && r.label.as_deref() == account.label.text()
            }))
        };
        find().unwrap_or(false)
    }

    fn arming_table(&self) -> ArmingTableWire {
        self.say_not_running_once();
        self.arming_table_quiet()
    }

    /// **One question, one measurement per venue named** (see [`TradeLane::preflight`]): the daemon only
    /// MEASURES. The tradehub's `run_preflight` re-reads a venue clock up to `DEFAULT_CLOCK_SAMPLES` times
    /// and interleaves the clock and credential budgets between reads, so it asks one read at a time and
    /// owns the loop; every answer is exactly what the matching per-read verb
    /// ([`TradeLaneBridge::server_time_ms`], [`TradeLaneBridge::authed_read`], [`TradeLaneBridge::net_reading`]) says,
    /// in the wire's words.
    fn preflight(&self, venues: &[Venue], step: PreflightStep) -> PreflightAnswer {
        let legs = match step {
            PreflightStep::Plan => {
                return PreflightAnswer {
                    legs: Vec::new(),
                    plan: Some(lists_of(&self.preflight_plan(venues))),
                };
            }
            PreflightStep::Clock => venues.iter().map(|&v| self.clock_leg_of(v)).collect(),
            PreflightStep::Credential => {
                venues.iter().map(|&v| self.credential_leg_of(v)).collect()
            }
            PreflightStep::Network => vec![network_result(self.net_reading())],
            PreflightStep::Batch => {
                if venues.is_empty() {
                    return PreflightAnswer::default();
                }
                let plan = self.preflight_plan(venues);
                let mut legs = Vec::with_capacity(venues.len() * 2 + 1);
                for &venue in venues {
                    legs.push(self.clock_leg_of(venue));
                    if plan.credential_venues.iter().any(|word| word == venue.word()) {
                        legs.push(self.credential_leg_of(venue));
                    }
                }
                legs.push(network_result(self.net_reading()));
                legs
            }
        };
        PreflightAnswer { legs, plan: None }
    }

    fn start_adapter(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
        events: EventSender,
        trigger: Option<Sender<()>>,
    ) -> Result<StartedAdapter, AdapterRefusal> {
        // A (re)started adapter is a new lifetime: the venue's word on its leverage is asked again, and what the last
        // one's paths said on their way out is history. The gatewayhub is the cell's ONLY resetter: a bridge claims it
        // (`VenueLink::claim`, `claim_path`) and never resets it, so no writer silences another.
        self.leverage_capabilities.forget(account.label.text().unwrap_or_default());
        vike_bridge_core::venue_link::venue_link(start.route_key).reset();
        let started = self.start(account, tier, start, &events, trigger);
        // The pair the dukascopy engine is mounted on is what its ledger books at par: kept for the facts and
        // the account-currency read that follow, and ONLY when the start came up. A start that was refused (the
        // one-sidecar rule, no credentials) mounted nothing, and the account that holds the process's one
        // sidecar must keep being judged on ITS pair, not the decliner's.
        if started.is_ok() && account.venue == Venue::Dukascopy {
            *self.dukascopy_mount.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(start.symbol.clone());
        }
        // The session the venue's list is read over, kept from a running account's start (decision 0062's decision 3).
        // A withheld start is data-only: its credentials are used for nothing, so no list is read with them.
        if started.is_ok() && start.withhold.is_none() {
            match account.venue {
                Venue::Oanda => {
                    let _ =
                        self.hold_list_reader::<vike_oanda::CatalogProviderOanda>(account, tier);
                }
                // The account's facts source, kept for the list without a login (the refresh makes its one login if
                // no order look has yet).
                Venue::Ig => {
                    let _ = self.ig_account_source(account, tier);
                }
                _ => {}
            }
        }
        started.map_err(|refusal| {
            // Dukascopy's start comes back with no words at all, and its sidecar knows why (in the account's cell).
            let sidecar_said = (refusal.block == ArmingBlock::AdapterFailed
                && account.venue == Venue::Dukascopy)
                .then(|| vike_dukascopy::feed::start_failure(start.route_key))
                .flatten();
            // The bridge's own sentence where it rendered one; otherwise the account row's remedy for
            // the block, which is what `vike-backend venues` prints for it.
            let refusal_text = refusal.text.or(sidecar_said).unwrap_or_else(|| {
                Some(account.venue).filter(|v| v.has_bridge()).map_or_else(
                    || refusal.block.word().to_string(),
                    |venue| {
                        ArmingAccount {
                            venue,
                            label: account.label,
                            tier: Some(tier),
                            effective: None,
                            block: refusal.block,
                            account_ids: Vec::new(),
                        }
                        .why()
                    },
                )
            });
            AdapterRefusal { block: refusal.block, refusal_text }
        })
    }

    fn record_identity(
        &self,
        account: AccountRef,
        _tier: AccountTier,
        bound_tier: AccountTier,
        recon: Option<&dyn ReconcileClient>,
    ) -> Result<(), String> {
        let directory = super::snapshot::directory_of(Some(self.snapshot()));
        book_identity::record_authenticated_account(
            account.venue.word(),
            &account.label,
            bound_tier,
            recon,
            directory,
        );
        // Hyperliquid's identity confirmation (decision 0088's B3): its `userRole` probe ran in its
        // own start and arrives as the contract's `BookConfirmed`. Only a CONFIRMED answer is
        // recorded, as `record_confirmation`'s `Disagrees` arm writes nothing.
        let confirmed =
            self.confirmed.lock().unwrap_or_else(PoisonError::into_inner).remove(&account);
        if let Some(confirmed) = confirmed {
            book_identity::record_confirmation(
                account.venue.word(),
                confirmed.evidence,
                &account.label,
                confirmed.tier,
                &confirmed.book,
                directory,
            );
        }
        Ok(())
    }

    fn symbol_facts(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let answer = match &self.symbol_facts {
            Some(_) if account.venue == Venue::Alpaca => {
                self.alpaca_symbol_facts(account, tier, symbol)
            }
            Some(_) if account.venue == Venue::Ctrader => {
                self.ctrader_listed_facts(account, tier, symbol, false)
            }
            Some(_) if account.venue == Venue::Oanda => {
                self.oanda_listed_facts(account, tier, symbol, false)
            }
            Some(_) if account.venue == Venue::Ig => self.ig_symbol_facts(account, tier, symbol),
            #[cfg(feature = "ibkr")]
            Some(_) if account.venue == Venue::Ibkr => {
                self.ibkr_symbol_facts(account, tier, symbol)
            }
            Some(_) if account.venue == Venue::Dukascopy => self
                .dukascopy_symbol_facts(account, tier, symbol)
                .map_err(|e| worded("dukascopy", e)),
            // hyperliquid's universe is the ASKING account's network's (a `demo` account trades the
            // testnet, whose coins, asset ids and maximum leverages are not mainnet's): the facts must
            // not be the mainnet list's, or a coin only mainnet lists spends one of the 16 extra-symbol
            // slots and is then refused by the adapter.
            Some(facts) if account.venue == Venue::Hyperliquid => facts.facts_on(
                account.venue.word(),
                vike_model::VenueNetwork::for_tier(tier).word(),
                symbol,
            ),
            // binance: a `demo` account signs on the demo futures host, whose list is not mainnet's (the TradFi
            // perpetuals above all): the facts must be the account's own network's, or a symbol only mainnet lists
            // is admitted and the adapter then finds no grid for it. Aster stays on its one list.
            Some(facts) if account.venue == Venue::Binance => facts.facts_on(
                account.venue.word(),
                vike_model::VenueNetwork::for_tier(tier).word(),
                symbol,
            ),
            // okx: demo and mainnet share a host and the demo is a header, which changes the list the venue serves
            // (the USDT dated futures exist on the demo alone): a `demo` account's facts are the simulated-trading
            // list's, a `live` one's mainnet's (the tier is the network, as the adapter resolves it).
            Some(facts) if account.venue == Venue::Okx => facts.facts_on(
                account.venue.word(),
                vike_model::VenueNetwork::for_tier(tier).word(),
                symbol,
            ),
            // polymarket: the node may ask with a market NAME (`slug:Outcome`, the market's address), which
            // Gamma resolves to the outcome's token id; the answer names the token it is for
            // (`SymbolPropertiesWire::symbol`), so the node admits and orders under that one spelling.
            Some(facts) if account.venue == Venue::Polymarket => {
                let urls =
                    self.snapshot().venue_settings.get("polymarket").map(VenueSettings::urls);
                facts.facts_by_name(account.venue.word(), symbol, &|typed| {
                    polymarket_resolve(urls, typed)
                })
            }
            Some(facts) => facts.facts(account.venue.word(), symbol),
            None => Err(verdict(super::symbol_facts::NOT_ANSWERED)),
        };
        answer.map(|wire| self.stamp_stated(account, tier, wire))
    }

    /// oanda (a venue-stated factor), ctrader (the mid of the conversion pair), ibkr (a live forex quote),
    /// dukascopy (the sidecar's own ticks of the conversion pair) and ig (the market details' `currencies[]`,
    /// checked against a price) have a rate source (decision 0183, phase 1); every other venue answers what
    /// [`Self::symbol_facts`] does, so its own fence stands for a node that asks to convert.
    fn symbol_facts_quoted(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let answer = match &self.symbol_facts {
            Some(_) if account.venue == Venue::Oanda => {
                self.oanda_listed_facts(account, tier, symbol, true)
            }
            Some(_) if account.venue == Venue::Ctrader => {
                self.ctrader_listed_facts(account, tier, symbol, true)
            }
            Some(_) if account.venue == Venue::Ig => {
                self.ig_symbol_facts_quoted(account, tier, symbol)
            }
            #[cfg(feature = "ibkr")]
            Some(_) if account.venue == Venue::Ibkr => {
                self.ibkr_symbol_facts_quoted(account, tier, symbol)
            }
            Some(_) if account.venue == Venue::Dukascopy => {
                self.dukascopy_symbol_facts_quoted(account, tier, symbol)
            }
            // fxcm: the account's own running reconcile session, no second login (`vike_fxcm::symbol_properties`).
            Some(_) if account.venue == Venue::Fxcm => vike_fxcm::symbol_properties::facts_for::<
                WireAnswer,
            >(
                tier, account.label.text(), symbol
            )
            .map(|answer| answer.0)
            .map_err(|e| worded("fxcm", e)),
            _ => self.symbol_facts(account, tier, symbol),
        };
        answer.map(|wire| self.stamp_stated(account, tier, wire))
    }

    /// The currency the VENUE states for the account: oanda's account summary (`account.currency`), ctrader's
    /// trader record (its deposit asset, `ProtoOATrader.depositAssetId`, named through the asset list), ibkr's
    /// base currency (the `NetLiquidation` row's), the dukascopy sidecar's `ready` line
    /// (`IAccount.getAccountCurrency()`, read off the price lane's bus: the sidecar is the one this account's
    /// start just brought up) and ig's account list (`GET /accounts`, the row of the account the login is
    /// scoped to; waited on for [`CURRENCY_READ_WAIT`] at most; an IG account in another currency
    /// than USD is told as it is, and the node converts for it: [`told_currency`]). ibkr and ig read it only when the node asked (`start.read_account_currency`: demo, an
    /// exposure ceiling armed), because their read costs the venue a connection of a budget
    /// ([`Self::currency_read_is_budgeted`]); the others' is free and ignores the field. No other venue's lane
    /// reads one here.
    fn account_currency(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<String> {
        #[cfg(feature = "ibkr")]
        if account.venue == Venue::Ibkr {
            return self.ibkr_account_currency(account, tier, start);
        }
        if account.venue == Venue::Dukascopy {
            return self.dukascopy_account_currency(account, tier);
        }
        let read = self.account_currency_raw(account, tier, start)?;
        told_currency(account.venue.word(), account_key(account), read)
    }

    /// ibkr (a dial of the data lane's four an hour) and ig (a login and a read out of the account's allowance)
    /// pay for the statement of the account's currency out of a venue budget: they read it only for a start
    /// that asks (`start.read_account_currency`), and the session asks them again (a repeated start) only for such
    /// a start too. The venue table's currency row says which (`crates/vike-venues/src/venue_currency.rs`'s
    /// `VenueCurrencyRead::Budgeted`), and the node reads the same row when it sets the field.
    fn currency_read_is_budgeted(&self, account: AccountRef, _tier: AccountTier) -> bool {
        venue_currency_for(account.venue.word()).currency_read == VenueCurrencyRead::Budgeted
    }

    /// ibkr's socket backend (and `oauth`, which dials the socket) sends a time-only release as IB's
    /// `goodAfterTime` and IB holds it; the Client Portal has no such field, so there the core keeps holding every
    /// release (decision 0267's 2.6). Read off the account's own gateway rows as a start resolves them: no dial. An
    /// account whose rows do not resolve, and every other venue: `false`, the core holds it.
    fn native_time_release(
        &self,
        account: AccountRef,
        tier: AccountTier,
        _start: &AdapterStart,
    ) -> bool {
        #[cfg(feature = "ibkr")]
        if account.venue == Venue::Ibkr {
            return self
                .with_lookup_inputs("ibkr", account, tier, |_, inputs| {
                    Ok(vike_ibkr::config::load_ibkr_config_from(
                        tier,
                        &inputs.credentials,
                        inputs.settings,
                    ))
                })
                .ok()
                .flatten()
                .is_some_and(|c| c.native_time_release());
        }
        let _ = (account, tier);
        false
    }

    /// The length of the code `attribution_code_from` hands the bridge's start out of these same deployment rows
    /// (decision 0270), for a venue whose attribution is an order client id PREFIX (Binance's `x-<code>-`): the only mechanic
    /// that spends id characters. Every other venue, and no code: `0`. Only the length leaves this function.
    fn broker_code_len(
        &self,
        account: AccountRef,
        _tier: AccountTier,
        _start: &AdapterStart,
    ) -> u8 {
        if !matches!(
            vike_venues::attribution::attribution_for(account.venue.word()),
            vike_venues::attribution::AttributionMechanic::OrderClientIdPrefix { .. }
        ) {
            return 0;
        }
        vike_secrets::credentials::attribution_code_from(&self.vars, account.venue.word())
            .map_or(0, |code| u8::try_from(code.len()).unwrap_or(u8::MAX))
    }

    /// fxcm states its account's currency in a system property of its own session (`BASE_CRNCY`), read off the
    /// account's running reconcile session; when the API cannot give it the owner's ruling fills in USD,
    /// ASSUMED and flagged (`vike_fxcm::symbol_properties::currency_for`). **Every other converting venue now does the same**
    /// (`assumed_currency`, owner ruling 2026-10-19: "the account currency is what the venue API states; if the API
    /// does not state it, or the read fails: USD"): a `demo` account whose read came back empty or failed is
    /// told as USD, ASSUMED, and warned once; a currency the venue STATES is told as it is, untouched, and once
    /// stated (to this start or to a rate source) it is never downgraded to an assumption by a later silent read.
    /// Nothing is assumed for a tier that never converts, for ibkr and ig while the node did not ask for the
    /// budgeted read, or for dukascopy while no sidecar is attached.
    fn account_currency_stated(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<AccountCurrency> {
        if account.venue == Venue::Fxcm {
            // The session's own decision, as stated (the node's mount fence judges the mounted symbol, as it does
            // for every other venue). FXCM says its own assumption (`vike_fxcm::account::reads`), so the start only NOTES
            // what the node was told: that, not the session's state later, is what the balance gate follows. A
            // malformed statement (`None`) notes "assumed", as it always did.
            let told = vike_fxcm::symbol_properties::currency_for(tier, account.label.text());
            if tier == AccountTier::Demo {
                self.said_for(account, tier).note_told(
                    "fxcm",
                    account_key(account),
                    !matches!(told, Some(AccountCurrency::Stated(_))),
                );
            }
            return told;
        }
        let read = self.account_currency_read(account, tier, start)?;
        Some(start_currency(
            self.said_for(account, tier),
            account.venue.word(),
            account_key(account),
            read,
        ))
    }

    /// **Why the venue's reconcile balance must not be handed to the node for this account** (the gatewayhub
    /// answers the pass `None`, "not reported", so the node folds no balance and raises no drift), or `None`.
    /// The figure of oanda, ig and fxcm (the venue table's `VenueBalanceCurrency::Unnamed` rows,
    /// `crates/vike-venues/src/venue_currency.rs`) is the account's home-currency cash with no currency beside it, and
    /// the node adopts it into a ledger LABELLED with the account's currency: while the engine's currency is only
    /// ASSUMED (`assumed_currency`), a figure in the account's real currency would be labelled USD. ⚠ It is what the
    /// last START told the node that decides, never what a rate source or a session reads later: the engine's
    /// label does not move until it is started again. The one exception is the venue now STATING the very USD the
    /// engine assumed (`AssumedCurrencySaid::is_assumed`): the cash is in that currency, and this belt lets go together
    /// with the node's own gate (`SymbolPropertiesWire::account_currency_stated`). ⚠ A belt only: the node's own gate over the reconcile client
    /// it binds (`venue_backend::gateway::balance_gate`) is the authority, because a re-teach after this process's restart
    /// is a start no engine consumes. ctrader fences
    /// itself (`vike_ctrader::reconcile::parse_balance` answers only a USD deposit it NAMES), ibkr's client
    /// withholds itself while the engine holds a stock in another currency, and dukascopy's reconcile leg reports no balance.
    fn balance_withheld(&self, account: AccountRef, tier: AccountTier) -> Option<String> {
        if venue_currency_for(account.venue.word()).balance_currency
            != VenueBalanceCurrency::Unnamed
        {
            return None;
        }
        let said = account_key(account);
        let assumed = if account.venue == Venue::Fxcm {
            // What the start told, or the session's own say-so when no start was seen by this process. A start's
            // assumed USD ends when the session now STATES USD (the node's lift: `stamp_stated`); a session that
            // states another currency, or assumed its own, does not.
            let confirmed = vike_fxcm::symbol_properties::currency_stated(account.label.text())
                .is_some_and(|currency| same_currency(&currency, DEFAULT_CURRENCY));
            (self.said_for(account, tier).is_assumed("fxcm", said) && !confirmed)
                || vike_fxcm::symbol_properties::currency_is_assumed(account.label.text())
        } else {
            self.said_for(account, tier).is_assumed(account.venue.word(), said)
        };
        assumed.then(|| balance_withheld_words(account.venue.word()))
    }

    /// **hyperliquid's leverage confirmation** (decision 0181): asked only when this lane's own account
    /// rows state a leverage for the account, so every other start makes no venue call. The venue read
    /// is `vike_hyperliquid::account::leverage`'s; the credentials are the account's own, resolved from the
    /// lane's snapshot as a start resolves them.
    fn leverage_cap(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<Result<f64, String>> {
        if account.venue != Venue::Hyperliquid {
            // bybit, okx and binance (decision 0182): the venue is READ BACK holding the asked figure.
            // Any other venue, and any start that asks nothing, answers `None`, as it always did.
            return self.posted_leverage_cap(account, tier, start);
        }
        let label = account.label;
        let directory = &self.snapshot().accounts;
        let Some(Ok(rows)) = directory.rows() else { return None };
        let stated = rows.leverage_of(account.venue.word(), label.text())?;
        let creds = directory.credentials_for(account.venue.word(), &label, tier);
        let urls = super::contract::settings_of(Some(self.snapshot()), account.venue.word()).urls();
        // Kept for the adapter's lifetime (`start_adapter` forgets it): an `AdapterStart` that finds the
        // adapter running asks again, and each ask was up to three venue reads.
        Some(self.leverage_capabilities.confirmed(
            account.label.text().unwrap_or_default(),
            tier,
            &start.symbol,
            stated.get(),
            || {
                vike_hyperliquid::account::leverage::confirmed_leverage_cap(
                    tier,
                    &creds,
                    urls,
                    &label,
                    &start.symbol,
                )
            },
        ))
    }

    /// bybit, okx and binance (decision 0182's per-symbol twin): the venue is read, written once through
    /// the bridge's own verb when it holds another number, and READ BACK holding the account's figure
    /// for a symbol admitted on demand. Every other venue, and every ask that asks nothing, is `None`.
    fn symbol_leverage(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
        symbol: &str,
    ) -> Option<Result<f64, String>> {
        self.posted_symbol_leverage(account, tier, start, symbol)
    }

    /// **An operator's READ of the account** (`TradeUp::VenueRead`): the registry bridge's own
    /// `VenueAdapter::venue_read`, over the inputs a start of this account would read (the account's own
    /// credentials at the lease's tier, from this lane's snapshot). Nothing is started, claimed or kept: a
    /// bridge that answers builds a client of its own per call, and one that does not (the trait default)
    /// says `not offered by <venue>`. ⚠ It writes nothing, so a `live` account is as safe to read as a
    /// `demo` one; the bridge decides the host its tier selects.
    fn venue_read(
        &self,
        account: AccountRef,
        tier: AccountTier,
        kind: vike_model::VenueReadKind,
    ) -> Result<vike_model::VenueRead, vike_utility::errors::CarriedRefusal> {
        let Some(VenueAdapterRow::Adapter(row)) = row_of(self.registry, account.venue.word())
        else {
            return Err(format!(
                "{}: this build carries no adapter to read the account",
                account.venue
            )
            .into());
        };
        let label = account.label;
        let process = contract::process_facts();
        let inputs = contract::inputs_for(
            *row,
            &label,
            &self.vars,
            tier,
            Some(self.snapshot()),
            &process,
            self.fx_clock.as_ref(),
        );
        row.venue_read(&inputs, kind)
    }

    /// **Whether the venue can look an order up by ORDER CLIENT id behind `ExecutionClient::confirm`**: the venue table's
    /// lookup column (`crates/vike-venues/src/venue_order_client_id_budget.rs`'s `order_client_id_lookup_for`, `true` only
    /// where the bridge builds its exec client `with_confirm(..)`, each row's `why` naming the query).
    /// `tests/trade_order_client_id_lookup.rs` pins every row against the bridge sources. What an answer means for a
    /// submit left UNKNOWN across a gatewayhub epoch change:
    ///
    /// | venue | `confirm` | UNKNOWN submit after a gatewayhub epoch change |
    /// |---|---|---|
    /// | bybit, okx, binance, aster, oanda, ig | re-queries by order client id | resolved by the query (ig needs its in-process deal reference: answers nothing after a daemon restart; oanda found -> `OrderAccepted` for an order in any state, not found or an error -> silence: its `confirm` never rules an order absent, the oanda bridge page, `crates/bridges/oanda/CLAUDE.md`, has the rest) |
    /// | polymarket | re-queries `GET /data/order/<derived order hash>` for the submits THIS process left UNKNOWN | same-epoch only: the unknown set is in-memory, so after a daemon restart it answers nothing; found -> `OrderAccepted`, not found -> silence |
    /// | deribit | no-op: the wrapper delegates to an actor with no `with_confirm`; `resolve_ambiguous_submit` exists but runs only inside the adapter's own submit-timeout path | reconcile and the stuck-order watchdog |
    /// | hyperliquid | re-queries `orderStatus` by the cloid, a pure function of the order client id | resolved by the query, read by the order's state; `unknownOid` rejects only an order client id whose POST returned in this process; otherwise, or on a failed read -> silence, so reconcile and the stuck-order watchdog decide |
    /// | fxcm | re-queries the Orders table by the RequestID of a submit THIS process left UNKNOWN (a lost reply), through the exec thread | same-epoch only: the unknown set is in-memory; found -> `OrderAccepted`, not found -> silence (a lost MARKET reply fills and leaves the table: reconcile books it) |
    /// | ctrader, alpaca, ibkr, dukascopy | no | same |
    ///
    /// Each no-op venue's residual is in its bridge's `CLAUDE.md`.
    fn resolves_by_order_client_id(&self, venue: Venue) -> bool {
        vike_venues::venue_order_client_id_budget::order_client_id_lookup_for(venue.word()).looks_up
    }

    /// **The venue link the daemon supervises is the BRIDGE's to declare** (decision 0164 verdict 7(b), amended
    /// 2026-11-21): the registry bridge's own `VenueAdapter::link_probe`, over the inputs a start of this account reads
    /// (IBKR's gateway port, FXCM's ForexConnect session), asked only where the venue's connection row says the
    /// session is `Supervised` (`vike_venues::venue_connection`'s `session_heal`); a bridge that answers `None` owns
    /// its reconnect and is given no watch. The predicate re-reads the rows through `with_account_rows` on every call,
    /// and a rebuild is held to the venue's calendar on this lane's FX clock (no FX login while the FX week is closed).
    fn link_watch(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<Arc<dyn VenueLinkWatchSource>> {
        if venue_wide_exec_for(account.venue.word()).session_heal
            != VenueConnectionSessionHeal::Supervised
        {
            return None;
        }
        let Some(VenueAdapterRow::Adapter(row)) = row_of(self.registry, account.venue.word())
        else {
            return None;
        };
        let label = account.label;
        let process = contract::process_facts();
        let inputs = contract::inputs_for(
            *row,
            &label,
            &self.vars,
            tier,
            Some(self.snapshot()),
            &process,
            self.fx_clock.as_ref(),
        );
        let probe = row.link_probe(&inputs, start.route_key)?;
        // The link's predicate lives as long as the link: rows only, never the credential book.
        let snapshot_rows = self.snapshot().accounts.without_credentials();
        let rows_now = self.rows_now.clone();
        let venue = account.venue;
        let tier_now: TierNow = Box::new(move || {
            let directory = match &rows_now {
                Some(read) => read(),
                None => snapshot_rows.clone(),
            };
            vike_config::account_arming::account_tier(Some(&directory), venue.word(), &label)
        });
        Some(Arc::new(
            VenueLinkWatch::new(probe, tier_now)
                .with_calendar(account.venue.word(), self.fx_clock.clone()),
        ))
    }

    /// **The venue paths that report themselves while the lease stays up**: every venue whose connection row reports a
    /// path (`vike_venues::venue_connection`'s `path_report`, read per venue) is read off the ONE cell its bridge writes,
    /// `vike_bridge_core::venue_link::venue_link(route_key)`, by the start's route key, the key the bridge's
    /// `EventSender` carries. The pump's private streams, ig's order session and trade stream and cTrader's per-account
    /// sessions are named sub-paths of that cell (the worst wins); Dukascopy's sidecar, fxcm's ForexConnect session and
    /// ibkr's exec connection its own word. A venue whose row reports nothing says nothing here.
    fn venue_link(
        &self,
        account: AccountRef,
        _tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<VenueLinkReport> {
        (venue_wide_exec_for(account.venue.word()).path_report
            != VenueConnectionPathReport::NotReported)
            .then(|| {
                super::venue_link::cell(vike_bridge_core::venue_link::venue_link(start.route_key))
            })
    }

    fn reconcile_degraded(&self, venue: Venue) -> Option<String> {
        self.health.as_ref().and_then(|health| health.degraded(venue.word()))
    }

    fn credentials_changed(&self, account: AccountRef, _tier: AccountTier) {
        // Keyed as `start_adapter` recorded it.
        self.started_keys.forget(account);
    }

    fn order_sessions(&self) -> Arc<vike_model::orders::client_id::OrderSessions> {
        Arc::clone(&self.order_sessions)
    }

    fn grid_cells(&self) -> Option<Arc<crate::trade::adapters::grid_cells::GridCells>> {
        self.grid_cells_lent()
    }
}
