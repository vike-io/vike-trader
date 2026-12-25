//! **The account drawdown latch's judgement** (decision 0322; the latch is audit exec#4, its currency groups decision
//! 0183 item 13, its paper rule decision 0285's amendment, its held books decision 0305's amendment).
//!
//! The latch folds a high-water mark of the node's OWN curve, `capital base + own PnL` per currency group, and when the
//! drop from it exceeds the threshold it puts the node in liquidate-only. Figures in, verdict out:
//!
//! * the CALLER (`crates/vike-core/src/runtime/watchdog/risk.rs`'s `sweep_drawdown_latch`) gathers one [`Member`] per
//!   engine, in routing order, then one per book a restart held, and one [`WalletFacts`] per engine; it asks [`armed`]
//!   and [`nothing_to_judge`], lets [`DrawdownLatch::adopt`] pick the wallets that become capital bases and writes them,
//!   then hands everything to [`DrawdownLatch::judge`];
//! * this module folds the peaks, decides who waits for a wallet, and answers [`LatchEvent`]s in the order the notes
//!   are said;
//! * the caller APPLIES them: raises the trading state, says every line (the ring's notes, the WARN) and publishes the
//!   groups it reads back through [`DrawdownLatch::groups`].
//!
//! A currency is a [`Symbol`] (the empty one is the dollar group). The first group's slot is unkeyed: it is the group of
//! whatever `first` the caller names, engine 0's, every sweep.
//!
//! ⚠ **Behind the codegen fence** (`crates/vike-risk/tests/codegen_fence.rs`): every fn is `#[inline(never)]` and
//! non-generic, the rows are plain pub fields, and the latch's state is boxed behind a private trait, so a field added
//! here moves no caller's layout and an edit here moves no caller's codegen. The only field a caller reads directly is
//! [`DrawdownLatch::publishes`].

use std::collections::{BTreeMap, BTreeSet};

use vike_marketdata::Symbol;
use vike_math::summation::compensated_sum;
use vike_math::time_series::drawdown_fraction;

/// How long the latch leaves a non-dollar group unjudged while a demo or live engine of it has not reported its first
/// wallet ([`DrawdownLatch::judge`]'s wallet wait), in event-clock ms. Measured on the CI box (2026-10-27): a hot activation
/// of FXCM's EUR demo had its first balance 70 to 90 s later; the first reconcile pass is at most a minute after the
/// start and a failed pass is retried one interval (a minute by default) on, so five minutes covers three passes. Past
/// it the engine is read as one that never gets a balance (a venue with no reconcile) and its group is judged on the
/// configured seed, as it was before the wait existed.
pub const ADOPT_WAIT_MS: i64 = 300_000;

/// **One term of a currency group's curve, as the rule sees it**: an engine (by routing index, primary first) or a book a
/// restart held for its account's join. Plain fields, no methods (the codegen fence).
#[derive(Debug, Clone, Copy)]
pub struct Member {
    /// Its currency group (the engine's ledger currency; the empty symbol is the dollar group).
    pub currency: Symbol,
    /// Its capital base: the engine's seed slot, or the held book's seed (its adopted wallet in a non-dollar group).
    pub seed: f64,
    /// Its own PnL (realized − commissions + funding + unrealized), valued at the price its [`crate::basis::CurvePrice`] names;
    /// read only when the member is in the curve.
    pub pnl: f64,
    /// Whether the latch has a price to value it at: `false` for an engine on another network than its feed
    /// ([`crate::basis::CurvePrice::Unpriced`]) and for a held book off its network. An unpriced member is out of the
    /// curve, its seed and its PnL together (a constant property, so the high-water mark stays coherent).
    pub priced: bool,
    /// It STATES the `paper` tier (an engine nobody told its tier is not paper: the protective side).
    pub stated_paper: bool,
    /// Its price feed dials another network than it trades on ([`crate::basis::network_differs`]).
    pub off_network: bool,
    /// A placeholder engine: an account that did not start holds no capital and no book, and is in no group.
    pub placeholder: bool,
}

/// **One engine's wallet as the latch adopts it and waits for it**, one row per engine in routing order (the row's index
/// IS the engine's index). Plain fields, no methods.
#[derive(Debug, Clone, Copy)]
pub struct WalletFacts {
    /// Its currency group.
    pub currency: Symbol,
    /// Its seed slot now: an adoption moves its group's peak by `wallet − seed`.
    pub seed: f64,
    /// The wallet its account reported (`Account::balance`).
    pub wallet: f64,
    /// The account's balance is the venue's (`BalanceMode::Authoritative`), not a figure folded from fills.
    pub authoritative: bool,
    /// The engine runs at the `paper` tier: a simulated book has no wallet to wait for, its seed IS its capital.
    pub seed_paper: bool,
    /// A stopped engine (decision 0169): its successor states the capital, so it adopts nothing and waits for nothing.
    pub retired: bool,
}

/// **What a judgement found, in the order the caller says it** ([`DrawdownLatch::judge`]). The caller says each as a
/// note of its own catalog id (vike-core's `NoteCoreRisk`), so a reader tells a TRIP from a wallet wait by the id, never
/// by a word. Plain fields, no methods.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LatchEvent {
    /// Engine `engine` of the non-dollar group `group` has not reported its wallet yet: the group is not judged until it
    /// is adopted, for at most [`ADOPT_WAIT_MS`]. Said once per engine.
    WalletWaits { group: Symbol, engine: usize },
    /// The wait ran out: the group is judged on the configured seed from now on (a WARN too). Said once per engine.
    WalletWaitOver { group: Symbol, engine: usize },
    /// The group's high-water mark is not positive, so no drawdown fraction exists and an armed threshold protects
    /// nothing. Said once per latch and group. `group` names the group only on a node of several.
    Disarmed { group: Option<Symbol>, base: f64 },
    /// The group's drop from its high-water mark exceeds the threshold: the caller raises the node to liquidate-only.
    /// `drawdown` is a fraction. `group` names the group only on a node of several.
    Tripped { group: Option<Symbol>, peak: f64, curve: f64, base: f64, pnl: f64, drawdown: f64 },
}

/// **What an account's join does to its group's high-water mark** ([`peak_on_join`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeakMove {
    /// The first demo or live engine joins a group of paper engines alone: the group's curve becomes its own, so the
    /// paper peak is no peak of it, and the next judgement takes it again.
    Forget,
    /// The capital base grows by the joining seed, and so does the peak (an addition is not a new high).
    Shift,
    /// A paper engine joins a group that holds a demo or live one: its seed is not in the curve.
    Keep,
}

/// **The curve's terms** ([`terms`]): the group of `first`'s `(capital base, own PnL)` and, for each OTHER group, the
/// same pair under its currency, in first-seen order. `foreign` is EMPTY, and never allocated, when every member is in
/// the first group.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawdownTerms {
    pub base: f64,
    pub pnl: f64,
    pub foreign: Vec<(Symbol, f64, f64)>,
}

/// **One group as the latch last measured it** ([`DrawdownLatch::groups`]). `currency` is `None` for the first slot
/// (unkeyed: the caller's `first`), `Some` for every other; `peak` is `None` until the group is judged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupView {
    pub currency: Option<Symbol>,
    pub peak: Option<f64>,
    pub curve: f64,
    pub base: f64,
    pub disarmed_noted: bool,
}

/// **Whether a threshold arms the latch**: `<= 0.0` (and NaN) is the disabled sentinel, which judges nothing and folds
/// nothing.
#[inline(never)]
pub fn armed(threshold: f64) -> bool {
    threshold > 0.0
}

/// **Whether there is no capital to judge**: every engine is a placeholder (no account has joined yet) and every book a
/// restart held is off its network (or there is none). Its zero base would say DISARMED once and park the first
/// group's peak at 0 for the first account to shift.
#[inline(never)]
pub fn nothing_to_judge(all_placeholders: bool, every_held_off_network: bool) -> bool {
    all_placeholders && every_held_off_network
}

/// **The wallet that becomes a NON-dollar account's capital base, when there is one** (decision 0183 item 13, amended):
/// its group is not the dollar one, its balance is the venue's, and the balance is a positive finite number. The
/// dollar group never adopts: its seeds are its capital by design, so a shared demo wallet can never swamp the node's
/// own book.
#[inline(never)]
pub fn adoptable_wallet(currency: Symbol, authoritative: bool, wallet: f64) -> Option<f64> {
    (currency != Symbol::default() && authoritative && wallet.is_finite() && wallet > 0.0)
        .then_some(wallet)
}

/// **Whether `m` makes its group a REAL one** (a demo or live engine or held book, a stopped one included: its booked
/// PnL stays in the curve): it does not state `paper`, is on its own network and is no placeholder.
#[inline(never)]
pub fn makes_real(m: &Member) -> bool {
    !m.stated_paper && !m.off_network && !m.placeholder
}

/// **Whether a seed is in its group's curve** (decision 0285's amendment of 2026-11-16): a demo or live one always, a
/// stated paper one only in a group of paper engines alone (`group_real` false), because the one paper balance of
/// 100,000 must never be the base a real account is judged against.
#[inline(never)]
pub fn seed_counts(stated_paper: bool, group_real: bool) -> bool {
    !stated_paper || !group_real
}

/// **Whether `m` is in its group's curve**, `group_real` whether that group holds a real member ([`group_has_real`]):
/// no placeholder, priced, and its seed counts ([`seed_counts`]).
#[inline(never)]
pub fn in_curve(m: &Member, group_real: bool) -> bool {
    !m.placeholder && m.priced && seed_counts(m.stated_paper, group_real)
}

/// **Whether the group `currency` holds a member that makes it real** ([`makes_real`]): its curve is then its real
/// members' alone.
#[inline(never)]
pub fn group_has_real(members: &[Member], currency: Symbol) -> bool {
    members.iter().any(|m| m.currency == currency && makes_real(m))
}

/// **What an account's join does to its group's peak** (`new_real`: the joining engine does not state paper;
/// `group_real`: the group held a real member before it joined).
#[inline(never)]
pub fn peak_on_join(new_real: bool, group_real: bool) -> PeakMove {
    if new_real && !group_real {
        PeakMove::Forget
    } else if new_real || !group_real {
        PeakMove::Shift
    } else {
        PeakMove::Keep
    }
}

/// **The curve's terms, exactly as the latch folds them**: `compensated_sum` of the seeds, then of the PnLs, of the
/// members [`in_curve`] of each group, in slice order (engines in routing order, then held books): the fold law and
/// order the published capital base and PnL use, so the number the latch acts on and the number an alert reads are
/// bit-identical. `first`'s group first; every other group in the order a non-placeholder member of it first appears.
#[inline(never)]
pub fn terms(first: Symbol, members: &[Member]) -> DrawdownTerms {
    let mixed = members.iter().any(|m| !m.placeholder && m.currency != first);
    let (base, pnl) = sums(members, first);
    let mut foreign = Vec::new();
    if mixed {
        let mut seen = vec![first];
        for m in members.iter().filter(|m| !m.placeholder) {
            if seen.contains(&m.currency) {
                continue;
            }
            seen.push(m.currency);
            let (base, pnl) = sums(members, m.currency);
            foreign.push((m.currency, base, pnl));
        }
    }
    DrawdownTerms { base, pnl, foreign }
}

/// `(capital base, own PnL)` of the group `currency`.
#[inline(never)]
fn sums(members: &[Member], currency: Symbol) -> (f64, f64) {
    let real = group_has_real(members, currency);
    let member = |m: &&Member| m.currency == currency && in_curve(m, real);
    (
        compensated_sum(members.iter().filter(member).map(|m| m.seed)),
        compensated_sum(members.iter().filter(member).map(|m| m.pnl)),
    )
}

/// The latch's state behind [`DrawdownLatch`]: private, so its vtable and its drop glue are made in this crate and a
/// new field moves no caller's layout.
trait State {
    fn latch(&self) -> &Latch;
    fn latch_mut(&mut self) -> &mut Latch;
}

/// Everything the latch keeps between sweeps. Core-local, never serialized: across a restart the peak re-seeds at
/// `max(base, curve)`, which forgives no loss below the configured capital.
#[derive(Default)]
struct Latch {
    /// The first group's slot (unkeyed).
    first: GroupState,
    /// Every other group, in the order it was first judged.
    foreign: Vec<(Symbol, GroupState)>,
    /// The engines (by routing index) whose seed slot holds the wallet they adopted: "adopted" means exactly
    /// membership here, once per engine (a later deposit must not move the base).
    adopted: BTreeSet<usize>,
    /// The engines found waiting for their first wallet, and since when.
    waits: BTreeMap<usize, WalletWait>,
}

impl State for Latch {
    #[inline(never)]
    fn latch(&self) -> &Latch {
        self
    }

    #[inline(never)]
    fn latch_mut(&mut self) -> &mut Latch {
        self
    }
}

/// One group's high-water mark, its DISARMED guard, and the base and curve its last judgement measured.
#[derive(Debug, Default, Clone, Copy)]
struct GroupState {
    peak: Option<f64>,
    disarmed_noted: bool,
    curve: f64,
    base: f64,
}

/// One engine's wait for its first wallet.
#[derive(Debug, Clone, Copy)]
struct WalletWait {
    /// The event clock of the judgement that first found the engine waiting.
    since_ms: i64,
    /// The wait ran out and the caller said so: the group is judged on the seed from then on.
    gave_up: bool,
}

/// What one judgement reads beside a group's terms.
struct Sweep<'a> {
    first: Symbol,
    wallets: &'a [WalletFacts],
    active: bool,
    threshold: f64,
    now_ms: i64,
}

/// **The drawdown latch** (module doc): its high-water marks per currency group, the wallets it adopted and the waits for
/// them. Nothing allocated until the first judgement or adoption: a core that never sweeps (every replay core, the
/// bench) allocates nothing.
pub struct DrawdownLatch {
    /// Whether the first group has a high-water mark: what the caller's publish asks before it builds the group view.
    /// Set by a judgement, cleared by [`Self::forget_peak`] of the first group; [`Self::shift_peak`] never changes it.
    pub publishes: bool,
    state: Option<Box<dyn State + Send>>,
}

impl Default for DrawdownLatch {
    #[inline(never)]
    fn default() -> Self {
        DrawdownLatch::new()
    }
}

impl DrawdownLatch {
    /// No peak, no wallet adopted, nothing allocated.
    #[inline(never)]
    pub fn new() -> Self {
        DrawdownLatch { publishes: false, state: None }
    }

    /// The state, when an earlier call made it.
    #[inline(never)]
    fn made(&self) -> Option<&Latch> {
        self.state.as_ref().map(|s| s.latch())
    }

    /// The state, when an earlier call made it, to write.
    #[inline(never)]
    fn made_mut(&mut self) -> Option<&mut Latch> {
        self.state.as_mut().map(|s| s.latch_mut())
    }

    /// The state, made at the first write that needs it.
    #[inline(never)]
    fn make(&mut self) -> &mut Latch {
        self.state.get_or_insert_with(|| Box::new(Latch::default())).latch_mut()
    }

    /// **Adopt the wallets that become capital bases** ([`adoptable_wallet`]), once per engine and never a stopped
    /// one's: each adopted engine is pushed to `out` (cleared first) as `(engine, wallet)` for the caller to write into
    /// its seed slot, and its group's peak moves by `wallet − seed` (an addition is not a new high,
    /// [`Self::shift_peak`]). A node of dollar engines runs a loop of compares and allocates nothing.
    ///
    /// Residual, fail-safe: after a restart the engine's own PnL resumes from its snapshot on top of a wallet that
    /// already holds it, which moves the base and the peak by that PnL and trips earlier, never later.
    #[inline(never)]
    pub fn adopt(&mut self, first: Symbol, wallets: &[WalletFacts], out: &mut Vec<(usize, f64)>) {
        out.clear();
        for (engine, w) in wallets.iter().enumerate() {
            let Some(wallet) = adoptable_wallet(w.currency, w.authoritative, w.wallet) else {
                continue;
            };
            if w.retired || self.adopted(engine) {
                continue;
            }
            let latch = self.make();
            latch.adopted.insert(engine);
            shift(latch, first, w.currency, wallet - w.seed);
            out.push((engine, wallet));
        }
    }

    /// **Judge every currency group** (the caller asked [`armed`] and [`nothing_to_judge`] first, and adopted the
    /// wallets): [`terms`] over `members`, then per group in order (`first`'s, then each other in first-seen order):
    ///
    /// 1. store its base and curve (what [`Self::groups`] reads back);
    /// 2. ⚠ skip it while a demo or live engine of a NON-dollar group waits for its wallet (`wallets`, one row per
    ///    engine; at most [`ADOPT_WAIT_MS`] of `now_ms`, the engines' event clock), saying each wait's start and end
    ///    once: its base is still the placeholder seed, and judging a 250 EUR loss on a 50,000 EUR wallet against 1000
    ///    trips the node;
    /// 3. fold the high-water mark, seeded at `max(base, curve)` (a restart resumes underwater without forgiving a
    ///    loss); a fresh peak is zero drawdown;
    /// 4. only when `active` (the node's state, read once by the caller, so a group that trips does not silence the
    ///    groups after it): a non-positive peak is [`LatchEvent::Disarmed`] once, and a drop past `threshold` is
    ///    [`LatchEvent::Tripped`].
    ///
    /// The latch NEVER un-latches: it only ever asks to raise the state. Events are pushed to `events` in the order the
    /// caller says them; a group is named in them only on a node of several.
    #[inline(never)]
    pub fn judge(
        &mut self,
        first: Symbol,
        members: &[Member],
        wallets: &[WalletFacts],
        active: bool,
        threshold: f64,
        now_ms: i64,
        events: &mut Vec<LatchEvent>,
    ) {
        let terms = terms(first, members);
        let mixed = !terms.foreign.is_empty();
        let sweep = Sweep { first, wallets, active, threshold, now_ms };
        let latch = self.make();
        judge_group(latch, None, mixed.then_some(first), (terms.base, terms.pnl), &sweep, events);
        for &(currency, base, pnl) in &terms.foreign {
            let k = match latch.foreign.iter().position(|(c, _)| *c == currency) {
                Some(k) => k,
                None => {
                    latch.foreign.push((currency, GroupState::default()));
                    latch.foreign.len() - 1
                }
            };
            judge_group(latch, Some(k), Some(currency), (base, pnl), &sweep, events);
        }
        let publishes = latch.first.peak.is_some();
        self.publishes = publishes;
    }

    /// Move the high-water mark of the group `currency` by `delta`, when the group has one: a seed that joins or leaves
    /// the capital base moves the peak with it (an addition is not a new high, a restart is not a drawdown). `first`'s
    /// group is the first slot; a group the latch has not judged yet has none.
    #[inline(never)]
    pub fn shift_peak(&mut self, first: Symbol, currency: Symbol, delta: f64) {
        if let Some(latch) = self.made_mut() {
            shift(latch, first, currency, delta);
        }
    }

    /// Forget the high-water mark of the group `currency`: the next judgement takes it again at `max(base, curve)`. For a
    /// group whose curve becomes another set of engines ([`PeakMove::Forget`]).
    #[inline(never)]
    pub fn forget_peak(&mut self, first: Symbol, currency: Symbol) {
        let Some(latch) = self.made_mut() else { return };
        if let Some(peak) = peak_of(latch, first, currency) {
            *peak = None;
        }
        let publishes = latch.first.peak.is_some();
        self.publishes = publishes;
    }

    /// **Every group as the latch last measured it**, into `out` (cleared first): the first slot always first (no peak
    /// and zeros before the first judgement), then every other group in the order it was first judged.
    #[inline(never)]
    pub fn groups(&self, out: &mut Vec<GroupView>) {
        out.clear();
        let Some(latch) = self.made() else {
            out.push(view(None, &GroupState::default()));
            return;
        };
        out.push(view(None, &latch.first));
        for (currency, g) in &latch.foreign {
            out.push(view(Some(*currency), g));
        }
    }

    /// Whether a judgement or an adoption has made the latch's state. Without one, [`Self::groups`] holds only the
    /// unjudged first slot, so a caller that publishes judged groups alone can skip it and allocate nothing.
    #[inline(never)]
    pub fn has_state(&self) -> bool {
        self.state.is_some()
    }

    /// Whether engine `engine` has adopted its wallet.
    #[inline(never)]
    pub fn adopted(&self, engine: usize) -> bool {
        self.made().is_some_and(|l| l.adopted.contains(&engine))
    }

    /// Engine `engine`'s wait for its wallet: `(since_ms, gave_up)`, `None` when it never waited.
    #[inline(never)]
    pub fn wait_of(&self, engine: usize) -> Option<(i64, bool)> {
        self.made().and_then(|l| l.waits.get(&engine)).map(|w| (w.since_ms, w.gave_up))
    }

    /// Set the first group's high-water mark, as a test arranges a latch that already swept.
    #[cfg(feature = "test-support")]
    #[inline(never)]
    pub fn set_first_peak(&mut self, peak: Option<f64>) {
        self.make().first.peak = peak;
        self.publishes = peak.is_some();
    }
}

/// The slot `slot` names: the first group's for `None`, `foreign[k]`'s for `Some(k)`.
#[inline(never)]
fn group_mut(latch: &mut Latch, slot: Option<usize>) -> &mut GroupState {
    match slot {
        None => &mut latch.first,
        Some(k) => &mut latch.foreign[k].1,
    }
}

/// The high-water mark of the group `currency`, `None` for a group the latch has not judged.
#[inline(never)]
fn peak_of(latch: &mut Latch, first: Symbol, currency: Symbol) -> Option<&mut Option<f64>> {
    if currency == first {
        Some(&mut latch.first.peak)
    } else {
        latch.foreign.iter_mut().find(|(c, _)| *c == currency).map(|(_, g)| &mut g.peak)
    }
}

/// [`DrawdownLatch::shift_peak`] on a made state.
#[inline(never)]
fn shift(latch: &mut Latch, first: Symbol, currency: Symbol, delta: f64) {
    if let Some(Some(peak)) = peak_of(latch, first, currency) {
        *peak += delta;
    }
}

/// A group's published view.
#[inline(never)]
fn view(currency: Option<Symbol>, g: &GroupState) -> GroupView {
    GroupView {
        currency,
        peak: g.peak,
        curve: g.curve,
        base: g.base,
        disarmed_noted: g.disarmed_noted,
    }
}

/// One currency group's turn in [`DrawdownLatch::judge`]: store its terms, then (unless it waits for a wallet) fold its
/// high-water mark and judge its drop. `slot` is `None` for the first group; `label` names the group in the events
/// (`Some` only on a node of several), and the group's key is `label`, else `first`.
#[inline(never)]
fn judge_group(
    latch: &mut Latch,
    slot: Option<usize>,
    label: Option<Symbol>,
    (base, pnl): (f64, f64),
    sweep: &Sweep<'_>,
    events: &mut Vec<LatchEvent>,
) {
    let curve = base + pnl;
    let g = group_mut(latch, slot);
    (g.base, g.curve) = (base, curve);
    if awaits_wallet(latch, label.unwrap_or(sweep.first), sweep, events) {
        return;
    }
    let g = group_mut(latch, slot);
    // Seed the HWM at `max(base, curve)`: a restart resumes underwater and forgives no loss below the capital.
    let peak = *g.peak.get_or_insert(if curve > base { curve } else { base });
    if curve > peak {
        g.peak = Some(curve);
        return; // a fresh peak: zero drawdown, and (if already latched) never un-latch
    }
    if !sweep.active {
        return;
    }
    let Some(drawdown) = drawdown_fraction(peak, curve) else {
        // A non-positive HWM: no fraction exists, so an armed threshold protects nothing. Said ONCE per group.
        if !g.disarmed_noted {
            g.disarmed_noted = true;
            events.push(LatchEvent::Disarmed { group: label, base });
        }
        return;
    };
    if drawdown > sweep.threshold {
        events.push(LatchEvent::Tripped { group: label, peak, curve, base, pnl, drawdown });
    }
}

/// **Whether the latch must NOT judge the group `currency` yet**, because the base it would judge it on is a
/// placeholder: a demo or live engine of a non-dollar group (not paper, not stopped) that has not adopted its wallet
/// waits, for at most [`ADOPT_WAIT_MS`] from the first judgement that found it so; the start and the end of each wait are
/// events. The dollar group never waits.
#[inline(never)]
fn awaits_wallet(
    latch: &mut Latch,
    currency: Symbol,
    sweep: &Sweep<'_>,
    events: &mut Vec<LatchEvent>,
) -> bool {
    if currency == Symbol::default() {
        return false;
    }
    let mut waiting = false;
    for (engine, w) in sweep.wallets.iter().enumerate() {
        if w.currency != currency || w.seed_paper || latch.adopted.contains(&engine) || w.retired {
            continue;
        }
        let first = !latch.waits.contains_key(&engine);
        let wait = latch
            .waits
            .entry(engine)
            .or_insert(WalletWait { since_ms: sweep.now_ms, gave_up: false });
        let over = sweep.now_ms.saturating_sub(wait.since_ms) >= ADOPT_WAIT_MS;
        let newly_over = over && !wait.gave_up;
        wait.gave_up |= over;
        waiting |= !over;
        if !(first || newly_over) {
            continue;
        }
        events.push(if over {
            LatchEvent::WalletWaitOver { group: currency, engine }
        } else {
            LatchEvent::WalletWaits { group: currency, engine }
        });
    }
    waiting
}
