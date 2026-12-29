//! Where each refusal is RAISED: the evidence a published refusal row carries (`module`, `on_type`, `on_fn`).
//!
//! A type says what a refusal is and what it says, never which function constructs it, so this is the one
//! fact about a refusal declared beside it rather than derived: an exhaustive `match` per id enum, so a new
//! variant does not build until it says where it is raised (or that it is a carrier, forwarding a text another
//! surface owns). `super::profile_surface_tests`' `every_refusal_site_names_its_variant` holds each site to
//! the file it names: the file constructs that variant, and declares that function.
//!
//! One site per file a refusal is raised in, its first function: the row the published schema carries.

use vike_fills::refusals::RefusalFillsCostId;

use crate::run::refusals::RefusalBacktestProfileId;

/// One place a refusal is raised: a repo-relative file, the enclosing `impl` type if any, the function.
#[derive(Debug, Clone, Copy)]
pub(super) struct Site {
    pub(super) file: &'static str,
    pub(super) on_type: Option<&'static str>,
    pub(super) on_fn: &'static str,
}

/// Whether a profile refusal is a row of the published refusals, and where it is raised.
pub(super) enum Raised {
    /// Raised by the profile's own checks, at these sites.
    At(&'static [Site]),
    /// Forwards a text another surface owns (`crate::run::refusals`' module doc): no row of its own.
    Carrier,
}

const RUN_PROFILE_VALIDATE_RS: &str = "crates/vike-backtest/src/run/profile/validate.rs";
const WALKFORWARD_WINDOWS_RS: &str = "crates/vike-backtest/src/walkforward/windows.rs";
const RUN_PROFILE_DATA_CFG_RS: &str = "crates/vike-backtest/src/run/profile/data_cfg.rs";
const RUN_PROFILE_RESOLUTION_CONFIG_RS: &str =
    "crates/vike-backtest/src/run/profile/resolution_config.rs";
const RUN_PROFILE_PERMUTATION_CONFIG_RS: &str =
    "crates/vike-backtest/src/run/profile/permutation_config.rs";
const RUN_DATA_PLAN_INPUTS_RS: &str = "crates/vike-backtest/src/run/data_plan/inputs.rs";
const RUN_DISPATCH_BAR_SOURCE_RS: &str = "crates/vike-backtest/src/run/dispatch/bar_source.rs";
const RUN_TICK_REPLAY_TAPE_RS: &str = "crates/vike-backtest/src/run/tick_replay/tape.rs";
const RUN_PROFILE_MOUNTS_CONFIG_RS: &str = "crates/vike-backtest/src/run/profile/mounts_config.rs";
const HUB_STUDIO_RUN_STRATEGY_RS: &str = "crates/vike-backtesthub/src/studio_run/strategy.rs";
const RUN_PROFILE_RS: &str = "crates/vike-backtest/src/run/profile.rs";
const RUN_PROFILE_EVENTS_RS: &str = "crates/vike-backtest/src/run/profile/events.rs";
const RUN_PROFILE_WALKFORWARD_CONFIG_RS: &str =
    "crates/vike-backtest/src/run/profile/walkforward_config.rs";
const RUN_PROFILE_ACCOUNT_CONFIG_RS: &str =
    "crates/vike-backtest/src/run/profile/account_config.rs";
const RUN_PROFILE_EXCHANGE_CONFIG_RS: &str =
    "crates/vike-backtest/src/run/profile/exchange_config.rs";
const RUN_PROFILE_RISK_CONFIG_RS: &str = "crates/vike-backtest/src/run/profile/risk_config.rs";
const RUN_PROFILE_SIZER_CONFIG_RS: &str = "crates/vike-backtest/src/run/profile/sizer_config.rs";
const RUN_COSTS_RS: &str = "crates/vike-backtest/src/run/costs.rs";
const SEARCH_DRIVER_RS: &str = "crates/vike-backtest/src/search/driver.rs";
const PERMUTATION_RS: &str = "crates/vike-backtest/src/permutation.rs";
const WALKFORWARD_TICKS_RS: &str = "crates/vike-backtest/src/walkforward/ticks.rs";
const WALKFORWARD_RUNNER_RS: &str = "crates/vike-backtest/src/walkforward/runner.rs";
const WALKFORWARD_COMBINATORIAL_RS: &str = "crates/vike-backtest/src/walkforward/combinatorial.rs";
const SEARCH_PARAMSCAN_RS: &str = "crates/vike-backtest/src/search/paramscan.rs";
const SEARCH_EULER_RS: &str = "crates/vike-backtest/src/search/euler.rs";
const FILLS_COSTS_RS: &str = "crates/vike-fills/src/costs.rs";

const RUN_PROFILE_VALIDATE_PROFILE_BACKTEST_REFUSALS: &[Site] =
    &[Site { file: RUN_PROFILE_VALIDATE_RS, on_type: Some("ProfileBacktest"), on_fn: "refusals" }];
const WALKFORWARD_WINDOWS_RESOLVE_WINDOWS_ON: &[Site] =
    &[Site { file: WALKFORWARD_WINDOWS_RS, on_type: None, on_fn: "resolve_windows_on" }];
const RUN_PROFILE_VALIDATE_PROFILE_BACKTEST_VALIDATE_DATA_SLICE: &[Site] = &[Site {
    file: RUN_PROFILE_VALIDATE_RS,
    on_type: Some("ProfileBacktest"),
    on_fn: "validate_data_slice",
}];
const RUN_PROFILE_VALIDATE_PROFILE_BACKTEST_REFUSE_BESIDE_A_COUNT_WORD: &[Site] = &[Site {
    file: RUN_PROFILE_VALIDATE_RS,
    on_type: Some("ProfileBacktest"),
    on_fn: "refuse_beside_a_count_word",
}];
const RUN_DISPATCH_BAR_SOURCE_LOAD_COUNT_BARS: &[Site] =
    &[Site { file: RUN_DISPATCH_BAR_SOURCE_RS, on_type: None, on_fn: "load_count_bars" }];
const RUN_DISPATCH_BAR_SOURCE_LOAD_SERIES_BARS: &[Site] =
    &[Site { file: RUN_DISPATCH_BAR_SOURCE_RS, on_type: None, on_fn: "load_series_bars" }];
const RUN_TICK_REPLAY_TAPE_FIRST_ORDINAL: &[Site] =
    &[Site { file: RUN_TICK_REPLAY_TAPE_RS, on_type: None, on_fn: "first_ordinal" }];
const DATA_INTERVAL_COUNT_NO_LIVE_TAPE_SITES: &[Site] =
    &[RUN_DISPATCH_BAR_SOURCE_LOAD_COUNT_BARS[0], RUN_TICK_REPLAY_TAPE_FIRST_ORDINAL[0]];
const RUN_DISPATCH_REFUSE_RAGGED_SERIES: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/dispatch.rs",
    on_type: None,
    on_fn: "refuse_ragged_series",
}];
const RUN_DISPATCH_RUN_BACKTEST_OVER_BARS: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/dispatch.rs",
    on_type: None,
    on_fn: "run_backtest_over_bars",
}];
const RUN_PROFILE_DATA_CFG_PROFILE_DATA_OPTIONS_UNDERLYING_INTERVAL_MS: &[Site] = &[Site {
    file: RUN_PROFILE_DATA_CFG_RS,
    on_type: Some("ProfileDataOptions"),
    on_fn: "underlying_interval_ms",
}];
const RUN_PROFILE_DATA_CFG_PROFILE_DATA_BAR_SOURCE: &[Site] =
    &[Site { file: RUN_PROFILE_DATA_CFG_RS, on_type: Some("ProfileData"), on_fn: "bar_source" }];
const RUN_PROFILE_DATA_CFG_PROFILE_DATA_CSV_FORMAT: &[Site] =
    &[Site { file: RUN_PROFILE_DATA_CFG_RS, on_type: Some("ProfileData"), on_fn: "csv_format" }];
const RUN_PROFILE_DATA_CFG_PROFILE_DATA_OPTIONS_CHECK: &[Site] =
    &[Site { file: RUN_PROFILE_DATA_CFG_RS, on_type: Some("ProfileData"), on_fn: "options_check" }];
const RUN_PROFILE_DATA_CFG_PROFILE_DATA_VALIDATE_HEARD: &[Site] = &[Site {
    file: RUN_PROFILE_DATA_CFG_RS,
    on_type: Some("ProfileData"),
    on_fn: "validate_heard",
}];
const RUN_PROFILE_DATA_CFG_PROFILE_DATA_WARMUP_STEPS: &[Site] =
    &[Site { file: RUN_PROFILE_DATA_CFG_RS, on_type: Some("ProfileData"), on_fn: "warmup_steps" }];
const RUN_PROFILE_DATA_CFG_PROFILE_DATA_DETAIL_INTERVAL_MS: &[Site] = &[Site {
    file: RUN_PROFILE_DATA_CFG_RS,
    on_type: Some("ProfileData"),
    on_fn: "detail_interval_ms",
}];
const RUN_PROFILE_DATA_CFG_PROFILE_DATA_ON_GAP: &[Site] =
    &[Site { file: RUN_PROFILE_DATA_CFG_RS, on_type: Some("ProfileData"), on_fn: "on_gap" }];
const RUN_PROFILE_DATA_CFG_PROFILE_DATA_MAX_GAP_MS: &[Site] =
    &[Site { file: RUN_PROFILE_DATA_CFG_RS, on_type: Some("ProfileData"), on_fn: "max_gap_ms" }];
const RUN_PROFILE_DATA_CFG_PROFILE_DATA_UNIVERSE_MODE: &[Site] =
    &[Site { file: RUN_PROFILE_DATA_CFG_RS, on_type: Some("ProfileData"), on_fn: "universe_mode" }];
const RUN_PROFILE_DATA_CFG_REFUSE_INVALID_DELAYS: &[Site] =
    &[Site { file: RUN_PROFILE_DATA_CFG_RS, on_type: None, on_fn: "refuse_invalid_delays" }];
const RUN_PROFILE_RESOLUTION_CONFIG_VALIDATE_RESOLUTION_SHAPE: &[Site] = &[Site {
    file: RUN_PROFILE_RESOLUTION_CONFIG_RS,
    on_type: None,
    on_fn: "validate_resolution_shape",
}];
const RUN_PROFILE_RESOLUTION_CONFIG_RESOLUTION_BUILD: &[Site] =
    &[Site { file: RUN_PROFILE_RESOLUTION_CONFIG_RS, on_type: None, on_fn: "resolution_build" }];
const RUN_PROFILE_PERMUTATION_CONFIG_PROFILE_PERMUTATION_RANK_METRIC: &[Site] = &[Site {
    file: RUN_PROFILE_PERMUTATION_CONFIG_RS,
    on_type: Some("ProfilePermutation"),
    on_fn: "rank_metric",
}];
const RUN_DATA_PLAN_INPUTS_RESOLVE_INPUTS: &[Site] =
    &[Site { file: RUN_DATA_PLAN_INPUTS_RS, on_type: None, on_fn: "resolve_inputs" }];
const RUN_PROFILE_TRADING_STATUS_CONFIG_PROFILE_BACKTEST_TRADING_STATUS_REFUSALS: &[Site] =
    &[Site {
        file: "crates/vike-backtest/src/run/profile/trading_status_config.rs",
        on_type: Some("ProfileBacktest"),
        on_fn: "trading_status_refusals",
    }];
const RUN_PROFILE_MOUNTS_CONFIG_PROFILE_BACKTEST_ONE_STRATEGY: &[Site] = &[Site {
    file: RUN_PROFILE_MOUNTS_CONFIG_RS,
    on_type: Some("ProfileBacktest"),
    on_fn: "one_strategy",
}];
const RUN_PROFILE_MOUNTS_CONFIG_PROFILE_BACKTEST_MOUNT_REFUSALS: &[Site] = &[Site {
    file: RUN_PROFILE_MOUNTS_CONFIG_RS,
    on_type: Some("ProfileBacktest"),
    on_fn: "mount_refusals",
}];
const RUN_PROFILE_MOUNTS_CONFIG_PROFILE_BACKTEST_MOUNT_LAWS: &[Site] = &[Site {
    file: RUN_PROFILE_MOUNTS_CONFIG_RS,
    on_type: Some("ProfileBacktest"),
    on_fn: "mount_laws",
}];
const RUN_PROFILE_MOUNTS_CONFIG_PROFILE_BACKTEST_MOUNT_COSTS: &[Site] = &[Site {
    file: RUN_PROFILE_MOUNTS_CONFIG_RS,
    on_type: Some("ProfileBacktest"),
    on_fn: "mount_costs",
}];
const RUN_PROFILE_MOUNTS_CONFIG_PROFILE_BACKTEST_MOUNT_INPUTS: &[Site] = &[Site {
    file: RUN_PROFILE_MOUNTS_CONFIG_RS,
    on_type: Some("ProfileBacktest"),
    on_fn: "mount_inputs",
}];
const RUN_PROFILE_MOUNTS_CONFIG_REFUSE_STRATEGY_BESIDE_MOUNTS: &[Site] = &[Site {
    file: RUN_PROFILE_MOUNTS_CONFIG_RS,
    on_type: None,
    on_fn: "refuse_strategy_beside_mounts",
}];
const HUB_STUDIO_RUN_STRATEGY_STRATEGY_FILES_PREPARE: &[Site] =
    &[Site { file: HUB_STUDIO_RUN_STRATEGY_RS, on_type: Some("StrategyFiles"), on_fn: "prepare" }];
const RUN_PROFILE_PROFILE_STRATEGY_PATH_UNDER: &[Site] =
    &[Site { file: RUN_PROFILE_RS, on_type: Some("ProfileStrategy"), on_fn: "path_under" }];
const RUN_PROFILE_PROFILE_STRATEGY_READ_FILE: &[Site] =
    &[Site { file: RUN_PROFILE_RS, on_type: Some("ProfileStrategy"), on_fn: "read_file" }];
const RUN_PROFILE_PROFILE_STRATEGY_ACCEPT_TEXT: &[Site] =
    &[Site { file: RUN_PROFILE_RS, on_type: Some("ProfileStrategy"), on_fn: "accept_text" }];
const RUN_PROFILE_PROFILE_STRATEGY_REFUSE_UNFIT_AXES: &[Site] =
    &[Site { file: RUN_PROFILE_RS, on_type: Some("ProfileStrategy"), on_fn: "refuse_unfit_axes" }];
const RUN_PROFILE_PROFILE_STRATEGY_UNREAD_FILE: &[Site] =
    &[Site { file: RUN_PROFILE_RS, on_type: Some("ProfileStrategy"), on_fn: "unread_file" }];
const RUN_PROFILE_PROFILE_STRATEGY_RHAI_COMPILE_ERROR: &[Site] =
    &[Site { file: RUN_PROFILE_RS, on_type: Some("ProfileStrategy"), on_fn: "rhai_compile_error" }];
const RUN_PROFILE_PROFILE_STRATEGY_NO_SANDBOX_ROUTE: &[Site] =
    &[Site { file: RUN_PROFILE_RS, on_type: Some("ProfileStrategy"), on_fn: "no_sandbox_route" }];
const RUN_STRATEGY_BUILDER_PROFILE_STRATEGY_BUILD_ON: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/strategy_builder.rs",
    on_type: Some("ProfileStrategy"),
    on_fn: "build_on",
}];
const RUN_PROFILE_REFUSE_RETIRED_SELECTION: &[Site] =
    &[Site { file: RUN_PROFILE_RS, on_type: None, on_fn: "refuse_retired_selection" }];
const RUN_PROFILE_REFUSE_RENAMED_KEYS: &[Site] =
    &[Site { file: RUN_PROFILE_RS, on_type: None, on_fn: "refuse_renamed_keys" }];
const RUN_PROFILE_DECIDE_MODE: &[Site] =
    &[Site { file: RUN_PROFILE_RS, on_type: None, on_fn: "decide_mode" }];
const RUN_PROFILE_EVENTS_EVENTS_MODE: &[Site] =
    &[Site { file: RUN_PROFILE_EVENTS_RS, on_type: None, on_fn: "events_mode" }];
const RUN_PROFILE_EVENTS_REFUSE_UNBUILT_EVENTS: &[Site] =
    &[Site { file: RUN_PROFILE_EVENTS_RS, on_type: None, on_fn: "refuse_unbuilt_events" }];
const RUN_EVENTS_BOTH_ONE_RUN_SITES: &[Site] =
    &[RUN_PROFILE_EVENTS_REFUSE_UNBUILT_EVENTS[0], RUN_DISPATCH_RUN_BACKTEST_OVER_BARS[0]];
const RUN_PROFILE_EVENTS_ENGINE_MODE: &[Site] =
    &[Site { file: RUN_PROFILE_EVENTS_RS, on_type: None, on_fn: "engine_mode" }];
const RUN_VECTOR_ROUTE_KNOBS_VECTOR_UNBUILT_REFUSAL: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/vector_route/knobs.rs",
    on_type: Some("VectorUnbuilt"),
    on_fn: "refusal",
}];
const RUN_VECTOR_ROUTE_REFUSE_UNBOOKED_RATES: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/vector_route.rs",
    on_type: None,
    on_fn: "refuse_unbooked_rates",
}];
const RUN_VECTOR_ROUTE_SIGNALS_SIDES_OF: &[Site] = &[
    Site {
        file: "crates/vike-backtest/src/run/vector_route/signals.rs",
        on_type: None,
        on_fn: "sides_of",
    },
    // what a file's sandboxed child found before the kernel's door counted
    RUN_STRATEGY_BUILDER_VECTOR_SIGNALS_OF[0],
];
const RUN_STRATEGY_BUILDER_PROFILE_STRATEGY_BUILD_VECTOR: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/strategy_builder.rs",
    on_type: Some("ProfileStrategy"),
    on_fn: "build_vector",
}];
const RUN_STRATEGY_BUILDER_VECTOR_SIGNALS_OF: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/strategy_builder.rs",
    on_type: None,
    on_fn: "vector_signals_of",
}];
const RUN_CORE_ROUTE_RS: &str = "crates/vike-backtest/src/run/core_route.rs";
const RUN_CORE_ROUTE_KNOBS_RS: &str = "crates/vike-backtest/src/run/core_route/knobs.rs";
const RUN_CORE_ROUTE_CORE_KEY: &[Site] = &[
    Site { file: RUN_CORE_ROUTE_KNOBS_RS, on_type: Some("CoreUnbuilt"), on_fn: "refusal" },
    Site { file: RUN_CORE_ROUTE_RS, on_type: None, on_fn: "run_on_core" },
];
const RUN_CORE_ROUTE_DRIVE: &[Site] =
    &[Site { file: RUN_CORE_ROUTE_RS, on_type: None, on_fn: "drive" }];
const RUN_CORE_ROUTE_BOTH_COMPARE: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/core_route/both.rs",
    on_type: None,
    on_fn: "compare",
}];
const RUN_CORE_ROUTE_TICKS_RS: &str = "crates/vike-backtest/src/run/core_route/ticks.rs";
const RUN_CORE_ROUTE_TICKS_TICK_OF: &[Site] =
    &[Site { file: RUN_CORE_ROUTE_TICKS_RS, on_type: None, on_fn: "tick_of" }];
const RUN_CORE_ROUTE_KNOBS_CORE_UNBUILT_REFUSAL: &[Site] =
    &[Site { file: RUN_CORE_ROUTE_KNOBS_RS, on_type: Some("CoreUnbuilt"), on_fn: "refusal" }];
const RUN_CORE_ROUTE_RECORD_MOUNT_ROWS: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/core_route/record.rs",
    on_type: None,
    on_fn: "mount_rows",
}];
/// Refused at the profile's load, and again where a run on the core mounts (a mount left out would shift every row).
const MOUNTS_SYMBOLS_EMPTY: &[Site] = &[
    Site {
        file: RUN_PROFILE_MOUNTS_CONFIG_RS,
        on_type: Some("ProfileBacktest"),
        on_fn: "mount_refusals",
    },
    Site {
        file: "crates/vike-backtest/src/run/core_route/mounts.rs",
        on_type: None,
        on_fn: "mounts_of",
    },
];
const RUN_STRATEGY_BUILDER_PROFILE_STRATEGY_BUILD_CORE: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/strategy_builder.rs",
    on_type: Some("ProfileStrategy"),
    on_fn: "build_core",
}];
const RUN_PROFILE_ACCOUNT_CONFIG_REFUSE_UNKNOWN_MARGIN_MODE: &[Site] = &[Site {
    file: RUN_PROFILE_ACCOUNT_CONFIG_RS,
    on_type: None,
    on_fn: "refuse_unknown_margin_mode",
}];
// `validate` at load and `cash_symbols` for a profile built by hand that skipped it, through this one function.
const RUN_PROFILE_ACCOUNT_CONFIG_REFUSE_ISOLATED_MARGIN: &[Site] =
    &[Site { file: RUN_PROFILE_ACCOUNT_CONFIG_RS, on_type: None, on_fn: "refuse_isolated_margin" }];
const HUB_STUDIO_RUN_STRATEGY_LOADED_FILE_BUILDER: &[Site] =
    &[Site { file: HUB_STUDIO_RUN_STRATEGY_RS, on_type: None, on_fn: "loaded_file_builder" }];
const HUB_STUDIO_RUN_STRATEGY_STRATEGY_FILES_PREPARE_MOUNT: &[Site] = &[Site {
    file: HUB_STUDIO_RUN_STRATEGY_RS,
    on_type: Some("StrategyFiles"),
    on_fn: "prepare_mount",
}];
const RUN_PROFILE_WALKFORWARD_CONFIG_SPAN_FIELD: &[Site] =
    &[Site { file: RUN_PROFILE_WALKFORWARD_CONFIG_RS, on_type: None, on_fn: "span_field" }];
const RUN_PROFILE_WALKFORWARD_CONFIG_PROFILE_WALKFORWARD_WINDOW_FORM: &[Site] = &[Site {
    file: RUN_PROFILE_WALKFORWARD_CONFIG_RS,
    on_type: Some("ProfileWalkforward"),
    on_fn: "window_form",
}];
const RUN_PROFILE_WALKFORWARD_CONFIG_PROFILE_WALKFORWARD_COMBINATORIAL_FORM: &[Site] = &[Site {
    file: RUN_PROFILE_WALKFORWARD_CONFIG_RS,
    on_type: Some("ProfileWalkforward"),
    on_fn: "combinatorial_form",
}];
const RUN_PROFILE_WALKFORWARD_CONFIG_PROFILE_WALKFORWARD_WINDOW_SEARCH: &[Site] = &[Site {
    file: RUN_PROFILE_WALKFORWARD_CONFIG_RS,
    on_type: Some("ProfileWalkforward"),
    on_fn: "window_search",
}];
const RUN_PROFILE_WALKFORWARD_CONFIG_PROFILE_WALKFORWARD_WALK_MODE: &[Site] = &[Site {
    file: RUN_PROFILE_WALKFORWARD_CONFIG_RS,
    on_type: Some("ProfileWalkforward"),
    on_fn: "walk_mode",
}];
const RUN_PROFILE_WALKFORWARD_CONFIG_PROFILE_WALKFORWARD_RANK_METRIC: &[Site] = &[Site {
    file: RUN_PROFILE_WALKFORWARD_CONFIG_RS,
    on_type: Some("ProfileWalkforward"),
    on_fn: "rank_metric",
}];
const RUN_PROFILE_RISK_CONFIG_CHECKED_MARGIN_CALL: &[Site] =
    &[Site { file: RUN_PROFILE_RISK_CONFIG_RS, on_type: None, on_fn: "checked_margin_call" }];
const RUN_PROFILE_ACCOUNT_CONFIG_RESOLVE_LEDGER_CURRENCY: &[Site] = &[Site {
    file: RUN_PROFILE_ACCOUNT_CONFIG_RS,
    on_type: None,
    on_fn: "resolve_ledger_currency",
}];
const RUN_PROFILE_ACCOUNT_CONFIG_RESOLVE_CONVERSIONS: &[Site] =
    &[Site { file: RUN_PROFILE_ACCOUNT_CONFIG_RS, on_type: None, on_fn: "resolve_conversions" }];
const RUN_PROFILE_EXCHANGE_CONFIG_QUEUE_MODEL_KIND: &[Site] =
    &[Site { file: RUN_PROFILE_EXCHANGE_CONFIG_RS, on_type: None, on_fn: "queue_model_kind" }];
const RUN_PROFILE_EXCHANGE_CONFIG_FILL_MODEL_KIND: &[Site] =
    &[Site { file: RUN_PROFILE_EXCHANGE_CONFIG_RS, on_type: None, on_fn: "fill_model_kind" }];
const RUN_PROFILE_SIZER_CONFIG_PROFILE_RUN_SIZER_BUILD_AT_DEPTH: &[Site] = &[Site {
    file: RUN_PROFILE_SIZER_CONFIG_RS,
    on_type: Some("ProfileRunSizer"),
    on_fn: "build_at_depth",
}];
const RUN_PROFILE_SIZER_CONFIG_PROFILE_RUN_SIZER_NEED: &[Site] =
    &[Site { file: RUN_PROFILE_SIZER_CONFIG_RS, on_type: Some("ProfileRunSizer"), on_fn: "need" }];
const RUN_COSTS_REFUSE_RUN_LEVEL_COSTS: &[Site] =
    &[Site { file: RUN_COSTS_RS, on_type: None, on_fn: "refuse_run_level_costs" }];
const PERMUTATION_RUN_PERMUTATION_PROFILE: &[Site] =
    &[Site { file: PERMUTATION_RS, on_type: None, on_fn: "run_permutation_profile" }];
const PERMUTATION_PERMUTATION_RUN: &[Site] =
    &[Site { file: PERMUTATION_RS, on_type: None, on_fn: "permutation_run" }];
const WALKFORWARD_WINDOWS_SPLITS_TOO_MANY: &[Site] =
    &[Site { file: WALKFORWARD_WINDOWS_RS, on_type: None, on_fn: "splits_too_many" }];
const WALKFORWARD_WINDOWS_COMBINATORIAL_SPLITS_ON: &[Site] =
    &[Site { file: WALKFORWARD_WINDOWS_RS, on_type: None, on_fn: "combinatorial_splits_on" }];
const WALKFORWARD_WINDOWS_TO_BARS: &[Site] =
    &[Site { file: WALKFORWARD_WINDOWS_RS, on_type: None, on_fn: "to_bars" }];
const WALKFORWARD_TICKS_TICK_WALK_PREFLIGHT: &[Site] =
    &[Site { file: WALKFORWARD_TICKS_RS, on_type: Some("TickWalk"), on_fn: "preflight" }];
const WALKFORWARD_TICKS_TICK_WALK: &[Site] =
    &[Site { file: WALKFORWARD_TICKS_RS, on_type: None, on_fn: "tick_walk" }];
const WALKFORWARD_TICKS_TICK_COMBINATORIAL: &[Site] =
    &[Site { file: WALKFORWARD_TICKS_RS, on_type: None, on_fn: "tick_combinatorial" }];
const WALKFORWARD_RUNNER_WALKFORWARD_PREFLIGHT: &[Site] =
    &[Site { file: WALKFORWARD_RUNNER_RS, on_type: None, on_fn: "walkforward_preflight" }];
const WALKFORWARD_RUNNER_WALKFORWARD_TABLE: &[Site] =
    &[Site { file: WALKFORWARD_RUNNER_RS, on_type: None, on_fn: "walkforward_table" }];
const WALKFORWARD_RUNNER_ONE_SERIES_PREFLIGHT: &[Site] =
    &[Site { file: WALKFORWARD_RUNNER_RS, on_type: None, on_fn: "one_series_preflight" }];
const WALKFORWARD_RUNNER_REFUSE_A_SEARCH_WITHOUT_A_GRID: &[Site] =
    &[Site { file: WALKFORWARD_RUNNER_RS, on_type: None, on_fn: "refuse_a_search_without_a_grid" }];
const WALKFORWARD_COMBINATORIAL_RUN_WALKFORWARD_COMBINATORIAL_PROFILE: &[Site] = &[Site {
    file: WALKFORWARD_COMBINATORIAL_RS,
    on_type: None,
    on_fn: "run_walkforward_combinatorial_profile",
}];
const WALKFORWARD_COMBINATORIAL_COMBINATORIAL_WALK: &[Site] =
    &[Site { file: WALKFORWARD_COMBINATORIAL_RS, on_type: None, on_fn: "combinatorial_walk" }];
const WALKFORWARD_COMBINATORIAL_REFUSE_A_SEARCHED_CUT_WITHOUT_A_GRID: &[Site] = &[Site {
    file: WALKFORWARD_COMBINATORIAL_RS,
    on_type: None,
    on_fn: "refuse_a_searched_cut_without_a_grid",
}];
const WALKFORWARD_COMBINATORIAL_REFUSE_AN_UNRUNNABLE_CUT: &[Site] = &[Site {
    file: WALKFORWARD_COMBINATORIAL_RS,
    on_type: None,
    on_fn: "refuse_an_unrunnable_cut",
}];
const WALKFORWARD_COMBINATORIAL_COMBINATORIAL_PATHS: &[Site] =
    &[Site { file: WALKFORWARD_COMBINATORIAL_RS, on_type: None, on_fn: "combinatorial_paths" }];
const SEARCH_PARAMSCAN_EXPAND_PARAMSCAN_OVERRIDES: &[Site] =
    &[Site { file: SEARCH_PARAMSCAN_RS, on_type: None, on_fn: "expand_paramscan_overrides" }];
const SEARCH_PARAMSCAN_SWEEP_AXIS_ARRAY: &[Site] =
    &[Site { file: SEARCH_PARAMSCAN_RS, on_type: None, on_fn: "sweep_axis_array" }];
const SEARCH_PARAMSCAN_SWEEP_ENTRIES: &[Site] =
    &[Site { file: SEARCH_PARAMSCAN_RS, on_type: None, on_fn: "sweep_entries" }];
const RUN_KEPT_ROWS_KEPT_ROWS_COMMISSIONS_IN_ACCOUNT_CURRENCY: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/kept_rows.rs",
    on_type: Some("KeptRows"),
    on_fn: "commissions_in_account_currency",
}];
const RUN_DISPATCH_REFUSE_RUN_SIZER: &[Site] = &[Site {
    file: "crates/vike-backtest/src/run/dispatch.rs",
    on_type: None,
    on_fn: "refuse_run_sizer",
}];
const SEARCH_PARAMSCAN_NUMERIC_SWEEP_AXES: &[Site] =
    &[Site { file: SEARCH_PARAMSCAN_RS, on_type: None, on_fn: "numeric_sweep_axes" }];
const SEARCH_EULER_NUMERIC_AXES: &[Site] =
    &[Site { file: SEARCH_EULER_RS, on_type: None, on_fn: "numeric_axes" }];
const FILLS_COSTS_AMOUNT: &[Site] =
    &[Site { file: FILLS_COSTS_RS, on_type: None, on_fn: "amount" }];
const FILLS_COSTS_TABLE_OF: &[Site] =
    &[Site { file: FILLS_COSTS_RS, on_type: None, on_fn: "table_of" }];
const FILLS_COSTS_RETIRED: &[Site] =
    &[Site { file: FILLS_COSTS_RS, on_type: None, on_fn: "retired" }];
const FILLS_COSTS_COMMISSION_OF: &[Site] =
    &[Site { file: FILLS_COSTS_RS, on_type: None, on_fn: "commission_of" }];
const FILLS_COSTS_SLIPPAGE_OF: &[Site] =
    &[Site { file: FILLS_COSTS_RS, on_type: None, on_fn: "slippage_of" }];
const FILLS_COSTS_TICK_SIZE_OF: &[Site] =
    &[Site { file: FILLS_COSTS_RS, on_type: None, on_fn: "tick_size_of" }];
const SEARCH_DRIVER_SWEEP: &[Site] =
    &[Site { file: SEARCH_DRIVER_RS, on_type: None, on_fn: "sweep" }];
const WALKFORWARD_SPLITS_BELOW_ONE_SITES: &[Site] =
    &[RUN_PROFILE_VALIDATE_PROFILE_BACKTEST_REFUSALS[0], WALKFORWARD_WINDOWS_RESOLVE_WINDOWS_ON[0]];

/// Where `id` is raised, or that it is a carrier.
pub(super) fn profile_raised_at(id: RefusalBacktestProfileId) -> Raised {
    match id {
        RefusalBacktestProfileId::AccountInitialCapitalNotPositive
        | RefusalBacktestProfileId::RiskMaximumOrdersPerWindowWallClock
        | RefusalBacktestProfileId::RiskAccountRuleOnSimulator
        | RefusalBacktestProfileId::RiskMarginCallBarModeOnly
        | RefusalBacktestProfileId::RiskMarginCallWithLiquidation
        | RefusalBacktestProfileId::ReportWholeEntryCommissionNeedsClosedTrades
        | RefusalBacktestProfileId::RunFeedLatencyTickModeOnly
        | RefusalBacktestProfileId::ExchangeQueueModelTickModeOnly
        | RefusalBacktestProfileId::ExchangeLatencyTickModeOnly
        | RefusalBacktestProfileId::ExchangeFillModelTickModeOnly
        | RefusalBacktestProfileId::ReportEquitySampleEveryTickModeOnly
        | RefusalBacktestProfileId::ExchangeCashGateBarModeOnly
        | RefusalBacktestProfileId::ExchangeInBarBarModeOnly
        | RefusalBacktestProfileId::ExchangeInBarWalkWithSharedCash
        | RefusalBacktestProfileId::RunDecideSimultaneousBarModeOnly
        | RefusalBacktestProfileId::RunDecideSimultaneousWithRiskGate
        | RefusalBacktestProfileId::RunDecideSimultaneousWithDetailInterval
        | RefusalBacktestProfileId::RunTimeframesBarModeOnly
        | RefusalBacktestProfileId::DataIntervalInvalidForTimeframes
        | RefusalBacktestProfileId::RunTimeframesZeroLength
        | RefusalBacktestProfileId::RunTimeframesNotAnInterval
        | RefusalBacktestProfileId::RunTimeframesNotCoarser
        | RefusalBacktestProfileId::RiskMaintenanceMarginNegative
        | RefusalBacktestProfileId::RiskLiquidationBufferNegative
        | RefusalBacktestProfileId::ExchangeVolumeLimitOutOfRange
        | RefusalBacktestProfileId::AccountMultiplierNotPositive
        | RefusalBacktestProfileId::AccountMultipliersNotPositive
        | RefusalBacktestProfileId::AccountMultipliersNotLoaded
        | RefusalBacktestProfileId::AccountMultiplierWrongUnit
        | RefusalBacktestProfileId::ReportRiskFreeRateInvalid
        | RefusalBacktestProfileId::ReportBenchmarkBarModeOnly
        | RefusalBacktestProfileId::ReportBenchmarkSlotUnknown
        | RefusalBacktestProfileId::RiskMaximumLeverageNotPositive
        | RefusalBacktestProfileId::RiskMaximumLeverageBelowOne
        | RefusalBacktestProfileId::RiskMountLeverageCapInvalid
        | RefusalBacktestProfileId::RunClampToLeverageWithRisk
        | RefusalBacktestProfileId::RunClampToLeverageNeedsLeverage
        | RefusalBacktestProfileId::AccountSettlementPeriodNotPositive
        | RefusalBacktestProfileId::WalkforwardSearchNeedsParamscan
        | RefusalBacktestProfileId::PermutationPermutationsBelowOne
        | RefusalBacktestProfileId::PermutationWithWalkforward
        | RefusalBacktestProfileId::PermutationTrainWithoutParamscan
        | RefusalBacktestProfileId::PermutationParamscanWithoutTrain
        | RefusalBacktestProfileId::DataOnGapWithoutRequireCoverage
        | RefusalBacktestProfileId::DataMaxGapWithoutRequireCoverage
        | RefusalBacktestProfileId::DataDetailIntervalWithCashGate
        | RefusalBacktestProfileId::DataDetailIntervalWithWalkforward
        | RefusalBacktestProfileId::InputsRowUnparsed
        | RefusalBacktestProfileId::DataOptionsLedgerNotDollar
        | RefusalBacktestProfileId::StrategySdkWithRhaiFile
        | RefusalBacktestProfileId::DataFromAfterTo => {
            Raised::At(RUN_PROFILE_VALIDATE_PROFILE_BACKTEST_REFUSALS)
        }
        RefusalBacktestProfileId::WalkforwardSplitsBelowOne => {
            Raised::At(WALKFORWARD_SPLITS_BELOW_ONE_SITES)
        }
        RefusalBacktestProfileId::ReportClosedTradesNeededByRankBy => {
            Raised::At(SEARCH_DRIVER_SWEEP)
        }
        RefusalBacktestProfileId::TradingStatusCauseMismatch
        | RefusalBacktestProfileId::TradingStatusMountCause
        | RefusalBacktestProfileId::TradingStatusNotLater
        | RefusalBacktestProfileId::TradingStatusAfterDataTo
        | RefusalBacktestProfileId::NotActivePolicyWithoutSchedule => {
            Raised::At(RUN_PROFILE_TRADING_STATUS_CONFIG_PROFILE_BACKTEST_TRADING_STATUS_REFUSALS)
        }
        RefusalBacktestProfileId::DataTwoSliceForms
        | RefusalBacktestProfileId::DataSymbolsEmptyWithoutSeries
        | RefusalBacktestProfileId::DataVenueMissing
        | RefusalBacktestProfileId::DataVenueUnknown
        | RefusalBacktestProfileId::DataMarketUnknown
        | RefusalBacktestProfileId::DataMarketUnderNoProvider
        | RefusalBacktestProfileId::DataMarketWithSeries
        | RefusalBacktestProfileId::DataMarketWithFile
        | RefusalBacktestProfileId::DataMarketTickMode
        | RefusalBacktestProfileId::DataSymbolsEmpty
        | RefusalBacktestProfileId::DataSeriesForeignAccount
        | RefusalBacktestProfileId::DataDuplicateSymbol
        | RefusalBacktestProfileId::DataSeriesKindTickModeOnly
        | RefusalBacktestProfileId::ExchangeSnapToPropertiesCrossVenue => {
            Raised::At(RUN_PROFILE_VALIDATE_PROFILE_BACKTEST_VALIDATE_DATA_SLICE)
        }
        RefusalBacktestProfileId::DataIntervalCountBeside => {
            Raised::At(RUN_PROFILE_VALIDATE_PROFILE_BACKTEST_REFUSE_BESIDE_A_COUNT_WORD)
        }
        RefusalBacktestProfileId::DataIntervalCountNoLiveTape => {
            Raised::At(DATA_INTERVAL_COUNT_NO_LIVE_TAPE_SITES)
        }
        RefusalBacktestProfileId::DataSeriesMisaligned => {
            Raised::At(RUN_DISPATCH_REFUSE_RAGGED_SERIES)
        }
        RefusalBacktestProfileId::DataSeriesNoBarsInWindow => {
            Raised::At(RUN_DISPATCH_BAR_SOURCE_LOAD_SERIES_BARS)
        }
        RefusalBacktestProfileId::DataOptionsUnderlyingIntervalInvalid => {
            Raised::At(RUN_PROFILE_DATA_CFG_PROFILE_DATA_OPTIONS_UNDERLYING_INTERVAL_MS)
        }
        RefusalBacktestProfileId::DataFileFormatWithoutFile
        | RefusalBacktestProfileId::DataSourceAndFileBothSet
        | RefusalBacktestProfileId::DataSourceLaneUnknown
        | RefusalBacktestProfileId::DataFileEmpty
        | RefusalBacktestProfileId::DataSourceAndFileBarModeOnly
        | RefusalBacktestProfileId::DataFileSeriesNotOne
        | RefusalBacktestProfileId::DataFileDetailIntervalUnavailable
        | RefusalBacktestProfileId::DataFileNotInStore => {
            Raised::At(RUN_PROFILE_DATA_CFG_PROFILE_DATA_BAR_SOURCE)
        }
        RefusalBacktestProfileId::DataFileFormatInvalid => {
            Raised::At(RUN_PROFILE_DATA_CFG_PROFILE_DATA_CSV_FORMAT)
        }
        RefusalBacktestProfileId::DataOptionsTickModeOnly
        | RefusalBacktestProfileId::DataOptionsVenueAndChainMissing
        | RefusalBacktestProfileId::DataOptionsLegsEmpty
        | RefusalBacktestProfileId::DataOptionsLegEmptyOrRepeated
        | RefusalBacktestProfileId::DataOptionsLegIsRunSeries
        | RefusalBacktestProfileId::DataOptionsUnderlyingNotRunSeries
        | RefusalBacktestProfileId::DataOptionsAssumedHalfSpreadOutOfRange => {
            Raised::At(RUN_PROFILE_DATA_CFG_PROFILE_DATA_OPTIONS_CHECK)
        }
        RefusalBacktestProfileId::DataHeardStreamsTickModeOnly
        | RefusalBacktestProfileId::DataReferenceOnOwnVenue
        | RefusalBacktestProfileId::DataReferenceKindTrade
        | RefusalBacktestProfileId::DataReferenceListedTwice => {
            Raised::At(RUN_PROFILE_DATA_CFG_PROFILE_DATA_VALIDATE_HEARD)
        }
        RefusalBacktestProfileId::DataWarmupSpanInvalid
        | RefusalBacktestProfileId::DataWarmupCalendarSpan
        | RefusalBacktestProfileId::DataWarmupDurationOnTicks
        | RefusalBacktestProfileId::DataWarmupIntervalInvalid
        | RefusalBacktestProfileId::DataWarmupIntervalNotPositive => {
            Raised::At(RUN_PROFILE_DATA_CFG_PROFILE_DATA_WARMUP_STEPS)
        }
        RefusalBacktestProfileId::DataDetailIntervalBarModeOnly
        | RefusalBacktestProfileId::DataDetailIntervalInvalid
        | RefusalBacktestProfileId::DataDetailIntervalNotPositive
        | RefusalBacktestProfileId::DataDetailIntervalBaseIntervalInvalid
        | RefusalBacktestProfileId::DataDetailIntervalNotFiner => {
            Raised::At(RUN_PROFILE_DATA_CFG_PROFILE_DATA_DETAIL_INTERVAL_MS)
        }
        RefusalBacktestProfileId::DataOnGapUnknown => {
            Raised::At(RUN_PROFILE_DATA_CFG_PROFILE_DATA_ON_GAP)
        }
        RefusalBacktestProfileId::DataMaxGapSpanInvalid
        | RefusalBacktestProfileId::DataMaxGapNotPositive
        | RefusalBacktestProfileId::DataMaxGapBarCount
        | RefusalBacktestProfileId::DataMaxGapCalendarSpan => {
            Raised::At(RUN_PROFILE_DATA_CFG_PROFILE_DATA_MAX_GAP_MS)
        }
        RefusalBacktestProfileId::DataUniverseUnknown => {
            Raised::At(RUN_PROFILE_DATA_CFG_PROFILE_DATA_UNIVERSE_MODE)
        }
        RefusalBacktestProfileId::DataStreamDelayInvalid => {
            Raised::At(RUN_PROFILE_DATA_CFG_REFUSE_INVALID_DELAYS)
        }
        RefusalBacktestProfileId::ExchangeResolutionKindUnknown
        | RefusalBacktestProfileId::ExchangeResolutionWindowNotPositive
        | RefusalBacktestProfileId::ExchangeResolutionWinnerNotBinary => {
            Raised::At(RUN_PROFILE_RESOLUTION_CONFIG_VALIDATE_RESOLUTION_SHAPE)
        }
        RefusalBacktestProfileId::ExchangeResolutionWindowsWithoutWinner => {
            Raised::At(RUN_PROFILE_RESOLUTION_CONFIG_RESOLUTION_BUILD)
        }
        RefusalBacktestProfileId::PermutationRankByUnknown => {
            Raised::At(RUN_PROFILE_PERMUTATION_CONFIG_PROFILE_PERMUTATION_RANK_METRIC)
        }
        RefusalBacktestProfileId::InputsKeyNotDeclared
        | RefusalBacktestProfileId::InputsNameRefused => {
            Raised::At(RUN_DATA_PLAN_INPUTS_RESOLVE_INPUTS)
        }
        RefusalBacktestProfileId::MountsRouteRunsOneStrategy => {
            Raised::At(RUN_PROFILE_MOUNTS_CONFIG_PROFILE_BACKTEST_ONE_STRATEGY)
        }
        RefusalBacktestProfileId::MountsSymbolsEmpty => Raised::At(MOUNTS_SYMBOLS_EMPTY),
        RefusalBacktestProfileId::StrategyOrMountsMissing
        | RefusalBacktestProfileId::StrategyBesideMounts
        | RefusalBacktestProfileId::MountsStrategyFileRefused
        | RefusalBacktestProfileId::MountsStrategySdkBesideRhaiFile
        | RefusalBacktestProfileId::MountsSymbolsRepeated
        | RefusalBacktestProfileId::MountsMaxLeverageBelowOneOrNotFinite
        | RefusalBacktestProfileId::MountsMaxLeverageAboveEngine
        | RefusalBacktestProfileId::MountsMaxLossNotPositiveOrNotFinite
        | RefusalBacktestProfileId::MountsSymbolsNotInDataSlice
        | RefusalBacktestProfileId::MountsSlotTradedByNoMount
        | RefusalBacktestProfileId::MountsBesideWalkforward
        | RefusalBacktestProfileId::MountsBesideParamscan
        | RefusalBacktestProfileId::MountsBesidePermutation
        | RefusalBacktestProfileId::MountsBesideSimultaneousDecide
        | RefusalBacktestProfileId::MountsOnTickLane
        | RefusalBacktestProfileId::ExchangeInBarFillAtCloseWithMounts
        | RefusalBacktestProfileId::ExchangeInBarCommittedStopsWithMounts
        | RefusalBacktestProfileId::ReportClosedTradesOffForPortfolio => {
            Raised::At(RUN_PROFILE_MOUNTS_CONFIG_PROFILE_BACKTEST_MOUNT_REFUSALS)
        }
        RefusalBacktestProfileId::MountsFileFillsAtClose
        | RefusalBacktestProfileId::MountsOptimisticQuotesDiffer => {
            Raised::At(RUN_PROFILE_MOUNTS_CONFIG_PROFILE_BACKTEST_MOUNT_LAWS)
        }
        RefusalBacktestProfileId::MountsCostsAskedWithoutMount
        | RefusalBacktestProfileId::MountsCostsDiffer => {
            Raised::At(RUN_PROFILE_MOUNTS_CONFIG_PROFILE_BACKTEST_MOUNT_COSTS)
        }
        RefusalBacktestProfileId::MountsInputReadsDiffer => {
            Raised::At(RUN_PROFILE_MOUNTS_CONFIG_PROFILE_BACKTEST_MOUNT_INPUTS)
        }
        RefusalBacktestProfileId::MountsProfileNamesNoStrategyTable => {
            Raised::At(RUN_PROFILE_MOUNTS_CONFIG_REFUSE_STRATEGY_BESIDE_MOUNTS)
        }
        RefusalBacktestProfileId::MountsPreparedAsOneStrategyTable => {
            Raised::At(HUB_STUDIO_RUN_STRATEGY_STRATEGY_FILES_PREPARE)
        }
        RefusalBacktestProfileId::StrategyFilePathRefused => {
            Raised::At(RUN_PROFILE_PROFILE_STRATEGY_PATH_UNDER)
        }
        RefusalBacktestProfileId::StrategyFileIsLink
        | RefusalBacktestProfileId::StrategyFileUnreadable => {
            Raised::At(RUN_PROFILE_PROFILE_STRATEGY_READ_FILE)
        }
        RefusalBacktestProfileId::StrategyFileHeaderRefused
        | RefusalBacktestProfileId::StrategyParamsRefused
        | RefusalBacktestProfileId::StrategyParamsValueNotNumberForRhai => {
            Raised::At(RUN_PROFILE_PROFILE_STRATEGY_ACCEPT_TEXT)
        }
        RefusalBacktestProfileId::StrategyFileNotRead => {
            Raised::At(RUN_PROFILE_PROFILE_STRATEGY_UNREAD_FILE)
        }
        RefusalBacktestProfileId::StrategyFileRhaiCompileError => {
            Raised::At(RUN_PROFILE_PROFILE_STRATEGY_RHAI_COMPILE_ERROR)
        }
        RefusalBacktestProfileId::StrategyFileNoSandboxRoute => {
            Raised::At(RUN_PROFILE_PROFILE_STRATEGY_NO_SANDBOX_ROUTE)
        }
        RefusalBacktestProfileId::StrategyFileRhaiOrdersNeedBars
        | RefusalBacktestProfileId::StrategyFileOrdersNeedBars => {
            Raised::At(RUN_STRATEGY_BUILDER_PROFILE_STRATEGY_BUILD_ON)
        }
        RefusalBacktestProfileId::StrategyNameRhaiNoLongerRead
        | RefusalBacktestProfileId::StrategyNameNoLongerRead
        | RefusalBacktestProfileId::StrategyRhaiNoLongerRead => {
            Raised::At(RUN_PROFILE_REFUSE_RETIRED_SELECTION)
        }
        RefusalBacktestProfileId::RunDecideUnknown => Raised::At(RUN_PROFILE_DECIDE_MODE),
        RefusalBacktestProfileId::RunEngineUnknown => Raised::At(RUN_PROFILE_EVENTS_ENGINE_MODE),
        RefusalBacktestProfileId::RunEngineVectorKey
        | RefusalBacktestProfileId::RunEngineVectorDoor
        | RefusalBacktestProfileId::RunEngineVectorSpotLaw
        | RefusalBacktestProfileId::RunEngineVectorConversion
        | RefusalBacktestProfileId::RunEngineVectorSize => {
            Raised::At(RUN_VECTOR_ROUTE_KNOBS_VECTOR_UNBUILT_REFUSAL)
        }
        RefusalBacktestProfileId::RunEngineVectorRate => {
            Raised::At(RUN_VECTOR_ROUTE_REFUSE_UNBOOKED_RATES)
        }
        RefusalBacktestProfileId::RunEngineStrategyNoVector => {
            Raised::At(RUN_STRATEGY_BUILDER_PROFILE_STRATEGY_BUILD_VECTOR)
        }
        RefusalBacktestProfileId::RunEngineVectorSignals => {
            Raised::At(RUN_VECTOR_ROUTE_SIGNALS_SIDES_OF)
        }
        RefusalBacktestProfileId::RunEngineVectorFailed => {
            Raised::At(RUN_STRATEGY_BUILDER_VECTOR_SIGNALS_OF)
        }
        RefusalBacktestProfileId::RunEventsUnknown => Raised::At(RUN_PROFILE_EVENTS_EVENTS_MODE),
        RefusalBacktestProfileId::RunEventsNotBuilt => {
            Raised::At(RUN_PROFILE_EVENTS_REFUSE_UNBUILT_EVENTS)
        }
        RefusalBacktestProfileId::RunEventsBothOneRun => Raised::At(RUN_EVENTS_BOTH_ONE_RUN_SITES),
        RefusalBacktestProfileId::RunEventsCoreKey => Raised::At(RUN_CORE_ROUTE_CORE_KEY),
        RefusalBacktestProfileId::RunEventsStrategyNoCore => {
            Raised::At(RUN_STRATEGY_BUILDER_PROFILE_STRATEGY_BUILD_CORE)
        }
        RefusalBacktestProfileId::RunEventsCoreFault => Raised::At(RUN_CORE_ROUTE_DRIVE),
        RefusalBacktestProfileId::RunEventsBothUnread => Raised::At(RUN_CORE_ROUTE_BOTH_COMPARE),
        RefusalBacktestProfileId::RunEventsCoreTickChanges => {
            Raised::At(RUN_CORE_ROUTE_TICKS_TICK_OF)
        }
        RefusalBacktestProfileId::RunEventsCoreConversion
        | RefusalBacktestProfileId::RunEventsCoreSpotLaw
        | RefusalBacktestProfileId::RunEventsCoreOptionCommission
        | RefusalBacktestProfileId::RunEventsCoreCoinMargined => {
            Raised::At(RUN_CORE_ROUTE_KNOBS_CORE_UNBUILT_REFUSAL)
        }
        RefusalBacktestProfileId::RunEventsCoreRowUnpublished
        | RefusalBacktestProfileId::RunEventsCoreLedgerMissing => {
            Raised::At(RUN_CORE_ROUTE_RECORD_MOUNT_ROWS)
        }
        RefusalBacktestProfileId::AccountMarginModeIsolatedNotRun => {
            Raised::At(RUN_PROFILE_ACCOUNT_CONFIG_REFUSE_ISOLATED_MARGIN)
        }
        RefusalBacktestProfileId::AccountMarginModeUnknown => {
            Raised::At(RUN_PROFILE_ACCOUNT_CONFIG_REFUSE_UNKNOWN_MARGIN_MODE)
        }
        RefusalBacktestProfileId::StrategyParamsNotSerialized => {
            Raised::At(HUB_STUDIO_RUN_STRATEGY_LOADED_FILE_BUILDER)
        }
        RefusalBacktestProfileId::StrategyFileMountNotLoaded => {
            Raised::At(HUB_STUDIO_RUN_STRATEGY_STRATEGY_FILES_PREPARE_MOUNT)
        }
        RefusalBacktestProfileId::WalkforwardDurationUnreadable => {
            Raised::At(RUN_PROFILE_WALKFORWARD_CONFIG_SPAN_FIELD)
        }
        RefusalBacktestProfileId::WalkforwardSplitsBesideDurations
        | RefusalBacktestProfileId::WalkforwardNoWindowForm
        | RefusalBacktestProfileId::WalkforwardGapNeedsDurationForm
        | RefusalBacktestProfileId::WalkforwardDurationFormHalfDeclared => {
            Raised::At(RUN_PROFILE_WALKFORWARD_CONFIG_PROFILE_WALKFORWARD_WINDOW_FORM)
        }
        RefusalBacktestProfileId::WalkforwardCombinatorialBesideOtherForm
        | RefusalBacktestProfileId::WalkforwardCombinatorialFormHalfDeclared
        | RefusalBacktestProfileId::WalkforwardGroupsCutNoSplit
        | RefusalBacktestProfileId::WalkforwardCombinatorialConfiguresNoModeOrPurge => {
            Raised::At(RUN_PROFILE_WALKFORWARD_CONFIG_PROFILE_WALKFORWARD_COMBINATORIAL_FORM)
        }
        RefusalBacktestProfileId::WalkforwardSearchGridRenamed
        | RefusalBacktestProfileId::WalkforwardSearchUnknown => {
            Raised::At(RUN_PROFILE_WALKFORWARD_CONFIG_PROFILE_WALKFORWARD_WINDOW_SEARCH)
        }
        RefusalBacktestProfileId::WalkforwardModeUnknown => {
            Raised::At(RUN_PROFILE_WALKFORWARD_CONFIG_PROFILE_WALKFORWARD_WALK_MODE)
        }
        RefusalBacktestProfileId::WalkforwardRankByUnknown => {
            Raised::At(RUN_PROFILE_WALKFORWARD_CONFIG_PROFILE_WALKFORWARD_RANK_METRIC)
        }
        RefusalBacktestProfileId::RiskMarginCallRefused => {
            Raised::At(RUN_PROFILE_RISK_CONFIG_CHECKED_MARGIN_CALL)
        }
        RefusalBacktestProfileId::AccountAccountCurrencyUnknown => {
            Raised::At(RUN_PROFILE_ACCOUNT_CONFIG_RESOLVE_LEDGER_CURRENCY)
        }
        RefusalBacktestProfileId::AccountConversionNotACurrencyCode
        | RefusalBacktestProfileId::AccountConversionLedgerOwnCurrency
        | RefusalBacktestProfileId::AccountConversionQuoteTwice
        | RefusalBacktestProfileId::AccountConversionSeriesUnreadable
        | RefusalBacktestProfileId::AccountConversionPairDirectionUnreadable => {
            Raised::At(RUN_PROFILE_ACCOUNT_CONFIG_RESOLVE_CONVERSIONS)
        }
        RefusalBacktestProfileId::CommissionCurrencyNeedsRate => {
            Raised::At(RUN_KEPT_ROWS_KEPT_ROWS_COMMISSIONS_IN_ACCOUNT_CURRENCY)
        }
        RefusalBacktestProfileId::ExchangeQueueModelPowerNotANumber
        | RefusalBacktestProfileId::ExchangeQueueModelUnknown
        | RefusalBacktestProfileId::ExchangeQueueModelRiskAverseRespelled => {
            Raised::At(RUN_PROFILE_EXCHANGE_CONFIG_QUEUE_MODEL_KIND)
        }
        RefusalBacktestProfileId::ExchangeFillModelUnknown => {
            Raised::At(RUN_PROFILE_EXCHANGE_CONFIG_FILL_MODEL_KIND)
        }
        RefusalBacktestProfileId::RunSizerMoved => Raised::At(RUN_DISPATCH_REFUSE_RUN_SIZER),
        RefusalBacktestProfileId::RunSizerNestingTooDeep => {
            Raised::At(RUN_PROFILE_SIZER_CONFIG_PROFILE_RUN_SIZER_BUILD_AT_DEPTH)
        }
        RefusalBacktestProfileId::RunSizerKnobRequired
        | RefusalBacktestProfileId::RunSizerPortfolioHeatNeedsBase
        | RefusalBacktestProfileId::RunSizerDrawdownThrottleNeedsBase
        | RefusalBacktestProfileId::RunSizerKindUnknown
        | RefusalBacktestProfileId::RunSizerBaseUnderScalarKind => {
            Raised::At(RUN_PROFILE_SIZER_CONFIG_PROFILE_RUN_SIZER_NEED)
        }
        RefusalBacktestProfileId::EngineFeeRateNoLongerRead
        | RefusalBacktestProfileId::EngineFeeNoLongerRead
        | RefusalBacktestProfileId::EngineSlippageNoLongerRead => {
            Raised::At(RUN_COSTS_REFUSE_RUN_LEVEL_COSTS)
        }
        RefusalBacktestProfileId::ProfileKeyRenamed => Raised::At(RUN_PROFILE_REFUSE_RENAMED_KEYS),
        RefusalBacktestProfileId::PermutationTableMissing => {
            Raised::At(PERMUTATION_RUN_PERMUTATION_PROFILE)
        }
        RefusalBacktestProfileId::PermutationPermutationsZero
        | RefusalBacktestProfileId::PermutationBarModeOnly
        | RefusalBacktestProfileId::PermutationTrainingNeedsParamscan => {
            Raised::At(PERMUTATION_PERMUTATION_RUN)
        }
        RefusalBacktestProfileId::WalkforwardStepShorterThanTest
        | RefusalBacktestProfileId::WalkforwardCombinatorialNotStitched => {
            Raised::At(WALKFORWARD_WINDOWS_RESOLVE_WINDOWS_ON)
        }
        RefusalBacktestProfileId::WalkforwardSplitsTooMany => {
            Raised::At(WALKFORWARD_WINDOWS_SPLITS_TOO_MANY)
        }
        RefusalBacktestProfileId::WalkforwardCombinatorialNeedsGroups => {
            Raised::At(WALKFORWARD_WINDOWS_COMBINATORIAL_SPLITS_ON)
        }
        RefusalBacktestProfileId::WalkforwardSpanMonthsTooLong
        | RefusalBacktestProfileId::WalkforwardSpanNeedsBarInterval
        | RefusalBacktestProfileId::WalkforwardSpanMillisecondsTooLong
        | RefusalBacktestProfileId::WalkforwardSpanShorterThanOneBar => {
            Raised::At(WALKFORWARD_WINDOWS_TO_BARS)
        }
        RefusalBacktestProfileId::WalkforwardTickSeriesNotOne
        | RefusalBacktestProfileId::WalkforwardTickEventsCrossWindowEdge
        | RefusalBacktestProfileId::WalkforwardTickSeedBarIntervalMissing
        | RefusalBacktestProfileId::WalkforwardTickRangeOpenEnded => {
            Raised::At(WALKFORWARD_TICKS_TICK_WALK_PREFLIGHT)
        }
        RefusalBacktestProfileId::WalkforwardTickNoWindows
        | RefusalBacktestProfileId::WalkforwardTickWindowShorterThanWarmup => {
            Raised::At(WALKFORWARD_TICKS_TICK_WALK)
        }
        RefusalBacktestProfileId::WalkforwardTickGroupsMoreThanSeedBars
        | RefusalBacktestProfileId::WalkforwardTickGroupsShorterThanWarmup => {
            Raised::At(WALKFORWARD_TICKS_TICK_COMBINATORIAL)
        }
        RefusalBacktestProfileId::WalkforwardNoWindows
        | RefusalBacktestProfileId::WalkforwardWindowsShorterThanWarmup => {
            Raised::At(WALKFORWARD_RUNNER_WALKFORWARD_PREFLIGHT)
        }
        RefusalBacktestProfileId::WalkforwardTableMissing => {
            Raised::At(WALKFORWARD_RUNNER_WALKFORWARD_TABLE)
        }
        RefusalBacktestProfileId::WalkforwardBarModeOnly
        | RefusalBacktestProfileId::WalkforwardSeriesNotOne => {
            Raised::At(WALKFORWARD_RUNNER_ONE_SERIES_PREFLIGHT)
        }
        RefusalBacktestProfileId::WalkforwardSearchWithoutGrid => {
            Raised::At(WALKFORWARD_RUNNER_REFUSE_A_SEARCH_WITHOUT_A_GRID)
        }
        RefusalBacktestProfileId::WalkforwardTableMissingForCombinatorial => {
            Raised::At(WALKFORWARD_COMBINATORIAL_RUN_WALKFORWARD_COMBINATORIAL_PROFILE)
        }
        RefusalBacktestProfileId::WalkforwardGroupsMoreThanBars
        | RefusalBacktestProfileId::WalkforwardGroupsShorterThanWarmup => {
            Raised::At(WALKFORWARD_COMBINATORIAL_COMBINATORIAL_WALK)
        }
        RefusalBacktestProfileId::WalkforwardCombinatorialSearchWithoutGrid => {
            Raised::At(WALKFORWARD_COMBINATORIAL_REFUSE_A_SEARCHED_CUT_WITHOUT_A_GRID)
        }
        RefusalBacktestProfileId::WalkforwardCombinatorialCutUnrunnable
        | RefusalBacktestProfileId::WalkforwardCombinatorialTooManyRuns => {
            Raised::At(WALKFORWARD_COMBINATORIAL_REFUSE_AN_UNRUNNABLE_CUT)
        }
        RefusalBacktestProfileId::WalkforwardEmbargoLeavesNoTraining => {
            Raised::At(WALKFORWARD_COMBINATORIAL_COMBINATORIAL_PATHS)
        }
        RefusalBacktestProfileId::ParamscanGridTooLarge => {
            Raised::At(SEARCH_PARAMSCAN_EXPAND_PARAMSCAN_OVERRIDES)
        }
        RefusalBacktestProfileId::ParamscanAxisNotAnArray
        | RefusalBacktestProfileId::ParamscanAxisEmpty
        | RefusalBacktestProfileId::ParamscanAxisNamesEngineKey => {
            Raised::At(SEARCH_PARAMSCAN_SWEEP_AXIS_ARRAY)
        }
        RefusalBacktestProfileId::ParamscanSizeAxisUnknown
        | RefusalBacktestProfileId::ParamscanSizeKindsMixed
        | RefusalBacktestProfileId::ParamscanSizeAtrBeside => {
            Raised::At(SEARCH_PARAMSCAN_SWEEP_ENTRIES)
        }
        RefusalBacktestProfileId::ParamscanAxisNotDeclared
        | RefusalBacktestProfileId::ParamscanAxisValueRefused
        | RefusalBacktestProfileId::ParamscanAxisValueNotNumberForRhai => {
            Raised::At(RUN_PROFILE_PROFILE_STRATEGY_REFUSE_UNFIT_AXES)
        }
        RefusalBacktestProfileId::ParamscanSearchNeedsTable
        | RefusalBacktestProfileId::ParamscanAxisMixesIntegerAndFloat
        | RefusalBacktestProfileId::ParamscanAxisNotNumeric => {
            Raised::At(SEARCH_PARAMSCAN_NUMERIC_SWEEP_AXES)
        }
        RefusalBacktestProfileId::ParamscanEulerTooManyAxes => {
            Raised::At(SEARCH_EULER_NUMERIC_AXES)
        }
        RefusalBacktestProfileId::StrategyStandInRefused
        | RefusalBacktestProfileId::StrategyModelTextsRefused
        | RefusalBacktestProfileId::StrategyFileBuildRefused
        | RefusalBacktestProfileId::StrategyFileLoadRefused
        | RefusalBacktestProfileId::StrategyCostRefused
        | RefusalBacktestProfileId::StrategySlippageRefused
        | RefusalBacktestProfileId::PermutationBarsRefused => Raised::Carrier,
    }
}

/// Where `id` is raised: every cost refusal is a row of the published refusals.
pub(super) fn cost_raised_at(id: RefusalFillsCostId) -> &'static [Site] {
    match id {
        RefusalFillsCostId::NotANonNegativeNumber => FILLS_COSTS_AMOUNT,
        RefusalFillsCostId::NotATable => FILLS_COSTS_TABLE_OF,
        RefusalFillsCostId::CommissionNotOneKind => FILLS_COSTS_COMMISSION_OF,
        RefusalFillsCostId::SlippageNotOneKind
        | RefusalFillsCostId::SlippageTicksWithoutTickSize => FILLS_COSTS_SLIPPAGE_OF,
        RefusalFillsCostId::SlippageTickSizeZero => FILLS_COSTS_TICK_SIZE_OF,
        RefusalFillsCostId::CommissionRetired | RefusalFillsCostId::SlippageRetired => {
            FILLS_COSTS_RETIRED
        }
    }
}
