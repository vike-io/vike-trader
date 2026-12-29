//! N strategies on ONE paper core: the multi-mount spec, its fill log, and its paper builder.

use std::sync::{Arc, Mutex};

use vike_core::{CoreConfig, CoreHandle, Mount, spawn_core_multi};
use vike_execution::{Account, BalanceMode, Engine, ExecutionClient};
use vike_model::Fill;
use vike_model::accounts::account_keys::AccountRef;
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;

use super::config::MountPlacement;
#[cfg(doc)]
use super::paper::build_paper_strategy_core_with;
use super::paper::{StrategyCorePaperConfig, not_running_key, paper_book};

/// One strategy on one series: the unit the MULTI-mount builders take N of (split-plane I10:
/// strategies sharing a venue account share a PROCESS). The single-mount builders' `strategy` +
/// [`MountPlacement`] pair, named so a call site says which slot is which.
///
/// ⚠ A distinct `spec.controller_id` per mount is the CALLER's job: `vike_core`'s `assemble_core`
/// PANICS on two mounts deriving one mount id (it would share a state sidecar and a journal key).
/// The daemon derives `{venue}__{symbol}__{interval}__{strategy-identity}` and refuses duplicates
/// at profile LOAD (`vike_tradehub::config::ProfileDaemon::validate`), naming both rows.
pub struct MountBuild {
    /// What the daemon's mount resolution returns for the profile's strategy file (or a boxed
    /// `strategies/market_making/spread_maker.rs`'s `SpreadMaker::from_params`), with the mint gate a sandboxed one
    /// mounts under inside it (`vike_core::StrategyMounted`, decision 0313 as amended 2026-12-21): an in-process strategy
    /// converts with `.into()`, a sandboxed one is built gated by [`StrategyHosted::into_build`], a root's one way to
    /// mount it.
    pub strategy: vike_core::StrategyMounted,
    /// The strategy-free half: venue / symbol / interval / seed + the paper commission scalars.
    pub spec: MountPlacement,
}

/// **A mount's strategy, and where it runs**: in this process, or in a sandboxed process of its own behind its proxy,
/// which carries the mount's mint gate, so [`Self::into_build`] puts that gate inside the mount's strategy handle
/// (`vike_core::StrategyMounted::gated`, decision 0313 as amended 2026-12-21). What a root carries while a mount may
/// still turn out sandboxed; it reads the strategy through `Deref`.
pub enum StrategyHosted {
    /// An in-process strategy (a `.rhai` file, a compiled-in one, a placeholder): one copy of its counter, no gate.
    InProcess(Box<dyn for<'a> vike_model::Strategy<vike_core::LiveBroker<'a>> + Send>),
    /// A `.rs` file's sandboxed proxy.
    Sandboxed(crate::remote_strategy::StrategySandboxed),
}

impl StrategyHosted {
    /// The mount of this strategy on `spec`, a sandboxed one's with its proxy's own gate.
    #[must_use]
    pub fn into_build(self, spec: MountPlacement) -> MountBuild {
        let strategy = match self {
            StrategyHosted::InProcess(strategy) => strategy.into(),
            StrategyHosted::Sandboxed(sandboxed) => {
                let (proxy, gate) = sandboxed.into_parts();
                vike_core::StrategyMounted::gated(proxy, gate)
            }
        };
        MountBuild { strategy, spec }
    }

    /// The in-process strategy boxed, for a door that mounts no sandboxed one (a runtime mount: the core's
    /// `vike_core::StrategyFactory`); a sandboxed one is handed back.
    ///
    /// # Errors
    /// The sandboxed strategy, which mounts only through [`Self::into_build`].
    pub fn into_in_process(
        self,
    ) -> Result<
        Box<dyn for<'a> vike_model::Strategy<vike_core::LiveBroker<'a>> + Send>,
        crate::remote_strategy::StrategySandboxed,
    > {
        match self {
            StrategyHosted::InProcess(strategy) => Ok(strategy),
            StrategyHosted::Sandboxed(sandboxed) => Err(sandboxed),
        }
    }
}

impl std::ops::Deref for StrategyHosted {
    type Target = dyn for<'a> vike_model::Strategy<vike_core::LiveBroker<'a>> + Send;

    fn deref(&self) -> &Self::Target {
        match self {
            StrategyHosted::InProcess(strategy) => &**strategy,
            StrategyHosted::Sandboxed(sandboxed) => sandboxed.proxy(),
        }
    }
}

impl MountBuild {
    /// Lower into the core's [`Mount`]: every live builder lowers through it ([`crate::build_live_strategy_core`]'s
    /// `fold_strategy_mount`, [`crate::build_live_multi_strategy_core_armed`], the cross-exchange maker's live mount),
    /// so do [`build_paper_multi_strategy_core_with`] and a `.rs` mount the daemon hands the core once its build
    /// answers. Only [`build_paper_strategy_core_with`] spells its own, its mount's `account` always `None`.
    pub fn into_mount(self) -> Mount {
        Mount {
            order_client_id_code: self.spec.order_client_id_code,
            account: self.spec.account,
            symbols: self.spec.legs.clone(),
            controller_id: self.spec.controller_id.clone(),
            venue: self.spec.venue,
            symbol: self.spec.symbol.clone(),
            interval: self.spec.interval.to_string(),
            strategy: self.strategy,
            underlying_symbol: self.spec.underlying_symbol.clone(),
        }
    }
}

/// One paper BOOK's fill log, keyed by its account's route word (the bare venue for the default account,
/// `venue#LABEL` for a labelled one) and the symbol it stamps on its fills
/// ([`MountMultiCore::fills`]' element; named for clippy's `type_complexity`).
pub type MountMultiFills = ((String, String), Arc<Mutex<Vec<Fill>>>);

/// The spawned multi-strategy PAPER mount: the [`CoreHandle`] plus each paper book's fill log, the
/// attribution a multi-mount test asserts on ("mount B's fill landed in mount B's book").
pub struct MountMultiCore {
    pub handle: CoreHandle,
    /// One per distinct `(account, symbol)`: two strategies on one series of one account share one book.
    pub fills: Vec<MountMultiFills>,
}

/// N strategies / venues / symbols on ONE paper core: the multi-mount twin of
/// [`build_paper_strategy_core_with`] (split-plane I10), the rehearsal path for a `[[mounts]]`
/// daemon profile. The layout answers the single-mount tripwire BY CONSTRUCTION:
///
/// * **one [`Engine`] per DISTINCT account** (its venue and its label, [`crate::paper_account_of`]), under that
///   account's route key: `spawn_core_multi` routes events and `OrderIntent::Submit` by account; each engine
///   keeps its own `Account`/[`RiskGate`] (the cross-venue and cross-account firewall), so two paper accounts of
///   one venue never share a position, cash or a risk gate;
/// * **one [`ExecutionClientPaper`] per distinct `(account, symbol)`**: an account spanning several
///   symbols gets a [`vike_paper::ExecutionClientPaperMulti`] (routed by `request.symbol`, a miss
///   synthesizing the terminal `OrderRejected`) and the extra symbols land in
///   [`Engine::extra_symbols`] so their events fold. That is the switch [`MountPlacement::legs`]
///   demands: a single-symbol book stamps its OWN symbol on every fill and would hide misrouting.
///
/// A mount's declared `spec.legs` get a book each the same way, so a two-leg mount's fills land in
/// each leg's own book, on the account the core routes the leg to (`vike_core::MountLeg::account`: the one it
/// names, else the mount's own on the mount's venue, else its venue's default one). A leg on ANOTHER venue
/// (`vike_core::MountLeg::at`, the cross-exchange maker's hedge) gets that account's engine and book: the
/// account's own mounts' symbols first, then the legs other mounts send there.
///
/// An account engine's seed is the SUM of its mounts' `seed_cash`; an account only a declared leg reaches
/// is seeded with the declaring mounts' `seed_cash` (each account a mount trades is a paper account of
/// its own, at the mount's one seed). `CoreConfig::seed_cash` is the primary account's sum, so the
/// drawdown denominator (`Σ seed + own PnL`) counts each row once. A set
/// `StrategyCorePaperConfig::account_seed` (the shipped daemon's one paper balance) replaces every one of those sums.
///
/// A mount whose account does not run (`StrategyCorePaperConfig::not_running`: the live switch off, no row; decision
/// 0305's ruling 3) gets no paper book: it starts halted on its account's placeholder
/// (`vike_core::not_running_placeholder`), and so does a leg it names on such an account. A plain leg on a venue whose
/// default account is listed gets no book and its orders are refused `AccountNotRunning`, as on the live node. A core
/// of such mounts alone holds no account (`vike_core::spawn_core_without_accounts`).
///
/// PANICS on an empty `mounts` (programmer error) and, via `assemble_core`, on two mounts sharing
/// a derived mount id (the daemon refuses that at LOAD: [`MountBuild`]).
pub fn build_paper_multi_strategy_core_with(
    mounts: Vec<MountBuild>,
    opts: StrategyCorePaperConfig,
) -> MountMultiCore {
    build_paper_multi(mounts, opts, None)
}

/// [`build_paper_multi_strategy_core_with`], and with `adopt` (the single-mount builder's labelled account) the
/// restore puts that account's book back from where a build before per-account engines journaled it
/// ([`adopt_venue_keyed_book`]).
pub(super) fn build_paper_multi(
    mounts: Vec<MountBuild>,
    opts: StrategyCorePaperConfig,
    adopt: Option<AccountRef>,
) -> MountMultiCore {
    assert!(!mounts.is_empty(), "a multi-strategy paper mount needs at least one mount");
    let StrategyCorePaperConfig {
        risk_limits,
        equity_sample,
        on_equity_sample,
        state_dir,
        state_save,
        moment_timeout_ms,
        readiness_gate,
        oco_cancel_sibling_on_dead_exit,
        cancel_orders_on_shutdown,
        halt,
        // answers runtime `Command::MountStrategy` as the single-mount builder does.
        strategy_factory,
        journal,
        journal_stage_holder,
        order_owners,
        journal_restore,
        charge_paper_funding,
        funding_history,
        input_opener,
        series_calendar,
        session_rows,
        mounts_awaiting_strategy,
        account_seed,
        journal_forecasts,
        order_client_id_past_sessions,
        order_client_id_session_recorder,
        not_running,
        cash_accounts,
        exchange,
    } = opts;
    // The venue a declared leg trades on: its own (`vike_core::MountLeg::at`), else the mount's.
    let leg_venue = |s: &MountPlacement, leg: &vike_core::MountLeg| leg.venue.unwrap_or(s.venue);
    // A mount on an account that does not run (`StrategyCorePaperConfig::not_running`, decision 0305's ruling 3)
    // gets no paper book: it waits on its account's placeholder, below.
    let running: Vec<&MountBuild> = mounts
        .iter()
        .filter(|m| not_running_key(&not_running, m.spec.venue, m.spec.account.as_ref()).is_none())
        .collect();
    // The account a declared leg books on, the core's own rule (`vike_core::MountLeg::account`): the one it names,
    // else the mount's own on the mount's venue, else its venue's default one; `None` when that account does not
    // run: the leg then waits on its placeholder, below.
    let leg_book = |s: &MountPlacement, leg: &vike_core::MountLeg| {
        let venue = leg_venue(s, leg);
        let account = if leg.names_an_account() {
            AccountRef { venue, label: leg.account.unwrap_or_default() }
        } else if venue == s.venue {
            crate::paper_account_of(s)
        } else {
            AccountRef::sole_account_of(venue)
        };
        not_running_key(&not_running, venue, Some(&account.label)).is_none().then_some(account)
    };
    // Distinct accounts in declaration order, the mounts' own accounts before an account only a leg
    // reaches: engine order is observable (snapshot rows; the multi_mount reordering-stability
    // property).
    let mut accounts: Vec<AccountRef> = Vec::new();
    let mut leg_accounts: Vec<AccountRef> = Vec::new();
    for m in &running {
        leg_accounts.extend(m.spec.legs.iter().filter_map(|l| leg_book(&m.spec, l)));
    }
    for account in running.iter().map(|m| crate::paper_account_of(&m.spec)).chain(leg_accounts) {
        if !accounts.contains(&account) {
            accounts.push(account);
        }
    }
    let mut fills: Vec<MountMultiFills> = Vec::new();
    #[expect(clippy::type_complexity)] // a boxed client names its table type (0317, 2026-12-28)
    let mut engines: Vec<(
        f64,
        Engine<Box<dyn ExecutionClient<Sessions = vike_order_sessions::OrderSessions> + Send>>,
    )> = Vec::new();
    for &key in &accounts {
        let (id, venue) = (key.venue, key.venue.word());
        let account_specs: Vec<&MountPlacement> =
            running.iter().map(|m| &m.spec).filter(|s| crate::paper_account_of(s) == key).collect();
        // The mounts of other accounts sending a leg here.
        let leg_specs: Vec<&MountPlacement> = running
            .iter()
            .map(|m| &m.spec)
            .filter(|s| {
                crate::paper_account_of(s) != key
                    && s.legs.iter().any(|l| leg_book(s, l) == Some(key))
            })
            .collect();
        // Distinct symbols in mount order, each mount's own before its declared legs, then the legs
        // other accounts' mounts send here; the FIRST mount naming one supplies its book's commission/slippage
        // scalars.
        let mut symbol_specs: Vec<(&str, &MountPlacement)> = Vec::new();
        for s in account_specs.iter().chain(leg_specs.iter()).copied() {
            let own = (crate::paper_account_of(s) == key).then_some(s.symbol.as_str());
            let legs = s.legs.iter().filter(|l| leg_book(s, l) == Some(key));
            for symbol in own.into_iter().chain(legs.map(|l| l.symbol.as_str())) {
                if !symbol_specs.iter().any(|(p, _)| *p == symbol) {
                    symbol_specs.push((symbol, s));
                }
            }
        }
        let seeded = if account_specs.is_empty() { &leg_specs } else { &account_specs };
        let seed: f64 = account_seed.unwrap_or_else(|| seeded.iter().map(|s| s.seed_cash).sum());
        // each given the run part's `[exchange]` (decision 0327)
        let books: Vec<ExecutionClientPaper> = symbol_specs
            .iter()
            .map(|(symbol, s)| {
                vike_paper::exchange_terms(
                    paper_book(id, symbol, s, &halt),
                    &exchange,
                    s.quotes_maker,
                )
            })
            .collect();
        for b in &books {
            fills.push(((key.word(), b.symbol().to_string()), Arc::clone(&b.fills)));
        }
        let primary_symbol = symbol_specs[0].0.to_string();
        let extra_symbols: Vec<vike_marketdata::Symbol> = symbol_specs[1..]
            .iter()
            .map(|(symbol, _)| vike_marketdata::Symbol::new(symbol))
            .collect();
        let client: Box<dyn ExecutionClient<Sessions = vike_order_sessions::OrderSessions> + Send> =
            if books.len() == 1 {
                Box::new(books.into_iter().next().expect("exactly one book"))
            } else {
                let mut multi = vike_paper::ExecutionClientPaperMulti::new();
                for b in books {
                    multi.add_book(b);
                }
                Box::new(multi)
            };
        // A CASH account (`StrategyCorePaperConfig::cash_accounts`, decision 0338) books every symbol `Cash`.
        let cash_account = cash_accounts.contains(&key);
        let mut engine = Engine::new(
            Account::new(
                1.0,
                id,
                crate::paper_contract_value_grid(
                    id,
                    symbol_specs.iter().map(|(symbol, _)| *symbol),
                ),
                BalanceMode::Delta,
            )
            .with_default_margin_modes(crate::arming::account_margin_mode_grid(
                &primary_symbol,
                symbol_specs[1..].iter().map(|(symbol, _)| *symbol),
                vike_model::MarginMode::Cross,
                cash_account,
            )),
            RiskGate::new(risk_limits.clone()),
            client,
            id,
            &primary_symbol,
        );
        engine.set_extra_symbols(extra_symbols);
        // `Engine::new` seeds the venue's default account: a labelled account's engine answers to its own key.
        engine.route_key = key;
        // A simulated book, and it says so: the journal's snapshot then names its tier, so the live
        // daemon's boot restore refuses a paper book instead of adopting it.
        engine.set_tier(vike_model::AccountTier::Paper);
        // Every spot pair it trades is `Cash`, as live books it (the spot rule), and on a cash account every symbol.
        let stated =
            if cash_account { vike_model::MarginMode::Cash } else { vike_model::MarginMode::Cross };
        for (symbol, _) in &symbol_specs {
            crate::arming::admit_spot_cash(&mut engine.account, venue, symbol, stated);
        }
        engines.push((seed, engine));
    }
    // The placeholders of the accounts that do not run that a mount or a named leg trades (`vike_core::not_running_placeholder`),
    // each once, and their rows for the core: an order to one is refused by name, a mount on one hears why.
    let mut placeholders: Vec<
        Engine<Box<dyn ExecutionClient<Sessions = vike_order_sessions::OrderSessions> + Send>>,
    > = Vec::new();
    let mut routes: Vec<(
        vike_model::Venue,
        String,
        Option<vike_model::accounts::account_keys::AccountLabel>,
    )> = Vec::new();
    for m in &mounts {
        routes.push((m.spec.venue, m.spec.symbol.clone(), m.spec.account));
        for leg in m.spec.legs.iter().filter(|l| l.names_an_account()) {
            routes.push((leg_venue(&m.spec, leg), leg.symbol.clone(), leg.account));
        }
    }
    for (venue, symbol, account) in routes {
        let Some(key) = not_running_key(&not_running, venue, account.as_ref()) else { continue };
        // (No paper engine carries the key: an engine is built only for an account that runs.)
        if placeholders.iter().any(|p| p.route_key == key) {
            continue;
        }
        let client: Box<dyn ExecutionClient<Sessions = vike_order_sessions::OrderSessions> + Send> =
            Box::new(vike_core::replay::ExecutionClientJournalReplay::<
                vike_order_sessions::OrderSessions,
            >::default());
        placeholders.push(vike_core::not_running_placeholder(client, key, &symbol));
    }
    let mut mount_strategy_files = std::collections::HashMap::new();
    let mut mount_fills_at_close = std::collections::HashSet::new();
    for m in &mounts {
        m.spec.name_strategy_file(&mut mount_strategy_files, &mut mount_fills_at_close);
    }
    let mut iter = mounts.into_iter();
    let first = iter.next().expect("asserted non-empty above");
    let mut config = CoreConfig {
        seed_cash: engines.first().map_or(0.0, |(seed, _)| *seed),
        strategy: Some(first.into_mount()),
        extra_mounts: iter.map(MountBuild::into_mount).collect(),
        mount_strategy_files,
        mount_fills_at_close,
        equity_sample,
        on_equity_sample,
        // The runtime mounts' record, as the single-mount builder arms it.
        mount_topology: state_dir
            .as_deref()
            .map(|d| Box::new(crate::mount_topology::MountTopologyFile::in_state_dir(d)) as _),
        state_dir,
        state_save,
        moment_timeout_ms,
        readiness_gate,
        // Journal exactly as the single-mount builder does: the CALLER's resolved answer, with no
        // second resolution of its own (`StrategyCorePaperConfig::journal`), its stages held as it says.
        journal,
        journal_stage_holder,
        journal_forecasts,
        oco_cancel_sibling_on_dead_exit,
        cancel_orders_on_shutdown,
        // `None` ⇒ runtime `Command::MountStrategy` refuses (the opts field).
        strategy_factory,
        // `None` ⇒ no order-ownership file (the opts field, decision 0113).
        order_owners: order_owners.map(|log| Box::new(log) as _),
        // Paper books live in memory (the single-mount builder's note, decision 0127).
        restored_paper_orders_gone: true,
        // The paper engines pay funding from the venue's public rate (the opts field), and a restart
        // catches up the settlements they missed from the stored series.
        charge_paper_funding,
        funding_history,
        // A mount's inputs, read where the live arm reads them, and each series' calendar (the opts fields).
        input_opener,
        series_calendar,
        // ...and the kept rows a restart's closed trades read a market's class from (the opts field).
        session_rows,
        // A mount whose strategy file is still building is parked by the core (the opts field).
        mounts_awaiting_strategy,
        // This install's past order client id sessions (the opts field).
        order_client_id_past_sessions,
        // ...and where the session it mints under is recorded before it mints (the opts field).
        order_client_id_session_recorder,
        // Every account that does not run here, with why (decision 0305's ruling 3), as the live node passes them:
        // a mount or a named leg waits on its placeholder, and a PLAIN leg on a venue whose default account is
        // listed is refused by name (`AccountNotRunning`), never lowered onto engine 0. Not a key a paper book
        // runs under.
        not_running: not_running
            .into_iter()
            .filter(|nr| !engines.iter().any(|(_, e)| Some(e.route_key) == nr.account_key()))
            .collect(),
        ..CoreConfig::default()
    };
    if let Some(restore) = journal_restore {
        restore.apply_to(&mut config);
        if let Some(key) = adopt {
            adopt_venue_keyed_book(&mut config.restored_engines, key);
        }
    }
    let handle = if engines.is_empty() {
        // Every mount waits on an account that does not run: the core holds no account (decision 0283).
        let client: Box<dyn ExecutionClient<Sessions = vike_order_sessions::OrderSessions> + Send> =
            Box::new(vike_core::replay::ExecutionClientJournalReplay::<
                vike_order_sessions::OrderSessions,
            >::default());
        vike_core::spawn_core_without_accounts(client, placeholders, config)
    } else {
        let (_, primary_engine) = engines.remove(0);
        engines.extend(placeholders.into_iter().map(|p| (0.0, p)));
        spawn_core_multi(primary_engine, engines, config)
    };
    // The core's trading status mirrors the sentinel these books watch (`crate::core_status`'s one place).
    crate::core_status::start_core_status(&handle, halt.resolve(), &[]);
    MountMultiCore { handle, fills }
}

/// **Re-key to `key` the ONE paper book its venue's bare key holds**, unless `key` holds a book of its own: a
/// single-mount paper core before per-account engines ran a labelled account on its venue's default engine, so its
/// journal holds that account's positions, resting orders and trading state under the bare venue, which no engine
/// carries now (the boot restore would drop it, `RESTORE ENGINE SKIPPED`).
///
/// shortcut: a one-time upgrade bridge, drop it once no journal before per-account paper engines is left.
fn adopt_venue_keyed_book(snaps: &mut [vike_execution::EngineSnapshot], key: AccountRef) {
    if snaps.iter().any(|s| s.account() == (key, false)) {
        return; // every restart after the first, and a book the live arm journaled
    }
    use vike_model::AccountTier::Paper;
    let bare = AccountRef::sole_account_of(key.venue);
    let bare_paper = |s: &&mut vike_execution::EngineSnapshot| {
        s.account() == (bare, false) && matches!(s.tier, None | Some(Paper))
    };
    let mut found = snaps.iter_mut().filter(bare_paper);
    if let (Some(snap), None) = (found.next(), found.next()) {
        tracing::warn!(route_key = %key, "the paper book journaled under `{bare}` is adopted");
        snap.route_key = Some(key);
    }
}
