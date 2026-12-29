//! COLD: a usual run runs it once, at assembly; kept whole: no split without an F0.
//! Building a `CoreThread` (`assemble_core`) and resolving each mount's declared account to an engine index.

use super::*;
use vike_model::orders::client_id::{
    OrderClientIdGenerator, OrderClientIdPlan, OrderClientIdShape, OrderIdSpace,
    order_client_id_roll_point,
};

/// **THE mount → engine resolution, as DATA** — `Ok(index)` or the refusal ([`RefusalCoreMount`]), so the two
/// doors a mount can arrive through cannot disagree about either the RULE or the WORDING.
///
/// The two doors need different SHAPES and the same DECISION, which is why this returns a `Result`
/// instead of acting: `resolve_mount_engines` (spawn, from [`assemble_core`]) turns an `Err` into a
/// tombstoned slot with an `error!` and a note — that ONE mount is not mounted, nothing else
/// stops (never a PANIC: under systemd that is a crash loop re-arming every live account
/// every few seconds) — while [`CoreThread::mount_strategy_runtime`] turns it into a refused
/// command with a note, because a live daemon must stay up through a bad mount request.
///
/// Two arms, and they say the same thing about different nouns:
///
/// * **`account: None`** — the venue's DEFAULT account, looked up as
///   `AccountRef::sole_account_of(venue)`. A miss is a REFUSAL.
///
///   ⚠ **Never `unwrap_or(0)`: the refusal is what
///   `docs/decisions/0057-the-seven-settings-files-answered-one-at-a-time.md`'s Phase 0 asks for.**
///   That fall-through, on a LIVE daemon, routes a mount on a venue this core runs no engine for to ENGINE
///   ZERO — whichever venue `vike_tradehub_core::assemble_runtime` mounted first, in practice binance — so a
///   strategy whose profile named another venue quotes, submits and fills on a book its author did not
///   choose, silently. That is the account arm's catastrophe wearing a venue instead of a label.
/// * **`account: Some(label)`** — a DECLARED account key (its word `venue#LABEL`, the ONE spelling the mount
///   fan-out stamps and the live lock names its sentinel after). A miss is a refusal here too: `unwrap_or(0)`
///   would be the catastrophe stated as three characters. The composition root gives such an
///   account a placeholder first, listed NOT RUNNING with why (`crates/vike-tradehub-core/src/node/accounts.rs`'s `unstarted_mount_accounts`,
///   decision 0305's ruling 3), so the mount resolves to it; this is the backstop no future root can reach past.
///
/// `mounted` is every route key this core runs, primary first ([`mounted_route_keys`]) — printed in both
/// refusals because "which engines DO exist" is the first thing an operator needs and neither door could
/// answer it from the outside. The mount's `venue` is its WORD, read once here ([`mount_venue`]): every
/// comparison below is of typed keys.
///
/// ⚠ The `Err` names NO mount id and its words start mid-sentence, on purpose: every door says it inside the ONE
/// opener ``MOUNT REFUSED: `{mid}` …`` (`NoteCoreMount::Refused`), the opener of the runtime door's duplicate-id and
/// factory refusals too, so this refusal reads as the two beside it in the same ring.
/// How often: once per mount at assembly and once per mount added at run time; never on the fold.
pub(crate) fn mount_engine_resolution(
    mounted: &[MountedKey],
    venue: &str,
    account: Option<&vike_model::accounts::account_keys::AccountLabel>,
) -> Result<usize, RefusalCoreMount> {
    // An account that did not start answers by its placeholder (`spawn.rs`'s `not_running_placeholder`, decision
    // 0305's ruling 3) while no engine carries its key; a stand-in is never a carrier (a tombstone answers nothing).
    let index_of = |key: AccountRef| -> Option<usize> {
        mounted
            .iter()
            .position(|m| !m.stand_in && m.key == key)
            .or_else(|| mounted.iter().position(|m| m.placeholder && m.key == key))
    };
    let mount_venue = mount_venue(venue);
    match account.filter(|l| !l.is_default()) {
        None => {
            // ⚠ **AN ACCOUNT-LESS MOUNT REFUSES WHEN THE VENUE HAS MORE THAN ONE ENGINE**, and
            // this is the hole the `sole_account_of` spelling names but does not close on its own:
            // that call asserts *"this venue has ONE account in this process"*, and on a box with
            // an `[accounts]` table the assertion is simply false — the lookup then SUCCEEDS,
            // because the default account's route key IS the bare venue, and the mount lands on it
            // silently. A strategy executing on an account its author did not choose is the same
            // failure the labelled arm below refuses, wearing an absence instead of a label.
            //
            // ⚠ **`account.is_none()`, NOT "the label is the default one"** — the two are a
            // DIFFERENT ROW of the design's sender table and collapsing them is a defect that
            // wears a fix's clothes. An ABSENT account is the sender naming none, which at two
            // engines is ambiguous; an explicit `DEFAULT` is the sender NAMING the unlabelled
            // account, which is never ambiguous and routes to it at any engine count. Refusing on
            // `is_default()` — the shape this arm's guard already has, since it folds `DEFAULT`
            // down here to share the resolution below — leaves the default account with NO
            // spelling that mounts it on a multi-account venue: absence refuses, and `DEFAULT`
            // reaches this same arm. The refusal would then be unsatisfiable by the very message
            // it prints.
            //
            // Counted by the typed keys' venue, so `binanceus` is not read as an account of `binance`
            // and a stand-in (a placeholder, a tombstone) is no carrier.
            if account.is_none() {
                let carries = |m: &&MountedKey| !m.stand_in && m.key.venue == mount_venue;
                let carriers = mounted.iter().filter(carries).count();
                if carriers > 1 {
                    // The accounts to CHOOSE FROM, spelled the way the mount's `account` field
                    // takes them: a label as itself, the unlabelled account as `DEFAULT`.
                    let choices = mounted
                        .iter()
                        .filter(carries)
                        .map(|m| NoteCoreItem::Named { name: m.key.label.to_string() })
                        .collect();
                    return Err(RefusalCoreMount::VenueAmbiguous {
                        venue: mount_venue,
                        carriers,
                        mounted: mounted_keys(mounted),
                        choices: NoteCoreItem::list(choices),
                    });
                }
            }
            index_of(AccountRef::sole_account_of(mount_venue)).ok_or_else(|| {
                RefusalCoreMount::NoVenueEngine {
                    venue: mount_venue,
                    mounted: mounted_keys(mounted),
                }
            })
        }
        Some(label) => {
            let key = AccountRef { venue: mount_venue, label: *label };
            index_of(key).ok_or_else(|| RefusalCoreMount::NoAccountEngine {
                label: *label,
                venue: mount_venue,
                key,
                mounted: mounted_keys(mounted),
            })
        }
    }
}

/// Every route key `mounted` names, each as its word ([`MountedKey::word`]): a refusal's `mounted` list, which its
/// `{mounted:?}` hole writes as the keys' `Debug` list (each word quoted).
/// How often: once per mount the resolution refuses (its refusal's list); never on the fold.
fn mounted_keys(mounted: &[MountedKey]) -> vike_errors::List {
    vike_errors::List::texts(mounted.iter().map(MountedKey::word))
}

/// **A mount's legs judged at its start by the mount's own rule** (decision 0293), `Ok` with the engine
/// each leg books on, in leg order (`None` for a leg the rule does not judge: a plain one, whose route this rule
/// leaves alone). `mount_engine` is the engine the mount itself resolved.
///
/// - A leg the strategy names by its ACCOUNT (`SYMBOL@venue/LABEL`, [`MountLeg::named`]) must name an
///   account this core runs an engine for, and a bare `SYMBOL@venue` resolves only where the venue's
///   unlabelled account runs and is the only one: [`mount_engine_resolution`], in its words. On the mount's
///   OWN venue it must be another account than the mount's: the mount's own is named by the symbol alone.
/// - A PLAIN leg on another venue spelled like the mount's own symbol is two legs under one name: its
///   orders and reads would resolve to the mount's own instrument (decision 0277's rule 1), so the hedge
///   of a cross-venue maker on one name would land on the maker's book. Refused, naming the fix.
/// - A mount on TRADE-COUNT bars (`interval` a `<n>t` word, decision 0315) declares no leg: count series share no
///   close, so a backtest would value its other symbols at their last count bar where live values them at their mark.
///   The backtest refuses a portfolio on count bars, and both mount doors refuse alike, here.
///
/// # Errors
/// The first leg refused, its words starting with the leg.
///
/// How often: once per mount at assembly and once per mount added at run time; never on the fold.
pub(crate) fn mount_legs_resolution(
    mounted: &[MountedKey],
    (mount_venue, mount_symbol, interval, mount_engine): (&str, &str, &str, usize),
    legs: &[MountLeg],
) -> Result<Vec<Option<usize>>, RefusalCoreMount> {
    if let Some(leg) = legs.first()
        && vike_marketdata::interval::count_of(interval).is_some()
    {
        let refusal = super::RefusalCoreCountBarMount::Leg {
            leg: leg.name.to_string(),
            symbol: mount_symbol.to_string(),
            interval: interval.to_string(),
        };
        return Err(RefusalCoreMount::CountBars { refusal });
    }
    let mut engines = Vec::with_capacity(legs.len());
    for leg in legs {
        let Some(leg_venue) = leg.venue else {
            engines.push(None);
            continue;
        };
        let venue = leg_venue.word();
        if leg.names_an_account() {
            let index = mount_engine_resolution(mounted, venue, leg.account.as_ref()).map_err(
                |reason| RefusalCoreMount::LegAccount {
                    leg: leg.name.clone(),
                    venue: leg_venue,
                    symbol: leg.symbol.clone(),
                    reason: Box::new(reason),
                },
            )?;
            if index == mount_engine {
                return Err(RefusalCoreMount::LegOwnAccount {
                    leg: leg.name.clone(),
                    symbol: leg.symbol.clone(),
                });
            }
            engines.push(Some(index));
        } else if venue == mount_venue {
            engines.push(None);
        } else if leg.name == mount_symbol {
            return Err(RefusalCoreMount::LegNamedLikeOwn {
                leg: leg.name.clone(),
                venue: leg_venue,
                mount_venue: super::spawn::mount_venue(mount_venue),
                symbol: leg.symbol.clone(),
            });
        } else {
            engines.push(None);
        }
    }
    Ok(engines)
}

/// One engine's key as [`mount_engine_resolution`] reads it: the typed key, whether the engine is a STAND-IN
/// (`Engine::stand_in`: it carries no account's book, so no mount resolves to it by key) and whether it is a
/// PLACEHOLDER (`spawn.rs`'s `is_placeholder_engine`: the stand-in a mount of an account that did not start binds
/// to). `Debug` prints the key's journaled word (a stand-in's ends in `vike_execution::RETIRED_ROUTE_KEY_SUFFIX`),
/// the spelling a refusal names the mounted engines by.
#[derive(Clone, Copy)]
pub(crate) struct MountedKey {
    pub(crate) key: AccountRef,
    pub(crate) stand_in: bool,
    pub(crate) placeholder: bool,
}

impl MountedKey {
    /// The key's journaled word (a stand-in's ends in `vike_execution::RETIRED_ROUTE_KEY_SUFFIX`).
    /// How often: once per key a refusal lists; never on the fold.
    fn word(&self) -> String {
        let mut word = self.key.word();
        if self.stand_in {
            word.push_str(vike_execution::RETIRED_ROUTE_KEY_SUFFIX);
        }
        word
    }
}

impl std::fmt::Debug for MountedKey {
    /// How often: once per key a refusal's `mounted` hole writes; never on the fold.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.word(), f)
    }
}

/// Every route key this core runs, PRIMARY FIRST — the slice [`mount_engine_resolution`] resolves
/// an index into, and the one place the "index 0 is the primary, extras follow in order" layout is
/// spelled for it.
/// How often: once per core at assembly and once per mount request at run time; never on the fold.
pub(crate) fn mounted_route_keys<C: ExecutionClient>(
    engine: &Engine<C>,
    extra_engines: &[(f64, Engine<C>)],
) -> Vec<MountedKey> {
    std::iter::once(engine)
        .chain(extra_engines.iter().map(|(_, e)| e))
        .enumerate()
        .map(|(i, e)| MountedKey {
            key: e.route_key,
            stand_in: e.stand_in,
            placeholder: is_placeholder_engine(i, e),
        })
        .collect()
}

/// The venues of the engines this core holds that are not placeholders (`spawn.rs`'s `is_placeholder_engine`): what
/// [`shares_a_venue`] asks, so a placeholder beside its venue's running account makes no node a multi-account one.
/// How often: once at assembly and once per engine appended to a running core; never on the fold.
pub(crate) fn account_venues<'a, C: ExecutionClient>(
    engine: &'a Engine<C>,
    extra_engines: &'a [(f64, Engine<C>)],
) -> impl Iterator<Item = vike_model::Venue> + 'a {
    std::iter::once(engine)
        .chain(extra_engines.iter().map(|(_, e)| e))
        .enumerate()
        .filter(|(i, e)| !is_placeholder_engine(*i, e))
        .map(|(_, e)| e.venue)
}

/// **[`mount_engine_resolution`] at the SPAWN door: a miss REFUSES THAT ONE MOUNT, it never panics.**
///
/// Never a `panic!`: on a daemon under systemd that is a CRASH LOOP: the unit restarts every few seconds and re-arms
/// every live account each time, for a fault in ONE mount (an account-less mount on a venue that
/// gained a second account was the incident). Decision 0156 says a failure to run is NOT RUNNING
/// with a reason, never a crash, so the miss tombstones the slot — exactly the shape
/// [`CoreThread::unmount_strategy_runtime`] leaves, so every iterator already skips it — says so
/// with an `error!` and a recent-events note, and every other mount and account keeps running.
///
/// (Decision 0057 cites it as `mount_engine_idx`, the panicking twin it replaced.) A mount whose INPUTS cannot be
/// read (`inputs.rs`'s `open_mount_inputs`, asked once the engine resolved) is refused here the same way.
///
/// Nothing is lost silently: the strategy never runs, so it never emits an order, and an order from
/// any OTHER surface that names the venue is refused by the ambiguity / unheld-account refusals, a
/// terminal reject rather than a vanished order. Returns the engine index per slot (`0` for a
/// refused slot, which no lane reads: its `mounts[i]` is `None`), each slot's opened inputs, and the
/// refusal notes, in slot order.
/// How often: once per core, at assembly; never on the fold.
fn resolve_mount_engines<C: ExecutionClient>(
    engine: &Engine<C>,
    extra_engines: &[(f64, Engine<C>)],
    mounts: &mut [Option<Mount>],
    mount_ids: &[String],
    mut opener: Option<&mut InputOpener>,
    input_keys: &mut Vec<SeriesKey>,
) -> (Vec<usize>, Vec<Option<MountInputs>>, Vec<NoteCoreMount>) {
    let mounted = mounted_route_keys(engine, extra_engines);
    let mut notes = Vec::new();
    let mut inputs = Vec::with_capacity(mounts.len());
    let index = mounts
        .iter_mut()
        .zip(mount_ids)
        .map(|(slot, mount_id)| {
            let Some(m) = slot.as_ref() else {
                inputs.push(None);
                return 0;
            };
            // The inputs are read once the engine resolved (decision 0271): a refused mount reads none.
            let resolved = mount_engine_resolution(&mounted, m.venue.word(), m.account.as_ref())
                .and_then(|i| {
                    let own = (m.venue.word(), m.symbol.as_str(), m.interval.as_str(), i);
                    mount_legs_resolution(&mounted, own, &m.symbols).map(|_| i)
                })
                .and_then(|i| {
                    open_mount_inputs(
                        opener.as_deref_mut(),
                        &*m.strategy,
                        (m.venue.word(), &m.symbol, &m.interval),
                        &m.symbols,
                        input_keys,
                    )
                    .map(|opened| (i, opened))
                });
            match resolved {
                Ok((i, opened)) => {
                    inputs.push(opened);
                    i
                }
                Err(reason) => {
                    inputs.push(None);
                    let note = NoteCoreMount::Refused { mount: mount_id.clone(), reason };
                    tracing::error!(
                        target: "vike_core::core",
                        mount_id = %mount_id,
                        venue = %m.venue,
                        "strategy mount NOT RUNNING at startup, every other mount and account \
                         keeps running: {note}"
                    );
                    notes.push(note);
                    *slot = None;
                    0
                }
            }
        })
        .collect();
    (index, inputs, notes)
}

/// **WHICH ENGINE an order intent is lowered onto** — the parameter that makes an account-scoped
/// mount's writes structural rather than a lookup over a venue string.
///
/// The two variants are the two kinds of caller, and the split exists because they carry different
/// information rather than because one is safer:
///
/// * **[`Self::Payload`]** — every EXTERNAL command path (a DOM click, a tradehub ticket, a CLI
///   verb, a margin-call or drawdown liquidation). None of them can name an account: they carry a
///   canonical venue and reach that venue's DEFAULT account.
/// * **[`Self::Mount`]** — a strategy's own buffered intent, lowered through
///   `CoreThread::apply_strategy_intent`, which already holds the mount index. It resolves through
///   `CoreThread::mount_engine` — the account the mount DECLARED, resolved once at assemble — so a
///   labelled mount's orders cannot reach the default account's engine by any spelling of any
///   string.
///
/// ⚠ **A `Mount` route still defers to the payload for a FOREIGN venue.** A declared leg
/// (`MountLeg::at(symbol, other_venue)`) is a cross-exchange hedge; the mount's account is a fact about
/// its OWN venue and says nothing about another exchange, so a payload whose venue is not the
/// mount's engine's venue routes by the payload. That is what keeps xEMM working, and it is checked
/// against the ENGINE's canonical venue rather than the mount's string so the two can never drift.
/// * **[`Self::Engine`]** — an engine index ALREADY resolved, by a core-internal producer that
///   knows which book it is acting on but owns no mount index: the per-engine margin-call sweep
///   ([`CoreThread::sweep_margin_call_engine`]), the conditional FIRE
///   (`CoreThread::submit_fired`, which recovers the arm's engine from `cond_engine`) and the
///   PANIC BUTTON's flatten legs (`CoreThread::market_exit_flatten_legs`, which reads a position
///   out of one engine and hands back the index it read it from). Lowered through the payload,
///   the ORDER that protects one account's book would go to the venue's DEFAULT account — see
///   those three sites. The exit's own mass-cancel
///   leg is the shape this variant CANNOT express, because it names an exchange rather than a
///   book: it resolves through `CoreThread::exit_scope_engines` instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EngineRoute {
    /// Route by the payload's own venue.
    Payload,
    /// Route to the engine the mount at this index declared.
    Mount(usize),
    /// Route to THIS engine index, resolved by the caller.
    Engine(usize),
}

/// **Do two of these engines share one exchange?** The question `RARE_MULTI_ACCOUNT` answers,
/// asked once at assembly and again whenever an engine is appended to a running core
/// (`account_change.rs`), so the two cannot disagree.
/// How often: once at assembly and once per engine appended to a running core; never on the fold.
pub(crate) fn shares_a_venue(venues: impl Iterator<Item = vike_model::Venue>) -> bool {
    // the venues compared as values: a node holds a handful of engines
    let venues: Vec<vike_model::Venue> = venues.collect();
    venues.iter().enumerate().any(|(i, v)| venues[..i].contains(v))
}

/// **The node's trading state, rebuilt from the engines a restore put back**: the MINIMUM strictness across
/// every engine ([`CoreCold::node_floor`] is not journaled, so a restart would otherwise lose it, and with
/// it the drawdown latch's guard and every account-scoped clamp).
///
/// The minimum, not the primary's and not the maximum, because that is the one answer that tells a node-wide
/// fact from an account's: a uniform node-wide halt, reduce or latch restores EVERY engine at that state and
/// keeps its floor; a lone `Halted` engine (a snapshot refused for its tier, an account-scoped halt) beside
/// engines that restored `Active` leaves the floor `Active`, so the drawdown latch still arms for the node
/// and `trade account resume <book>` still lifts that one account. A one-engine node reads its own
/// engine's state (there is no other to tell them apart; the node-wide `resume` is the same act there), and
/// two accounts that BOTH restored `Halted` read as a node-wide halt. A fresh core's engines are `Active`. A
/// placeholder (`spawn.rs`'s `is_placeholder_engine`) restored nothing and says nothing of the node.
/// How often: once per core, at assembly; never on the fold.
fn restored_node_floor<C: ExecutionClient>(
    primary: &Engine<C>,
    extras: &[(f64, Engine<C>)],
) -> TradingState {
    std::iter::once(primary)
        .chain(extras.iter().map(|(_, e)| e))
        .enumerate()
        .filter(|(i, e)| !is_placeholder_engine(*i, e))
        .map(|(_, e)| e.trading_state)
        .min_by_key(|s| s.strictness())
        .unwrap_or(TradingState::Active)
}

/// The ONE `CoreThread` struct-literal construction, shared by `spawn_core` (the live runtime)
/// and the test-only `test_core` (which drives the core synchronously with no OS thread) so the
/// field literal exists in exactly one place.
/// How often: once per core (a live spawn, a history stepper's setup, a replay core); never on the fold.
///
/// The core holds its table by the RENDER face alone (decision 0317's amendment of 2026-12-29, the fence's P9): no
/// bound here or on the spawns that call it asks the read face, and what the host lent
/// ([`CoreConfig::order_sessions`]) is taken back as the client's table type, never as a reader.
pub(crate) fn assemble_core<C: ExecutionClient>(
    mut engine: Engine<C>,
    mut extra_engines: Vec<(f64, Engine<C>)>,
    mut config: CoreConfig,
    market: Arc<MarketConflation>,
    snapshot: Arc<ArcSwap<CoreSnapshot>>,
    rejected: Arc<AtomicU64>,
) -> CoreThread<C> {
    // **Does this process hold TWO ENGINES OF ONE EXCHANGE?** — see `RARE_MULTI_ACCOUNT`.
    // Computed once, here, from the engines themselves rather than from a flag a caller could get
    // wrong: `vike_tradehub_core::make_engine_accounts` is what produces a second one, and it stamps a
    // distinct `route_key` on it while leaving `venue` the canonical id, so a shared `venue` IS the
    // question. `false` on every single-account process, which is every process with no
    // `[accounts]` table. A placeholder is no account (`account_venues`).
    let multi_account = shares_a_venue(account_venues(&engine, &extra_engines));
    // **THE AMBIGUITY REPORT**, said ONCE per assembled core
    // and BEFORE the first command can reach one of these engines.
    //
    // ⚠ It is emitted HERE, from the assembly, rather than from `vike_tradehub_core::make_engine_accounts`
    // where every other arming line is said — and the reason is the DENOMINATOR. The ambiguity refusal
    // counts `CoreThread::engines_of_venue`, i.e. the engines this core actually holds; the mount
    // fan-out counts ARMED accounts, which is a different set on any venue whose arm mounts fewer
    // engines than it armed (dukascopy's `pick_holder` rule is the live example: two credential sets,
    // one engine, and therefore nothing for the refusal to refuse). Warning from one set about a
    // refusal made from the other is the failure `ReconcileReports::route_key`'s producer already
    // paid for once — it counted LEGS while `reconcile_reports` counted ENGINES, and a two-engine
    // one-leg venue refused the surviving account's legitimate pass every interval. One set.
    //
    // ⚠ NOT `Once`-latched: this is called once per core and names every venue at once, so a
    // latch would only hide the second core a test (or a future multi-core host) assembles.
    //
    // Silent on every single-account process: `ambiguous_venues` is empty there.
    if let Some(message) = vike_model::accounts::account_ambiguity::ambiguity_warning(
        &vike_model::accounts::account_ambiguity::ambiguous_venues(
            std::iter::once((engine.venue, engine.route_key))
                .chain(extra_engines.iter().map(|(_, e)| (e.venue, e.route_key))),
        ),
    ) {
        tracing::warn!(target: "vike_core::core", "{message}");
    }
    // the primary mount + extra_mounts as one slot vector (Option per
    // slot for the take/replace dance around strategy calls)
    let mut mounts: Vec<Option<Mount>> = Vec::new();
    if let Some(m) = config.strategy.take() {
        mounts.push(Some(m));
    }
    mounts.extend(config.extra_mounts.drain(..).map(Some));
    // …minus the mounts whose strategy arrives later (`CoreConfig::mounts_awaiting_strategy`), parked BEFORE any
    // table below sees them: no slot, no state load, no engine resolution until their strategy comes.
    let awaiting_strategy = park_awaiting_strategy(&mut mounts, &config.mounts_awaiting_strategy);
    // Extra engines capture applied fills only when a mount TRADES their venue.
    //
    // ⚠ "trades" includes a DECLARED CROSS-VENUE LEG, not just the mount's own series. With
    // `m.venue == e.venue` alone, a `MountLeg::at(symbol, other_venue)` leg — the shape
    // an xEMM hedge requires by construction — would leave the hedge engine's capture DISARMED: that
    // engine folds the fill into its account normally, but records no `AppliedFill`, so
    // `dispatch_applied_fills` has nothing to deliver and `Strategy::on_fill` NEVER FIRES for the
    // hedge leg. A cross-venue maker is never told its hedge filled: no error, no event, and the
    // account quietly correct while the strategy's own view is not.
    // `a_cross_venue_leg_fill_reaches_on_fill` pins it.
    //
    // A mount whose venue matches nothing stays disarmed (a GUI-only engine never grows the
    // buffer — the reason this gate exists at all).
    //
    // A PARKED mount trades its venue too: it left `mounts` above, and its own order's stream fill must reach its
    // pending row before its strategy arrives (`CoreThread::fold_unbound_fill`).
    for (_, e) in extra_engines.iter_mut() {
        e.collect_applied_fills =
            mounts.iter().flatten().chain(awaiting_strategy.iter().map(|(_, m)| m)).any(|m| {
                m.venue == e.venue || m.symbols.iter().any(|leg| leg.venue == Some(e.venue))
            });
    }
    // ONE session table for every engine (decision 0317 as amended 2026-12-02): the core compares the keys of
    // several engines' orders, which mean the same only under one table. The primary's, shared.
    if let Some(lent) = config.order_sessions.take() {
        // the host lent its table by its render face: taken back as the client's table type (one table type a process)
        let table = (*lent).into_any().downcast::<C::Sessions>().ok();
        let table = table.expect("the host's session table is its client's table type");
        engine.share_sessions(table); // the keys the boot restore read are this table's
    }
    let sessions = engine.registry.sessions().clone();
    let face: Arc<dyn OrderSessionsRender> = sessions.clone();
    for (_, e) in extra_engines.iter_mut() {
        e.share_sessions(sessions.clone());
    }
    let mount_names = load_mount_ids(&mut mounts, config.state_dir.as_deref());
    // Each slot's id (`CoreHot::mount_ids`): the journal's rows below find their slot by its number, the text
    // interned once per row. The host's per-mount maps (`config.mount_*`) are keyed by the id itself.
    let ids = MountIds::of_slots(&mount_names);
    // **WHICH ENGINE each mount trades on**, resolved ONCE, here, parallel to `mounts`/`mount_ids`
    // (same indices, never resized after — only appended to by `mount_strategy_runtime`). A mount
    // that resolves NO engine is tombstoned HERE, before any per-slot table below is derived from
    // `mounts`, so the tables see exactly what an unmounted slot leaves. See
    // [`resolve_mount_engines`]; the whole of "a strategy names its account" is the block below.
    let mut input_keys: Vec<SeriesKey> = Vec::new();
    let (mount_engine, mount_inputs, mount_refusals) = resolve_mount_engines(
        &engine,
        &extra_engines,
        &mut mounts,
        &mount_names,
        config.input_opener.as_mut(),
        &mut input_keys,
    );
    // Each mount's readiness, parallel to `mounts`/`mount_ids`
    // (same indices, computed once, never resized after). `readiness_gate: false` (the default)
    // seeds every slot `Ready` immediately — the gate is then permanently inert (no mount is ever
    // `Pending`, so `maintain_mount_readiness` never has anything to probe and `drain_broker`'s
    // check is a compare against a constant `Ready`).
    let initial_state = if config.readiness_gate { MountState::Pending } else { MountState::Ready };
    let mount_states: Vec<MountState> = mounts
        .iter()
        .map(|slot| if slot.is_some() { initial_state } else { MountState::Ready })
        .collect();
    // Each mount's optional [`MountBudget`] by its MOUNT ID
    // (the unique identity asserted just above — NOT the coarser `(venue, symbol, interval)` triple
    // two mounts may legitimately share), and its `(venue, symbol)` for the resolver — all
    // parallel to `mounts`/`mount_ids`/`mount_states` (same indices, computed once, never resized).
    // `any_mount_budget` is the gate: false (no active budget) means the per-closed-
    // bar sweep is never called and `mount_latched` stays all-false forever, so `drain_broker`'s
    // check is a compare against a constant. `mount_attribution`/`mount_latched` seed empty/false.
    let mount_budget: Vec<Option<MountBudget>> = ids
        .slots()
        .iter()
        .zip(&mounts)
        .map(|(id, slot)| {
            // A mount's own key wins; a mount with none takes the node-wide default (decision 0249).
            slot.as_ref()
                .and_then(|_| config.mount_budgets.get(id).copied().or(config.mount_budget_default))
        })
        .collect();
    let mount_vs: Vec<vike_model::InstrumentKey> = mounts
        .iter()
        .map(|slot| match slot.as_ref() {
            Some(m) => vike_model::InstrumentKey::new(m.venue, &m.symbol),
            // an empty slot names no instrument: the empty symbol, which no position, mark or stream carries
            None => vike_model::InstrumentKey {
                venue: vike_model::Venue::Sim,
                symbol: vike_marketdata::Symbol::default(),
            },
        })
        .collect();
    let any_mount_budget = mount_budget.iter().flatten().any(vike_risk::budget::is_active);
    // `mount_engine` above is the whole of "a strategy names its account": no strategy lane asks
    // `engine_index_for_sole_account_of(<a venue>)`, which by
    // construction can only ever answer with a venue's DEFAULT account — so a mount tagged with a
    // canonical venue would resolve engine 0 whatever account the operator meant. The account is turned
    // into a route key exactly ONCE (right here), and the answer is an INDEX every lane reads
    // through `CoreThread::mount_engine` / `CoreThread::route_of_venue`.
    //
    // ⚠ The two lanes that resolve by VENUE are the MARKET ones (`moment_mark`'s mark +
    // price-board write and `drive_strategy_tick`'s), and they are correct: a mark is a fact about
    // the exchange, not about an account. `CoreThread::mirror_venue_price` is what carries it to the
    // venue's other accounts. `crates/vike-core/src/runtime/tests/mount_account/routing.rs`'s
    // `a_labelled_mount_trades_and_reads_its_own_account` is the gate on the mount half.
    // ORDER OWNERSHIP AND LEDGERS across a restart (decisions 0113 and 0127): the ORDER-OWNERSHIP
    // FILE is the authority on who owns an order and on every mount's ledger, and it is ALWAYS
    // applied — with a journal restore too, which only fills what the file does not know (a journal
    // restore that skipped the file would skip `restore_owned_order` with it, and so decision 0120's
    // adoption, 0121's translation and the restored-tag refusal on every box with a journal; decision
    // 0127). Entries are bound by MOUNT ID, because a slot index is not stable across
    // restarts (a reordered profile, a runtime mount resurrected later); an entry whose mount has
    // no slot WAITS (`OrderStageRestore::AwaitsMount`, its mount's row in `pending_owners`) for a
    // runtime mount of that id. The log is started either way, so this session's orders are recorded. Empty
    // inputs (the default, and every non-restoring caller) leave every ledger zeroed and the map empty.
    let mut boot_notes: Vec<PendingNote> = std::mem::take(&mut config.restore_notes);
    // …and the mounts refused at the resolution above, said in the same ring right after the restore's own lines (a
    // core that keeps no line builds no code for them).
    if config.recent_events_cap > 0 {
        boot_notes.extend(mount_refusals.into_iter().map(|refused| PendingNote::Said {
            word: refused.id().word(),
            code: refused.error_code(),
        }));
    }
    let mut mount_attribute: Vec<MountAttribution> =
        vec![MountAttribution::default(); mounts.len()];
    // each owned order's mount slot, by the key its text was parsed to once where it came in
    let mut order_client_id_mount: vike_execution::OrderKeyMap<usize> = Default::default();
    let mut order_owners = config.order_owners.take();
    let mut pending_owners: MountTable<OrderOwnerPending> = MountTable::default();
    // The slot-bound entries again, WITH their facts, for `CoreThread::restore_owned_order` once the
    // core exists (it needs the routing and the tag registry). Oldest first, as loaded; the
    // journal's own candidates after them.
    let mut slot_bound: Vec<(usize, OrderIdKey, vike_execution::order_owners::OrderOwnerEntry)> =
        Vec::new();
    // …and the entries of a mount with no slot, for the store once the core exists (each with its mount's row here)
    let mut waiting: Vec<(OrderIdKey, vike_execution::order_owners::OrderOwnerEntry)> = Vec::new();
    // ⚠ The clock is read ONLY when a log is configured: a replay core's
    // `JournalReplayQueueClock` hands out one recorded stamp per read, so an extra read at assembly would shift
    // every stamp of the tail it refolds.
    let boot_ms = order_owners.as_ref().map(|_| config.clock.now_ms()).unwrap_or_default();
    // The file's lines come KEYED: the log's start keys each line's id once, in this table, where the file is read
    // (decision 0317's amendment of 2026-12-28), so every restore read below is by that key.
    let loaded = order_owners.as_mut().map(|log| log.start(boot_ms, &face)).unwrap_or_default();
    let file_usable = order_owners.as_ref().is_some_and(|log| log.is_persisting());
    let owned = merge_journal_owners(
        loaded.order_client_ids,
        std::mem::take(&mut config.journal_orders),
        order_owners.as_mut(),
        file_usable,
        boot_ms,
        config.restore_venue_gate,
        face.as_face(),
        &mut boot_notes,
    );
    for (key, order) in owned {
        match ids.position(order.mount_id) {
            Some(i) => {
                order_client_id_mount.insert(key, i);
                slot_bound.push((i, key, order));
            }
            None => {
                pending_owners.get_or_default(order.mount_id);
                waiting.push((key, order));
            }
        }
    }
    for (order_client_id, mount_id) in std::mem::take(&mut config.order_client_id_owners) {
        if let Some(i) = ids.position(mount_id) {
            // the journal's owner, by the key the journal was read into (the core's table)
            order_client_id_mount.insert_absent(order_client_id, i);
        }
    }
    // Each mount's id floor (decision 0313): the highest id the file names for it, so its counter resumes above every
    // id it ever handed out, a forgotten line's included; a mount with no slot yet takes it at its bind.
    let mut slot_floors: Vec<(usize, vike_model::OrderStrategyId)> = Vec::new();
    for (mount_id, floor) in loaded.floors {
        match ids.position(mount_id) {
            Some(i) => slot_floors.push((i, floor)),
            None => pending_owners.get_or_default(mount_id).ids_floor = Some(floor),
        }
    }
    let file_ledgers: MountTable<()> =
        loaded.ledgers.iter().map(|(mount_id, _)| (*mount_id, ())).collect();
    for (mount_id, ledger) in loaded.ledgers {
        match ids.position(mount_id) {
            Some(i) => mount_attribute[i] = ledger,
            None => pending_owners.get_or_default(mount_id).ledger = Some(ledger),
        }
    }
    // Each pending row's own instrument and account, as its last own line named them, and a STOPPED strategy's share
    // (decision 0113's verdict 5) marked parked; a mount of the id this core runs took the ledger above.
    let parked_ids: Vec<MountId> =
        loaded.own.iter().filter(|o| o.2).map(|&(mount_id, ..)| mount_id).collect();
    for (mount_id, own, parked) in loaded.own {
        if ids.position(mount_id).is_none() {
            let p = pending_owners.get_or_default(mount_id);
            (p.parked, p.own) = (parked, own);
        }
    }
    // Journal v18: the gateway rings' resume points the boot restore handed in, held by the core so the next
    // `Snapshot` keeps the cursor of an account that stays quiet (empty on a box with no gateway and on every
    // replay core). Taken here, before `config` moves into the struct below. Each key is typed in the journal since
    // format 41's step (a word that is no account's key refuses its record at the read).
    let gateway_cursors: Vec<(AccountRef, vike_model::EventRingCursor)> =
        std::mem::take(&mut config.gateway_cursors);
    // The JOURNAL's ledgers (`CoreConfig::mount_attribution`, the latest `Snapshot`'s rows) only for a mount
    // the file holds no ledger for: the file writes one per attributed fill, the `Snapshot` at its
    // cadence, so after a crash the file is the fresher of the two.
    let mut mount_latched: Vec<bool> = vec![false; mounts.len()];
    let mut mount_loss_base: Vec<f64> = vec![0.0; mounts.len()];
    // Each mount's not-active policy by its id, absent `pause` (`mount_policy.rs`), parallel to `mounts`.
    let mut mount_policy: Vec<super::mount_policy::MountPolicySlot> = ids
        .slots()
        .iter()
        .map(|id| super::mount_policy::MountPolicySlot {
            policy: config.mount_not_active_policies.get(id).copied().unwrap_or_default(),
            ..Default::default()
        })
        .collect();
    // The stops and latches of journaled mounts this core does not run, kept for their return (`mount_policy.rs`).
    let mut parked_mounts: MountTable<super::mount_policy::ParkedMount> = MountTable::default();
    // The ids such a latch is kept for (`CoreConfig::profile_mount_ids`): the profile's and the runtime mounts their
    // record brings back after the boot (the root reads the record and names them there), and the stopped strategies
    // whose share is parked (above). `None`: not told, every one kept.
    let latch_owners = config.profile_mount_ids.take().map(|mut ids| {
        ids.extend(parked_ids.iter().copied());
        ids
    });
    // A latch (or the operator's stop) dropped for a mount removed from the profile: made durable by the boot
    // `Snapshot` below.
    let mut latch_dropped = false;
    for row in config.mount_attribution.drain(..) {
        // the row's id: its slot, its parked flags and its pending ledger go by its number
        let row_id = row.mount_id;
        // A STOP by the not-active policy rides the `Snapshot` as the latch does, and comes back with it while the
        // mount's policy is still `stop`: only an operator's resume runs the mount again (decision 0305), a restart
        // does not. The per-mount budget latch rides the `Snapshot` alone (the file keeps no flag), so it is read
        // whether or not the file holds this mount's ledger, and only for a mount that still has an ACTIVE budget:
        // a latch restored for a mount whose budget was since removed would refuse its orders for good. A mount
        // with no live slot keeps both, parked, until it returns (`mount_policy.rs`'s `ParkedMount`).
        let live = ids.position(row_id).filter(|&i| mounts[i].is_some());
        let stop_kept = row.stopped
            && config.mount_not_active_policies.get(&row_id)
                == Some(&vike_model::NotActivePolicy::Stop);
        // The OPERATOR's stop comes back whatever the policy (decision 0113's verdict 5 as amended 2026-12-28): the
        // profile mounts the strategy again STOPPED, its share with it, until his resume; a mount not live keeps it
        // parked while the profile names it (or its record or its parked share brings it back), as its latch.
        let unmount_kept =
            row.unmounted && latch_owners.as_ref().is_none_or(|o| o.contains(&row_id));
        if unmount_kept {
            parked_mounts.get_or_default(row_id).unmounted = true;
        } else if row.unmounted {
            latch_dropped = true;
            tracing::info!(
                target: "vike_core::core",
                mount = row_id.name(),
                "the operator's stop of a mount the profile no longer names is dropped: added again, it runs"
            );
        }
        match live {
            Some(i) => {
                mount_policy[i].stopped |= stop_kept || unmount_kept;
                if row.latched && mount_budget[i].is_some_and(|b| vike_risk::budget::is_active(&b))
                {
                    mount_latched[i] = true;
                }
            }
            None => {
                let budget =
                    config.mount_budgets.get(&row_id).copied().or(config.mount_budget_default);
                let latch_kept =
                    row.latched && budget.is_some_and(|b| vike_risk::budget::is_active(&b));
                // …and only while the mount is still the profile's (or a recorded runtime mount): one the operator
                // removed is dropped, so a mount added again under its id starts unlatched
                let removed =
                    latch_kept && latch_owners.as_ref().is_some_and(|o| !o.contains(&row_id));
                if removed {
                    latch_dropped = true;
                    tracing::info!(
                        target: "vike_core::core",
                        mount = row_id.name(),
                        "the budget latch of a mount the profile no longer names is dropped: added again, it starts \
                         unlatched"
                    );
                }
                let latch_kept = latch_kept && !removed;
                if stop_kept || latch_kept {
                    let p = parked_mounts.get_or_default(row_id);
                    p.stopped |= stop_kept;
                    p.latched |= latch_kept;
                }
            }
        }
        // …and so does the loss budget's base (decision 0239), the same way: an operator's un-latch put the
        // mount's net realized PnL here, and without it the restart judges the cumulative loss that latched the
        // mount and latches it again at the first sweep. The ledger it is a base for may come from the file
        // (the fresher of the two after a crash): both are cumulative figures of the same mount.
        // A mount with no slot keeps it parked with its latch, by the latch's rule (`ParkedMount::loss_base`).
        if row.loss_base != 0.0 && row.loss_base.is_finite() {
            match ids.position(row_id) {
                Some(i) => {
                    if mount_budget[i].is_some_and(|b| vike_risk::budget::is_active(&b)) {
                        mount_loss_base[i] = row.loss_base;
                    }
                }
                None => {
                    let budget =
                        config.mount_budgets.get(&row_id).copied().or(config.mount_budget_default);
                    let owned = latch_owners.as_ref().is_none_or(|o| o.contains(&row_id));
                    if owned && budget.is_some_and(|b| vike_risk::budget::is_active(&b)) {
                        parked_mounts.get_or_default(row_id).loss_base = row.loss_base;
                    }
                }
            }
        }
        if file_ledgers.contains_key(row_id) {
            continue;
        }
        let ledger = MountAttribution {
            size: row.size,
            average_price: row.average_price,
            realized_pnl: row.realized_pnl,
            commissions_paid: row.commissions_paid,
            legs: Vec::new(),
        };
        let key = row
            .venue
            .zip(row.symbol)
            .map(|(venue, symbol)| vike_model::InstrumentKey { venue, symbol });
        // A stopped strategy's PARKED own row names the instrument its share holds (decision 0113's verdict 5): the own
        // row, and with no mount of the id here its pending row is parked on that instrument, as the file's line parks it.
        let (key, account) = if row.parked {
            if ids.position(row_id).is_none() {
                let p = pending_owners.get_or_default(row_id);
                p.parked = true;
                p.own = p.own.or(key.map(|key| (key, row.account)));
            }
            (None, None)
        } else {
            (key, row.account)
        };
        // One row of the mount's ledger: a keyless row is its own, a keyed one a leg's.
        let slot = match ids.position(row_id) {
            Some(i) => &mut mount_attribute[i],
            None => pending_owners.get_or_default(row_id).ledger.get_or_insert_default(),
        };
        slot.put_keyed_row(key, account, ledger);
    }
    // …and an engine of the venue of a share no mount runs (parked by the file or the `Snapshot`, or a profile mount's
    // taken off the profile) captures applied fills as a waiting mount's does: its straggler and the hand fill that
    // bounds it (`CoreThread::fill_without_mount`)
    let parked_venues = super::mount_policy::share_parked_venues(&pending_owners);
    for e in std::iter::once(&mut engine).chain(extra_engines.iter_mut().map(|(_, e)| e)) {
        e.collect_applied_fills |= parked_venues.contains(&e.venue);
    }
    // Every explicit id a restored arm was armed under is SPENT (`OrderEmulationBook::spent_order_client_ids`), read
    // before any arm is held for a late join, placed or dropped: an arm waiting for its account, one a tier refusal
    // disarms and one no engine places keep their id used, as the core that armed them did (a replay core reads the
    // same rows, so it refuses the same ids).
    let restored_order_client_ids: Vec<vike_model::orders::client_id::OrderIdKey> =
        config.order_emulation_arms.iter().filter_map(|a| a.terms.order_client_id).collect();
    // The books of the accounts that WAIT for their venue are held for their join (`late_join.rs`), before the engines and
    // the books below are restored: no engine of this core carries them, and a skip would drop them from the journal.
    let awaiting = {
        // the ACCOUNTS' engines: a stand-in (a placeholder) carries its account's key and is no book of it
        let keys: Vec<AccountRef> = std::iter::once(&engine)
            .chain(extra_engines.iter().map(|(_, e)| e))
            .filter(|e| !e.stand_in)
            .map(|e| e.route_key)
            .collect();
        let venues: Vec<vike_model::Venue> = account_venues(&engine, &extra_engines).collect();
        super::late_join::take_awaiting(&mut config, &keys, &venues, &mut boot_notes)
    };
    // Each journaled engine's ACCOUNT state back onto the live engine with its route key (decision
    // 0127); the trading state only when stricter. Before the struct literal: the engines are still
    // these two locals.
    let (tier_refused, restored_books, chain_ends) = apply_restored_engines(
        &mut engine,
        &mut extra_engines,
        std::mem::take(&mut config.restored_engines),
        &RestoreSavedBooks {
            state_dir: config.state_dir.as_deref(),
            snap_sequence: config.restored_snap_sequence,
        },
        !config.restore_orders_off,
        &mut boot_notes,
    );
    // THE NODE'S STATE, rebuilt from what the restore put back (the floor itself is not journaled): see
    // `restored_node_floor`. A fresh core reads `Active` here.
    let node_floor = restored_node_floor(&engine, &extra_engines);
    // Whether the engines are not all in one currency group (see `CoreCold::ledger_mixed`); fixed here
    // because the group is set when an engine is built, before it reaches the core.
    // A placeholder is in no group (`cold/risk.rs`'s `gather_curve_members`).
    let ledger_mixed = extra_engines.iter().enumerate().any(|(i, (_, e))| {
        !is_placeholder_engine(i + 1, e) && e.ledger_currency_key() != engine.ledger_currency_key()
    });
    // The journal's closed-trade ledgers, resumed by each mount as it comes up (below, and at a runtime mount's
    // door).
    let mut closed_trades = std::mem::take(&mut config.closed_trades);
    // An engine whose snapshot was ANOTHER TIER's book restored nothing, so the ledgers of the mounts
    // that trade it (the file's and the journal's, both applied above) must not describe it either.
    if !tier_refused.is_empty() {
        let slots: Vec<usize> = (0..mounts.len())
            .filter(|&i| mounts[i].is_some() && tier_refused.contains(&mount_engine[i]))
            .collect();
        for &i in &slots {
            mount_latched[i] = false; // the book it judged was not restored, so neither is its latch
            mount_loss_base[i] = 0.0; // …nor the base it judged the loss from
        }
        // …nor its closed trades, whose open lots were that book's.
        closed_trades.retain(|c| !slots.iter().any(|&i| ids.slot(i) == c.mount_id));
        forget_refused_mount_ledgers(
            &slots,
            &ids,
            &mut mount_attribute,
            order_owners.as_mut(),
            boot_ms,
            &mut boot_notes,
        );
    }
    // Per-mount DECLARED extra symbols (`Mount::symbols`), parallel to `mounts` (same
    // indices) — the opt-in that makes the order verbs' `symbol` argument authoritative for
    // that mount. `any_mount_multi` is the gate (as `any_mount_budget` is):
    // false — no mount declares a symbol — means the drain takes the
    // stamp-the-mount's-symbol path and every per-symbol read falls through to its scalar.
    let mount_symbols: Vec<Vec<MountLeg>> =
        mounts.iter().map(|m| m.as_ref().map(|m| m.symbols.clone()).unwrap_or_default()).collect();
    let any_mount_multi = mount_symbols.iter().any(|v| !v.is_empty());
    // The CROSS-VENUE reference-quote gate (the xEMM lane) — the narrower sibling of
    // `any_mount_multi`: `true` only when some mount declared a leg on a venue OTHER than its own,
    // which is the only shape [`CoreThread::drive_strategy_reference_quote`] can ever match. It is
    // computed HERE, once, precisely so the two per-market-message call sites in the `Ingest::Quote`
    // / `Ingest::Book` arms cost ONE BOOL LOAD on every runtime that has no such mount — the
    // `p99 < 10µs` fold must not grow a `mounts` scan for a feature nobody mounted. A same-venue-only
    // declared mount (`MountLeg::same_venue`) leaves this `false`.
    let any_mount_ref = mounts.iter().enumerate().any(|(i, m)| {
        m.as_ref()
            .is_some_and(|m| mount_symbols[i].iter().any(|l| l.venue.is_some_and(|v| v != m.venue)))
    });
    // Open the write-ahead journal ONCE, here, so BOTH spawn paths (single- and multi-symbol,
    // via spawn_core/spawn_core_multi) and the synchronous test core get it. A broken journal
    // dir MUST fail loudly (a refused start, below), never be silently dropped — a live core that thinks it is
    // journaling but is not is worse than one that refuses to start.
    let journal = config.journal.as_ref().map(|jc| {
        // Fire once at startup (here), not per-message: `snapshot_every == 0` makes the after-fold
        // `journaled_since_snap >= snapshot_every` cadence check ALWAYS true, so the core would take
        // a full-state Snapshot + blocking `flush()` on EVERY exec-lane message — a silent p99 cliff.
        // Turn that perf cliff loud.
        debug_assert!(
            jc.snapshot_every > 0,
            "snapshot_every must be >= 1 (0 would snapshot+flush every message)"
        );
        // Not a panic: a journal that cannot be opened is a refused START, and the most routine cause
        // is the single-writer interlock (`AddrInUse`, whose message names the cure). The tradehub's
        // root already refuses a held journal by name before it gets here (`restore_for_boot`,
        // which takes the same lock), so this is the race and the other failures: a fresh
        // directory two launches reach together, a read-only or full disk.
        // Its stages held by `journal_stage_holder` when the root set one.
        let mut journal = vike_journal::Journal::open_held(
            &jc.dir,
            jc.file.clone(),
            config.journal_stage_holder.clone(),
        )
        .unwrap_or_else(|e| super::journaling::refuse_start_journal_open(&jc.dir, &e));
        // its records name orders by key: written as their text under the core's one table
        journal.share_order_sessions(sessions.clone());
        journal
    });
    // The closed-trade ARCHIVE beside it (`mount/closed_trades.rs`'s "A restart"), opened once the journal holds the
    // directory's single-writer lock. One that does not open is an ERROR and no refused start: the rows it would
    // hold ride every `Snapshot` instead.
    let closed_archive = config.journal.as_ref().and_then(|jc| {
        vike_journal::TradeClosedArchive::open(&jc.dir)
            .map_err(|e| {
                tracing::error!(
                    target: "vike_core::core",
                    dir = %jc.dir.display(),
                    error = %e,
                    "the closed-trade archive did not open: every closed row rides every Snapshot instead"
                );
            })
            .ok()
    });
    // The order client id session (resumed, fresh, or switched) and one minting plan per engine at its routing index,
    // chosen ONCE (decision 0270's HFT rule: nothing about the venue is read per order).
    let (order_client_id_gen, order_client_id_plans, order_client_id_switched) =
        resume_order_client_id_generator(
            &config,
            &std::iter::once(&engine)
                .chain(extra_engines.iter().map(|(_, e)| e))
                .collect::<Vec<_>>(),
        );
    // The session switched away from is a PAST session of this install: a late fill on an id it minted is ours.
    if order_client_id_switched && let Some(restored) = config.order_client_id_session.clone() {
        config.order_client_id_past_sessions.push(restored);
    }
    // the past sessions as NUMBERS, decoded once (`CoreCold::past_order_id_spaces`)
    let past_order_id_spaces = config
        .order_client_id_past_sessions
        .iter()
        .filter_map(|(session, last)| Some((OrderIdSpace::of(session)?, *last)))
        .collect();
    let past_sessions_off_shape =
        sessions_off_shape(&sessions, &config.order_client_id_past_sessions);
    // The late-retry memory the boot restore handed in, carried by the core into every `Snapshot`.
    let recent_order_client_ids = super::recent_order_client_ids::RecentOrderClientIds::new(
        std::mem::take(&mut config.recent_order_client_ids),
        sessions.clone(),
    );
    // Dead-man's switch: build the pure trip-logic state machine ONLY when the
    // feature is opted in, BEFORE `config` moves into the struct literal below. `None` (default)
    // means the observe hook + boundary sweep are both inert.
    let deadman = config.deadman.as_ref().map(DeadManSilence::new);
    // The LINK dead-man, on the same pattern and independently: `None` (default) means the
    // `Ingest::StreamStatus` observe hook and the boundary sweep are both inert.
    let link_deadman = config.link_deadman.as_ref().map(DeadManLink::new);
    // Read before `config` moves into the struct literal below: the arm-id counter's resume seed
    // (0 = a fresh session). See `CoreConfig::arm_sequence` for why it is resumed at all.
    let config_arm_sequence = config.arm_sequence;
    // Read before `config` moves, like the seed above: `RARE_TICK_CONDITIONALS` starts as the
    // profile's `guards.conditionals_on_ticks`; `restore_arm_routes` raises it for a restored core-held stop.
    let tick_conditionals = config.conditionals_on_ticks;
    let (conditional_books, arm_routes) = restore_conditional_books(
        &mut config.order_emulation_arms,
        &mut config.restored_crossed_arms,
        &sessions,
        tick_conditionals,
    );
    let conditional_owners = std::mem::take(&mut config.conditional_owners);
    let lost_held_exits = std::mem::take(&mut config.lost_held_exits);
    // The contingency book and the held legs a restore carries are put back once the core can number them
    // (`CoreThread::restore_contingencies`, below).
    let contingencies = std::mem::take(&mut config.contingencies);
    // The orders held for their release (`held_release.rs`), in the order they were held: numbered and put back once
    // the core can number them, their timers armed by `rehold_restored_releases`.
    let held_releases = std::mem::take(&mut config.held_releases);
    // The emulated parents (`emulated.rs`), in the order they were accepted; their engines are told to
    // collect order events just below, once the engines sit on the struct.
    let emulated = crate::emulator::OrderEmulationBook::restore(
        conditional_books,
        std::mem::take(&mut config.emulated),
        &sessions,
    );
    // The rebalances (`rebalance.rs`), in the order they were accepted, each told its restart at its first boundary.
    let rebalances = crate::runtime::cold::rebalance::restored_rebalances(std::mem::take(
        &mut config.rebalances,
    ));
    // the boundary's one read for both books (`RARE_WORKS_ORDERS`)
    let works_orders =
        !emulated.working.is_empty() || !emulated.restored.is_empty() || !rebalances.is_empty();
    // Read before `config` moves into the struct literal below; see the field's construction
    // comment for why these four (and only these four) arm the waker-record write.
    let config_journal_waker_records = config.submit_ack_timeout.is_some()
        || config.deadman.is_some()
        || config.link_deadman.is_some()
        || config.price_only.is_some();
    // The placeholders (`spawn.rs`'s `is_placeholder_engine`: a core's no-account primary, a not-running account's
    // engine), each stopped from birth.
    let placeholders: Vec<usize> = std::iter::once(&engine)
        .chain(extra_engines.iter().map(|(_, e)| e))
        .enumerate()
        .filter(|(index, e)| is_placeholder_engine(*index, e))
        .map(|(index, _)| index)
        .collect();
    // A journaling core states each fold (`journal_execution_report`). A replay core states them into its scratch
    // journal, which the refold reads back and places by the source journal's causes (`replay/refold.rs`'s
    // `replayed_reports`): what the boot restore regenerates.
    let execution_reports = journal.is_some();
    // The submit path's fixed facts (`submit_facts.rs`): the primary's, and every mount's.
    let primary_needs_row = super::submit_facts::primary_needs_row(&engine);
    let mount_order_client_id_codes = mounts
        .iter()
        .map(|m| {
            m.as_ref().map_or(
                vike_model::orders::client_id::OrderClientIdStrategyCode::NONE,
                super::submit_facts::strategy_code_of,
            )
        })
        .collect();
    // every slot's id counter, resumed below above the ids the ownership file names for its mount (decision 0313)
    let mount_order_ids = vec![vike_model::OrderStrategyIds::default(); mounts.len()];
    // the journal's closed-trade ledgers by their mount's number, each resumed by its mount as it comes up
    let pending_closed = closed_trades
        .iter()
        .map(|c| (c.mount_id, super::closed_trades::TradeClosedPendingLedger::of(c)))
        .collect();
    // the terminal orders' linger (`order_client_id_terminal` below): none on a history core
    let terminal_linger_ms =
        if engine.registry.frees_finished() { 0 } else { ORDER_CLIENT_ID_PRUNE_LINGER_MS };
    // two flag bits' inputs, read before they move into the struct literal (the bits are set just after it)
    let row_after_fold = order_owners.is_some();
    let assemble_moments = !input_keys.is_empty();
    let mut core = CoreThread {
        hot: CoreHot {
            engine,
            bus: EventBus::new(),
            config,
            market,
            recent: VecDeque::new(),
            journal_refused: Arc::default(),
            dirty: false,
            prices_moved: false,
            bars: indexmap::IndexMap::default(),
            order_client_id_gen,
            order_client_id_plans,
            mint_rows: Default::default(),
            primary_needs_row,
            mount_order_client_id_codes,
            mounts: mounts.into_iter().map(|m| m.map(Box::new)).collect(),
            mount_ids: ids,
            mount_states,
            held_legs_dropped: None,
            held_legs_spare: None,
            order_client_id_owner: None,
            extra_engines,
            // Set just below, once the engines sit on the struct.
            any_paper_engine: false,
            moment_equity_on: false,
            moment_equity_gen: 0,
            step_equity: None,
            // A floor the restore put back reads `Restored`, and so does every engine's own state (the first refresh
            // below, once the mounts are bound, sizes and fills the cache).
            status: super::trading_status::StatusBook::new(node_floor),
            order_windows: crate::snapshot::OrderWindows::default(),
            // The attribution ledgers (and the per-mount budget latch, `mount_latched` below) start EMPTY/zeroed
            // unless a restart seeded them above; an order's mount is its `OrderFacts::mount` in `orders` (seeded
            // just below, otherwise at strategy-submit). `any_mount_budget` gates the whole budget feature
            // to a no-op when no mount has an active budget.
            mount_attribution: mount_attribute,
            // Seeded just below from the restore's ownership, once the engines sit on the struct.
            orders: crate::runtime::order_facts::CoreOrders::new(face),
            mount_order_ids,
            lowered: None,
            last_lowered: Vec::new(),
            submit_by_number: false,
            placing_id: None,
            submit_names: None,
            spare_request: None,
            spare_order_events: Vec::new(),
            spare_order_ends: Vec::new(),
            spare_applied_fills: Vec::new(),
            pumped_wrap: None,
            // A RESTORED ownership seeds NO prune candidates: whether those pre-restart orders are
            // still live is not knowable from the map alone, and the queue only ever fills from a
            // TERMINAL this core actually observes. A restored entry whose order died before the restart
            // therefore lingers — bounded by the restore, not by session length. A HISTORY core (its registry frees
            // finished orders, `CoreStepper::new`) keeps no linger: its paper books answer an order in the fold that
            // made the answer, so nothing comes after its end, and the order is freed at the tail of that dispatch
            // (the owner's «yes» of 2026-12-15, -270 instructions an order on `core 1000000`). Chosen once, here: no
            // branch on any per-order path.
            order_client_id_terminal: super::core_thread::TerminalQueue::new(terminal_linger_ms),
            // Filled just below, once `mounts`, `mount_attribution` and the engines are on the struct.
            mount_closed: Vec::new(),
            mount_brokers: Vec::new(),
            mount_trading_gen: 0,
            // Filled below with the tick table, once `mounts` and the config are on the struct.
            bar_audience: Vec::new(),
            mount_series: Vec::new(),
            mount_bar_ms: Vec::new(),
            plan_gen: 1,
            step_plans: Vec::new(),
            mount_engine,
            mount_latched,
            mount_policy,
            mount_symbols,
            tick_rows: Vec::new(),
            tick_row_last: usize::MAX,
        },
        // every rare container starts empty (`held_releases` is filled below, through its door); the flag bits are set
        // just after this literal
        rare: 0,
        cold: Box::new(CoreCold {
            // the four the assembly may open go in through their doors just below, so their bits say so
            fault: Default::default(),
            journal: Default::default(),
            journaled_since_snap: 0,
            coalesced_denial: None,
            denial_candidate: None,
            denial_modify_mount: None,
            journal_fence_halt: Default::default(),
            order_owners: Default::default(),
            pending_owners: Default::default(),
            closed_archive: Default::default(),
            deadman: Default::default(),
            closing_ids: Default::default(),
            order_client_id_successor: Default::default(),
            placing_rebalance: Default::default(),
            held_orders: Default::default(),
            held_releases: Default::default(),
            pending_modifies: Default::default(),
            restored_chain_ends: Default::default(),
            modify_gave_up: false,
            ouo: Default::default(),
            liquidation_order_client_ids: Default::default(),
            share_clamp_waiting: Vec::new(),
            paper_book_engines: Default::default(),
            in_bar_facts_engines: Vec::new(),
            fills_noted: Vec::new(),
            told_facts: None,
            mount_delays: vec![None; mount_vs.len()],
            mount_vs,
            snapshot,
            rejected,
            bar_lanes: None,
            denied_orders: None,
            history_rejections: None,
            conversions: Vec::new(),
            conversions_steady: false,
            quote_rate_refusals: Vec::new(),
            history_funding: Vec::new(),
            group_notes: None,
            recent_notes: VecDeque::new(),
            recent_notes_published: None,
            recent_published: Arc::new([]),
            accounts_epoch: Default::default(),
            priced: Default::default(),
            drops_published: 0,
            flags_due_at: None,
            journal_write_failed: false,
            journal_stall_lifts: Vec::new(),
            journal_stall_lifted: None,
            sequence: 0,
            recent_order_client_ids,
            rebalances,
            rebalance_carrying: false,
            rebalance_cancelling: false,
            release_poll_due: None,
            release_waiting: Default::default(),
            release_sending: None,
            arm_sequence: config_arm_sequence,
            arm_row: std::cell::OnceCell::new(),
            // Refusal ids start at 0 every session and are deliberately NOT resumed — see the field.
            refusal_sequence: 0,
            refusal_row: std::cell::OnceCell::new(),
            denial_streaks: Vec::new(),
            denial_range: None,
            past_order_id_spaces,
            past_sessions_off_shape,
            denial_logs: Vec::new(),
            // Set by `spawn_core_multi` (the one place the client type is known to be 'static).
            engine_door: None,
            restore_steps: None,
            // Set by `spawn_core_recording`, the refold's spawn.
            closed_tail_recorder: None,
            awaiting,
            bar_step_due: None,
            bar_step_told: Vec::new(),
            closes_held: Vec::new(),
            unattributed: None,
            report_run: (0, 0),
            // WAKER-RECORD GATE:
            // `Ingest::Watchdog` is a pure waker whose dispatch arm is `{}` — it can only matter
            // through the boundary sweeps it lets run. Of those, the ones that mutate order/trading
            // state off wall clock in a way replay cannot reproduce are the stuck-order sweep, the
            // dead-man sweep, the link dead-man's and the price-only timer's (`CoreConfig::link_deadman`,
            // `CoreConfig::price_only`). Journal the waker record only when one of those is enabled — that
            // record is what makes `replay_from` return `Unsupported`, and it MUST keep doing so for
            // them (their wall-clock effects are not re-derivable).
            //
            // The GTD expiry sweep is no member: it journals each
            // expiry write-ahead (`JournalRecord::GtdExpire`) and its only local action —
            // `Engine::cancel_order` — publishes nothing and mutates no fenced state (the
            // authoritative `OrderCanceled` arrives as its own journaled `Ingest::Event` and replays
            // independently). So a `gtd_sweep`-only core writes NO waker record and replays/crash-
            // restores normally. Enabling it ALONGSIDE a member still forfeits replay — for that
            // feature's own reasons, loudly. When none is on, the boundary can only run
            // replay-NEUTRAL observers (equity sample, strategy-state save, portfolio snapshot,
            // readiness probe), so the waker provably cannot move fenced state and journaling it would
            // only make an otherwise perfectly replayable session unreplayable.
            journal_waker_records: config_journal_waker_records,
            confirm_issued_ms: Default::default(),
            command_confirm_issued_ms: Default::default(),
            trade_link: std::collections::BTreeMap::new(),
            latch: vike_risk::drawdown::DrawdownLatch::new(),
            latch_members: Vec::new(),
            latch_real: Vec::new(),
            latch_wallets: Vec::new(),
            latch_events: Vec::new(),
            latch_adoptions: Vec::new(),
            latch_groups: Vec::new(),
            ledger_mixed,
            node_floor,
            account_holds: std::collections::BTreeMap::new(),
            // Told at the core's first moment (`CoreThread::run`), before any data hook: the refresh below sets the flag.
            mount_trading: Vec::new(),
            status_queue: Vec::new(),
            status_queue_seq: 0,
            status_queued: false,
            status_clear: Vec::new(),
            // every mount starts unstarted (a restart too): the first moment it hears starts it at its open
            mounts_unstarted: true,
            combos_lowered: false,
            due_timers: Vec::new(),
            watchdog_tick_ms: 0,
            equity_timer: None,
            equity_rows: Vec::new(),
            state_save_timer: None,
            reconcile_alerts: indexmap::IndexMap::new(),
            reconcile_superseded: std::collections::HashMap::new(),
            reconcile_announce: vike_execution::recon::ReconcileHeldAnnouncer::default(),
            reconcile_pass: std::collections::HashMap::new(),
            reconcile_last_pass_timestamp: 0,
            deadman_tick_ms: 0,
            // The LINK dead-man: same shape, same inert-when-`None` contract.
            link_deadman,
            link_deadman_tick_ms: 0,
            // The price-only sweep: same shape, armed by `arm_boundary_timers` only when configured.
            price_only_tick_ms: 0,
            periodic_due_ms: [0; TIMER_KINDS],
            skip_episodes: vike_risk::basis::SkipEpisodes::new(),
            margin_call_quiet_until: std::collections::BTreeMap::new(),
            margin_warning_held: std::collections::BTreeSet::new(),
            risk_clock_faulted: std::collections::BTreeSet::new(),
            safe_state_entered: false,
            // Both tick cadences are set by `arm_boundary_timers` (only when their
            // config knob is `Some`); 0 + an empty set means the features are inert.
            gtd_tick_ms: 0,
            gtd_canceled: Default::default(),
            gtd_next: i64::MIN,
            gtd_writes: Vec::new(),
            delivery_canceled: Default::default(),
            delivery_unknown_reported: Default::default(),
            portfolio_snap_tick_ms: 0,
            // 0 tick + an empty dedup map ⇒ the fast in-flight confirm
            // is inert; `arm_boundary_timers` sets the tick only when `inflight_confirm` is `Some`.
            inflight_confirm_tick_ms: 0,
            exposure_pair_armed: false,
            inflight_confirm_last_ms: Default::default(),
            awaiting_strategy,
            awaiting_account: Vec::new(),
            restore_counters: RestoreCounters::default(),
            stop_holds: vike_execution::OrderKeyMap::default(),
            fired_limit_closes: Default::default(),
            takes: Vec::new(),
            restore_unread: Default::default(),
            spare_brokers: Vec::new(),
            hook_brokers: Vec::new(),
            mount_heard: Vec::new(),
            bar_rank: Vec::new(),
            cross_section: Box::default(),
            bar_mirrors: Vec::new(),
            tick_mirrors: Vec::new(),
            mount_universes: Vec::new(),
            mount_closes_at_close: Vec::new(),
            mount_closed_clock: Vec::new(),
            mount_archive: Vec::new(),
            pending_closed,
            moment_series: Vec::new(),
            mounted_filed: false,
            set_slots: Vec::new(),
            held_steps: Vec::new(),
            series_calendars: Vec::new(),
            self_wake: None,
            mount_loss_base,
            parked_mounts,
            mount_reoffer_said: std::collections::BTreeSet::new(),
            unmount_closes: Rare::empty(Vec::new()),
            // the account rules' state: nothing until a drain or the clock first judges a mount under them
            mount_pnl_peaks: Vec::new(),
            orders_reduced: 0,
            resizes_due: Vec::new(),
            leverage_freed: LeverageFreed::default(),
            leverage_freed_spare: LeverageFreed::default(),
            leverage_scratch: Default::default(),
            leverage_verb: Default::default(),
            forecasts_refused: MountTable::default(),
            // Filled just below by its one writer, once the engines and `mounts` are on the struct.
            mount_leg_values: Vec::new(),
            mount_view_series: Vec::new(),
            // asked of each strategy at the mount change below (`rebuild_mount_warmups`)
            mount_warmups: Vec::new(),
            // resolved at a declared slot's first lend (`ready_view_rows`)
            mount_view_rows: Vec::new(),
            // a history run of several engines sets it while it steps (`CoreStepper::run_moments`)
            keep_bar_views: false,
            mount_leg_rows: Vec::new(),
            // The tick lane's table, filled just below by the one builder, once `mounts`,
            // `mount_symbols` and `RARE_MOUNT_MULTI` (all three read by the rule it is built from) are
            // on the struct.
            tick_audience: std::collections::HashMap::new(),
            tick_starters: false,
            tick_row_index: Default::default(),
            tick_lanes: None,
            // The mount-row cache starts EMPTY at epoch 0 (`CoreCold::mount_epoch`): see its doc.
            mount_rows: MountViewCache::empty(),
            mount_epoch: 0,
            // the rare containers start empty; the placeholders, the inputs and the fan-out are filled just below,
            // through their doors, once the engines sit on the struct
            fired_stops: Default::default(),
            stop_refusals: vike_execution::OrderKeyMap::default(),
            modifies: Default::default(),
            contingency_races: Default::default(),
            open_moments: Default::default(),
            inputs: Default::default(),
            mount_policy_due: Default::default(),
            mount_warm_due: Default::default(),
            retired_engines: Default::default(),
            placeholders: Default::default(),
            admitted_fanout: Default::default(),
            gateway_cursors,
            reconcile_coin_deltas: indexmap::IndexMap::new(),
            paper_noted: std::collections::HashSet::new(),
            published_bars: indexmap::IndexMap::new(),
            mount_told: Vec::new(),
            lost_book_answers: Vec::new(),
            // every rare container below starts empty; `emulated` and `mount_budget` are filled through their doors
            // just after the struct
            restored_orders: Default::default(),
            contingency: Default::default(),
            emulated: Default::default(),
            // 50ms resolution × 1024 slots ⇒ ~51s rotation; covers a typical watchdog half-timeout in
            // the bounded stepping path and falls back to the full-rotation pass for larger ones. Empty
            // until `arm_boundary_timers` arms the sweep cadence (only when the watchdog is enabled).
            timers: Rare::empty(TimerWheel::new(50, 1024)),
            data_delays: Default::default(),
            mount_budget: Default::default(),
            close_row: Default::default(),
            // The test-only fields LAST: `panic_site_gate`'s `#[cfg(test)]` scan then ends at the `};` below
            // instead of hiding the production lines after it.
            #[cfg(test)]
            journal_every_modify: false,
            #[cfg(test)]
            journal_every_denial: false,
            #[cfg(test)]
            drain_general: false,
            #[cfg(test)]
            drained_alone: 0,
            #[cfg(test)]
            answers_by_queue: false,
            #[cfg(test)]
            tick_mirror_by_key: false,
            #[cfg(test)]
            quote_pump_whole: false,
            #[cfg(test)]
            panic_folding: None,
        }),
    };
    // The rare `Option`s an assembly opens (`CoreCold`), each through its door, which sets its bit of the word.
    core.cold.journal.with(&mut core.rare, |j| *j = journal);
    core.cold.order_owners.with(&mut core.rare, |o| *o = order_owners);
    core.cold.closed_archive.with(&mut core.rare, |a| *a = closed_archive);
    core.cold.deadman.with(&mut core.rare, |d| *d = deadman);
    // The flag bits of `rare`, first: before anything below reads one. `RARE_ROW_AFTER_FOLD`'s lot half is stated by
    // `rebuild_leg_values` below, once the engines and their grids are in place; `RARE_DRAINS_LATE` starts clear (no book
    // was asked yet; `refresh_paper_engines`, below, writes it).
    for (bit, on) in [
        (RARE_WORKS_ORDERS, works_orders),
        (RARE_MULTI_ACCOUNT, multi_account),
        (RARE_TICK_CONDITIONALS, tick_conditionals),
        (RARE_EXECUTION_REPORTS, execution_reports),
        (RARE_INTAKE_WORK, true),
        (RARE_ROW_AFTER_FOLD, row_after_fold),
        (RARE_ASSEMBLE_MOMENTS, assemble_moments),
        (RARE_MOUNT_MULTI, any_mount_multi),
        (RARE_MOUNT_REF, any_mount_ref),
        (RARE_MOUNT_BUDGET, any_mount_budget),
    ] {
        set_rare_flag(&mut core.rare, bit, on);
    }
    // …and the containers assembly fills, through their doors: the placeholders and the mounts' inputs
    core.cold.placeholders.with(&mut core.rare, |p| *p = placeholders);
    core.cold.inputs.with(&mut core.rare, |book| {
        *book = super::inputs::MountInputBook { keys: input_keys, slots: mount_inputs };
    });
    // the restored emulated book and the mounts' budgets, through their doors (each sets its bits)
    core.cold.emulated.with(&mut core.rare, |e| *e = emulated);
    core.cold.mount_budget.with(&mut core.rare, |b| b.0 = mount_budget);
    // The ownership the restore inputs carry, as the facts of each named order (`runtime/order_facts.rs`): before
    // anything below reads a mount by an order (the closed-trade tail, the restored orders). Numbering order is the
    // map's and decides nothing.
    for (key, &mount) in order_client_id_mount.iter() {
        // by its key alone (the file's map names no engine): the first engine that numbers it files it
        core.set_mount_of_key(key, mount);
    }
    core.restore_contingencies(contingencies);
    // …the ended members of the restored books' modify chains, which no registry holds (`CoreCold::restored_chain_ends`)
    core.cold.restored_chain_ends.with(&mut core.rare, |t| *t = chain_ends);
    // …and the orders held for their release, each numbered on the engine its route key names
    for h in held_releases {
        let engine = core.engine_index_for_route_key(h.route_key);
        let order =
            core.intern_order_key(engine, h.request.order_client_id, &OrderClientId::default());
        core.cold.held_releases.with(&mut core.rare, |held| held.insert(order, h));
    }
    // …the mounts with no slot yet, each with its row, and their orders, each waiting for its mount's bind (an
    // operator's, which no mount binds, for its pass)
    core.cold.pending_owners.with(&mut core.rare, |t| *t = pending_owners);
    core.cold.restored_orders.with(&mut core.rare, |store| {
        for (key, order) in waiting {
            let stage = match order.mount_id == MountId::PROTECTIVE_STOP {
                true => OrderStageRestore::Restored,
                false => OrderStageRestore::AwaitsMount { adopted: false },
            };
            store.insert(key, (order, stage));
        }
    });
    // …and whether a stopped strategy's share is parked among those rows (`RARE_SHARES_PARKED`)
    core.shares_parked_recompute();
    // What the boot restore owes the execution stream, journaled first: before any report the
    // steps below make up, the boot `Snapshot` and the first dispatch. Empty on every core but the one a restore
    // applied to, so a replay core reads nothing here. Its lines go on the ring after the restore's own (below).
    let owed_notes = core.journal_owed_execution_reports();
    // A replay core's engines file every pre-trade decision that read market data the journal does not hold
    // (`Engine::market_dependent`): such an order's reports are recorded as unverified, never regenerated.
    if core.hot.config.replay_core {
        core.hot.engine.record_market_dependent = true;
        for (_, e) in &mut core.hot.extra_engines {
            e.record_market_dependent = true;
        }
    }
    // Decision 0279: before anything below can send, no order leaves before its journal record is in
    // the kernel's page cache (`journal_send_fence`).
    if let Some(fence) = core.journal_send_fence() {
        core.hot.engine.send_fence = Some(fence.clone());
        for (_, e) in &mut core.hot.extra_engines {
            e.send_fence = Some(fence.clone());
        }
    }
    core.rebuild_tick_audience();
    core.rebuild_mount_numbers();
    core.rebuild_admitted_fanout();
    core.rebuild_leg_values();
    // The account rules' per-mount profit-and-loss peaks the journal's `Snapshot` carried (`broker_drain.rs`'s
    // `restore_mount_pnl_peaks`): a restart never relaxes the drawdown cut. Empty on every core with no such rule.
    let peaks = std::mem::take(&mut core.hot.config.mount_pnl_peaks);
    if !peaks.is_empty() {
        core.restore_mount_pnl_peaks(&peaks);
    }
    // Each mount's closed-trade ledger: the journal's, with the fills and liquidations of the journal's tail
    // booked on it, or the position its restored ledger says it holds (`mount/closed_trades.rs`'s "A restart"); the
    // boot instant reads no clock a non-restoring core did not.
    core.hot.mount_closed = vec![None; core.hot.mounts.len()];
    core.cold.mount_closed_clock = vec![None; core.hot.mounts.len()];
    core.cold.mount_archive = vec![Default::default(); core.hot.mounts.len()];
    let tail = std::mem::take(&mut core.hot.config.closed_tail);
    // …and the shares the `Snapshot` gave with them: an id the file holds a ledger of has the tail in it already
    core.book_closed_tail(tail, &file_ledgers);
    for i in 0..core.hot.mounts.len() {
        core.restore_closed_trades(i, boot_ms);
    }
    core.refresh_paper_engines();
    // The rows a REPLAY core is told for orders that predate it (`CoreConfig::order_client_id_routes`; empty for
    // every live core), so the lifecycle event, fill or release of one of them finds its engine
    // the way the dead core's engine rows (`OrderFacts::row`) did.
    for (order_client_id, key) in std::mem::take(&mut core.hot.config.order_client_id_routes) {
        if let Some(i) = core.engine_index_for_route_key(key)
            && core.order_client_id_row_needed(i)
        {
            core.set_row_of_key(order_client_id, i);
        }
    }
    // The boot restore's own lines first (decision 0127: its startup line, a torn or broken
    // journal, PROTECTION LOST, the ownership and engine notes above), then what the steps below
    // find.
    for n in boot_notes.into_iter().chain(owed_notes) {
        core.ring(n);
    }
    // Each slot's id counter resumes above every id its mount used (the file's floors), BEFORE a restored order with
    // no id takes one; then each slot-bound restored order goes back under its owner: its id, its engine and its row
    // in the restored collection (all of it a no-op under `CoreConfig::restore_orders_off`).
    for (slot, floor) in slot_floors {
        core.hot.mount_order_ids[slot].resume_above(floor);
    }
    // ...and above every id a restored rebalance names (the journal's book), which a box with no ownership file has no
    // floor of
    core.resume_ids_above_rebalances(None);
    for (slot, key, order) in slot_bound {
        core.restore_owned_order(slot, key, order);
    }
    // The rest of the boot restore (`boot_restore.rs`): restored arms get their engine and owner
    // back, a held exit a broken journal lost is a terminal reject its mount hears, and a restored
    // order on a paper book rests again (its mount hears `Accepted`) or, held by no journal, is gone.
    for key in restored_order_client_ids {
        core.cold.emulated.with(&mut core.rare, |e| e.spent_order_client_ids.insert_absent(key, 0));
    }
    core.restore_arm_routes(arm_routes, conditional_owners, &tier_refused);
    core.tell_lost_held_exits(lost_held_exits);
    core.restored_paper_orders_gone_at_boot(|_, _, _| true);
    // The cancel-first modifies a `Snapshot` kept, in flight again (`cold/modify.rs`'s `restore_modifies`): after the
    // restored orders are back under their owners, so a replacement goes out through the door that placed its old order.
    let modifies = std::mem::take(&mut core.hot.config.restored_modifies);
    core.restore_modifies(modifies);
    // The orders the journal held for their release are held again: their engine row and their timer.
    core.rehold_restored_releases();
    core.rework_restored_emulated();
    // ...and what a flatten still out had taken, beside them, until its close ends (`cold/closes.rs`)
    let taken = std::mem::take(&mut core.hot.config.takes);
    if !taken.is_empty() {
        core.restore_takes(taken);
    }
    // A restored OUO leg's fills were driven before the restart: counted so, so none is spent twice.
    core.seed_ouo_driven();
    // The operator's trace of ownership that found no mount: one line per mount id, in id order.
    for n in super::boot_restore::pending_owner_notes(
        &core.cold.pending_owners,
        &core.cold.restored_orders,
    ) {
        core.say_restore(n);
    }
    core.note_gated_restores();
    // The books held for their accounts' joins, valued once for the drawdown latch (`late_join.rs`'s `HeldCurve`).
    core.count_held_books();
    // A node with engines in several currencies says so once at boot (and a hot add of one says so again,
    // `add_engine_hot`): the totals it publishes are the first live engine's currency, the others are listed.
    core.report_currency_groups();
    // Each boot mount's strategy FILE is journaled once, as it opens (`StrategyFileMounted`): cold, once per
    // boot, and only a mount a file names, so a core with none (a test's, a replay core's) reads no clock here.
    for i in 0..core.hot.mounts.len() {
        if core.hot.mounts[i].is_some() {
            core.journal_strategy_file(i);
        }
    }
    // A tier refusal is made DURABLE at once: ONE `Snapshot` of the engines as they now are (the refused
    // one empty, halted if it held a position, and stating its own tier), because until some `Snapshot`
    // is written the journal's restore base is still the other tier's, and a boot after a crash
    // would refuse it again (halting the engine the operator had resumed, re-zeroing the mount
    // ledgers it wrote since, and discarding what the refold folded onto that book). The same ONE
    // `Snapshot` makes an order client id session SWITCH durable before the first mint (decision 0270's D1), so the
    // next boot refolds from a checkpoint that already holds the new session. …and so does a latch dropped for a
    // mount removed from the profile: a boot after a crash then restores no latch for it, even with the mount added
    // again. Only a core that refused, switched or dropped something writes it, so a replay core (which restores no
    // engines, never switches and is told no profile) reads no clock here, and a journal-less core writes nothing
    // (`write_snap`).
    if !tier_refused.is_empty() || order_client_id_switched || latch_dropped {
        let now = core.hot.config.clock.now_ms();
        core.write_snap(now);
    }
    // Last, every account's positions as this boot holds them, or why it cannot:
    // after the owed reports, whose effects the restored books already hold, and before the first dispatch, whose
    // effects they do not. Nothing in the assembly moves a position.
    core.journal_position_snapshot(&restored_books);
    // The trading-status cache over the engines and mounts as assembled (`trading_status.rs`).
    core.refresh_status();
    // …and the first passes the root's legs owe, before any boundary (a release due while the node was down meets
    // the wait at the first one) and with the restored arms routed above.
    core.note_first_passes_owed();
    core
}

/// Take every mount `awaiting` names by MOUNT ID out of `mounts` (each slot still `Some`), keeping the others
/// in their order: [`CoreConfig::mounts_awaiting_strategy`]'s parking. `awaiting` empty leaves `mounts` as it was.
/// Each parked mount keeps its id, the one its strategy's arrival is matched by.
/// How often: once per core, at assembly; never on the fold.
fn park_awaiting_strategy(
    mounts: &mut Vec<Option<Mount>>,
    awaiting: &[MountId],
) -> Vec<(MountId, Mount)> {
    if awaiting.is_empty() {
        return Vec::new();
    }
    let (parked, kept): (Vec<_>, Vec<_>) = std::mem::take(mounts)
        .into_iter()
        .flatten()
        .map(|m| {
            // the mount's id, derived and interned once, at its door
            let mid = vike_model::mount_id_with(
                m.controller_id.as_deref(),
                m.venue.word(),
                &m.symbol,
                &m.interval,
            );
            (MountId::new(&mid), m)
        })
        .partition(|(id, _)| awaiting.contains(id));
    *mounts = kept.into_iter().map(|(_, m)| Some(m)).collect();
    for (_, m) in &parked {
        tracing::warn!(
            target: "vike_core::core",
            venue = %m.venue,
            "MOUNT {}/{} @ {} is PARKED: its strategy is not here yet (its file is still building); it \
             mounts when its strategy arrives",
            m.venue,
            m.symbol,
            m.interval
        );
    }
    parked
}

/// [`assemble_core`]'s mount-id derivation, durable-state load and uniqueness assert, run once per
/// spawned core.
/// How often: once per core, at assembly; never on the fold.
fn load_mount_ids(
    mounts: &mut [Option<Mount>],
    state_dir: Option<&std::path::Path>,
) -> Vec<String> {
    // Derive each mount's deterministic mount_id here, at the ONE
    // mount choke point, and — when a state_dir is configured — load its durable-state sidecar
    // (if one exists) into the strategy BEFORE it ever runs. This is load-only: `on_start` is
    // heard later, at the mount's lazy start (`cold/hooks.rs`'s `drive_strategy_lifecycle`). `mount_ids` is
    // stored on `CoreThread` (parallel to `mounts`, same indices) so save-on-stop reuses it without recomputing.
    //
    // The id is `mount_id_with`, i.e. this mount's OWN
    // `Mount::controller_id` when it has one, else the
    // `{venue}__{symbol}__{interval}` derivation. The uniqueness assert below is what makes
    // the id an identity rather than a hint. Reading the id OFF THE MOUNT is load-bearing, not
    // cosmetic: the id is a state-sidecar filename AND the journal attribution key, so an
    // assembly-order-indexed source would silently hand mount B the id (and therefore the durable
    // state) of mount A the moment `extra_mounts` is reordered.
    let mount_ids: Vec<String> = mounts
        .iter_mut()
        .map(|slot| {
            let m = slot.as_mut().expect("just populated above");
            let mid = vike_model::mount_id_with(
                m.controller_id.as_deref(),
                m.venue.word(),
                &m.symbol,
                &m.interval,
            );
            if let Some(dir) = state_dir
                && let Some(v) = vike_journal::strategy_state::read_state(dir, &mid)
            {
                // `load_state` is arbitrary user strategy code — guard it like every other
                // strategy-hook call site (every dispatch runs under `catch_unwind`).
                // A corrupt/incompatible sidecar must fail OPEN (start fresh, un-loaded)
                // rather than crash app startup; `AssertUnwindSafe` is sound for the same
                // reason `runtime/mod.rs`'s "Panic policy" gives for the dispatch guard — a strategy left
                // mid-panic is only ever read/overwritten again, never relied on to be
                // consistent.
                match catch_unwind(AssertUnwindSafe(|| m.strategy.load_state(&v))) {
                    Ok(Ok(())) => {}
                    Ok(Err(refusal)) => {
                        vike_journal::strategy_state::warn_state_refused(&mid, &refusal)
                    }
                    Err(payload) => tracing::warn!(
                        target: "vike_core::strategy_state",
                        mount_id = %mid,
                        reason = %payload_text(&*payload),
                        "strategy load_state panicked — starting fresh"
                    ),
                }
            }
            mid
        })
        .collect();
    // Mount identity must be UNIQUE, and a duplicate is a
    // configuration fault the runtime must not paper over. Two mounts sharing an id share ONE state
    // sidecar file (`<state_dir>/<mount_id>.msgpack` — the later save silently overwrites the earlier
    // strategy's durable state), ONE journal `mount_id` provenance (so the order-client-id->mount rebuild on
    // restart cannot tell them apart), and ONE identity everywhere else the id is a key. Failing
    // LOUDLY at mount time — before a single order can be minted — is the same discipline the
    // journal open in [`assemble_core`] applies ("a live core that thinks it is journaling but
    // is not is worse than one that refuses to start"). Cost is O(mounts²) over a handful of slots,
    // once, at assembly.
    for (i, id) in mount_ids.iter().enumerate() {
        if let Some(j) = mount_ids[..i].iter().position(|previous| previous == id) {
            panic!(
                "duplicate strategy-mount id `{id}` (mounts {j} and {i}): two mounts on one \
                 (venue, symbol, interval) share a state sidecar, a journal identity and a budget \
                 key — give each a distinct `Mount::controller_id`"
            );
        }
    }
    mount_ids
}

/// The id shape `e` mints under a session whose instance tag costs `tag_cost` characters (decision 0270:
/// `vike-venues` fits it from the venue and the broker code's length).
/// How often: once per engine at assembly and once per engine appended to a running core; never on the fold.
fn order_client_id_shape_of<C: ExecutionClient>(
    e: &Engine<C>,
    tag_cost: usize,
) -> OrderClientIdShape {
    vike_venues::venue_order_client_id_budget::order_client_id_shape_for(
        e.venue,
        usize::from(e.broker_code_len),
        tag_cost,
    )
}

/// What the session's instance tag costs an id: its length plus the mark, `0` untagged.
/// How often: once per engine at assembly and once per engine appended to a running core; never on the fold.
fn tag_cost(order_client_id_gen: &OrderClientIdGenerator) -> usize {
    order_client_id_gen.origin().map_or(0, |tag| tag.len() + 1)
}

/// THE minting plan of `e` under `order_client_id_gen`'s session, built once per engine: at assembly
/// ([`assemble_core`]) and when an engine is appended (`account_change.rs`). Its inputs are the venue,
/// the broker code's length and the account code, all carried in `EngineSnapshot`, so a replay core
/// rebuilds the plan the live engine had. A v2 session whose tag the engine's budget has no room for
/// mints untagged there, and says so once (the plan's `tag: false`).
/// How often: once per engine at assembly and once per engine appended to a running core; never on the fold.
pub(in crate::runtime) fn order_client_id_plan_of<C: ExecutionClient>(
    e: &Engine<C>,
    order_client_id_gen: &OrderClientIdGenerator,
) -> OrderClientIdPlan {
    let shape = order_client_id_shape_of(e, tag_cost(order_client_id_gen));
    if order_client_id_gen.is_v2()
        && !shape.tag
        && let Some(tag) = order_client_id_gen.origin()
    {
        tracing::warn!(
            target: "vike_core::runtime::assemble",
            route_key = %e.route_key,
            origin = %tag,
            "order client ids on this account carry NO instance tag: its venue's id budget (with the \
             broker code) has no room for it, so another deployment's orders there are recognised as \
             before the tag existed"
        );
    }
    OrderClientIdPlan::new(shape, e.account_code)
}

/// [`assemble_core`]'s order client id generator, its per-engine plans (aligned with `engines`, primary first)
/// and whether it SWITCHED, plus its instance-origin startup line; run once per spawned core.
///
/// - A persisted session is resumed (`CoreConfig::order_client_id_session`); none is a FRESH v2 session, the
///   only place the configured origin is stamped (`CoreConfig::instance_origin`).
/// - **The one-time switch (decision 0270's D1):** a session the BOOT RESTORE resumed
///   (`CoreConfig::order_client_id_switch`, set by `RestoreReport::apply_to` alone) that is v1, or whose
///   sequence passed the roll point of these engines' shapes, is replaced by a fresh v2 session
///   (`true` in the answer): the caller writes a `Snapshot` before the first mint. A session a caller
///   handed in itself (a replay core, a test's fixed session) is resumed verbatim and mints the bytes
///   it always did, unless it is not of the generator's shape (no [`OrderIdSpace`]: a test's `sess1234`, a
///   hand-edited journal's): that one is switched wherever it comes from, as the core mints its arm and refusal ids
///   from its session's rows, numbers a session of no shape has not. The caller keeps it as a PAST session.
///
/// How often: once per core, at assembly; never on the fold.
fn resume_order_client_id_generator<C: ExecutionClient>(
    config: &CoreConfig,
    engines: &[&Engine<C>],
) -> (OrderClientIdGenerator, Vec<OrderClientIdPlan>, bool) {
    let mut order_client_id_gen = match &config.order_client_id_session {
        Some((session, seq)) => OrderClientIdGenerator::resume(session.clone(), *seq),
        None => OrderClientIdGenerator::new_v2(config.instance_origin.as_ref()),
    };
    let roll_point = order_client_id_roll_point(
        engines.iter().map(|e| order_client_id_shape_of(e, tag_cost(&order_client_id_gen))),
    );
    let switched = (config.order_client_id_switch || order_client_id_gen.space().is_none())
        && order_client_id_gen.due_to_roll(roll_point);
    if switched {
        let (old, seq) = order_client_id_gen.state();
        let why = match order_client_id_gen.space() {
            Some(space) if space.is_v2() => "past its roll point",
            Some(_) => "v1",
            None => "not of the generator's shape",
        };
        order_client_id_gen = OrderClientIdGenerator::new_v2(config.instance_origin.as_ref());
        tracing::info!(
            target: "vike_core::runtime::assemble",
            old_session = %old,
            old_seq = seq,
            session = %order_client_id_gen.state().0,
            "order client ids: the restored session is {why}, so this boot takes a fresh v2 session"
        );
    }
    // A replay core resuming a session the journal reserved ranges of skips them, as the live core did (empty elsewhere).
    if !config.order_client_id_reserved.is_empty() {
        let session = order_client_id_gen.state().0;
        for (_, from, to) in config.order_client_id_reserved.iter().filter(|(s, ..)| *s == session)
        {
            order_client_id_gen.reserve(*from, *to);
        }
    }
    let plans = engines.iter().map(|e| order_client_id_plan_of(e, &order_client_id_gen)).collect();
    // Say so when the ids this core is about to mint do NOT carry the origin the operator
    // configured. Silence here is the failure mode that matters: an operator who set
    // `instance_origin` to make a second deployment recognisable would otherwise believe the
    // claim is on the wire while a resumed session keeps minting untagged (or previously-tagged)
    // ids for as long as the journal survives.
    {
        let minting = order_client_id_gen.origin();
        let configured = config.instance_origin.as_ref().map(|o| o.as_str());
        if minting != configured {
            tracing::warn!(
                target: "vike_core::runtime::assemble",
                minting = ?minting,
                configured = ?configured,
                "order client ids carry a DIFFERENT instance origin than the configured one — a \
                 restart resumes its persisted order client id session verbatim, so the configured tag \
                 reaches the wire on the next FRESH session (see docs/ops/double-live-instances.md)"
            );
        } else if let Some(tag) = minting {
            // The POSITIVE line, and it is not decoration: `vike-trader config show` reports what was
            // CONFIGURED, and the two can differ for a whole journal's lifetime (the warn above).
            // This is the only place an operator can read what is actually going on the wire.
            tracing::info!(
                target: "vike_core::runtime::assemble",
                origin = %tag,
                "order client ids carry this instance's origin claim — another deployment's \
                 orders on this venue account will be recognised, never folded"
            );
        }
    }
    (order_client_id_gen, plans, switched)
}

/// [`assemble_core`]'s PAST order client id sessions NOT of the generator's shape, each numbered once in the core's one
/// table `sessions` (`OrderSessionsRender::session_off_shape`) with its last sequence
/// (`CoreCold::past_sessions_off_shape`): their ids are FOREIGN keys, which the table tells ours by key
/// (`OrderSessionsRender::minted_by_off_shape`). Each is said once here, a WARN (none in production: every session a
/// node mints is of that shape; an older vike.db row may not be, and so is a current one switched from just above).
/// How often: once per core, at assembly; never on the fold.
fn sessions_off_shape(
    sessions: &dyn vike_model::orders::client_id::OrderSessionsRender,
    past: &[(String, u64)],
) -> Vec<(u32, u64)> {
    let off_shape = past.iter().filter(|(session, _)| OrderIdSpace::of(session).is_none());
    off_shape
        .map(|(session, last)| {
            tracing::warn!(
                target: "vike_core::runtime::assemble",
                session,
                "an order client id session not of the generator's shape: its ids are told ours by their text"
            );
            (sessions.session_off_shape(session), *last)
        })
        .collect()
}

/// [`assemble_core`]'s conditional-book re-seed from the restored Snapshot capture, run once per
/// spawned core. Also hands back the `RestoreArmRoute` of every arm it seeded, for
/// `CoreThread::restore_arm_routes` once the core exists. `on_ticks` is the profile's knob
/// ([`restore_conditional_books_into`]).
/// How often: once per core, at assembly; never on the fold.
fn restore_conditional_books(
    conditionals: &mut Vec<vike_journal::JournalSnapshotOrderEmulationArm>,
    crossed: &mut Vec<(
        vike_model::orders::client_id::OrderIdKey,
        crate::emulator::OrderEmulationFire,
    )>,
    sessions: &dyn vike_model::orders::client_id::OrderSessionsRender,
    on_ticks: bool,
) -> (crate::emulator::ConditionalBooks, Vec<RestoreArmRoute>) {
    // Seed the conditional books from the restored Snapshot
    // capture, ONCE, here — [`CoreConfig::order_emulation_arms`]'s doc has the contract. Entry order is
    // fire order (the Snapshot captured the books' insertion order), so `entry().or_default()` +
    // per-book insert reproduces both the books map's and each book's insertion order exactly.
    // Empty (default) leaves the map empty. Malformed or
    // duplicate entries fail OPEN and LOUD (skip + warn), never a panic at assembly: a restore
    // must not refuse to start over one bad arm, and losing that arm silently would be worse.
    let mut conditional_books = crate::emulator::ConditionalBooks::default();
    let routes = restore_conditional_books_into(
        &mut conditional_books,
        conditionals,
        crossed,
        sessions,
        on_ticks,
    );
    (conditional_books, routes)
}

/// [`restore_conditional_books`] into books that may already hold arms: the late join of an account the boot held the
/// arms of (`late_join.rs`) re-arms them into the running core's books by the same steps. Each arm's id is parsed into
/// its key once, here, under the core's one session table `sessions`. Each arm a tick lane judges (`on_ticks`, the
/// profile's knob, or a core-held stop) comes back as a tick judged it (`ConditionalArms::mark_restored`), so the bar
/// open across the restart or the join does not judge it again; a paper engine's arm is marked once its engine is
/// known (`CoreThread::restore_arm_routes`).
///
/// An arm the restore walk found CROSSED (`crossed`, `CoreConfig::restored_crossed_arms`, R28–R30) takes its fire into
/// its book with it, for the book's first live price to fire (`ConditionalArms::cross`), a closed bar included: the
/// mark above holds back only the arm's own judging, never its crossing (`ConditionalArms::take_crossed`). The fire of
/// an arm not seated here stays in `crossed`: one the boot holds for a late-joining account is seated at its join.
/// How often: once per core at assembly and once per account that joins late; never on the fold.
pub(in crate::runtime) fn restore_conditional_books_into(
    conditional_books: &mut crate::emulator::ConditionalBooks,
    conditionals: &mut Vec<vike_journal::JournalSnapshotOrderEmulationArm>,
    crossed: &mut Vec<(
        vike_model::orders::client_id::OrderIdKey,
        crate::emulator::OrderEmulationFire,
    )>,
    sessions: &dyn vike_model::orders::client_id::OrderSessionsRender,
    on_ticks: bool,
) -> Vec<RestoreArmRoute> {
    let mut routes: Vec<RestoreArmRoute> = Vec::new();
    for c in conditionals.drain(..) {
        // Its mount reaches the core as `CoreConfig::conditional_owners`, folded from the same rows.
        let vike_journal::JournalSnapshotOrderEmulationArm {
            arm_id,
            terms,
            route_key,
            mount_id: _,
        } = c;
        // Any of the book's five kinds (a stop-limit, an if-touched and a trailing-limit arm come back
        // as themselves, and fire a limit); terms its kind's law cannot judge are skipped, loudly.
        let Some(armed) = crate::emulator::OrderEmulationArm::from_record(&terms) else {
            tracing::warn!(
                target: "vike_core::core",
                arm_id = %sessions.display(arm_id),
                "restore: conditional with neither price nor trail+extreme (or without a term its kind \
                 reads) — skipped"
            );
            continue;
        };
        // The record holds the book's key typed: a word no venue of this build holds refused its record at the read.
        let reduce_only = terms.reduce_only;
        let book_venue = terms.venue;
        let book = conditional_books
            .entry(vike_model::InstrumentKey { venue: book_venue, symbol: terms.symbol })
            .or_default();
        // the record's key, read into the core's table: nothing parsed
        let arm = arm_id;
        if !book.add(arm, armed) {
            tracing::warn!(
                target: "vike_core::core",
                arm_id = %sessions.display(arm),
                "restore: duplicate conditional arm id — skipped (first entry kept)"
            );
            continue;
        }
        if on_ticks || reduce_only {
            book.mark_restored(arm);
        }
        if let Some(at) = crossed.iter().position(|(id, _)| *id == arm) {
            let (_, mut fire) = crossed.swap_remove(at);
            fire.arm = arm;
            book.cross(fire);
        }
        routes.push(RestoreArmRoute {
            arm,
            venue: book_venue,
            route_key,
            reduce_only,
            order_client_id: terms.order_client_id,
        });
    }
    routes
}

#[cfg(test)]
#[path = "../tests/order_client_id_session.rs"]
mod order_client_id_session_tests;
