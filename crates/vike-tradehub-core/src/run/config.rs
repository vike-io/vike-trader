//! Mount configuration: the strategy-free `MountPlacement` every mount builder takes, and the static commission
//! lane a maker's break-even floor is armed from.

#[cfg(doc)]
use vike_core::{Mount, spawn_core};
#[cfg(doc)]
use vike_paper::ExecutionClientPaper;

#[cfg(doc)]
use super::paper::build_paper_strategy_core_with;
#[cfg(doc)]
use super::sink::TickBarSynthesizer;

/// The STRATEGY-FREE mount: everything [`spawn_core`] needs to place ANY strategy on a
/// `(venue, symbol, interval)` series and price its paper fills, with no strategy knob in it, so
/// any boxed `Strategy<LiveBroker> + Send` gets the identical mount.
///
/// ⚠ No strategy's opinion lives here: a maker's knobs are its own params table (the spread maker
/// file's `SpreadMaker::from_params` over a `vike_market_making::SpreadMakerPreset`), and a hand-built
/// `MountPlacement` states its paper equity and price grid ([`Self::new`]) rather than inheriting a
/// maker's opinion of how much an asset needs.
#[derive(Clone, Debug)]
pub struct MountPlacement {
    /// The venue, read once from its word where the mount entered (a profile's row, `to_mount_spec` in
    /// `vike-tradehub`); also the paper client's + engine's venue.
    pub venue: vike_model::Venue,
    /// the mount SYMBOL: the instrument the strategy trades.
    pub symbol: String,
    /// **WHICH ACCOUNT of [`Self::venue`] this mount trades on.** `None` is the venue's DEFAULT
    /// account: the same engine, `route_key` (the bare venue id) and `LIVE-<route_key>.lock`.
    /// `Some(label)` routes orders AND `OrderBroker` reads (position / equity / multiplier / lot size) to
    /// that account's engine, and [`Self::symbol`] is the symbol it is armed on
    /// (`crate::account_symbols_for`).
    ///
    /// ⚠ **A named account that is not ARMED must never fall through to the default one.** The root
    /// checks it against the SAME `crate::venue_account_arming` the fan-out selects with and DROPS
    /// the mount with an error naming venue, account and strategy; `vike_core`'s `assemble_core`
    /// panics on a named account with no engine, the backstop no future root can reach past.
    pub account: Option<vike_model::accounts::account_keys::AccountLabel>,
    /// The mounted bar-series interval, read once from its word where the mount entered (a profile's row,
    /// `to_mount_spec` in `vike-tradehub`). A synthesizing venue's [`TickBarSynthesizer`] window is its width
    /// (`BarInterval::step_ms`): the one spelling of the bar width (`mount.interval_ms` is retired).
    pub interval: vike_marketdata::interval::BarInterval,
    /// The venue PRICE GRID of [`Self::symbol`]: the step the mount's feed sizes its L2 book on and,
    /// on a maker mount, the grid the maker quotes on (one number, so the two cannot disagree). A
    /// mount fact like [`Self::interval`]; nothing in this crate reads it.
    pub tick_size: f64,
    /// Optional CROSS-SYMBOL underlying the strategy WATCHES
    /// ([`Mount::underlying_symbol`]); `None` ⇒ no routing.
    pub underlying_symbol: Option<String>,
    /// Optional explicit mount id ([`Mount::controller_id`]); `None` ⇒
    /// `{venue}__{symbol}__{interval}`. REQUIRED when two mounts share one triple: `assemble_core`
    /// PANICS on a duplicate rather than silently sharing durable state.
    pub controller_id: Option<String>,
    /// Opt-in ADDITIONAL symbols this mount may trade and read ([`Mount::symbols`]).
    ///
    /// The STRATEGY declares them ([`Self::declare_strategy_legs`] over `vike_model::Strategy::symbols`,
    /// called by the daemon when it resolves the mount); a profile declares none, so EMPTY on every
    /// mount whose strategy trades its own symbol alone. A paper rehearsal gives each leg a book of
    /// its own ([`build_paper_strategy_core_with`]): a single-book [`ExecutionClientPaper`] stamps
    /// its own symbol on every fill and would book both legs under one.
    pub legs: Vec<vike_core::MountLeg>,
    /// paper account seed (equity), and the paper fill-cost scalars.
    pub seed_cash: f64,
    pub slippage: f64,
    pub maker_commission: f64,
    pub taker_commission: f64,
    /// **The costs the mounted STRATEGY states** (decision 0327): its cost params read by the backtest's grammar
    /// (`vike_fills::costs::costs_of` over its `[strategy.params]` and what its file states), which price its paper
    /// book (`vike_fills::costs::commission_schedule_of` and `crate::paper_terms`'s `with_slippage`: the commission they
    /// state, else the venue's commission table by the symbol's kept row, else none; the slippage they state, else none).
    /// `None` (every builder here, a mount whose strategy is not known yet) is the kept row's schedule and no slippage.
    /// The root resolves it and refuses a start whose mounts on one paper account
    /// state different costs.
    pub costs: Option<vike_model::Costs>,
    /// The strategy file's header declares optimistic quotes (`[strategy] quotes_maker`): on a paper book a
    /// tagged limit fills by the maker law when the run part states no `[exchange.quotes]`, as a backtest of the file
    /// does (`vike_paper::exchange_terms`). `false` (every builder here) is the ordinary limit law.
    pub quotes_maker: bool,
    /// The mount's STRATEGY CODE ([`Mount::order_client_id_code`], decision 0270), which the composition root reads
    /// out of the settings store; `None` (every builder here) mints `0000`.
    pub order_client_id_code: Option<vike_model::orders::client_id::OrderClientIdStrategyCode>,
    /// The strategy FILE the mounted strategy was built from and the sha256 of the bytes the composition
    /// root read, which every builder names to the core (`vike_core::CoreConfig::mount_strategy_files`,
    /// `MountPlacement::name_strategy_file`) so it is journaled as the mount opens; `None` (every builder
    /// here) journals nothing.
    pub strategy_file: Option<vike_journal::JournalStrategyFile>,
    /// The strategy file's header declares `fill = "close"` (decision 0285's amendment of 2026-11-16): on a
    /// paper engine the orders it places on a bar fill at that bar's close (`vike_core::CoreConfig::mount_fills_at_close`,
    /// named with the file by `MountPlacement::name_strategy_file`). `false` (every builder here, and
    /// `next_open`) has them wait for the next bar's first price.
    pub fill_at_close: bool,
}

/// **The ONE paper starting balance** (the owner's ruling of 2026-11-16): every `paper` account starts at 100,000 in
/// its account's money, whatever the venue, polymarket included. An account-row paper engine of the live node starts
/// on it ([`engine_seed`]), and a mount whose profile states no `seed_cash` is seeded with it.
pub const PAPER_SEED_CASH: f64 = 100_000.0;

/// **The equity `engine` starts on**: [`PAPER_SEED_CASH`] for an engine that states the `paper` tier, else `seed_cash`
/// (a `demo` or `live` account's figure, which its venue's balance replaces at its first reconcile pass).
#[must_use]
pub fn engine_seed<C: vike_execution::ExecutionClient>(
    engine: &vike_execution::Engine<C>,
    seed_cash: f64,
) -> f64 {
    if engine.stated_tier() == Some(vike_model::AccountTier::Paper) {
        PAPER_SEED_CASH
    } else {
        seed_cash
    }
}

impl MountPlacement {
    /// Declare what the mounted strategy trades beside this mount's own symbol
    /// (`vike_model::Strategy::symbols`) as legs on this mount's venue: a blank, the own symbol and a
    /// repeat declare nothing. The node admits each into the venue engine and the core routes an
    /// order naming one there, refusing every other symbol. The rule is `vike_core`'s
    /// [`vike_core::MountLeg::declare_strategy_legs`], which a runtime mount declares through too.
    ///
    /// # Errors
    /// A leg the control door writes another way (the C-D4 follow-up: `ethusdt.s` is `ETHUSDT.S` on
    /// bybit), in the rule's words (`vike_core::RefusalCoreMount`'s, which the profile door shows); no leg is
    /// declared then.
    pub fn declare_strategy_legs(&mut self, symbols: Vec<String>) -> Result<(), String> {
        vike_core::MountLeg::declare_strategy_legs(
            &mut self.legs,
            self.venue,
            &self.symbol,
            symbols,
        )
        .map_err(|refusal| refusal.to_string())
    }

    /// A mount of `(venue, symbol)` on the `1m` series (a `60_000` ms window), with `seed_cash` of
    /// paper equity and the venue price grid `tick_size`; the paper fill costs come from the
    /// venue's commission registry (`paper_client_for`: zero slippage, no flat commission, no strategy costs), the default
    /// account, no underlying, no explicit id, no leg and no strategy code.
    #[must_use]
    pub fn new(
        venue: vike_model::Venue,
        symbol: impl Into<String>,
        seed_cash: f64,
        tick_size: f64,
    ) -> Self {
        MountPlacement {
            venue,
            symbol: symbol.into(),
            account: None,
            interval: vike_marketdata::interval::BarInterval::Time {
                count: 1,
                unit: vike_marketdata::interval::TimeUnit::Minute,
            },
            tick_size,
            underlying_symbol: None,
            controller_id: None,
            legs: Vec::new(),
            seed_cash,
            slippage: 0.0,
            maker_commission: 0.0,
            taker_commission: 0.0,
            costs: None,
            quotes_maker: false,
            order_client_id_code: None,
            strategy_file: None,
            fill_at_close: false,
        }
    }

    /// Name [`Self::strategy_file`] in `files` (`vike_core::CoreConfig::mount_strategy_files`) under the
    /// mount id the core keys this mount by, so the core journals the file as the mount opens, and, when
    /// the file declares `fill = "close"` ([`Self::fill_at_close`]), the id in `closes`
    /// (`vike_core::CoreConfig::mount_fills_at_close`). Nothing for a mount that states neither.
    pub(crate) fn name_strategy_file(
        &self,
        files: &mut std::collections::HashMap<
            vike_model::MountId,
            vike_journal::JournalStrategyFile,
        >,
        closes: &mut std::collections::HashSet<vike_model::MountId>,
    ) {
        if self.strategy_file.is_none() && !self.fill_at_close {
            return;
        }
        // the mount's text, interned once here: the core keys both maps by the id
        let mount_id = vike_model::MountId::new(&vike_model::mount_id_with(
            self.controller_id.as_deref(),
            self.venue.word(),
            &self.symbol,
            self.interval.word().as_str(),
        ));
        if self.fill_at_close {
            closes.insert(mount_id);
        }
        if let Some(file) = &self.strategy_file {
            files.insert(mount_id, file.clone());
        }
    }
}

/// The SINGLE-VENUE round-trip maker commission of `(venue, symbol)`'s STATIC commission schedule: what a maker's
/// break-even floor is armed from at mount (`vike_market_making::SpreadMakerPreset::commission_floor_arms`). The one
/// commission law (`crate::engine`'s `kept_commission_schedule`, the read `paper_client_for`'s paper book makes
/// too): what `costs` state, else the venue table's schedule for the symbol's KEPT row, so the floor and the
/// simulated fills read the SAME commission. `costs` is a PAPER mount's (its book charges what its profile states,
/// a zero included, and the floor prices that); `None` for a demo or live mount, whose venue charges what it
/// charges. A symbol with no kept row and nothing stated has no schedule: no floor.
///
/// ⚠ It LOGS, because a commission nobody could name must not look like a commission of zero:
/// [`vike_model::commission_round_trip_maker`] refuses by SHAPE (`Free` FX/CFD, ibkr per-share,
/// polymarket's `p(1−p)`, deribit's premium cap) with `None`, which arms no floor. So once, at
/// mount: armed at `info`, unarmed at `warn` naming venue, symbol and shape. It says nothing of a MISSING kept row:
/// that line is the book's or the engine's build's (`crate::engine`'s `warn_commission_row_missing`).
///
/// ⚠ The rate is the STATIC registry row. That is the whole answer for a PAPER mount, which has no
/// venue account to report a rate; a LIVE mount starts from it and is re-armed at its account's own
/// resolved rate once the engine has read it (`vike_market_making::commission_floor_rearm` through a mount's
/// [`crate::CommissionRearm`], [`crate::build_live_multi_strategy_core_armed`]), the rate
/// `crate::resolve_commission_schedule` prefers.
pub fn commission_round_trip_maker_for(
    venue: &str,
    symbol: &str,
    costs: Option<&vike_model::Costs>,
) -> Option<f64> {
    let (schedule, _) = crate::engine::kept_commission_schedule(venue, symbol, costs);
    let schedule = schedule.unwrap_or(vike_model::CommissionSchedule::Free);
    match vike_model::commission_round_trip_maker(schedule) {
        Some(rate) => {
            tracing::info!(
                venue,
                symbol,
                ?schedule,
                round_trip_commission_bps = rate * 1e4,
                "maker break-even floor ARMED: a quote narrower than ½·commission·mid will not be posted"
            );
            Some(rate)
        }
        None => {
            tracing::warn!(
                venue,
                symbol,
                ?schedule,
                "maker break-even floor NOT armed: this venue's commission shape has no flat fraction of \
                 price, so nothing here can say what a round trip costs. The maker will quote \
                 WITHOUT a break-even floor — this is an absent bar, NOT a zero commission."
            );
            None
        }
    }
}
