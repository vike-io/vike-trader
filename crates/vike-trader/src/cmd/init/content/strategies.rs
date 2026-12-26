//! The presets of three of the starter Rhai strategies. The starters themselves are FILES of the strategy
//! library (`strategies/` at the repository root, `vendor/vike-strategies` on an install) whose header says
//! `starter = true` (`vike_strategy::file::scan::starters`, the one list every template surface reads), read in place by a
//! backtest; `init` writes none of them (decision 0281's amendment of 2026-12-10). Each preset names its starter
//! by path, and `crate::cmd::init`'s tests hold every one to that list (`every_preset_tunes_a_library_starter`).

// ── the three library Rhai starters these presets tune ─────────────────────────────────────────
//
// Three SHAPES, not three indicators: a crossover of two averages, mean-reversion entered from flat,
// and price filtered by one average. The two trend files are long or flat, so they run on a SPOT
// pair (the published starter dataset is one), where selling what is not held is refused: the
// always-in sma_cross that preceded them placed one long there and then 2022 refused reversals, so
// a new user's first run closed no trade (measured on a lane, 2026-11-21). They are deliberately
// NOT a tour of the indicator catalog — the host binds nearly all of it and `vike-trader indicators`
// prints the roster, so three examples could never be a sample of it. What an example can teach is
// how a number becomes a POSITION, and each of these does it differently.
//
// Each reads its indicators on the first lines of `fn on_bar(strategy)` and places its orders
// through the `strategy` object, and
// `crates/vike-trader/tests/cli_verbs/init_cli.rs`'s
// `every_shipped_rhai_strategy_reads_its_indicators_before_it_branches`, which gates it.

/// `presets/sma_cross/fast.toml` (under user_data) — a preset. Presets are param tables, one file each.
pub const PRESET_SMA_FAST: &str = r#"# Preset: fast — a short-horizon sma_cross, for intraday bars (1m–15m).
#
# Load it with: vike-trader backtest run --local --strategy trend/sma_cross.rhai --preset presets/sma_cross/fast.toml \
#   --venue <VENUE> --symbol <SYMBOL> --interval <INTERVAL> --from <FROM> --to <TO> --cash <CASH>
# The keys are FLAT — they are merged into [strategy.params] key for key, so a wrapping
# [params] header would make the strategy receive a table called "params" and nothing else.
fast = 5.0
slow = 15.0
size = { percent_of_equity = 10 }
"#;

/// `presets/sma_cross/slow.toml` — the second preset, so the FOLDER shows that presets are plural.
pub const PRESET_SMA_SLOW: &str = r#"# Preset: slow — a position-trading sma_cross, for daily bars.
#
# Load it with: vike-trader backtest run --local --strategy trend/sma_cross.rhai --preset presets/sma_cross/slow.toml \
#   --venue <VENUE> --symbol <SYMBOL> --interval <INTERVAL> --from <FROM> --to <TO> --cash <CASH>
# Keys are FLAT — see fast.toml.
fast = 20.0
slow = 100.0
size = { percent_of_equity = 10 }
"#;

/// `presets/rsi_reversion/default.toml`.
pub const PRESET_RSI_DEFAULT: &str = r#"# Preset: default — the textbook 14/30/70 RSI settings.
#
# Load it with: vike-trader backtest run --local --strategy mean_reversion/rsi_reversion.rhai --preset presets/rsi_reversion/default.toml \
#   --venue <VENUE> --symbol <SYMBOL> --interval <INTERVAL> --from <FROM> --to <TO> --cash <CASH>
# Keys are FLAT — see sma_cross/fast.toml.
len = 14.0
lo = 30.0
hi = 70.0
size = { percent_of_equity = 10 }
"#;

/// `presets/ema_trend/default.toml`.
pub const PRESET_EMA_DEFAULT: &str = r#"# Preset: default — a 20-period trend filter.
#
# Load it with: vike-trader backtest run --local --strategy trend/ema_trend.rhai --preset presets/ema_trend/default.toml \
#   --venue <VENUE> --symbol <SYMBOL> --interval <INTERVAL> --from <FROM> --to <TO> --cash <CASH>
# Keys are FLAT — see sma_cross/fast.toml.
len = 20.0
size = { percent_of_equity = 10 }
"#;
