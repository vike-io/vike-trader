//! COLD: the risk sweeps (the margin call, the equity-drawdown latch, the per-mount budget latch and the clock that
//! runs all three between bars), the latch's gathers, a mount's valuation and its ledger rows' routes. A usual
//! backtest runs none of it: each sweep waits behind its own switch (`CoreConfig::margin_call`,
//! `CoreConfig::max_drawdown`, `RARE_MOUNT_BUDGET`) and the valuation runs per publish of a live core. The one
//! function a fill pays is `crates/vike-core/src/runtime/hot/risk.rs`'s `mount_row_account_key`. The clock's stages
//! (`RiskClockStage`, a key of the core's state) and a price-only feed's tier (`feed_tier`) are here too: the role
//! has no root page.
//!
//! **`CoreThread::report_currency_groups`** says at WARN (target `vike_core::core`), at assembly and when a hot add creates a new group,
//! that the node's engines are in MORE THAN ONE currency and which; it is silent for one, and it is the only such line.

use super::*;

use crate::runtime::late_join::HeldCurve;
use crate::runtime::notes::risk_notes::NoteCoreRisk;
use vike_risk::basis::{CurvePrice, PriceBasis, PriceOnlySkip, RiskPass};
use vike_risk::drawdown::{LatchEvent, Member, WalletFacts};

/// A stage of the risk clock ([`CoreThread::sweep_risk_clock`]), each under its own guard
/// ([`CoreThread::clock_stage`]); its word is read only by the log line its panic writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RiskClockStage {
    MarginCall,
    DrawdownLatch,
    MountBudgets,
    DeliveryWindow,
    AccountRulePeaks,
}

impl RiskClockStage {
    /// The stage's word, for its log line.
    ///
    /// How often: once per first panic of a `(stage, engine)` (the log line [`CoreThread::clock_stage`] writes);
    /// never per bar, quote, order or fill.
    pub(crate) fn word(self) -> &'static str {
        match self {
            RiskClockStage::MarginCall => "margin call",
            RiskClockStage::DrawdownLatch => "drawdown latch",
            RiskClockStage::MountBudgets => "mount budgets",
            RiskClockStage::DeliveryWindow => "delivery window",
            RiskClockStage::AccountRulePeaks => "account rule peaks",
        }
    }
}

/// The tier `venue`'s price-only feed dials ([`PriceOnlyConfig::price_source`]), `None` without one: what
/// `vike_risk::basis::network_differs` compares a book's tier with, for an engine ([`CoreThread::off_network`]) and a
/// held book (`late_join.rs`'s `judge_held_networks`) alike.
///
/// How often: once per engine each time the latch's members are gathered or a risk sweep judges it
/// ([`CoreThread::off_network`]), and once per held book at assembly and per price-source change; never per bar.
pub(crate) fn feed_tier(
    price_only: Option<&PriceOnlyConfig>,
    venue: vike_model::Venue,
) -> Option<vike_model::AccountTier> {
    price_only.and_then(|po| po.price_source.get(&venue).copied())
}

/// One open row of a mount's ledger ([`CoreThread::mount_open_rows`]): `(instrument, account, signed size)`, the
/// instrument the row's typed key (the mount's own `CoreCold::mount_vs`, a leg's `MountAttributionRow::key`), the
/// account `Some` only for a row of another account of the venue (decision 0293).
pub(crate) type MountOpenRow =
    (vike_model::InstrumentKey, Option<vike_model::accounts::account_keys::AccountLabel>, f64);

/// What [`CoreThread::reoffer_mount_flatten`] did for a latched mount, and [`CoreThread::unmount_close_offer`] for
/// one closing for its unmount. The latch's sweeps ignore it; the operator's un-latch ([`CoreThread::unlatch_mount`])
/// says it in the refusal of a mount that still holds a position, and a closing mount's step reads it
/// (`mount_runtime.rs`'s `unmount_close_step`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Reoffer {
    /// The mount is flat: nothing to offer.
    Flat,
    /// Not offered now: the mount's engine is halted (the gate refuses even a close there) or its trade link is
    /// down (the close would be rejected at once). It goes out at a sweep after the operator's `resume`.
    Waits,
    /// Not offered again: a live reduce-only close already covers the position (the first flatten, the margin
    /// call's, an operator's), and one is never stacked on another.
    InFlight,
    /// A reduce-only market close of this quantity was sent.
    Sent(f64),
    /// A CLOSING mount's alone ([`CoreThread::unmount_close_offer`]; the latch's walk never answers it): nothing of
    /// its close is in flight and the account's book shows nothing to reduce, so nothing is sent.
    Stalled,
}

impl Reoffer {
    /// Two rows' answers as one, the row that did most: one sent (their quantities added), else one waiting, else a
    /// close in flight, else a stall, else flat.
    ///
    /// How often: once per open row of a mount offered its close (a latched mount's re-offer, a closing mount's step).
    fn and(self, row: Reoffer) -> Reoffer {
        match (self, row) {
            (Reoffer::Sent(a), Reoffer::Sent(b)) => Reoffer::Sent(a + b),
            (Reoffer::Sent(q), _) | (_, Reoffer::Sent(q)) => Reoffer::Sent(q),
            (Reoffer::Waits, _) | (_, Reoffer::Waits) => Reoffer::Waits,
            (Reoffer::InFlight, _) | (_, Reoffer::InFlight) => Reoffer::InFlight,
            (Reoffer::Stalled, _) | (_, Reoffer::Stalled) => Reoffer::Stalled,
            (Reoffer::Flat, Reoffer::Flat) => Reoffer::Flat,
        }
    }
}

/// Whether `e` states the `paper` tier (`Engine::stated_tier`): the engines that start on the one paper balance
/// (`vike_tradehub_core::engine_seed` reads the same statement), and the only ones a group of real engines leaves out of
/// its drawdown curve (`CoreThread::counts_in_curve`). The `Paper` SEED of an engine nobody told is no statement.
///
/// How often: once per engine each time the drawdown latch's members are gathered or a seed's place in the curve is
/// asked (a latch pass, an account change).
fn states_paper<C: vike_execution::ExecutionClient>(e: &vike_execution::Engine<C>) -> bool {
    e.stated_tier() == Some(vike_model::AccountTier::Paper)
}

/// The risk clock's age-bounded price cfg: every rung of `base` capped at `max_age` (a rung past the bound is
/// no price), no stale fallback, and the last-known walk on RECENCY, so the age a skip line names is the age of
/// the NEWEST price the board holds for the position, which is the price [`CoreThread::last_known_config`] values a
/// stale engine at. A held order's price condition reads through it too (`held_release.rs`'s `release_price`).
///
/// How often: once per engine a risk sweep prices by the age bound, and once per read of a held order's price condition
/// (`held_release.rs`'s `release_price`).
pub(crate) fn bounded_config(
    base: PriceBoardConfig,
    max_age: std::time::Duration,
) -> PriceBoardConfig {
    let ms = i64::try_from(max_age.as_millis()).unwrap_or(i64::MAX);
    let cap = |own: Option<i64>| Some(own.map_or(ms, |o| o.min(ms)));
    PriceBoardConfig {
        mark_max_age_ms: cap(base.mark_max_age_ms),
        quote_max_age_ms: cap(base.quote_max_age_ms),
        trade_max_age_ms: cap(base.trade_max_age_ms),
        bar_max_age_ms: cap(base.bar_max_age_ms),
        stale_fallback: false,
        last_known_by_recency: true,
        ..base
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// How the margin call and the drawdown latch may price engine `engine_index` (decision 0038's neighbour: never
    /// act on a number nobody can vouch for). The age bound judges an engine of a venue in
    /// [`CoreConfig::price_only`] on either pass, and EVERY live engine on the clock pass
    /// ([`RiskPass::Clock`]: no closed bar vouches for a mark there, a mounted engine's included). A STOPPED
    /// engine is exempt, of a mounted venue or a price-only one (its board never moves again, so the bound
    /// would read it stale for ever; it is `Mounted`, valued at its last known price, and never
    /// said), except that a stopped engine on another network than its feed stays out ([`PriceOnlySkip::Network`]).
    /// Every other case that is not judged is [`PriceBasis::Mounted`] too (so a mounted venue's closed-bar
    /// sweep is byte-identical to before). For an engine the bound judges:
    ///
    /// * [`PriceBasis::Skip`] when it trades a real network (`tier != Paper`) other than the one its feed
    ///   dials ([`PriceOnlyConfig::price_source`]: the mainnet-vs-testnet basis is phantom PnL that, with
    ///   leverage, can trip the account-wide drawdown latch), or when an open position's price is older than
    ///   [`PriceOnlyConfig::max_price_age`] (a dead pump with the position still marked: a frozen number).
    ///   The two skips mean different things to the callers: the margin call and the mount budgets skip the
    ///   engine on either, while the DRAWDOWN LATCH leaves it out of the curve for the network alone and
    ///   values a merely STALE one at its last known price ([`Self::gather_curve_members`]);
    /// * otherwise `Bounded`, so an engine whose freshest rung is fine is not priced off an older rung that the
    ///   permissive default `price_config` would still pick: the caller prices it by [`bounded_config`]
    ///   ([`Self::bounded_price_config`]).
    ///
    /// The rule is `vike_risk::basis`'s (`exempt`, `network_differs`, `SkipEpisodes::observe`); this gathers its
    /// inputs and says its verdict.
    ///
    /// A skip is said ONCE per episode ([`CoreCold::skip_episodes`]), not at every 30 s sweep, and
    /// said again if the reason changes or the engine recovers and fails later; an episode ends only after the
    /// engine has stayed fresh for `RECOVERY_SWEEPS` intervals (`vike_risk::basis`), so a feed that gaps at the age
    /// bound is one episode; a stale one is also a WARN
    /// naming the engine, the age of its oldest marked price and, only when a latch is configured, what the
    /// latch does with it. Cold: per sweep.
    ///
    /// How often: once per engine a risk sweep judges: the margin call, the latch's gather, a mount budget on the clock
    /// pass.
    pub(crate) fn price_only_basis(&mut self, engine_index: usize, pass: RiskPass) -> PriceBasis {
        let Some(po) = self.hot.config.price_only.as_ref() else { return PriceBasis::Mounted };
        let engine = self.engine(engine_index);
        let price_only = po.venues.contains(&engine.venue);
        let retired = self.is_retired(engine_index);
        if vike_risk::basis::exempt(price_only, pass, retired) {
            return PriceBasis::Mounted;
        }
        let config = bounded_config(self.hot.config.price_config, po.max_price_age);
        let other_network = self.off_network(engine_index);
        // A STOPPED engine (decision 0169) is not a dead pump: its board never moves again, so it reads stale for
        // ever, and it keeps its position (the operator's to close). It is valued at its last known price by
        // everything that still asks (the latch: a loss is never forgiven by stopping the account), without a
        // skip line (`SkipEpisodes::observe` answers it `Mounted`, so its marks are not read). A stopped engine of
        // another network than its feed is still out of the curve.
        let stale = if other_network || retired { Vec::new() } else { engine.stale_marks(&config) };
        // The episode and its HOLD-DOWN are `vike_risk::basis::SkipEpisodes`' (a feed that gaps at the age bound is
        // one episode, counted on the engine's own clock): only the SAYING waits, a fresh engine is priced at once.
        let now = engine.now_ms;
        let (basis, say) = self.cold.skip_episodes.observe(
            engine_index,
            retired,
            other_network,
            !stale.is_empty(),
            now,
            self.cold.price_only_tick_ms,
        );
        if let (PriceBasis::Skip(reason), true) = (basis, say) {
            let (venue, route) =
                (self.engine(engine_index).venue, self.engine(engine_index).route_key);
            let note = if reason == PriceOnlySkip::Network {
                NoteCoreRisk::SkipNetwork { venue, route }
            } else {
                // THE LATCH DOES NOT SKIP A STALE ENGINE (owner ruling 2026-10-25): a quiet pump must not
                // blind the node-wide latch (an FX weekend, a dead pump in an open market), so the latch
                // values the engine at the last price it had, and this line, said ONCE per episode, is the
                // loud half: which engine, how old the price is, and what the latch does with it. The
                // MARGIN CALL still skips it: it must not liquidate on a stale price.
                let oldest = stale.iter().max_by_key(|m| m.age_ms);
                let (symbol, age_s) = oldest
                    .map_or((vike_marketdata::Symbol::EMPTY, 0), |m| (m.symbol, m.age_ms / 1000));
                let what = if price_only {
                    "the margin call does not act on it"
                } else {
                    "the clock's margin call and mount budget do not act on it"
                };
                // The latch is only claimed when one is configured (`max_drawdown`): the ring line and the WARN
                // are built from the same fact, so neither tells an operator a loss limit is running when none is.
                let latch_on = self.hot.config.max_drawdown.is_some();
                let warn_latch = if latch_on {
                    "the drawdown latch values it at its last known price, "
                } else {
                    ""
                };
                tracing::warn!(
                    target: "vike_core::risk_clock",
                    %venue,
                    %route,
                    %symbol,
                    age_s,
                    "the {venue} engine {route} holds a position whose price ({symbol}) is {age_s} s old: \
                     {warn_latch}{what}"
                );
                // Who skips it and whether the latch values it ARE the id (`risk_notes.rs`).
                match (price_only, latch_on) {
                    (true, false) => NoteCoreRisk::SkipStale { venue, route, symbol, age_s },
                    (true, true) => NoteCoreRisk::SkipStaleLatch { venue, route, symbol, age_s },
                    (false, false) => {
                        NoteCoreRisk::SkipStaleMounted { venue, route, symbol, age_s }
                    }
                    (false, true) => {
                        NoteCoreRisk::SkipStaleMountedLatch { venue, route, symbol, age_s }
                    }
                }
            };
            self.say_risk(note);
            self.hot.dirty = true;
        }
        basis
    }

    /// **The CLOCK pass of the margin call and the drawdown latch: EVERY live engine, whatever the interval
    /// of the bars its mount (if any) listens to** (owner ruling 2026-10-25: a mount on 4-hour bars is not
    /// looked at once per 4 hours). [`TimerKind::RiskClockSweep`] calls this at the drain-loop boundary, on
    /// [`PriceOnlyConfig::sweep_interval`]; the closed-bar pass ([`Self::moment_account_checks`]) keeps running
    /// beside it, and an engine with no mount (a price-only venue) has no other.
    ///
    /// The marks it reads are the ones the feeds put on each engine's board (`mirror_venue_price`, the quote
    /// and trade lanes), priced by [`Self::price_only_basis`] on [`RiskPass::Clock`]: every rung capped at
    /// [`PriceOnlyConfig::max_price_age`] with no stale fallback, an engine with a position past that bound
    /// SKIPPED (said once per episode) and an engine on another network than its feed kept out of both
    /// sweeps. `config.price_config` itself is the permissive default and would accept a quote of any age,
    /// which is why the clock does not use it, except for the drawdown latch's view of a STALE engine of any
    /// kind (its last known price, as a bar always used for a mounted one: see [`Self::gather_curve_members`]). A STOPPED engine is skipped by the
    /// margin call ([`Self::sweep_margin_call_engine`]). The per-mount budget latch rides the clock too
    /// ([`Self::sweep_mount_budgets_in`]: fire-once, same staleness rule), and so does the delivery-window cancel of
    /// our resting opening orders on a dated contract ([`Self::sweep_delivery_window`]), and the summary lines of the
    /// strategies' repeated gate denials ([`Self::flush_denial_logs`]). Cold, once per interval, never
    /// the fold; the liquidation it can release is journaled write-ahead by
    /// [`Self::sweep_margin_call_engine`], so replay re-applies it rather than re-deciding. A margin-call
    /// WARNING that holds is said once per episode here (a closed bar repeats it per bar).
    /// The drawdown latch is idempotent (it only ever raises the state, and only from `Active`), so the
    /// two passes cannot both trip it; the margin call's own guard against both releasing is in
    /// [`Self::sweep_margin_call_engine`].
    ///
    /// How often: once per risk-clock timer (`TimerKind::RiskClockSweep`, every `PriceOnlyConfig::sweep_interval`);
    /// never per bar, quote, order or fill.
    pub(crate) fn sweep_risk_clock(&mut self, now: i64) {
        // ⚠ EACH STAGE under its own guard ([`Self::clock_stage`]): the walk goes from the highest engine down,
        // and one panic (a client that dies on engine k, a journal append that fails there) must not stop the
        // margin call of the engines below it, the primary's included, nor the latch and the budgets after.
        self.hold_coin_seeds();
        if let Some(config) = self.hot.config.margin_call {
            for engine_index in (0..=self.hot.extra_engines.len()).rev() {
                self.clock_stage(RiskClockStage::MarginCall, Some(engine_index), |c| {
                    c.sweep_margin_call_engine(engine_index, &config, now, RiskPass::Clock);
                });
            }
        }
        if let Some(threshold) = self.hot.config.max_drawdown {
            self.clock_stage(RiskClockStage::DrawdownLatch, None, |c| {
                c.sweep_drawdown_latch_in(threshold, RiskPass::Clock);
            });
        }
        if self.rare & RARE_MOUNT_BUDGET != 0 {
            self.clock_stage(RiskClockStage::MountBudgets, None, |c| {
                c.sweep_mount_budgets_in(now, RiskPass::Clock);
            });
        }
        // Our resting OPENING orders on a dated contract whose delivery window has begun (`delivery_window.rs`).
        self.clock_stage(RiskClockStage::DeliveryWindow, None, |c| c.sweep_delivery_window(now));
        // The account rules' drawdown cut: each mount's profit-and-loss peak, seen on the clock too, so a peak between
        // two opening orders counts (`cold/broker_drain.rs`'s `note_mount_pnl_peaks`). One read without it.
        if self.hot.config.account_rules.is_some_and(|r| r.drawdown_size_cut.is_some()) {
            self.clock_stage(RiskClockStage::AccountRulePeaks, None, |c| c.note_mount_pnl_peaks());
        }
        // The counts of the strategies' repeated gate denials whose window ended (`denial_streaks.rs`).
        self.flush_denial_logs(now);
    }

    /// Phase B margin-call sweep (LEAN DefaultMarginCallModel over the live Account), the CLOSED-BAR pass.
    /// Warning lands in the recent-events ring; liquidation intents become reduce-only
    /// MARKET orders submitted through the ONE live path (mint → RiskGate → client) — a
    /// margin call can never bypass the gate (a veto surfaces as OrderDenied, LEAN's
    /// user-hook analog).
    ///
    /// How often: once per moment's account checks (`moment_account_checks`), only on a core with
    /// `CoreConfig::margin_call`.
    pub(crate) fn sweep_margin_call(&mut self, config: &vike_model::MarginCallConfig, now: i64) {
        // full LEAN model PER ENGINE — each account is checked at its own seed and its
        // liquidations submit through THAT engine, named by INDEX (`EngineRoute::Engine`) rather
        // than by the position's venue string, which two accounts of one exchange share.
        for engine_index in (1..=self.hot.extra_engines.len()).rev() {
            self.sweep_margin_call_engine(engine_index, config, now, RiskPass::Bar);
        }
        self.sweep_margin_call_engine(0, config, now, RiskPass::Bar);
    }

    /// One engine's margin call, on either pass. `#[inline(never)]`: cold, and two passes call it, so it
    /// must not be folded into the strategy drive that `dispatch` reaches.
    ///
    /// How often: once per engine of a margin-call pass (a moment's account checks, the risk clock), only on a core
    /// with `CoreConfig::margin_call`.
    #[inline(never)]
    fn sweep_margin_call_engine(
        &mut self,
        engine_index: usize,
        config: &vike_model::MarginCallConfig,
        now: i64,
        pass: RiskPass,
    ) {
        // A STOPPED account (decision 0169) has a detaching client: a liquidation sent to it could only
        // be refused. Its open position is the operator's to close, and was said when it stopped.
        if self.is_retired(engine_index) {
            return;
        }
        // **ONE RELEASE PER ENGINE PER CLOCK INTERVAL, whichever pass releases it.** A close released at T has
        // not folded back (the position, the equity) when the other pass looks at T + a few seconds, and it
        // would read the same breach and release a second close of the same size. So an engine that
        // released one is quiet until a whole interval has passed ([`CoreCold::margin_call_quiet_until`]).
        // Past the window a close still unfilled is NETTED from the next one ([`CoreThread::net_intents`], in
        // the `Liquidate` arm below), which is what actually bounds the closes: this window is the cheap
        // first guard and no longer the only one. The clock is the engine's own `now_ms` as the message or the timer
        // stamped it, read BEFORE the release moves it (`lower_submit` stamps the sweep's `now`, a bar's
        // timestamp on the bar pass). Without a clock (`price_only_tick_ms` 0) nothing is recorded, so a
        // core with no `price_only` is byte-identical.
        let wall = self.engine(engine_index).now_ms;
        if self.cold.margin_call_quiet_until.get(&engine_index).is_some_and(|&until| wall < until) {
            return;
        }
        // One-price law: resolver-priced equity (the SAME `config.price_config` source the
        // snapshot/sampler read), so the liquidation decision acts on the number the operator
        // sees — never a stale/absent `Account.marks` scalar. The margin-used side of the
        // comparison is priced through the SAME resolver (`check_margin_call_priced` with the
        // engine's board), closing the #518 asymmetry where maintenance folded off stale
        // `Account.marks` while equity read fresh quotes — numerator and denominator of the
        // breach test now share one price basis.
        //
        // ⚠ **`resolved_equity`, NOT `sizing_equity`, and this line must never be "aligned" with
        // the gate's.** `vike_config::Policy::sizing_equity_max` caps the equity the SPENDING lanes
        // see, which is conservative there and destructive here: this sweep reads equity as the
        // COLLATERAL backing open positions, so a capped figure would make a healthy account look
        // under-margined and LIQUIDATE it. A liquidation decision judges the account as it really
        // is. `vike_execution::Engine::sizing_equity`'s doc is the authority for the split and
        // names which consumer sits on which side.
        // ⚠ An engine the age bound judges (a price-only one; every one on the clock pass) is priced by
        // `price_only_basis` (bounded age) or not at all; a mounted one on the bar pass keeps
        // `config.price_config` exactly.
        let pcfg = match self.price_only_basis(engine_index, pass) {
            PriceBasis::Mounted => self.hot.config.price_config,
            PriceBasis::Bounded => self.bounded_price_config(),
            PriceBasis::Skip(_) => return,
        };
        let engine = self.engine(engine_index);
        // The restart window (decision 0246) on a venue whose pass states a coin's rate: until the start's first pass
        // lands, a coin no pass has stated backs the cross pool whole, as before the rates (the owner's word of
        // 2026-12-28). A venue that states none has nothing to wait for: its coin stays out. One bit test outside a
        // window.
        let unstated_whole = self.rare & RARE_FIRST_PASS_OWED != 0
            && self.first_pass_owed(engine_index)
            && vike_venues::collateral_rate_stated_by_venue(engine.venue);
        let equity = engine.resolved_equity(self.seed_of(engine_index), &pcfg);
        let verdict = vike_execution::check_margin_call_priced(
            &engine.account,
            equity,
            config,
            unstated_whole,
            |(key, _side), p| engine.resolved_position_price(*key, p.size, &pcfg),
        );
        match verdict {
            vike_risk::margin_call::MarginCall::Healthy => {
                self.cold.margin_warning_held.remove(&engine_index);
            }
            vike_risk::margin_call::MarginCall::Warning { margin_used, margin_remaining } => {
                // A closed bar says a holding band at every bar, as it always did. The CLOCK says it
                // once per EPISODE (until a sweep finds the engine out of the band): the recent ring is
                // shared with fills and rejects, and a band that holds for an hour would put 120 lines
                // of one warning into it.
                let first = self.cold.margin_warning_held.insert(engine_index);
                if pass == RiskPass::Bar || first {
                    self.say_risk(NoteCoreRisk::MarginCallWarning {
                        used: margin_used,
                        remaining: margin_remaining,
                    });
                    self.hot.dirty = true;
                }
            }
            vike_risk::margin_call::MarginCall::Liquidate(intents) => {
                // ⚠ **NET THE CLOSES ALREADY IN FLIGHT** (third review, 1). The quiet window below only
                // guards against this engine's OWN last release; a close it did not send (a manual Flatten,
                // a MarketExit, a stuck pre-ack close) arms none, and a close of its own still unfilled after
                // one interval was sent AGAIN. The gate nets in-flight reduce-only orders only against a FLAT
                // book, and ig, fxcm, ibkr, ctrader and alpaca put no reduce-only flag on the wire (oanda
                // says `positionFill: REDUCE_ONLY` since 2026-11-09), so a second full-size sell flips the
                // position. Each intent now asks for what is STILL
                // missing: its quantity less the market closes out on that symbol and side; the CLAMPED
                // quantity is what is journaled write-ahead and sent, and an intent with nothing left is
                // dropped. Need-based, so a close that stays unfilled for an hour is not stacked on.
                let asked = intents.len();
                let intents = self.net_intents(engine_index, intents);
                if intents.is_empty() {
                    // The breach stands and every close it asks for is already out: nothing to add, no quiet
                    // window to arm (the closes in flight ARE the guard). Said once per episode on the clock
                    // (the warning's own marker: an episode ends at the first sweep that finds the engine
                    // out of the breach), at every closed bar on the bar pass.
                    if pass == RiskPass::Bar || self.cold.margin_warning_held.insert(engine_index) {
                        self.say_risk(NoteCoreRisk::MarginCallCovered { in_flight: asked });
                        self.hot.dirty = true;
                    }
                    return;
                }
                self.cold.margin_warning_held.remove(&engine_index);
                self.say_risk(NoteCoreRisk::MarginCallLiquidating { positions: intents.len() });
                for it in intents {
                    let req = OrderRequest {
                        order_client_id: OrderIdKey::EMPTY,
                        venue: it.venue,
                        symbol: it.symbol,
                        side: it.side,
                        qty: it.qty,
                        order_type: vike_model::OrderType::Market,
                        reduce_only: true,
                        timestamp: now,
                        ..Default::default()
                    };
                    // WRITE-AHEAD (emulator PR-4): journal the released reduce-only MARKET BEFORE
                    // the send (`send_close`), exactly as `submit_fired` journals a conditional FIRE. The
                    // sweep is a runtime reaction to the account's marks + equity on a CLOSED BAR or
                    // the CLOCK — neither is journaled — so without this record a replay could not
                    // reproduce the liquidation and the determinism fence caught it as a
                    // `HashMismatch`. The record carries the request with its order client id still EMPTY (the
                    // mint happens inside the send's `lower_submit`, which then writes its own `MintedSubmit`);
                    // replay re-applies it as `Command::Order(Submit(req))` through the SAME
                    // one-write path and re-mints the identical order client id, never re-evaluating the breach.
                    // Off-fold (per closed bar or per clock interval, never the p99 per-message
                    // path) and gated on journaling being on, so the no-journal path stays
                    // byte-identical.
                    // §9 item 12: the RESOLVED route key of the BREACHING engine — this
                    // liquidation closes THAT book, and `req.venue` names an exchange rather than
                    // an account. Resolved BEFORE the journal borrow (the `&self` engine read and
                    // the `&mut self.journal` append cannot overlap), and `None` on every
                    // single-account box, so its journal bytes do not move.
                    let rk = self.journal_route_key(engine_index, req.venue);
                    if let Some(j) = self.cold.journal.get_mut() {
                        // `mount_id: None` — this is the ACCOUNT-wide sweep. It liquidates a
                        // POSITION, not a strategy's book, so no mount owns the released order and
                        // its fill belongs in the unattributed residual row. (The per-mount budget
                        // latch is the `Some` case; see `latch_mount`.)
                        j.append_margin_call_liquidate(now, &req, None, rk)
                            .expect("journal append");
                        self.cold.journaled_since_snap += 1;
                    }
                    // ⚠ `EngineRoute::Engine(engine_index)` — THE BREACHING ENGINE, not the venue's default
                    // account. The sweep above is per-ENGINE and the intents come out of THIS
                    // engine's account, while a release routed by the payload's venue string
                    // resolves the venue's DEFAULT engine. With two accounts of one exchange that
                    // sends a reduce-only close of account B's position to account A: on a flat A it
                    // is refused and B is never liquidated (a protection that silently does
                    // nothing), and on the spread configuration this file's sibling tests describe
                    // (long on A, short on B) it acts on the wrong book entirely.
                    // What rests that would open the opposite side once this fills goes first, if it can go (D6).
                    let route = (EngineRoute::Engine(engine_index), None);
                    let (_, numbers) = self.send_close(
                        engine_index,
                        req,
                        route,
                        OrderCancelIntent::Unspecified,
                        now,
                    );
                    // The close LIQUIDATES what the mounts hold: their closed trades and shares book its fills
                    // (`closed_trades.rs`'s "What is booked"), by its number.
                    self.note_forced_closes(numbers);
                }
                if self.cold.price_only_tick_ms > 0 {
                    // Nine tenths of an interval, not a whole one: the clock is phase-locked to its schedule
                    // (`CoreThread::rearm_periodic`), so two sweeps are one interval apart PLUS the difference
                    // of their lateness, which can be negative. A whole-interval window would let a sweep that
                    // runs a few milliseconds early skip the engine's retry for a second interval.
                    let window = self.cold.price_only_tick_ms - self.cold.price_only_tick_ms / 10;
                    self.cold
                        .margin_call_quiet_until
                        .insert(engine_index, wall.saturating_add(window));
                }
                self.hot.dirty = true;
            }
        }
    }

    /// Drawdown latch (audit exec#4): fold a high-water-mark of **the daemon's own equity curve**
    /// across ALL engines on the per-CLOSED-bar sweep (marks fresh here — the SAME cadence and
    /// resolver as [`Self::sweep_margin_call`], never the event fold). When the drop from the HWM
    /// exceeds `threshold`, LATCH into liquidate-only by setting every engine's
    /// `trading_state = Reducing` (the existing RiskGate then denies risk-increasing orders and
    /// permits only reduce-only — the same enforcement the manual
    /// `Command::SetTradingState(Reducing)` arms). A warning naming the HWM, the current curve and
    /// the drawdown % is pushed to the recent-events ring (the margin-call watchdog's channel).
    /// This mints NO orders and adds NO new Event/Command variant.
    ///
    /// # The curve is `capital base + own PnL`, and neither half is an account balance level
    ///
    /// ```text
    /// curve = Σ_engines seed_of(e)                     (frozen: config, never observed)
    ///       + Σ_engines Engine::resolved_own_pnl(e)   (realized − commissions + funding + unrealized)
    /// ```
    ///
    /// ⚠ **It used to be `Σ Engine::resolved_equity`, and that is a live-risk defect on
    /// any engine whose `Account` has flipped to `BalanceMode::Authoritative`.** That block's
    /// equity is `venue wallet + unrealized`, and the wallet is the venue's number for the WHOLE
    /// ACCOUNT the credentials open — nothing in it is scoped to this daemon. Two failures, both
    /// measured on the CI box 2026-08-17 (nine paper `Delta` blocks at 1000 seed each plus one
    /// `Authoritative` bybit block carrying 53647.10600813 of a SHARED demo wallet, HWM latched at
    /// ~62647):
    /// 1. a THIRD PARTY withdrawing from that shared wallet drops the sum with no trading activity
    ///    at all, and trips this daemon into liquidate-only;
    /// 2. a genuine 25% loss on the daemon's own ~9000 of book is 3.6% of 62647 — invisible.
    ///
    /// [`vike_execution::Engine::resolved_own_pnl`] carries the argument for why P&L is the
    /// right movement term (every one of its four fields is written only by this engine's own
    /// fills/funding, and `Account::apply_account_state` writes none of them) and the one declared
    /// residual. The base is `seed_of(e)` — the operator's CONFIGURED capital for the mount, a
    /// constant this process never re-reads from a venue, so it is identical across a restart and
    /// cannot be moved by anyone but the operator editing the profile. (Two exceptions: a NON-dollar
    /// engine that has adopted a venue wallet, whose seed slot holds that wallet from the first sweep that
    /// sees it, once ([`Self::adopt_wallet_bases`]); and an engine mounted on an inverse contract, whose
    /// configured seed is held in its settle coin and revalued at every sweep ([`Self::revalue_coin_seeds`]).)
    ///
    /// ⚠ On an all-`Delta` core (every paper mount, every backtest-shaped run, every test in this
    /// tree) `seed + own_pnl` IS `resolved_equity` — `balance` there is exactly
    /// `−commissions_paid + funding_paid` accumulated from the same fills — so this change is a NO-OP
    /// wherever there is no venue wallet to contaminate the measure, and bites exactly where one
    /// exists. The residual (a liquidation fee, which moves `balance` but not `commissions_paid`) is
    /// declared on `resolved_own_pnl`.
    ///
    /// # Startup, restart, and the disarm
    ///
    /// Before any P&L exists `own_pnl` is 0, so the curve IS the capital base and the latch is
    /// armed against the operator's configured capital from the very first sweep — where the old
    /// code seeded its HWM from the first OBSERVED equity, i.e. from whatever the wallet happened
    /// to hold at that instant.
    ///
    /// Across a RESTART the peak seeds to `max(capital_base, curve)`, not to the curve. `Account`'s
    /// four PnL terms and its positions ARE in `EngineSnapshotAccount`, so the curve RESUMES underwater
    /// rather than resetting; seeding the peak at the base therefore keeps the drawdown measured
    /// from configured capital instead of forgiving every loss booked before the restart. On a
    /// fresh start the two are equal, so this is only ever the more protective of the two. (This
    /// matches the existing manual-reset doctrine: a `Command::SetTradingState(Active)` re-arms
    /// against the same running HWM, so a still-underwater account re-latches next bar.) The HWM
    /// itself stays core-local and is NOT serialized — putting it in the journal snapshot is a
    /// schema change, and `docs/decisions/` records schema versioning as deferred.
    ///
    /// ⚠ **An account that RAN before the restart and has not started since is still in the curve, by the book the
    /// restart HELD for it** (decision 0305's amendment of 2026-12-12; `late_join.rs`'s `HeldCurve`). On a node that
    /// keeps running, an account that stops (an FX venue at the Friday close) stays in its group as a tombstone, its
    /// seed and its PnL; a restart in that window used to leave it out, as its PLACEHOLDER holds no book, so the verdict
    /// hung on WHEN the restart came (the CI box, 2026-12-11: three closed-market USD demo accounts took 3000 out of a 12,000
    /// base and turned a 20.4% drawdown into 27.18%, liquidate-only with no new loss). Each held journaled engine now
    /// counts in its currency group as that tombstone would: its configured seed in the base (a non-dollar one's wallet,
    /// as a restarted running engine adopts it), its own PnL in the curve (`resolved_own_pnl` of the journaled engine, a
    /// position at the last price its journaled marks hold and at zero unrealized when they hold none), its stated tier
    /// deciding paper or real and its network in or out, as an engine's. The account's JOIN takes the held seed out of
    /// the base and the peak as its engine's seed goes in (`account_change.rs`'s `add_engine_hot`), so neither moves,
    /// and the curve moves only by what the restored book's PnL differs from the held one's (nothing, for the same
    /// book at the same prices). A placeholder whose account holds no book (it never ran) stays out.
    ///
    /// The LATCH: once tripped it STAYS Reducing even if the curve later
    /// recovers — this method NEVER un-latches (it only ever flips Active → Reducing).
    ///
    /// ⚠ A non-positive peak cannot express a FRACTION, so the latch cannot arm — reachable only
    /// with a zero/negative `seed_cash` under an opted-in `max_drawdown`. That is the one failure
    /// direction worse than the bug being fixed (protection silently off), so a live profile refuses it
    /// (`crates/vike-tradehub/src/config/validate.rs`'s `validate_for_live`, `SeedCashDisarmsLatch`)
    /// AND it is announced ONCE into the ring here, for a `CoreConfig`
    /// assembled directly rather than from a profile.
    ///
    /// # Currency groups
    ///
    /// A curve adds figures of ONE currency, so the engines are folded per currency group
    /// ([`Engine::ledger_currency_key`]): each group has its own `(base, pnl, peak)` and the latch
    /// trips when ANY group breaches (the latch is node-wide, so one breaching group puts every engine
    /// in liquidate-only). Engine 0's group is the latch's first slot (a storage slot: every group is judged
    /// alike, and the published primary group is [`CoreThread::live_primary_currency`]'s); every other group has a
    /// slot of its own (`vike_risk::drawdown::DrawdownLatch`). A node whose engines share a currency, which is every
    /// node today, has ONE
    /// group and folds exactly the terms, in exactly the order, described above; its notes read as they
    /// always did. A node with several names the group in each note. The base of a NON-dollar group is
    /// the wallets its engines adopted ([`Self::adopt_wallet_bases`]), the dollar group's the configured
    /// seeds. ⚠ **A non-dollar group is not judged while a demo or live engine of it has not adopted its wallet
    /// yet** (`vike_risk::drawdown`'s wallet wait: at most `ADOPT_WAIT_MS`, said in the ring, and a group that never
    /// gets a wallet is judged on its seed after that): its base is the placeholder seed until the
    /// first balance lands, and judging a 250 EUR loss on a 50,000 EUR wallet against 1000 trips the node.
    ///
    /// ⚠ **A PAPER engine is out of the curve of a group that holds a demo or live engine** ([`Self::counts_in_curve`],
    /// decision 0285's amendment of 2026-11-16): every paper account starts on 100,000, and four of them beside a
    /// 1,000 demo mount moved the base from 5,000 to 401,000, so a demo or live account could lose its whole wallet
    /// without the latch firing. Such a group is judged on its demo and live engines alone; a group of paper engines
    /// only (a paper-only node, every test core) is judged on them.
    ///
    /// How often: once per moment's account checks (`moment_account_checks`), only on a core with
    /// `CoreConfig::max_drawdown`.
    pub(crate) fn sweep_drawdown_latch(&mut self, threshold: f64) {
        self.sweep_drawdown_latch_in(threshold, RiskPass::Bar);
    }

    /// [`Self::sweep_drawdown_latch`] on either pass: the clock ([`Self::sweep_risk_clock`]) judges every
    /// engine by the age bound, the closed bar leaves a mounted engine on `config.price_config`. The RULE is
    /// `vike_risk::drawdown`'s (`DrawdownLatch::judge`: each group's base, curve and high-water mark, the wait for a
    /// wallet, the disarm and the trip, decision 0322); this gathers its inputs ([`Self::gather_curve_members`],
    /// [`Self::gather_wallets`]) and applies its verdicts ([`Self::apply_latch_events`]).
    ///
    /// `#[inline(never)]` (here, on [`Self::gather_curve_members`] and on [`Self::adopt_wallet_bases`]): the sweep runs
    /// from the strategy drive, and `nm -S` showed `dispatch` changing by 12 KB when the latch's helpers were free to
    /// inline into it, from a change that touched none of its source. They stay out of line, as the other cold helpers
    /// of the publish and fan-out code do.
    ///
    /// How often: once per drawdown-latch pass (a moment's account checks, the risk clock), only on a core with
    /// `CoreConfig::max_drawdown`.
    #[inline(never)]
    fn sweep_drawdown_latch_in(&mut self, threshold: f64, pass: RiskPass) {
        // `<= 0.0` (and NaN) is the disabled sentinel: never latch, fold nothing — byte-identical.
        if !vike_risk::drawdown::armed(threshold) {
            return;
        }
        // A core no account has joined yet (`spawn_core_without_accounts`, its extras placeholders alone) has no capital
        // to judge: its zero base would ring "DISARMED" once and park the primary group's peak at 0 for the first
        // account to shift. Unless the restart HELD an account's book (`late_join.rs`'s `HeldCurve`): every account of
        // an FX node waiting out a weekend is still that capital and that loss, judged as before the restart.
        let all_placeholders = self.is_placeholder(0)
            && (1..=self.hot.extra_engines.len()).all(|i| self.is_placeholder(i));
        let every_held_off_network = self.cold.awaiting.curves.iter().all(|h| h.off_network);
        if vike_risk::drawdown::nothing_to_judge(all_placeholders, every_held_off_network) {
            return;
        }
        self.adopt_wallet_bases();
        self.revalue_coin_seeds();
        // The scratch rows are the core's, reused from sweep to sweep: nothing is allocated after the first.
        let mut members = std::mem::take(&mut self.cold.latch_members);
        let mut wallets = std::mem::take(&mut self.cold.latch_wallets);
        let mut events = std::mem::take(&mut self.cold.latch_events);
        self.gather_curve_members(pass, &mut members);
        self.gather_wallets(&mut wallets);
        // Only an Active engine can trip. Already Reducing (the latch fired, or a manual set) or
        // Halted ⇒ leave it (no re-latch, no ring spam, and crucially no auto-un-latch on recovery).
        // The NODE's state (`node_floor`), not any engine's own: a primary the link dead-man halted for
        // its own venue's dead link, or an account-scoped `halt`/`reduce` of the primary (`trade
        // account`), must not switch the account-wide latch off for every other venue. Read once,
        // before any group trips: a group that trips does not silence the groups judged after it.
        let active = self.cold.node_floor == TradingState::Active;
        let first = self.hot.engine.ledger_currency_key().into();
        // The wallet wait's clock is the engines' own `now_ms` as the message or the timer stamped it
        // ([`Self::sweep_risk_clock`]'s timer stamps every engine; `dispatch` does at the top of every message).
        let now = self.hot.engine.now_ms;
        self.cold.latch.judge(first, &members, &wallets, active, threshold, now, &mut events);
        self.apply_latch_events(&mut events, threshold);
        (self.cold.latch_members, self.cold.latch_wallets, self.cold.latch_events) =
            (members, wallets, events);
    }

    /// **Say and act on the latch's verdicts** (`vike_risk::drawdown::LatchEvent`), in the order the latch reached
    /// them (group by group, the primary's first): the notes are the core's (`risk_notes.rs`), the decision is not.
    ///
    /// * `WalletWaits` / `WalletWaitOver`: a demo or live engine of a NON-dollar group has not adopted its wallet yet
    ///   ([`Self::adopt_wallet_bases`]), so the latch does not judge that group on the placeholder seed, for at most
    ///   `vike_risk::drawdown::ADOPT_WAIT_MS` (decision 0183, item 13). Said once when the wait starts and once, at
    ///   WARN too, when it runs out and the group is judged on its configured seed. Each verdict is a note of its own
    ///   id, so a reader tells a TRIP from a wait by the id, never by a word.
    /// * `Disarmed`: a non-positive capital base under an armed `max_drawdown` (no fraction exists), said ONCE per core
    ///   and group (the ring is a bounded per-bar channel and the condition holds every sweep).
    /// * `Tripped`: the node goes liquidate-only ([`Self::raise_trading_state`], which only ever raises from `Active`).
    ///
    /// A `…Group` id names the group (` (EUR group)`) on a node with several currencies, the plain id is said on a node
    /// with a single currency.
    ///
    /// How often: once per drawdown-latch pass that has something to judge ([`Self::sweep_drawdown_latch_in`]).
    fn apply_latch_events(&mut self, events: &mut Vec<LatchEvent>, threshold: f64) {
        let group_label =
            |c: vike_marketdata::Symbol| vike_marketdata::Symbol::new(vike_model::ledger_label(&c));
        for event in events.drain(..) {
            match event {
                LatchEvent::WalletWaits { group, engine }
                | LatchEvent::WalletWaitOver { group, engine } => {
                    let over = matches!(event, LatchEvent::WalletWaitOver { .. });
                    let label = group_label(group);
                    let who = self.engine(engine).route_key;
                    let seed = self.seed_of(engine);
                    let secs = vike_risk::drawdown::ADOPT_WAIT_MS / 1000;
                    if over {
                        tracing::warn!(
                            target: "vike_core::risk_clock",
                            %who,
                            secs,
                            "no wallet balance from the {label} account {who} in {secs} s: its group is judged \
                             against the configured seed {seed:.2} from now on"
                        );
                        self.say_risk(NoteCoreRisk::LatchWalletWaitOver {
                            group: label,
                            account: who,
                            secs,
                            seed,
                        });
                    } else {
                        self.say_risk(NoteCoreRisk::LatchWalletWaits {
                            group: label,
                            account: who,
                            seed,
                            secs,
                        });
                    }
                }
                LatchEvent::Disarmed { group, base } => {
                    self.say_risk(match group {
                        None => NoteCoreRisk::LatchDisarmed { base, threshold },
                        Some(g) => NoteCoreRisk::LatchDisarmedGroup {
                            group: group_label(g),
                            base,
                            threshold,
                        },
                    });
                }
                LatchEvent::Tripped { group, peak, curve, base, pnl, drawdown } => {
                    let drawdown_percent = drawdown * 100.0;
                    self.raise_trading_state(TradingState::Reducing);
                    self.say_risk(match group {
                        None => {
                            NoteCoreRisk::LatchTripped { peak, curve, base, pnl, drawdown_percent }
                        }
                        Some(g) => NoteCoreRisk::LatchTrippedGroup {
                            group: group_label(g),
                            peak,
                            curve,
                            base,
                            pnl,
                            drawdown_percent,
                        },
                    });
                }
            }
            self.hot.dirty = true;
        }
    }

    /// **A NON-dollar engine's capital base is the wallet it adopted, not the configured seed** (decision 0183,
    /// item 13, amended): the group of one account in its own currency (FXCM's EUR demo) would otherwise be
    /// judged against ONE `seed_cash` (default 1000), which is no statement about that account's money, and a
    /// 250 EUR move on a 100,000-unit position, 0.5% of its 50,000 EUR wallet, read as 25% and put the WHOLE
    /// node in liquidate-only. So the first sweep that finds such an engine [`BalanceMode::Authoritative`]
    /// writes its `balance` into its seed slot ([`CoreThread::seed_of`]'s: every reader of the capital base,
    /// the published `capital_base` included, then agrees) and moves its group's high-water mark by the
    /// difference (an addition is not a new high, as [`Self::shift_curve_peak`] says). Once per engine
    /// (the latch's `adopted`): a later third-party deposit or withdrawal moves neither the base nor the
    /// curve, which is why the wallet could leave this number in the first place (the sweep's doc).
    ///
    /// ⚠ **The dollar group is untouched**: its engines keep the configured seeds, so a shared demo wallet
    /// (the CI box's bybit 53,647 beside nine paper blocks) can never swamp the daemon's own book, and a core with no
    /// non-dollar engine runs a loop of key compares and changes nothing. Neither does a `Delta` engine (a
    /// paper or never-reconciled one: its seed IS its capital), a stopped one (its successor states the
    /// capital; adopting the tombstone's wallet too would count two), or a wallet that is not a positive
    /// number (it stays on the seed and is looked at again next sweep). Residual, fail-safe: after a restart the
    /// engine's own PnL resumes from its snapshot on top of a wallet that already holds it, which moves the
    /// base and the peak by that PnL (a fraction of a percent of a wallet) and trips earlier, never later.
    ///
    /// `#[inline(never)]`, cold: the latch's own sweep, like [`Self::gather_curve_members`].
    ///
    /// **"Adopted" is exactly the latch's word** (`vike_risk::drawdown::DrawdownLatch::adopt`, which decides which
    /// engine adopts and moves its group's peak; `adopted` reads it): this function wrote the engine's `Authoritative`
    /// wallet into its seed slot. Until then a demo or live engine in a non-dollar group is WAITING for its wallet, and
    /// the latch does not judge its group on the configured seed ([`Self::apply_latch_events`]).
    ///
    /// How often: once per drawdown-latch pass that has something to judge ([`Self::sweep_drawdown_latch_in`]).
    #[inline(never)]
    fn adopt_wallet_bases(&mut self) {
        let mut wallets = std::mem::take(&mut self.cold.latch_wallets);
        let mut adoptions = std::mem::take(&mut self.cold.latch_adoptions);
        self.gather_wallets(&mut wallets);
        let first = self.hot.engine.ledger_currency_key().into();
        self.cold.latch.adopt(first, &wallets, &mut adoptions);
        for &(i, wallet) in &adoptions {
            if i == 0 {
                self.hot.config.seed_cash = wallet;
            } else {
                self.hot.extra_engines[i - 1].0 = wallet;
            }
        }
        (self.cold.latch_wallets, self.cold.latch_adoptions) = (wallets, adoptions);
    }

    /// Every engine's wallet as the latch's adoption and wallet-wait rules read it (`vike_risk::drawdown::WalletFacts`,
    /// by routing index): its currency group, its seed slot, its account's balance with the holdings it paid for and
    /// whether the venue states it
    /// (`BalanceMode::Authoritative`), its tier (`paper` has no wallet to wait for) and whether it is stopped.
    ///
    /// How often: twice per drawdown-latch pass that has something to judge: the adoption's read and the judgement's.
    fn gather_wallets(&self, out: &mut Vec<WalletFacts>) {
        out.clear();
        out.extend((0..=self.hot.extra_engines.len()).map(|i| {
            let e = self.engine(i);
            WalletFacts {
                currency: e.ledger_currency_key().into(),
                seed: self.seed_of(i),
                // the cash and what it paid for (`Account::paid_at_balance_sync`): a spot coin is on the curve whole
                wallet: e.account.balance + e.account.paid_at_balance_sync,
                authoritative: e.account.balance_mode == BalanceMode::Authoritative,
                seed_paper: e.tier == vike_model::AccountTier::Paper,
                retired: self.is_retired(i),
            }
        }));
    }

    /// **A COIN-LEDGER engine's capital base is its configured seed HELD IN ITS SETTLE COIN** (decision 0258): the
    /// first sweep that can price the coin ([`vike_execution::Engine::coin_rate`]) converts the seed into coin
    /// ([`vike_execution::Engine::hold_seed_in_coin`], into the engine's `coin_seed`, which the sizing cap
    /// `Engine::cap_at_coin_seed` reads too), and every sweep writes that coin at today's price into the engine's seed slot,
    /// so the capital base, the curve and the published `capital_base` move with the coin an inverse account
    /// holds: a short of the same dollars is flat at every price. The conversion moves nothing (the slot holds
    /// the same figure that sweep), so the peak is not shifted; a later move of the price is a real move of the
    /// curve. It is the dollar group's rule (configured seeds, never wallets: [`Self::adopt_wallet_bases`]), so a
    /// venue wallet of 100 demo coins never enters the node-wide curve. A stopped engine is not revalued (its
    /// successor states the capital, and a restart took its seed out); an unpriced coin leaves the slot as it is.
    /// A node with no coin ledger pays one `Option` test per engine. `#[inline(never)]`, cold.
    ///
    /// How often: once per drawdown-latch pass that has something to judge ([`Self::sweep_drawdown_latch_in`]).
    #[inline(never)]
    fn revalue_coin_seeds(&mut self) {
        for i in 0..=self.hot.extra_engines.len() {
            if self.is_retired(i) {
                continue;
            }
            let (seed, config) = (self.seed_of(i), self.hot.config.price_config);
            let Some(usd) = self.engine_mut(i).hold_seed_in_coin(seed, &config) else {
                continue;
            };
            if i == 0 {
                self.hot.config.seed_cash = usd;
            } else {
                self.hot.extra_engines[i - 1].0 = usd;
            }
        }
    }

    /// **Convert each live COIN-LEDGER engine's seed into its settle coin at the first pass that can price it, whether
    /// or not the drawdown latch is armed** (decision 0258, the owner's ruling of 2026-11-15): the sizing cap
    /// (`Engine::cap_at_coin_seed`) reads that coin at today's price, so it moves with the coin on a node whose profile
    /// turns the latch off too. It writes only the engine's `coin_seed` (once): the seed slot, the latch's base, is
    /// still revalued by [`Self::revalue_coin_seeds`] alone, so a disarmed latch stays off and its screens unchanged.
    /// Called by both risk passes ([`Self::sweep_risk_clock`] and the closed-bar drive) before the latch, which then
    /// finds the coin already held. A node with no coin ledger pays one `Option` test per engine. `#[inline(never)]`, cold.
    ///
    /// How often: once per risk-clock sweep, and once per moment's account checks on a core of several engines or with
    /// a coin ledger; a lone engine that is no coin ledger never calls it.
    #[inline(never)]
    pub(crate) fn hold_coin_seeds(&mut self) {
        for i in 0..=self.hot.extra_engines.len() {
            if self.engine(i).account.coin_key().is_some() && !self.is_retired(i) {
                let (seed, config) = (self.seed_of(i), self.hot.config.price_config);
                self.engine_mut(i).hold_seed_in_coin(seed, &config);
            }
        }
    }

    /// Move the high-water mark of the currency group `currency` by `delta`, when the group has one: a seed that
    /// joins or leaves the capital base moves the peak with it (an addition is not a new high, a restart is
    /// not a drawdown). The primary's group is the latch's first slot; a group the latch has not yet seen has none
    /// (`vike_risk::drawdown::DrawdownLatch::shift_peak`).
    ///
    /// How often: once per seed that joins or leaves a group's capital base (an account change); never on the fold.
    pub(crate) fn shift_curve_peak(&mut self, currency: vike_execution::Interned, delta: f64) {
        let first = self.hot.engine.ledger_currency_key().into();
        self.cold.latch.shift_peak(first, currency.into(), delta);
    }

    /// Forget the high-water mark of the currency group `currency`: the next sweep takes it again at `max(base, curve)`.
    /// For a group whose curve becomes another set of engines (the first demo or live engine joining a group of paper
    /// engines alone, `account_change.rs`), whose old peak is no peak of the new curve.
    ///
    /// How often: once per first demo or live engine that joins a group of paper engines (an account change); never on
    /// the fold.
    pub(crate) fn forget_curve_peak(&mut self, currency: vike_execution::Interned) {
        let first = self.hot.engine.ledger_currency_key().into();
        self.cold.latch.forget_peak(first, currency.into());
    }

    /// **The node's PRIMARY currency group: the group of the first LIVE engine** (decision 0183, item 13): the
    /// currency the published totals, the headline equity and the push drawdown alert are in. "Live" is not a
    /// tombstone (`retired_engines`: a stopped account's engine stays in the list for ever), so a primary
    /// account that stopped and started again in ANOTHER currency does not leave the headline on its dead
    /// engine's group (which would read 0 while every live account sat under "other ledgers"). With no live
    /// engine at all it is engine 0's. On a node of one currency, every node today, it is that currency.
    ///
    /// How often: once per equity sample, and per publish of a node of several currency groups or whose latch
    /// publishes.
    pub(crate) fn live_primary_currency(&self) -> vike_execution::Interned {
        (0..=self.hot.extra_engines.len()).find(|&i| !self.is_retired(i)).map_or_else(
            || self.hot.engine.ledger_currency_key(),
            |i| self.engine(i).ledger_currency_key(),
        )
    }

    /// The publish site's view of the currency groups (called when [`CoreCold::ledger_mixed`], or on a node
    /// of one currency once the latch has swept): (1) restate the three primary-group totals for the first LIVE
    /// engine's group when `snapshot::build`, which cannot see tombstones, folded the first engine's (a node of
    /// one currency never differs here); (2) publish the base, curve and high-water mark the latch last
    /// measured for EVERY group it has judged, the primary's included, so a report can read them and a push
    /// alert can measure the primary from the latch's peak and watch the others
    /// ([`vike_execution::Portfolio::group_curves`]). Cold, and it allocates no more than the published rows: the
    /// groups are read into the reused [`CoreCold::latch_groups`], and not at all before the latch has state.
    ///
    /// How often: once per publish of a node of several currency groups or whose latch publishes; a core with neither
    /// never calls it.
    #[inline(never)]
    pub(crate) fn state_groups(&mut self, pf: &mut vike_execution::Portfolio) {
        let live = self.live_primary_currency();
        if live != self.hot.engine.ledger_currency_key() {
            pf.primary_currency_stated = Some(live);
            pf.equity_total = vike_math::summation::compensated_sum(
                pf.venues.iter().filter(|v| v.ledger_currency == live).map(|v| v.equity),
            );
            pf.capital_base = vike_math::summation::compensated_sum(
                std::iter::once(self.hot.config.seed_cash)
                    .chain(self.hot.extra_engines.iter().map(|(s, _)| *s))
                    .zip(pf.venues.iter())
                    .filter(|(_, v)| v.ledger_currency == live)
                    .map(|(s, _)| s),
            );
            pf.margin_used_total =
                pf.venues.iter().filter(|v| v.ledger_currency == live).map(|v| v.margin_used).sum();
        }
        // The latch's groups, its first slot (UNKEYED: engine 0's group) first, then every other in first-seen order;
        // a group is published once it has a peak.
        if !self.cold.latch.has_state() {
            pf.group_curves = Vec::new();
            return;
        }
        let first = self.hot.engine.ledger_currency_key();
        let mut groups = std::mem::take(&mut self.cold.latch_groups);
        self.cold.latch.groups(&mut groups);
        pf.group_curves = groups
            .iter()
            .filter_map(|g| {
                g.peak.map(|peak| vike_execution::GroupCurve {
                    currency: g.currency.map_or(first, vike_execution::Interned::from),
                    base: g.base,
                    curve: g.curve,
                    peak,
                })
            })
            .collect();
        self.cold.latch_groups = groups;
    }

    /// Say, at `warn` and once per boot and per hot add that opens a new group, that this node's engines are in
    /// more than one currency and which: the totals it publishes are the first live engine's currency, every other
    /// group is listed beside them and judged by the drawdown latch on its own (any breach puts the whole node in
    /// liquidate-only). Silent for a node of one currency. Cold; the line [`CoreCold::ledger_mixed`] gates.
    ///
    /// How often: once at assembly and once per engine added to a running core that opens a new currency group;
    /// never on the fold.
    pub(crate) fn report_currency_groups(&self) {
        if !self.cold.ledger_mixed {
            return;
        }
        let mut groups: Vec<&'static str> = Vec::new();
        let mut rows: Vec<String> = Vec::new();
        for i in (0..=self.hot.extra_engines.len()).filter(|&i| !self.is_placeholder(i)) {
            let e = self.engine(i);
            let group = vike_model::ledger_label(e.ledger_currency_key().as_str());
            if !groups.contains(&group) {
                groups.push(group);
            }
            rows.push(format!("{}={group}", e.route_key));
        }
        tracing::warn!(
            target: "vike_core::core",
            groups = %groups.join(","),
            "this node's engines are in MORE THAN ONE currency ({}): the published totals, the headline \
             equity and the drawdown alert are the first live engine's currency only, each other currency \
             is listed beside them, and the drawdown latch judges every currency on its own (a breach of \
             any one puts the whole node in liquidate-only) (decision 0183, item 13)",
            rows.join(", ")
        );
    }

    /// **How the latch values an engine the age bound calls stale, and a stopped one: at the NEWEST price the
    /// board holds.** [`bounded_config`] with the last-known floor ON: a rung inside the age bound is still taken
    /// first, as for a fresh engine, and a position with none is valued at the slot with the newest timestamp
    /// (`PriceBoardConfig::last_known_by_recency`). It used to be `config.price_config`, the permissive default, whose first
    /// present slot wins at any age, so an old venue mark (a fill's or a reconcile pass's, written last night)
    /// outranked the quote that ticked a minute ago and a weekend drawdown was measured off the older number.
    /// Without `price_only` there is no age bound to be stale against and the latch keeps `config.price_config`.
    ///
    /// How often: once per stale or stopped engine of a latch gather ([`Self::curve_config`]) and once at assembly
    /// ([`Self::count_held_books`]).
    #[inline(never)]
    fn last_known_config(&self) -> PriceBoardConfig {
        match self.hot.config.price_only.as_ref() {
            Some(po) => PriceBoardConfig {
                stale_fallback: true,
                ..bounded_config(self.hot.config.price_config, po.max_price_age)
            },
            None => self.hot.config.price_config,
        }
    }

    /// **Value every book the restart held for its account's join** (`late_join.rs`'s `held_curve`, into
    /// `AwaitingRestore::curves`), at the price cfg the latch values a stopped engine at ([`Self::last_known_config`]):
    /// once, at the assembly (`assemble_core`), so the sweep reads numbers and compares no key. Cold.
    ///
    /// How often: once per core, at assembly; never on the fold.
    #[inline(never)]
    pub(crate) fn count_held_books(&mut self) {
        let config = self.last_known_config();
        let price_only = self.hot.config.price_only.as_ref();
        let curves: Vec<HeldCurve> = self
            .cold
            .awaiting
            .engines
            .iter()
            .filter_map(|snap| {
                crate::runtime::late_join::held_curve::<C::Sessions>(snap, &config, price_only)
            })
            .collect();
        self.cold.awaiting.curves = curves;
    }

    /// The drawdown curve's terms on the closed-bar pass, exactly as the latch folds them (`vike_risk::drawdown::terms`
    /// over [`Self::gather_curve_members`]): the number the latch acts on, read by a test without a threshold.
    ///
    /// How often: a test's read only (`#[cfg(test)]`).
    #[cfg(test)]
    pub(crate) fn drawdown_terms(&mut self) -> vike_risk::drawdown::DrawdownTerms {
        let mut members = Vec::new();
        self.gather_curve_members(RiskPass::Bar, &mut members);
        vike_risk::drawdown::terms(self.hot.engine.ledger_currency_key().into(), &members)
    }

    /// The latch's groups (`vike_risk::drawdown::DrawdownLatch::groups`): its first slot, then every other group.
    ///
    /// How often: a test's read only (`#[cfg(test)]`).
    #[cfg(test)]
    pub(crate) fn latch_groups(&self) -> Vec<vike_risk::drawdown::GroupView> {
        let mut out = Vec::new();
        self.cold.latch.groups(&mut out);
        out
    }

    /// The engines (by routing index) whose wallet the latch adopted (`vike_risk::drawdown::DrawdownLatch::adopted`).
    ///
    /// How often: a test's read only (`#[cfg(test)]`).
    #[cfg(test)]
    pub(crate) fn latch_adopted(&self) -> Vec<usize> {
        (0..=self.hot.extra_engines.len()).filter(|&i| self.cold.latch.adopted(i)).collect()
    }

    /// **The drawdown curve's members** (`vike_risk::drawdown::Member`, into `out`): one per engine in routing order
    /// (primary 0; a placeholder included and flagged, so the rule keeps it out), then one per book the restart held
    /// (`late_join.rs`'s `HeldCurve::member`, in held order). The rule (`vike_risk::drawdown::terms`) folds them per
    /// currency group, `compensated_sum` in this order for both halves: the identical fold law and the identical
    /// order `snapshot::build` uses for `Portfolio::capital_base` / `Portfolio::pnl_total`, so the decision number
    /// and the number a `RuleTrigger::Drawdown` alert reads out of the published snapshot are bit-identical rather
    /// than merely close (`crates/vike-core/tests/integration/drawdown_measures_own_pnl.rs`'s
    /// `the_latch_curve_and_the_published_curve_are_bit_identical` is the pin).
    ///
    /// Each engine's own PnL is valued at the cfg `vike_risk::basis::curve_price` names for its basis
    /// ([`Self::price_only_basis`], called for every engine in order, which says a skip once per episode); with no
    /// `CoreConfig::price_only` every engine is priced by `config.price_config`.
    ///
    /// ⚠ **A STALE ENGINE IS VALUED AT ITS LAST KNOWN PRICE, never skipped** (owner ruling 2026-10-25;
    /// before it a stale price-only engine made the whole curve "unmeasurable" and the latch acted for
    /// NO account while one pump was quiet). The cases that blinded the node: an FX weekend (Friday's
    /// EURUSD beside a Bybit loss on Saturday), a dead pump in an open market (Dukascopy's USDJPY with no
    /// tick for two minutes), a mount whose feed is silent for a restart or a deploy, a mount on bar
    /// closes alone (stale a minute after each close) and an event-driven book (stale always). The
    /// engine is priced at the NEWEST price its board holds (`Self::last_known_config`; a mounted engine on a
    /// closed bar keeps `config.price_config`, the bar vouches for its marks). A frozen price can only repeat the number
    /// it already gave, and the other engines keep moving the curve, so measuring beats not measuring. Only the
    /// MARGIN CALL and the mount budgets skip a stale engine (they act on orders, so they act on fresh numbers only).
    /// A STOPPED engine is the same case without the noise (it is always stale). An engine on ANOTHER NETWORK than its
    /// feed is unpriced: out of the curve, its seed and its PnL together.
    ///
    /// A PLACEHOLDER engine (an account that did not start, decision 0305's ruling 3: no capital, no book) is in no
    /// group. ⚠ The account's BOOK a restart held for its join is counted instead, in its own currency group, as the
    /// account's tombstone would have been (`late_join.rs`'s `HeldCurve`, decision 0305's amendment of 2026-12-12),
    /// by the same rules (its group, its stated tier, its network). An account that never ran holds no book and stays
    /// out.
    ///
    /// An engine is PRICED (`resolved_own_pnl`) only when it is in its group's curve (`vike_risk::drawdown::in_curve`,
    /// which reads no PnL): a paper engine beside a demo one, or a placeholder, costs no valuation. The others keep
    /// `pnl` 0, which the rule never adds.
    ///
    /// How often: once per drawdown-latch pass that has something to judge ([`Self::sweep_drawdown_latch_in`]).
    #[inline(never)]
    fn gather_curve_members(&mut self, pass: RiskPass, out: &mut Vec<Member>) {
        out.clear();
        out.extend((0..=self.hot.extra_engines.len()).map(|i| self.engine_member(i)));
        out.extend(self.cold.awaiting.curves.iter().map(HeldCurve::member));
        // Whether each engine's group holds a real member: asked once per group, it reads no price.
        let engines = self.hot.extra_engines.len() + 1;
        let mut real = std::mem::take(&mut self.cold.latch_real);
        real.clear();
        let members: &[Member] = out;
        for m in &members[..engines] {
            if !real.iter().any(|&(c, _)| c == m.currency) {
                real.push((m.currency, vike_risk::drawdown::group_has_real(members, m.currency)));
            }
        }
        for (i, m) in out.iter_mut().enumerate().take(engines) {
            let retired = self.is_retired(i);
            let basis = self.price_only_basis(i, pass);
            let Some(config) = self.curve_config(vike_risk::basis::curve_price(basis, retired))
            else {
                continue;
            };
            m.priced = true;
            let group_real = real.iter().any(|&(c, r)| r && c == m.currency);
            if vike_risk::drawdown::in_curve(m, group_real) {
                m.pnl = self.curve_pnl_of(i, &config);
            }
        }
        self.cold.latch_real = real;
    }

    /// The price cfg `vike_risk::basis::curve_price` names: `config.price_config` for a mounted engine the bar vouches
    /// for, [`Self::last_known_config`] for a stale or stopped one, the age-bounded cfg for one the bound judges
    /// fresh, and none (out of the curve) for one on another network than its feed.
    ///
    /// How often: once per engine of a latch gather ([`Self::gather_curve_members`]).
    fn curve_config(&self, price: CurvePrice) -> Option<PriceBoardConfig> {
        match price {
            CurvePrice::Live => Some(self.hot.config.price_config),
            CurvePrice::LastKnown => Some(self.last_known_config()),
            CurvePrice::Bounded => Some(self.bounded_price_config()),
            CurvePrice::Unpriced => None,
        }
    }

    /// The clock's age-bounded cfg ([`bounded_config`] of `config.price_config` at `PriceOnlyConfig::max_price_age`): what
    /// an engine [`Self::price_only_basis`] answers `Bounded` is priced by. That answer needs `price_only`; without it
    /// this is `config.price_config`.
    ///
    /// How often: once per engine a risk sweep prices by the age bound (`PriceBasis::Bounded`).
    fn bounded_price_config(&self) -> PriceBoardConfig {
        self.hot.config.price_only.as_ref().map_or(self.hot.config.price_config, |po| {
            bounded_config(self.hot.config.price_config, po.max_price_age)
        })
    }

    /// Engine `i` as the latch's rules read it (`vike_risk::drawdown::Member`), not yet priced: its currency group, its
    /// seed slot, whether it states `paper`, trades another network than its feed ([`Self::off_network`]) or is a
    /// placeholder. [`Self::gather_curve_members`] prices it.
    ///
    /// How often: once per engine each time the latch's members are gathered ([`Self::gather_curve_members`],
    /// [`Self::group_has_real`]).
    fn engine_member(&self, i: usize) -> Member {
        let e = self.engine(i);
        Member {
            currency: e.ledger_currency_key().into(),
            seed: self.seed_of(i),
            pnl: 0.0,
            priced: false,
            stated_paper: states_paper(e),
            off_network: self.off_network(i),
            placeholder: self.is_placeholder(i),
        }
    }

    /// **Whether the currency group `currency` holds a member of its curve that is not a stated PAPER one** (a demo or
    /// live engine, a stopped one included: its booked PnL stays in the curve; an engine nobody told its tier counts as
    /// real, the protective side; one priced off another network is out, [`Self::off_network`]), or such a HELD book
    /// (`late_join.rs`'s `HeldCurve`): the group's drawdown curve is then theirs alone, its paper engines and books out
    /// of it ([`Self::counts_in_curve`]). The rule is `vike_risk::drawdown::group_has_real`; it reads no price, so the
    /// engines are gathered unpriced, into the reused [`CoreCold::latch_members`] (no sweep holds it here).
    ///
    /// How often: once or twice per account change that asks a group (`account_change.rs`, [`Self::counts_in_curve`]);
    /// never on the fold.
    pub(crate) fn group_has_real(&mut self, currency: vike_execution::Interned) -> bool {
        let mut members = std::mem::take(&mut self.cold.latch_members);
        members.clear();
        members.extend((0..=self.hot.extra_engines.len()).map(|i| self.engine_member(i)));
        members.extend(self.cold.awaiting.curves.iter().map(HeldCurve::member));
        let real = vike_risk::drawdown::group_has_real(&members, currency.into());
        self.cold.latch_members = members;
        real
    }

    /// Whether engine `i` is a demo or live engine whose price feed dials another network than it trades on (a
    /// `demo` deribit account beside deribit's mainnet feed): its marks are a phantom basis, so the risk sweeps leave it
    /// out ([`Self::price_only_basis`]'s `PriceOnlySkip::Network`). A constant of the engine and the price-only config;
    /// the rule is `vike_risk::basis::network_differs`.
    ///
    /// How often: once per engine each time the latch's members are gathered, and once per engine a risk sweep judges
    /// ([`Self::price_only_basis`]).
    fn off_network(&self, i: usize) -> bool {
        let e = self.engine(i);
        vike_risk::basis::network_differs(
            e.tier,
            feed_tier(self.hot.config.price_only.as_ref(), e.venue),
        )
    }

    /// **Whether engine `i`'s seed and own PnL are in its currency group's drawdown curve**: a demo or live engine's
    /// always, a paper engine's only in a group of paper engines alone (decision 0285's amendment of 2026-11-16: the
    /// one paper balance of 100,000 must never be the base a real account is judged against;
    /// `vike_risk::drawdown::seed_counts`). What the latch folds and what a hot start moves the peak by
    /// (`account_change.rs`).
    ///
    /// How often: once per engine that joins or leaves a running core (`account_change.rs`); never on the fold.
    pub(crate) fn counts_in_curve(&mut self, i: usize) -> bool {
        let e = self.engine(i);
        let (paper, currency) = (states_paper(e), e.ledger_currency_key());
        vike_risk::drawdown::seed_counts(paper, self.group_has_real(currency))
    }

    /// Engine `i`'s own-PnL term of the drawdown curve: `resolved_own_pnl`, a stopped engine's included (it
    /// stays in the list, so its booked PnL and its unrealized count for the process life, in ITS currency
    /// group).
    ///
    /// How often: once per engine in its group's curve, per latch gather ([`Self::gather_curve_members`]).
    fn curve_pnl_of(&self, i: usize, config: &PriceBoardConfig) -> f64 {
        self.engine(i).resolved_own_pnl(config)
    }

    /// Resolver-priced per-mount valuation (steal/core-per-mount-budget): `(net position, realized
    /// PnL net of commissions, marked unrealized PnL, gross notional)` for mount `i` from its attribution
    /// ledger, priced through the SAME `config.price_config` resolver the drawdown latch + snapshot use
    /// (the one-price law). A FLAT mount short-circuits before touching the resolver; an unpriceable
    /// position contributes 0 unrealized / 0 notional (like every other resolver caller). Its
    /// callers: every publish's mount view (`mount_views`) and mount-row reuse check (`mount_rows.rs`),
    /// and the account rules' drawdown cut (`note_mount_pnl_peak`); the budget sweeps price through
    /// [`Self::mount_valuation_at`]. A publish runs per event on a sporadic feed, so the publish
    /// callers are NOT off the gated hop.
    ///
    /// How often: per mount of each snapshot publish (a live core's; a history core publishes once, at its end), and
    /// per look at a mount's profit-and-loss peak under the account rules' drawdown cut.
    #[inline]
    pub(crate) fn mount_valuation(&self, i: usize) -> (f64, f64, f64, f64) {
        self.mount_valuation_at(i, &self.hot.config.price_config)
    }

    /// [`Self::mount_valuation`] priced by `config`: the permissive `config.price_config` for the views and the
    /// closed-bar sweep, the age-bounded cfg of [`Self::price_only_basis`] for the clock's sweep. Every money
    /// figure adds over the ledger's rows, each on its own engine at its own price and contract value; the
    /// position is the mount's own symbol's (`MountAttribution`). With no leg the loop adds nothing, so the
    /// figures are the own row's to the bit.
    ///
    /// How often: as [`Self::mount_valuation`], and once per mount a budget pass judges
    /// ([`Self::sweep_mount_budgets_in`]).
    fn mount_valuation_at(&self, i: usize, config: &PriceBoardConfig) -> (f64, f64, f64, f64) {
        let attr = &self.hot.mount_attribution[i];
        let own = self.cold.mount_vs[i];
        // THE MOUNT'S OWN ENGINE ([`CoreThread::mount_engine`]), not the venue's default account: this
        // prices the LATCH's own decision, and the contract multiplier it reads is a per-ENGINE
        // grid (a venue-fetched grid on a live mount, empty — so 1.0 — on one that fell back to
        // paper). A labelled mount whose venue's default account is capped to paper was having its
        // gross notional folded at the default account's multiplier, so its `max_notional` arm
        // latched at the wrong threshold in whichever direction the real multiplier ran. Identical
        // on a single-account core, where `mount_engine` IS this venue lookup.
        let (size, mut realized_net, mut unrealized, mut notional) =
            self.ledger_row_valuation(attr, self.mount_engine(i), own, config);
        for leg in &attr.legs {
            let engine_index = self.mount_row_engine(i, leg.key.venue, leg.account.as_ref());
            let (_, r, u, n) = self.ledger_row_valuation(&leg.attr, engine_index, leg.key, config);
            realized_net += r;
            unrealized += u;
            notional += n;
        }
        (size, realized_net, unrealized, notional)
    }

    /// `(size, realized net of fees, unrealized, gross notional)` of ONE row of a mount's ledger, its instrument
    /// `at` (the row's typed key), on engine `engine_index`: the resolver's price and the engine's contract value,
    /// both by the key's handles, valued by the row's own law (`MountAttribution::valued_at`, which the backtest
    /// values a mount's rows by too). A flat row short-circuits before touching the resolver.
    ///
    /// How often: once per row of a mount's ledger, per [`Self::mount_valuation_at`].
    fn ledger_row_valuation(
        &self,
        row: &MountAttribution,
        engine_index: usize,
        at: vike_model::InstrumentKey,
        config: &PriceBoardConfig,
    ) -> (f64, f64, f64, f64) {
        let realized_net = row.realized_pnl - row.commissions_paid;
        if row.size == 0.0 {
            return (0.0, realized_net, 0.0, 0.0);
        }
        let e = self.engine(engine_index);
        let value = e.account.contract_value_of_key(at.symbol);
        match e.resolved_position_price(at, row.size, config) {
            Some(px) => {
                let (realized_net, unrealized, notional) = row.valued_at(px, value);
                (row.size, realized_net, unrealized, notional)
            }
            None => (row.size, realized_net, 0.0, 0.0),
        }
    }

    /// The engine a row of mount `i`'s ledger on `venue` lives on, the route its orders take: the engine of
    /// the row's own ACCOUNT when it names one (a leg on another account, decision 0293), else the mount's own
    /// engine on its own exchange and that venue's otherwise. The venue and the account are the row's typed key's,
    /// compared as values: no text read.
    ///
    /// How often: per leg row of a mount where its ledger is valued or its leverage judged, and per row a flatten, a
    /// re-offer, a close's cover, a conditional's fire or a four-bar close routes; never per bar, quote, order or fill
    /// of a usual run.
    pub(crate) fn mount_row_engine(
        &self,
        i: usize,
        venue: vike_model::Venue,
        account: Option<&vike_model::accounts::account_keys::AccountLabel>,
    ) -> usize {
        account
            .and_then(|label| self.engine_index_for_route_key(AccountRef { venue, label: *label }))
            .or_else(|| self.route_of_venue(EngineRoute::Mount(i), venue))
            .unwrap_or(0)
    }

    /// The ACCOUNT a row of mount `i`'s ledger on `venue` is keyed by when a fill of it booked on engine
    /// `engine_index` (decision 0293): `None` when that is the engine the row's route resolves
    /// ([`Self::mount_row_engine`] with no account), which is every fill of a mount whose legs name no other
    /// account, so their rows stay as they were; else that engine's account.
    ///
    /// How often: once per armed conditional that fires for a mount (`release_fired`).
    pub(crate) fn mount_row_account(
        &self,
        i: usize,
        venue: vike_model::Venue,
        engine_index: usize,
    ) -> Option<vike_model::accounts::account_keys::AccountLabel> {
        if engine_index == self.mount_row_engine(i, venue, None) {
            return None;
        }
        let key = self.engine(engine_index).route_key;
        (key.venue == venue).then_some(key.label)
    }

    /// Every row of mount `i`'s ledger that holds a position, its own first: `(instrument, account, signed size)`,
    /// the instrument the row's typed key and the account its own (`MountAttributionRow::account`). Cold: a
    /// latched mount's sweep, a latch, an un-latch.
    ///
    /// How often: once per mount latched, un-latched or offered its flatten again, per owner's share a close reads
    /// (`owner_share`), and per running mount a paper four-bar close walks (`moment.rs`'s `close_bars_missing`).
    pub(crate) fn mount_open_rows(&self, i: usize) -> Vec<MountOpenRow> {
        let attr = &self.hot.mount_attribution[i];
        let own = (attr.size.abs() > 1e-12).then(|| (self.cold.mount_vs[i], None, attr.size));
        let legs = attr
            .legs
            .iter()
            .filter(|l| l.attr.size.abs() > 1e-12)
            .map(|l| (l.key, l.account, l.attr.size));
        own.into_iter().chain(legs).collect()
    }

    /// Per-mount loss/notional BUDGET sweep (steal/core-per-mount-budget) — the SCOPED sibling of
    /// [`Self::sweep_drawdown_latch`]: same CLOSED-bar pass + resolver-priced source (marks
    /// fresh, off the event fold), but it latches ONE mount at a time. For each not-yet-latched
    /// mount with an active [`MountBudget`], it prices the mount's attributed ledger
    /// ([`Self::mount_valuation_at`]) and — if its LOSS (realized net of commissions + marked unrealized)
    /// exceeds `max_loss` OR its gross NOTIONAL exceeds `max_notional` — latches it liquidate-only
    /// via [`Self::latch_mount`], leaving every other mount trading. Gated by `RARE_MOUNT_BUDGET` at
    /// the call site, so a budget-free runtime never reaches here. The risk clock runs it too
    /// ([`Self::sweep_risk_clock`]), between bars.
    ///
    /// How often: once per moment's account checks (`moment_account_checks`), only behind `RARE_MOUNT_BUDGET`.
    pub(crate) fn sweep_mount_budgets(&mut self, now: i64) {
        self.sweep_mount_budgets_in(now, RiskPass::Bar);
    }

    /// [`Self::sweep_mount_budgets`] on either pass. On the clock a mount is priced by the age bound of its
    /// ENGINE and a stale one is SKIPPED (said once, with the margin call's note): the latch cancels orders
    /// and may flatten, so it acts on fresh numbers only, and the mount's closed bars still judge it. Fire-once
    /// (`mount_latched`), so the two passes cannot both latch a mount; the flatten it releases is
    /// journaled write-ahead by [`Self::latch_mount`], whichever pass fires it.
    ///
    /// A mount the core closes for its unmount (the operator's stop-and-close) is offered its close here, on either
    /// pass (`mount_runtime.rs`'s `unmount_close_step`): it holds no budget, and the gate bit is set while one closes.
    ///
    /// How often: once per budget pass (a moment's account checks, the risk clock), only behind `RARE_MOUNT_BUDGET`.
    #[inline(never)]
    fn sweep_mount_budgets_in(&mut self, now: i64, pass: RiskPass) {
        for i in 0..self.hot.mounts.len() {
            let Some(budget) = self.cold.mount_budget[i] else {
                // a mount closing for its unmount holds no budget (`unmount_close_begin`): its close is offered here
                if self.rare & RARE_UNMOUNT_CLOSES != 0 {
                    self.unmount_close_step(i, now, None);
                }
                continue;
            };
            if !vike_risk::budget::is_active(&budget) {
                continue;
            }
            // A STOPPED account's mount (decision 0169) is skipped, as the margin call skips its engine:
            // the flatten would be refused (its client is detaching) and the fire-once latch spent on it,
            // leaving the position unjudged for good once the account starts again.
            if self.is_retired(self.mount_engine(i)) {
                continue;
            }
            // Fire-once for the JUDGEMENT and the cancel; a latched mount whose flatten did not take is
            // offered it again ([`Self::reoffer_mount_flatten`]).
            if self.hot.mount_latched[i] {
                if budget.loss_action == vike_model::MountLossAction::Flatten {
                    self.reoffer_mount_flatten(i, now);
                }
                continue;
            }
            let config = if pass == RiskPass::Bar {
                self.hot.config.price_config
            } else {
                match self.price_only_basis(self.mount_engine(i), pass) {
                    PriceBasis::Mounted => self.hot.config.price_config,
                    PriceBasis::Bounded => self.bounded_price_config(),
                    PriceBasis::Skip(_) => continue,
                }
            };
            // The same rule for a leg on another engine: an unpriced row reads no loss, so the mount is not
            // judged off half its prices. (A leg on the mount's own engine was just judged with it.)
            let stale_leg = pass == RiskPass::Clock
                && (0..self.hot.mount_attribution[i].legs.len()).any(|k| {
                    let leg = &self.hot.mount_attribution[i].legs[k];
                    let engine_index =
                        self.mount_row_engine(i, leg.key.venue, leg.account.as_ref());
                    engine_index != self.mount_engine(i)
                        && matches!(self.price_only_basis(engine_index, pass), PriceBasis::Skip(_))
                });
            if stale_leg {
                continue;
            }
            let (_size, realized_net, unrealized, notional) = self.mount_valuation_at(i, &config);
            // The loss is counted from the mount's loss base: `0.0` for a mount never un-latched (the whole
            // history), the net realized PnL the operator's un-latch found it at otherwise (decision 0239).
            let loss = -(realized_net - self.cold.mount_loss_base[i] + unrealized);
            if vike_risk::budget::breached(&budget, loss, notional) {
                self.latch_mount(i, now, loss, notional);
            }
        }
    }

    /// **A LATCHED mount that is still open is offered its flatten AGAIN.** The latch is fire-once, and its single flatten can fail without
    /// anyone being told: the gate denied it, the venue rejected it, the core's panic guard caught the send, or
    /// it went out before the trade link or the first reconcile pass was ready. Without a re-offer the position
    /// would stay open with nothing left to close it. Every sweep (the clock's and the closed bar's) a latched
    /// mount whose budget's loss action is `Flatten` looks at its attributed size, and when it is not flat and no
    /// live reduce-only MARKET close on that symbol and side covers it ([`Self::reoffer_quantity`]: the mount's own
    /// first flatten counts, so one still in flight is never stacked on) it sends the missing quantity through
    /// [`Self::send_mount_flatten`], journaled write-ahead like the first. Skipped, silently, while the mount's
    /// engine is HALTED (the gate refuses even a close there and the operator's `resume` is the cure, so a
    /// re-offer every 30 s would only fill the ring with denials) or its trade link is down (the close would be
    /// rejected at once). Said ONCE per episode, until the mount is flat. Cold: per sweep, only for a latched mount.
    ///
    /// What it did is returned ([`Reoffer`]) for the one caller that tells an operator: the un-latch
    /// ([`Self::unlatch_mount`], decision 0239), which refuses a mount that still holds a position and says whether
    /// its flatten was offered again just now. The sweeps ignore it. A mount with legs is offered it per open row,
    /// and the answer is the row that did most: one sent, else one waiting, else a close in flight.
    ///
    /// How often: once per budget pass for each latched mount whose loss action is `Flatten`, and once per un-latch
    /// refused for a position.
    #[inline(never)]
    pub(crate) fn reoffer_mount_flatten(&mut self, i: usize, now: i64) -> Reoffer {
        let rows = self.mount_open_rows(i);
        if rows.is_empty() {
            self.cold.mount_reoffer_said.remove(&i);
            return Reoffer::Flat;
        }
        let mut out = Reoffer::Flat;
        for (at, account, size) in rows {
            out = out.and(self.reoffer_row(i, now, (at, account.as_ref()), size));
        }
        out
    }

    /// **A mount closing for its unmount is offered its close** (the operator's stop-and-close,
    /// `mount_runtime.rs`'s `unmount_close_step`): each open row of its ledger by [`Self::unmount_close_row`], the
    /// rows' answers as one ([`Reoffer::and`]); `Flat` with no open row. The latch's walk beside it
    /// ([`Self::reoffer_mount_flatten`]) is not this one: a closing mount's quantity is bounded by the book at every
    /// send, and it says none of the latch's lines.
    ///
    /// How often: once per step of a closing mount: its stop-and-close's begin, and each budget pass while it closes.
    pub(crate) fn unmount_close_offer(
        &mut self,
        i: usize,
        now: i64,
        except_mount: Option<usize>,
    ) -> Reoffer {
        let mut out = Reoffer::Flat;
        for (at, account, size) in self.mount_open_rows(i) {
            out =
                out.and(self.unmount_close_row(i, now, (at, account.as_ref()), size, except_mount));
        }
        out
    }

    /// [`Self::unmount_close_offer`] for one open row of the ledger (`at` its typed key), on the row's own engine:
    /// `Waits` while that engine is halted, its trade link is down or its account is stopped (the latch's re-offer's
    /// rule, [`Self::reoffer_row`]); else the quantity the book allows ([`Self::unmount_close_quantity`]) is sent
    /// through the latch's one sender ([`Self::send_mount_flatten`]: journaled write-ahead, attributed to the mount);
    /// with nothing to send, `InFlight` while a close is out on that symbol and side, else `Stalled`.
    ///
    /// How often: once per open row of a closing mount, per offer of its close.
    fn unmount_close_row(
        &mut self,
        i: usize,
        now: i64,
        (at, account): (
            vike_model::InstrumentKey,
            Option<&vike_model::accounts::account_keys::AccountLabel>,
        ),
        size: f64,
        except_mount: Option<usize>,
    ) -> Reoffer {
        let vike_model::InstrumentKey { venue, symbol } = at;
        let engine_index = self.mount_row_engine(i, venue, account);
        if self.engine(engine_index).trading_state == TradingState::Halted
            || self.execution_link_is_down(self.engine(engine_index).route_key)
            || self.is_retired(engine_index)
        {
            return Reoffer::Waits;
        }
        let side = vike_model::closing_side(size);
        let (qty, in_flight) = self.unmount_close_quantity(
            i,
            (venue, account),
            symbol.as_str(),
            side,
            size.abs(),
            except_mount,
        );
        if qty <= 1e-12 {
            return if in_flight > 1e-12 { Reoffer::InFlight } else { Reoffer::Stalled };
        }
        self.send_mount_flatten(i, now, (at, account), side, qty);
        Reoffer::Sent(qty)
    }

    /// [`Self::reoffer_mount_flatten`] for one open row of the ledger (`at` its typed key), on the row's own engine.
    ///
    /// How often: once per open row of a latched mount, per [`Self::reoffer_mount_flatten`].
    fn reoffer_row(
        &mut self,
        i: usize,
        now: i64,
        (at, account): (
            vike_model::InstrumentKey,
            Option<&vike_model::accounts::account_keys::AccountLabel>,
        ),
        size: f64,
    ) -> Reoffer {
        let vike_model::InstrumentKey { venue, symbol } = at;
        let engine_index = self.mount_row_engine(i, venue, account);
        if self.engine(engine_index).trading_state == TradingState::Halted
            || self.execution_link_is_down(self.engine(engine_index).route_key)
        {
            return Reoffer::Waits;
        }
        let side = vike_model::closing_side(size);
        let qty = self.reoffer_quantity(i, (venue, account), symbol.as_str(), side, size.abs());
        if qty <= 1e-12 {
            // a close is out (the first flatten, the margin call's, an operator's): wait for it
            return Reoffer::InFlight;
        }
        if self.cold.mount_reoffer_said.insert(i) {
            tracing::warn!(
                target: "vike_core::risk_clock",
                mount = i,
                %venue,
                %symbol,
                size,
                "a latched mount still holds a position with no close in flight: its flatten is offered again"
            );
            self.say_risk(NoteCoreRisk::MountFlattenOfferedAgain {
                mount: i,
                venue,
                symbol,
                size,
                qty,
            });
        }
        self.send_mount_flatten(i, now, (at, account), side, qty);
        self.hot.dirty = true;
        Reoffer::Sent(qty)
    }

    /// Latch ONE mount liquidate-only after a budget breach (steal/core-per-mount-budget): set its
    /// fire-once `mount_latched` flag, cancel EXACTLY its own resting orders (its attributed order client ids —
    /// so a sibling mount on the same symbol is untouched), and — when its loss action is `Flatten` — submit
    /// a reduce-only MARKET to close its attributed net position, journaled write-ahead exactly like
    /// a margin-call liquidation (same [`vike_journal::JournalRecord::MarginCallLiquidate`] shape +
    /// replay contract: replay re-applies it as a `Submit`, re-minting the same order client id — so a
    /// budget-flatten session replays deterministically like a margin-call one). This NEVER touches
    /// `engine.trading_state` — that is the ACCOUNT-wide drawdown/HALT latch; this is scoped to one
    /// mount so every other mount keeps trading. Cold path (per breach, off the fold).
    ///
    /// How often: once per mount budget breached: a mount latches once.
    pub(crate) fn latch_mount(&mut self, i: usize, now: i64, loss: f64, notional: f64) {
        self.hot.mount_latched[i] = true;
        let vike_model::InstrumentKey { venue, symbol } = self.cold.mount_vs[i];
        let budget = self.cold.mount_budget[i];
        let rows = self.mount_open_rows(i);
        self.say_risk(NoteCoreRisk::MountBudgetLatched { mount: i, venue, symbol, loss, notional });
        // (1) cancel THIS mount's resting orders, scoped by its attributed order client ids (NOT a
        // (venue,symbol) MassCancel, which would also cancel a sibling mount's orders on the same
        // symbol). Terminal/unknown order client ids are no-ops in the engine's cancel path, so passing every
        // attributed order client id is safe. Replay-neutral like the GTD sweep's cancel: the venue's
        // authoritative `OrderCanceled` is journaled as its own `Ingest::Event` and replays
        // independently, so no cancel record is needed here. A CORE-HELD order (an emulated parent, a held
        // release, a held OTO leg) ends with no venue event, so the boundary writes a `Snapshot` after it
        // (`RARE_MOUNT_SNAP_DUE`), or a crash would restore it.
        let keys: Vec<OrderIdKey> = self
            .hot
            .orders
            // in their texts' order (`keys_where`): the latch's batch in one order, live and in replay, and the
            // journal order of what it ends is that sorted one
            .keys_where(|f| f.mount == Some(i));
        if !keys.is_empty() {
            // RISK-OFF, declared: the latch is fire-once, so a cancel a venue held back is never
            // re-offered and the mount stays liquidate-only with live orders out.
            self.apply_intent_with_cancel_intent(
                OrderIntent::CancelBatch(keys),
                now,
                OrderCancelIntent::RiskOff,
            );
            self.rare |= RARE_MOUNT_SNAP_DUE;
        }
        // (2) optional flatten of the mount's attributed net position, one reduce-only MARKET per open row
        // of its ledger, journaled write-ahead like the margin-call sweep (same shape + replay contract).
        // Skipped when flat.
        //
        // ⚠ CLAMPED to what the book still holds after the reduce-only orders already in flight
        // ([`Self::flatten_quantity`]): one clock sweep runs the margin call first, which has just released a
        // reduce-only close of its excess, and the gate nets in-flight reduce-only orders only against a
        // FLAT book (`Engine::cover_position_size_of_key`), so on a non-flat book it admits this one
        // too and the two add up to more than the position. A venue that sends `reduce_only` on the wire
        // trims the second; ig, fxcm, ibkr, ctrader and alpaca do not, and the position flips.
        if budget.is_some_and(|b| b.loss_action == vike_model::MountLossAction::Flatten) {
            for (at, account, size) in rows {
                let vike_model::InstrumentKey { venue, symbol } = at;
                let side = vike_model::closing_side(size);
                let want = size.abs();
                let qty = self.flatten_quantity(
                    i,
                    (venue, account.as_ref()),
                    symbol.as_str(),
                    side,
                    want,
                );
                if qty < want {
                    let mount = i;
                    self.say_risk(if qty > 1e-12 {
                        NoteCoreRisk::MountFlattenClamped { mount, venue, symbol, want, qty }
                    } else {
                        NoteCoreRisk::MountFlattenSkipped { mount, venue, symbol, want, qty }
                    });
                }
                self.send_mount_flatten(i, now, (at, account.as_ref()), side, qty);
            }
        }
        self.hot.dirty = true;
        // The mount's status reads `MountBudgetLatch` (its engine's is untouched).
        self.refresh_status();
    }

    /// Release the reduce-only MARKET flatten of one row of latched mount `i` for `qty` (nothing when `qty`
    /// is not positive), journaled write-ahead and attributed to the mount: the ONE sender of the latch's
    /// first flatten ([`Self::latch_mount`]), of a re-offered one ([`Self::reoffer_mount_flatten`]) and of the close
    /// of a mount closing for its unmount ([`Self::unmount_close_row`]) and of a paper share's four-bar close
    /// (`moment.rs`'s `close_bars_missing`), so
    /// they cannot differ in what they journal or how they route. `at` is the row's typed key: the order names
    /// its venue and symbol as they are, no text read. Returns the numbers of the orders it sent, which the four-bar
    /// close has its paper book fill.
    ///
    /// How often: once per open row of a mount as it latches, per row a re-offer sends, per row a closing mount's
    /// offer sends and per row a four-bar close sends.
    pub(crate) fn send_mount_flatten(
        &mut self,
        i: usize,
        now: i64,
        (at, account): (
            vike_model::InstrumentKey,
            Option<&vike_model::accounts::account_keys::AccountLabel>,
        ),
        side: i32,
        qty: f64,
    ) -> Vec<OrderCoreId> {
        let mut sent = Vec::new();
        if qty > 1e-12 {
            // A row of ANOTHER account of the venue (decision 0293) is closed on that account's engine, named on the
            // order; every other row on the mount's route.
            let engine_index = self.mount_row_engine(i, at.venue, account);
            let route = if account.is_some() {
                EngineRoute::Engine(engine_index)
            } else {
                EngineRoute::Mount(i)
            };
            let req = OrderRequest {
                order_client_id: OrderIdKey::EMPTY,
                venue: at.venue,
                account: account.cloned(),
                symbol: at.symbol,
                side,
                qty,
                order_type: vike_model::OrderType::Market,
                reduce_only: true,
                timestamp: now,
                ..Default::default()
            };
            // …and the ACCOUNT (journal v16, §9 item 12): the latched mount's own engine, which is
            // the book this flatten closes. `mount_id` says WHOSE loss it is; this says WHICH of an
            // exchange's accounts holds it — two different questions, and a multi-account venue is
            // where they stop having one answer. Resolved before the journal borrow.
            let rk = self.journal_route_key(engine_index, req.venue);
            if let Some(j) = self.cold.journal.get_mut() {
                // Stamp the OWNING mount id (journal v14). Without it this record is
                // indistinguishable on disk from the account-wide margin-call sweep's, and
                // `vike_journal::fold::fold_order_client_id_mounts`, which rebuilds attribution FROM the journal, has no
                // owner to credit: after a restart this flatten's fill would book into the RESIDUAL row
                // instead of the mount whose budget breach caused it, so that mount's ledger would come
                // back under-reporting the very loss the latch exists to bound. The in-memory
                // `own_order_client_id` write below is the other half.
                let mid = self.hot.mount_ids.slot(i);
                j.append_margin_call_liquidate(now, &req, Some(mid), rk).expect("journal append");
                self.cold.journaled_since_snap += 1;
            }
            // Attribute the flatten back to the mount so its own fill folds the ledger flat (and
            // realizes the loss). The send (`send_close`) mints + submits; its follow-on `MintedSubmit` ties
            // the order client id for a reader of the journal, exactly as the margin-call path does.
            // ⚠ `EngineRoute::Mount(i)` — the LATCHED MOUNT's own engine. Everything else in this
            // function is already mount-scoped (the attributed order client ids it cancels, the attributed
            // size it closes, the mount id it stamps on the journal record); a flatten routed by the
            // payload's venue would send a labelled mount's reduce-only close to the venue's DEFAULT
            // account, leaving the position the latch exists to bound wide open and opening an unwanted
            // one beside it. Routing it by the mount is also what keeps the `OrderFacts::mount` attribution
            // below honest — the fill has to come back through the engine that holds the position.
            // What rests that would open the opposite side once this fills goes first, if it can go (D6): the
            // latched mount's own alone (decision 0249: every other mount keeps trading).
            let (flat_order_client_ids, numbers) = self.send_close(
                engine_index,
                req,
                (route, Some(i)),
                OrderCancelIntent::Unspecified,
                now,
            );
            // by number: the submit's numbers are its returned orders', by position (`lower_strategy_with`'s rule). A
            // test-build check of the rule.
            debug_assert!(
                numbers.len() >= flat_order_client_ids.len(),
                "every order a latch's flatten returns is numbered"
            );
            for &order in numbers.iter().take(flat_order_client_ids.len()) {
                self.own_order_client_id(order, i, None);
                sent.push(order);
            }
        }
        self.hot.dirty = true;
        sent
    }
}
