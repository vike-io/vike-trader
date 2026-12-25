//! **Price trust: whether a risk sweep may price an engine, and at what** (decision 0322; the rule decision 0038's
//! neighbour states: never act on a number nobody can vouch for).
//!
//! The margin call, the mount budgets and the account drawdown latch all ask it, on either pass ([`RiskPass`]). Figures
//! in, verdict out: the caller gathers the engine's facts (its venue's place in the price-only set, whether it is
//! stopped, whether its feed dials another network, whether a marked position's price is past the age bound), asks
//! [`exempt`] and then [`SkipEpisodes::observe`], and turns the verdict into a price config of its own
//! ([`PriceBasis`], [`curve_price`]). The skip LINE (a note by its catalog id), the WARN beside it and the price configs
//! stay with the caller (`crates/vike-core/src/runtime/watchdog/risk.rs`'s `price_only_basis`): this module names no
//! price board, reads no clock and says nothing.
//!
//! ⚠ **Behind the codegen fence** (`crates/vike-risk/tests/codegen_fence.rs`): every fn is `#[inline(never)]` and
//! non-generic, and the episode state is boxed behind a private trait, so an edit here moves no caller's codegen.

use std::collections::BTreeMap;

use vike_model::AccountTier;

/// How many clock intervals a skipped engine must stay fresh before its skip EPISODE ends
/// ([`SkipEpisodes::recovering`]): a feed that gaps around the age bound is one episode, not one per gap. Three keeps a
/// gap every other sweep, or every third, in one episode, and costs nothing else: the hold only delays the SAYING of the
/// next outage, never the pricing of a fresh engine.
pub const RECOVERY_SWEEPS: i64 = 3;

/// Which sweep asks [`exempt`] and [`SkipEpisodes::observe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RiskPass {
    /// A closed bar: marks are fresh by construction, and a mounted engine is priced by the permissive price config
    /// exactly as before the clock covered it.
    Bar,
    /// The risk clock, every live engine: no bar vouches for a mark here, so the age bound does, for a mounted engine as
    /// for a price-only one.
    Clock,
}

/// Why an engine is out of the risk sweeps ([`PriceBasis::Skip`]): decided on by its variant, and it has no words. The
/// caller's skip line says the reason by its catalog id (vike-core's `NoteCoreRisk::SkipNetwork` and the `SkipStale*`
/// ids).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceOnlySkip {
    /// A position's mark is older than the price-only bound.
    Stale,
    /// Its book is another network's.
    Network,
}

/// How a risk sweep may price one engine ([`SkipEpisodes::observe`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceBasis {
    /// Not judged by the age bound: priced by the permissive price config, as it always was (a mounted engine on the
    /// closed-bar pass, a stopped one on either).
    Mounted,
    /// An engine with usable marks that the age bound judges: priced by the caller's age-bounded config (every rung
    /// capped at the bound, no stale fallback), so a rung past the bound is no price. The config is the caller's to
    /// build: this crate names no price board.
    Bounded,
    /// An engine the sweep must not act on, with the reason said.
    Skip(PriceOnlySkip),
}

/// How the DRAWDOWN LATCH values one engine's own PnL ([`curve_price`]): the latch, unlike the margin call, measures a
/// stale engine rather than skip it (owner ruling 2026-10-25), so it has four answers where [`PriceBasis`] has three.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurvePrice {
    /// A mounted engine on a closed bar: the permissive price config, the bar vouches for its marks.
    Live,
    /// A stale engine, or a stopped one: at the NEWEST price its board holds (the caller's last-known config).
    LastKnown,
    /// An engine the age bound judges and finds fresh: the age-bounded config.
    Bounded,
    /// An engine on another network than its feed: out of the curve, its seed and its PnL together.
    Unpriced,
}

/// **Whether the age bound leaves an engine out of the sweep's judgement** ([`PriceBasis::Mounted`] with nothing said): an
/// engine of a venue that is NOT in the price-only set, on a closed bar (the bar vouches for its marks) or stopped
/// (decision 0169: its board never moves again, so the bound would read it stale for ever). A price-only venue's engine
/// is never exempt.
///
/// ⚠ It runs BEFORE the network rule, so an exempt engine on another network than its feed is priced. Unreachable
/// today (a feed is named only for a price-only venue) and kept bit for bit.
#[inline(never)]
pub fn exempt(price_only_venue: bool, pass: RiskPass, retired: bool) -> bool {
    !price_only_venue && (pass == RiskPass::Bar || retired)
}

/// **Whether a book at `tier` trades a real network (`tier != Paper`) other than the one its venue's price-only feed
/// dials** (`feed`, `None` when the venue's feed names no tier): the mainnet-vs-testnet basis is phantom PnL that, with
/// leverage, can trip the account-wide drawdown latch. One rule for a running engine and a held book alike; the caller
/// looks the feed up.
#[inline(never)]
pub fn network_differs(tier: AccountTier, feed: Option<AccountTier>) -> bool {
    tier != AccountTier::Paper && feed.is_some_and(|f| f != tier)
}

/// **How the drawdown latch values an engine the sweep priced as `basis`** (`retired`: a stopped engine): a mounted
/// engine on a closed bar [`CurvePrice::Live`]; a STALE engine, and a stopped one, at its last known price
/// ([`CurvePrice::LastKnown`]: a quiet pump must not blind the node-wide latch, and a loss is never forgiven by stopping
/// the account); a fresh one the bound judged [`CurvePrice::Bounded`]; one on another network
/// [`CurvePrice::Unpriced`].
#[inline(never)]
pub fn curve_price(basis: PriceBasis, retired: bool) -> CurvePrice {
    match basis {
        PriceBasis::Mounted if !retired => CurvePrice::Live,
        PriceBasis::Mounted | PriceBasis::Skip(PriceOnlySkip::Stale) => CurvePrice::LastKnown,
        PriceBasis::Bounded => CurvePrice::Bounded,
        PriceBasis::Skip(PriceOnlySkip::Network) => CurvePrice::Unpriced,
    }
}

/// The episode state behind [`SkipEpisodes`]: private, so its vtable and its drop glue are made in this crate and a new
/// field moves no caller's layout.
trait State {
    fn episodes(&self) -> &Episodes;
    fn episodes_mut(&mut self) -> &mut Episodes;
}

/// The engines skipped now and the hold-down of their episodes, by engine index.
#[derive(Default)]
struct Episodes {
    /// The engines the sweeps are SKIPPING right now, with the reason said.
    skipped: BTreeMap<usize, PriceOnlySkip>,
    /// The engine-clock instant (ms) of the first sweep that found a skipped engine fresh again.
    recovering: BTreeMap<usize, i64>,
}

impl State for Episodes {
    #[inline(never)]
    fn episodes(&self) -> &Episodes {
        self
    }

    #[inline(never)]
    fn episodes_mut(&mut self) -> &mut Episodes {
        self
    }
}

/// **A skip is said ONCE per episode, not at every sweep**: which engines are skipped and why, and the hold-down that
/// ends an episode. Empty, and never allocated, until the first skip: a core with no age bound, or whose engines stay
/// fresh, allocates nothing.
pub struct SkipEpisodes {
    state: Option<Box<dyn State + Send>>,
}

impl Default for SkipEpisodes {
    #[inline(never)]
    fn default() -> Self {
        SkipEpisodes::new()
    }
}

impl SkipEpisodes {
    /// No engine skipped, nothing allocated.
    #[inline(never)]
    pub fn new() -> Self {
        SkipEpisodes { state: None }
    }

    /// The state, when an earlier skip made it.
    #[inline(never)]
    fn made(&mut self) -> Option<&mut Episodes> {
        self.state.as_mut().map(|s| s.episodes_mut())
    }

    /// The state, made at the first skip.
    #[inline(never)]
    fn make(&mut self) -> &mut Episodes {
        self.state.get_or_insert_with(|| Box::new(Episodes::default())).episodes_mut()
    }

    /// **How a sweep may price engine `engine`, and whether the caller says the skip now** (`true` only when the engine
    /// enters a skip or its reason changes). The caller asked [`exempt`] first (an exempt engine is
    /// [`PriceBasis::Mounted`] and never reaches here) and gathered: `retired` (a stopped engine), `off_network`
    /// ([`network_differs`] for the engine), `stale` (an open position's mark is past the age bound; the caller reads it
    /// only for a running engine on its own network, as before), `now_ms` (the engine's own event clock) and `tick_ms`
    /// (the risk clock's interval).
    ///
    /// * A STOPPED engine on its own network is [`PriceBasis::Mounted`] and forgets its episode: it is not a dead pump,
    ///   it is valued at its last known price by everything that still asks, without a skip line.
    /// * Otherwise [`PriceOnlySkip::Network`] when `off_network`, else [`PriceOnlySkip::Stale`] when `stale`, else
    ///   [`PriceBasis::Bounded`].
    /// * **THE HOLD-DOWN on the recovered side of an episode.** An episode ends only after the engine has stayed fresh
    ///   for [`RECOVERY_SWEEPS`] clock intervals (`tick_ms × RECOVERY_SWEEPS` since the first fresh sweep), checked on
    ///   both sides, so a quiet spell with no sweep between a fresh observation and a stale one is judged by the time
    ///   that passed, and a feed that flips at the bound is ONE episode. A stale sweep starts the hold-down over. Only
    ///   the SAYING waits: a fresh engine is [`PriceBasis::Bounded`] at once.
    #[inline(never)]
    pub fn observe(
        &mut self,
        engine: usize,
        retired: bool,
        off_network: bool,
        stale: bool,
        now_ms: i64,
        tick_ms: i64,
    ) -> (PriceBasis, bool) {
        if retired && !off_network {
            if let Some(e) = self.made() {
                e.skipped.remove(&engine);
                e.recovering.remove(&engine);
            }
            return (PriceBasis::Mounted, false);
        }
        let reason = if off_network {
            Some(PriceOnlySkip::Network)
        } else if stale {
            Some(PriceOnlySkip::Stale)
        } else {
            None
        };
        let hold = tick_ms.saturating_mul(RECOVERY_SWEEPS);
        if let Some(e) = self.made()
            && let Some(&since) = e.recovering.get(&engine)
            && now_ms.saturating_sub(since) >= hold
        {
            e.recovering.remove(&engine);
            e.skipped.remove(&engine);
        }
        let Some(reason) = reason else {
            if let Some(e) = self.made()
                && e.skipped.contains_key(&engine)
            {
                let since = *e.recovering.entry(engine).or_insert(now_ms);
                if now_ms.saturating_sub(since) >= hold {
                    e.recovering.remove(&engine);
                    e.skipped.remove(&engine);
                }
            }
            return (PriceBasis::Bounded, false);
        };
        let e = self.make();
        e.recovering.remove(&engine); // stale again: the hold-down starts over
        let say = e.skipped.insert(engine, reason) != Some(reason);
        (PriceBasis::Skip(reason), say)
    }

    /// The reason engine `engine` is skipped now, `None` when it is not (or its episode ended).
    #[inline(never)]
    pub fn skipped(&self, engine: usize) -> Option<PriceOnlySkip> {
        self.state.as_ref().and_then(|s| s.episodes().skipped.get(&engine).copied())
    }

    /// The instant of the first fresh sweep of engine `engine`'s held-open episode, `None` when it is not recovering.
    #[inline(never)]
    pub fn recovering(&self, engine: usize) -> Option<i64> {
        self.state.as_ref().and_then(|s| s.episodes().recovering.get(&engine).copied())
    }
}
