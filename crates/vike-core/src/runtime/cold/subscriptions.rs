//! COLD: the audience rule's asks and its tables' rebuilds: `mount_hears` (the rarer lanes and the tables' builders
//! ask it; a bar and a tick read the tables), the mounts' typed names (`rebuild_mount_heard`), the tick table
//! (`rebuild_tick_audience`, `tick_audience_of`) and the bar table's rows (`bar_hearer`, `bar_hearer_row`,
//! `resolve_bar_audience`, `declared_rank`). The role's contract and its types:
//! `crates/vike-core/src/runtime/strategy_drive/subscriptions.rs`; a series' rank in a moment:
//! `crates/vike-core/src/runtime/hot/subscriptions.rs`.

use std::collections::HashMap;

use super::*;
use crate::runtime::strategy_drive::subscriptions::{Audience, MountHeard};

impl<C: ExecutionClient> CoreThread<C> {
    /// Type every slot's names ([`CoreCold::mount_heard`]) as the mounts stand.
    ///
    /// How often: once per rebuild of the tick table and once per rebuild of the mounts' numbers
    /// ([`Self::rebuild_tick_audience`], `rebuild_mount_numbers`).
    #[cold]
    pub(crate) fn rebuild_mount_heard(&mut self) {
        let heard = (0..self.hot.mounts.len()).map(|index| {
            let m = self.hot.mounts[index].as_ref()?;
            let legs = self.hot.mount_symbols[index].iter().map(|l| {
                let hears = !(l.names_an_account() && l.venue != Some(m.venue));
                (l.symbol_key, hears)
            });
            Some(MountHeard {
                venue: m.venue,
                symbol: vike_marketdata::Symbol::new(&m.symbol),
                interval: vike_marketdata::interval::BarInterval::from_word(&m.interval),
                underlying: m.underlying_symbol.as_deref().map(vike_marketdata::Symbol::new),
                legs: legs.collect(),
            })
        });
        self.cold.mount_heard = heard.collect();
    }

    /// Does mount slot `index` hear a message about `key` on this lane? `false` for a tombstoned slot. THE rule:
    /// every strategy lane asks it, and the tick and bar lanes' tables are built from it, so no two lanes can disagree
    /// about who hears what. It compares keys, never text: the message's venue byte and symbol handle (and its
    /// interval, typed) against the slot's [`MountHeard`], and for [`Audience::Reference`] each declared leg's
    /// `MountLeg::symbol_key` and venue. A lane whose message carries text reads it once at its door (`cold/hooks.rs`),
    /// where a word no venue has names no mount.
    ///
    /// `RARE_MOUNT_MULTI` (clear for every runtime that declares no leg) keeps the declared-leg arm
    /// from being evaluated at all. [`Audience::Reference`] does not consult it: its callers are gated on
    /// `RARE_MOUNT_REF` instead.
    ///
    /// `#[inline]`: each lane asks with ONE audience, so its call site folds the `match` away (the bar table's
    /// planning asks it once per mount per series).
    ///
    /// How often: once per slot per message on the rarer strategy lanes (feed status, flow, an underlying mark, a
    /// reference quote, a params update: `hooks.rs`), once per slot per input asked (`input_is_main`, `input_only`),
    /// and once per slot per candidate where the tick and bar tables are built ([`Self::rebuild_tick_audience`],
    /// [`Self::resolve_bar_audience`]); never per bar or per tick, which read the tables.
    #[inline]
    pub(crate) fn mount_hears(
        &self,
        index: usize,
        key: vike_model::InstrumentKey,
        audience: Audience,
    ) -> bool {
        if self.hot.mounts[index].is_none() {
            return false;
        }
        let Some(h) = self.cold.mount_heard.get(index).and_then(Option::as_ref) else {
            return false;
        };
        let multi = self.rare & RARE_MOUNT_MULTI != 0;
        match audience {
            Audience::Bar { interval } => {
                h.venue == key.venue
                    && h.interval == Some(interval)
                    && (h.symbol == key.symbol || (multi && h.leg_hears(key.symbol)))
            }
            Audience::Tick => {
                h.venue == key.venue
                    && (h.symbol == key.symbol || (multi && h.leg_hears(key.symbol)))
            }
            Audience::OwnPair => h.venue == key.venue && h.symbol == key.symbol,
            Audience::OwnSeries { interval } => {
                h.venue == key.venue && h.symbol == key.symbol && h.interval == Some(interval)
            }
            Audience::Underlying => h.venue == key.venue && h.underlying == Some(key.symbol),
            Audience::Reference => {
                h.venue != key.venue
                    && self.hot.mount_symbols[index]
                        .iter()
                        .any(|l| l.symbol_key == key.symbol && l.venue == Some(key.venue))
            }
        }
    }

    /// Rebuild the tick lane's table (`CoreCold::tick_audience`) from [`Self::mount_hears`] with
    /// [`Audience::Tick`].
    ///
    /// For every LIVE slot, in ascending order, the CANDIDATE pairs are `(m.venue, m.symbol)` and
    /// `(m.venue, leg.symbol)` for each declared leg (the leg's own venue is not part of the key:
    /// the tick rule compares the MOUNT's venue). A candidate enters the table only when the rule
    /// says the slot hears it, so the table cannot hold what the rule rejects (`RARE_MOUNT_MULTI`
    /// included: the rule reads it, this does not). Every pair the rule accepts for a slot is one of
    /// its candidates, so the table misses nothing either. A slot enters a pair at most once (a leg
    /// naming the mount's own symbol, or two legs naming one symbol, must not step it twice), and
    /// slots are pushed in ascending order, so each list keeps mount order.
    ///
    /// COLD PATH (allocations fine). `recompute_mount_gates` calls it after `RARE_MOUNT_MULTI` is re-derived,
    /// since the rule reads it. It ends by dropping the tick rows' plans (`CoreThread::drop_tick_row_plans`):
    /// they hold copies of its rows.
    ///
    /// How often: once per assembly, per mount added or removed, and per mount started while the table lists a
    /// mount deaf to ticks (`assemble_core`, `recompute_mount_gates`, `start_mount`).
    pub(crate) fn rebuild_tick_audience(&mut self) {
        self.rebuild_mount_heard();
        let mut table: HashMap<vike_model::InstrumentKey, Vec<usize>> = HashMap::new();
        let mut starters = false;
        for index in 0..self.hot.mounts.len() {
            let Some(h) = self.cold.mount_heard.get(index).and_then(Option::as_ref) else {
                continue;
            };
            // A strategy that hears no quote, trade or book (`StrategyHears::TICKS`) is listed only until it starts: its
            // first tick starts it and tells its status (`step_mount_on_tick_as`), without stepping it, and
            // its start rebuilds this table without it (`start_mount`), so it costs a tick nothing from then on.
            if !self.hot.mounts[index]
                .as_ref()
                .is_some_and(|m| m.strategy.hears().any(vike_model::StrategyHears::TICKS))
            {
                if !self.hot.mount_policy.get(index).is_some_and(|p| !p.started) {
                    continue;
                }
                starters = true;
            }
            let candidates = std::iter::once(h.symbol).chain(h.legs.iter().map(|&(leg, _)| leg));
            for symbol in candidates {
                let key = vike_model::InstrumentKey { venue: h.venue, symbol };
                if !self.mount_hears(index, key, Audience::Tick) {
                    continue;
                }
                let slots = table.entry(key).or_default();
                if slots.last() != Some(&index) {
                    slots.push(index);
                }
            }
        }
        self.cold.tick_audience =
            table.into_iter().map(|(key, slots)| (key, Arc::<[usize]>::from(slots))).collect();
        self.cold.tick_starters = starters;
        // every tick row copied its audience out of this table: each resolves again at its next tick. Only
        // the tick rows read the table, so only their plans drop: moving the plan generation here, right
        // after `rebuild_mount_numbers` moved it, made every series resolve its plan again per runtime mount
        self.drop_tick_row_plans();
    }

    /// The slots that hear a tick about `(venue, symbol)`, in mount order; `None` when no live mount
    /// does. What a tick row copies at its plan (`runtime/tick_rows.rs`'s `TickRow::audience`): the tick
    /// lane reads the row, not this, per message.
    ///
    /// How often: once per tick row planned (`tick_row_now`); never per message.
    pub(crate) fn tick_audience_of(&self, key: vike_model::InstrumentKey) -> Option<Arc<[usize]>> {
        self.cold.tick_audience.get(&key).cloned()
    }

    /// **The `k`-th mount that hears series `id`'s closed bars**, in mount order, `None` past the last: the bar
    /// lane's table (`CoreHot::bar_audience`, by series id). Each series' row is [`Self::mount_hears`] with
    /// [`Audience::Bar`] asked of every slot ONCE (cold, at its first bar after a mount change;
    /// `rebuild_mount_numbers` clears the table, after what the rule reads moved), so a bar compares no name. Like the
    /// tick table it may list a slot a hook's panic emptied since: the caller skips an empty slot.
    ///
    /// How often: once per hearer per series where a plan or a moment's bookkeeping walks the bar table: a history
    /// run's plan (`run_plan`) and its start's check of the slots' sets (`refuse_run_sets`), a moment's start of its
    /// hearers (`start_moment_hearers`), and an opened moment's expected series and awaited inputs (`expected_series`,
    /// `awaited_input_mounts`); never per bar of a history run, which steps its plan's rows.
    #[inline]
    pub(crate) fn bar_hearer(&mut self, id: usize, k: usize) -> Option<usize> {
        if self.hot.bar_audience.get(id).is_none_or(Option::is_none) {
            self.resolve_bar_audience(id);
        }
        self.hot.bar_audience.get(id)?.as_ref()?.slots.get(k).copied()
    }

    /// Series `id`'s `k`-th hearer's step row at this plan generation, the row's step facts taken first: what a live
    /// step reads when its [`CoreHot::bar_audience`] row is not at the generation (`runtime/plans.rs`'s `BarRow`).
    ///
    /// How often: once per series row and plan generation a moment fold steps (`moment_steps`): the row's first step
    /// there, and its first after a writer moved the generation.
    #[cold]
    #[inline(never)]
    pub(crate) fn bar_hearer_row(
        &mut self,
        id: usize,
        k: usize,
    ) -> Option<super::super::plans::StepHearer> {
        if self.hot.bar_audience.get(id).is_none_or(Option::is_none) {
            self.resolve_bar_audience(id);
        }
        let slots = &self.hot.bar_audience.get(id)?.as_ref()?.slots;
        // sized exactly: a history run never takes these, so a row it folds allocates nothing more than its slots
        let steps: Box<[_]> = slots.iter().map(|&slot| self.step_hearer_now(slot)).collect();
        let (hearer, plan) = (steps.get(k).copied(), self.hot.plan_gen);
        let row = self.hot.bar_audience[id].as_mut()?;
        (row.at, row.steps) = (plan, steps);
        hearer
    }

    /// [`Self::bar_hearer`]'s row of series `id`, by the rule ([`Self::mount_hears`] with [`Audience::Bar`]: nothing
    /// compared as text; nothing for an id no series has), and its rank
    /// ([`Self::series_rank`]).
    ///
    /// How often: once per series whose row is not resolved: the first hearer or rank asked of it after a mount change
    /// cleared the table ([`Self::bar_hearer`], [`Self::bar_hearer_row`], [`Self::series_rank`]).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn resolve_bar_audience(&mut self, id: usize) {
        let Some((key, series)) = self.hot.bars.get_index(id) else { return };
        let (instrument, interval) = (series.key, key.interval);
        let hearers: Box<[usize]> = (0..self.hot.mounts.len())
            .filter(|&i| self.mount_hears(i, instrument, Audience::Bar { interval }))
            .collect();
        let rank = match hearers.first() {
            Some(&slot) => {
                let heard = self.cold.mount_heard.get(slot).and_then(Option::as_ref);
                let own = heard.is_some_and(|h| h.symbol == instrument.symbol);
                let leg = || heard?.legs.iter().position(|&(leg, _)| leg == instrument.symbol);
                let place = if own { Some(0) } else { leg().map(|k| k + 1) };
                (slot as u32, place.map_or(u32::MAX, |p| p as u32))
            }
            // a series no mount hears ranks by the first mount that DECLARES it (a leg on another venue: a history
            // run's joint moment folds it, decision 0307 as amended 2026-12-13), so P1 keeps the cross-section's order
            None => self.declared_rank(instrument, interval).unwrap_or((u32::MAX, id as u32)),
        };
        // grown once to every series filed so far, not once a series: a resize of 40-byte rows is a call, not inlined
        if self.hot.bar_audience.len() <= id {
            self.hot.bar_audience.resize_with(self.hot.bars.len().max(id + 1), || None);
        }
        // a live step takes its hearers' step facts at its first read (`bar_hearer_row`); a history run keeps its own
        self.hot.bar_audience[id] = Some(super::super::plans::BarRow {
            slots: hearers,
            at: u64::MAX,
            steps: Box::default(),
        });
        if self.cold.bar_rank.len() <= id {
            self.cold.bar_rank.resize(id + 1, (u32::MAX, u32::MAX));
        }
        self.cold.bar_rank[id] = rank;
    }

    /// The rank of the series of `instrument` at `interval` no mount hears, by the first mount that declares it as a leg
    /// at its interval (the mount's slot, `1 + k` its `k`-th leg), `None` when none does: [`Self::resolve_bar_audience`]'s,
    /// by typed keys (`MountLeg::symbol_key` and its venue), no text.
    ///
    /// How often: once per [`Self::resolve_bar_audience`] of a series no mount hears.
    fn declared_rank(
        &self,
        instrument: vike_model::InstrumentKey,
        interval: vike_marketdata::interval::BarInterval,
    ) -> Option<(u32, u32)> {
        (0..self.hot.mounts.len()).find_map(|slot| {
            let m = self.hot.mounts[slot].as_ref()?;
            if self.mount_interval(slot) != Some(interval) {
                return None;
            }
            let k = self.hot.mount_symbols[slot].iter().position(|leg| {
                leg.symbol_key == instrument.symbol
                    && leg.venue.unwrap_or(m.venue) == instrument.venue
            })?;
            Some((slot as u32, k as u32 + 1))
        })
    }
}
