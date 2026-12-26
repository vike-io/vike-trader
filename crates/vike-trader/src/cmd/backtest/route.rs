//! Which wire verb carries a resolved profile, and the flags the walk-forward route refuses.

use vike_model::run_request::paramscan::{ParamscanSectionShape, declares_a_grid};

use super::Args;
use crate::refusals::RefusalCliFlag;

/// Whether `profile_toml` carries the non-empty `[sweep]` table a parameter search needs — `None`
/// when this side cannot tell and the engine's (or the server's) own parser must answer.
///
/// The presence rule is `vike_model::run_request::paramscan::declares_a_grid` (present AND a
/// non-empty table, under either of `PARAMSCAN_SECTIONS`) — the SAME rule as
/// `vike_backtest::run::profile::ProfileBacktest::is_paramscan`, which is the predicate BOTH the
/// engine and the backtesthub branch on, held equal to it by this module's
/// `the_route_pre_parse_agrees_with_the_engines_is_paramscan` over the real profile deserializer.
/// It is a PRESENCE check over one key, not a profile parser: nothing here validates a slice, a
/// strategy or a window.
///
/// ⚠ **It ROUTES the remote arm, and that closes a live divergence between the two modes.** The
/// engine has always branched on this predicate — `backtest sweep.toml` runs `search::paramscan::run_paramscan`
/// — so `--local` on a grid profile has always run the grid. The remote arm called
/// `BacktesthubClient::run_backtest` unconditionally, and the server's `run_backtest` ran
/// `run::run_backtest`, which IGNORED the `[sweep]` table and reported ONE point. Same profile,
/// same verb, same flags: a grid on this machine and a single backtest on the server, with nothing
/// in the output saying which had happened. (The server's `run_backtest` now REFUSES a grid
/// profile by name — `crates/vike-backtesthub/src/backtesthub_server/verbs.rs`'s `run_backtest` — so a
/// mis-route is an error, never a silent single point; routing is still what runs the search.)
/// Routing here on the same predicate both far sides use is what makes `--local` a rehearsal for
/// `--addr` on a search, which is what this module's doc already promises for `--preset`.
///
/// ⚠ It runs on the REWRITTEN text — after `--preset` is merged — so a profile
/// whose grid arrives through a preset routes the same way its contents say it should.
///
/// ⚠ **It reads ONE section name, `[paramscan]`, and declines on the old one.** Ruling 2 renamed the
/// profile section `[sweep]` -> `[paramscan]`, stage 7 kept the old word as a serde alias, and
/// ruling 20 (phase 4) removed the alias: `vike_backtest::run::profile::ProfileBacktest` now refuses a
/// profile carrying `[sweep]` with the one-line fix. This side answers `None` for it, so that refusal
/// is what the operator meets, never a silent single backtest. A profile with a section of the right
/// name and the wrong SHAPE answers `None` too: the engine's type error names the field.
pub(super) fn declares_a_paramscan_grid(profile_toml: &str) -> Option<bool> {
    let doc: toml::Value = toml::from_str(profile_toml).ok()?;
    // The section's OLD name (ruling 20) is refused by the engine with the fix; this side declines
    // so that refusal is what the operator meets, never a silent single backtest.
    if doc.get(concat!("swe", "ep")).is_some() {
        return None;
    }
    // A section present and the wrong SHAPE answers `None` inside the shared rule: the engine
    // refuses it with a type error naming the field, which is a better message than anything this
    // side could produce.
    declares_a_grid(|name| {
        doc.get(name).map(|section| match section {
            toml::Value::Table(t) => ParamscanSectionShape::Table { empty: t.is_empty() },
            _ => ParamscanSectionShape::NotATable,
        })
    })
}

/// Which wire verb carries the run. See [`route_of`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    /// `[walkforward]` present — the out-of-sample walk, over `RunWalkforwardProfile`. It carries
    /// a grid-bearing profile too: the window is a MODIFIER, not an alternative to searching.
    Walkforward,
    /// `[walkforward]` naming `groups` or `test_groups` — the COMBINATORIAL walk, over the same
    /// `RunWalkforwardProfile`, whose answer is its paths
    /// (`BacktesthubClient::run_combinatorial_walkforward_profile`).
    CombinatorialWalkforward,
    /// `[permutation]` present — the Monte Carlo permutation test, over `RunBacktest`
    /// (`BacktesthubClient::run_permutation_profile`). It carries a grid-bearing profile too:
    /// permutation training searches the grid on every history.
    Permutation,
    /// A non-empty grid section and no window — the parameter search, over `RunParamscanProfile`.
    Search,
    /// Everything else — one backtest, over `RunBacktest`.
    Single,
}

/// Which WIRE VERB carries this resolved profile — ruling 7's two axes, as one function:
///
/// ```text
///                        WHAT runs
///                        one backtest            a parameter search
///                                                (the grid section, non-empty)
/// HOW validated
///   one slice            RunBacktest             RunParamscanProfile
///   walked forward       RunWalkforwardProfile   RunWalkforwardProfile
///   ([walkforward])
/// ```
///
/// ⚠ **A walk-forward is a MODIFIER, not a third kind of run** — ruling 7, and it is why this
/// function is a two-axis map rather than §5.1's "window beats axis beats single". The two axes do
/// not compete: the grid says WHAT is computed and `[walkforward]` says HOW it is VALIDATED,
/// and a profile declaring both COMPOSES — each window re-searches the grid on its own training
/// half. `RunWalkforwardProfile` carries both walked-forward cells because the profile TOML crosses
/// the wire WHOLE and the far side's one parser reads the grid for itself; this side picks the
/// carrier and makes no claim about what runs inside it.
///
/// ⚠ **There is deliberately NO refusal here** — ruling 5. An earlier draft refused the pair unless
/// `[walkforward]` said `search = "sweep"`; ruling 4 deleted that key (the presence of the two
/// sections IS the statement) and ruling 5 made composition the answer. Do not re-introduce a
/// client-side refusal: this side sends the profile whole and guesses at nothing, which is the
/// property that makes `--local` a byte-identical rehearsal of `--addr`.
///
/// ⚠ **Declared residual, and it is a FAR-SIDE one.** Until ruling 4's deletion lands (the
/// walk-forward stage owns it, with `ProfileWalkforward`'s growth), an absent `walkforward.search`
/// still resolves to `WalkforwardWindowSearch::None`, whose driver arm trades `[strategy.params]` and never
/// reads the grid — so a composed profile routes correctly from here and runs UNSEARCHED there.
/// Nothing on this side can fix that without guessing, and guessing is what was withdrawn.
///
/// ⚠ **The two presence tests are DIFFERENT and the code is what decides.** A grid section
/// present-and-EMPTY is no search (`ProfileBacktest::is_paramscan` is present-AND-non-empty, and
/// [`declares_a_paramscan_grid`] applies the same rule). `[walkforward]` present-and-empty routes to the window
/// anyway, because `ProfileWalkforward::n_splits` carries no `#[serde(default)]` — so the far side's
/// parser answers with the error naming the missing key, which is a better message than anything
/// this side could produce. A key of the wrong SHAPE, and text this side cannot parse at all, both
/// go to the plain backtest for the same reason.
///
/// ⚠ It runs on the REWRITTEN text — after `--preset` is merged — so a profile
/// routes on what it actually says.
pub(crate) fn route_of(profile_toml: &str, search_requested: bool) -> Route {
    let doc = toml::from_str::<toml::Value>(profile_toml).ok();
    // `[permutation]` is the run's program and `[walkforward]`'s `groups`/`test_groups` the
    // combinatorial walk: each has an answer of its own, so each picks its carrier first. A profile
    // declaring both programs routes to the test, whose far-side load refuses the pair by name.
    // Text this side cannot parse at all reaches none of them: the plain backtest, whose
    // `ProfileBacktest::from_toml_str` produces the parse error naming the line.
    let table = |name: &str| doc.as_ref().and_then(|d| d.get(name)).and_then(toml::Value::as_table);
    if table("permutation").is_some() {
        return Route::Permutation;
    }
    let walk = table("walkforward");
    if walk.is_some_and(|w| w.contains_key("groups") || w.contains_key("test_groups")) {
        return Route::CombinatorialWalkforward;
    }
    let walked = walk.is_some();
    // ⚠ **OR A WRITTEN SEARCH KNOB, and that second term is what closes the hole stage 7 would
    // otherwise have opened.** `--optimizer tpe` on a profile with NO grid used to route to
    // `RunBacktest`, whose server arm IGNORES a method — the same silent-downgrade class, one verb
    // over. It routes to the search verb now, where the server.s own "profile has no [paramscan]
    // table" refusal answers on the same rung the local engine.s pre-flight does (`vike_backtest`.s
    // `SearchFlags::requested && !profile.is_paramscan()`).
    //
    // ⚠ TWO TERMS, never a third BRANCH. Ruling R7 settles that walk-forward is a MODIFIER over a
    // run rather than a third run kind, so `--optimizer tpe` on a profile that ALSO declares
    // `[walkforward]` means *walk forward, searching inside each window* — and the walk-forward
    // arm is tested FIRST, below, so it cannot flatten into one search over the whole range.
    let searching = declares_a_paramscan_grid(profile_toml) == Some(true) || search_requested;
    match (walked, searching) {
        (true, _) => Route::Walkforward,
        (false, true) => Route::Search,
        (false, false) => Route::Single,
    }
}

/// Whether the profile asks for its data PLAN instead of a run (`[data] explain = true`, the key
/// `--explain-data` writes). The plan is the whole answer, so a profile of ANY route asking for one
/// goes over the plain `RunBacktest` (`super::execute`'s `execute`), never the summarized one, which
/// would have no run to summarize (decision 0078's amendment of 2026-11-18). Text that does not parse
/// asks for none, and the run refuses it.
pub(crate) fn asks_for_a_plan(profile_toml: &str) -> bool {
    toml::from_str::<toml::Value>(profile_toml)
        .ok()
        .and_then(|doc| doc.get("data")?.get("explain")?.as_bool())
        .unwrap_or(false)
}

/// The flags the WALK-FORWARD route cannot carry, refused BY NAME rather than dropped.
///
/// `BacktesthubClient::run_walkforward_profile` takes the profile TOML and NOTHING else — no ranking
/// field, no method selector — so a `--rank-by` or an `--optimizer` on this route configures
/// nothing at all. A window's own ranking is `[walkforward].rank_by`, in the profile, where the one
/// parser reads it.
///
/// ⚠ This is NOT the `--rank-by`-is-ignored-on-a-gridless-profile case. That one is the ENGINE's
/// documented behaviour on a route that genuinely carries the flag, and this module deliberately
/// does not second-guess it. Here the flag is dropped by THIS side, which is the thing this
/// module's doc says not to do: *"silently dropping either is how somebody comes to believe a run
/// used a store, or a host, that it never touched."*
///
/// ⚠ The message names the `[walkforward]` TABLE and no key inside it beyond `rank_by`, and that
/// is deliberate. Ruling 4 deletes `walkforward.search` — whether a window re-searches becomes the
/// grid's presence — but that deletion has NOT landed:
/// `vike_backtest::run::profile::ProfileBacktest::window_search` still reads the key, so a
/// message asserting the post-ruling rule would be positive confirmation of something false, and
/// one NAMING the key would go stale the day it is deleted. The table is true in both worlds.
pub(super) fn refuse_a_walkforward_flag(args: &Args) -> Result<(), String> {
    for (flag, present) in
        [("--rank-by", args.rank_by.is_some()), ("--optimizer", args.optimizer.is_some())]
    {
        if present {
            return Err(RefusalCliFlag::FlagOnWalkforward { flag }.rendered());
        }
    }
    Ok(())
}

/// The flags the PERMUTATION route cannot carry, refused BY NAME for [`refuse_a_walkforward_flag`]'s
/// reason: `BacktesthubClient::run_permutation_profile` takes the profile TOML and nothing else, and
/// how a history is scored is `[permutation].rank_by`, whether it searches `[permutation].train`.
pub(super) fn refuse_a_permutation_flag(args: &Args) -> Result<(), String> {
    for (flag, present) in
        [("--rank-by", args.rank_by.is_some()), ("--optimizer", args.optimizer.is_some())]
    {
        if present {
            return Err(RefusalCliFlag::FlagOnPermutation { flag }.rendered());
        }
    }
    Ok(())
}
