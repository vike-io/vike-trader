//! The `[exchange]` table, how a simulated exchange executes an order: [`ProfileExchange`] (the fill and queue
//! models, the latencies, the in-bar rules, the quote law, the settlement source, the gates), with its two child
//! tables [`ProfileExchangeQuotes`] and [`ProfileExchangeResolution`]. Plain data, ONE type for both its readers
//! (decision 0327): a backtest profile's `[exchange]` (`vike_backtest::run::profile::ProfileBacktest::exchange`)
//! and the daemon run part's (`vike_config::ProfileRun::exchange`), which accepts only the keys the paper book
//! honours ([`PAPER_EXCHANGE_KEYS`], this module's one table of them). Each engine converts at its edge: the words a
//! key holds (`fill_model`, `queue_model`) become the engine's kinds there, and a resolution's winners file is read
//! there.
//!
//! ⚠ The FIRST paragraph of each field's doc is published verbatim into
//! `crates/vike-backtest/tests/fixtures/profile.json`, through the `JsonSchema` derive this crate's off-by-default
//! `profile-schema` feature adds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::InBarRules;

/// `[exchange]`: how the simulated exchange fills what the strategy sends.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ProfileExchange {
    #[serde(default)]
    pub snap_to_properties: bool,
    /// Opt-in ORDER latency (see `vike_fills::latency::LatencyModelKind`): a fixed entry-leg delay in MILLISECONDS on
    /// every strategy order action (place / modify / cancel). The maker's quotes, re-prices and
    /// pulls only reach the matching engine `order_latency_ms` after it decides them, so it cannot
    /// react within one tick — the missing clock skew that otherwise lets a maker enter and exit in
    /// the same instant. `0` (the default) = zero latency, byte-identical. TICK MODE ONLY (only
    /// `run_ticks` arms the latency gate; the bar lane and vector kernel never consult it).
    #[serde(default)]
    pub order_latency_ms: i64,
    /// Opt-in FILL-notification latency (the response leg, see `vike_fills::latency::LatencyModelKind`): a fixed delay in
    /// MILLISECONDS before the strategy LEARNS of a fill. The fill books at the real time (equity/PnL
    /// are exact), but the strategy-visible shadow position (`vike_model::OrderBroker::position`)
    /// does not advance until `fill_latency_ms` later — so a maker that polls its inventory cannot
    /// react (place its exit) inside that gap. Models the "time to realise you're filled" half of a
    /// real round-trip reaction. `0` (the default) = off, byte-identical. TICK MODE ONLY.
    #[serde(default)]
    pub fill_latency_ms: i64,
    /// Opt-in tick-lane fill-model override: `"l2book"` (the ONE accepted value; case-insensitive,
    /// like [`Self::queue_model`]) selects the depth-capped
    /// `vike_simulator::FillModelKind::L2Book` (a resting order fills only up to the DISPLAYED book
    /// depth; when the within-limit depth cannot cover its size it RESTS rather than filling size the
    /// market never showed), vs the default L1 spread-crossing `Tick` model (fills the full size at
    /// the quote). Absent ⇒ `Tick`, byte-identical. Any OTHER value is a fail-fast
    /// `HarnessError::Validation` at load (`ProfileExchange::fill_model_kind`, the mirror of the
    /// [`Self::queue_model`] rule) — a typo like `"l2_book"` must not silently select the
    /// optimistic `Tick` model and undo the depth-cap realism knob. TICK MODE ONLY. Pair with no
    /// slippage param (the book walk IS the slippage).
    #[serde(default)]
    pub fill_model: Option<String>,
    /// Stop-verb release timing (see `vike_simulator::StrategyEngineConfig::emulator_release_stops`).
    ///
    /// ⚠ The HARNESS default is `false`, matching `vike_simulator::StrategyEngineConfig::default()`: a fired
    /// conditional stop fills SAME-EVENT at the trigger oracle's price, the raw-engine legacy
    /// behaviour (the pinned backtest divergence, law-map A2). This field previously documented a
    /// harness default of `true` ("mirror-live") while reaching the engine through NEITHER
    /// `StrategyEngineConfig` construction site in `vike_backtest::run` — both end in
    /// `..Default::default()` — so every harness run was `false` in practice regardless of what a
    /// profile's TOML said or what this doc claimed. The default now agrees with what has always
    /// actually happened, and the field is now wired into BOTH construction sites, so an explicit
    /// `true` really does arm mirror-live release: a fired conditional stop converts to a resting
    /// MARKET child that fills the NEXT event, exactly as the live emulator's `OrderEmulationBook`
    /// does.
    ///
    /// Whether the harness SHOULD default to mirror-live (so a profile run's fill timing matches
    /// what the same order would do against a live venue) rather than the raw-engine default is a
    /// separate, still-open OWNER DECISION — this fix wires the knob and corrects the doc; it
    /// deliberately does not also flip live simulation behaviour as a side effect.
    #[cfg_attr(
        feature = "profile-schema",
        schemars(extend("x-default-function" = "default_emulator_release_stops"))
    )]
    #[serde(default = "default_emulator_release_stops")]
    pub emulator_release_stops: bool,
    /// Opt-in binary-resolution settlement (port backlog G6): builds the
    /// `vike_simulator::StrategyEngineConfig::resolution` source + `resolution_end_timestamp` the engine has always
    /// consumed. Absent (the default) = no settlement source, byte-identical.
    #[serde(default)]
    pub resolution: Option<ProfileExchangeResolution>,
    /// Opt-in QUEUE-POSITION fill model for the tick lane (see `vike_fills::queue_model::QueueModelKind`): a resting
    /// limit — INCLUDING a tagged MAKER quote — no longer fills the instant price touches it, but
    /// only once a taker TRADE has consumed the size AHEAD of it in the FIFO queue (seeded from the
    /// replayed L2 book's size at that price, or the last L1 quote, or [`Self::queue_seed_depth`]).
    /// This is the realistic passive-maker fill: a quote earns the spread only when flow actually
    /// hits it, with partial fills on the trade's excess over the front. Absent (the default) = the
    /// frozen simple-crossing fill (`fill_tagged`), byte-identical. TICK MODE ONLY — the queue lane
    /// is consulted exclusively by `run_ticks`, so a bar-mode profile setting it is rejected by
    /// `ProfileBacktest::validate` (the mirror of the `feed_latency` rule). Values (case-insensitive):
    /// `"risk_averse"` (the conservative bound — front shrinks only on hard evidence),
    /// `"prob_power"` / `"prob_power:N"` (probabilistic, `f(x)=x^N`, default `N=1`), `"prob_log"`.
    /// For a real maker backtest feed the TRADE tape (and, for true size-ahead seeding, the BOOK).
    #[serde(default)]
    pub queue_model: Option<String>,
    /// Fallback front-of-queue depth (in size units) seeded when neither the replayed L2 book nor an
    /// L1 quote gives a size at a resting order's price — see `vike_fills::queue_model::QueueModelKind`. Only consulted
    /// when [`Self::queue_model`] is set. Absent ⇒ `0.0` (a quote with no observed size-ahead fills
    /// on the first at-price trade).
    #[serde(default)]
    pub queue_seed_depth: Option<f64>,
    /// Minimum-hold floor in MS for the queued lane (`vike_simulator::StrategyEngineConfig::queue_min_hold_ms`): a
    /// position-reducing (closing) fill is deferred until this long after the position opened, so the
    /// backtest can't fabricate a sub-second maker round-trip. Only consulted when [`Self::queue_model`]
    /// is set. Absent ⇒ `0` (off). Calibrate from real MM flip times (Polymarket BTC-5m ≈ 2s p10).
    #[serde(default)]
    pub queue_min_hold_ms: Option<i64>,
    /// Admit a fill only when the shared cash pool can fund it. Default `false`, which is what
    /// every profile written before this key did.
    ///
    /// ⚠ It is a WHOLE-STEP MODE SWITCH, not a per-order check: `true` routes the bar step through
    /// `StrategyEngine::fill_step_gated` (the owning type is the ENGINE, not `OrderBrokerSimulator` — this
    /// doc named the wrong one) instead of the per-symbol `fill_pending` loop, and unconditionally
    /// DISABLES the granular sub-bar lane. Turning it on therefore changes fill granularity as
    /// well as admission.
    ///
    /// ⚠ BAR MODE ONLY, and `ProfileBacktest::validate` refuses it on a tick profile:
    /// `StrategyEngine::run` is its only reader and `run_ticks` never consults it.
    #[serde(default)]
    pub cash_gate: bool,
    /// Participation cap: the fraction of the EVENT's own volume any one fill may take. `None`
    /// (the default) means uncapped, which is what every profile did before this key — and which
    /// lets a backtest "trade" more than the market traded.
    ///
    /// ⚠ BOTH LANES, and the denominator is the lane's own event rather than a bar. This doc and
    /// its validation message both said "a bar's own volume", which is only half the surface:
    /// `StrategyEngine::fill_pending_tick` hands `event.volume` to the SAME
    /// `StrategyEngine::dispatch_fill` the bar lanes use, and on the tick path that `event` is the
    /// symbol's single just-arrived print. So in bar mode the cap is a fraction of a BAR (or of a
    /// sub-bar on the granular lane) and in tick mode a fraction of ONE PRINT — a far tighter
    /// constraint at the same number. Calibrate per lane; `0.05` does not mean the same thing in
    /// both.
    ///
    /// The paper book reads it too, from the daemon run part (`vike_paper::ExecutionClientPaper::with_volume_limit`):
    /// a fill on a bar takes at most this share of that bar's volume, a fill on a quote is never cut.
    #[serde(default)]
    pub volume_limit: Option<f64>,
    /// Defer an order that falls outside its symbol's trading session instead of filling it.
    /// Deferrals are already counted and already reach the report as
    /// `TradingRecordSimulator::session_deferrals`.
    ///
    /// ⚠ RULED (task 11 of the 2026-09-12 backtest-engine-cfg-exposure plan): this key exposes
    /// `vike_simulator::StrategyEngineConfig::session_gate` alone. `vike_simulator::StrategyEngineConfig::session_calendars` is
    /// `IndexMap<String, SessionCalendar>` and a profile can only name a calendar by STRING — with
    /// no by-name `SessionCalendar` constructor/lookup in this crate, a TOML `[engine.sessions]`
    /// table would parse and reach nothing. A per-symbol calendar table does not exist yet, and
    /// shipping the gate without one is still correct.
    ///
    /// ⚠ **What is NOT correct — and what this doc asserted until the whole-branch review — is
    /// that arming it without a calendar table is a silent no-op.** It is not. With no per-symbol
    /// override each symbol falls back to `vike_venues::session_for(default_venue)`, and
    /// `default_venue` is present on BOTH lanes far more often than "no override means
    /// always-open" implies: `vike_backtest::run::tick_replay::replay_ticks` assigns
    /// `config.params.default_venue` **unconditionally** (tick replay is single-venue), so a tick
    /// profile ALWAYS has one, and `vike_backtest::run::bar_engine_params` assigns it whenever
    /// [`Self::snap_to_properties`] is on. `vike_venues::session_for` then answers
    /// `vike_venues::session::FX_WEEK` — a real calendar excluding Fri 22:00 → Sun 21:00 UTC — for
    /// `dukascopy | oanda | ig | fxcm | ctrader`, `vike_venues::session::CRYPTO_24_7` for the
    /// crypto/prediction venues, and always-open for everything else (the mixed-asset venues,
    /// where venue alone cannot say).
    ///
    /// So: on an FX venue `session_gate = true` **defers fills today** and
    /// `TradingRecordSimulator::session_deferrals` is not `0`. It is a genuine no-op only where the
    /// resolved calendar is always-open — a crypto/mixed venue, or a bar profile with
    /// `snap_to_properties` off, which leaves `default_venue` `None`. Enabling it is a modelling
    /// choice about the venue's week, not a harmless flag.
    #[serde(default)]
    pub session_gate: bool,
    /// The simulator's in-bar fill rules ([`InBarRules`], whose doc is each rule's law): how one
    /// bar's walk meets the resting orders. Absent (the default) = every rule off, byte-identical to
    /// every profile written before this table. BAR MODE ONLY, refused on a tick profile and beside
    /// the shared-cash lane for the rules that walk a bar (`ProfileBacktest::validate`).
    ///
    /// ⚠ `fill_at_close` is not where a strategy says it fills at the close: its FILE's header does
    /// (`[strategy] fill = "close"`, read here and by the paper book, decision 0285's amendment of
    /// 2026-11-16, resolved by `vike_backtest`'s `in_bar_rules`). The key stays as the override of a run with no file
    /// (the strategy labs hand their rule through `ProfileStrategy::builder`): `true` fills at the
    /// close whatever the file says, `false` or absent leaves the file's word.
    #[serde(default)]
    pub in_bar: Option<InBarRules>,
    /// The law a TAGGED plain limit fills by ([`ProfileExchangeQuotes`]): `maker = true` is the simulator's
    /// maker law, `false` the ordinary limit law every other resting order fills by. Absent (the
    /// default) is what the strategy file's header declares (`[strategy] quotes_maker`: on for
    /// the makers that quoted on the simulator's maker lane), off for a file that declares nothing.
    /// Both lanes. The realism stamp names the law the run used (`exchange.quotes`).
    #[serde(default)]
    pub quotes: Option<ProfileExchangeQuotes>,
}

/// `[exchange.quotes]`: which law a tagged plain limit fills by
/// (`vike_simulator::StrategyEngineConfig::quotes_maker`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ProfileExchangeQuotes {
    /// `true`: a limit placed by tag, neither reduce-only nor triggered, fills by the MAKER LAW, in its
    /// own pass, whole at the touch, outside the volume cap, the fill-time caps, the in-bar rules and
    /// the staleness wait, and its end reaches no order-event hook; `false`: by the ordinary limit law.
    /// Untagged orders and every other kind keep their law either way.
    pub maker: bool,
}

/// TOML shape of the opt-in binary-resolution settlement source ([`ProfileExchange::resolution`]).
///
/// One `kind` today — `"binary_outcome"`, the two-outcome prediction-market convention the
/// `cheap_np` tape uses: a series symbol is `<slug>#<outcome_index>` where the slug's trailing
/// `-<sts>` is the window open in epoch SECONDS (`vike_strategy::TokenId` is the parser, shared with
/// the strategy so the two cannot drift). A token pays `1.0` when its `outcome_index` equals the
/// window's `winning_index` and `0.0` otherwise, from `sts × 1000 + window_ms` onward;
/// every other symbol (a spot reference series, another window's token) resolves to `None` and
/// is never settled or latched.
///
/// The winners map comes from an inline `[exchange.resolution.winners]` table, a `slug,winning_index`
/// CSV named by `path` (the `FORMAT CSVWithNames` export `cheap_np_run` reads — a header row and
/// quoted slugs are both tolerated), or both (inline wins on a clash). ⚠ `path` is for a profile
/// FILE: a daemon refuses a wire profile that names one
/// (`crates/vike-backtesthub/src/backtesthub_server/verbs.rs`'s `wire_profile`).
///
/// **Non-binary `winning_index` values are REAL and are never coerced.** The on-chain
/// resolutions table carries `2`/`3`/`4` rows (markets whose outcome a two-outcome payout
/// cannot represent) and `-1` for unresolved. A CSV row like that is DROPPED with a warning —
/// it is a data fact, and a month-wide export legitimately contains a handful — and an INLINE
/// entry like that is a hard error, since a hand-written value is an authoring mistake. Either
/// way the window then has no payout, so the backtest's build (`vike_backtest`'s `resolution_build`) REJECTS the
/// profile if any series symbol in the run parses as a window token with no winner: an unsettled position
/// would otherwise be silently marked at its last traded price and reported as PnL.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[cfg_attr(feature = "profile-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ProfileExchangeResolution {
    /// currently only `"binary_outcome"`
    pub kind: String,
    /// Milliseconds from a window's open (`sts`) to its resolution. Defaults to
    /// `vike_model::fair::UPDOWN_WINDOW_SECS` (300) seconds, `300000`. NOTE the symbol GRAMMAR is
    /// independent of this: `TokenId::parse` pins `sts` to a multiple of `UPDOWN_WINDOW_SECS`, so a
    /// different `window_ms` moves the payout TIME without redefining the grid.
    #[cfg_attr(
        feature = "profile-schema",
        schemars(extend("x-default-function" = "default_window_ms"))
    )]
    #[serde(default = "default_window_ms")]
    pub window_ms: i64,
    /// Optional `slug,winning_index` CSV. Relative paths resolve against the profile file's own
    /// directory (`ProfileBacktest::base_dir`), not the CWD.
    #[serde(default)]
    pub path: Option<String>,
    /// Optional inline `slug = winning_index` table. Merged over `path`'s rows.
    #[serde(default)]
    pub winners: BTreeMap<String, i64>,
    /// Explicit override for `vike_simulator::StrategyEngineConfig::resolution_end_timestamp` (epoch-ms or
    /// `YYYY-MM-DDTHH`). Absent = the LATEST resolution among the run's own series
    /// (`max(sts) × 1000 + window_ms`), which is what pins the end-of-run sweep to the window rather
    /// than to the `RESOLUTION_PROBE_SENTINEL`.
    #[serde(default)]
    pub end_timestamp: Option<String>,
}

fn default_window_ms() -> i64 {
    crate::fair::UPDOWN_WINDOW_SECS * 1000
}

impl ProfileExchangeResolution {
    /// The file [`Self::path`] names, or `None` when it names none. `base_dir` resolves a relative
    /// path, for the backtest's build and for a search's `--resume` witness alike.
    #[must_use]
    pub fn winners_file(&self, base_dir: Option<&Path>) -> Option<PathBuf> {
        let path = self.path.as_deref()?;
        Some(match (Path::new(path).is_relative(), base_dir) {
            (true, Some(dir)) => dir.join(path),
            _ => PathBuf::from(path),
        })
    }
}

/// The HARNESS default for [`ProfileExchange::emulator_release_stops`]: `false`, matching
/// `vike_simulator::StrategyEngineConfig::default()`. ⚠ This previously returned `true` ("mirror-live") while the
/// field reached the engine through NEITHER `StrategyEngineConfig` construction site in
/// `vike_backtest::run` — so every harness run was `false` in practice no matter what this
/// function answered. `false` makes the code agree with what has always actually happened; now
/// that the field is wired into both sites, an explicit `true` in a profile's TOML really does arm
/// mirror-live release. Flipping this default to mirror-live is a separate, still-open owner
/// decision — see the field doc.
fn default_emulator_release_stops() -> bool {
    false
}

/// [`ProfileExchange::queue_model`]'s word read: the queue model a resting limit fills by, as CONFIG (decision 0327:
/// the word's one grammar, shared by the backtest and the daemon's run part). An engine builds its model at its edge
/// (`vike_fills::queue_model::QueueModelKind` converts it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProfileExchangeQueueModel {
    /// `"risk_averse"` (also `"risk-averse"`, `"conservative"`): the front shrinks only on hard evidence.
    RiskAverse,
    /// `"prob_power"` / `"prob_power:N"`: probabilistic, `f(x) = x^N`, `N = 1` when not written.
    ProbPower(f64),
    /// `"prob_log"`: probabilistic, `f(x) = ln(1 + x)`.
    ProbLog,
}

/// Why a word of [`ProfileExchange`] is no word its grammar takes, with what was written: each reader puts it in its
/// own refusal (the backtest's `RefusalBacktestProfile`, the daemon's run-part validation).
#[derive(Debug, Clone, PartialEq)]
pub enum ProfileExchangeWordError {
    /// `queue_model = "prob_power:<tail>"` whose tail is no number.
    QueuePowerNotANumber { tail: String },
    /// A `queue_model` word the grammar does not know.
    QueueUnknown { other: String },
    /// The misspelling the `queue_model` word had until 2026-11 (`"risk_adverse"`).
    QueueRiskAverseRespelled { old: String },
}

/// **The `[exchange]` keys a paper book honours TODAY**, each by its dotted path under `[exchange]` (the paths
/// [`ProfileExchange::stated_keys`] reports). The ONE table, held here because both its readers see this crate: the
/// daemon's loader refuses a stated key not here (`crates/vike-config/src/run_profile/exchange.rs`'s
/// `exchange_refusal`), `vike-trader config profile create run` writes exactly these, each at the shape the real
/// parser gives it (`vike_config::exchange_key_kind`), and the paper book applies each in
/// `crates/vike-paper/src/exchange_terms.rs`'s `exchange_terms`, the one place a key reaches a book (the daemon's
/// and the backtest's alike). A key the paper book learns is ONE row here, beside the line of `exchange_terms` that
/// hands it to the book.
pub const PAPER_EXCHANGE_KEYS: &[&str] = &[
    // the volume cap, the simulator's one law (`vike_paper::ExecutionClientPaper::with_volume_limit`)
    "volume_limit",
    // the in-bar path walk, the simulator's walk (`vike_paper::ExecutionClientPaper::with_path_walk`)
    "in_bar.path_walk",
    // the order and fill latencies on the quote clock, as the backtest builds them
    // (`vike_paper::ExecutionClientPaper::with_latency_model`)
    "order_latency_ms",
    "fill_latency_ms",
    // the maker law of a tagged limit (`vike_paper::ExecutionClientPaper::with_maker_law`); unstated, what each
    // mount's strategy file declares, as in a backtest
    "quotes.maker",
    // the L2 book walk, `"l2book"` (`vike_paper::ExecutionClientPaper::with_book_walk`)
    "fill_model",
    // the queue model of a resting limit and its seed depth (`vike_paper::ExecutionClientPaper::with_queue_model`)
    "queue_model",
    "queue_seed_depth",
];

impl ProfileExchange {
    /// [`Self::queue_model`] read: `None` absent (the frozen simple-crossing fill), case-insensitive and trimmed,
    /// `"prob_power:N"` carrying its exponent. An unknown word is an error, never a silent fallback.
    ///
    /// # Errors
    ///
    /// The word the grammar refuses ([`ProfileExchangeWordError`]).
    pub fn queue_model_word(
        &self,
    ) -> Result<Option<ProfileExchangeQueueModel>, ProfileExchangeWordError> {
        let Some(raw) = self.queue_model.as_deref() else { return Ok(None) };
        let s = raw.trim().to_ascii_lowercase();
        let word = if let Some((head, tail)) = s.split_once(':') {
            match head {
                "prob_power" => {
                    ProfileExchangeQueueModel::ProbPower(tail.parse::<f64>().map_err(|_| {
                        ProfileExchangeWordError::QueuePowerNotANumber { tail: tail.to_string() }
                    })?)
                }
                other => {
                    return Err(ProfileExchangeWordError::QueueUnknown {
                        other: other.to_string(),
                    });
                }
            }
        } else {
            match s.as_str() {
                "risk_averse" | "risk-averse" | "conservative" => {
                    ProfileExchangeQueueModel::RiskAverse
                }
                old @ ("risk_adverse" | "risk-adverse") => {
                    return Err(ProfileExchangeWordError::QueueRiskAverseRespelled {
                        old: old.to_string(),
                    });
                }
                "prob_power" => ProfileExchangeQueueModel::ProbPower(1.0),
                "prob_log" => ProfileExchangeQueueModel::ProbLog,
                other => {
                    return Err(ProfileExchangeWordError::QueueUnknown {
                        other: other.to_string(),
                    });
                }
            }
        };
        Ok(Some(word))
    }

    /// [`Self::fill_model`] read: whether a fill walks the L2 book (`"l2book"`, the ONE accepted word; trimmed and
    /// case-insensitive); absent is the L1 quote rule, `false`. Any other word is an error, never a silent fallback
    /// to the optimistic quote rule.
    ///
    /// # Errors
    ///
    /// The word the grammar refuses (trimmed, lowercased), the one way it refuses.
    pub fn book_walk(&self) -> Result<bool, String> {
        let Some(raw) = self.fill_model.as_deref() else { return Ok(false) };
        match raw.trim().to_ascii_lowercase().as_str() {
            "l2book" => Ok(true),
            other => Err(other.to_string()),
        }
    }

    /// **Every key this table STATES**, as its dotted path under `[exchange]` (`volume_limit`,
    /// `in_bar.path_walk`): an optional key that is present, a switch that is on, a number off its default, and
    /// of `in_bar` each rule that is on. What a reader that honours only some keys refuses by
    /// (`vike_config::ProfileRun::validate`, the daemon's run part).
    ///
    /// ⚠ A key written at its DEFAULT (`cash_gate = false`, `in_bar.path_walk = false`) states nothing: it asks
    /// for what an absent key gives, so no reader can be silently ignored by it. The destructuring is exhaustive,
    /// so a field added to the table is a compile error here until it says how it is stated.
    #[must_use]
    pub fn stated_keys(&self) -> Vec<&'static str> {
        let ProfileExchange {
            snap_to_properties,
            order_latency_ms,
            fill_latency_ms,
            fill_model,
            emulator_release_stops,
            resolution,
            queue_model,
            queue_seed_depth,
            queue_min_hold_ms,
            cash_gate,
            volume_limit,
            session_gate,
            in_bar,
            quotes,
        } = self;
        let mut out: Vec<&'static str> = [
            ("snap_to_properties", *snap_to_properties),
            ("order_latency_ms", *order_latency_ms != 0),
            ("fill_latency_ms", *fill_latency_ms != 0),
            ("fill_model", fill_model.is_some()),
            ("emulator_release_stops", *emulator_release_stops != default_emulator_release_stops()),
            ("resolution", resolution.is_some()),
            ("queue_model", queue_model.is_some()),
            ("queue_seed_depth", queue_seed_depth.is_some()),
            ("queue_min_hold_ms", queue_min_hold_ms.is_some()),
            ("cash_gate", *cash_gate),
            ("volume_limit", volume_limit.is_some()),
            ("session_gate", *session_gate),
            // the table's one key, required: a stated table states it
            ("quotes.maker", quotes.is_some()),
        ]
        .into_iter()
        .filter_map(|(key, stated)| stated.then_some(key))
        .collect();
        if let Some(rules) = in_bar {
            out.extend(rules.stated_keys());
        }
        out
    }
}
