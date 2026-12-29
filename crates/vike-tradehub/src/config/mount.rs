//! `ProfileDaemon`'s lowering into what the mount builders are handed: the strategy FILE it resolves
//! (`resolve_mount`, the header's params checks `check_params`, the `.rhai` half `resolve_script`,
//! the `.rs` half through `config/sandboxed.rs`) and the strategy-free mount spec it lowers into
//! (`to_mount_spec`).
//!
//! Split out of `config.rs`'s one `impl ProfileDaemon` by concern. `use super::*` brings in the
//! parent module's imports and items.

use std::path::Path;

use vike_strategy::file::scan::StrategyFileLanguage;
use vike_strategy::file::{StrategyFileFill, StrategyFileHeader, StrategyFileRunsOn};

use super::*;
use crate::refusals::RefusalTradehubMountProfile;

impl ProfileDaemon {
    /// Resolve this profile's strategy FILE under `strategies` (the project's strategies folder),
    /// **saying WHERE it runs** ([`MountResolvedStrategy`]). `live` is the daemon's live gate
    /// (`flags.tradehub_live`): a file whose header does not say `runs_on = "live"` is refused there.
    ///
    /// In order, each step a refusal in words, all before any core spawns:
    ///
    /// 1. the path rule (`vike_strategy::file::scan::resolve`: relative, no `..`, `.rs` or `.rhai`;
    ///    [`Self::validate`] already refused the rest at load) and the read (a regular file within
    ///    `crate::mount_factory::MAX_STRATEGY_FILE_BYTES`, or what a wire mount read at the door);
    /// 2. the file's header ([`StrategyFileHeader::parse`]) and where it may run;
    /// 3. the `[strategy.params]` table against the header's declarations ([`Self::check_params`]);
    /// 4. a `.rhai` file compiles in this process ([`Self::resolve_script`]); a `.rs` file opens in
    ///    its own sandboxed process ([`sandboxed::open`]), whose own refusal comes back verbatim.
    ///
    /// The audit line: ONE INFO line carries the file and the sha256 of the bytes that were ACTUALLY
    /// read — the answer to "which code traded", which a path alone cannot give (the file can be
    /// edited between restarts). [`MountResolvedStrategy`] carries both, so a test asserts them without a
    /// log subscriber.
    ///
    /// # Errors
    ///
    /// The refusal, naming the file.
    pub fn resolve_mount(
        &self,
        strategies: &Path,
        live: bool,
    ) -> Result<MountResolvedStrategy, String> {
        self.resolve_mount_with(strategies, live, &sandboxed::open)
    }

    /// [`Self::resolve_mount`] for the daemon's START, which never waits for a build (the owner's ruling of
    /// 2026-11-14): a `.rs` file is judged as [`Self::resolve_mount`] judges it (the file, its header, where it
    /// may run, its params, its sha256) and NOT built. Its strategy is a placeholder the core parks, and the
    /// build it waits for comes back beside it ([`SandboxBuild`], keyed under `controller_id`, the id the core
    /// names the mount by), for a thread of its own to run once the node is up. A `.rhai` file resolves
    /// exactly as [`Self::resolve_mount`] resolves it, and `None` comes back beside it.
    ///
    /// # Errors
    ///
    /// As [`Self::resolve_mount`], minus the build's and the child's own refusals, which come later.
    pub fn resolve_mount_awaiting_build(
        &self,
        strategies: &Path,
        live: bool,
        controller_id: Option<&str>,
    ) -> Result<(MountResolvedStrategy, Option<SandboxBuild>), String> {
        let kept = std::cell::RefCell::new(None);
        let mounted = self.resolve_mount_with(strategies, live, &|request: &SandboxOpen<'_>| {
            Ok(sandboxed::awaiting_build(request, controller_id, &kept))
        })?;
        Ok((mounted, kept.into_inner()))
    }

    /// [`Self::resolve_mount`] with the `.rs` arm's opener named: the daemon passes
    /// [`sandboxed::open`], a test of the resolution around it a stand-in.
    ///
    /// # Errors
    ///
    /// As [`Self::resolve_mount`].
    pub fn resolve_mount_with(
        &self,
        strategies: &Path,
        live: bool,
        open_sandboxed: &dyn Fn(&SandboxOpen<'_>) -> Result<SandboxOpened, String>,
    ) -> Result<MountResolvedStrategy, String> {
        // `validate` refused a profile naming no file at load; a hand-built one gets the same words.
        let Some((s, file)) = self.strategy.as_ref().and_then(|s| Some((s, s.file.as_deref()?)))
        else {
            return Err(no_file_refusal());
        };
        // A mount trades only the user's own copy; the library is read-only (the owner's ruling of 2026-12-10).
        if let Some(own) = vike_strategy::library_relative(file) {
            let own = own.to_string();
            return Err(RefusalTradehubMountProfile::LibraryFile { file: file.to_string(), own }
                .to_string());
        }
        let path = vike_strategy::file::scan::resolve(strategies, file)?;
        if !path.exists() && library_holds(file) {
            return Err(
                RefusalTradehubMountProfile::OnlyInLibrary { file: file.to_string() }.to_string()
            );
        }
        let source = crate::mount_factory::strategy_source(&path)?;
        let sha256 = vike_hub_protocol::hash::sha256_hex(source.as_bytes());
        // `scan::resolve` admits nothing but the two languages; a `.rhai` header pinning an SDK is
        // refused here as at every door (`StrategyFileHeader::parse_file`).
        let language =
            vike_strategy::file::scan::language_of(&path).unwrap_or(StrategyFileLanguage::Rust);
        let header = StrategyFileHeader::parse_file(&source, language).map_err(|e| {
            RefusalTradehubMountProfile::HeaderRefused { file: file.to_string(), why: e }
                .to_string()
        })?;
        runs_here(file, &header, live)?;
        self.check_params(file, &header, &s.params)?;
        let fill_at_close = header.strategy.fill == StrategyFileFill::Close;
        let quotes_maker = header.strategy.quotes_maker;
        let mounted = match language {
            StrategyFileLanguage::Rhai => {
                // the size an entry stating none takes: the mount's `size`, else the header's (`check_params` judged it)
                let size = header.trade_size(&s.params).map_err(|e| e.to_string())?.size;
                let strategy =
                    Self::resolve_script(file, &source, s, self.mount_symbol(), size, strategies)?;
                MountResolvedStrategy::Script {
                    strategy,
                    path: file.to_string(),
                    sha256: sha256.clone(),
                    params: script_params_line(file, &s.params),
                    fill_at_close,
                    quotes_maker,
                }
            }
            StrategyFileLanguage::Rust => {
                let mount = self.to_mount_spec()?;
                // On PAPER the floor prices what the mount's book charges: its cost params, a zero included (a
                // `.rs` file states nothing else to this process, and a cost param the grammar refuses stops the
                // mount after this: `crates/vike-tradehub/src/tradehub_cli/profile.rs`'s `mount_costs`). Under
                // the live switch the venue charges what it charges, so the table's row arms it.
                // shortcut: a `paper`-tier account under the live switch keeps the table's floor (its tier is read
                // from the account table after this resolution); pass its costs once the tier is known here.
                let paper_costs = if live {
                    None
                } else {
                    vike_fills::costs::costs_of(&s.params, None, None).ok()
                };
                let commission_round_trip_maker =
                    vike_tradehub_core::commission_round_trip_maker_for(
                        mount.venue.word(),
                        &mount.symbol,
                        paper_costs.as_ref(),
                    );
                let opened = open_sandboxed(&SandboxOpen {
                    strategies,
                    file,
                    path: &path,
                    source: &source,
                    sha256: &sha256,
                    header: &header,
                    params: &s.params,
                    mount: &mount,
                    commission_round_trip_maker,
                    live,
                })?;
                let params = echo_params_line(file, &opened.echo);
                MountResolvedStrategy::Sandboxed {
                    strategy: opened.strategy,
                    path: file.to_string(),
                    sha256: sha256.clone(),
                    params,
                    remote: opened.remote,
                    fill_at_close,
                    quotes_maker,
                    sdk: opened.sdk,
                }
            }
        };
        // The audit trail: WHICH code trades. INFO, once, at resolve — which `main` runs immediately
        // before either mount builder, so this line sits directly above the mount announcement in the
        // log, paper and live alike.
        let runs = match &mounted {
            MountResolvedStrategy::Script { .. } => "in this process",
            MountResolvedStrategy::Sandboxed { .. } => "in a sandboxed process",
        };
        tracing::info!(
            file = %file,
            sha256 = %sha256,
            runs,
            "mounting a strategy file — this hash is the file that runs"
        );
        Ok(mounted)
    }

    /// The `[strategy.params]` half of [`Self::resolve_mount`]: WHAT the file was handed, judged
    /// against what its header declares (`vike_strategy::file`'s checks, whose findings keep the
    /// registry checks' words byte for byte).
    ///
    /// ⚠ **Four refusals over one table, and each one is the case the previous one passes.** A key
    /// the header does not declare; a key whose VALUE its reader cannot take (a wrong type, or outside
    /// the declared range); a key that is read, well-typed, and OVERRIDDEN BY THE MOUNT (a route key
    /// naming another market); and — at the `.rs` file's open, its own `refuse` export — a whole
    /// TABLE that describes no order at all. The first three end in the same place: the knob runs at
    /// something the profile does not state, and the third is the worst, because the keys it covers
    /// name WHICH INSTRUMENT and WHICH VENUE real orders go to. MEASURED on the CI box before it existed: a
    /// `buy_hold` profile with `symbol = "MOUNTED_SYMBOL"` and `[strategy.params] symbol =
    /// "A_COMPLETELY_DIFFERENT_SYMBOL"` loaded, announced the second symbol, and filled on the first.
    ///
    /// The checks exist because a params reader CANNOT FAIL — every one in this workspace ignores a
    /// key it does not recognise, so `qtyy = 0.005` is not an error, it is `qty` at the compiled
    /// default. `deny_unknown_fields` on [`ProfileDaemon`] stops at the `[strategy.params]` boundary,
    /// a free-form table, and this table is the SIZE INPUT TO REAL ORDERS.
    ///
    /// ⚠ Deliberately the SAME strictness on the paper mount as on the live one: a paper rehearsal
    /// exists to predict the live mount.
    ///
    /// ⚠ **An INERT KEY is deliberately NOT a refusal** (the header's `needs` are not judged here):
    /// a key can pass every check and still be read by nobody, because another key in the same table
    /// sent the strategy down a branch that never looks at it (`anchor_price` with `anchor` unset).
    /// It is armed from the SAME table, and one shipped caller supplies half of an inert pair as a
    /// matter of course (`trailing_scalper`'s batch tool), so a refusal would reject that tool's own
    /// documented default.
    fn check_params(
        &self,
        file: &str,
        header: &StrategyFileHeader,
        params: &Params,
    ) -> Result<(), String> {
        // The cost params every strategy file has are the mount's paper book's (decision 0327), judged where they
        // are read (`vike_fills::costs::costs_of`, the backtest's grammar): never the header's to declare, as at
        // the backtest's door (`vike_backtest::run::profile::ProfileStrategy::accept_text`), their retired keys
        // with them, which that grammar refuses with the new form.
        let mut params = params.clone();
        for key in vike_model::COST_PARAMS.into_iter().chain(vike_model::COST_PARAMS_RETIRED) {
            params.remove(key);
        }
        // The trade size in its own words (`vike_model::RefusalTradeSize`, naming the fix): a `size` that is no size,
        // or one a header that declares none is handed, before the checks below say it in their words.
        header.trade_size(&params).map_err(|e| e.to_string())?;
        let params = &params;
        let unknown = header.unknown_params(params);
        if !unknown.is_empty() {
            return Err(RefusalTradehubMountProfile::ParamsUnread {
                file: file.to_string(),
                keys: unknown.join(", "),
                reads: header.readable_keys(),
            }
            .to_string());
        }
        // ...and the same hazard one level down: a key it DOES read, carrying a value of a type (or
        // outside a range) it cannot take. Quoting a number (`size = "2"`) is the ordinary way to get
        // there, and it is invisible to `deny_unknown_fields`, to the unknown check, and to the reader.
        let mut mistyped = header.mistyped_params(params);
        mistyped.extend(header.out_of_range_params(params));
        if !mistyped.is_empty() {
            return Err(RefusalTradehubMountProfile::ParamsMistyped {
                file: file.to_string(),
                values: mistyped.iter().map(|e| e.to_string()).collect::<Vec<_>>().join("; "),
                reads: header.readable_keys(),
            }
            .to_string());
        }
        // ...and the third case, which the two above BOTH pass: a key that is read, whose value is
        // well-typed, and which the MOUNT then overrides. See the message for the mechanism.
        let misrouted = header.misrouted_params(params, self.venue(), self.mount_symbol());
        if !misrouted.is_empty() {
            return Err(RefusalTradehubMountProfile::ParamsMisrouted {
                file: file.to_string(),
                keys: misrouted.iter().map(|m| m.to_string()).collect::<Vec<_>>().join("; "),
                venue: self.venue().to_string(),
                symbol: self.mount_symbol().to_string(),
            }
            .to_string());
        }
        Ok(())
    }

    /// The `.rhai` arm of [`Self::resolve_mount`]: refuse an override the script never asks for,
    /// then compile it at [`vike_core::LiveBroker`] — the SAME broker every strategy mounts at.
    ///
    /// Two of the four rails `docs/decisions/0024-rhai-strategies-live.md` names live in this
    /// resolution (the audit line, in [`Self::resolve_mount`], and the engine surface here); the other
    /// two need no code in this crate (the mandatory live risk budget is `vike_tradehub_core`'s
    /// pre-connect `require_live_risk_budget`, and the HALT/panic safe-state is `vike-core`'s
    /// per-dispatch `catch_unwind`). [`vike_rhai::RhaiStrategy::compile_with_params`] builds its own
    /// resource-limited engine through `vike-rhai`'s ONE `build_engine`, the construction the
    /// backtest's script arm uses, verbatim; this daemon registers NO host function of its own.
    ///
    /// The unknown-override refusal is keyed on `vike_rhai::discover_params`, the script's own
    /// one-time TOP-LEVEL run, so a header that declares a key the script never asks for is refused
    /// too. The declared residual: a `param()` call made only INSIDE a hook body is invisible to that
    /// run, so its override key is refused with the message below — binding params at top level
    /// (`const LEN = param("len", 20.0);`) is the documented idiom, and it is what bakes the value in.
    /// The trade size is no `param()`: the header's `[params.size]` (`type = "size"`) and the mount's
    /// `size = { order_units = 3 }` are the entries' own, which no script reads.
    ///
    /// The script trades `symbol`, the mount's, as its own ([`vike_rhai::RhaiStrategy::mounted_on`]), and an entry
    /// of it stating no size takes `size` ([`vike_rhai::RhaiStrategy::trade_size`]).
    ///
    /// The script binds its user's OWN indicators, `users/<id>/indicators/` beside `strategies`
    /// ([`vike_rhai::UserIndicators`], the set a backtest of the same file binds): this daemon installs no
    /// process-wide set, so without it a call of one is a function-not-found on every bar. Read at each
    /// mount; a file that does not load is a WARN naming it, never a refused mount.
    fn resolve_script(
        file: &str,
        source: &str,
        s: &ProfileStrategy,
        symbol: &str,
        size: vike_model::TradeSize,
        strategies: &Path,
    ) -> Result<Box<dyn for<'a> vike_model::Strategy<vike_core::LiveBroker<'a>> + Send>, String>
    {
        let (indicators, rejected) =
            strategies.parent().map(vike_rhai::UserIndicators::load).unwrap_or_default();
        for line in rejected {
            tracing::warn!(file, "{line}");
        }
        let declared = indicators
            .capture(|| vike_rhai::discover_params(source))
            .map_err(|e| compile_failed(file, &e))?;
        let overrides = script_overrides(&s.params);
        let unknown: Vec<&str> = overrides
            .keys()
            .filter(|k| !declared.iter().any(|(name, _)| name == *k))
            .map(String::as_str)
            .collect();
        if !unknown.is_empty() {
            let knobs = if declared.is_empty() {
                "none — it declares no param() call at top level".to_string()
            } else {
                declared
                    .iter()
                    .map(|(name, default)| format!("{name} (default {default})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Err(RefusalTradehubMountProfile::RhaiParamsUnasked {
                file: file.to_string(),
                keys: unknown.join(", "),
                knobs,
            }
            .to_string());
        }
        let strategy = indicators
            .capture(|| vike_rhai::RhaiStrategy::compile_with_params(source, overrides))
            .map_err(|e| compile_failed(file, &e))?
            .mounted_on(symbol)
            .trade_size(size);
        Ok(Box::new(strategy))
    }

    /// [`Self::resolve_mount`]'s strategy, boxed for the two mount builders when it runs in this process.
    ///
    /// # Errors
    ///
    /// As [`Self::resolve_mount`]; a sandboxed strategy too, which mounts only with its gate
    /// (`vike_tradehub_core::StrategyHosted::into_build`, through [`Self::resolve_mount`]).
    pub fn resolve_strategy(
        &self,
        strategies: &Path,
        live: bool,
    ) -> Result<Box<dyn for<'a> vike_model::Strategy<vike_core::LiveBroker<'a>> + Send>, String>
    {
        self.resolve_mount(strategies, live)?.into_strategy().into_in_process().map_err(|_| {
            "a sandboxed strategy mounts with its gate: resolve it as a mount".to_string()
        })
    }

    /// The strategy-free mount both generic builders take: venue, symbol, interval, the mount's paper
    /// equity and price grid, and the ACCOUNT. ONE derivation, so every strategy this daemon can mount
    /// agrees about venue/symbol/interval/seed_cash and the paper commission model.
    ///
    /// The unset defaults: `1m` / `60_000` ms; paper equity the ONE paper starting balance on every venue
    /// (`vike_tradehub_core::PAPER_SEED_CASH`, the owner's ruling of 2026-11-16); a `0.01` grid on the `[0,1]`
    /// outcome-token venue (polymarket) and a `1.0` grid on a `$`-scale one (one BTC clip is ~$300+); zero slippage
    /// and the venue's registry commission schedule (no flat commission).
    ///
    /// # Errors
    /// A venue word that is no venue ([`Self::mount_venue`]).
    pub fn to_mount_spec(&self) -> Result<MountPlacement, String> {
        let venue = self.mount_venue()?;
        let outcome = venue == vike_model::Venue::Polymarket;
        let mut spec = MountPlacement::new(
            venue,
            self.mount_symbol(),
            self.seed_cash.unwrap_or(vike_tradehub_core::PAPER_SEED_CASH),
            self.tick_size.unwrap_or(if outcome { 0.01 } else { 1.0 }),
        );
        spec.interval = self.mount_interval()?;
        // WHICH ACCOUNT a mount trades on is a fact about the mount, not about the strategy.
        spec.account = self.account;
        Ok(spec)
    }

    /// The mount's bar interval, its word ([`Self::interval`], `1m` when unset) read once: the door the interval is
    /// typed at, as [`Self::mount_venue`] is the venue's.
    ///
    /// # Errors
    /// A word no `BarInterval` reads, in the profile refusal's words.
    pub fn mount_interval(&self) -> Result<vike_marketdata::interval::BarInterval, String> {
        let word = self.interval.as_deref().unwrap_or("1m");
        vike_marketdata::interval::BarInterval::from_word(word).ok_or_else(|| {
            RefusalTradehubMountProfile::UnknownInterval { interval: word.to_string() }.to_string()
        })
    }

    /// The mount's venue, its word read once ([`Self::venue`]): the door every mount of a profile is typed at.
    ///
    /// # Errors
    /// A word that is no venue this build knows, in the profile refusal's words.
    pub fn mount_venue(&self) -> Result<vike_model::Venue, String> {
        vike_model::Venue::from_word(self.venue()).ok_or_else(|| {
            RefusalTradehubMountProfile::UnknownVenue {
                venue: self.venue().to_string(),
                words: vike_model::Venue::WORDS.join(", "),
            }
            .to_string()
        })
    }
}

/// A `.rs` file's effective-params line: the rows its `echo` export answered when it opened, `key=value`
/// in the file's order, or the sentence saying it exports none.
pub(crate) fn echo_params_line(file: &str, echo: &[(String, String)]) -> String {
    if echo.is_empty() {
        format!(
            "(unreported — {file:?} exports no echo, so nothing here can state what it resolved)"
        )
    } else {
        echo.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")
    }
}

/// Whether the project's strategy LIBRARY (`<project>/vendor/vike-strategies`, beside `strategies`) holds `file`: only
/// to say so when the user's own copy is missing. Nothing is ever read from it to trade.
fn library_holds(file: &str) -> bool {
    // The strategies folder sits in a user's home now: the library is the booted project's.
    crate::mount_factory::project_root().is_some_and(|project| {
        let library = vike_paths::state_path::library_strategies_dir(&project);
        vike_strategy::file::scan::resolve(&library, file).is_ok_and(|twin| twin.is_file())
    })
}

/// The refusal of a mount that names no strategy file: there is no default strategy, and the
/// sentence names the folder a file is looked up in.
pub(super) fn no_file_refusal() -> String {
    RefusalTradehubMountProfile::NoStrategyFile.to_string()
}

/// Refuse a file whose header does not let it run on this daemon: `backtest` never (this daemon
/// does not link the simulator), `paper` not while the live gate is on, `live` always runs.
fn runs_here(file: &str, header: &StrategyFileHeader, live: bool) -> Result<(), String> {
    let why = header.strategy.why.as_deref().map(|w| format!(" ({w})")).unwrap_or_default();
    match header.strategy.runs_on {
        StrategyFileRunsOn::Backtest => {
            Err(RefusalTradehubMountProfile::BacktestOnly { file: file.to_string(), why }
                .to_string())
        }
        StrategyFileRunsOn::Paper if live => {
            Err(RefusalTradehubMountProfile::PaperOnlyOnLive { file: file.to_string() }.to_string())
        }
        StrategyFileRunsOn::Paper | StrategyFileRunsOn::Live => Ok(()),
    }
}

/// A `.rhai` file that `vike_rhai` did not compile, in [`RefusalTradehubMountProfile::RhaiCompileFailed`]'s words.
fn compile_failed(file: &str, e: &impl std::fmt::Display) -> String {
    RefusalTradehubMountProfile::RhaiCompileFailed { file: file.to_string(), why: e.to_string() }
        .to_string()
}

/// A `.rhai` file's effective-params line: its path plus the numeric overrides the compile bakes in —
/// a true claim, because [`ProfileDaemon::resolve_mount`] refuses an override the script's own top
/// level never passes to `param(…)`, so every key printed WAS asked for and DID land — and the trade
/// size the mount states (`size={ order_units = 3 }`), a table no `param(…)` reads, which its entries
/// take. Knobs the profile does not override run at the script's own `param` defaults, in the source
/// whose sha256 the resolve's audit line pins.
fn script_params_line(file: &str, params: &Params) -> String {
    let mut knobs: Vec<String> =
        script_overrides(params).iter().map(|(k, v)| format!("{k}={v}")).collect();
    let at = vike_model::TRADE_SIZE_RUN_AT;
    let size = params.get("size").and_then(|v| vike_model::TradeSize::from_param(v, at).ok());
    knobs.extend(size.map(|size| format!("size={size}")));
    if knobs.is_empty() {
        format!("script={file} (no overrides — every param() runs its script default)")
    } else {
        format!("script={file} {}", knobs.join(" "))
    }
}
