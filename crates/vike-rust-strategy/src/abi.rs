//! The C-ABI vocabulary. Every type here is `#[repr(C)]` and every field is plain data.
//!
//! ⚠ The rule this file exists to hold: NO Rust type crosses by value. Not `Box`, not
//! `String`, not `Option<T>`, not `&[T]`. Strings cross as `(ptr, len)` and are never
//! NUL-terminated, because Rust strings are not. An `Option` of a scalar or of a mirror flattens
//! to [`OptionAbi`] of it.
//!
//! ⚠ **Two Rust types are LENT by reference, since `ABI_VERSION` 14: `vike_marketdata::Bar` and
//! `vike_model::TradeClosedRow`** (and the two ticks since 15). The history reads lend the host's own rows
//! as a [`SliceAbi`] and `on_bar` lends the host's bar behind a pointer, so the file reads them where the
//! host keeps them and nothing is copied across. Both types are `#[repr(C)]` in their declaration order,
//! and [`layout()`] (their sizes, alignments and field offsets, and the sizes of the std types inside them)
//! is compared at load: a file built against another layout is refused, never misread. The std type
//! inside (`Option<f64>`) stays `repr(Rust)`; that both sides lay it out alike rests on the toolchain
//! fingerprint (one rustc, one target), which the loader checks first. The closed row's `tag` is a
//! `compact_str::CompactString` (since sdk-7; a `String` before), `compact_str`'s own `repr(C)` at the
//! version the root `Cargo.lock` pins, its size a word of [`layout()`]. The bars' and ticks' symbol is a
//! `vike_marketdata::Symbol` (since 2026-11-20; a `String` before; the closed row's since sdk-7): one
//! pointer to an entry (the text's seedless hash and the text) the host never frees, so the file may read
//! it, copy it and keep it. The file links its own interner, and a `Symbol` means its TEXT (equal by pointer, else by the stored
//! hash and the text; hashed by that stored, seedless hash), so the host's handle and the file's own for one
//! instrument are equal and hash alike. [`layout()`] hashes its size and `Symbol::REPRESENTATION`, so a file
//! built against `String` rows, or another representation of the handle, is refused at load.
//!
//! ⚠ **What crosses is the BOUNDARY's own row, not an SDK's type** (decision 0296's step 6, the adapter):
//! [`LentBarAbi`], [`LentTradeClosedRowAbi`], [`LentTickQuoteAbi`], [`LentTickTradeAbi`], since `ABI_VERSION`
//! 21 [`LentTickMarkAbi`] and since 22 [`LentPerpMetricAbi`], field for field what those six are on this host. [`layout()`] is computed over
//! them, so the layout a file states is this boundary's whichever SDK its strategy compiles against, and an
//! SDK's type is read in place only where `lent_in_place!` proves it laid out as the row (a compile error
//! otherwise). An older SDK whose row moved is retired, never adapted (decision 0296's verdict 7; `crate::sdk::usable`).
//!
//! ⚠ **This file also compiles against an OLDER SDK's crates: the ADAPTER's contract** (decision 0296's step 6; sdk-23's
//! is held, [`ABI_VERSION`]'s `vector` note, and none was from sdk-15, whose lent `Bar` and renamed hooks retired every
//! older SDK ([`ABI_VERSION`]'s 21 -> 22 note), to it; sdk-12's was the first:
//! `crates/vike-rust-strategy/adapters/README.md`). The glue the builder builds for a file
//! pinned to an older SDK is this crate in its `adapted` mode, compiled against THAT SDK's `vike_errors` and
//! `vike_model` (`crates/vike-strategy-builder/src/render.rs`'s `Adapted`), so what it compiles here (this file, `guest`, `sdk`,
//! `study`, `identity`, `fingerprint`) names only items every SDK inside the window has (trap 9 of this crate's
//! `CLAUDE.md`). A boundary item an older kit lacks is reached through a default the newer kit's own inherent item
//! shadows (`KitList`, the list param kind: sdk-12 has no `vike_errors::ParamValue::List`), or kept to this host's
//! build (`#[cfg(not(feature = "adapted"))]`), never named in the glue. An adapted file then reads what its kit cannot
//! hold as the nearest value it can (a list: an empty text), never dropping the event, and loses nothing while no such
//! value reaches it (none does: [`ABI_VERSION`]'s list param note). sdk-23's kit (the oldest held) lacks no param kind
//! this one has, so its glue lends and reads every kind as this host does ([`LentError`], [`read_lent_error`]); only what
//! a host alone does stays out of it (`lend`, [`order_event_error`]). CI builds each adapter at its SDK's REAL tag, loads
//! it here and runs it (`crates/vike-strategy-lab/tests/sdk_adapters.rs`).
//!
//! ⚠ The type declarations below are pure data and contain no `unsafe`. [`read_borrowed_str`] is
//! the one exception in this file — it reads back through a borrowed `(ptr, len)` pair. That is
//! expected in this crate (`crates/vike-ops/tests/hygiene/unsafe_and_toolchain_gate/pins.rs`'s
//! `UNSAFE_EXEMPT` names it, per the design at
//! `docs/superpowers/specs/2026-09-21-runtime-loaded-rust-strategies-design.md`), and the
//! `// SAFETY:` comment at the site names who owns the bytes and for how long.

/// Bumped whenever a vtable's shape or a signature changes. The loader refuses a
/// mismatch outright — it is the cheap guard that catches a DELIBERATE change, while
/// the toolchain fingerprint catches an accidental one.
///
/// ⚠ **1 -> 2: `BrokerVTableAbi` grew four slots.** The real user-strategy entry contract is
/// `pub fn build<B: vike_model::HftBroker + 'static>(..)`, not `Broker` alone —
/// `HftBroker: Broker` adds `position(&self) -> f64` (no symbol; the mount pins one
/// `(venue, symbol)` series), `submit_limit_tagged`, `modify_tagged` and `cancel_tagged`. A
/// `HostBroker` implementing only `Broker` cannot satisfy that bound, so the cdylib template
/// (Track B) could never instantiate a real user strategy against it. This bump — and the four
/// new `BrokerVTableAbi` fields below — is what makes `HostBroker` (`guest.rs`) actually implement
/// `HftBroker` rather than merely `Broker`.
///
/// ⚠ **2 -> 3: `StrategyVTableAbi` grew THIRTEEN dispatch slots** — every remaining
/// `vike_model::Strategy` seam method except the three whose payload is a `serde_json::Value` or
/// a RETURNED owned value (`params`, `save_state`, `load_state`; see
/// [`crate::host::UNWIRED_HOOKS`] for why those three are still refused at build time). ONE bump
/// for the whole batch rather than one per hook, deliberately: this version's job is to refuse a
/// strategy file whose vtable SHAPE this host does not speak, and a strategy file built against the two-slot
/// vtable is equally unloadable whichever of the thirteen it is missing — thirteen bumps would
/// have produced thirteen identical refusals of the same artifact.
///
/// ⚠ **NOT bumped when the user entry contract moved from `&toml::Value` to
/// `&vike_model::params::Params`.** That changed the SOURCE a user file compiles against, not this
/// binary contract: `create` still takes `(*const u8, usize)` and the bytes are still the TOML
/// document the host renders, so an artifact compiled before the move parses the same text with the
/// same `toml` and runs unchanged. A bump would refuse every such working artifact for no shape it
/// cannot speak; a user source still naming `toml::Value` fails at its next BUILD instead, which is
/// where a source change belongs.
///
/// ⚠ **3 -> 4 (owner 2026-11-09): `OrderBroker::contract_value`, so a strategy file values PnL at the
/// contract's unit; a v3 strategy file is refused and must be rebuilt from its unchanged source.**
/// `BrokerVTableAbi` grew the one `contract_value` slot. A v3 artifact would run, but its strategy was
/// compiled against a `Broker` with no such read, so its position executor would fold every
/// contract at a multiplier of 1: silently wrong PnL on a future or an inverse contract, which is
/// why the bump refuses it rather than letting it load (the refusal test moved one version on, to
/// the 4 -> 5 bump below).
///
/// ⚠ **4 -> 5 (owner 2026-11-10, decision 0269's later wave: "all three ways write orders the same
/// way"): `vike_model::OrderBroker` and `OrderBroker::instrument_grid`, so a strategy file writes orders in the
/// order language (`vike_tactics::RuleRun`) exactly as a built-in does; a v4 strategy file is refused and must
/// be rebuilt from its unchanged source.** `BrokerVTableAbi` grew ten slots: the grid read and the nine
/// `OrderBroker` verbs, the four with a trait default among them, which the guest forwards rather than
/// leaving on that default (the default is the LIVE meaning, and `OrderBrokerSimulator` overrides all four, so
/// a strategy file falling back to it would backtest differently from the same source compiled in). `FillAbi`
/// grew `tag`, because `RuleRun` matches a fill to its order by it. A v4 artifact is refused for the 3 -> 4
/// reason: its `HostBroker` left `instrument_grid` on the trait default, so a strategy in it that reads
/// the grid reads `None` where the same source compiled in reads the engine's tick, and snaps or sizes
/// differently with no signal (the refusal test moved one version on, to the 5 -> 6 bump below).
///
/// ⚠ **5 -> 6 (decision 0271, the strategy side): a strategy file declares the stored series it reads
/// (`Strategy::inputs`) and reads them (`OrderBroker::input_bars`, and so `OrderBroker::input`) and its closed
/// trades (`OrderBroker::closed_trades`) exactly as a built-in does; a v5 strategy file is refused and must be
/// rebuilt from its unchanged source.** `StrategyVTableAbi` grew the `inputs` export (the names as JSON
/// text the strategy file lends, [`OptionAbi`] of a [`StrAbi`]); `BrokerVTableAbi` grew four slots, each read's
/// count and its item at an index ([`OptionAbi`] of a `BarAbi` and of a `TradeClosedRowAbi`, both gone at 14), the
/// bars' cursor answered by value. A v5 artifact is refused for the 3 -> 4 reason: its
/// `HostBroker` left both reads on the trait defaults and the host never asked its `inputs`, so a
/// strategy in it reads no input and no ledger (`None`) where the same source compiled in reads the
/// engine's, and trades differently with no signal
/// (the refusal test moved one version on, to the 6 -> 7 bump below).
///
/// ⚠ **6 -> 7 (owner 2026-11-10: the chase and the iceberg are order kinds, and every Rust strategy
/// is rebuilt once for them): a strategy file places a pegged
/// order and an iceberg (`vike_model::OrderPlacement::Pegged` and `Iceberg`, the order language's
/// `.chase()` and `.iceberg(visible)`) exactly as a built-in does; a v6 strategy file is refused and must be
/// rebuilt from its unchanged source.** [`OrderPlacementAbi`] grew three fields (the peg's anchor and
/// offset, the visible size) and two kind codes, and `BrokerVTableAbi` the `deny` slot (the language's
/// refusal of a combination it cannot send, `OrderBroker::deny`). It crosses BY VALUE in `BrokerVTableAbi::place` and
/// `place_exit_leg`, so a v6 artifact would hand this host a struct of the old size (the refusal test
/// moved one version on, to the 7 -> 8 bump below).
///
/// ⚠ **7 -> 8 (the one broker interface, decision 0277's final seam, W-b step 8): a strategy file's
/// orders name their symbol, it reads the run's universe, declares the symbols it trades and keeps
/// its live params and its restart state exactly as a built-in does; a v7 strategy file is refused
/// and must be rebuilt from its source.** Every [`BrokerVTableAbi`] slot that places, refuses or reads an order's book
/// (`place`, `place_exit_leg`, `place_at_close`, `place_close_from_fill`, `place_group`, `deny`,
/// `average_price`) carries the symbol, the `symbol_at` slot answers `OrderBroker::symbols`, and the six
/// slots of the retired verbs (`submit_market`, `submit_limit`, `hft_position`, `submit_limit_tagged`,
/// `modify_tagged`, `cancel_tagged`) are gone: `guest::HostBroker` implements `OrderBroker` and no
/// longer `HftBroker`, so a source whose `build` still bounds `B: HftBroker` fails its next Build with
/// the one-line fix (`vike_model::host_build::moved_name::renamed_name_hint`). `host::StrategyVTableAbi`
/// grew four exports (`Strategy::symbols`, `params`, `save_state`, `load_state`), each JSON text, so no
/// `Strategy` hook is refused at build any more. The mirrors took their `...Abi` names. A v7 artifact
/// would hand this host a `place` with no symbol where the slot reads one (the refusal test moved one
/// version on, to the 8 -> 9 bump below).
///
/// ⚠ **8 -> 9 (plan 2b, every strategy is a file): `create` takes the MOUNT FACTS beside the params,
/// and a strategy file answers its own refusal and its effective-params line; a v8 strategy file is
/// refused and must be rebuilt from its source.** `host::StrategyVTableAbi::create` takes a second
/// borrowed document, the mount's `vike_model::params::MountFacts` as JSON (the symbol an order-language file
/// trades, the venue, the interval, the tick size, the static and the account maker round trip), and
/// the vtable grew the `refuse` export (asked over a params document before any strategy is created)
/// and the `echo` export (lent from the handle), and the loader hands every file the host's log slot
/// (`LogFn`, the `vike_strategy_set_log` export), so a file's own `tracing` events are logged by the
/// host. A v8
/// artifact's `create` would read two arguments where the host passes four and would export neither
/// (the refusal test moved one version on, to the 9 -> 10 bump below).
///
/// ⚠ **9 -> 10 (decision 0271's amendment of 2026-11-14, the owner's option B for the files that look
/// into the future): a strategy file reads an input's WHOLE series (`OrderBroker::input_whole`, the order
/// language's `Tactics::input_whole`) exactly as a built-in does; a v9 strategy file is refused and must
/// be rebuilt from its unchanged source.** `BrokerVTableAbi` grew two slots, `input_whole_len` and
/// `input_whole_at`, the read's count ([`OptionAbi`]: `None` where no whole series is served, never an
/// empty one) and its bar at an index. A v9 artifact would hand this host a vtable two slots short, and
/// its `HostBroker` left the read on the trait's `None`, so a file that reads ahead would trade on no
/// higher bar where the same source compiled in reads them
/// (the refusal test moved one version on, to the 10 -> 11 bump below).
///
/// ⚠ **10 -> 11 (book W35): a strategy file PUBLISHES a forecast per symbol beside its orders
/// (`OrderBroker::publish_forecast`, the order language's `Tactics::forecast`) exactly as a built-in
/// does; a v10 strategy file is refused and must be rebuilt from its unchanged source.**
/// `BrokerVTableAbi` grew the `publish_forecast` slot (the symbol and the forecast's three terms). A
/// v10 artifact would hand this host a vtable one slot short, and its `HostBroker` left the verb on
/// the trait's default, so a file's forecasts would vanish where the same source compiled in records
/// them (the refusal test moved one version on, to the 11 -> 12 bump below).
///
/// ⚠ **11 -> 12: a strategy file keeps the input bars it copied from one dispatch to the next where
/// the host's inputs only grow (the simulator's), so a backtest copies each input bar across the
/// boundary once, not the whole history on every bar (the square of the run's length: 32 months of
/// 1-minute bars took about ten hours); a v11 strategy file is refused and must be rebuilt from its
/// unchanged source.** `BrokerVTableAbi` grew an `inputs_only_grow` slot after `input_whole_at`, so a
/// v11 artifact would read every slot past it one off (the refusal test moved one version on, to the
/// 12 -> 13 bump below).
///
/// ⚠ **12 -> 13: the same keep covers the strategy's own bars and its closed rows.** The slot became
/// `history_only_grows` (`OrderBroker::history_only_grows`: every `bars`, input and `closed_trades`
/// answer a prefix of a series that never changes, the simulator's), so a backtest copies each bar and
/// each closed row once; a v12 file would read the widened answer as the inputs' alone. **And the
/// strategy's stated commission crosses** (`Strategy::commission_stated`, decision 0269: the default of the
/// file's `commission` param, the owner's ruling of the same day; since 2026-12-25 a run where neither the
/// run nor the file states one pays the venue's table by the symbol's kept row): `host::StrategyVTableAbi`
/// grew the `commission_stated` export (its `CommissionSchedule` as JSON), and **its stated slippage**
/// (`Strategy::stated_slippage`, the default of its `slippage` param, none is 0) the `stated_slippage`
/// export (its `vike_model::ProfileEngineSlippage` table as JSON); a v12 file exports neither. A v12
/// strategy file is refused and must be rebuilt from its unchanged source (the refusal test moved one
/// version on, to the 13 -> 14 bump below).
///
/// ⚠ **13 -> 14 (the owner, 2026-11-19): a strategy file reads its bars, input bars, whole series and
/// closed rows WHERE THE HOST KEEPS THEM, and `on_bar`'s bar is the host's own; nothing is copied across
/// the boundary and no history is kept in the file.** The eight count-and-item slots became four that
/// LEND a [`SliceAbi`] (`bars`, `input_bars`, `closed_trades`, `input_whole`), valid for the dispatch they
/// answer; `on_bar` takes a `*const vike_marketdata::Bar`; `BarAbi` and `TradeClosedRowAbi` are gone, and
/// the file exports its [`layout()`], which the loader compares. A v13 artifact would read a lent slice as a count
/// (the refusal test moved one version on, to the 14 -> 15 bump below).
///
/// ⚠ **14 -> 15 (decision 0296's step 1, the owner's "a compatibility record inside the .so, checked
/// before loading"): every artifact carries its COMPATIBILITY RECORD in the ELF section `.vike_identity`
/// (`crate::identity`), and the loader reads it from the file and refuses a mismatch BEFORE `dlopen`
/// runs any of the file's code.** The record states this version, the toolchain fingerprint, [`layout()`]
/// and the strategy boundary's hash (`crate::sdk::BOUNDARY_HASH`); the templates gained the static and
/// the `vike_strategy_identity` export that keeps it linked. **And the per-symbol and per-input reads name
/// their symbol or input by INDEX** in the host's universe or input list where the file knows it
/// (`NameOrIndexAbi`, the owner's "do 1-7" of 2026-11-19): eight read slots take one, and
/// `BrokerVTableAbi` grew `input_name_at`. **And the tick hooks take the host's own tick** (the owner's
/// "implement for ticks the same as for bars"): `vike_marketdata::TickQuote` and `TickTrade` are `repr(C)`
/// under [`layout()`], and their two mirrors are gone. **And no JSON on two more paths** (the owner's
/// "2 (б) + 3 yes"): the strategy's STATE crosses as the msgpack bytes of `vike_model::StrategyState`
/// (`save_state` lends a [`SliceAbi`] of them, `load_state` takes them), and `place_group`'s legs as a
/// lent slice of [`OrderListLegAbi`] under [`layout()`]. A v14 artifact has no record and is refused
/// unread; it is rebuilt from its unchanged source (the refusal test moved one version on, to the
/// 15 -> 16 bump below).
///
/// ⚠ **15 -> 16 (decision 0305, the trading status): a strategy file HEARS the account's right to trade and
/// ASKS for it, hears a refused modify, and decides on a denial's TYPE exactly as a built-in does; a v15
/// strategy file is refused and must be rebuilt from its source.** `host::StrategyVTableAbi` grew the
/// `on_trading_status` export (a lent [`TradingStatusAbi`]), `BrokerVTableAbi` the `trading_status` read
/// (answered by value), and [`OrderEventAbi`] the `denial` field (the `Denied` and `ModifyDenied` id word)
/// and two kind codes ([`ORDER_EVENT_MODIFY_DENIED`], [`ORDER_EVENT_MODIFY_REJECTED`]). A v15 artifact's
/// `HostBroker` left the read on the trait's `Active` and its `on_order_event` would read a shorter
/// event; the SDKs cut before this move retire with it (the owner's "Б" of 2026-11-25: no adapter carries
/// a new hook, decision 0296; `crate::sdk::usable`'s `BoundaryMoved`). (The refusal test moved one version on,
/// to the 16 -> 17 bump below.)
///
/// ⚠ **16 -> 17 (the sdk-7 series, one move): a strategy file hears the basket's STEP, declares its schedule,
/// answers a state it cannot restore, reads its leverage ceiling, asks a rebalance, and reads its closed rows, fills and order
/// events typed, exactly as a built-in does; a v16 strategy file is refused and must be rebuilt from its source.**
/// `host::StrategyVTableAbi` grew three exports: `hears_bar_steps` (`Strategy::hears_bar_steps`, by value), `schedules`
/// (`Strategy::schedules`, JSON lent as `inputs` is, `guest::schedules_json`) and `on_bar_step` (`Strategy::on_bar_step`,
/// a lent [`BarStepAbi`]: the host's own bars in place, a null pointer for a slot with none). `load_state` answers a
/// [`LoadStateAbi`]: the status plus the strategy's own refusal (`vike_model::StrategyStateRefusal`) lent from the
/// handle, so a panic, a null handle or bytes that are not msgpack stay statuses, never a strategy's refusal.
/// `BrokerVTableAbi` grew `leverage_ceiling` (`OrderBroker::leverage_ceiling`, the mount's cap and the account's
/// leverage by value, READ ONLY: the owner's ruling of 2026-11-23) and, after it at its end, `rebalance`
/// (`OrderBroker::rebalance`, decision 0312: a [`RebalanceRequestAbi`] by value, its tag and legs lent, worked by the
/// host's engine with the one law below both engines). The lent `vike_model::TradeClosedRow`
/// holds its symbol as a `vike_marketdata::Symbol` and its tag as a `compact_str::CompactString` ([`LentTradeClosedRowAbi`],
/// 120 bytes, [`layout()`] moved), and [`FillAbi::to_fill`] and [`OrderEventAbi::to_order_lifecycle`] build the typed
/// `Fill` (`Symbol`, `CompactString` tag) and `OrderEvent` (`OrderClientId`, `CompactString` tag) from the same
/// borrowed text. [`FillAbi`] grew `mode` (`vike_model::FillMode` as a `FILL_MODE_*` code, the owner's ruling of
/// 2026-11-30, S8: a fill at a bar's close and one at the next bar's open share a stamp on a market that never
/// closes, so the order language decides by the mode). Both a new hook and a lent row's layout retire every SDK cut before (sdk-6 and older; decision
/// 0296's verdict 7 and its step-6 amendment): `crate::sdk::usable` refuses each, `RowsMoved` first. (The refusal
/// test moved one version on, to the 17 -> 18 bump below.)
///
/// ⚠ **17 -> 18 (decision 0313, the sdk-8 series, one move): a strategy file addresses its orders by the
/// `vike_model::OrderStrategyId` its placing verb returns, hears its fills and order events under that id, and
/// declares whether it hears order events at all, exactly as a built-in does; a v17 strategy file is refused and
/// must be rebuilt from its source.** The placing slots of [`BrokerVTableAbi`] (`place`, `place_exit_leg`,
/// `place_at_close`, `place_close_from_fill`, `deny`, `rebalance`) answer the id as a `u64`, and `place_group` its
/// first leg's (leg `k`'s is the first's `OrderStrategyId::nth(k)`, the guest builds the list); `modify` and
/// `cancel` take the id in place of the tag's `(ptr, len)`, and `place_exit_leg` names its exit by its first leg's
/// id (`joins`, 0 for none) in place of a name. A slot that answers no id (a host panic caught by `guarded`)
/// answers 0, which names no order: the guest reads it as `vike_model::OrderStrategyId::NEVER_MINTED`
/// (`guest::order_id`), an id no counter mints, while the host's latch poisons the dispatch, so a failed slot can
/// never hand the strategy another order's id. [`FillAbi`] and [`OrderEventAbi`] carry
/// `order_strategy_id` and `rebalance_strategy_id` (0 for none) in place of the tag; [`OrderListLegAbi`]'s and
/// [`RebalanceRequestAbi`]'s `tag` is their `label`, text for people at the same offset (so [`layout()`] keeps its
/// value; the request's id does not cross: the host's broker stamps it). `host::StrategyVTableAbi` grew
/// `hears_order_events` (`Strategy::hears_order_events`, by value, asked once as `hears_bar_steps` is). A new hook
/// retires every SDK cut before (sdk-7 and older; `crate::sdk::usable`'s `BoundaryMoved`). (The refusal test moved
/// one version on, to the 18 -> 19 bump below.)
///
/// ⚠ **18 -> 19 (plan D's B3 and O1, the sdk-9 series, decision 0313's amendment of 2026-12-05): a strategy file hears
/// no order client id, and names none; a v18 strategy file is refused and must be rebuilt from its source.**
/// [`OrderEventAbi`] lost `order_client_id` (`vike_model::OrderEvent` has none: an event, a refusal's included, names
/// its order by the id its placing verb returned), and [`OrderListLegAbi`] lost `order_client_id` (a strategy's leg
/// names no id of its own: its host mints each, as the live core already required; an operator's list keeps its
/// named ids, through the CLI and MCP). [`layout()`] moved with the row. A changed `vike_model` type no adapter's face
/// carries retires every SDK cut before (sdk-8 and older; `crate::sdk::usable`'s `BoundaryMoved`). (The refusal
/// test moved one version on, to the 19 -> 20 bump below.)
///
/// ⚠ **19 -> 20 (the owner's ruling of 2026-12-08, decision 0318): a strategy file names a symbol by its
/// `vike_model::SymbolId`, the number its broker gave it once, in every verb and every per-symbol read; no
/// symbol's text crosses on an order or a read; a v19 strategy file is refused and must be rebuilt from its
/// source.** The placing slots (`place`, `place_exit_leg`, `place_at_close`, `place_close_from_fill`,
/// `place_group`, `deny`), `publish_forecast` and the per-symbol reads (`position`, `price`, `average_price`, `bars`,
/// `quote_vwap`, `depth_within_price`, `contract_value`, `instrument_grid`) take the id as a `u32`;
/// `trading_status` takes an [`OptionAbi`]`<u32>`, `None` the mount-wide status. `NameOrIndexAbi` stayed for
/// the input reads alone. [`BrokerVTableAbi`] grew three slots at its end: `symbol_count` (`OrderBroker::symbols`),
/// `symbol_by_name` (`OrderBroker::symbol`, the one door from text, asked once at start) and `symbol_id`
/// (`OrderBroker::symbol_id`, a row's symbol by its text, the host's broker matching its own handle);
/// `symbol_at` answers `OrderBroker::symbol_name`. [`RebalanceLegAbi`]'s `leg` and [`BarStepAbi`]'s
/// `joined`/`left` are ids, so [`layout()`] moved. A changed `vike_model` verb no adapter's face carries
/// without a second door from text retires every SDK cut before (sdk-9 and older; `crate::sdk::usable`'s
/// `BoundaryMoved`). (The refusal test moved one version on, to the 20 -> 21 bump below.)
///
/// ⚠ **20 -> 21 (the sdk-12 boundary, SPEC C with the owner's answers of 2026-12-11, and SPEC_NO_TEXT §2 with
/// theirs of 2026-12-12: no name, venue or kind crosses as text where the host holds a typed value, no order event or
/// denial crosses as words, and the schedule is gone; a v20 strategy file is refused and must be rebuilt from its
/// source.** The input reads name their input by its PLACE in `Strategy::inputs`
/// (`vike_model::InputId`, a `u32`): `input_bars` and `input_whole` take one, `NameOrIndexAbi` and `input_name_at`
/// are gone. `on_tick_quote_reference` takes the venue as its `vike_model::Venue::code` (`u8`; a code the file does not
/// know answers `BadParams`). `on_tick_mark` takes the host's own `vike_model::TickMark`, lent in place as
/// [`LentTickMarkAbi`] (its symbol a `vike_marketdata::Symbol`), so `TickMarkAbi` is gone and [`layout()`] moved.
/// [`TradingStatusAbi`]'s route is the account key (`vike_model::accounts::account_keys::AccountRef`): its venue's
/// code (0 for no route) and its label as the HOST's `vike_marketdata::Symbol` (`Symbol::EMPTY` for the default
/// account and for no route), which the file reads as it is: no UTF-8 check, no `AccountLabel::parse`, no intern
/// (the host validated the label at its own door). `BrokerVTableAbi::symbol_id` takes the file's handle by
/// reference (`*const vike_marketdata::Symbol`, lent for the call), not its text, and the host's broker matches it
/// by `Symbol`'s equality (pointer-equal for a host handle, else by its stored hash and text). The host's answer
/// after a panic in its `trading_status` is a constant ([`TradingStatusAbi::UNKNOWN_AT_HALTED`]), built once, not
/// per call. [`OrderListLegAbi`] lost `order_type_word` ([`layout()`] moved):
/// a leg of a kind the platform does not know is refused at the verb, in the file, before anything crosses. The
/// `schedules` export and the `on_schedule` slot are gone with `Strategy::schedules`. [`OrderEventAbi`] carries its
/// kind's TYPED payload in its 56 bytes: `reason` and the denial's id word are gone; `Canceled` crosses its
/// `vike_model::events::CancelCause` as its code (`cancel_cause`; no venue's words cross),
/// `Rejected` its `vike_model::events::RejectCause` (`reject_cause`), `Denied` and `ModifyDenied` their
/// `vike_model::RefusalOrderDenial` as its id's number (`denial`), and every refusal its `vike_errors::ErrorCode` as lent
/// [`ErrorAbi`] rows (`errors`, [`LentError`], rebuilt by [`read_lent_error`] into the reader's own tables).
/// `BrokerVTableAbi::deny` takes the refusal as those rows in place of its reason's words (`OrderBroker::deny`'s
/// `error`), and the template names `vike-errors`. The SDK's own three catalogs take decision 0319's family-first
/// names (`RefusalOrderDenial`, `RefusalOrder`, `RefusalSeriesKey`, each with its `Id`), which `strategy migrate`
/// rewrites (`xtask/src/sdk/report.rs`'s `DECLARED_RENAMES`). No ABI-21 SDK was tagged before these joined it (sdk-11 is an
/// ABI-20 cut), so they share the one cut. A changed hook no adapter's face carries retires every SDK cut before
/// (sdk-11 and older; `crate::sdk::usable`'s `BoundaryMoved`). (The refusal test moved one version on, to the
/// 21 -> 22 bump below.)
///
/// ⚠ **21, NOT bumped: the list param kind joined it (the typed list param spec §5.4, the owner's «да, Б»).**
/// [`PARAM_LIST`] is a kind CODE, a word read tolerantly ([`ParamAbi`] and [`ErrorAbi`] keep their layout, [`layout()`]
/// does not move, no vtable or signature changes), so no file is refused: one whose `vike_errors` has no list kind reads
/// it as an empty text ([`read_lent_error`]). It moved `BOUNDARY_HASH` all the same (this file is hashed as its tokens),
/// so it is cut as sdk-13 after it merges and BEFORE the next deploy, which stops on the moved boundary until the tag
/// exists (`docs/ops/sdk-release.md`'s "The boundary-forced cut: `xtask sdk-boundary`"); sdk-12 built on through its
/// adapter (`crates/vike-rust-strategy/adapters/sdk-12/`, retired with sdk-15, the note below), whose glue compiled
/// this file against sdk-12's kit (`KitList`). No list reached a strategy then (`crate::host::StrategyFileHost`'s
/// `on_order_event` asserted it until the adapter went), so an sdk-12 file lost nothing.
///
/// ⚠ **21 -> 22 (the sdk-15 cut, decisions 0328 and 0329; a v21 strategy file is refused and must be rebuilt from
/// its source).** Two of its moves bump it, each on its own:
///
/// - **A strategy file's higher timeframes are cut by its symbol's MARKET day** (decision 0329), as the harness's and
///   the stores' are. [`BrokerVTableAbi`] grew `market_day` at its end (`OrderBroker::market_day`, a `u8` code), which
///   `vike_tactics::TacticsInput::market_day` reads for the frames of `vike_tactics::higher`. A v21 artifact would
///   run, but its frames would be cut by the UTC day (an FX pair's day from 00:00 UTC, its week handed out on Monday's
///   day) where the same source compiled in cuts them at 17:00 New York: silently other bars (the 3 -> 4 reason).
/// - **A strategy reads perp metrics as an input** (decision 0328, verdict 4). [`BrokerVTableAbi`] grew a
///   `perp_metrics` slot after `input_whole` (`OrderBroker::perp_metrics`, by the input's place), which LENDS the
///   host's own `vike_marketdata::PerpMetric` rows in place as [`LentPerpMetricAbi`] (a fifth lent row type, so
///   [`layout()`] moved and `tests/boundary/lent_fields.txt` gained its lines). `OrderBroker::perp_metric` stays on
///   its default, the last of them.
///
/// The other boundary moves of the sdk-15 cut join this version unbumped, as the sdk-12 boundary's did 21. (The
/// refusal test moved one version on, to the 22 -> 23 bump below.)
///
/// One of them is the sdk-15 hook renames (the owner's «yes do» of 2026-12-15, decision 0328's item 5), which alone
/// would not have bumped it: a hook is named `on_` + the type it receives: `on_quote_tick` -> `on_tick_quote`,
/// `on_trade_tick` -> `on_tick_trade`, `on_order_book` -> `on_l2_book`, `on_mark` -> `on_tick_mark`,
/// `on_reference_quote` -> `on_tick_quote_reference`, `on_flow` -> `on_flow_toxicity`, `on_params_updated` ->
/// `on_strategy_params`, and so are their `host::StrategyVTableAbi` slots and the template's `vike_strategy_*`
/// exports. Every slot keeps its place and signature (the renames move no [`layout()`] row), and an artifact of the
/// older exports is refused before `dlopen` by the `BOUNDARY_HASH` its record states. A renamed hook is no difference
/// a face carries, so every SDK cut before is retired (`crate::sdk::usable`'s `BoundaryMoved`); `vike-trader strategy
/// migrate` moves a pinned file: the step's rename table carries each `Strategy::<old>` row, and
/// `vike_model::host_build::source_edits` renames the file's `fn <old>` in its `impl … Strategy … for …` with it.
///
/// Another is `vike_marketdata::Bar` carrying prices only (decision 0328): its `funding`, `bid` and `ask` left it, so
/// [`LentBarAbi`] shrank from 104 to 56 bytes and [`layout()`] moved, which alone refuses an older artifact at load
/// (`crate::loader::LoadError::LayoutMismatch`), as the move of the rows' symbol to `vike_marketdata::Symbol` did
/// (decision 0296's amendment of 2026-11-20). A lent row's layout is no difference an adapter carries (decision 0296's
/// verdict 7): every SDK whose `tests/boundary/lent_fields.txt` lays `Bar` out otherwise (sdk-14 and older) is
/// `crate::sdk::SdkUnusable::RowsMoved`. Either move retires sdk-12's and sdk-13's adapters, which went with them
/// (`crates/vike-rust-strategy/adapters/README.md`).
///
/// ⚠ **22 -> 23 (decision 0328's amendment of 2026-12-16, the owner's «do»; a v22 strategy file is refused and must be
/// rebuilt from its source).** The short form `perp_metrics` of a strategy of several symbols reads one series per
/// symbol, each that symbol's own perp: [`BrokerVTableAbi`] grew `perp_metrics_of` at its end
/// (`OrderBroker::perp_metrics_of`, the symbol by its id), which LENDS the host's rows as [`LentPerpMetricAbi`], so
/// [`layout()`] does not move. A v22 artifact would run, but on the trait's default: an empty read where the same
/// source compiled in reads every symbol's funding, silently another backtest (the 3 -> 4 reason). (The refusal test
/// moved one version on, to the 23 -> 24 bump below.)
///
/// ⚠ **23, NOT bumped: the typed param kinds joined it (the owner's «yes do all» of 2026-12-16, decision 0319's
/// amendment).** A venue param crosses its code in `bits` ([`PARAM_VENUE`]) and kinds 7..=11 ([`PARAM_SYMBOL`] to
/// [`PARAM_ENUM`]) are new kind codes, each with its words in the lent text, read tolerantly as the list kind was: no
/// [`layout()`] row, vtable or signature moves and no file is refused. `BOUNDARY_HASH` moved all the same, so they ride
/// the sdk-16 cut.
///
/// The same version carries what a strategy's hooks HEAR (`vike_model::Strategy::hears`, a `vike_model::StrategyHears`,
/// the owner's «yes» of 2026-12-16): `host::StrategyVTableAbi` grew `hears` after `hears_order_events`, the template's
/// `vike_strategy_hears` answering the set's bits by value as an [`OptionAbi`]`<u32>` (a caught panic, every kind), and
/// the host hands a file no hook of a kind it left out (`vike_tactics::RuleRun`, so every order-language file: no tick and no
/// order update). The export alone is bound when present (`crate::loader`'s `hears_every_kind`): a file rendered from an
/// older SDK's template through its adapter exports none and hears every kind, as every file did before.
///
/// ⚠ **23, NOT bumped: `Strategy::on_order_resized` joined it (sdk-17, the owner's decision of 2026-12-20).** An account
/// rule's cut of an order is a hook of its own, never a kind of `OrderEventKind` (no code was ever sent for one):
/// `host::StrategyVTableAbi` grew `on_order_resized` after `on_order_event`, the template's
/// `vike_strategy_on_order_resized` taking the order's id as its number and both sizes by value. The export alone is
/// bound when present (`crate::loader`'s `hears_no_resize`), so a file rendered from an older SDK's template hears no
/// cut, as the trait's default: no [`layout()`] row, lent row or broker slot moves and no file is refused.
///
/// ⚠ **23, NOT bumped: a trade's charge is «commission» at the boundary too (the owner's «yes» of 2026-12-25; the
/// next cut after sdk-22).** The hook `Strategy::commission_stated`, its `host::StrategyVTableAbi` slot and the
/// template's `vike_strategy_commission_stated` export took the name, [`FillAbi::commission`] and
/// `vike_model::CommissionSchedule` with them. Every slot and field keeps its place, type and signature (no
/// [`layout()`] row moves), and an artifact of the older export is refused before `dlopen` by the `BOUNDARY_HASH` its
/// record states, as the sdk-15 hook renames' were. A renamed hook is no difference a face carries, so every SDK cut
/// before is retired (`crate::sdk::usable`'s `BoundaryMoved`) and sdk-15's held adapter went with it
/// (`crates/vike-rust-strategy/adapters/README.md`); `vike-trader strategy migrate` moves a pinned file by the
/// step's rename table.
///
/// ⚠ **23, NOT bumped: a file's `vector` export joined it (sdk-24, the vector backtest door).** A file's optional
/// `pub fn vector(bars, params) -> Vec<vike_tactics::signal::Signal>` answers a `run.engine = "vector"` backtest
/// every bar's signal at once: `host::StrategyVTableAbi` grew `vector` after `echo`,
/// the template's `vike_strategy_vector` ([`VectorFn`]) taking the host's bars lent in place and the params document
/// and lending back one byte a bar (`vike_tactics::signal::Signal::byte`; this crate names no signal, it carries the
/// bytes). The export alone is bound when present (`crate::loader`'s `no_vector`), so a file of an older template
/// answers "no `vector`" and runs on the events as it did: no [`layout()`] row, lent row or broker slot moves and no
/// file is refused. `BOUNDARY_HASH` moved all the same (the template is a boundary file), so sdk-23 is held by its
/// adapter (`crates/vike-rust-strategy/adapters/sdk-23/ADAPTER`), whose files answer "no `vector`" too: their SDK's
/// `Signal` has no byte.
///
/// ⚠ **23 -> 24 (the owner's «yes do» of 2026-12-28, a strategy file's per-bar crossing made lean; a v23 strategy file is
/// refused and must be rebuilt from its source).** [`FillAbi::symbol`] is the host's own `vike_marketdata::Symbol` by
/// value (8 bytes) in place of its text as a [`StrAbi`] (16): the file reads the text in place, as it reads a lent
/// bar's symbol, and its `OrderBroker::symbol_id` hands the host its own handle back, which the host's broker finds by
/// pointer, so a fill crosses no text and the file interns none. A mirror is no lent row, so [`layout()`] does not move
/// and a v23 artifact would misread every fill: the version refuses it (its record's `BOUNDARY_HASH` already does). No
/// face, hook, lent row or author-facing name moves, so sdk-23 still builds through its held adapter
/// (`crates/vike-rust-strategy/adapters/sdk-23/ADAPTER`), its glue this host's. The refusal test:
/// `crates/vike-rust-strategy/tests/load_refusals.rs`'s
/// `a_strategy_file_built_against_abi_23_is_refused_naming_both_versions`.
pub const ABI_VERSION: u32 = 24;

/// A zero version cannot be distinguished from an unset field, so it must never be reachable.
/// Checked at COMPILE TIME — stronger than a `#[test]` asserting on a `const` (which
/// `clippy::assertions_on_constants`, a `-D warnings` merge-gate lint, correctly flags: the
/// condition is knowable at compile time, so a runtime `assert!` on it tests nothing an ordinary
/// build does not already prove) — and enforced on EVERY build, not only under `cargo test`.
const _: () =
    assert!(ABI_VERSION > 0, "a zero version cannot be distinguished from an unset field");

/// **The layout of the types a strategy file reads in place** (`ABI_VERSION` 14, the module doc):
/// FNV-1a over `vike_marketdata::Bar`'s and `vike_model::TradeClosedRow`'s sizes, alignments and every
/// field's offset, since 15 `vike_marketdata::TickQuote`'s and `TickTrade`'s too (the tick hooks lend the
/// host's own tick, as `on_bar` its bar), and the sizes of the std types inside them; and the research
/// study file's three by-value boundary types (`crate::study`'s `BytesAbi`, `SinkAbi`, `StudyHostAbi`), so a
/// study artifact built against another shape of them is refused at load as a strategy file is (a study
/// exports its layout from the same function, and `crate::loader::load_study` runs the same handshake).
/// Each side computes it from the types it was compiled against; the file exports its own
/// (`vike_strategy_layout`) and the loader refuses one that differs from the host's
/// (`crate::loader::LoadError::LayoutMismatch`). The std types' own insides are the toolchain
/// fingerprint's to vouch for, not this hash's. `const` (`ABI_VERSION` 15): a file's compatibility record
/// (`crate::identity::RECORD`) bakes it in at compile time. Since 15 also [`OrderListLegAbi`], the rows a
/// file lends to `place_group`; since 17 [`RebalanceRequestAbi`] and its [`RebalanceLegAbi`] rows, what a file
/// lends to `rebalance`; since 21 [`LentTickMarkAbi`], the mark `on_tick_mark` lends; since 22 [`LentPerpMetricAbi`], the
/// perp-metrics rows `perp_metrics` lends.
///
/// Computed over the boundary's own rows ([`LentBarAbi`] and its three siblings, this module's doc), field
/// for field the four SDK types: the same numbers as when it read those types, so no artifact's layout
/// moved with them, and an older SDK's file built through its adapter states this host's. Since
/// 2026-11-20 the bars' and ticks' symbol is a `vike_marketdata::Symbol` (decision 0296's amendment of
/// that day): its size and `Symbol::REPRESENTATION` are words here, so the rows' move from `String`
/// changed this value with `ABI_VERSION` still 15, and every older artifact is refused at load. Since sdk-7
/// the closed row's `symbol` is a `Symbol` too and its `tag` a `compact_str::CompactString` (both a `String`
/// before): the file reads the host's tag in place, so the size of that third-party type is a word here
/// beside `Symbol`'s (no lent row holds a `String` any more, so its size left the words). Its insides are
/// `compact_str`'s at the version the root `Cargo.lock` pins, which a strategy file builds against
/// (`crate::artifact`'s `SOURCE_HASH` walks that lock).
pub const fn layout() -> u64 {
    use crate::study::{BytesAbi, SinkAbi, StudyHostAbi};
    use std::mem::{align_of, offset_of, size_of};
    let words = [
        size_of::<OrderListLegAbi>(),
        align_of::<OrderListLegAbi>(),
        offset_of!(OrderListLegAbi, label),
        offset_of!(OrderListLegAbi, side),
        offset_of!(OrderListLegAbi, qty),
        offset_of!(OrderListLegAbi, order_type),
        offset_of!(OrderListLegAbi, price),
        offset_of!(OrderListLegAbi, trigger_price),
        offset_of!(OrderListLegAbi, trail),
        offset_of!(OrderListLegAbi, reduce_only),
        offset_of!(OrderListLegAbi, time_in_force),
        offset_of!(OrderListLegAbi, parent),
        offset_of!(OrderListLegAbi, contingency),
        offset_of!(OrderListLegAbi, linked),
        size_of::<RebalanceLegAbi>(),
        align_of::<RebalanceLegAbi>(),
        offset_of!(RebalanceLegAbi, leg),
        offset_of!(RebalanceLegAbi, weight),
        size_of::<RebalanceRequestAbi>(),
        align_of::<RebalanceRequestAbi>(),
        offset_of!(RebalanceRequestAbi, label),
        offset_of!(RebalanceRequestAbi, legs),
        offset_of!(RebalanceRequestAbi, buffer),
        offset_of!(RebalanceRequestAbi, min_order),
        size_of::<OptionAbi<f64>>(),
        size_of::<OptionAbi<usize>>(),
        size_of::<OptionAbi<u32>>(),
        size_of::<OptionAbi<StrAbi>>(),
        size_of::<SliceAbi<usize>>(),
        size_of::<StrAbi>(),
        size_of::<BytesAbi>(),
        align_of::<BytesAbi>(),
        offset_of!(BytesAbi, ptr),
        offset_of!(BytesAbi, len),
        size_of::<SinkAbi>(),
        align_of::<SinkAbi>(),
        offset_of!(SinkAbi, sink),
        offset_of!(SinkAbi, write),
        size_of::<StudyHostAbi>(),
        align_of::<StudyHostAbi>(),
        offset_of!(StudyHostAbi, host),
        offset_of!(StudyHostAbi, call),
        size_of::<LentTickQuoteAbi>(),
        align_of::<LentTickQuoteAbi>(),
        offset_of!(LentTickQuoteAbi, timestamp),
        offset_of!(LentTickQuoteAbi, local_timestamp),
        offset_of!(LentTickQuoteAbi, bid),
        offset_of!(LentTickQuoteAbi, ask),
        offset_of!(LentTickQuoteAbi, bid_size),
        offset_of!(LentTickQuoteAbi, ask_size),
        offset_of!(LentTickQuoteAbi, symbol),
        size_of::<LentTickTradeAbi>(),
        align_of::<LentTickTradeAbi>(),
        offset_of!(LentTickTradeAbi, timestamp),
        offset_of!(LentTickTradeAbi, local_timestamp),
        offset_of!(LentTickTradeAbi, price),
        offset_of!(LentTickTradeAbi, size),
        offset_of!(LentTickTradeAbi, is_buyer_maker),
        offset_of!(LentTickTradeAbi, symbol),
        size_of::<LentTickMarkAbi>(),
        align_of::<LentTickMarkAbi>(),
        offset_of!(LentTickMarkAbi, symbol),
        offset_of!(LentTickMarkAbi, price),
        offset_of!(LentTickMarkAbi, timestamp),
        size_of::<LentPerpMetricAbi>(),
        align_of::<LentPerpMetricAbi>(),
        offset_of!(LentPerpMetricAbi, ts),
        offset_of!(LentPerpMetricAbi, funding_rate),
        offset_of!(LentPerpMetricAbi, mark),
        offset_of!(LentPerpMetricAbi, premium),
        offset_of!(LentPerpMetricAbi, open_interest),
        size_of::<LentBarAbi>(),
        align_of::<LentBarAbi>(),
        offset_of!(LentBarAbi, timestamp),
        offset_of!(LentBarAbi, open),
        offset_of!(LentBarAbi, high),
        offset_of!(LentBarAbi, low),
        offset_of!(LentBarAbi, close),
        offset_of!(LentBarAbi, volume),
        offset_of!(LentBarAbi, symbol),
        size_of::<LentTradeClosedRowAbi>(),
        align_of::<LentTradeClosedRowAbi>(),
        offset_of!(LentTradeClosedRowAbi, symbol),
        offset_of!(LentTradeClosedRowAbi, tag),
        offset_of!(LentTradeClosedRowAbi, side),
        offset_of!(LentTradeClosedRowAbi, entry_timestamp),
        offset_of!(LentTradeClosedRowAbi, entry_bar),
        offset_of!(LentTradeClosedRowAbi, entry_price),
        offset_of!(LentTradeClosedRowAbi, exit_timestamp),
        offset_of!(LentTradeClosedRowAbi, exit_bar),
        offset_of!(LentTradeClosedRowAbi, exit_price),
        offset_of!(LentTradeClosedRowAbi, qty),
        offset_of!(LentTradeClosedRowAbi, pnl),
        offset_of!(LentTradeClosedRowAbi, commission),
        offset_of!(LentTradeClosedRowAbi, net),
        size_of::<Option<f64>>(),
        align_of::<Option<f64>>(),
        size_of::<Option<vike_marketdata::Symbol>>(),
        size_of::<vike_marketdata::Symbol>(),
        vike_marketdata::Symbol::REPRESENTATION as usize,
        size_of::<compact_str::CompactString>(),
    ];
    let mut digest = vike_utility::fnv::Fnv1a64::new();
    let mut i = 0;
    while i < words.len() {
        digest.write(&(words[i] as u64).to_le_bytes());
        i += 1;
    }
    digest.finish()
}

// ---- the rows a strategy file reads where the host keeps them (decision 0296's step 6) -------------
//
// Field for field what this host's SDK types are, in their declaration order, under `repr(C)`: never built,
// only borrowed (a host's row read through a pointer). `tests/boundary/lent_fields.txt` holds each field's
// TYPE, which `layout()` cannot see; `lent_in_place!` holds the SDK type to the row.

/// The bar the host lends (`vike_marketdata::Bar`'s fields).
#[repr(C)]
pub struct LentBarAbi {
    pub timestamp: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub symbol: Option<vike_marketdata::Symbol>,
}

/// The closed row the host lends (`vike_model::TradeClosedRow`'s fields).
#[repr(C)]
pub struct LentTradeClosedRowAbi {
    pub symbol: vike_marketdata::Symbol,
    pub tag: compact_str::CompactString,
    pub side: i32,
    pub entry_timestamp: i64,
    pub entry_bar: usize,
    pub entry_price: f64,
    pub exit_timestamp: i64,
    pub exit_bar: usize,
    pub exit_price: f64,
    pub qty: f64,
    pub pnl: f64,
    pub commission: f64,
    pub net: f64,
}

/// The quote the host lends (`vike_marketdata::TickQuote`'s fields).
#[repr(C)]
pub struct LentTickQuoteAbi {
    pub timestamp: i64,
    pub local_timestamp: i64,
    pub bid: f64,
    pub ask: f64,
    pub bid_size: f64,
    pub ask_size: f64,
    pub symbol: vike_marketdata::Symbol,
}

/// The trade the host lends (`vike_marketdata::TickTrade`'s fields).
#[repr(C)]
pub struct LentTickTradeAbi {
    pub timestamp: i64,
    pub local_timestamp: i64,
    pub price: f64,
    pub size: f64,
    pub is_buyer_maker: bool,
    pub symbol: vike_marketdata::Symbol,
}

/// The reference mark the host lends `on_tick_mark` (`vike_model::TickMark`'s fields, `ABI_VERSION` 21).
#[repr(C)]
pub struct LentTickMarkAbi {
    pub symbol: vike_marketdata::Symbol,
    pub price: f64,
    pub timestamp: i64,
}

/// The perp-metrics row the host lends `perp_metrics` (`vike_marketdata::PerpMetric`'s fields, `ABI_VERSION` 22).
#[repr(C)]
pub struct LentPerpMetricAbi {
    pub ts: i64,
    pub funding_rate: Option<f64>,
    pub mark: Option<f64>,
    pub premium: Option<f64>,
    pub open_interest: Option<f64>,
}

/// The STEP the host lends `on_bar_step` (`ABI_VERSION` 17, `vike_model::BarStep`), for the call: `bars[slot]` points
/// at the host's own bar of the slot, read in place as the boundary's [`LentBarAbi`], or is null for a slot with no
/// bar at the step (`Option<&Bar>`'s own layout, which Rust guarantees a pointer's: null is `None`); `joined` and
/// `left` the ids of the symbols that joined or left the universe (`vike_model::SymbolId`, a `repr(transparent)`
/// `u32`, since `ABI_VERSION` 20; slots as `usize` before).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BarStepAbi {
    pub timestamp: i64,
    pub bars: SliceAbi<*const LentBarAbi>,
    pub joined: SliceAbi<u32>,
    pub left: SliceAbi<u32>,
}

/// **Proves at compile time that an SDK type is laid out as the row the boundary lends in its place**: the
/// same size and alignment, the same fields and no other, and each at the same offset with the same type. `bar`,
/// `trade_closed_row`, `tick_quote`, `tick_trade`, `tick_mark` or `perp_metric`, over the SDK type of that name THIS crate compiles
/// against (an older SDK's, in the glue its adapter builds). Expands to items, so it sits in a module or a
/// function body; every site that reads a row as an SDK type in place states it first (`crate::guest`'s
/// broker reads and `face`, the host's lending below), and against a type laid out otherwise it does not
/// compile: an adapter converts instead. Costs nothing at run time.
macro_rules! lent_in_place {
    (bar) => {
        $crate::abi::lent_in_place!(@ ::vike_marketdata::Bar, $crate::abi::LentBarAbi;
            timestamp, open, high, low, close, volume, symbol);
    };
    (trade_closed_row) => {
        $crate::abi::lent_in_place!(@ ::vike_model::TradeClosedRow, $crate::abi::LentTradeClosedRowAbi;
            symbol, tag, side, entry_timestamp, entry_bar, entry_price, exit_timestamp, exit_bar,
            exit_price, qty, pnl, commission, net);
    };
    (tick_quote) => {
        $crate::abi::lent_in_place!(@ ::vike_marketdata::TickQuote, $crate::abi::LentTickQuoteAbi;
            timestamp, local_timestamp, bid, ask, bid_size, ask_size, symbol);
    };
    (tick_trade) => {
        $crate::abi::lent_in_place!(@ ::vike_marketdata::TickTrade, $crate::abi::LentTickTradeAbi;
            timestamp, local_timestamp, price, size, is_buyer_maker, symbol);
    };
    (tick_mark) => {
        $crate::abi::lent_in_place!(@ ::vike_model::TickMark, $crate::abi::LentTickMarkAbi;
            symbol, price, timestamp);
    };
    (perp_metric) => {
        $crate::abi::lent_in_place!(@ ::vike_marketdata::PerpMetric, $crate::abi::LentPerpMetricAbi;
            ts, funding_rate, mark, premium, open_interest);
    };
    (@ $sdk:path, $lent:path; $($field:ident),+) => {
        const _: () = assert!(
            ::std::mem::size_of::<$sdk>() == ::std::mem::size_of::<$lent>()
                && ::std::mem::align_of::<$sdk>() == ::std::mem::align_of::<$lent>()
                $(&& ::std::mem::offset_of!($sdk, $field) == ::std::mem::offset_of!($lent, $field))+,
            concat!(
                "`", stringify!($sdk), "` is not laid out as the boundary's `", stringify!($lent),
                "`, so it cannot be read in place: such an SDK is retired, never adapted (decision 0296, verdict 7)"
            )
        );
        // Each field's TYPE (an array holds one type, so a field typed otherwise does not compile), and EVERY
        // field: the destructures name no `..`, so a field either type has beyond the list (one in the other's
        // padding, say, which the host never wrote) does not compile either. Never called.
        const _: () = {
            fn _same_fields(sdk: &$sdk, lent: &$lent) {
                let $sdk { $($field: _),+ } = sdk;
                let $lent { $($field: _),+ } = lent;
                $(let _ = [&sdk.$field, &lent.$field];)+
            }
        };
    };
}
pub(crate) use lent_in_place;

// The host lends its own SDK's rows as the boundary's, which `lent_in_place!` proves alike field for field.
// The host is always this crate's current SDK, so never in the glue an adapter builds.
#[cfg(not(feature = "adapted"))]
mod lend {
    use super::{
        BarStepAbi, LentBarAbi, LentPerpMetricAbi, LentTickMarkAbi, LentTickQuoteAbi,
        LentTickTradeAbi, LentTradeClosedRowAbi, SliceAbi,
    };

    impl BarStepAbi {
        /// The host's step, lent for one call: its bars where the host keeps them (an `Option<&Bar>` is a
        /// pointer, null for none: `bar_step_in_place` reads them back so on the file's side).
        pub fn lend(step: &vike_model::BarStep<'_>) -> BarStepAbi {
            BarStepAbi {
                timestamp: step.timestamp,
                bars: SliceAbi::of(step.bars).cast(),
                // `SymbolId` is a `repr(transparent)` `u32`
                joined: SliceAbi::of(step.joined).cast(),
                left: SliceAbi::of(step.left).cast(),
            }
        }
    }

    crate::abi::lent_in_place!(bar);
    crate::abi::lent_in_place!(trade_closed_row);
    crate::abi::lent_in_place!(tick_quote);
    crate::abi::lent_in_place!(tick_trade);
    crate::abi::lent_in_place!(tick_mark);
    crate::abi::lent_in_place!(perp_metric);

    impl LentBarAbi {
        /// The host's bar, lent for one call.
        pub fn lend(bar: &vike_marketdata::Bar) -> *const LentBarAbi {
            std::ptr::from_ref(bar).cast()
        }

        /// The host's bars, lent for one dispatch.
        pub fn lend_all(bars: &[vike_marketdata::Bar]) -> SliceAbi<LentBarAbi> {
            SliceAbi::of(bars).cast()
        }
    }

    impl LentTradeClosedRowAbi {
        /// The host's closed rows, lent for one dispatch.
        pub fn lend_all(rows: &[vike_model::TradeClosedRow]) -> SliceAbi<LentTradeClosedRowAbi> {
            SliceAbi::of(rows).cast()
        }
    }

    impl LentTickQuoteAbi {
        /// The host's quote, lent for one call.
        pub fn lend(quote: &vike_marketdata::TickQuote) -> *const LentTickQuoteAbi {
            std::ptr::from_ref(quote).cast()
        }
    }

    impl LentTickTradeAbi {
        /// The host's trade, lent for one call.
        pub fn lend(trade: &vike_marketdata::TickTrade) -> *const LentTickTradeAbi {
            std::ptr::from_ref(trade).cast()
        }
    }

    impl LentTickMarkAbi {
        /// The host's mark, lent for one call.
        pub fn lend(mark: &vike_model::TickMark) -> *const LentTickMarkAbi {
            std::ptr::from_ref(mark).cast()
        }
    }

    impl LentPerpMetricAbi {
        /// The host's perp-metrics rows, lent for one dispatch.
        pub fn lend_all(rows: &[vike_marketdata::PerpMetric]) -> SliceAbi<LentPerpMetricAbi> {
            SliceAbi::of(rows).cast()
        }
    }
}

/// A slice the host LENDS (`ABI_VERSION` 14): its pointer and length, valid for the dispatch it answers
/// and never kept past it (the guest's `HostBroker` ties the slice it rebuilds to its own borrow). `T` is
/// a type [`layout`] covers or a primitive; since 15 the file lends too (a state's bytes, an order list's
/// legs). Copy by hand: a derive would ask `T: Copy`.
#[repr(C)]
pub struct SliceAbi<T> {
    pub ptr: *const T,
    pub len: usize,
}

impl<T> Clone for SliceAbi<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for SliceAbi<T> {}

impl<T> SliceAbi<T> {
    /// Lends `rows`: valid only while they are alive and unmoved.
    pub fn of(rows: &[T]) -> Self {
        SliceAbi { ptr: rows.as_ptr(), len: rows.len() }
    }

    /// No rows: a null pointer and a zero length, what a thunk answers after a caught panic.
    pub fn empty() -> Self {
        SliceAbi { ptr: std::ptr::null(), len: 0 }
    }

    /// The same rows named as `U`: the pointer and the length, unread. Sound to READ as `U` only where `U`
    /// is laid out as `T` (`lent_in_place!` proves it at the site).
    pub fn cast<U>(self) -> SliceAbi<U> {
        SliceAbi { ptr: self.ptr.cast(), len: self.len }
    }
}

/// `Option<T>` of a `repr(C)` `T` as plain data: what a read answers BY VALUE, so no side writes
/// through the other's pointer. `present == false` means `None`, and then `value` is a blank the
/// caller chose and is never read. `OptionAbi<f64>` (an `Option<f64>`, its blank NaN) and
/// `OptionAbi<StrAbi>` (a borrowed `Option<&str>`) are the two this ABI uses most.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct OptionAbi<T> {
    pub value: T,
    pub present: bool,
}

impl<T> OptionAbi<T> {
    /// `v`, with `blank` standing in for a `None`.
    pub fn new(v: Option<T>, blank: T) -> Self {
        match v {
            Some(value) => OptionAbi { value, present: true },
            None => OptionAbi { value: blank, present: false },
        }
    }

    pub fn get(self) -> Option<T> {
        if self.present { Some(self.value) } else { None }
    }
}

impl From<Option<f64>> for OptionAbi<f64> {
    fn from(v: Option<f64>) -> Self {
        OptionAbi::new(v, f64::NAN)
    }
}

impl From<OptionAbi<f64>> for Option<f64> {
    fn from(v: OptionAbi<f64>) -> Self {
        v.get()
    }
}

pub const NOTIONAL_LINEAR: u32 = 0;
pub const NOTIONAL_INVERSE: u32 = 1;

/// `Option<vike_model::ContractValue>` as plain data (`ABI_VERSION` 4). `kind` is one of the
/// `NOTIONAL_*` codes; `present == false` means `None`, and then the other two are meaningless.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ContractValueOptionAbi {
    pub kind: u32,
    pub per_unit: f64,
    pub present: bool,
}

impl From<Option<vike_model::ContractValue>> for ContractValueOptionAbi {
    fn from(v: Option<vike_model::ContractValue>) -> Self {
        match v {
            Some(v) => ContractValueOptionAbi {
                // EXHAUSTIVE, no `_` arm: a new kind is a compile error here, never a silent linear.
                kind: match v.kind {
                    vike_model::NotionalKind::Linear => NOTIONAL_LINEAR,
                    vike_model::NotionalKind::Inverse => NOTIONAL_INVERSE,
                },
                per_unit: v.per_unit,
                present: true,
            },
            None => {
                ContractValueOptionAbi { kind: NOTIONAL_LINEAR, per_unit: f64::NAN, present: false }
            }
        }
    }
}

impl From<ContractValueOptionAbi> for Option<vike_model::ContractValue> {
    /// `None` for a code this side does not know, never a guessed kind: an inverse contract read as
    /// linear is wrong by the price.
    fn from(v: ContractValueOptionAbi) -> Self {
        if !v.present {
            return None;
        }
        match v.kind {
            NOTIONAL_LINEAR => Some(vike_model::ContractValue::linear(v.per_unit)),
            NOTIONAL_INVERSE => Some(vike_model::ContractValue::inverse(v.per_unit)),
            _ => None,
        }
    }
}

/// `vike_model::LeverageCeiling` as plain data (`ABI_VERSION` 17, [`BrokerVTableAbi::leverage_ceiling`]): its
/// two halves, each an [`OptionAbi`]`<f64>`. Built by destructuring the model's type whole, so a half added there
/// cannot silently stop crossing.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LeverageCeilingAbi {
    pub mount: OptionAbi<f64>,
    pub account: OptionAbi<f64>,
}

impl From<vike_model::LeverageCeiling> for LeverageCeilingAbi {
    fn from(c: vike_model::LeverageCeiling) -> Self {
        let vike_model::LeverageCeiling { mount, account } = c;
        LeverageCeilingAbi { mount: mount.into(), account: account.into() }
    }
}

impl From<LeverageCeilingAbi> for vike_model::LeverageCeiling {
    fn from(c: LeverageCeilingAbi) -> Self {
        vike_model::LeverageCeiling { mount: c.mount.into(), account: c.account.into() }
    }
}

/// One leg of `OrderBroker::rebalance` (`ABI_VERSION` 17, decision 0312, [`BrokerVTableAbi::rebalance`]): the
/// leg's symbol by its id (`vike_model::SymbolId`, `ABI_VERSION` 20; its name before) and its weight as itself (a
/// NaN reaches the host's law, which refuses the request in its words). Under [`layout()`].
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RebalanceLegAbi {
    pub leg: u32,
    pub weight: f64,
}

/// `OrderBroker::rebalance`'s request (`ABI_VERSION` 17, [`BrokerVTableAbi::rebalance`]): the verb's arguments,
/// BORROWED from the guest for the call: its label (text for people, `ABI_VERSION` 18), its legs as
/// [`RebalanceLegAbi`] rows, its options (`vike_model::RebalanceOptions`). No id crosses: the host's broker
/// mints one and answers it (decision 0313). The options are built and read by destructuring the model's type
/// whole, so a field added there is a compile error here, never one that stops crossing. Under [`layout()`].
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RebalanceRequestAbi {
    pub label: StrAbi,
    pub legs: SliceAbi<RebalanceLegAbi>,
    pub buffer: OptionAbi<f64>,
    pub min_order: f64,
}

impl RebalanceLegAbi {
    /// One `(symbol, weight)` leg of the verb.
    pub fn of(&(symbol, weight): &(vike_model::SymbolId, f64)) -> Self {
        RebalanceLegAbi { leg: symbol.get(), weight }
    }
}

impl RebalanceRequestAbi {
    /// Borrows `label` and `legs` (the verb's legs as [`RebalanceLegAbi::of`] rows): valid only while both are
    /// alive and unmoved.
    pub fn of(
        label: &str,
        legs: &[RebalanceLegAbi],
        options: vike_model::RebalanceOptions,
    ) -> Self {
        let vike_model::RebalanceOptions { buffer, min_order } = options;
        RebalanceRequestAbi {
            label: StrAbi::of(label),
            legs: SliceAbi::of(legs),
            buffer: buffer.into(),
            min_order,
        }
    }

    /// The verb's arguments a strategy file lent, owned (the host's side of the call): its label, its legs and
    /// its options.
    pub fn to_parts(
        &self,
    ) -> (String, Vec<(vike_model::SymbolId, f64)>, vike_model::RebalanceOptions) {
        let legs = read_borrowed_slice(self.legs.ptr, self.legs.len, "a rebalance's legs")
            .iter()
            .map(|l| (vike_model::SymbolId::from_u32(l.leg), l.weight))
            .collect();
        let options =
            vike_model::RebalanceOptions { buffer: self.buffer.into(), min_order: self.min_order };
        (self.label.read(), legs, options)
    }
}

/// Copy a borrowed `(ptr, len)` pair into an owned `String`, CHECKED rather than lossy.
///
/// ⚠ **The ONE `unsafe` site in this file, and deliberately so.** Every mirror below that carries
/// a string reads it back through here instead of spelling its own `from_raw_parts` (and so does
/// `host/thunks.rs`'s `read_str`, the host side, and its order-list read at `ABI_VERSION` 5), for
/// the same reason `loader.rs`'s `bind!` is a
/// single textual site: the unsafe act is identical at every one of them, and thirteen copies of it
/// would be thirteen places for the contract to be restated slightly differently. `crates/vike-ops/tests/
/// unsafe_and_toolchain_gate.rs`'s `UNSAFE_SITES` row for this file therefore stays at 1 across
/// the whole `ABI_VERSION` 3 widening.
///
/// The bytes crossing this ABI are supposed to be an exact copy of a live Rust `&str`'s bytes
/// (this module's header states the contract), so a decode failure is a CONTRACT VIOLATION worth
/// a loud panic rather than a quietly-corrupted symbol a strategy might then trade on (a lossy read
/// would hand it replacement characters and no signal anything was wrong).
///
/// ⚠ **Caller contract: only ever call this from inside a `catch_unwind`.** It panics, and every
/// call site is reached from an `extern "C"` frame. The template's dispatch exports and
/// `host.rs`'s `guarded` thunks both satisfy it; nothing here can enforce it.
///
/// `what` names the bytes in the panic (`"borrowed string"` on this side, `"symbol"` in the host's
/// thunks); it is formatted only on the failure path, never per call.
///
/// It BORROWS: the `&'a str` is the peer's bytes, valid for the call the pair was lent for and no
/// longer (a caller that keeps it copies it, as [`StrAbi::read`] does), so a thunk's symbol costs no
/// allocation.
pub(crate) fn read_borrowed_str<'a>(ptr: *const u8, len: usize, what: &str) -> &'a str {
    // `expect`'s own `"{msg}: {err:?}"` shape, spelled out so `what` costs nothing on success.
    std::str::from_utf8(read_borrowed_bytes(ptr, len)).unwrap_or_else(|e| {
        panic!("strategy file ABI contract violated: {what} bytes are not valid UTF-8: {e:?}")
    })
}

/// The borrowed bytes `(ptr, len)`, unchecked: [`read_borrowed_str`]'s read before its UTF-8 check, and a
/// strategy state's (`ABI_VERSION` 15: msgpack bytes, no text). It borrows, under [`read_borrowed_str`]'s
/// contract.
pub(crate) fn read_borrowed_bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    read_borrowed_slice(ptr, len, "borrowed bytes")
}

/// The borrowed rows `(ptr, len)` (`ABI_VERSION` 15: bytes, an order list's legs and each leg's links),
/// so the file keeps its ONE `unsafe` site. It borrows, under [`read_borrowed_str`]'s contract; a null or
/// misaligned pointer with rows is a contract violation, refused loudly (the caller is inside a
/// `catch_unwind`), never read. `what` is formatted only on that failure.
pub(crate) fn read_borrowed_slice<'a, T>(ptr: *const T, len: usize, what: &str) -> &'a [T] {
    if len == 0 {
        return &[];
    }
    assert!(
        !ptr.is_null() && ptr.is_aligned(),
        "strategy file ABI contract violated: {what}: {len} rows at a null or misaligned pointer"
    );
    // SAFETY: `(ptr, len)` is the pair this ABI's borrowed-rows contract requires (this module's
    // header): produced from a live slice (a `&str`'s bytes, a byte buffer, a `Vec` of `repr(C)` rows) by
    // the peer across the boundary, and kept alive and unmoved by that peer for at least the duration of
    // the call this read is inside. The pointer is non-null and aligned (asserted above), and `T` is laid
    // out alike on both sides (`repr(C)` under [`layout()`], or a primitive).
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// A strategy state's bytes as a strategy file lends them (`vike_strategy_save_state`, `ABI_VERSION` 15), or its
/// `vector`'s signals ([`VectorFn`], sdk-24), borrowed for the call: [`read_borrowed_bytes`] of the slice.
pub(crate) fn lent_bytes<'a>(lent: SliceAbi<u8>) -> &'a [u8] {
    read_borrowed_bytes(lent.ptr, lent.len)
}

/// A borrowed `&str` as plain data: `(ptr, len)`, never NUL-terminated. Every mirror added at
/// `ABI_VERSION` 3 uses this type.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct StrAbi {
    pub ptr: *const u8,
    pub len: usize,
}

impl StrAbi {
    /// Borrows `s`'s bytes. Valid only for as long as `s` is alive and unmoved.
    pub fn of(s: &str) -> Self {
        StrAbi { ptr: s.as_ptr(), len: s.len() }
    }

    /// The empty string, as a null pointer and a zero length — what every mirror writes for a
    /// field a variant does not carry.
    pub const fn empty() -> Self {
        StrAbi { ptr: std::ptr::null(), len: 0 }
    }

    /// Copy the borrowed bytes into an owned `String`. See [`read_borrowed_str`] for the contract.
    pub fn read(&self) -> String {
        read_borrowed_str(self.ptr, self.len, "borrowed string").to_owned()
    }
}

/// The host's log slot (`ABI_VERSION` 9): what a strategy file's own `tracing` events are handed to.
/// A strategy file links its OWN `tracing`, whose dispatcher is a process-global of that copy, so
/// without this its events reach no subscriber. `level` is a [`log_level_code`]; `target` (the
/// event's module path inside the file) and `message` (its message and fields as text) are borrowed
/// for the call.
pub type LogFn = extern "C" fn(level: u32, target: StrAbi, message: StrAbi);

/// A file's optional `vector` export (sdk-24, [`ABI_VERSION`]'s note; the template's `vike_strategy_vector`): the
/// host's bars lent in place for the call, then the params document as a borrowed `(ptr, len)`, as
/// `vike_strategy_refuse` takes it. Answered as `vike_strategy_refuse` answers: the outer `None` is a caught panic or
/// a document that does not parse, the inner `None` a file with no `vector`, and the bytes one
/// `vike_tactics::signal::Signal::byte` a bar in the bars' order, lent from the file's per-thread buffer until that
/// thread's next call.
pub type VectorFn =
    extern "C" fn(SliceAbi<LentBarAbi>, *const u8, usize) -> OptionAbi<OptionAbi<SliceAbi<u8>>>;

/// A `tracing` level as the number [`LogFn`] carries: `ERROR` 1 to `TRACE` 5 (0 is "off", a max
/// level only).
pub fn log_level_code(level: tracing::Level) -> u32 {
    match level {
        tracing::Level::ERROR => 1,
        tracing::Level::WARN => 2,
        tracing::Level::INFO => 3,
        tracing::Level::DEBUG => 4,
        tracing::Level::TRACE => 5,
    }
}

/// The filter a max-level code stands for: 0 admits nothing, 1-5 up to that [`log_level_code`], and
/// a code above 5 everything.
pub fn log_level_filter(code: u32) -> tracing::level_filters::LevelFilter {
    use tracing::level_filters::LevelFilter;
    match code {
        0 => LevelFilter::OFF,
        1 => LevelFilter::ERROR,
        2 => LevelFilter::WARN,
        3 => LevelFilter::INFO,
        4 => LevelFilter::DEBUG,
        _ => LevelFilter::TRACE,
    }
}

/// [`log_level_filter`]'s inverse, for the most verbose level a host's subscriber admits.
pub fn log_filter_code(filter: tracing::level_filters::LevelFilter) -> u32 {
    filter.into_level().map_or(0, log_level_code)
}

/// A borrowed `Option<&str>`. `present == false` means `None`, and then the pair is meaningless.
///
/// ⚠ The explicit flag is load-bearing rather than defensive: `Some("")`'s `as_ptr()` is a
/// non-null dangling pointer with length 0, and `None` is naturally spelled as a null pointer with
/// length 0 — so "is the pointer null" is a property of the ALLOCATOR, not of the option, and
/// reading the two apart from the pair alone would be reading a guarantee Rust does not make.
/// [`LoadStateAbi::refusal`] is exactly this case: `None` means "the state is accepted", which is a
/// different fact from "refused in no words".
impl OptionAbi<StrAbi> {
    pub fn of(v: Option<&str>) -> Self {
        OptionAbi::new(v.map(StrAbi::of), StrAbi::empty())
    }

    pub fn read(&self) -> Option<String> {
        if self.present { Some(self.value.read()) } else { None }
    }
}

// ---------------------------------------------------------------------------------------------
// The TIER-2 flat mirrors (`ABI_VERSION` 3): scalars plus, where present, a borrowed string.
//
// Each is a `from_*` the HOST builds by borrowing the real payload it already holds, and a `to_*` the
// GUEST copies into an owned Rust value before handing it to user code. Neither side ever sees the
// other's Rust type: `vike-model` is statically linked into both halves, so a `&Fill` crossing
// the boundary would be two independently-compiled `repr(Rust)` layouts sharing a pointer, which is
// the exact thing this file exists to refuse. The types lent instead are `repr(C)` under [`layout`]:
// `Bar` and `TradeClosedRow` since `ABI_VERSION` 14, since 15 `vike_marketdata::TickQuote` and
// `TickTrade`, whose hooks take the host's own tick (their two mirrors, and the guest's owned copy of the
// symbol on every tick, are gone), and since 21 `vike_model::TickMark` (its mirror gone the same way).
// ---------------------------------------------------------------------------------------------

/// The wire mirror of `vike_model::Fill`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FillAbi {
    pub timestamp: i64,
    /// +1 buy / -1 sell.
    pub side: i32,
    pub is_maker: bool,
    pub size: f64,
    pub price: f64,
    pub commission: f64,
    /// The host's own handle of the fill's symbol, by value (`ABI_VERSION` 24): the file reads its text in place, as it
    /// reads a lent bar's (`vike_marketdata::Symbol`'s two-tables note), so no text crosses and none is interned.
    pub symbol: vike_marketdata::Symbol,
    /// How the fill was made: one of the `FILL_MODE_*` codes ([`fill_mode_code`]; sdk-7).
    pub mode: u32,
    /// The id of the strategy's order that filled (`ABI_VERSION` 18, decision 0313: [`order_id_code`]), 0 for a
    /// fill no order of the strategy made. The order language matches a fill to its book by it, so dropping it
    /// would leave every order open.
    pub order_strategy_id: u64,
    /// The id of the rebalance the order is a child of, 0 for none (`ABI_VERSION` 18).
    pub rebalance_strategy_id: u64,
}

/// An optional `vike_model::OrderStrategyId` as the `u64` this ABI carries it in (`ABI_VERSION` 18): the id's
/// number, 0 for `None`. An id is never 0, so the two cannot meet.
pub fn order_id_code(id: Option<vike_model::OrderStrategyId>) -> u64 {
    id.map_or(0, vike_model::OrderStrategyId::get)
}

impl FillAbi {
    pub fn of(f: &vike_model::Fill) -> Self {
        FillAbi {
            timestamp: f.timestamp,
            side: f.side,
            is_maker: f.is_maker,
            size: f.size,
            price: f.price,
            commission: f.commission,
            symbol: f.symbol,
            mode: fill_mode_code(f.mode),
            order_strategy_id: order_id_code(f.order_strategy_id),
            rebalance_strategy_id: order_id_code(f.rebalance_strategy_id),
        }
    }

    /// The fill, its symbol the host's handle and its two ids read back (0 is `None`); `None` when `mode` is a code
    /// this side does not know ([`fill_mode_from_code`]), so the hook answers `BadParams` and delivers nothing.
    pub fn to_fill(&self) -> Option<vike_model::Fill> {
        let mode = fill_mode_from_code(self.mode)?;
        Some(vike_model::Fill {
            side: self.side,
            size: self.size,
            price: self.price,
            commission: self.commission,
            timestamp: self.timestamp,
            is_maker: self.is_maker,
            symbol: self.symbol,
            mode,
            order_strategy_id: vike_model::OrderStrategyId::new(self.order_strategy_id),
            rebalance_strategy_id: vike_model::OrderStrategyId::new(self.rebalance_strategy_id),
        })
    }
}

/// The wire mirror of `vike_model::FlowToxicity` (three POD scalars, no string).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FlowToxicityAbi {
    pub bid: f64,
    pub ask: f64,
    pub timestamp: i64,
}

impl FlowToxicityAbi {
    pub fn of(f: vike_model::FlowToxicity) -> Self {
        FlowToxicityAbi { bid: f.bid, ask: f.ask, timestamp: f.timestamp }
    }

    pub fn to_flow(&self) -> vike_model::FlowToxicity {
        vike_model::FlowToxicity { bid: self.bid, ask: self.ask, timestamp: self.timestamp }
    }
}

// ---------------------------------------------------------------------------------------------
// The order seam's mirrors (`ABI_VERSION` 5): `OrderBroker::instrument_grid`'s answer and the order
// `OrderBroker::place` and its siblings take. `OrderBroker::place_group`'s legs cross as a lent slice of
// their own mirror, [`OrderListLegAbi`] (`ABI_VERSION` 15; JSON text before).
// ---------------------------------------------------------------------------------------------

/// `Option<vike_model::Grid>` as plain data (`ABI_VERSION` 5). `present == false` means
/// `None`, and then the four fields are meaningless.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GridOptionAbi {
    pub tick_size: OptionAbi<f64>,
    pub lot_size: OptionAbi<f64>,
    pub min_notional: OptionAbi<f64>,
    pub min_qty: OptionAbi<f64>,
    pub present: bool,
}

impl From<Option<vike_model::Grid>> for GridOptionAbi {
    fn from(v: Option<vike_model::Grid>) -> Self {
        let g = v.unwrap_or(vike_model::Grid {
            tick_size: None,
            lot_size: None,
            min_notional: None,
            min_qty: None,
        });
        GridOptionAbi {
            tick_size: g.tick_size.into(),
            lot_size: g.lot_size.into(),
            min_notional: g.min_notional.into(),
            min_qty: g.min_qty.into(),
            present: v.is_some(),
        }
    }
}

impl From<GridOptionAbi> for Option<vike_model::Grid> {
    fn from(v: GridOptionAbi) -> Self {
        v.present.then(|| vike_model::Grid {
            tick_size: v.tick_size.into(),
            lot_size: v.lot_size.into(),
            min_notional: v.min_notional.into(),
            min_qty: v.min_qty.into(),
        })
    }
}

// `OrderPlacement` as a KIND code plus the flat union of every variant's prices.
pub const TAGGED_MARKET: u32 = 0;
pub const TAGGED_LIMIT: u32 = 1;
pub const TAGGED_STOP: u32 = 2;
pub const TAGGED_STOP_LIMIT: u32 = 3;
pub const TAGGED_TAKE_PROFIT: u32 = 4;
pub const TAGGED_TRAILING: u32 = 5;
pub const TAGGED_PEGGED: u32 = 6;
pub const TAGGED_ICEBERG: u32 = 7;

/// The wire mirror of `vike_model::OrderPlacement`: a `kind` code and every price any variant states.
/// A field the kind does not state is NaN or absent and never read.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct OrderPlacementAbi {
    /// One of the `TAGGED_*` codes.
    pub kind: u32,
    /// `Limit`'s and `Iceberg`'s price.
    pub price: f64,
    /// `Stop`'s, `StopLimit`'s and `TakeProfit`'s trigger.
    pub trigger: f64,
    /// `StopLimit`'s limit (always present) and `TakeProfit`'s (optional).
    pub limit: OptionAbi<f64>,
    /// `Trailing`'s trail.
    pub trail: f64,
    /// `Trailing`'s activation.
    pub activation: OptionAbi<f64>,
    /// `Pegged`'s anchor: its place in `vike_model::OrderPegAnchor::ALL` (`ABI_VERSION` 7).
    pub anchor: u32,
    /// `Pegged`'s offset (`ABI_VERSION` 7).
    pub offset: f64,
    /// `Iceberg`'s visible size (`ABI_VERSION` 7).
    pub display: f64,
}

impl OrderPlacementAbi {
    /// EXHAUSTIVE, no `_` arm: a kind added to `vike_model::OrderPlacement` is a compile error here,
    /// never an order sent as some other kind.
    pub fn of(o: vike_model::OrderPlacement) -> Self {
        use vike_model::OrderPlacement as T;
        let none = OptionAbi::<f64>::from(None);
        let blank = OrderPlacementAbi {
            kind: TAGGED_MARKET,
            price: f64::NAN,
            trigger: f64::NAN,
            limit: none,
            trail: f64::NAN,
            activation: none,
            anchor: u32::MAX,
            offset: f64::NAN,
            display: f64::NAN,
        };
        match o {
            T::Market => blank,
            T::Limit { price } => OrderPlacementAbi { kind: TAGGED_LIMIT, price, ..blank },
            T::Stop { trigger } => OrderPlacementAbi { kind: TAGGED_STOP, trigger, ..blank },
            T::StopLimit { trigger, limit } => OrderPlacementAbi {
                kind: TAGGED_STOP_LIMIT,
                trigger,
                limit: Some(limit).into(),
                ..blank
            },
            T::TakeProfit { trigger, limit } => OrderPlacementAbi {
                kind: TAGGED_TAKE_PROFIT,
                trigger,
                limit: limit.into(),
                ..blank
            },
            T::Trailing { trail, activation } => OrderPlacementAbi {
                kind: TAGGED_TRAILING,
                trail,
                activation: activation.into(),
                ..blank
            },
            T::Pegged { peg } => OrderPlacementAbi {
                kind: TAGGED_PEGGED,
                // `OrderPegAnchor::ALL` is in declaration order, so the discriminant is its place there
                anchor: peg.anchor as u32,
                offset: peg.offset,
                ..blank
            },
            T::Iceberg { price, display } => {
                OrderPlacementAbi { kind: TAGGED_ICEBERG, price, display, ..blank }
            }
        }
    }

    /// The inverse. `None` for a code this side does not know, a stop-limit with no limit or an
    /// anchor outside `OrderPegAnchor::ALL`: refused, never guessed, because a guessed kind is an order
    /// the strategy never asked for.
    pub fn to_tagged_order(&self) -> Option<vike_model::OrderPlacement> {
        use vike_model::OrderPlacement as T;
        Some(match self.kind {
            TAGGED_MARKET => T::Market,
            TAGGED_LIMIT => T::Limit { price: self.price },
            TAGGED_STOP => T::Stop { trigger: self.trigger },
            TAGGED_STOP_LIMIT => {
                T::StopLimit { trigger: self.trigger, limit: Option::from(self.limit)? }
            }
            TAGGED_TAKE_PROFIT => T::TakeProfit { trigger: self.trigger, limit: self.limit.into() },
            TAGGED_TRAILING => {
                T::Trailing { trail: self.trail, activation: self.activation.into() }
            }
            TAGGED_PEGGED => {
                let anchor =
                    *vike_model::OrderPegAnchor::ALL.get(usize::try_from(self.anchor).ok()?)?;
                T::Pegged { peg: vike_model::OrderPeg { anchor, offset: self.offset } }
            }
            TAGGED_ICEBERG => T::Iceberg { price: self.price, display: self.display },
            _ => return None,
        })
    }
}

// `OrderBroker::place_group`'s legs (`ABI_VERSION` 15): a lent slice of [`OrderListLegAbi`], no text.
// The kinds cross as codes this file spells, each mapped by an EXHAUSTIVE `match` both ways, so a variant
// added to `vike_model` is a compile error here (and a change here moves `crate::sdk::BOUNDARY_HASH`).

pub const ORDER_TYPE_MARKET: u32 = 0;
pub const ORDER_TYPE_LIMIT: u32 = 1;
pub const ORDER_TYPE_STOP: u32 = 2;
pub const ORDER_TYPE_STOP_LIMIT: u32 = 3;
pub const ORDER_TYPE_TAKE_PROFIT: u32 = 4;
pub const ORDER_TYPE_MARKET_TO_LIMIT: u32 = 5;
pub const ORDER_TYPE_TRAILING: u32 = 6;
pub const ORDER_TYPE_TRAILING_LIMIT: u32 = 7;
pub const ORDER_TYPE_PEGGED: u32 = 8;
pub const ORDER_TYPE_TRAILING_TAKE_PROFIT: u32 = 9;

pub const TIME_IN_FORCE_GTC: u32 = 0;
pub const TIME_IN_FORCE_IOC: u32 = 1;
pub const TIME_IN_FORCE_FOK: u32 = 2;
pub const TIME_IN_FORCE_GTD: u32 = 3;
pub const TIME_IN_FORCE_DAY: u32 = 4;
pub const TIME_IN_FORCE_POST_ONLY: u32 = 5;
pub const TIME_IN_FORCE_AT_OPEN: u32 = 6;
pub const TIME_IN_FORCE_AT_CLOSE: u32 = 7;

pub const CONTINGENCY_OTO: u32 = 0;
pub const CONTINGENCY_OCO: u32 = 1;
pub const CONTINGENCY_OUO: u32 = 2;

/// One leg of `OrderBroker::place_group` and its label: `vike_model::OrderListLeg` field for field, its
/// floats as their bits (a NaN or an infinity reaches the host's broker as itself and is refused in the
/// words a native order meets), its strings and `linked` BORROWED from the guest's legs for the call.
/// Under [`layout()`].
#[repr(C)]
#[derive(Clone, Copy)]
pub struct OrderListLegAbi {
    /// The leg's label (the pair's first half): text for people, compared nowhere (`ABI_VERSION` 18; its tag
    /// before, at the same offset).
    pub label: StrAbi,
    pub side: i32,
    pub qty: f64,
    /// One of the `ORDER_TYPE_*` codes: a kind the platform knows (no word crosses, `ABI_VERSION` 21).
    pub order_type: u32,
    pub price: OptionAbi<f64>,
    pub trigger_price: OptionAbi<f64>,
    pub trail: OptionAbi<f64>,
    pub reduce_only: bool,
    /// One of the `TIME_IN_FORCE_*` codes.
    pub time_in_force: u32,
    pub parent: OptionAbi<usize>,
    /// One of the `CONTINGENCY_*` codes.
    pub contingency: OptionAbi<u32>,
    pub linked: SliceAbi<usize>,
}

impl OrderListLegAbi {
    /// Borrows `label` and `leg`: valid only while both are alive and unmoved. Destructures the leg whole,
    /// so a field added to `vike_model::OrderListLeg` is a compile error here, never a field that stops
    /// crossing. Its `order_client_id` does not cross (`ABI_VERSION` 19, plan D's O1): a strategy's leg names no
    /// id of its own, its host mints each leg's (an operator's list keeps the ids it names; it never crosses here).
    /// `None` for a leg of a kind the platform does not know (`vike_model::OrderType::Unrecognized`): no word
    /// crosses (`ABI_VERSION` 21), so the guest refuses such a list at the verb, before anything crosses.
    pub fn of(label: &str, leg: &vike_model::OrderListLeg) -> Option<Self> {
        use vike_model::{ContingencyType as C, OrderType as K, TimeInForce as F};
        let vike_model::OrderListLeg {
            side,
            qty,
            order_type,
            price,
            trigger_price,
            trail,
            reduce_only,
            time_in_force,
            parent,
            contingency,
            linked,
            order_client_id: _,
        } = leg;
        let order_type = match order_type {
            K::Market => ORDER_TYPE_MARKET,
            K::Limit => ORDER_TYPE_LIMIT,
            K::Stop => ORDER_TYPE_STOP,
            K::StopLimit => ORDER_TYPE_STOP_LIMIT,
            K::TakeProfit => ORDER_TYPE_TAKE_PROFIT,
            K::MarketToLimit => ORDER_TYPE_MARKET_TO_LIMIT,
            K::Trailing => ORDER_TYPE_TRAILING,
            K::TrailingLimit => ORDER_TYPE_TRAILING_LIMIT,
            K::Pegged => ORDER_TYPE_PEGGED,
            K::TrailingTakeProfit => ORDER_TYPE_TRAILING_TAKE_PROFIT,
            K::Unrecognized(_) => return None,
        };
        Some(OrderListLegAbi {
            label: StrAbi::of(label),
            side: *side,
            qty: *qty,
            order_type,
            price: (*price).into(),
            trigger_price: (*trigger_price).into(),
            trail: (*trail).into(),
            reduce_only: *reduce_only,
            time_in_force: match time_in_force {
                F::Gtc => TIME_IN_FORCE_GTC,
                F::Ioc => TIME_IN_FORCE_IOC,
                F::Fok => TIME_IN_FORCE_FOK,
                F::Gtd => TIME_IN_FORCE_GTD,
                F::Day => TIME_IN_FORCE_DAY,
                F::PostOnly => TIME_IN_FORCE_POST_ONLY,
                F::AtOpen => TIME_IN_FORCE_AT_OPEN,
                F::AtClose => TIME_IN_FORCE_AT_CLOSE,
            },
            parent: OptionAbi::new(*parent, 0),
            contingency: OptionAbi::new(
                contingency.map(|c| match c {
                    C::Oto => CONTINGENCY_OTO,
                    C::Oco => CONTINGENCY_OCO,
                    C::Ouo => CONTINGENCY_OUO,
                }),
                0,
            ),
            linked: SliceAbi::of(linked),
        })
    }

    /// The leg it borrows, owned; `Err` naming the field for a code this side does not know (refused,
    /// never guessed: a guessed kind is an order the strategy never asked for).
    pub fn to_leg(&self) -> Result<(String, vike_model::OrderListLeg), String> {
        use vike_model::{ContingencyType as C, OrderType as K, TimeInForce as F};
        let order_type = match self.order_type {
            ORDER_TYPE_MARKET => K::Market,
            ORDER_TYPE_LIMIT => K::Limit,
            ORDER_TYPE_STOP => K::Stop,
            ORDER_TYPE_STOP_LIMIT => K::StopLimit,
            ORDER_TYPE_TAKE_PROFIT => K::TakeProfit,
            ORDER_TYPE_MARKET_TO_LIMIT => K::MarketToLimit,
            ORDER_TYPE_TRAILING => K::Trailing,
            ORDER_TYPE_TRAILING_LIMIT => K::TrailingLimit,
            ORDER_TYPE_PEGGED => K::Pegged,
            ORDER_TYPE_TRAILING_TAKE_PROFIT => K::TrailingTakeProfit,
            code => return Err(format!("order type code {code} is not one this host knows")),
        };
        let time_in_force = match self.time_in_force {
            TIME_IN_FORCE_GTC => F::Gtc,
            TIME_IN_FORCE_IOC => F::Ioc,
            TIME_IN_FORCE_FOK => F::Fok,
            TIME_IN_FORCE_GTD => F::Gtd,
            TIME_IN_FORCE_DAY => F::Day,
            TIME_IN_FORCE_POST_ONLY => F::PostOnly,
            TIME_IN_FORCE_AT_OPEN => F::AtOpen,
            TIME_IN_FORCE_AT_CLOSE => F::AtClose,
            code => return Err(format!("time-in-force code {code} is not one this host knows")),
        };
        let contingency = match self.contingency.get() {
            None => None,
            Some(CONTINGENCY_OTO) => Some(C::Oto),
            Some(CONTINGENCY_OCO) => Some(C::Oco),
            Some(CONTINGENCY_OUO) => Some(C::Ouo),
            Some(code) => {
                return Err(format!("contingency code {code} is not one this host knows"));
            }
        };
        let leg = vike_model::OrderListLeg {
            side: self.side,
            qty: self.qty,
            order_type,
            price: self.price.into(),
            trigger_price: self.trigger_price.into(),
            trail: self.trail.into(),
            reduce_only: self.reduce_only,
            time_in_force,
            parent: self.parent.get(),
            contingency,
            linked: read_borrowed_slice(
                self.linked.ptr,
                self.linked.len,
                "an order list leg's links",
            )
            .to_vec(),
            order_client_id: None,
        };
        Ok((self.label.read(), leg))
    }
}

/// The legs a strategy file lent to `BrokerVTableAbi::place_group`, owned; `Err` naming the leg for one
/// [`OrderListLegAbi::to_leg`] refuses.
pub(crate) fn order_list_of(
    lent: SliceAbi<OrderListLegAbi>,
) -> Result<Vec<(String, vike_model::OrderListLeg)>, String> {
    read_borrowed_slice(lent.ptr, lent.len, "an order list")
        .iter()
        .enumerate()
        .map(|(i, leg)| leg.to_leg().map_err(|e| format!("leg {i}: {e}")))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// `FeedStatus` as an integer, with an EXHAUSTIVE mapping in both directions.
// ---------------------------------------------------------------------------------------------

pub const FEED_STATUS_DISCONNECTED: u32 = 0;
pub const FEED_STATUS_STALE: u32 = 1;
pub const FEED_STATUS_LIVE: u32 = 2;

/// `FeedStatus` -> its wire code.
///
/// ⚠ The `match` has NO `_` arm, and that is the whole point: a variant added to
/// `vike_model::FeedStatus` is a COMPILE ERROR here rather than a silent fall-through to
/// `Disconnected`, which a strategy file would then act on by pulling quotes that were never in danger.
pub fn feed_status_code(s: vike_model::FeedStatus) -> u32 {
    match s {
        vike_model::FeedStatus::Disconnected => FEED_STATUS_DISCONNECTED,
        vike_model::FeedStatus::Stale => FEED_STATUS_STALE,
        vike_model::FeedStatus::Live => FEED_STATUS_LIVE,
    }
}

/// The inverse. `None` for a code this host does not know — the guest turns that into
/// [`StrategyFileStatusAbi::BadParams`] rather than guessing, because every guess here is a market-health
/// claim the strategy will act on.
pub fn feed_status_from_code(code: u32) -> Option<vike_model::FeedStatus> {
    match code {
        FEED_STATUS_DISCONNECTED => Some(vike_model::FeedStatus::Disconnected),
        FEED_STATUS_STALE => Some(vike_model::FeedStatus::Stale),
        FEED_STATUS_LIVE => Some(vike_model::FeedStatus::Live),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// `OrderEvent` — a KIND code plus a flat payload (`ABI_VERSION` 3, tier 3).
// ---------------------------------------------------------------------------------------------

pub const ORDER_EVENT_ACCEPTED: u32 = 0;
pub const ORDER_EVENT_REJECTED: u32 = 1;
pub const ORDER_EVENT_DENIED: u32 = 2;
pub const ORDER_EVENT_CANCELED: u32 = 3;
pub const ORDER_EVENT_EXPIRED: u32 = 4;
pub const ORDER_EVENT_FILLED: u32 = 5;
/// `OrderEventKind::ModifyDenied` (`ABI_VERSION` 16).
pub const ORDER_EVENT_MODIFY_DENIED: u32 = 6;
/// `OrderEventKind::ModifyRejected` (`ABI_VERSION` 16).
pub const ORDER_EVENT_MODIFY_REJECTED: u32 = 7;

/// `vike_model::FillMode::NextOpen` (sdk-7): [`FillAbi::mode`]'s codes, mapped both ways with no `_` arm.
pub const FILL_MODE_NEXT_OPEN: u32 = 0;
/// `vike_model::FillMode::Close`.
pub const FILL_MODE_CLOSE: u32 = 1;
/// `vike_model::FillMode::Tick`.
pub const FILL_MODE_TICK: u32 = 2;
/// `vike_model::FillMode::Venue`.
pub const FILL_MODE_VENUE: u32 = 3;

/// `FillMode` -> its wire code. EXHAUSTIVE, no `_` arm (as [`order_event_code`]): a new mode is a compile error
/// here, never a fill a strategy file reads as another.
pub fn fill_mode_code(mode: vike_model::FillMode) -> u32 {
    match mode {
        vike_model::FillMode::NextOpen => FILL_MODE_NEXT_OPEN,
        vike_model::FillMode::Close => FILL_MODE_CLOSE,
        vike_model::FillMode::Tick => FILL_MODE_TICK,
        vike_model::FillMode::Venue => FILL_MODE_VENUE,
    }
}

/// A wire code -> its `FillMode`; `None` for a code this side does not know (a newer host's), which the hook
/// answers `BadParams` and delivers nothing, as [`OrderEventAbi::to_order_lifecycle`]'s caller does: a strategy that decides by
/// the mode (`vike_tactics`' `after_fill`) must never read a guessed one.
pub fn fill_mode_from_code(code: u32) -> Option<vike_model::FillMode> {
    match code {
        FILL_MODE_NEXT_OPEN => Some(vike_model::FillMode::NextOpen),
        FILL_MODE_CLOSE => Some(vike_model::FillMode::Close),
        FILL_MODE_TICK => Some(vike_model::FillMode::Tick),
        FILL_MODE_VENUE => Some(vike_model::FillMode::Venue),
        _ => None,
    }
}

/// `OrderEventKind` -> its wire code. EXHAUSTIVE, no `_` arm — see [`feed_status_code`] for the
/// argument; here it is sharper still, because five of the eight variants carry an error and a
/// ninth added without a code would arrive as whatever the fall-through picked, with its error
/// silently dropped.
pub fn order_event_code(k: &vike_model::OrderEventKind) -> u32 {
    match k {
        vike_model::OrderEventKind::Accepted => ORDER_EVENT_ACCEPTED,
        vike_model::OrderEventKind::Rejected { .. } => ORDER_EVENT_REJECTED,
        vike_model::OrderEventKind::Denied { .. } => ORDER_EVENT_DENIED,
        vike_model::OrderEventKind::Canceled { .. } => ORDER_EVENT_CANCELED,
        vike_model::OrderEventKind::Expired => ORDER_EVENT_EXPIRED,
        vike_model::OrderEventKind::Filled => ORDER_EVENT_FILLED,
        vike_model::OrderEventKind::ModifyDenied { .. } => ORDER_EVENT_MODIFY_DENIED,
        vike_model::OrderEventKind::ModifyRejected { .. } => ORDER_EVENT_MODIFY_REJECTED,
    }
}

/// The error a variant carries (`ABI_VERSION` 21): `None` for the three that carry none and for a `Canceled` that
/// states none. Exhaustive, as [`order_event_code`]. The host's alone (it lends the error): an older kit's kind boxes
/// its error where this one holds a `vike_errors::NestedError` handle, so the glue never names it.
#[cfg(not(feature = "adapted"))]
pub fn order_event_error(k: &vike_model::OrderEventKind) -> Option<vike_errors::ErrorCode> {
    match *k {
        vike_model::OrderEventKind::Rejected { error, .. }
        | vike_model::OrderEventKind::Denied { error, .. }
        | vike_model::OrderEventKind::ModifyDenied { error, .. }
        | vike_model::OrderEventKind::ModifyRejected { error } => Some(error.written()),
        vike_model::OrderEventKind::Canceled { error, .. } => {
            error.map(vike_errors::NestedError::written)
        }
        vike_model::OrderEventKind::Accepted
        | vike_model::OrderEventKind::Expired
        | vike_model::OrderEventKind::Filled => None,
    }
}

/// [`OrderEventAbi::reject_cause`]: a `Rejected` that names no `vike_model::RejectCause`, and every other kind.
pub const REJECT_CAUSE_NONE: u32 = 0;
/// `vike_model::RejectCause::NothingToReduce`.
pub const REJECT_CAUSE_NOTHING_TO_REDUCE: u32 = 1;
/// `vike_model::RejectCause::PostOnlyWouldCross`.
pub const REJECT_CAUSE_POST_ONLY_WOULD_CROSS: u32 = 2;

/// [`ParamAbi::kind`] (`ABI_VERSION` 21): `vike_errors::ParamValue::Int`, `bits` the `i64`'s.
pub const PARAM_INT: u32 = 0;
/// `vike_errors::ParamValue::Uint`, `bits` the `u64`.
pub const PARAM_UINT: u32 = 1;
/// `vike_errors::ParamValue::Float`, `bits` the `f64`'s (`f64::to_bits`).
pub const PARAM_FLOAT: u32 = 2;
/// `vike_errors::ParamValue::Venue`: `bits` its code (`vike_model::Venue::code`, never 0), `text` its word. A peer that
/// lends `bits` 0 lends the word alone (an sdk-15 file, through its adapter): a roster venue's reads as its code, any
/// other as its text ([`lent_venue`]).
pub const PARAM_VENUE: u32 = 3;
/// `vike_errors::ParamValue::Text`, `text` the text. A kind this side does not know reads as this one.
pub const PARAM_TEXT: u32 = 4;
/// `vike_errors::ParamValue::Error`, `bits` the carried error's index among the lent [`ErrorAbi`] rows.
pub const PARAM_ERROR: u32 = 5;
/// `vike_errors::ParamValue::List` (kind 6 joined `ABI_VERSION` 21 with no bump: [`ABI_VERSION`]'s list param note), `bits`
/// the index of the lent [`ErrorAbi`] row that holds its items, always past its own row's: that row's `id` is 1 when the
/// list left items out (`more`), else 0, and its params are the items, an Error item's `bits` its own row as a carried
/// error's. `text` empty. A side whose `vike_errors` has no list kind (sdk-12's, through its adapter: `KitList`)
/// reads one as an empty text.
pub const PARAM_LIST: u32 = 6;
/// The typed param kinds (the owner's «yes do all» of 2026-12-16; kinds 7..=11 joined [`ABI_VERSION`] 23 as the list
/// kind joined 21, read tolerantly, and ride the sdk-16 cut): `vike_errors::ParamValue::Symbol`, `text` the
/// instrument's name. Each of them crosses its words in `text` too, so a side whose kit has no such kind (an sdk-15
/// file, through its adapter) reads it as that text, its words unchanged.
pub const PARAM_SYMBOL: u32 = 7;
/// `vike_errors::ParamValue::Account`, `text` the account's word.
pub const PARAM_ACCOUNT: u32 = 8;
/// `vike_errors::ParamValue::Mount`, `text` the mount's name.
pub const PARAM_MOUNT: u32 = 9;
/// `vike_errors::ParamValue::Order`, `text` the order's client id.
pub const PARAM_ORDER: u32 = 10;
/// `vike_errors::ParamValue::Enum`: `bits` its vocabulary's number in bits 16..32 and its code in bits 0..16, `text`
/// its word.
pub const PARAM_ENUM: u32 = 11;

/// **The list kind, whatever the `vike_errors` this crate compiles against** (the sdk-12 adapter, the typed list param
/// spec §5.5 (B)). The adapter's glue compiles this file against an older SDK's `vike_errors`, and sdk-12's has no
/// `ParamValue::List`: there `ParamValue::list_items` and `ParamValue::list` are these defaults (`None`, so a lent list
/// reads as an empty text, and its own errors hold none to lend), while a kit that has the kind shadows both with its
/// own inherent items, which a method or path resolves first. Only the glue declares it (`feature = "adapted"`): this
/// host's kit has the kind. ⚠ No kit held now lacks it (sdk-23's has the kind, and [`LentError`]'s arms name it): the
/// defaults stay as the shape a kind an adapted kit lacks takes.
#[cfg(feature = "adapted")]
#[allow(
    dead_code,
    clippy::allow_attributes,
    reason = "an adapted kit that has the list kind shadows both with its own"
)]
trait KitList: Sized {
    fn list_items(&self) -> Option<(Vec<vike_errors::ParamValue>, bool)> {
        None
    }
    fn list(_items: &[vike_errors::ParamValue], _more: bool) -> Option<Self> {
        None
    }
}

#[cfg(feature = "adapted")]
impl KitList for vike_errors::ParamValue {}

/// One param of a lent error (`ABI_VERSION` 21, SPEC_NO_TEXT §2.2): a `PARAM_*` kind, its number, and its text for
/// kinds 3, 4 and 7..=11 (a venue's word, a name, an identity's name, an enum value's word or a venue's own words:
/// data, never a sentence of the platform's; empty otherwise). 32 bytes on a 64-bit target.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ParamAbi {
    pub kind: u32,
    pub bits: u64,
    pub text: StrAbi,
}

/// One error of a lent error (`ABI_VERSION` 21): its catalog id's number (`vike_errors::ErrorId`) and its params in
/// the declaring variant's order. 24 bytes on a 64-bit target.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ErrorAbi {
    pub id: u64,
    pub params: SliceAbi<ParamAbi>,
}

/// A `vike_errors::ErrorCode` laid out to LEND for one call (`ABI_VERSION` 21): an order event's error the host lends
/// `on_order_event`, a refusal the file lends `deny`. [`LentError::rows`] is what crosses: `[0]` the error itself,
/// then the errors it carries and the items of its lists in pre-order, each [`PARAM_ERROR`] or [`PARAM_LIST`] param's
/// `bits` the index of its row, always past its own row's. The rows, their params and their texts are owned here, so
/// they stay valid while this value is alive (a move keeps them: they live on the heap). [`read_lent_error`] is the
/// other side's read. Built per refusal, never per bar: no error lends nothing and allocates nothing.
#[derive(Default)]
pub struct LentError {
    rows: Vec<ErrorAbi>,
    params: Vec<ParamAbi>,
    texts: Vec<std::sync::Arc<str>>,
}

impl LentError {
    /// `code` laid out to lend; `None` lends no rows ("no error").
    pub fn of(code: Option<&vike_errors::ErrorCode>) -> Self {
        let mut lent = LentError::default();
        let Some(code) = code else {
            return lent;
        };
        // a venue's and an enum value's word cross beside their code (`PARAM_VENUE`, `PARAM_ENUM`)
        vike_model::teach_param_vocabularies();
        let mut spans = Vec::new();
        lent.push(code.id.0, code.params(), 1, &mut spans);
        // The params are all pushed, so their buffer moves no more: the rows point into it now.
        lent.rows = spans
            .into_iter()
            .map(|(id, start, len)| ErrorAbi {
                id,
                params: SliceAbi::of(&lent.params[start..start + len]),
            })
            .collect();
        lent
    }

    /// Lays out a row of `id` and `params` (an error: its id and its params; a list's items: [`PARAM_LIST`]'s row) as
    /// the next row, the rows its params name after it, and answers its index. An error carried deeper than
    /// `vike_errors::MAX_ERROR_DEPTH` is not laid out: its param's index stays 0, never past its own row's, which
    /// [`read_lent_error`] reads as id 0. A list counts no level: its items' row sits at its owner's depth, as their
    /// own errors sit one below it.
    fn push(
        &mut self,
        id: u64,
        params: &[vike_errors::ParamValue],
        depth: usize,
        spans: &mut Vec<(u64, usize, usize)>,
    ) -> u64 {
        use vike_errors::ParamValue;
        let at = spans.len() as u64;
        let start = self.params.len();
        spans.push((id, start, params.len()));
        for param in params {
            let (kind, bits, text) = match *param {
                ParamValue::Int(n) => (PARAM_INT, n as u64, None),
                ParamValue::Uint(n) => (PARAM_UINT, n, None),
                ParamValue::Float(x) => (PARAM_FLOAT, x.to_bits(), None),
                ParamValue::Text(t) => (PARAM_TEXT, 0, Some(t.written())),
                ParamValue::Error(_) => (PARAM_ERROR, 0, None),
                // Every kind is named, so a new one is a compile error here, never a guess. ⚠ The glue of an older
                // SDK's adapter compiles these arms too, against that SDK's kit: sdk-23's (the oldest held) has every
                // kind this one has, its venue a code. A kind a later kit adds stays in this host's build
                // (`#[cfg(not(feature = "adapted"))]`) while an adapter is held for a kit without it, the glue's arm
                // for it a wildcard, as the typed kinds' were while sdk-15's kit (a venue its word) was adapted.
                ParamValue::Venue(code) => {
                    let word = vike_errors::word_of(vike_errors::VENUE_VOCABULARY, code.into());
                    (PARAM_VENUE, u64::from(code), word.map(std::sync::Arc::<str>::from))
                }
                ParamValue::Symbol(t) => (PARAM_SYMBOL, 0, Some(t.written())),
                ParamValue::Account(t) => (PARAM_ACCOUNT, 0, Some(t.written())),
                ParamValue::Mount(t) => (PARAM_MOUNT, 0, Some(t.written())),
                ParamValue::Order(t) => (PARAM_ORDER, 0, Some(t.written())),
                ParamValue::Enum(vike_errors::EnumCode(ty, code)) => {
                    let word = vike_errors::word_of(ty, code).map(std::sync::Arc::<str>::from);
                    (PARAM_ENUM, (u64::from(ty) << 16) | u64::from(code), word)
                }
                ParamValue::List(_) => (PARAM_LIST, 0, None),
            };
            // The text's bytes live in its `Arc`, which `texts` keeps: moving the `Arc` moves no byte.
            let text = text.map_or_else(StrAbi::empty, |t| {
                let lent = StrAbi::of(&t);
                self.texts.push(t);
                lent
            });
            self.params.push(ParamAbi { kind, bits, text });
        }
        for (k, param) in params.iter().enumerate() {
            if let ParamValue::Error(inner) = param {
                if depth < vike_errors::MAX_ERROR_DEPTH {
                    let inner = inner.written();
                    self.params[start + k].bits =
                        self.push(inner.id.0, inner.params(), depth + 1, spans);
                }
            } else if let Some((items, more)) = param.list_items() {
                self.params[start + k].bits = self.push(u64::from(more), &items, depth, spans);
            }
        }
        at
    }

    /// The rows to lend, valid while this value is alive.
    pub fn rows(&self) -> SliceAbi<ErrorAbi> {
        SliceAbi::of(&self.rows)
    }
}

/// The error a peer lent as `lent` ([`LentError::rows`]), rebuilt into THIS side's own `vike_errors` tables (a strategy
/// file links its own copy, so a handle never crosses); `None` for no rows. Built from the last row back, so a carried
/// error is built before the row that carries it, with no recursion. A [`PARAM_ERROR`] index that is not past its own
/// row's or not inside the rows, or that names one already [`vike_errors::MAX_ERROR_DEPTH`] deep, reads as id 0, so a
/// hostile peer cannot make the read loop or nest without end; a row with more than `vike_errors::MAX_PARAMS` params
/// reads as id 0 with none; a param kind this side does not know reads as its text. A [`PARAM_LIST`] reads its row's
/// params as the items (its depth its items' errors', a list counting no level); an index that is not past its own
/// row's or not inside the rows, or items `vike_errors::ParamValue::list` refuses (more than
/// `vike_errors::MAX_LIST_ITEMS`, a list among them), read as an empty text, and so does every list on a side whose kit
/// has no list kind (`KitList`). It borrows under [`read_borrowed_str`]'s contract (inside a `catch_unwind`).
pub fn read_lent_error(lent: SliceAbi<ErrorAbi>) -> Option<vike_errors::ErrorCode> {
    use vike_errors::{ErrorCode, ErrorId, ParamValue};
    let rows = read_borrowed_slice(lent.ptr, lent.len, "lent error rows");
    // Each row's code and depth (1 for one that carries none), and its params as read: a list's items.
    let mut built = vec![(ErrorCode::UNSTATED, 1usize); rows.len()];
    let mut read: Vec<Vec<ParamValue>> = vec![Vec::new(); rows.len()];
    for at in (0..rows.len()).rev() {
        let row = &rows[at];
        let params = read_borrowed_slice(row.params.ptr, row.params.len, "lent error params");
        let mut depth = 1;
        let values: Vec<ParamValue> = params
            .iter()
            .map(|p| match p.kind {
                PARAM_INT => ParamValue::Int(p.bits as i64),
                PARAM_UINT => ParamValue::Uint(p.bits),
                PARAM_FLOAT => ParamValue::float(f64::from_bits(p.bits)),
                PARAM_VENUE => {
                    let word = read_borrowed_str(p.text.ptr, p.text.len, "lent error venue");
                    lent_venue(p.bits, word)
                }
                PARAM_SYMBOL => {
                    ParamValue::symbol(read_borrowed_str(p.text.ptr, p.text.len, "lent symbol"))
                }
                PARAM_ACCOUNT => {
                    ParamValue::account(read_borrowed_str(p.text.ptr, p.text.len, "lent account"))
                }
                PARAM_MOUNT => {
                    ParamValue::mount(read_borrowed_str(p.text.ptr, p.text.len, "lent mount"))
                }
                PARAM_ORDER => {
                    ParamValue::order(read_borrowed_str(p.text.ptr, p.text.len, "lent order"))
                }
                PARAM_ENUM => ParamValue::Enum(vike_errors::EnumCode(
                    (p.bits >> 16) as u16,
                    (p.bits & 0xffff) as u16,
                )),
                PARAM_ERROR => {
                    let (code, below) = usize::try_from(p.bits)
                        .ok()
                        .filter(|&i| i > at)
                        .and_then(|i| built.get(i))
                        .filter(|(_, d)| *d < vike_errors::MAX_ERROR_DEPTH)
                        .copied()
                        .unwrap_or((ErrorCode::UNSTATED, 1));
                    depth = depth.max(below + 1);
                    ParamValue::error(code)
                }
                PARAM_LIST => {
                    let i = usize::try_from(p.bits).ok().filter(|&i| i > at && i < rows.len());
                    let list =
                        i.and_then(|i| Some((i, ParamValue::list(&read[i], rows[i].id == 1)?)));
                    let Some((i, list)) = list else { return ParamValue::text("") };
                    depth = depth.max(built[i].1);
                    list
                }
                _ => ParamValue::text(read_borrowed_str(p.text.ptr, p.text.len, "lent error text")),
            })
            .collect();
        let code = ErrorCode::new(ErrorId(row.id), &values).unwrap_or(ErrorCode::UNSTATED);
        built[at] = (code, depth);
        read[at] = values;
    }
    built.first().map(|(code, _)| *code)
}

/// A lent [`PARAM_VENUE`]: its code when the peer lent one (`bits`, never 0), else the word it lent (as an sdk-15
/// file did through its adapter, its kit's venue a word; no SDK held now lends one), a roster venue's word read as
/// its code and any other as its text, so its words stay. The glue of sdk-23's adapter reads it so too: its kit's
/// venue is a code.
fn lent_venue(bits: u64, word: &str) -> vike_errors::ParamValue {
    use vike_errors::ParamValue;
    match u8::try_from(bits) {
        Ok(code) if code != 0 => ParamValue::Venue(code),
        _ => vike_model::Venue::from_word(word)
            .map_or_else(|| ParamValue::text(word), |venue| ParamValue::Venue(venue.code())),
    }
}

/// The wire mirror of `vike_model::OrderEvent` (`ABI_VERSION` 21, SPEC_NO_TEXT §2.2): the order's two ids, a `kind`
/// code and the flat union of every variant's TYPED payload. No platform words cross: the causes and the denial as
/// numbers, the error as lent rows ([`LentError`]); the only text is a param's.
/// No order client id crosses (`ABI_VERSION` 19, plan D's B3). 56 bytes on a 64-bit target.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct OrderEventAbi {
    /// The id of the strategy's order the event is about (`ABI_VERSION` 18, decision 0313: [`order_id_code`]);
    /// 0 only for an event no runtime stamped (`vike_model::OrderEvent::order_strategy_id`'s `None`).
    pub order_strategy_id: u64,
    /// The id of the rebalance the order is a child of, 0 for none (`ABI_VERSION` 18).
    pub rebalance_strategy_id: u64,
    /// One of the `ORDER_EVENT_*` codes.
    pub kind: u32,
    /// `Canceled`'s `vike_model::CancelCause::code`; 0 for the other seven. A code this side does not know reads as
    /// the cause's unstated reading (`vike_model::events::CancelCause::of_code`). The codes after `VenueUnknown`'s 24
    /// (25 `market_halted`, 26 `venue_admin`, 27 `rebalance`) are additive: an older file reads them as unstated, so no
    /// cut.
    pub cancel_cause: u32,
    /// `Denied`'s and `ModifyDenied`'s `vike_model::RefusalOrderDenial` as its id's number (FNV-1a 64 of its word, its
    /// `error_code().id`); 0 for the other six. A number this side does not know reads as `RefusalOrderDenial::Unstated`, so a
    /// newer host's denial forces no cut.
    pub denial: u64,
    /// `Rejected`'s `vike_model::RejectCause` (`REJECT_CAUSE_*`); [`REJECT_CAUSE_NONE`] for none, for every other kind
    /// and for a code this side does not know.
    pub reject_cause: u32,
    /// The event's error ([`order_event_error`], lent by a [`LentError`]); no rows for none.
    pub errors: SliceAbi<ErrorAbi>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(
    size_of::<OrderEventAbi>() == 56 && size_of::<ErrorAbi>() == 24 && size_of::<ParamAbi>() == 32,
    "SPEC_NO_TEXT §2.2's sizes"
);

impl OrderEventAbi {
    /// `event` as it crosses, its error lent by `lent` (`LentError::of(order_event_error(&event.kind).as_ref())`),
    /// which the caller keeps alive for the call.
    pub fn of(event: &vike_model::OrderEvent, lent: &LentError) -> Self {
        use vike_model::OrderEventKind;
        use vike_model::events::RejectCause;
        let (mut cancel_cause, mut denial, mut reject_cause) = (0, 0, REJECT_CAUSE_NONE);
        match &event.kind {
            OrderEventKind::Canceled { cause, .. } => {
                cancel_cause = u32::from(cause.code());
            }
            OrderEventKind::Denied { denial: d, .. }
            | OrderEventKind::ModifyDenied { denial: d, .. } => {
                denial = d.error_code().id.0;
            }
            OrderEventKind::Rejected { cause, .. } => {
                reject_cause = match cause {
                    None => REJECT_CAUSE_NONE,
                    Some(RejectCause::NothingToReduce) => REJECT_CAUSE_NOTHING_TO_REDUCE,
                    Some(RejectCause::PostOnlyWouldCross) => REJECT_CAUSE_POST_ONLY_WOULD_CROSS,
                };
            }
            OrderEventKind::Accepted
            | OrderEventKind::Expired
            | OrderEventKind::Filled
            | OrderEventKind::ModifyRejected { .. } => {}
        }
        OrderEventAbi {
            order_strategy_id: order_id_code(event.order_strategy_id),
            rebalance_strategy_id: order_id_code(event.rebalance_strategy_id),
            kind: order_event_code(&event.kind),
            cancel_cause,
            denial,
            reject_cause,
            errors: lent.rows(),
        }
    }

    /// `None` when `kind` is a code this side does not know, refused rather than defaulted: a strategy's
    /// retry/refresh/abort machine keys off exactly this kind, so an invented `Canceled` would make a live order look
    /// dead and free a slot that is still occupied. A denial number this side does not know reads as
    /// `RefusalOrderDenial::Unstated`, so the terminal event is still delivered, never dropped (decision 0301: the type is
    /// what a strategy decides on, never guessed); a refusal that lends no error reads as
    /// `vike_errors::ErrorCode::UNSTATED`.
    pub fn to_order_lifecycle(&self) -> Option<vike_model::OrderEvent> {
        use vike_model::events::RejectCause;
        use vike_model::{OrderEventKind, RefusalOrderDenial, RefusalOrderDenialId};
        // `into`: an older kit's kind boxes the error (the adapter's glue compiles this), this one's interns it
        let error =
            || read_lent_error(self.errors).unwrap_or(vike_errors::ErrorCode::UNSTATED).into();
        let denial = || {
            RefusalOrderDenialId::ALL
                .into_iter()
                .find(|id| vike_utility::fnv::fnv1a64(id.word().as_bytes()) == self.denial)
                .map_or(RefusalOrderDenial::Unstated, RefusalOrderDenial::of_id)
        };
        let kind = match self.kind {
            ORDER_EVENT_ACCEPTED => OrderEventKind::Accepted,
            ORDER_EVENT_REJECTED => OrderEventKind::Rejected {
                error: error(),
                cause: match self.reject_cause {
                    REJECT_CAUSE_NOTHING_TO_REDUCE => Some(RejectCause::NothingToReduce),
                    REJECT_CAUSE_POST_ONLY_WOULD_CROSS => Some(RejectCause::PostOnlyWouldCross),
                    _ => None,
                },
            },
            ORDER_EVENT_DENIED => OrderEventKind::Denied { error: error(), denial: denial() },
            ORDER_EVENT_CANCELED => OrderEventKind::Canceled {
                cause: vike_model::events::CancelCause::of_code(u64::from(self.cancel_cause)),
                error: read_lent_error(self.errors).map(Into::into),
            },
            ORDER_EVENT_EXPIRED => OrderEventKind::Expired,
            ORDER_EVENT_FILLED => OrderEventKind::Filled,
            ORDER_EVENT_MODIFY_DENIED => {
                OrderEventKind::ModifyDenied { error: error(), denial: denial() }
            }
            ORDER_EVENT_MODIFY_REJECTED => OrderEventKind::ModifyRejected { error: error() },
            _ => return None,
        };
        Some(vike_model::OrderEvent {
            order_strategy_id: vike_model::OrderStrategyId::new(self.order_strategy_id),
            rebalance_strategy_id: vike_model::OrderStrategyId::new(self.rebalance_strategy_id),
            kind,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// `TradingStatus` (`ABI_VERSION` 16, decision 0305): the account's right to trade, as codes, with an
// EXHAUSTIVE mapping in both directions.
// ---------------------------------------------------------------------------------------------

pub const TRADING_STATE_ACTIVE: u32 = 0;
pub const TRADING_STATE_REDUCING: u32 = 1;
pub const TRADING_STATE_HALTED: u32 = 2;

/// No cause: the state is `Active`.
pub const TRADING_CAUSE_NONE: u32 = 0;
pub const TRADING_CAUSE_OPERATOR: u32 = 1;
pub const TRADING_CAUSE_OPERATOR_ACCOUNT: u32 = 2;
pub const TRADING_CAUSE_ACCOUNT_HOLD: u32 = 3;
pub const TRADING_CAUSE_RESTORED: u32 = 4;
pub const TRADING_CAUSE_SILENCE_DEADMAN: u32 = 5;
pub const TRADING_CAUSE_LINK_DEADMAN: u32 = 6;
pub const TRADING_CAUSE_FAULT: u32 = 7;
pub const TRADING_CAUSE_JOURNAL_FENCE: u32 = 8;
pub const TRADING_CAUSE_DRAWDOWN_LATCH: u32 = 9;
pub const TRADING_CAUSE_HALT_FILE: u32 = 10;
pub const TRADING_CAUSE_GATEWAY_LINK_DOWN: u32 = 11;
pub const TRADING_CAUSE_VENUE_LINK_DOWN: u32 = 12;
/// Why the account does not run crosses as [`TradingStatusAbi::not_running`] (a `TRADING_NOT_RUNNING_*`
/// code) and, for an arming's block, [`TradingStatusAbi::block`].
pub const TRADING_CAUSE_ACCOUNT_NOT_RUNNING: u32 = 13;
pub const TRADING_CAUSE_ORDERS_HELD: u32 = 14;
pub const TRADING_CAUSE_ACCOUNT_STOPPED: u32 = 15;
pub const TRADING_CAUSE_MOUNT_BUDGET_LATCH: u32 = 16;
pub const TRADING_CAUSE_AWAITING_FIRST_BALANCE: u32 = 17;
pub const TRADING_CAUSE_AWAITING_RECONCILE: u32 = 18;
/// A cause this build cannot name (`TradingStatusCause::Unknown`: a newer node said it), at the step it was said.
pub const TRADING_CAUSE_UNKNOWN: u32 = 19;

/// No reason: the cause is not [`TRADING_CAUSE_ACCOUNT_NOT_RUNNING`].
pub const TRADING_NOT_RUNNING_NONE: u32 = 0;
/// `NotRunningReason::Arming`: its block's word crosses as [`TradingStatusAbi::block`].
pub const TRADING_NOT_RUNNING_ARMING: u32 = 1;
pub const TRADING_NOT_RUNNING_RESTART_REQUIRED: u32 = 2;
pub const TRADING_NOT_RUNNING_RESTARTING: u32 = 3;
pub const TRADING_NOT_RUNNING_LANE_TWIN_GONE: u32 = 4;
pub const TRADING_NOT_RUNNING_RESTORED_WITHOUT_ACCOUNT: u32 = 5;
/// `NotRunningReason::Unknown`: a reason or block this side cannot name. What the guest reads for any reason code or
/// arming block word its SDK does not know, so a newer host's word never drops a status nor reads `Active`.
pub const TRADING_NOT_RUNNING_UNKNOWN: u32 = 6;

/// `vike_model::TradingStatus` as plain data (`ABI_VERSION` 16): answered BY VALUE by
/// `BrokerVTableAbi::trading_status` and lent behind a pointer to `on_trading_status`. The route's label is the
/// host's own handle and the block borrows `'static` text of the host (an `ArmingBlock`'s word), so a read's
/// answer stays readable after the call, and the file keeps the handle as it is.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TradingStatusAbi {
    /// The route's venue (`TradingStatus::route`'s `AccountRef::venue`) as its `vike_model::Venue::code`, 0 for
    /// no route (`ABI_VERSION` 21; the route key's text before).
    pub route_venue: u8,
    /// The route's account label, the host's handle (`AccountLabel::Named`'s); `Symbol::EMPTY` for the venue's
    /// default account and for no route.
    pub route_label: vike_marketdata::Symbol,
    /// One of the `TRADING_STATE_*` codes.
    pub state: u32,
    /// One of the `TRADING_CAUSE_*` codes.
    pub cause: u32,
    /// One of the `TRADING_NOT_RUNNING_*` codes: why a [`TRADING_CAUSE_ACCOUNT_NOT_RUNNING`] cause's account does
    /// not run (`vike_model::NotRunningReason`); [`TRADING_NOT_RUNNING_NONE`] for every other cause.
    pub not_running: u32,
    /// The `ArmingBlock` word of a [`TRADING_NOT_RUNNING_ARMING`] reason; empty for every other.
    pub block: StrAbi,
    /// `TradingStatus::since_ms`.
    pub since_ms: i64,
}

impl TradingStatusAbi {
    /// The strictest status, `TradingStatusCause::Unknown` at `Halted` with no route since 0: what the host answers
    /// after a panic in its broker's `trading_status` (never `Active`), a constant so no call builds it.
    pub const UNKNOWN_AT_HALTED: TradingStatusAbi = TradingStatusAbi {
        route_venue: 0,
        route_label: vike_marketdata::Symbol::EMPTY,
        state: TRADING_STATE_HALTED,
        cause: TRADING_CAUSE_UNKNOWN,
        not_running: TRADING_NOT_RUNNING_NONE,
        block: StrAbi::empty(),
        since_ms: 0,
    };

    /// `status` as codes. EXHAUSTIVE maps, no `_` arm: a new state, cause or reason is a compile error here,
    /// never a status a strategy file misreads.
    pub fn of(status: &vike_model::TradingStatus) -> Self {
        use vike_model::NotRunningReason as R;
        use vike_model::TradingStatusCause as C;
        let state = match status.state() {
            vike_model::TradingState::Active => TRADING_STATE_ACTIVE,
            vike_model::TradingState::Reducing => TRADING_STATE_REDUCING,
            vike_model::TradingState::Halted => TRADING_STATE_HALTED,
        };
        let (cause, reason) = match status.cause() {
            None => (TRADING_CAUSE_NONE, None),
            Some(C::Operator) => (TRADING_CAUSE_OPERATOR, None),
            Some(C::OperatorAccount) => (TRADING_CAUSE_OPERATOR_ACCOUNT, None),
            Some(C::AccountHold) => (TRADING_CAUSE_ACCOUNT_HOLD, None),
            Some(C::Restored) => (TRADING_CAUSE_RESTORED, None),
            Some(C::SilenceDeadman) => (TRADING_CAUSE_SILENCE_DEADMAN, None),
            Some(C::LinkDeadman) => (TRADING_CAUSE_LINK_DEADMAN, None),
            Some(C::Fault) => (TRADING_CAUSE_FAULT, None),
            Some(C::JournalFence) => (TRADING_CAUSE_JOURNAL_FENCE, None),
            Some(C::DrawdownLatch) => (TRADING_CAUSE_DRAWDOWN_LATCH, None),
            Some(C::HaltFile) => (TRADING_CAUSE_HALT_FILE, None),
            Some(C::GatewayLinkDown) => (TRADING_CAUSE_GATEWAY_LINK_DOWN, None),
            Some(C::VenueLinkDown) => (TRADING_CAUSE_VENUE_LINK_DOWN, None),
            Some(C::AccountNotRunning(reason)) => (TRADING_CAUSE_ACCOUNT_NOT_RUNNING, Some(reason)),
            Some(C::OrdersHeld) => (TRADING_CAUSE_ORDERS_HELD, None),
            Some(C::AccountStopped) => (TRADING_CAUSE_ACCOUNT_STOPPED, None),
            Some(C::MountBudgetLatch) => (TRADING_CAUSE_MOUNT_BUDGET_LATCH, None),
            Some(C::AwaitingFirstBalance) => (TRADING_CAUSE_AWAITING_FIRST_BALANCE, None),
            Some(C::AwaitingReconcile) => (TRADING_CAUSE_AWAITING_RECONCILE, None),
            Some(C::Unknown) => (TRADING_CAUSE_UNKNOWN, None),
        };
        let (not_running, block) = match reason {
            None => (TRADING_NOT_RUNNING_NONE, ""),
            Some(R::Arming(block)) => (TRADING_NOT_RUNNING_ARMING, block.block().word()),
            Some(R::RestartRequired) => (TRADING_NOT_RUNNING_RESTART_REQUIRED, ""),
            Some(R::Restarting) => (TRADING_NOT_RUNNING_RESTARTING, ""),
            Some(R::LaneTwinGone) => (TRADING_NOT_RUNNING_LANE_TWIN_GONE, ""),
            Some(R::RestoredWithoutAccount) => (TRADING_NOT_RUNNING_RESTORED_WITHOUT_ACCOUNT, ""),
            Some(R::Unknown) => (TRADING_NOT_RUNNING_UNKNOWN, ""),
        };
        use vike_model::accounts::account_keys::AccountLabel;
        let route = status.route();
        TradingStatusAbi {
            route_venue: route.map_or(0, |r| r.venue.code()),
            route_label: match route.map(|r| r.label) {
                Some(AccountLabel::Named(label)) => label,
                Some(AccountLabel::Default) | None => vike_marketdata::Symbol::EMPTY,
            },
            state,
            cause,
            not_running,
            block: StrAbi::of(block),
            since_ms: status.since_ms(),
        }
    }

    /// The status the codes name, built through `vike_model::TradingStatus`'s own validated builders (a not-running
    /// reason or block this side does not know reads as `NotRunningReason::Unknown`); `None` for a state or cause
    /// code this side does not know AND for a shape no status has (a cause at a step it does not
    /// stand at, a reason or a block beside a cause that carries none, a block an account runs under), which the
    /// caller refuses: a status is a claim a strategy trades on, never a guessed `Active`.
    pub fn to_status(&self) -> Option<vike_model::TradingStatus> {
        use vike_model::TradingStatusCause as C;
        let state = match self.state {
            TRADING_STATE_ACTIVE => vike_model::TradingState::Active,
            TRADING_STATE_REDUCING => vike_model::TradingState::Reducing,
            TRADING_STATE_HALTED => vike_model::TradingState::Halted,
            _ => return None,
        };
        let cause = match self.cause {
            TRADING_CAUSE_NONE => None,
            TRADING_CAUSE_OPERATOR => Some(C::Operator),
            TRADING_CAUSE_OPERATOR_ACCOUNT => Some(C::OperatorAccount),
            TRADING_CAUSE_ACCOUNT_HOLD => Some(C::AccountHold),
            TRADING_CAUSE_RESTORED => Some(C::Restored),
            TRADING_CAUSE_SILENCE_DEADMAN => Some(C::SilenceDeadman),
            TRADING_CAUSE_LINK_DEADMAN => Some(C::LinkDeadman),
            TRADING_CAUSE_FAULT => Some(C::Fault),
            TRADING_CAUSE_JOURNAL_FENCE => Some(C::JournalFence),
            TRADING_CAUSE_DRAWDOWN_LATCH => Some(C::DrawdownLatch),
            TRADING_CAUSE_HALT_FILE => Some(C::HaltFile),
            TRADING_CAUSE_GATEWAY_LINK_DOWN => Some(C::GatewayLinkDown),
            TRADING_CAUSE_VENUE_LINK_DOWN => Some(C::VenueLinkDown),
            TRADING_CAUSE_ACCOUNT_NOT_RUNNING => {
                Some(C::AccountNotRunning(self.not_running_reason()?))
            }
            TRADING_CAUSE_ORDERS_HELD => Some(C::OrdersHeld),
            TRADING_CAUSE_ACCOUNT_STOPPED => Some(C::AccountStopped),
            TRADING_CAUSE_MOUNT_BUDGET_LATCH => Some(C::MountBudgetLatch),
            TRADING_CAUSE_AWAITING_FIRST_BALANCE => Some(C::AwaitingFirstBalance),
            TRADING_CAUSE_AWAITING_RECONCILE => Some(C::AwaitingReconcile),
            TRADING_CAUSE_UNKNOWN => Some(C::Unknown),
            _ => return None,
        };
        // a reason or a block rides only a not-running cause (`not_running_reason` read them)
        let carries_reason = matches!(cause, Some(C::AccountNotRunning(_)));
        if !carries_reason && (self.not_running != TRADING_NOT_RUNNING_NONE || self.block.len != 0)
        {
            return None;
        }
        let route = self.route();
        match cause {
            None => (state == vike_model::TradingState::Active)
                .then(|| vike_model::TradingStatus::active(route, self.since_ms)),
            Some(cause) => vike_model::TradingStatus::new(route, state, cause, self.since_ms),
        }
    }

    /// The account key the route's code and label name; `None` for no route, and for a venue code this side does
    /// not read (a newer host's), as the observe wire reads a route word it does not know: the status itself still
    /// stands. The label is the host's handle, kept as it is (the host validated it at its own door).
    fn route(&self) -> Option<vike_model::accounts::account_keys::AccountRef> {
        use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
        let venue = vike_model::Venue::from_code(self.route_venue)?;
        let label = if self.route_label.is_empty() {
            AccountLabel::Default
        } else {
            AccountLabel::Named(self.route_label)
        };
        Some(AccountRef { venue, label })
    }

    /// Why a [`TRADING_CAUSE_ACCOUNT_NOT_RUNNING`] cause's account does not run. A reason code or an arming block
    /// word this side does not know (a newer host's: the block list is not in the boundary hash) is
    /// `NotRunningReason::Unknown`, the tolerant reader's answer, so the account still reads not running at
    /// `Halted`. `None` for a shape no host builds: no reason, a block the account RUNS under
    /// (`vike_model::NotRunningBlock`'s `TryFrom`), or a block beside a reason that carries none.
    fn not_running_reason(&self) -> Option<vike_model::NotRunningReason> {
        use vike_model::NotRunningReason as R;
        let blockless = |reason: R| (self.block.len == 0).then_some(reason);
        match self.not_running {
            TRADING_NOT_RUNNING_ARMING => {
                let word = read_borrowed_str(self.block.ptr, self.block.len, "arming block");
                match vike_model::ArmingBlock::from_word(word) {
                    // a block the account runs under is no reason it does not run: a shape no host builds
                    Some(block) => {
                        Some(R::Arming(vike_model::NotRunningBlock::try_from(block).ok()?))
                    }
                    // a newer host's block (the word list is not in the boundary hash): read, never dropped
                    None => Some(R::Unknown),
                }
            }
            TRADING_NOT_RUNNING_RESTART_REQUIRED => blockless(R::RestartRequired),
            TRADING_NOT_RUNNING_RESTARTING => blockless(R::Restarting),
            TRADING_NOT_RUNNING_LANE_TWIN_GONE => blockless(R::LaneTwinGone),
            TRADING_NOT_RUNNING_RESTORED_WITHOUT_ACCOUNT => blockless(R::RestoredWithoutAccount),
            // a not-running cause names a reason: none is a shape no host builds
            TRADING_NOT_RUNNING_NONE => None,
            // `TRADING_NOT_RUNNING_UNKNOWN`, and a newer host's code: the account still does not run
            _ => Some(R::Unknown),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The L2 BOOK CURSOR (`ABI_VERSION` 3, tier 3).
//
// ⚠ `L2Book`'s `bids`/`asks` are PRIVATE `BTreeMap<i64, f64>`s. There is no flat mirror of it to
// build — not "it would be large", but "the type does not expose its levels as data at all" — so
// the book crosses as a CURSOR, the shape the bars crossed in until `ABI_VERSION` 14 lent them in place.
//
// WHAT ONE `on_l2_book` DISPATCH COSTS, stated here because a cursor can look cheaper than it
// is. The host flattens its book ONCE per dispatch into two `Vec<L2BookLevelAbi>`s
// (`bid_levels + ask_levels` `BTreeMap` steps, two allocations) and lends THAT through `ctx`;
// then the guest makes `2 + 2 + bid_levels + ask_levels` C-ABI crossings and rebuilds an
// `L2Book`, which is `bid_levels + ask_levels` `BTreeMap` inserts. So it is O(levels) end to end,
// twice.
//
// It is NOT the cursor that makes the copy unavoidable: `Strategy::on_l2_book` hands user code
// a concrete `&L2Book`, so SOMETHING must materialise one on the strategy file's side of the boundary
// whatever shape the payload takes. What the cursor buys over the alternatives is that the HOST
// never clones its own book, no second serialisation format exists to drift, and a level is
// plain data at every step.
//
// ⚠ The host-side FLATTEN is what keeps `level_at` O(1) and is the reason `ctx` is not simply the
// `&L2Book`: a `BTreeMap` has no index, so a literal per-index seek would be `nth(i)` — O(i) —
// and a full walk would be O(levels²) node steps. A 200-level book would pay 40,000 of them per
// event to deliver 400.
// ---------------------------------------------------------------------------------------------

/// One price level as plain data — the wire mirror of `vike_marketdata::L2BookLevel`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct L2BookLevelAbi {
    pub price: f64,
    pub qty: f64,
}

impl L2BookLevelAbi {
    /// An all-zero level, for the out-param a cursor read writes into — so a caller that ignores
    /// the returned `bool` reads a well-defined empty level rather than uninitialised stack
    /// memory.
    pub fn empty() -> Self {
        L2BookLevelAbi { price: 0.0, qty: 0.0 }
    }
}

/// `side` values for the cursor below. Same convention as `OrderBroker::place`'s `side`.
pub const SIDE_BID: i32 = 1;
pub const SIDE_ASK: i32 = -1;

/// The host's book, erased — `ctx` is host-owned and valid for the duration of ONE
/// `vike_strategy_on_l2_book` call, `vtable` is host-owned and `'static`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BookRef {
    pub ctx: *mut core::ffi::c_void,
    pub vtable: *const BookVTable,
}

/// What a strategy file may ask the host about the book it was just handed.
#[repr(C)]
pub struct BookVTable {
    pub tick_size: extern "C" fn(*mut core::ffi::c_void) -> f64,
    pub last_sequence: extern "C" fn(*mut core::ffi::c_void) -> u64,
    /// How many levels `side` ([`SIDE_BID`] / [`SIDE_ASK`]) has.
    pub side_len: extern "C" fn(*mut core::ffi::c_void, i32) -> usize,
    /// Writes level `i` of `side` into `out`, BEST FIRST (bids high->low, asks low->high).
    /// Returns false when `i` is out of range, leaving `out` untouched.
    pub level_at: extern "C" fn(*mut core::ffi::c_void, i32, usize, *mut L2BookLevelAbi) -> bool,
}

/// What every `extern "C"` entry point returns. A strategy file never unwinds.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrategyFileStatusAbi {
    Ok = 0,
    Panicked = 1,
    BadHandle = 2,
    BadParams = 3,
}

/// What `Strategy::load_state` answers across the boundary (`ABI_VERSION` 17, `host::StrategyVTableAbi::load_state`):
/// the dispatch's `status`, and when it is `Ok` the strategy's own REFUSAL of the state in its words
/// (`vike_model::StrategyStateRefusal`), lent from the file's handle until its next call; `None` is the state
/// accepted. A panic, a null handle and bytes that are not one msgpack value stay statuses, never a refusal.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LoadStateAbi {
    pub status: StrategyFileStatusAbi,
    pub refusal: OptionAbi<StrAbi>,
}

impl LoadStateAbi {
    /// A dispatch that answered `status` and no refusal.
    pub fn status(status: StrategyFileStatusAbi) -> Self {
        LoadStateAbi { status, refusal: OptionAbi::new(None, StrAbi::empty()) }
    }
}

/// The host's broker, erased. `ctx` is an erased `&mut OrderBrokerSimulator`; `vtable` is
/// host-owned and `'static`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BrokerRef {
    pub ctx: *mut core::ffi::c_void,
    pub vtable: *const BrokerVTableAbi,
}

/// The host's side of the boundary: what a strategy file may call back into.
///
/// ⚠ **A symbol crosses as its `vike_model::SymbolId` (`ABI_VERSION` 20), a `u32`**: every verb and every
/// per-symbol read (`position`, `price`, `average_price`, `bars`, `quote_vwap`, `depth_within_price`,
/// `contract_value`, `instrument_grid`, `trading_status`), so no order and no read carries a symbol's text.
/// Text reaches an id only through `symbol_by_name` (the one door, asked once at start) and `symbol_id` (a row's
/// symbol); `symbol_at` answers an id's text for words. The input reads name their input by its PLACE in
/// `Strategy::inputs` (`vike_model::InputId`, a `u32`, `ABI_VERSION` 21): `input_bars` and `input_whole`.
///
/// ⚠ **The history reads LEND the host's own rows (`ABI_VERSION` 14)**: `bars`, `input_bars`,
/// `closed_trades` and `input_whole` answer a [`SliceAbi`] of the `Bar`s or `TradeClosedRow`s the host
/// keeps, as the boundary's rows ([`LentBarAbi`], [`LentTradeClosedRowAbi`]; [`layout`] holds both sides to
/// one layout), valid for the dispatch they answer. The guest asks
/// again on every read and keeps nothing, so a host whose rows move between dispatches (a `Vec` that
/// grew, paper's and live's rewritten history) is read as it is now. Until 13 they crossed as a count and
/// one item at a time, copied into the file's own history.
///
/// ⚠ **Its shape since `ABI_VERSION` 8 is the one broker interface's (decision 0277's final seam):
/// the `vike_model::OrderBroker` reads and verbs, nothing else.** The slots of the
/// retired verbs (`Broker::submit_market`/`submit_limit` and `HftBroker`'s four) are gone, and every
/// slot that places, refuses or reads an order's book carries the SYMBOL the strategy named ahead of its other
/// arguments: its id since `ABI_VERSION` 20 (`vike_model::SymbolId::OWN`, 0, the mount's own), a borrowed
/// `(ptr, len)` of its text before. Every label is a borrowed `(ptr, len)`; every `Option<f64>` an
/// [`OptionAbi`]`<f64>`; every order an [`OrderPlacementAbi`].
///
/// ⚠ **An order is named by its `vike_model::OrderStrategyId` as a `u64` (`ABI_VERSION` 18, decision 0313)**:
/// every placing slot answers the id its host broker minted, `modify` and `cancel` take one, and
/// `place_exit_leg`'s `joins` is one or 0 for none. A placing slot answers 0 only when it minted nothing: a
/// host panic, whose neutral answer `guarded` returns while it poisons the dispatch, or an empty order list.
/// The guest never reads that 0 as an id (`crate::guest`'s `order_id`): an id of another order can never
/// reach the strategy.
#[repr(C)]
pub struct BrokerVTableAbi {
    // ---- the `OrderBroker` reads ----
    pub position: extern "C" fn(*mut core::ffi::c_void, u32) -> f64,
    pub price: extern "C" fn(*mut core::ffi::c_void, u32) -> f64,
    pub equity: extern "C" fn(*mut core::ffi::c_void) -> f64,
    pub index: extern "C" fn(*mut core::ffi::c_void) -> usize,
    pub now: extern "C" fn(*mut core::ffi::c_void) -> i64,
    /// `OrderBroker::bars(&self, symbol)`, lent.
    pub bars: extern "C" fn(*mut core::ffi::c_void, u32) -> SliceAbi<LentBarAbi>,
    pub quote_vwap: extern "C" fn(*mut core::ffi::c_void, u32, i32, f64) -> OptionAbi<f64>,
    pub depth_within_price: extern "C" fn(*mut core::ffi::c_void, u32, i32, f64) -> f64,
    /// `OrderBroker::contract_value(&self, symbol)` (`ABI_VERSION` 4), flattened to
    /// [`ContractValueOptionAbi`].
    pub contract_value: extern "C" fn(*mut core::ffi::c_void, u32) -> ContractValueOptionAbi,
    /// `OrderBroker::instrument_grid(&self, symbol)` (`ABI_VERSION` 5), flattened to [`GridOptionAbi`].
    pub instrument_grid: extern "C" fn(*mut core::ffi::c_void, u32) -> GridOptionAbi,
    /// `OrderBroker::input_bars(&self, input)` (`ABI_VERSION` 6; the input's place since 21), lent.
    pub input_bars: extern "C" fn(*mut core::ffi::c_void, u32) -> SliceAbi<LentBarAbi>,
    /// `OrderBroker::closed_trades(&self)` (`ABI_VERSION` 6), lent; `None` is the broker keeping no ledger,
    /// never an empty one.
    pub closed_trades:
        extern "C" fn(*mut core::ffi::c_void) -> OptionAbi<SliceAbi<LentTradeClosedRowAbi>>,
    /// `OrderBroker::input_whole(&self, input)` (`ABI_VERSION` 10; the input's place since 21), lent; `None` is
    /// no whole series served (paper, live, a file not marked `runs_on = "backtest"`), never an empty one.
    pub input_whole: extern "C" fn(*mut core::ffi::c_void, u32) -> OptionAbi<SliceAbi<LentBarAbi>>,
    /// `OrderBroker::perp_metrics(&self, input)` (`ABI_VERSION` 22, decision 0328), by the input's place, lent;
    /// `OrderBroker::perp_metric` stays on its default, the last of them.
    pub perp_metrics: extern "C" fn(*mut core::ffi::c_void, u32) -> SliceAbi<LentPerpMetricAbi>,
    /// `OrderBroker::history_only_grows(&self)` (`ABI_VERSION` 13): whether every history read answers a
    /// prefix of a series that never changes (the simulator's). Nothing in the file keeps history on it
    /// since 14; the order language reads it (`vike_tactics::Tactics::closed_net`).
    pub history_only_grows: extern "C" fn(*mut core::ffi::c_void) -> bool,

    // ---- the `OrderBroker` verbs, in that trait's order (`ABI_VERSION` 5; the symbol at 8; the id at 18) ----
    /// `OrderBroker::place(symbol, label, side, qty, order, reduce_only)`, answering the order's id.
    pub place: extern "C" fn(
        *mut core::ffi::c_void,
        u32,
        *const u8,
        usize,
        i32,
        f64,
        OrderPlacementAbi,
        bool,
    ) -> u64,
    /// `OrderBroker::place_exit_leg(symbol, joins, label, side, qty, order)`: `symbol`, `joins` (the id of the
    /// exit's first leg, 0 for none: this leg starts the exit), then `label`; answering the leg's id.
    pub place_exit_leg: extern "C" fn(
        *mut core::ffi::c_void,
        u32,
        u64,
        *const u8,
        usize,
        i32,
        f64,
        OrderPlacementAbi,
    ) -> u64,
    /// `OrderBroker::place_at_close(symbol, label, side, qty, reduce_only)`, answering the order's id.
    pub place_at_close:
        extern "C" fn(*mut core::ffi::c_void, u32, *const u8, usize, i32, f64, bool) -> u64,
    /// `OrderBroker::place_close_from_fill(symbol, label, side, qty, level)`, answering the order's id.
    pub place_close_from_fill:
        extern "C" fn(*mut core::ffi::c_void, u32, *const u8, usize, i32, f64, f64) -> u64,
    /// `OrderBroker::rests_reduce_only_while_flat(&self)`.
    pub rests_reduce_only_while_flat: extern "C" fn(*mut core::ffi::c_void) -> bool,
    /// `OrderBroker::place_group(symbol, legs)`: the symbol, then the legs LENT as [`OrderListLegAbi`]
    /// rows for the call (`ABI_VERSION` 15; their JSON text before). The mirror destructures
    /// `vike_model::OrderListLeg` whole, so a field added there cannot silently stop crossing. Answers the
    /// FIRST leg's id (`ABI_VERSION` 18), 0 for no legs: the host's broker mints one per leg in a row, which the
    /// host's thunk holds it to, so leg `k`'s is the first's `OrderStrategyId::nth(k)`, built by the guest.
    pub place_group: extern "C" fn(*mut core::ffi::c_void, u32, SliceAbi<OrderListLegAbi>) -> u64,
    /// `OrderBroker::modify(order, new_qty, new_price, new_trigger)`: an id names one order of the
    /// mount whatever its symbol, so no symbol.
    pub modify:
        extern "C" fn(*mut core::ffi::c_void, u64, OptionAbi<f64>, OptionAbi<f64>, OptionAbi<f64>),
    /// `OrderBroker::cancel(order)`.
    pub cancel: extern "C" fn(*mut core::ffi::c_void, u64),
    /// `OrderBroker::deny(symbol, label, qty, error)` (`ABI_VERSION` 7): `symbol` (its id), `label` a borrowed
    /// `(ptr, len)`, then `qty`, then the refusal as the file lends it ([`LentError::rows`], `ABI_VERSION` 21: a
    /// `vike_errors::ErrorCode`, never words; the host rebuilds it with [`read_lent_error`]); answering the refused
    /// order's id.
    pub deny: extern "C" fn(
        *mut core::ffi::c_void,
        u32,
        *const u8,
        usize,
        f64,
        SliceAbi<ErrorAbi>,
    ) -> u64,
    /// `OrderBroker::publish_forecast(symbol, forecast)` (`ABI_VERSION` 11, book W35): `symbol` (its id), then the
    /// forecast's three terms (`vike_model::Forecast`'s value, horizon in milliseconds and optional
    /// confidence), which the host rebuilds through `vike_model::Forecast::new`, the one rule.
    pub publish_forecast: extern "C" fn(*mut core::ffi::c_void, u32, f64, i64, OptionAbi<f64>),
    /// `OrderBroker::average_price(&self, symbol)`.
    pub average_price: extern "C" fn(*mut core::ffi::c_void, u32) -> f64,
    /// The text of symbol `i` of the run's universe (`OrderBroker::symbol_name`, `ABI_VERSION` 8; the universe's
    /// entry `i` before 20), borrowed from the host, whose universe does not change while the strategy file is
    /// called; `None` past its end.
    pub symbol_at: extern "C" fn(*mut core::ffi::c_void, usize) -> OptionAbi<StrAbi>,
    /// `OrderBroker::trading_status(&self, symbol)` (`ABI_VERSION` 16), by value; the symbol by its id, `None` the
    /// mount-wide status (`ABI_VERSION` 20).
    pub trading_status: extern "C" fn(*mut core::ffi::c_void, OptionAbi<u32>) -> TradingStatusAbi,
    /// `OrderBroker::leverage_ceiling(&self)` (`ABI_VERSION` 17), by value ([`LeverageCeilingAbi`]): read only,
    /// no slot sets it (the owner's ruling of 2026-11-23).
    pub leverage_ceiling: extern "C" fn(*mut core::ffi::c_void) -> LeverageCeilingAbi,
    /// `OrderBroker::rebalance(request)` (`ABI_VERSION` 17, decision 0312): the request by value as a
    /// [`RebalanceRequestAbi`], its label and its legs ([`RebalanceLegAbi`] rows) LENT for the call. The host's
    /// engine works it (the simulator's book, the live core's law through the mount's drain). Answers the
    /// rebalance's id (`ABI_VERSION` 18), which its own events carry and each child's as its rebalance's.
    pub rebalance: extern "C" fn(*mut core::ffi::c_void, RebalanceRequestAbi) -> u64,
    /// How many symbols the run's universe holds (`OrderBroker::symbols`, `ABI_VERSION` 20): its ids are
    /// `0..symbol_count`.
    pub symbol_count: extern "C" fn(*mut core::ffi::c_void) -> u32,
    /// `OrderBroker::symbol(&self, name)` (`ABI_VERSION` 20): the id of the symbol named by the borrowed text,
    /// `""` the mount's own; `None` for a name outside the universe. The one door from text, which a strategy
    /// asks once, at start.
    pub symbol_by_name: extern "C" fn(*mut core::ffi::c_void, *const u8, usize) -> OptionAbi<u32>,
    /// `OrderBroker::symbol_id(&self, symbol)` (`ABI_VERSION` 20): the id of a row's symbol, the file's handle lent
    /// for the call (`ABI_VERSION` 21; its borrowed text before), which the host's broker matches by `Symbol`'s
    /// equality: pointer-equal for a host handle, else by the stored hash and the text (a handle the file interned
    /// itself); `None` for a symbol outside the universe.
    pub symbol_id:
        extern "C" fn(*mut core::ffi::c_void, *const vike_marketdata::Symbol) -> OptionAbi<u32>,
    /// `OrderBroker::market_day(&self, symbol)` (`ABI_VERSION` 22, decision 0329): the trading day the symbol's
    /// market keeps, as its `vike_model::MarketDayKind::code` (`0` the UTC day), the symbol by its id; a code the
    /// file's SDK holds no kind of reads as the UTC day.
    pub market_day: extern "C" fn(*mut core::ffi::c_void, u32) -> u8,
    /// `OrderBroker::perp_metrics_of(&self, symbol)` (`ABI_VERSION` 23, decision 0328's amendment of 2026-12-16): the
    /// rows of the symbol's own perp, the symbol by its id, lent as [`LentPerpMetricAbi`]; empty for a strategy that
    /// declared no short form `perp_metrics`. `OrderBroker::perp_metric_of` stays on its default, the last of them.
    pub perp_metrics_of: extern "C" fn(*mut core::ffi::c_void, u32) -> SliceAbi<LentPerpMetricAbi>,
}

#[path = "abi_tests.rs"]
#[cfg(test)]
mod abi_tests;
