//! The start itself and the posted-leverage handover and read-back around it.

use super::*;
use crate::refusals::RefusalGatewayhubGridStart;

/// **A start's declared legs as the fold keys them** (`vike_tradehub_core::symbol_grid`'s `declared_symbol_grids`): each
/// raw leg once, never a blank one or the mounted symbol.
fn declared_legs(start: &AdapterStart) -> Vec<&str> {
    let mut legs: Vec<&str> = Vec::new();
    for leg in &start.declared_legs {
        if !leg.trim().is_empty() && *leg != start.symbol && !legs.contains(&leg.as_str()) {
            legs.push(leg);
        }
    }
    legs
}

/// **A declared leg's facts, asked within the start's one `deadline`**: a lookup this daemon's facts budget refused
/// (`SymbolPropertiesRefusalCode::Busy`, one token back per `LOOKUP_REFILL`) is asked again every `LOOKUP_REFILL` while
/// that wait still ends before `deadline`, so a mount of more legs than a burst holds still starts, and no wait runs
/// past the deadline.
///
/// # Errors
/// The facts' refusal of `leg`, typed: `LegFactsNotNow` for a transient code (a `Busy` past the deadline included),
/// `LegFacts` for any other.
fn leg_facts_within<T>(
    leg: &str,
    venue: Venue,
    deadline: std::time::Instant,
    mut facts: impl FnMut() -> Result<T, SymbolPropertiesRefusal>,
) -> Result<T, RefusalGatewayhubGridStart> {
    let answer = loop {
        match facts() {
            Err(refusal)
                if refusal.code == SymbolPropertiesRefusalCode::Busy
                    && std::time::Instant::now() + symbol_facts::LOOKUP_REFILL < deadline =>
            {
                std::thread::sleep(symbol_facts::LOOKUP_REFILL);
            }
            answer => break answer,
        }
    };
    answer.map_err(|refusal| {
        let (leg, why) = (vike_marketdata::Symbol::new(leg), refusal.carried());
        if refusal.code.is_transient() {
            RefusalGatewayhubGridStart::LegFactsNotNow { leg, venue, why }
        } else {
            RefusalGatewayhubGridStart::LegFacts { leg, venue, why }
        }
    })
}

impl TradeLaneBridge {
    /// **The start itself**: [`TradeLane::start_adapter`]'s body over the venue half's own types, so
    /// the in-process roster tests can read what a refusal said.
    ///
    /// # Errors
    /// [`contract::VenueAdapterStartRefusal`] when the account does not run at its tier (decision 0156).
    pub(crate) fn start(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
        events: &EventSender,
        trigger: Option<Sender<()>>,
    ) -> Result<StartedAdapter, contract::VenueAdapterStartRefusal> {
        let label = account.label;
        let row = match row_of(self.registry, account.venue.word()) {
            Some(VenueAdapterRow::Adapter(row)) => *row,
            // The tradehub reads the table's facts before it asks, so these are defensive: the same
            // two answers `make_engine_for_account` always gave a venue with no bridge here.
            Some(VenueAdapterRow::FeatureAbsent { .. }) => {
                return Err(contract::VenueAdapterStartRefusal::of(ArmingBlock::FeatureAbsent));
            }
            None => return Err(contract::VenueAdapterStartRefusal::of(ArmingBlock::NoLiveArm)),
        };
        // No NEW venue session of an FX venue while the FX market is closed (owner ruling 2026-11-13): nothing is
        // read or dialled, and the tradehub starts the account itself at the open. A running adapter never gets
        // here (the session answers the same start from it), so a session logged in before the close runs on.
        if let Some(words) = self.fx_closed_words(account.venue.word()) {
            tracing::info!(venue = %account.venue, "{}: the adapter is not started: {words}", account.venue);
            return Err(contract::VenueAdapterStartRefusal {
                block: ArmingBlock::FxMarketClosed,
                text: Some(words),
            });
        }
        // FAIL CLOSED on a `venue_setting` read that failed: the empty map it left is not "no rows", and
        // a bridge started on its built-in defaults (ibkr's gateway, the polymarket market list, the
        // order-path opt-ins) is not the account the operator configured. The reason is named; the next
        // start re-reads the table. The session's `start_adapter_locked` logs the refusal, once.
        if let Some(why) = &self.snapshot().venue_settings_unread {
            return Err(contract::VenueAdapterStartRefusal {
                block: ArmingBlock::AdapterFailed,
                text: Some(format!(
                    "the venue_setting rows could not be read ({why}); {} does not start on built-in \
                     defaults — fix the settings database, the next start reads it again",
                    account.venue
                )),
            });
        }
        // The grid detector reads an account-read venue as the door does, this start's reads included: its reader is
        // this account's, from here on. The venues named, never "every one not lent": polymarket waits (the owner's
        // standing rule) and installs nothing.
        let lent = crate::trade::adapters::grid_cells::lent_venue(account.venue);
        let own_reader = (self.symbol_facts.is_some()
            && (crate::trade::adapters::grid_start::reads_the_account(account.venue)
                || account.venue == Venue::Ctrader))
            .then(|| self.read_account_grids(account, tier));
        // THE MOUNT AND EVERY DECLARED LEG START ON THE DATAHUB'S ROWS (decision 0337's auto-fetch; every venue whose grid
        // this daemon reads, the owner's rule of 2026-12-22): a symbol its kept list holds no grid of is read from the
        // venue (an account-read venue through the door's own facts of the account) and recorded by the datahub first,
        // all of them at once under one deadline; with no answer the account does not start, and nothing is ever judged
        // on another symbol's grid. Each leg is then judged on its OWN grid: a lent venue's as the door states it, an
        // account-read venue's (and its mounted symbol's) the datahub's row. The record wait and the legs' facts share ONE
        // window. The refusal is RENDERED (its id with its words): the session's `start_adapter_locked` logs a refused
        // start once, by its text; its block says whether the tradehub asks again on its backoff
        // (`RefusalGatewayhubGridStart::start_block`).
        let (mount_grid, legs) = if self.symbol_facts.is_some()
            && crate::trade::adapters::grid_start::starts_on_datahub_rows(account.venue)
        {
            let legs = declared_legs(start);
            let deadline =
                std::time::Instant::now() + crate::trade::adapters::grid_start::START_RECORD_WAIT;
            // A kept row of a venue whose facts write its price bands is read at once, the start not waiting for it.
            if crate::trade::adapters::grid_start::reads_kept_at_first_start(account.venue) {
                let symbols: Vec<&str> =
                    std::iter::once(start.symbol.as_str()).chain(legs.iter().copied()).collect();
                self.grid_cells.read_at_first_start(own_reader.clone(), account.venue, &symbols);
            }
            // This account's own reader (another account's start may have installed its own since), else the venue's.
            self.grid_cells
                .grids_at_start_by(
                    own_reader,
                    account.venue,
                    &start.symbol,
                    &legs,
                    deadline.saturating_duration_since(std::time::Instant::now()),
                )
                .and_then(|()| {
                    if lent {
                        self.declared_leg_grids(account, tier, &legs, deadline)
                            .map(|legs| (None, legs))
                    } else {
                        self.grid_cells
                            .kept_grids(account.venue, &start.symbol, &legs)
                            .map(|(mounted, legs)| (Some(mounted), legs))
                    }
                })
                .map_err(|refusal| contract::VenueAdapterStartRefusal {
                    block: refusal.start_block(),
                    text: Some(refusal.rendered()),
                })?
        } else {
            (None, Vec::new())
        };
        let snapshot = self.snapshot_for(account.venue.word(), start.withhold);
        // `ProfileRisk` is `Deserialize`-only and `vike-model` is a measured crate, so the wire carries
        // the one field a bridge reads of it and the daemon rebuilds the profile.
        let risk_profile = start.risk.map(|r| vike_model::ProfileRisk {
            leverage_max: r.max_leverage,
            ..Default::default()
        });
        // A venue that POSTS a leverage and a start that asks for the account's own figure
        // (decision 0182): the bridge is handed the figure as its profile's number, so its ONE
        // existing start-time write carries it, only when a read-only probe said the venue may be
        // asked; otherwise the profile goes through untouched (today's start).
        let risk_profile = self.posted_profile(account, tier, start, risk_profile)?;
        let bound = contract::contract_parts(
            row,
            contract::ContractCall {
                registry: self.registry,
                venue: account.venue.word(),
                symbol: &start.symbol,
                account: &label,
                declared_legs: &start.declared_legs,
                vars: &self.vars,
                events,
                reconcile_enabled: start.reconcile_enabled,
                reconcile_trigger: trigger,
                risk_profile: risk_profile.as_ref(),
                policy: Some(&snapshot),
                tier,
                halt_admit: start.halt_admit,
                market_slippage: start.market_slippage,
                fx_clock: self.fx_clock.as_ref(),
                order_sessions: &self.order_sessions,
                grids: self.grid_lender(account, tier),
            },
        )?;
        if let Some(confirmed) = bound.confirmed_book {
            self.confirmed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(account, confirmed);
        }
        // The key set the adapter was just built from (the lane's own snapshot: `snapshot_for` only ever
        // withholds, and a withheld start would not have come up), for the key-changed warning.
        self.started_keys.record(&self.snapshot().accounts, account, tier);
        if account.venue == Venue::Hyperliquid {
            self.watch_agent(account, tier);
        }
        let mut started = bound.started;
        // An account-read venue's mounted symbol is judged on the datahub's row, whether or not its bridge states a grid
        // of its own: one source, never a second beside it.
        if mount_grid.is_some() {
            started.grid = mount_grid;
        }
        // ONE source of a leg's grid: the door's facts on the datahub's row (an account-read venue's: the datahub's row)
        // replace any row the bridge read of the leg itself (hyperliquid's `meta`), so the engine and the wire judge the
        // leg on one grid.
        for (leg, grid) in legs {
            started.leg_grids.retain(|(held, _)| *held != leg);
            started.leg_grids.push((leg, grid));
        }
        Ok(started)
    }

    /// **Each declared leg's engine grid, as the door states it** (decision 0337; `TradeLane::symbol_facts`, the one
    /// derivation of a symbol's engine grid: the account's network's list, on the datahub's grid on every network, each
    /// venue spec's conversions and refusals), once `GridCells::grids_at_start` saw every leg's row recorded, each asked
    /// within the start's one `deadline` ([`leg_facts_within`]).
    ///
    /// # Errors
    /// The facts' refusal of a leg, typed: `LegFactsNotNow` for a transient code, `LegFacts` for any other.
    fn declared_leg_grids(
        &self,
        account: AccountRef,
        tier: AccountTier,
        legs: &[&str],
        deadline: std::time::Instant,
    ) -> Result<Vec<(String, vike_model::SymbolProperties)>, RefusalGatewayhubGridStart> {
        legs.iter()
            .map(|leg| {
                let facts = || TradeLane::symbol_facts(self, account, tier, leg);
                leg_facts_within(leg, account.venue, deadline, facts)
                    .map(|wire| ((*leg).to_string(), wire.properties))
            })
            .collect()
    }

    /// **The profile the bridge is started with** (decision 0182): `profile` itself unless this start
    /// asks a posting venue to hold the account's figure (`posted_leverage::asked_figure`) AND the venue's
    /// read-only probe says it may be asked, in which case the figure becomes the profile's
    /// `leverage_max`. A refused probe is said at WARN and leaves `profile` untouched, so the start is
    /// today's, including the default write; `leverage_cap` then answers the refusal to the tradehub.
    ///
    /// ⚠ **The one exception is a MAINNET LANE TWIN** (`posted_leverage::live_twin_must_hand_over`): its
    /// start would write the default (or the run profile's number) to the REAL account, so with no figure
    /// to ask, or a probe that refuses, the start is REFUSED here (`AdapterFailed`, in words) and the
    /// bridge is never started: no write, no session.
    ///
    /// # Errors
    /// [`contract::VenueAdapterStartRefusal`] for a mainnet lane twin whose figure cannot be handed to the venue.
    fn posted_profile(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
        profile: Option<vike_model::ProfileRisk>,
    ) -> Result<Option<vike_model::ProfileRisk>, contract::VenueAdapterStartRefusal> {
        let accounts = &self.snapshot().accounts;
        // Only THIS start may say what was handed over: whatever an earlier start of THIS venue's account
        // recorded is gone (the record is keyed by venue too: another venue's start touches none of it).
        self.posted_handovers.forget(account);
        // A withheld start is data-only: its credentials are not used, so nothing is written to the venue.
        let strict = start.withhold.is_none()
            && super::posted_leverage::live_twin_must_hand_over(accounts, account, tier);
        let refuse = |why: &str| {
            tracing::error!(
                venue = %account.venue, account = %account.label,
                "{}: the LIVE perp lane twin is NOT started: {why}. Nothing was written to the venue \
                 and no bridge was started (a start that cannot hand over the owner's leverage would \
                 write the default to the real account)",
                account.venue
            );
            contract::VenueAdapterStartRefusal {
                block: ArmingBlock::AdapterFailed,
                text: Some(format!(
                    "the live perp lane twin does not start: {why}. Nothing was written to the venue"
                )),
            }
        };
        let Some(candidate) = super::posted_leverage::asked_figure(accounts, account, tier, start)
        else {
            if strict {
                return Err(refuse(
                    "the start asks the venue for no leverage (the account row no longer states \
                     one, the table refuses the figure, or the node sent none)",
                ));
            }
            return Ok(profile);
        };
        // The account's modes are put right FIRST, through the bridge's own switch: the probe below refuses a
        // hedge / isolated / long-short account, and used to run before the start that fixes the mode, so an
        // account in such a mode was refused its figure at the very start that then switched it.
        self.heal_modes_before_probe(account, tier, &start.symbol);
        match super::posted_leverage::probe(
            &self.posted_reads,
            accounts,
            &self.urls_of(account.venue.word()),
            account,
            tier,
            &start.symbol,
            candidate,
        ) {
            Ok(()) => {
                tracing::info!(
                    venue = %account.venue, account = %account.label,
                    "{}: the account's leverage ({candidate}x) is what this start writes to the venue",
                    account.venue
                );
                self.posted_handovers.record(account, Ok(candidate));
                Ok(Some(super::posted_leverage::profile_with(profile, candidate)))
            }
            Err(why) => {
                if strict {
                    self.posted_handovers.record(account, Err(why.clone()));
                    return Err(refuse(&format!(
                        "the venue may not be asked to hold {candidate}x: {why}"
                    )));
                }
                tracing::warn!(
                    venue = %account.venue, account = %account.label,
                    "{}: the account's leverage ({candidate}x) is NOT written to the venue: {why}. The \
                     start is the one it always was, and the engine will stay at 1x",
                    account.venue
                );
                self.posted_handovers.record(account, Err(why));
                Ok(profile)
            }
        }
    }

    /// **The bridge's own mode switch, run BEFORE the lane's read-only probe reads the modes** (decision 0182,
    /// `VenueAdapter::heal_modes`): the same switch the bridge's exec thread makes at its start, on a one-shot
    /// client with the account's tier, host and credentials, so a hedge, isolated or long/short account that
    /// states a leverage is healed first and then probed, and gets its figure at its first start. It is called
    /// only where the probe is (the caller's `asked_figure` gate), and each bridge keeps its own gate (a
    /// mainnet account is never read or written for a mode). A mode the venue would not let the bridge fix is
    /// said at WARN and the probe goes on: it refuses the figure under its own reason, and the start is the one
    /// it always was.
    fn heal_modes_before_probe(&self, account: AccountRef, tier: AccountTier, symbol: &str) {
        let Some(VenueAdapterRow::Adapter(row)) = row_of(self.registry, account.venue.word())
        else {
            return;
        };
        let label = &account.label;
        let process = contract::process_facts();
        let inputs = contract::inputs_for(
            *row,
            label,
            &self.vars,
            tier,
            Some(self.snapshot()),
            &process,
            self.fx_clock.as_ref(),
        );
        if let Err(why) = row.heal_modes(&inputs, symbol) {
            tracing::warn!(
                venue = %account.venue, account = %label,
                "{}: the account's modes could not be put right before the leverage probe: {why}",
                account.venue
            );
        }
    }

    /// **What a posting venue confirms of the figure this start asked** (decision 0182): `None` when the
    /// start asks nothing, else the venue SEEN holding it (`Ok`, equal to the ask) or why not. Never
    /// kept: a re-ask on a running adapter reads the venue again, so a leverage changed on the venue
    /// since is seen, not replayed.
    pub(super) fn posted_leverage_cap(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<Result<f64, String>> {
        let accounts = &self.snapshot().accounts;
        let candidate = super::posted_leverage::asked_figure(accounts, account, tier, start)?;
        // The venue may hold the figure from an EARLIER run: that confirms nothing unless THIS start
        // handed the bridge the figure to write.
        if let Err(why) =
            super::posted_leverage::written_by_the_start(&self.posted_handovers, account, candidate)
        {
            return Some(Err(why));
        }
        Some(super::posted_leverage::confirm(
            &self.posted_reads,
            accounts,
            &self.urls_of(account.venue.word()),
            account,
            tier,
            &start.symbol,
            candidate,
        ))
    }

    /// `venue`'s address rows in this generation's snapshot: the ones its adapter's start reads
    /// (`AdapterInputs::settings`), so the leverage reader sits on the start's own hosts (decision 0265).
    fn urls_of(&self, venue: &str) -> vike_venues::venue_urls::VenueUrls {
        crate::data::venues::venue_urls(&self.snapshot().venue_settings, venue)
    }

    /// **What a posting venue confirms of the account's figure for a symbol admitted on demand**
    /// (decision 0182's per-symbol twin): `None` when nothing is asked of the venue (see
    /// [`TradeLane::symbol_leverage`]), else the venue SEEN holding the figure or why not.
    ///
    /// The figure is the running start's own (`posted_leverage::asked_figure`, the one gate), so a
    /// symbol is never asked for a number the mounted symbol would not have been. The mounted symbol is
    /// the start's (its write and read-back are `posted_leverage_cap`), and a spot symbol has no
    /// leverage. Everything else is the venue's: `posted_leverage::settle_symbol` reads, writes through
    /// the registry bridge's own `set_symbol_leverage` at most once, and reads back.
    pub(super) fn posted_symbol_leverage(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
        symbol: &str,
    ) -> Option<Result<f64, String>> {
        if symbol.eq_ignore_ascii_case(&start.symbol) {
            return None;
        }
        let label = account.label;
        let accounts = &self.snapshot().accounts;
        let candidate = super::posted_leverage::asked_figure(accounts, account, tier, start)?;
        // A spot pair has no leverage (the gate above passes only bybit, okx and binance).
        if vike_catalog::names_spot_pair(account.venue.word(), symbol) {
            return None;
        }
        let Some(VenueAdapterRow::Adapter(row)) = row_of(self.registry, account.venue.word())
        else {
            return Some(Err(format!(
                "{}: this build carries no adapter to write {symbol}'s leverage",
                account.venue
            )));
        };
        // A hedge or isolated symbol is put right before the probe in `settle_symbol` reads it (bybit's mode is
        // the SYMBOL's, binance's margin type too): the symbol's figure then lands at this commit and not at a
        // later one.
        self.heal_modes_before_probe(account, tier, symbol);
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
        Some(super::posted_leverage::settle_symbol(
            &self.posted_reads,
            accounts,
            inputs.settings.urls(),
            account,
            tier,
            symbol,
            candidate,
            |figure| row.set_symbol_leverage(&inputs, symbol, figure),
        ))
    }
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod start_tests;
