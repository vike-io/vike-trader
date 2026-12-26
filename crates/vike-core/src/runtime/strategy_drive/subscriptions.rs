//! The audience rule: which mounts a market message reaches. The role is three files: this page (its contract,
//! `Audience` and `MountHeard`), `crates/vike-core/src/runtime/hot/subscriptions.rs` (a series' rank in a moment,
//! `series_rank`) and `crates/vike-core/src/runtime/cold/subscriptions.rs` (the rule's asks, `mount_hears`, and the
//! tables built from it).
//!
//! This file is the ONE place that says who hears what. Every other strategy lane (the closed bar,
//! feed status, flow, the underlying mark, the cross-venue reference quote, a params update) asks
//! [`CoreThread::mount_hears`] with its own [`Audience`] and acts on a `true`; the per-message tick
//! lane reads a table built from this same rule (decision 0110,
//! `docs/decisions/0110-no-general-message-bus-the-core-routes-strategies-through-one-subscription-index.md`),
//! so no two lanes can disagree about the audience of a message. The rule compares KEYS, never text: a lane asks
//! with its message's [`vike_model::InstrumentKey`] (and a typed interval), read once at its door, against the
//! mounts' names typed once where the mounts change ([`MountHeard`]) and each declared leg's symbol handle
//! (`MountLeg::symbol_key`, interned where the leg is declared).
//!
//! Not this rule: which mount OWNS a fill or an order event. That is not a subscription at all: the
//! mount that MINTED the order hears it
//! (`crates/vike-core/src/runtime/cold/broker_drain.rs`'s `mount_for_order`), and an event
//! no mount minted reaches none (decision 0116). Do not unify the two laws.
//!
//! **The tick table** ([`CoreThread::rebuild_tick_audience`], read through
//! [`CoreThread::tick_audience_of`]) is an instrument's typed key → the slots that hear a tick about that pair.
//! It holds nothing the rule has not said `true` to (bar a slot a hook panic leaves empty, below), and of those it
//! holds a mount whose strategy hears no quote, trade or book (`vike_model::StrategyHears::TICKS`) only until that mount
//! starts (its first tick starts it and tells its status without stepping it; `start_mount` rebuilds the table),
//! and it is rebuilt wherever the rule's inputs
//! (`mounts`, `mount_symbols`, `any_mount_multi`) change after assembly: at the end of
//! `crates/vike-core/src/runtime/cold/assemble.rs`'s `assemble_core` and LAST in
//! `crates/vike-core/src/runtime/cold/mount_runtime.rs`'s `recompute_mount_gates`, which both runtime
//! mount and unmount end in. ⚠ A new writer of those fields that skips the rebuild leaves a mount
//! DEAF to its ticks (or hearing another's) with nothing failing: end it in `recompute_mount_gates`.
//! A strategy hook's take/restore of its own slot is not such a write: it changes no membership.
//! ⚠ The one case where the table lists a slot the rule rejects is a hook that PANICS: it unwinds
//! between `mounts[index].take()` and the restore, `crates/vike-core/src/runtime/hot/run_loop.rs`'s
//! `handle` catches it and enters safe-state, the core keeps dispatching, and the slot stays `None`
//! with NO rebuild. The tick lane's `is_some()` re-check on every listed slot is what keeps that
//! stale entry harmless (without it the next tick on the pair would panic in `step_mount_on_tick`
//! and every mount listed after the empty slot would go deaf): do not remove it.
//!
//! Why a table for this lane alone: it is per market message, and the table saves about 5 ns per
//! NON-hearing mount per message (decision 0110's measurement); the rarer lanes scan with the rule.
//!
//! A lane keeps its own loop shape, and that is not this file's business: the bar lane walks the slot
//! indices and the tick lane walks its table's slot list (a step needs `&mut self`, and collecting
//! would allocate per message), the rarer lanes collect the matching slots first, and the params lane
//! resolves ONE addressee
//! (`crates/vike-core/src/runtime/cold/hooks.rs`'s `params_target`: the mount its `mount_id`
//! names, else the sole mount on the series, and a refusal when the series is shared). The rule only
//! answers "does slot `index` hear it".

/// Which lane is asking, and so which rule decides whether a mount is a message's audience. An interval rides
/// typed: the lane read it where its message entered.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Audience {
    /// A CLOSED bar of `(venue, symbol, interval)`: the mount's own symbol or a declared leg's, on
    /// the mount's venue, at the mount's interval.
    ///
    /// EVERY such mount, not the first: two mounts may share one series
    /// (`Mount::controller_id` exists to allow it), and a first-match lookup ran only the
    /// first mount's `on_bar` (bug D in `crates/vike-core/src/runtime/tests/multi_mount.rs`).
    /// Together with the series-symbol stamp in `crates/vike-core/src/runtime/hot/dispatch.rs`'s
    /// `BarClose` arm this is what lets a two-leg strategy receive both legs' bars and tell them
    /// apart by `bar.symbol`.
    Bar { interval: vike_marketdata::interval::BarInterval },
    /// A quote / trade / book of `(venue, symbol)`: the mount's own symbol or a declared leg's, on
    /// the mount's venue. Any interval: a tick belongs to no interval.
    ///
    /// ⚠ The MESSAGE's venue must be the mount's own, and a declared leg is matched by its SYMBOL
    /// ALONE: the leg's venue is ignored. So a message of a FOREIGN venue never arrives here, even for
    /// a leg declared on it (`MountLeg::at`), while a `sim` mount with a leg `at("X", "okx")` does hear
    /// `sim`'s own `X`. That is deliberate as to the first half: draining a foreign venue's tick would
    /// hand the strategy a broker whose drain series is the FOREIGN one, and a symbol-less tagged
    /// maker quote buffered there would resolve to, and be placed on, the wrong venue. Cross-venue
    /// touches ride [`Audience::Reference`], which drains on the mount's OWN series.
    Tick,
    /// Feed status or flow toxicity of `(venue, symbol)`: the mount's OWN pair only, at any
    /// interval (a 1m and a 5m mount on one symbol both hear the same feed-death signal). A declared
    /// leg is not consulted: the toxic tape's asset IS the mounted token.
    OwnPair,
    /// A params update addressed to `(venue, symbol, interval)`: the mount's own series exactly.
    /// No declared leg: a `ParamsUpdate` names one series. Only the update WITHOUT a `mount_id`
    /// asks (to find the sole mount on the series, or to find that it is shared); an addressed
    /// update finds its mount by id and asks to confirm the series matches.
    OwnSeries { interval: vike_marketdata::interval::BarInterval },
    /// An underlying mark of `(venue, symbol)`: mounts on that venue whose `underlying_symbol` is
    /// `symbol`, a DIFFERENT symbol from the one they trade.
    Underlying,
    /// A quote on a FOREIGN venue: mounts on another venue that declared `(symbol, venue)` as a leg
    /// (the xEMM reference-price lane). The `!=` on the venue makes this lane DISJOINT from
    /// [`Audience::Tick`], whose venue test is `==`, so one message never reaches one mount through
    /// both and nothing is dispatched twice.
    Reference,
}

/// A mount's names as the rule reads them ([`CoreThread::mount_hears`]), typed once where they change
/// ([`CoreThread::rebuild_mount_heard`]): its venue, its symbol's handle, its interval typed (`None`: a word no
/// `BarInterval` reads, so the mount hears no bar and no params update), its underlying's handle, and each declared
/// leg's symbol handle with whether the leg hears its symbol on the mount's venue (a leg named by an account of
/// ANOTHER venue hears none of it, decision 0293), in declaration order.
#[derive(Debug)]
pub(crate) struct MountHeard {
    pub(in crate::runtime) venue: vike_model::Venue,
    pub(in crate::runtime) symbol: vike_marketdata::Symbol,
    pub(in crate::runtime) interval: Option<vike_marketdata::interval::BarInterval>,
    pub(in crate::runtime) underlying: Option<vike_marketdata::Symbol>,
    pub(in crate::runtime) legs: Box<[(vike_marketdata::Symbol, bool)]>,
}

impl MountHeard {
    /// The bar interval the mount hears, its own (`None` for an interval word no `BarInterval` reads).
    pub(crate) fn interval(&self) -> Option<vike_marketdata::interval::BarInterval> {
        self.interval
    }

    /// The mount's own symbol, interned where the mounts changed.
    pub(crate) fn symbol(&self) -> vike_marketdata::Symbol {
        self.symbol
    }

    /// Whether a declared leg hears `symbol` on the mount's own venue: a leg named by an account of ANOTHER venue
    /// (decision 0293) is that venue's instrument; one of another account of the mount's own venue hears its venue's
    /// market like any leg there (a market is the venue's, not an account's).
    pub(in crate::runtime) fn leg_hears(&self, symbol: vike_marketdata::Symbol) -> bool {
        self.legs.iter().any(|&(leg, hears)| hears && leg == symbol)
    }
}
