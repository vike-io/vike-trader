//! The "this name moved" HINT for user Rust source: the market-data names a file still reaches
//! through `vike_model`, and the one-line fix, for an operator whose strategy or study stopped
//! compiling with rustc's bare "unresolved import". And its sibling, the "this name was renamed"
//! hint ([`RENAMED_NAMES`], [`renamed_name_hint`]): old name -> new name, each row naming the path a
//! file reaches the OLD name through: the seam names the one broker interface renamed through
//! `vike_model` (`HftBroker` is `OrderBroker` now), the order language's words plan 2b aligned
//! through `vike_tactics` (`Header` is `RuleDefaults`, `Side` is `vike_model::OrderSide`), and the
//! Heikin-Ashi candles through `vike_indicators::strategy_kit`, the names phase 4's abbreviation pass
//! spelled out on the strategy template's surface (`vike_model`'s `share_qty` is `share_quantity` now,
//! `vike_mm` is `vike_market_making`); and its market-data twin
//! ([`RENAMED_MARKETDATA_NAMES`], [`renamed_marketdata_hint`]) for a name renamed at
//! `vike_marketdata`'s root after it moved there (`QuoteTick` is `TickQuote`), a table of its own
//! because the moved hint reads it too ([`current_marketdata_name`]). And the order language's
//! commission and slippage, whose variants are THE cost type's constructors now (`Percent(p)` is
//! `vike_model::Commission::percent(p)` and `vike_model::Slippage::percent(p)`, [`commission_hint`],
//! [`slippage_hint`]). And a renamed METHOD of the order seam, which no path reaches
//! ([`RENAMED_METHODS`], [`renamed_method_hint`]: decision 0305's one word for changing a resting order).
//! And a member of the strategy seam the SDK of `ABI_VERSION` 21 RE-SIGNED or removed under its own name
//! ([`RESIGNED_MEMBERS`], [`resigned_member_hint`]): the input reads by place, the reference venue typed,
//! the schedule hook gone. And the order language's trade-size helpers sdk-17 folded into ONE calculation,
//! `vike_tactics::TacticsSizing::order_units_for` over a size built by its `vike_model` function, with
//! `RuleDefaults`' `size`, which became the strategy's `size` param ([`REMOVED_SIZERS`], [`RULE_DEFAULTS_SIZE`],
//! [`sizing_hint`]): a call's shape is no path, so `strategy migrate` carries none of them and the line is the fix.
//! And the order language's methods and `RuleDefaults` fields the trading-names step 2
//! renamed ([`RENAMED_LANGUAGE_MEMBERS`], [`renamed_language_hint`]).
//!
//! The bar, tick, book and consolidator names live ONLY at `vike_marketdata`'s root
//! ([`MOVED_NAMES`] is the list). The builder never edits a file. What may rewrite one is the
//! user's own opt-in `vike-trader strategy migrate` and Studio's Apply (decision 0296 verdict 4, which
//! superseded the ruling that the tooling only hints), through `super::source_edits`, which carries
//! these tables as data. The builder shows every hint ([`source_hints`]) next to rustc's own error
//! and never instead of it, for a strategy file and a research study file alike
//! (`crates/vike-strategy-builder/src/render.rs`'s `build_strategy_file`, appended to a `Compile`
//! failure). The two compiled user-code hosts' build scripts that also printed them are gone (a
//! study became a FILE on 2026-11-15, decision 0284).
//!
//! ⚠ **[`RENAMED_NAMES`] holds BOTH spellings of each renamed name, so the scripted renames must
//! leave this file and its test alone** (they rewrite every other spelling): the old name is the
//! needle, the new one the fix.
//!
//! [`moved_name_hint`] reads source TEXT, not a syntax tree: comments, string and char literals are
//! blanked first, then every `vike_model` `::` path is followed — one name, a `{ .. }` group,
//! groups nested in groups, any layout across lines. A group item that goes on into a sub-module
//! (`params::Params`, `strategy::{..}`) names nothing at the root and is skipped; so are `self`,
//! `*` and an `as` rename's new name. A glob import names nothing, so it gets no hint.
//!
//! ⚠ **No literal in this module, its tests or its callers spells `vike_model` and a moved name
//! joined by `::`, nor `vike_tactics` and an old order-language word, nor an
//! old name of the abbreviation pass or a removed trade-size helper whole.** The codemods rewrite every
//! such spelling they find, string literals included, so a needle or a golden source written that
//! way would be rewritten into the NEW spelling and the hint would test nothing. Every one is built
//! from parts (`format!("{}::{}", "vike_model", name)`, `concat!("share", "_qty")`), and the message itself never needs the old
//! spelling.
//!
//! Pure: no file, no environment and no clock.

/// The names that left `vike_model`'s root for `vike_marketdata`'s: the market-data codemod's name
/// table, in its order. `crates/vike-model/tests/host_build/moved_name.rs` compiles a `use` of
/// every one from `vike_marketdata` and compares it with this list, so a name missing there or
/// spelled wrong here fails a test.
pub const MOVED_NAMES: [&str; 17] = [
    "Bar",
    "BarConsolidator",
    "BookLevel",
    "BookUpdate",
    "BookUpdateKind",
    "DeltaDecision",
    "FillSim",
    "L2Book",
    "OptionKind",
    "QuoteTick",
    "SeqPolicy",
    "TradeTick",
    "book_taker_price",
    "consolidate_quotes",
    "consolidate_trades",
    "quote_tick_to_bar",
    "trade_tick_to_bar",
];

/// The names a user file may still write that were RENAMED, `(root, old, new)`: `root` is the path
/// (a crate, or a crate's module) the file reaches the OLD name through, `new` the name there now,
/// or its full path when it left. Rooted at `vike_model`: the one broker interface (`Broker`,
/// `HftBroker` and the blueprint's `MultiHftBroker` are all `OrderBroker`), the seam names the
/// one-broker wave renames, the phase-4 floor renames and the order client id names the abbreviation
/// pass spelled out (owner 2026-11-11). Rooted at `vike_tactics`: the order
/// language's words plan 2b aligned (its section 8, approved by the owner 2026-11-13). Rooted at
/// `vike_indicators::strategy_kit`: the Heikin-Ashi candles, which a file derived from a gallery
/// rule may name (owner 2026-11-13). Also rooted at `vike_model`: the root names phase 4's abbreviation
/// pass spelled out; rooted at the old `vike_mm`:
/// every public root name of the crate, which is `vike_market_making` now (G14). Only names a user file can reach there are rows: the test
/// doubles are not, nor the rest of the strategy gallery's vocabulary, which the strategy template
/// never reached. `crates/vike-model/tests/host_build/renamed_targets.rs` holds the `vike_model` rows'
/// names against that root and `crates/vike-tactics/tests/renamed_names.rs` the `vike_tactics`
/// rows' and
/// `crates/vike-market-making/src/tests/renamed_names.rs` the maker crate's, so a misspelled one fails a test.
/// Last, the trade charge's names the owner's word of 2026-12-25 moved to «commission», subject word first: the
/// schedule type and the two round-trip functions at `vike_model`'s root, and the maker's floor re-arm under both
/// crate names. ⚠ Each of those old needles is built from parts, for [`RENAMED_FIELDS`]' reason.
pub const RENAMED_NAMES: [(&str, &str, &str); 43] = [
    (OLD_ROOT, "Broker", "OrderBroker"),
    (OLD_ROOT, "HftBroker", "OrderBroker"),
    (OLD_ROOT, "MultiHftBroker", "OrderBroker"),
    (OLD_ROOT, "TaggedOrder", "OrderPlacement"),
    (OLD_ROOT, "OrderLifecycle", "OrderEvent"),
    (OLD_ROOT, "ClosedRow", "TradeClosedRow"),
    (OLD_ROOT, "BarrierHit", "TripleBarrierHit"),
    (OLD_ROOT, "BarrierKind", "TripleBarrierKind"),
    (OLD_ROOT, "ControllerParams", "PositionControllerParams"),
    (OLD_ROOT, "MarkTick", "TickMark"),
    (OLD_ROOT, "ResolvedGrid", "Grid"),
    (OLD_ROOT, "DataDelay", "StreamDelay"),
    (OLD_ROOT, "PegTo", "OrderPeg"),
    (OLD_ROOT, concat!("share", "_qty"), "share_quantity"),
    (OLD_ROOT, concat!("tif", "_expired"), "time_in_force_expired"),
    (OLD_ROOT, "InstanceOrigin", "OrderClientIdOrigin"),
    (OLD_ROOT, "OriginError", "OrderClientIdOriginError"),
    (OLD_ROOT, "is_valid_crypto_coid", "is_valid_crypto_order_client_id"),
    (OLD_ROOT, concat!("Fee", "Schedule"), "CommissionSchedule"),
    (OLD_ROOT, concat!("maker_round_trip", "_commission"), "commission_round_trip_maker"),
    (OLD_ROOT, concat!("xemm_round_trip", "_commission"), "commission_round_trip_xemm"),
    (LANGUAGE_ROOT, "Side", "vike_model::OrderSide"),
    (LANGUAGE_ROOT, "Header", "RuleDefaults"),
    (LANGUAGE_ROOT, "Run", "RuleRun"),
    (LANGUAGE_ROOT, "RunOptions", "RuleRunOptions"),
    (LANGUAGE_ROOT, "Sizing", "TacticsSizing"),
    (LANGUAGE_ROOT, "Input", "TacticsInput"),
    (LANGUAGE_ROOT, "Entry", "TacticsEntry"),
    (LANGUAGE_ROOT, "Order", "TacticsOrder"),
    (LANGUAGE_ROOT, "Close", "TacticsClose"),
    (LANGUAGE_ROOT, "Exit", "TacticsExit"),
    (LANGUAGE_ROOT, "Trail", "TacticsTrail"),
    (LANGUAGE_ROOT, "Lot", "TacticsBookLot"),
    (LANGUAGE_ROOT, "Binding", "TacticsBookBinding"),
    (LANGUAGE_ROOT, "Every", "HigherTimeframePeriod"),
    (LANGUAGE_ROOT, "HistoryBefore", "HigherTimeframeHistoryBefore"),
    (KIT_ROOT, "Candles", "HeikinAshiCandles"),
    (MAKER_ROOT, "reward", "vike_market_making::reward"),
    (MAKER_ROOT, "OwnBookFiltration", "vike_market_making::OwnBookFiltration"),
    (MAKER_ROOT, "SpreadMakerPreset", "vike_market_making::SpreadMakerPreset"),
    (MAKER_ROOT, OLD_FLOOR_REARM, "vike_market_making::commission_floor_rearm"),
    (MAKER_ROOT, "MakerParamError", "vike_market_making::MakerParamError"),
    ("vike_market_making", OLD_FLOOR_REARM, "commission_floor_rearm"),
];

/// The `vike_marketdata` root names RENAMED after they moved there, `(old, new)`: the `L2Book` and
/// `Tick` family roots of the phase-4 floor renames. A moved name's hint writes the CURRENT name
/// ([`current_marketdata_name`]), and a file still naming an old one through `vike_marketdata` draws
/// [`renamed_marketdata_hint`]. `crates/vike-model/tests/host_build/moved_name.rs` resolves every new
/// name at that root.
pub const RENAMED_MARKETDATA_NAMES: [(&str, &str); 8] = [
    ("BookLevel", "L2BookLevel"),
    ("BookUpdate", "L2BookUpdate"),
    ("BookUpdateKind", "L2BookUpdateKind"),
    ("DeltaDecision", "L2BookDeltaDecision"),
    ("FillSim", "L2BookFillSimulation"),
    ("QuoteTick", "TickQuote"),
    ("SeqPolicy", "L2BookSequencePolicy"),
    ("TradeTick", "TickTrade"),
];

/// The FIELDS the phase-4 renames gave a whole word on the types a user file reads (`Bar`, the ticks,
/// the book update, the fill and order events), `(old, new)`. Nothing answers to an old name: a file
/// that reads one stops compiling (or, for a Rhai file, is refused), and [`renamed_field_hint`] is the
/// one-line fix beside that error. ⚠ Each old needle is built from parts: the scripted rename
/// rewrites every field and literal spelling it finds, so a whole one here would become the new word.
/// The rest are a trade's charge named «commission» (the owner's word of 2026-12-25), on `Fill`,
/// `TradeClosedOpenLot`, `PositionSizerPercentEquity` (its per-unit charge is the lot's row), `MountFacts` and
/// `AsParams`, which only a Rust file reads, so they are no [`RENAMED_FIELDS_RHAI`] rows.
/// `PositionLiquidated` keeps its own field of the first's old name (a liquidation's charge is no commission).
pub const RENAMED_FIELDS: [(&str, &str); 8] = [
    (concat!("t", "s"), "timestamp"),
    (concat!("se", "q"), "sequence"),
    (concat!("fe", "e"), "commission"),
    (concat!("fe", "e_per_unit"), "commission_per_unit"),
    (concat!("fe", "e_per_order"), "commission_per_order"),
    (concat!("static_round_trip", "_fee_rate"), "commission_round_trip_rate_static"),
    (concat!("account_round_trip", "_fee_rate"), "commission_round_trip_rate_account"),
    (concat!("round_trip", "_fee_rate"), "commission_round_trip_rate"),
];

/// The [`RENAMED_FIELDS`] rows a Rhai script reads as properties, the phase-4 two: what the Rhai refusals and
/// hints go by (`super::source_edits::builtin_rhai_renames`, a study's old getters, an indicator's bar).
pub const RENAMED_FIELDS_RHAI: [(&str, &str); 2] = [RENAMED_FIELDS[0], RENAMED_FIELDS[1]];

/// The METHODS a user file may still call by an old name, `(old, new)`: `vike_model::OrderBroker`'s change of a
/// resting order, one word since decision 0305 (item 7). A method call is no path, so [`RENAMED_NAMES`] cannot
/// hold it; [`renamed_method_hint`] is the one-line fix beside rustc's "no method named" error. ⚠ The old
/// needle is built from parts, for [`RENAMED_FIELDS`]' reason.
pub const RENAMED_METHODS: [(&str, &str); 1] = [(concat!("am", "end"), "modify")];

/// The order language's members the trading-names step 2 renamed (the owner's word of 2026-12-17: one word a
/// concept, the same in Rust and Rhai), `(owner, old, new)`, `owner` the `vike_tactics` type the member is on: the
/// two percent levels of `TacticsExit` and the two reads of `Tactics` are METHODS (a call `.old(`), the
/// `RuleDefaults` rows FIELDS (a field of a `RuleDefaults { … }` literal or pattern). [`renamed_language_hint`] is the
/// one-line fix beside rustc's error; `super::source_edits::builtin_renames` carries each as a member row, and the
/// SDK step into 17 as its rename table's (`xtask/src/sdk/report.rs`'s `DECLARED_RENAMES` for the two the report
/// cannot pair). The Rhai spelling of the four methods is `vike_rhai`'s `RENAMED_METHODS`. ⚠ Each old needle is
/// built from parts, for [`RENAMED_FIELDS`]' reason.
pub const RENAMED_LANGUAGE_MEMBERS: [(&str, &str, &str); 6] = [
    ("TacticsExit", concat!("stop", "_pct"), "percent_stop"),
    ("TacticsExit", concat!("take", "_pct"), "percent_take"),
    ("Tactics", concat!("lo", "ts"), "open_trades"),
    ("Tactics", concat!("avg", "_cost"), "avg_entry_price"),
    ("RuleDefaults", concat!("fe", "e"), "commission"),
    ("RuleDefaults", concat!("pyramid", "ing"), "entries_max"),
];

/// The members of the strategy seam (`vike_model::OrderBroker`, `vike_model::Strategy`) the SDK of `ABI_VERSION` 21
/// RE-SIGNED or removed under the same name, `(name, fix)`: a file that CALLS one (`x.name(`) or DEFINES one (`fn
/// name(`) draws [`resigned_member_hint`], the one-line fix beside rustc's mismatched-types or "not a member"
/// error. `input` and `input_whole` are no rows: `vike_tactics::Tactics` keeps both by name, so a file calling them
/// there builds; the `input_bars` row names all three.
pub const RESIGNED_MEMBERS: [(&str, &str); 9] = [
    (
        "deny",
        "takes the refusal as a typed error now, a `vike_errors::ErrorCode` (an `error_enum!` refusal's \
         `error_code()`), never words: write `deny(symbol, label, qty, error)` (and `error: ErrorCode` in a test \
         broker's `fn deny`)",
    ),
    (
        "input_bars",
        "takes the input's place now, a `vike_model::InputId`: write `InputId::nth(k)`, `k` the input's place in \
         what `Strategy::inputs` returns (`OrderBroker::input` and `input_whole` take it too)",
    ),
    (
        "input_bars_at",
        "is gone: write `input_bars(vike_model::InputId::nth(k))`, `k` the input's place in `Strategy::inputs`",
    ),
    (
        "input_whole_at",
        "is gone: write `input_whole(vike_model::InputId::nth(k))`, `k` the input's place in `Strategy::inputs`",
    ),
    (
        "input_index",
        "is gone: an input is read by its place, `vike_model::InputId::nth(k)`, `k` its place in `Strategy::inputs`",
    ),
    (
        "input_names",
        "is gone: the inputs are the ones `Strategy::inputs` returns, read by place with `vike_model::InputId::nth(k)`",
    ),
    (
        "on_tick_quote_reference",
        "takes the venue as a `vike_model::Venue` now: write `venue: Venue` in the signature and compare with \
         `Venue::Okx` (`venue.word()` is its text)",
    ),
    (
        "on_schedule",
        "is gone with the schedule: test the time in `on_bar` or on a tick (`broker.now()`) and delete the hook",
    ),
    (
        "schedules",
        "is gone with the schedule hook: test the time in `on_bar` or on a tick (`broker.now()`) and delete it",
    ),
];

/// The order event kinds (`vike_model::OrderEventKind`) the SDK of `ABI_VERSION` 21 RE-SHAPED, `(variant, fix)`: each
/// lost its `reason` words for typed fields (SPEC_NO_TEXT §2). A file that builds or matches one with its old field
/// (`Canceled { reason`) draws [`resigned_member_hint`]'s line for it beside rustc's "no field `reason`" error; one
/// that matches `{ .. }` builds as it is. `strategy migrate` cannot rewrite a field's shape, so this is the fix.
pub const RESHAPED_ORDER_EVENTS: [(&str, &str); 5] = [
    (
        "Rejected",
        "carries `error: vike_errors::NestedError` and `cause: Option<RejectCause>` in place of `reason`",
    ),
    ("Denied", "carries `error: vike_errors::NestedError` beside `denial` in place of `reason`"),
    (
        "Canceled",
        "carries `cause: CancelCause` and `error: Option<vike_errors::NestedError>` in place of `reason`",
    ),
    (
        "ModifyDenied",
        "carries `error: vike_errors::NestedError` beside `denial` in place of `reason`",
    ),
    ("ModifyRejected", "carries `error: vike_errors::NestedError` in place of `reason`"),
];

/// The order language's trade-size helpers sdk-17 removed for ONE calculation,
/// `vike_tactics::TacticsSizing::order_units_for(size, price)` over a size built by its `vike_model` function,
/// `(name, fix)`: the two free functions a file reaches through `vike_tactics::sizing` and the two methods it calls on
/// a `TacticsSizing` (`x.name(`). Each draws [`sizing_hint`]'s line beside rustc's error. ⚠ Every old spelling is
/// built from parts, for [`RENAMED_FIELDS`]' reason.
pub const REMOVED_SIZERS: [(&str, &str); 4] = [
    (
        concat!("share", "_of_worth"),
        concat!(
            "`share",
            "_of_worth(&s, p, price)` is now `s.order_units_for(percent_of_equity(p), price)` \
             (`use vike_model::percent_of_equity;`)"
        ),
    ),
    (
        concat!("cash", "_worth"),
        concat!(
            "`cash",
            "_worth(&s, c, price)` is now `s.order_units_for(order_value(c), price)` \
             (`use vike_model::order_value;`)"
        ),
    ),
    (
        concat!("size_for", "_share"),
        concat!(
            "`s.size_for",
            "_share(f, price)` is now `s.order_units_for(percent_of_equity(f * 100.0), price)` (`f` a \
             fraction, 0.1 for 10%, and `percent_of_equity` a percent; `use vike_model::percent_of_equity;`)"
        ),
    ),
    (
        concat!("size_for", "_cash"),
        concat!(
            "`s.size_for",
            "_cash(c, price)` is now `s.order_units_for(order_value(c), price)` \
             (`use vike_model::order_value;`)"
        ),
    ),
];

/// [`sizing_hint`]'s line after the [`REMOVED_SIZERS`] rows it drew: what the one calculation answers, which the old
/// helpers' `f64` did not.
pub const ORDER_UNITS_FOR_ANSWER: &str = "`order_units_for` answers `Result<f64, TradeSize>`: `.size(..)` takes \
     it as it is; as a number, `.unwrap_or(0.0)` (only a `percent_risk` or `percent_risk_atr` size, which needs the \
     entry's stop or ATR, is handed back as `Err`)";

/// [`sizing_hint`]'s line for a `vike_tactics::RuleDefaults` built or matched with the `size` field sdk-17 removed.
pub const RULE_DEFAULTS_SIZE: &str = "`RuleDefaults` has no `size` now: delete it; an entry that \
     states no size takes the strategy's `size` param (`[params.size]` in the file header, `type = \
     \"size\"`, `default = { percent_of_equity = 10 }`; 10% of equity with none), and one that states \
     its own writes `.size(..)`";

/// The module the removed free sizing functions were reached through.
const SIZING_ROOT: &str = "vike_tactics::sizing";

/// The crate the market-data names left, a constant so no needle in this module is a joined literal.
pub(super) const OLD_ROOT: &str = "vike_model";

/// The crate the names moved to.
pub(super) const MARKETDATA_ROOT: &str = "vike_marketdata";

/// The order language's crate, a constant for the same reason.
pub(super) const LANGUAGE_ROOT: &str = "vike_tactics";

/// The indicators' module of what a strategy file reads beside the registry (`Candles`' home).
const KIT_ROOT: &str = "vike_indicators::strategy_kit";

/// The market maker's crate under its OLD name (G14 renamed it `vike_market_making`), built from
/// parts so the crate-name rewrite cannot reach the needle.
const MAKER_ROOT: &str = concat!("vike", "_mm");

/// The maker's floor re-arm under its name before the commission rename, built from parts for the same reason.
const OLD_FLOOR_REARM: &str = concat!("rearm_", "fee", "_floor");

/// The names the order language's commission had, reached through `vike_tactics`: its first one and the
/// plan-2b one. It is THE cost type's `vike_model::Commission` since the owner's word of 2026-11-19, and its
/// variants are that type's constructors ([`commission_hint`]).
pub(super) const OLD_COMMISSIONS: [&str; 2] = ["Commission", concat!("RuleDefaults", "Fee")];

/// The order language's slippage, reached through `vike_tactics`: THE cost type's `vike_model::Slippage` since
/// the same word, its variants that type's constructors ([`slippage_hint`]).
pub(super) const OLD_SLIPPAGES: [&str; 1] = [concat!("RuleDefaults", "Slippage")];

/// Every hint `source` draws, the moved one first, each ONE line: what each entry point prints. The
/// last two are not a name's: an old state signature (`super::state_signature`'s `state_hint`) and a
/// bar's or a tick's symbol read as a `String` (`super::row_symbol`'s `symbol_hint`).
pub fn source_hints(source: &str) -> Vec<String> {
    [
        moved_name_hint(source),
        renamed_name_hint(source),
        renamed_marketdata_hint(source),
        renamed_field_hint(source, None),
        renamed_method_hint(source),
        renamed_language_hint(source),
        resigned_member_hint(source),
        commission_hint(source),
        slippage_hint(source),
        sizing_hint(source),
        super::state_signature::state_hint(source),
        super::row_symbol::symbol_hint(source),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The name `vike_marketdata`'s root spells today for a [`MOVED_NAMES`] entry: its
/// [`RENAMED_MARKETDATA_NAMES`] new name, or the entry itself.
pub fn current_marketdata_name(name: &'static str) -> &'static str {
    RENAMED_MARKETDATA_NAMES.iter().find(|(old, _)| *old == name).map_or(name, |(_, new)| new)
}

/// ONE operator-facing message for one file of user source, or `None` when the file reaches no
/// moved name through `vike_model`. Names come in the order the file first mentions them, each
/// once. The message is ONE line (a `cargo:warning=` directive cannot carry two):
///
/// ```text
/// `Bar` moved from `vike_model` to `vike_marketdata`: write `use vike_marketdata::Bar;`, keep the rest in `use vike_model::{…}`, and start any inline path to it with `vike_marketdata::`
/// ```
pub fn moved_name_hint(source: &str) -> Option<String> {
    let names = names_in(source, OLD_ROOT, &MOVED_NAMES);
    if names.is_empty() {
        return None;
    }
    let listed: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    let current: Vec<&str> = names.iter().map(|n| current_marketdata_name(n)).collect();
    let (import, pronoun) = match current.as_slice() {
        [one] => ((*one).to_string(), "it"),
        many => (format!("{{{}}}", many.join(", ")), "them"),
    };
    Some(format!(
        "{} moved from `{OLD_ROOT}` to `vike_marketdata`: write `use vike_marketdata::{import};`, \
         keep the rest in `use {OLD_ROOT}::{{…}}`, and start any inline path to {pronoun} with \
         `vike_marketdata::`",
        listed.join(", ")
    ))
}

/// ONE operator-facing line for one file of user source that still reaches a RENAMED name through
/// its row's root ([`RENAMED_NAMES`]), or `None`. Names come in the order the file first mentions
/// them, each once, one clause per root in the table's order:
///
/// ```text
/// `HftBroker` is now `OrderBroker` in `vike_model`: write the new name wherever the file names the old one
/// `HftBroker` is now `OrderBroker` in `vike_model`; `Side` is now `vike_model::OrderSide` in `vike_tactics`: write the new name wherever the file names the old one
/// ```
pub fn renamed_name_hint(source: &str) -> Option<String> {
    let mut roots: Vec<&'static str> = Vec::new();
    for (root, _, _) in RENAMED_NAMES {
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    let clauses: Vec<String> = roots
        .iter()
        .filter_map(|root| {
            let rows: Vec<(&'static str, &'static str)> = RENAMED_NAMES
                .iter()
                .filter(|(r, _, _)| r == root)
                .map(|(_, old, new)| (*old, *new))
                .collect();
            renamed_clause(source, root, &rows)
        })
        .collect();
    (!clauses.is_empty()).then(|| {
        format!("{}: write the new name wherever the file names the old one", clauses.join("; "))
    })
}

/// The same line for a file that still reaches a name RENAMED at `vike_marketdata`'s root
/// ([`RENAMED_MARKETDATA_NAMES`]), or `None`:
///
/// ```text
/// `QuoteTick` is now `TickQuote` in `vike_marketdata`: write the new name wherever the file names the old one
/// ```
pub fn renamed_marketdata_hint(source: &str) -> Option<String> {
    renamed_hint(source, MARKETDATA_ROOT, &RENAMED_MARKETDATA_NAMES)
}

fn renamed_hint(
    source: &str,
    root: &str,
    table: &[(&'static str, &'static str)],
) -> Option<String> {
    renamed_clause(source, root, table)
        .map(|clause| format!("{clause}: write the new name wherever the file names the old one"))
}

/// "`old` is now `new`, … in `root`" for the names of `table` that `source` reaches through `root`.
fn renamed_clause(
    source: &str,
    root: &str,
    table: &[(&'static str, &'static str)],
) -> Option<String> {
    let olds: Vec<&'static str> = table.iter().map(|(old, _)| *old).collect();
    let names = names_in(source, root, &olds);
    if names.is_empty() {
        return None;
    }
    let pairs: Vec<String> = names
        .iter()
        .filter_map(|old| table.iter().find(|(o, _)| o == old))
        .map(|(old, new)| format!("`{old}` is now `{new}`"))
        .collect();
    Some(format!("{} in `{root}`", pairs.join(", ")))
}

/// ONE line for a source that still READS a renamed field ([`RENAMED_FIELDS`]: `x.old`, never a
/// method call `x.old()`), or `None`. `receiver` narrows it to reads off one name (a Rhai indicator's
/// `on_bar` parameter) and to the rows a script reads ([`RENAMED_FIELDS_RHAI`]); `None` takes every
/// receiver, so a file's own field of that name draws the
/// hint too (it is a hint beside rustc's error, never instead of it). Names come in the order the
/// file first reads them, each once:
///
/// ```text
/// `.ts` is now `.timestamp` on vike's types: write the new name wherever the file reads the old one
/// ```
pub fn renamed_field_hint(source: &str, receiver: Option<&str>) -> Option<String> {
    let toks = tokens(source);
    let rows: &[(&str, &str)] =
        if receiver.is_some() { &RENAMED_FIELDS_RHAI } else { &RENAMED_FIELDS };
    let mut found: Vec<&(&str, &str)> = Vec::new();
    for (k, tok) in toks.iter().enumerate() {
        let (Tok::Dot, Some(Tok::Ident(name))) = (tok, toks.get(k + 1)) else { continue };
        if toks.get(k + 2) == Some(&Tok::Paren) {
            continue;
        }
        if let Some(r) = receiver
            && (k == 0 || toks[k - 1] != Tok::Ident(r))
        {
            continue;
        }
        if let Some(row) = rows.iter().find(|(old, _)| old == name)
            && !found.contains(&row)
        {
            found.push(row);
        }
    }
    if found.is_empty() {
        return None;
    }
    let pairs: Vec<String> =
        found.iter().map(|(old, new)| format!("`.{old}` is now `.{new}`")).collect();
    Some(format!(
        "{} on vike's types: write the new name wherever the file reads the old one",
        pairs.join(", ")
    ))
}

/// ONE line for a source that still CALLS a renamed method ([`RENAMED_METHODS`]: `x.old(`, never a field read
/// `x.old`), or `None`. Names come in the order the file first calls them, each once (`<old>` stands for the
/// row's old name):
///
/// ```text
/// `.<old>(` is now `.modify(` on `vike_model::OrderBroker`: write the new name wherever the file calls the old one
/// ```
pub fn renamed_method_hint(source: &str) -> Option<String> {
    let toks = tokens(source);
    let mut found: Vec<&(&str, &str)> = Vec::new();
    for (k, tok) in toks.iter().enumerate() {
        let (Tok::Dot, Some(Tok::Ident(name)), Some(Tok::Paren)) =
            (tok, toks.get(k + 1), toks.get(k + 2))
        else {
            continue;
        };
        if let Some(row) = RENAMED_METHODS.iter().find(|(old, _)| old == name)
            && !found.contains(&row)
        {
            found.push(row);
        }
    }
    if found.is_empty() {
        return None;
    }
    let pairs: Vec<String> =
        found.iter().map(|(old, new)| format!("`.{old}(` is now `.{new}(`")).collect();
    Some(format!(
        "{} on `{OLD_ROOT}::OrderBroker`: write the new name wherever the file calls the old one",
        pairs.join(", ")
    ))
}

/// ONE line for a source that still CALLS a renamed order-language method (`x.old(`) or names a renamed field in an
/// `Owner { … }` literal or pattern ([`RENAMED_LANGUAGE_MEMBERS`]), or `None`. Rows come in the order the file first
/// reaches them, each once (`<old>` stands for a row's old name):
///
/// ```text
/// `<old>` is now `percent_stop` on `vike_tactics::TacticsExit`, `<old>` is now `commission` on `vike_tactics::RuleDefaults`: write the new name wherever the file names the old one
/// ```
pub fn renamed_language_hint(source: &str) -> Option<String> {
    let (toks, spans) = lex(source);
    let mut found: Vec<&(&str, &str, &str)> = Vec::new();
    for (k, tok) in toks.iter().enumerate() {
        let rows: Vec<&(&str, &str, &str)> = match (tok, toks.get(k + 1), toks.get(k + 2)) {
            (Tok::Dot, Some(Tok::Ident(name)), Some(Tok::Paren)) => {
                RENAMED_LANGUAGE_MEMBERS.iter().filter(|(_, old, _)| old == name).collect()
            }
            (Tok::Ident(owner), Some(Tok::Open), _) => literal_fields(source, &toks, &spans, k + 1)
                .into_iter()
                .filter_map(|j| {
                    RENAMED_LANGUAGE_MEMBERS
                        .iter()
                        .find(|(o, old, _)| o == owner && toks[j] == Tok::Ident(old))
                })
                .collect(),
            _ => continue,
        };
        for row in rows {
            if !found.contains(&row) {
                found.push(row);
            }
        }
    }
    if found.is_empty() {
        return None;
    }
    let pairs: Vec<String> = found
        .iter()
        .map(|(owner, old, new)| format!("`{old}` is now `{new}` on `{LANGUAGE_ROOT}::{owner}`"))
        .collect();
    Some(format!("{}: write the new name wherever the file names the old one", pairs.join(", ")))
}

/// The token indices of the field names a `{ … }` literal or pattern whose `{` is token `open` writes at its own depth:
/// an identifier that starts an item (just after the `{` or a `,`) and is followed by a `:`, a `,` or the `}` (a
/// shorthand field), so neither `..base` nor a value's own tokens. `src` and `spans` are [`lex`]'s, which tell a `:`
/// from the other tokens it lexes alike. shortcut: `(` and `)` are not counted, so a call's argument written after a
/// comma inside the literal (`f(a, x, b)`) reads as a field; every caller's build judges it (a hint, or an edit
/// `super::source_edits` checks by building).
pub(super) fn literal_fields(
    src: &str,
    toks: &[Tok<'_>],
    spans: &[std::ops::Range<usize>],
    open: usize,
) -> Vec<usize> {
    let mut found = Vec::new();
    let mut depth = 0usize;
    for i in open..toks.len() {
        match toks[i] {
            Tok::Open => depth += 1,
            Tok::Close if depth <= 1 => break,
            Tok::Close => depth -= 1,
            Tok::Ident(_) if depth == 1 && matches!(toks[i - 1], Tok::Open | Tok::Comma) => {
                let ends_a_name = match toks.get(i + 1) {
                    Some(Tok::Comma | Tok::Close) => true,
                    Some(Tok::Other) => &src[spans[i + 1].clone()] == ":",
                    _ => false,
                };
                if ends_a_name {
                    found.push(i);
                }
            }
            _ => {}
        }
    }
    found
}

/// ONE line for a source that still CALLS (`x.name(`) or DEFINES (`fn name(`) a member [`RESIGNED_MEMBERS`] names, or
/// builds or matches an order event kind [`RESHAPED_ORDER_EVENTS`] names with its old field (`Canceled { reason`), or
/// `None`. Rows come in the order the file first names them, each once, joined by `; `:
///
/// ```text
/// `on_tick_quote_reference` takes the venue as a `vike_model::Venue` now: …
/// ```
pub fn resigned_member_hint(source: &str) -> Option<String> {
    let toks = tokens(source);
    let mut found: Vec<&(&str, &str)> = Vec::new();
    for (k, tok) in toks.iter().enumerate() {
        let row = match (tok, toks.get(k + 1), toks.get(k + 2)) {
            (Tok::Dot | Tok::Ident("fn"), Some(Tok::Ident(name)), Some(Tok::Paren)) => {
                RESIGNED_MEMBERS.iter().find(|(member, _)| member == name)
            }
            (Tok::Ident(kind), Some(Tok::Open), Some(Tok::Ident("reason"))) => {
                RESHAPED_ORDER_EVENTS.iter().find(|(variant, _)| variant == kind)
            }
            _ => None,
        };
        if let Some(row) = row
            && !found.contains(&row)
        {
            found.push(row);
        }
    }
    if found.is_empty() {
        return None;
    }
    let lines: Vec<String> =
        found.iter().map(|(member, fix)| format!("`{member}` {fix}")).collect();
    Some(lines.join("; "))
}

/// ONE line for a file that still reaches the order language's commission through `vike_tactics`
/// ([`OLD_COMMISSIONS`], the first it names), whose variants are `vike_model::Commission`'s constructors
/// now, or `None`:
///
/// ```text
/// `X::Percent(p)` is now `Commission::percent(p)`, `X::PerContract(c)` `Commission::per_contract(c)`, `X::PerOrder(c)` `Commission::per_order(c)` and `X::Free` `Commission::None`: write `use vike_model::Commission;` and these in its place
/// ```
pub fn commission_hint(source: &str) -> Option<String> {
    let old = *names_in(source, LANGUAGE_ROOT, &OLD_COMMISSIONS).first()?;
    Some(commission_words(old))
}

/// [`commission_hint`]'s line for the old name `old`, which `super::source_edits` carries as data.
pub(super) fn commission_words(old: &str) -> String {
    format!(
        "`{old}::Percent(p)` is now `Commission::percent(p)`, `{old}::PerContract(c)` \
         `Commission::per_contract(c)`, `{old}::PerOrder(c)` `Commission::per_order(c)` and \
         `{old}::Free` `Commission::None`: write `use {OLD_ROOT}::Commission;` and these in its place"
    )
}

/// The same line for the order language's slippage ([`OLD_SLIPPAGES`]), whose variants are `vike_model::Slippage`'s
/// constructors now, or `None`:
///
/// ```text
/// `X::Percent(p)` is now `Slippage::percent(p)`, `X::Ticks { ticks, tick }` `Slippage::ticks(ticks, tick)` and `X::None` `Slippage::None`: write `use vike_model::Slippage;` and these in its place
/// ```
pub fn slippage_hint(source: &str) -> Option<String> {
    let old = *names_in(source, LANGUAGE_ROOT, &OLD_SLIPPAGES).first()?;
    Some(slippage_words(old))
}

/// [`slippage_hint`]'s line for the old name `old`, which `super::source_edits` carries as data.
pub(super) fn slippage_words(old: &str) -> String {
    format!(
        "`{old}::Percent(p)` is now `Slippage::percent(p)`, `{old}::Ticks {{ ticks, tick }}` \
         `Slippage::ticks(ticks, tick)` and `{old}::None` `Slippage::None`: write \
         `use {OLD_ROOT}::Slippage;` and these in its place"
    )
}

/// ONE line for a source that still reaches a trade-size helper [`REMOVED_SIZERS`] names (a function through
/// `vike_tactics::sizing`, a method as `x.name(`), or builds or matches a `RuleDefaults` with a `size` field
/// ([`RULE_DEFAULTS_SIZE`]), or `None`. The functions come first, then the methods, each in the order the file first
/// names it and once, then [`ORDER_UNITS_FOR_ANSWER`] after any of them, then the field, joined by `; ` (`<old>`
/// stands for the row's old name):
///
/// ```text
/// `<old>(&s, p, price)` is now `s.order_units_for(percent_of_equity(p), price)` (`use vike_model::percent_of_equity;`)
/// ```
pub fn sizing_hint(source: &str) -> Option<String> {
    let names = REMOVED_SIZERS.map(|(name, _)| name);
    let mut found = names_in(source, SIZING_ROOT, &names);
    let toks = tokens(source);
    for (k, tok) in toks.iter().enumerate() {
        if let (Tok::Dot, Some(Tok::Ident(name)), Some(Tok::Paren)) =
            (tok, toks.get(k + 1), toks.get(k + 2))
        {
            note(name, &names, &mut found);
        }
    }
    let mut lines: Vec<&str> = found
        .iter()
        .filter_map(|name| REMOVED_SIZERS.iter().find(|(n, _)| n == name))
        .map(|(_, fix)| *fix)
        .collect();
    if !lines.is_empty() {
        lines.push(ORDER_UNITS_FOR_ANSWER);
    }
    let sized_defaults = (0..toks.len()).any(|k| {
        toks[k] == Tok::Ident("RuleDefaults")
            && toks.get(k + 1) == Some(&Tok::Open)
            && has_item(&toks, k + 2, "size")
    });
    if sized_defaults {
        lines.push(RULE_DEFAULTS_SIZE);
    }
    (!lines.is_empty()).then(|| lines.join("; "))
}

/// Whether an item of the `{ .. }` group whose `{` is just before `i` starts with `field` (`field: x`, or the
/// shorthand `field`), at the group's own depth.
fn has_item(toks: &[Tok<'_>], mut i: usize, field: &str) -> bool {
    while let Some(tok) = toks.get(i) {
        if *tok == Tok::Close {
            return false;
        }
        if *tok == Tok::Ident(field) {
            return true;
        }
        i = item_end(toks, i);
        if toks.get(i) == Some(&Tok::Comma) {
            i += 1;
        }
    }
    false
}

/// The names of `table` that `source` reaches through `root` (a crate, or `crate::module`), first
/// mention first, each once.
fn names_in(source: &str, root: &str, table: &[&'static str]) -> Vec<&'static str> {
    let toks = tokens(source);
    let segs: Vec<&str> = root.split("::").collect();
    let mut found = Vec::new();
    for k in 0..toks.len() {
        let Some(after) = path_after(&toks, k, &segs) else { continue };
        match toks.get(after) {
            Some(Tok::Ident(name)) => note(name, table, &mut found),
            Some(Tok::Open) => {
                group(&toks, after + 1, table, &mut found);
            }
            _ => {}
        }
    }
    found
}

/// The index just past `seg :: seg :: … ::` when the tokens from `k` spell `segs` so, else `None`.
pub(super) fn path_after(toks: &[Tok<'_>], k: usize, segs: &[&str]) -> Option<usize> {
    let mut i = k;
    for &seg in segs {
        if toks.get(i) != Some(&Tok::Ident(seg)) || toks.get(i + 1) != Some(&Tok::PathSep) {
            return None;
        }
        i += 2;
    }
    Some(i)
}

fn note(name: &str, table: &[&'static str], found: &mut Vec<&'static str>) {
    if let Some(&hit) = table.iter().find(|m| **m == name)
        && !found.contains(&hit)
    {
        found.push(hit);
    }
}

/// Walk the items of a `{ .. }` group whose `{` is just before `i`; returns the index after its
/// `}`. An item that IS a name is noted, a nested group is walked as the same root, and anything
/// else (a sub-module path, `self`, `*`) is skipped to the next `,` or `}` at this depth.
fn group(
    toks: &[Tok<'_>],
    mut i: usize,
    table: &[&'static str],
    found: &mut Vec<&'static str>,
) -> usize {
    loop {
        match toks.get(i) {
            None => return i,
            Some(Tok::Close) => return i + 1,
            Some(Tok::Comma) => {
                i += 1;
                continue;
            }
            Some(Tok::Open) => i = group(toks, i + 1, table, found),
            Some(Tok::Ident(name)) if toks.get(i + 1) != Some(&Tok::PathSep) => {
                note(name, table, found);
                i += 1;
            }
            Some(_) => {}
        }
        i = item_end(toks, i);
    }
}

/// The index of the `,` or `}` that ends the group item containing `i`, at the item's own depth.
pub(super) fn item_end(toks: &[Tok<'_>], mut i: usize) -> usize {
    let mut depth = 0usize;
    while let Some(t) = toks.get(i) {
        match t {
            Tok::Open => depth += 1,
            Tok::Close if depth == 0 => return i,
            Tok::Close => depth -= 1,
            Tok::Comma if depth == 0 => return i,
            _ => {}
        }
        i += 1;
    }
    i
}

/// The few token kinds a path walk needs; everything else is `Other`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tok<'a> {
    Ident(&'a str),
    PathSep,
    Open,
    Close,
    Comma,
    /// `.`: a field read follows it ([`renamed_field_hint`]).
    Dot,
    /// `(`: after a name, a call rather than a field read.
    Paren,
    Other,
}

/// Lex `src` into [`Tok`]s, dropping comments (line, nested block, doc) and turning every string,
/// raw string, byte string and char literal into one `Other`, so neither can supply a path.
fn tokens(src: &str) -> Vec<Tok<'_>> {
    lex(src).0
}

/// [`tokens`] with each token's byte span in `src` beside it (index for index): what
/// `super::source_edits` edits by.
pub(super) fn lex(src: &str) -> (Vec<Tok<'_>>, Vec<std::ops::Range<usize>>) {
    let b = src.as_bytes();
    let n = b.len();
    let at = |j: usize| b.get(j).copied().unwrap_or(0);
    let mut toks = Vec::new();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < n {
        // Each pass pushes at most one token, which spans from here to where the pass leaves `i`.
        let (from, pushed) = (i, toks.len());
        let c = b[i];
        if c == b'/' && at(i + 1) == b'/' {
            while i < n && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && at(i + 1) == b'*' {
            i = block_comment_end(b, i + 2);
        } else if c == b'"' || c == b'`' {
            // A backtick opens a Rhai template string (`super::source_edits` lexes `.rhai` files too).
            i = quoted_end(b, i + 1, c);
            toks.push(Tok::Other);
        } else if c == b'\'' {
            i = char_or_lifetime_end(b, i);
            toks.push(Tok::Other);
        } else if c.is_ascii_digit() {
            while i < n && is_ident_byte(b[i]) {
                i += 1;
            }
            toks.push(Tok::Other);
        } else if is_ident_byte(c) {
            let start = i;
            while i < n && is_ident_byte(b[i]) {
                i += 1;
            }
            let word = &src[start..i];
            let next = at(i);
            if matches!(word, "r" | "br" | "cr")
                && (next == b'"' || next == b'#')
                && let Some(end) = raw_string_end(b, i)
            {
                i = end;
                toks.push(Tok::Other);
            } else if word == "r" && next == b'#' && is_ident_byte(at(i + 1)) {
                // A raw identifier, `r#name`: the name is the identifier.
                let s = i + 1;
                i = s;
                while i < n && is_ident_byte(b[i]) {
                    i += 1;
                }
                toks.push(Tok::Ident(&src[s..i]));
            } else if matches!(word, "b" | "c") && next == b'"' {
                i = quoted_end(b, i + 1, b'"');
                toks.push(Tok::Other);
            } else if word == "b" && next == b'\'' {
                i = quoted_end(b, i + 1, b'\'');
                toks.push(Tok::Other);
            } else {
                toks.push(Tok::Ident(word));
            }
        } else if c == b':' && at(i + 1) == b':' {
            toks.push(Tok::PathSep);
            i += 2;
        } else {
            match c {
                b'{' => toks.push(Tok::Open),
                b'}' => toks.push(Tok::Close),
                b',' => toks.push(Tok::Comma),
                b'.' => toks.push(Tok::Dot),
                b'(' => toks.push(Tok::Paren),
                _ if c.is_ascii_whitespace() => {}
                _ => toks.push(Tok::Other),
            }
            i += 1;
        }
        if toks.len() > pushed {
            spans.push(from..i);
        }
    }
    (toks, spans)
}

/// An identifier byte: ASCII alphanumeric, `_`, or any byte of a non-ASCII character (Rust admits
/// Unicode identifiers, and every byte boundary this leaves is an ASCII one).
fn is_ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

/// One past the `*/` closing a block comment whose `/*` ends just before `i` (nesting counted).
fn block_comment_end(b: &[u8], mut i: usize) -> usize {
    let mut depth = 1usize;
    while i < b.len() && depth > 0 {
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            depth += 1;
            i += 2;
        } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
            depth -= 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    i
}

/// One past the unescaped `quote` closing a literal whose body starts at `i`.
fn quoted_end(b: &[u8], mut i: usize, quote: u8) -> usize {
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
        } else if b[i] == quote {
            return i + 1;
        } else {
            i += 1;
        }
    }
    b.len()
}

/// A raw string's end, where `i` is just after its `r`/`br`/`cr` prefix: `None` when what follows
/// is not `#`* then `"` (a raw identifier, say).
fn raw_string_end(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i;
    while b.get(j) == Some(&b'#') {
        j += 1;
    }
    let hashes = j - i;
    if b.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < b.len() {
        let closes = b.get(j + 1..j + 1 + hashes).is_some_and(|h| h.iter().all(|c| *c == b'#'));
        if b[j] == b'"' && closes {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(b.len())
}

/// Past a char literal (`'x'`, `'\n'`, `'\u{..}'`, a multi-byte `'é'`) starting at the `'` at `i`,
/// or just past the `'` of a lifetime or label (`'a`), whose name is then lexed as an identifier.
fn char_or_lifetime_end(b: &[u8], i: usize) -> usize {
    match b.get(i + 1) {
        Some(b'\\') => quoted_end(b, i + 1, b'\''),
        Some(&c) => {
            let len = utf8_len(c);
            if b.get(i + 1 + len) == Some(&b'\'') { i + 2 + len } else { i + 1 }
        }
        None => i + 1,
    }
}

fn utf8_len(lead: u8) -> usize {
    match lead {
        0xF0..=0xFF => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}
