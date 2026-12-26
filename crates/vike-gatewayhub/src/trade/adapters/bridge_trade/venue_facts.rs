//! The symbol facts `TradeLaneBridge` reads with an account's own session or credentials: alpaca, the account-listed
//! venues (ctrader, oanda: one generic arm over each bridge's `SymbolPropertiesAccountSource`), ig, ibkr and dukascopy.

use super::*;

impl TradeLaneBridge {
    /// **alpaca's symbol facts**: its instrument list (`GET /v1/assets`) is behind the account's own
    /// Bearer, so unlike the six public lists it is read with THIS account's sandbox credentials,
    /// resolved here from the lane's snapshot exactly as a start resolves them. It reads ONE asset
    /// (`GET /v1/assets/{symbol}`, never the several-MB active list), bounded as a public lookup is
    /// (`SymbolPropertiesCacheAccount`: an asset kept ten minutes, single-flight per account and symbol, a failure
    /// remembered), and the credential never leaves `CatalogProviderAlpaca`. A `live` account is refused: the
    /// adapter runs the sandbox only
    /// (`vike_bridge_core::venue_adapter::ArmingDemoOnly::LiveTierNotWired`), so such an account has no
    /// lease to ask from.
    pub(super) fn alpaca_symbol_facts(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        if tier == AccountTier::Live {
            return Err(verdict(
                "alpaca: this adapter trades its sandbox only, so a live account runs \
                 nothing and no instrument is looked up for it",
            ));
        }
        let (slot, catalog) = self
            .with_lookup_inputs("alpaca", account, tier, |label, inputs| {
                let catalog = vike_alpaca::CatalogProviderAlpaca::new(
                    &inputs.credentials,
                    inputs.settings.urls(),
                );
                Ok((format!("{label}/{}", tier.as_str()), catalog))
            })
            .map_err(verdict)?;
        // The slot and the lister are this account's (label and tier), never another asker's.
        self.alpaca_facts.facts(
            &slot,
            "alpaca",
            symbol,
            // The facts wrap a failure as "alpaca: the venue's instrument list could not be fetched: <why>".
            Arc::new(move |symbol| catalog.asset(symbol).map_err(|e| e.0.to_string())),
        )
    }

    /// **The account's adapter inputs, for a read that looks something up with THIS account's own
    /// credentials** (alpaca's, ctrader's and oanda's instrument lists, ig's and ibkr's facts sources), after
    /// the caller's own tier fence: the venue's registry row (a build without one answers
    /// [`super::symbol_facts::NOT_ANSWERED`]), and the inputs a start resolves from the lane's snapshot for
    /// `account` at `tier`, handed to `read` with its label. The one place these reads resolve an account.
    pub(super) fn with_lookup_inputs<T>(
        &self,
        venue: &str,
        account: AccountRef,
        tier: AccountTier,
        read: impl FnOnce(&AccountLabel, &AdapterInputs<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let Some(VenueAdapterRow::Adapter(row)) = row_of(self.registry, venue) else {
            return Err(super::symbol_facts::NOT_ANSWERED.to_string());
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
        read(&label, &inputs)
    }

    /// **The account's own catalog of an account-listed venue** (ctrader's, oanda's: the bridge's
    /// [`SymbolPropertiesAccountSource`]), resolved from the lane's snapshot as a start resolves it, after the venue's
    /// own tier fence ([`SymbolPropertiesAccountSource::tier_refusal`], asked before anything of the account is read):
    /// the one place every read of this module builds one.
    pub(super) fn account_catalog<C: SymbolPropertiesAccountSource>(
        &self,
        account: AccountRef,
        tier: AccountTier,
    ) -> Result<C, String> {
        if let Some(why) = C::tier_refusal(tier) {
            return Err(why.to_string());
        }
        self.with_lookup_inputs(listed_venue::<C>(), account, tier, |_, inputs| {
            C::from_inputs(inputs)
        })
    }

    /// **An account-listed venue's symbol facts** (ctrader, oanda; the venue's half is its bridge's
    /// [`SymbolPropertiesAccountSource`]): the account's WHOLE list, read with THIS account's own credentials
    /// (resolved from the lane's snapshot as a start resolves them, [`Self::account_catalog`]) under
    /// `SymbolPropertiesCacheAccount`' bounds (one listing per ten minutes, single-flight, a failure remembered), the
    /// credentials never leaving the bridge's catalog. `kept` is the venue's per-account facts, keyed by the wire
    /// account text AND the catalog's fingerprint, so the old account's listing and rates never answer a credential
    /// swap under one label (`PerAccount::of`). Each listing's rows are also kept as the venue's held list
    /// ([`hold_listing`]), and a currency the venue does not name is the owner's USD, ASSUMED ([`lister_currency`]),
    /// where the strict listing refused the whole account; a named one passes through untouched.
    ///
    /// `convert`: a node that CONVERTS a quote currency (`TradeUp::SymbolProperties::quoted`, decision 0183, phase 1)
    /// is answered with the quote currency and the rate the venue gives NOW (never kept with the listing,
    /// [`SymbolPropertiesAccountSource::rate`]), where the plain answer refuses it; a rate the venue cannot give is a
    /// refusal worded as a failure of the rate (`PROPERTIES_RATE_UNAVAILABLE`). `guard` builds the account's guard in
    /// front of a venue whose every rate ask is a whole session (ctrader's: [`Self::ctrader_rate_guard`]), from the
    /// wire account text and the fingerprint; `None` for a venue whose ask is plain REST (oanda).
    pub(in crate::trade::adapters) fn account_listed_facts<C: SymbolPropertiesAccountSource>(
        &self,
        kept: &PerAccount<SymbolPropertiesCacheAccountListed<C::Spec>>,
        guard: impl FnOnce(&str, Option<u64>) -> Option<RateGuard>,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
        convert: bool,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let venue = listed_venue::<C>();
        let catalog = Arc::new(self.account_catalog::<C>(account, tier).map_err(verdict)?);
        let wire_account = account.label.text().unwrap_or_default();
        let fingerprint = catalog.account_fingerprint();
        let facts = kept.of(wire_account, fingerprint);
        let listing = Arc::clone(&catalog);
        let said = account_key(account).to_string();
        let memory = self.said_for(account, tier);
        // The facts wrap a failure as "<venue>: the venue's instrument list could not be fetched: <why>". With no
        // credentials nothing was asked, so the read's own refusal stands (`lister_currency`).
        let lister: super::symbol_facts::CurrencyLister = Arc::new(move || {
            let (currency, rows) = listing.listing(&|read| {
                lister_currency(memory, venue, &said, fingerprint.is_some(), read)
            })?;
            hold_listing(venue, &rows);
            Ok((currency, rows))
        });
        if !convert {
            return facts.facts(symbol, lister);
        }
        let guard = guard(wire_account, fingerprint);
        // The parameter types are spelled out: a closure coerced to a `dyn Fn` over references is only general in
        // their lifetimes when it says they are references.
        let rate: super::symbol_facts::RateSource = Arc::new(move |subject: &str, home: &str| {
            guarded_rate(
                venue,
                |quote, ask| match &guard {
                    Some(guard) => guard(quote, ask),
                    None => ask().map_err(QuoteRateAskError::Venue),
                },
                |read| catalog.rate(subject, home, read),
            )
        });
        facts.facts_quoted(symbol, lister, &rate)
    }

    /// **An account-listed venue's list reader, kept from the account's start** (decision 0062's decision 3; oanda's,
    /// whose start reads no list, where ctrader's login hands its list over in its own handshake: `vike_ctrader`'s
    /// `catalog::hold`): ONE read of the venue's list with THIS account's credentials per read, and only while the
    /// account still runs at its tier ([`Self::still_runs`]), kept as the venue's reader (`vike_catalog::held_list`'s
    /// `hold_reader`). It reads ONCE now, on a thread of its own so the start never waits, and again on each operator
    /// refresh (the gatewayhub's catalog entry reads through it): no timer asks it, and a refused read is not asked
    /// again by itself. A refusal is recorded in its words (`vike_catalog::held_list::refused`) and said at warn; the
    /// next refresh reads anew. Before, only an order's symbol facts filled the slot, and a running account that had
    /// not traded left `<venue>.json` unwritten. `None`: nothing kept (a tier the adapter does not trade, or no usable
    /// credentials).
    pub(in crate::trade::adapters) fn hold_list_reader<
        C: SymbolPropertiesAccountSource + vike_catalog::CatalogProvider,
    >(
        &self,
        account: AccountRef,
        tier: AccountTier,
    ) -> Option<std::thread::JoinHandle<()>> {
        let venue = listed_venue::<C>();
        let catalog = self
            .account_catalog::<C>(account, tier)
            .ok()
            .filter(|c| c.account_fingerprint().is_some())?;
        let still_runs = self.still_runs(account, tier);
        vike_catalog::held_list::hold_reader(
            venue,
            Arc::new(move || {
                still_runs()?;
                catalog.list_instruments().map_err(|e| e.0.to_string())
            }),
        );
        let read = move || {
            if let Some(Err(why)) = vike_catalog::held_list::read(venue) {
                tracing::warn!(
                    venue, error = %why,
                    "{venue}: the account's instrument list was refused at its start, so none is held; \
                     `vike-trader data catalog refresh --venue {venue}` reads it again"
                );
            }
        };
        std::thread::Builder::new()
            .name(format!("gw-{venue}-list"))
            .spawn(read)
            .inspect_err(
                |e| tracing::warn!(venue, error = %e, "{venue}: the list read did not start"),
            )
            .ok()
    }

    /// **Whether `account` still runs at `tier`**, read FRESH from the account rows on each call (the rows
    /// only, never the credential book; the predicate `watch_agent` and the supervised link read): what a session kept
    /// for the list checks before a refresh reads with it, so a stopped or switched account's keys are never used.
    /// `Err` says why in words.
    pub(in crate::trade::adapters) fn still_runs(
        &self,
        account: AccountRef,
        tier: AccountTier,
    ) -> Arc<dyn Fn() -> Result<(), String> + Send + Sync> {
        let (rows_then, rows_now) =
            (self.snapshot().accounts.without_credentials(), self.rows_now.clone());
        let (venue, label) = (account.venue, account.label);
        Arc::new(move || {
            let directory = match &rows_now {
                Some(read) => read(),
                None => rows_then.clone(),
            };
            let name = label.text().unwrap_or("default").to_string();
            match vike_config::account_arming::account_tier(Some(&directory), venue.word(), &label)
            {
                Ok(now) if now == tier => Ok(()),
                Ok(now) => Err(format!(
                    "{venue}: the account `{name}` runs at `{now}` now, not `{tier}`, so its session is not used \
                     for the list; refresh again once it runs"
                )),
                Err(block) => Err(format!(
                    "{venue}: the account `{name}` does not run ({}), so no session of it lists the venue; start \
                     it, then refresh again",
                    block.as_str()
                )),
            }
        })
    }

    /// **ig's symbol facts**: an epic's dealing rules (`GET /markets/{epic}`) and the account's currency
    /// (`GET /accounts`) are behind the account's own login, so, like alpaca's and oanda's, they are read with
    /// THIS account's demo credentials, resolved from the lane's snapshot as a start resolves them. IG has no
    /// list to keep, so the keyed facts over `vike_ig::symbol_properties`' spec bound the lookups per epic (a keep time, a single flight, a budget of
    /// upstream fetches per minute and a bound on the epics tracked), and `vike_ig::IgPropertiesSource` keeps ONE
    /// login for the account however many epics are asked. The fences (a measured epic type, a USD account and
    /// quote, a pip on the wire's grid) and the tick (the epic's own price step) are `vike_ig::instrument`'. Only a
    /// `demo` account is looked up for: the adapter reaches the demo gateway alone (`vike_ig::adapter`), so any other
    /// tier has no lease to ask from.
    pub(super) fn ig_symbol_facts(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let (kept, source) = self.ig_account_source(account, tier).map_err(verdict)?;
        // The USER name (decision 0290): the bridge asks IG about the epic of its kept row.
        let asked = symbol.to_string();
        // ONE overall deadline per lookup: the daemon admits four lookups at once for ALL venues (a hung IG one
        // is a slot every other venue's lookup is then refused `busy` for, up to four serial 30 s calls long).
        kept.facts.facts(symbol, move || source.facts_within(&asked, vike_ig::FACTS_LOOKUP_WAIT))
    }

    /// **The same, for a node that CONVERTS a quote currency** (`TradeUp::SymbolProperties::quoted`, decision 0183):
    /// an epic quoted in another currency than the account's is answered with its quote currency and the rate
    /// IG states for it, checked against a price (`vike_ig::IgPropertiesSource::facts_quoted`: the market details
    /// of the epic, and of a conversion pair for a cross, read over the account's one kept login), where
    /// [`Self::ig_symbol_facts`] refuses it. The rate is read NOW and never served from the listing's keep
    /// time (the keyed facts' converting ask); one IG gives no price to confirm, or that disagrees, is a refusal
    /// worded as a failure of the rate (`PROPERTIES_RATE_UNAVAILABLE`), so the node does not remember it as a verdict.
    pub(super) fn ig_symbol_facts_quoted(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let (kept, source) = self.ig_account_source(account, tier).map_err(verdict)?;
        let asked = symbol.to_string();
        // The same overall deadline as the plain ask ([`Self::ig_symbol_facts`]): a cross is up to four serial calls.
        kept.facts.facts_other(symbol, move || {
            source.facts_quoted_within(&asked, vike_ig::FACTS_LOOKUP_WAIT)
        })
    }

    /// The account's IG facts and its kept login (`IgPropertiesSource`: one session however many epics are
    /// asked), resolved from the lane's snapshot as a start resolves them. The one place every IG facts read
    /// of this module builds them; only a `demo` account has one.
    pub(super) fn ig_account_source(
        &self,
        account: AccountRef,
        tier: AccountTier,
    ) -> Result<
        AccountAndSource<
            vike_ig::symbol_properties::SymbolPropertiesKeyedSpecIg,
            vike_ig::IgPropertiesSource,
        >,
        String,
    > {
        if tier != AccountTier::Demo {
            return Err(
                "ig: this adapter reaches its demo gateway only (a `demo` account), so no \
                        epic is looked up for any other tier"
                    .to_string(),
            );
        }
        // The row's book too (`venue_account_id`): the currency this source reads must be the account's the
        // orders go to (`vike_ig::IgConfig::account_pin`).
        let config = self.with_lookup_inputs("ig", account, tier, |_, inputs| {
            vike_ig::load_ig_config_for(inputs).map_err(|refusal| refusal.to_string())?.ok_or_else(
                || {
                    "ig: this account holds no usable credentials (API_KEY, IDENTIFIER and \
                     PASSWORD), so no epic is looked up for it"
                        .to_string()
                },
            )
        })?;
        let kept = self.ig_accounts.of(account.label.text().unwrap_or_default(), None);
        let source = {
            let mut held = kept.source.lock().unwrap_or_else(PoisonError::into_inner);
            match held.as_ref() {
                Some(source) if source.serves(&config) => Arc::clone(source),
                _ => {
                    let source = Arc::new(vike_ig::IgPropertiesSource::new(config));
                    *held = Some(Arc::clone(&source));
                    source
                }
            }
        };
        // The session an operator's instrument lookup and the list refresh ride (`vike_ig::operator_row`): the one this
        // account's facts keep, used only while the account still runs; never a second login beside it.
        vike_ig::operator_row::hold_source(&source, self.still_runs(account, tier));
        Ok((kept, source))
    }

    /// **ibkr's symbol facts**: IBKR publishes no instrument list, so a user name (`AAPL`) is read through the
    /// operator's kept row to its wire (`AAPL.SMART.USD`: `vike_ibkr::instrument::contract::wire_name_of_user_name`,
    /// decision 0290) and resolved by asking THIS account's logged-in IB Gateway (a symbol search, the contract details and the
    /// market rules on one data connection through the gate's data lane, which never delays an order-lane
    /// dial: `vike_ibkr::instrument::any_symbol::socket`). The keyed facts over `vike_ibkr::symbol_properties`' spec bound the lookups per name (a keep time, a single
    /// flight, a budget per minute, a bound on the names tracked). The fences (a US stock by name, the
    /// ledger's currency, one conId, the grid) are `vike_ibkr::instrument::any_symbol`'s. Only a `demo` account is looked
    /// up for (the first safe step: IBKR is exercised on its paper account), and only on the socket backend.
    #[cfg(feature = "ibkr")]
    pub(super) fn ibkr_symbol_facts(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let (kept, source) = self.ibkr_account(account, tier).map_err(verdict)?;
        let name =
            vike_ibkr::instrument::contract::wire_name_of_user_name(symbol).map_err(verdict)?;
        // A forex pair or a dated future (decision 0234): another class of contract, another resolution. Its money
        // must be the ledger's: this plain path converts nothing.
        match vike_ibkr::instrument::any_symbol::forex_future::parse_class_name(&name) {
            Some(Err(why)) => return Err(verdict(format!("ibkr: {why}"))),
            Some(Ok(class)) => {
                if let Some(why) =
                    vike_ibkr::symbol_properties::ledger_refusal(&name, class.money())
                {
                    return Err(verdict(why.to_string()));
                }
                let roots = self.ibkr_roots_for(&class).map_err(verdict)?;
                let scope = source.scope();
                return kept
                    .facts
                    .facts_other(&name, || source.class_facts_in(&scope, &class, roots));
            }
            None => {}
        }
        let asked = name.clone();
        kept.facts.facts(&name, move || source.facts(&asked, DEFAULT_CURRENCY))
    }

    /// **The same, for a node that CONVERTS a quote currency** (`TradeUp::SymbolProperties::quoted`, decision 0183):
    /// the stock's grid is resolved with no currency fence and kept like every IBKR answer, and a stock quoted in
    /// another currency than the account's BASE currency (the currency of the account summary's `NetLiquidation`
    /// row, not the default `vike_model::DEFAULT_CURRENCY`) is answered with its quote currency and the rate of a
    /// live forex quote, read on every ask (`vike_ibkr::symbol_properties::quoted_facts`). A rate the gateway cannot give is a
    /// refusal worded as a failure of the rate. A forex pair or a dated future is resolved by
    /// `vike_ibkr::instrument::any_symbol::forex_future` (decision 0234) and converted the same way by its own money (a pair's
    /// quote currency, a future's settlement currency); an option is refused by name before any dial.
    #[cfg(feature = "ibkr")]
    pub(super) fn ibkr_symbol_facts_quoted(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        use super::symbol_facts::Carried;
        let (kept, source) = self.ibkr_account(account, tier).map_err(verdict)?;
        let name =
            vike_ibkr::instrument::contract::wire_name_of_user_name(symbol).map_err(verdict)?;
        // ONE ask, ONE connection: the grid and the rate ride the same scope, so a new foreign stock costs the
        // data lane one dial, and a stock whose grid is kept and whose rate is kept (or needs none) costs none.
        let ask = source.scope();
        match vike_ibkr::instrument::any_symbol::forex_future::parse_class_name(&name) {
            Some(Err(why)) => return Err(verdict(format!("ibkr: {why}"))),
            Some(Ok(class)) => {
                return vike_ibkr::symbol_properties::quoted_class_facts(
                    class.money(),
                    || {
                        let roots = self
                            .ibkr_roots_for(&class)
                            .map_err(|why| Carried::Coded(verdict(why)))?;
                        kept.converting
                            .facts_other(&name, || source.class_facts_in(&ask, &class, roots))
                            .map(WireAnswer)
                            .map_err(Carried::Coded)
                    },
                    |currency| source.rate_for_in(&ask, currency),
                    || source.remembered_base(),
                )
                .map(|WireAnswer(wire)| wire)
                .map_err(|e| e.worded("ibkr"));
            }
            None => {}
        }
        vike_ibkr::symbol_properties::quoted_facts(
            &name,
            || {
                kept.converting
                    .facts(&name, || source.facts_any_currency_in(&ask, &name))
                    .map(WireAnswer)
                    .map_err(Carried::Coded)
            },
            || kept.converting.note(&name),
            |currency| source.rate_for_in(&ask, currency),
            || source.remembered_base(),
        )
        .map(|WireAnswer(wire)| wire)
        .map_err(|e| e.worded("ibkr"))
    }

    /// **The currency the account's money is in, as IBKR states it** (decision 0183, item 1): the base currency of
    /// the account summary, read on the gateway session's data connection when the adapter has come up, for an
    /// account whose node asked for it (`start.read_account_currency`: demo, an exposure ceiling armed, the venue
    /// converting). An account that never converts spends no dial on a currency it would not use. `None` for an
    /// account that is not `demo`, a cpapi account, and a gateway that states none within [`CURRENCY_READ_WAIT`] (the
    /// WHOLE read, dial and retries) and was never read in this process; the engine then keeps its ledger label
    /// and a stock quoted in another currency stays refused. The read is asked a few times inside that bound,
    /// because the data lane of the gateway's gate refuses a dial at once while another dial holds its turn; a
    /// read that does not come back falls back to the currency this process read before (the one the engine's
    /// ledger was anchored to), said at `warn`.
    #[cfg(feature = "ibkr")]
    pub(super) fn ibkr_account_currency(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<String> {
        if tier != AccountTier::Demo || !start.read_account_currency {
            return None;
        }
        let (_, source) = match self.ibkr_account(account, tier) {
            Ok(held) => held,
            Err(why) => {
                tracing::debug!(venue = %account.venue, "ibkr: the account's base currency is not read: {why}");
                return None;
            }
        };
        let read = vike_ibkr::symbol_properties::read_base_currency(
            |left| source.account_base_currency_within(left),
            CURRENCY_READ_WAIT,
            vike_ibkr::symbol_properties::BASE_PAUSE,
        );
        read.or_else(|| {
            let remembered = source.remembered_base()?;
            tracing::warn!(
                venue = %account.venue,
                "ibkr: the account's base currency could not be read now; the account is anchored to the \
                 currency this gatewayhub read before ({remembered})"
            );
            Some(remembered)
        })
    }

    /// **The cash-settled roots a dated future is judged against**: this lane's snapshot of the `ibkr_cash_settled_root`
    /// rows (decision 0234, amended 2026-11-13 and 2026-11-16), the table created now when the snapshot found none
    /// (`super::ibkr_roots`: IBKR's first future admission, never the server's start), or the refusal of every future
    /// when they could not be had, said before any request. A forex pair reads none.
    #[cfg(feature = "ibkr")]
    fn ibkr_roots_for(
        &self,
        class: &vike_ibkr::instrument::any_symbol::forex_future::ClassName,
    ) -> Result<Vec<String>, String> {
        match class {
            vike_ibkr::instrument::any_symbol::forex_future::ClassName::Forex(_) => Ok(Vec::new()),
            vike_ibkr::instrument::any_symbol::forex_future::ClassName::Future(_) => {
                super::ibkr_roots::roots_for_future(&self.snapshot().ibkr_cash_settled_roots)
                    .map_err(|why| format!("ibkr: {why}"))
            }
        }
    }

    /// The account's kept IBKR facts and the source that asks its gateway: the one place both facts verbs build
    /// them. Refused by name for a tier other than `demo` and for an account that holds no usable `ACCOUNT` field.
    #[cfg(feature = "ibkr")]
    fn ibkr_account(
        &self,
        account: AccountRef,
        tier: AccountTier,
    ) -> Result<
        AccountAndSource<
            vike_ibkr::symbol_properties::SymbolPropertiesKeyedSpecIbkr,
            vike_ibkr::instrument::any_symbol::socket::IbkrPropertiesSource,
        >,
        String,
    > {
        if tier != AccountTier::Demo {
            return Err(
                "ibkr: any-symbol admission is wired for a `demo` account only, so no stock \
                        is looked up for any other tier"
                    .to_string(),
            );
        }
        let config = self.with_lookup_inputs("ibkr", account, tier, |_, inputs| {
            vike_ibkr::config::load_ibkr_config_from(tier, &inputs.credentials, inputs.settings)
                // The lookup reads the account summary under the STORED number; one the exec learns from the
                // gateway at its connect is not this source's to know.
                .filter(|c| !c.account.is_empty())
                .ok_or_else(|| {
                    "ibkr: this account holds no usable ACCOUNT field (or its gateway rows or \
                     addresses do not load), so no stock is looked up for it"
                        .to_string()
                })
        })?;
        let kept = self.ibkr_accounts.of(account.label.text().unwrap_or_default(), None);
        let source = {
            let mut held = kept.source.lock().unwrap_or_else(PoisonError::into_inner);
            match held.as_ref() {
                Some(source) if source.serves(&config) => Arc::clone(source),
                _ => {
                    let source = Arc::new(
                        vike_ibkr::instrument::any_symbol::socket::IbkrPropertiesSource::new(
                            config,
                        ),
                    );
                    *held = Some(Arc::clone(&source));
                    source
                }
            }
        };
        Ok((kept, source))
    }

    /// **dukascopy's symbol facts**, from the account's instrument list as the JForex sidecar stated it at its login
    /// (`vike_dukascopy::feed::QuoteBus::instrument_list`, the process's bus): currency pairs quoted in the ledger's
    /// money (`vike_dukascopy::instrument::any_symbol::instrument_facts`); a metal or a CFD is answered only on the venue's
    /// own terms, which this answer has no sidecar to read, so it names that in words, and every other row is refused by
    /// name. With no list stated yet a currency pair quoted in USD (the ledger's money, `DEFAULT_CURRENCY`) is answered
    /// from the datahub's kept row of it (`vike_dukascopy::instrument::any_symbol::kept_pair_facts`: its tick, which a
    /// login stated, and the sidecar's floor), so a start of the account, which reads its mount before the sidecar logs
    /// in, is not held on its own login. Anything else is "not now" (`PROPERTIES_LIST_UNAVAILABLE`), never a default,
    /// and ⚠ before the first login of this process that does NOT clear: a start whose mount or leg is a metal, a CFD or
    /// a pair in another money is asked again without end, since only a started adapter logs in and
    /// `data catalog refresh` answers "no session held" (the shortcut below). No credential is read and
    /// nothing is dialled. Only a `demo` account is answered (the sidecar logs into a demo server only; a `live` account
    /// never runs). The refusal is the bridge's kind, worded by the caller (the converting path hands it to the bridge
    /// first).
    pub(super) fn dukascopy_symbol_facts(
        &self,
        _account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesError> {
        if let Some(why) = vike_dukascopy::ledger::tier_refusal(tier) {
            return Err(SymbolPropertiesError::Refused(why));
        }
        let Some(VenueAdapterRow::Adapter(_)) = row_of(self.registry, "dukascopy") else {
            return Err(SymbolPropertiesError::Refused(super::symbol_facts::NOT_ANSWERED.into()));
        };
        let rows = match vike_dukascopy::feed::process_bus().instrument_list() {
            Ok(rows) => rows,
            // No login stated the list yet (the start reads its mount before its sidecar logs in): a USD-quoted pair is
            // answered from the datahub's kept row of it, on the bridge's one law; anything else is not now, as it was.
            // shortcut: before the first login a metal, a CFD or a pair in another money stays "not now" and its start
            // is asked again without end (no session logs in to state the list); upgrade with a grid-only read that
            // takes a metal's or CFD's sizes from its `terms` line and a quoted pair's grid without its rate.
            Err(why) => {
                return self
                    .grid_cells
                    .kept_row(Venue::Dukascopy, symbol, None)
                    .and_then(|row| {
                        vike_dukascopy::instrument::any_symbol::kept_pair_facts(
                            &row,
                            DEFAULT_CURRENCY,
                        )
                    })
                    .map(|properties| SymbolPropertiesWire {
                        properties,
                        ..SymbolPropertiesWire::default()
                    })
                    .ok_or_else(|| SymbolPropertiesError::ListUnavailable(why.into()));
            }
        };
        // The node asks by the USER name; the account's list states the instrument under its kept row's wire name.
        let wire = vike_dukascopy::instrument::names::facts_wire_symbol(symbol)?;
        let properties = vike_dukascopy::instrument::any_symbol::instrument_facts(
            &rows,
            &wire,
            DEFAULT_CURRENCY,
        )
        .map_err(SymbolPropertiesError::Refused)?;
        Ok(SymbolPropertiesWire { properties, ..SymbolPropertiesWire::default() })
    }

    /// **dukascopy's symbol facts for a node that CONVERTS a quote currency** (decision 0183, phase 1; a metal or a
    /// CFD on the venue's own terms): the same static grid, but an instrument quoted in another currency than the
    /// account's is answered with its quote
    /// currency and the rate of the mid of the conversion pair, read from the SIDECAR'S OWN TICKS
    /// (`vike_dukascopy::ledger::quoted_facts`). The account's currency is what the sidecar's `ready` line states.
    /// Everything that keeps the lane from converting (a `live` tier, a jar that states no currency, a mount in
    /// another money, no sidecar) answers what [`Self::dukascopy_symbol_facts`] does, so its own fence stands.
    /// May block for a few seconds on the first tick of a conversion pair (the facts thread, never the reader's).
    pub(super) fn dukascopy_symbol_facts_quoted(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let Some(VenueAdapterRow::Adapter(_)) = row_of(self.registry, "dukascopy") else {
            return Err(verdict(super::symbol_facts::NOT_ANSWERED));
        };
        if tier != AccountTier::Demo {
            return self
                .dukascopy_symbol_facts(account, tier, symbol)
                .map_err(|e| worded("dukascopy", e));
        }
        // The node asks by the USER name; the lane reads the instrument by its kept row's wire name (decision 0290).
        let wire = vike_dukascopy::instrument::names::facts_wire_symbol(symbol)
            .map_err(|refusal| worded("dukascopy", refusal))?;
        vike_dukascopy::ledger::quoted_facts(
            &vike_dukascopy::feed::process_bus(),
            vike_dukascopy::feed::RATE_WAIT,
            &self.dukascopy_mount(account),
            &wire,
            || self.dukascopy_symbol_facts(account, tier, symbol),
            |properties, rate, ledger| {
                super::symbol_facts::wire_facts(properties, None, None, rate, Some(ledger))
            },
        )
        .map_err(|e| super::symbol_facts::worded("dukascopy", e))
    }
}
