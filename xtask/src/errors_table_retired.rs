//! The refusal ids the workspace published once and declares no more: `crate::errors_table::render_catalog` keeps
//! each in `refusals.json`, `"retired": true`, so a published id never leaves the catalog.

/// Every id a refusal enum declared once and declares no more, `(id, template, crate)`: an id is never renamed,
/// reused or dropped, so one that leaves its enum keeps its row here and the catalog goes on publishing it,
/// `"retired": true`. The first to leave went with the `databento_backfill`, `tardis_backfill` and `eod_backfill` bins
/// (2026-11-28): the three vendors are the datahub's rows now. The `vike_archive_backfill` bin's twelve and
/// `events_api_backfill`'s five and `exec_trade_backfill`'s three followed them the same day (the datahub's `vike-archive` and
/// `vike-events` rows and its `ImportExecFills` verb).
pub(super) const RETIRED: &[(&str, &str, &str)] = &[
    (
        "backfill.databento.api_key.missing",
        "DATABENTO_API_KEY not set in the credential store (vike-trader secrets set DATABENTO_API_KEY, value on stdin)",
        "vike-backfill",
    ),
    (
        "backfill.databento.schema.unknown",
        "unknown schema '{schema}': want trades|ohlcv-1m|ohlcv-1h|ohlcv-1d|mbp-1|mbp-10",
        "vike-backfill",
    ),
    (
        "backfill.day_range.invalid",
        "bad --from/--to (want YYYY-MM-DD) or --from after --to: {from}..{to}",
        "vike-backfill",
    ),
    ("backfill.eod.source.unknown", "unknown --source '{source}' (have: {have})", "vike-backfill"),
    ("backfill.events_api.date.invalid", "bad date {date}: {why}", "vike-backfill"),
    (
        "backfill.events_api.kind.unknown",
        "unknown --kind (want book|trade|quote|all)",
        "vike-backfill",
    ),
    (
        "backfill.events_api.tokens.none",
        "no tokens given — need --tokens T1,T2,... and/or --tokens-file PATH",
        "vike-backfill",
    ),
    ("backfill.exec_trade.append_failed", "appending: {why}", "vike-backfill"),
    ("backfill.exec_trade.file.unparsable", "parsing {file}: {why}", "vike-backfill"),
    ("backfill.exec_trade.file.unreadable", "reading {file}: {why}", "vike-backfill"),
    (
        "backfill.tardis.data_type.unknown",
        "unknown data-type '{data_type}': trades|quotes|incremental_book_L2|bars",
        "vike-backfill",
    ),
    (
        "backfill.tardis.interval.invalid",
        "--interval '{interval}' is not a valid interval (e.g. 1m, 5m, 1h, 1d)",
        "vike-backfill",
    ),
    ("backfill.tardis.range.not_a_date", "--start/--end must be YYYY-MM-DD", "vike-backfill"),
    ("backfill.tardis.resample.failed", "bars resample failed: {why}", "vike-backfill"),
    (
        "backfill.tokens_file.unreadable",
        "failed to read --tokens-file {path}: {why}",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.asset.without_tenor",
        "--asset given without --tenor (both or neither)",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.file.ingest_failed",
        "local-file ingest failed: {why}",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.file.kind_all",
        "--file requires an explicit --kind book|trade|quote (not the default 'all') — one local Parquet file is one \
         stream, not the archive's three-stream set",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.file.multi_day",
        "--file requires exactly one day (--from == --to); got a {days}-day range [{from}, {to}] — one local Parquet \
         file is one date, not a range",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.file.with_dry_run",
        "--file and --dry-run are mutually exclusive: the file is already local, there is nothing to plan",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.file.with_family",
        "--file and --asset/--tenor are mutually exclusive: --file names the local Parquet file outright, so there is \
         no URL left for the family target (--asset {asset} --tenor {tenor}) to resolve, and asset/tenor are not store \
         partition keys (rows land under venue=polymarket at symbol=<token_id> read from the file itself) — drop \
         --asset/--tenor, or drop --file to fetch the family file over HTTP",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.gaps.coverage_unreadable",
        "--gaps: reading coverage: {why}",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.gaps.with_range",
        "--gaps takes the day list from the store's coverage report; drop --from/--to",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.kind.unknown",
        "unknown --kind '{kind}': want book|trade|quote|all",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.manifest.fetch_failed",
        "dry-run: fetch manifest.json failed: {why}",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.range.required",
        "either --from and --to, or --gaps, is required",
        "vike-backfill",
    ),
    (
        "backfill.vike_archive.tenor.without_asset",
        "--tenor given without --asset (both or neither)",
        "vike-backfill",
    ),
    // `vike-mcp`'s background runs became jobs of the backtest daemon (the cloud plan's row 4.5): no per-process
    // registry to find a run in, to cap, or to refuse a second cancel of.
    (
        "mcp.run.already_ended",
        "background run {run_id:?} already ended ({state}): there is nothing to cancel, and run_status reads what it \
         answered",
        "vike-client",
    ),
    (
        "mcp.run.too_many_running",
        "{limit} background runs are already running in this session: wait for one to end (run_status) or stop one \
         (cancel_run), then start this one again. Nothing was started.",
        "vike-client",
    ),
    (
        "mcp.run.unknown",
        "no background run {run_id:?} in this session: a run id lasts as long as the vike-mcp process that started \
         it, and only the newest {kept} ended runs are kept",
        "vike-client",
    ),
    // The builder's one shared key went with row 7.1 (decision 0288's amendment of 2026-12-10): each daemon signs with
    // its own device key, `strategy.builder.devices.*` and `strategy.builder.device_key.missing`.
    (
        "strategy.builder.key.missing",
        "no strategy-builder key: {store} holds no `{BUILDER_KEY_NAME}` row. Set it once on this machine with `vike-trader secrets set {BUILDER_KEY_NAME}` (the value on stdin, or add `--from-env VAR` to take it from a variable you export for that one command; never on the command line). The key lives in the settings database only: there is no key file and no environment variable for it.",
        "vike-strategy-builder",
    ),
    (
        "strategy.builder.key.unreadable",
        "the strategy-builder key could not be read — the credential store is there but would not open ({why}). That is a fault to fix, not an absent key; once the store opens, `{BUILDER_KEY_NAME}` is read from it.",
        "vike-strategy-builder",
    ),
    // `vike-trader backtest params --strategy` reads the file from the backtesthub's folder (`ReadStrategyFile`), whose
    // refusal is the daemon's own sentence (2026-12-10): no project and no local read are asked any more.
    (
        "cli.backtest.strategy.no_project",
        "--strategy names a file of the project's strategies/ folder, and there is no project above the working \
         directory",
        "vike-trader",
    ),
    ("cli.backtest.strategy.unreadable", "cannot read {path}: {io_error}", "vike-trader"),
    // The Studio's own run pipeline went with its three verbs (the research-cloud plan's row 5.4, 2026-12-10): the
    // slice's profile writer (its two refusals of an older Studio's cost fields) and the spec's artifact arm.
    (
        "profile.engine.studio_fee_no_longer_read",
        "a Studio run's commission is no longer read: {COMMISSION_NOW}",
        "vike-backtest",
    ),
    (
        "profile.engine.studio_slippage_no_longer_read",
        "a Studio run's slippage is no longer read: {SLIPPAGE_NOW}",
        "vike-backtest",
    ),
    (
        "profile.strategy.artifact_no_longer_run",
        "strategy `{name}`: a built artifact is no longer run by its name and sha. Run the strategy FILE it was \
         built from (`[strategy] file = \"<folder>/{name}.rs\"`): a `.rs` file runs in a sandboxed child, and no hub \
         loads an artifact",
        "vike-backtest",
    ),
    // `vike-trader backtest run --local` hands the engine its request on stdin, stages no profile file, and runs a
    // walk-forward and a permutation test through the backtesthub's own handler (the cloud plan's (щ), 2026-12-10).
    (
        "cli.backtest.local.no_permutation",
        "--local cannot run a permutation test: this profile declares a [permutation] table, and the standalone \
         engine has no permutation arm, so there is nothing local to spawn.\nDrop --local to run it on the \
         backtesthub, or drop the [permutation] table to backtest this profile here.",
        "vike-trader",
    ),
    (
        "cli.backtest.local.no_project_to_stage",
        "--local runs the engine on this machine from a profile FILE, and there is no project above the working \
         directory to stage one in.\n{staging_reason}\nRun inside your project (or set $VIKE_SETTINGS_DIR), pass an \
         already-merged profile to --profile, or write one first with --write-profile <path>",
        "vike-trader",
    ),
    (
        "cli.backtest.local.no_walkforward",
        "--local cannot run a walk-forward: this profile declares a [walkforward] table, and the standalone engine \
         has ONE profile path — it branches on the [paramscan] grid and nothing else, so neither walk-forward driver \
         is reachable from any binary and there is nothing local to spawn.\nDrop --local to run it on the \
         backtesthub, or drop the [walkforward] table to backtest this profile here.",
        "vike-trader",
    ),
    // Every hub's loop answers an undecodable request as `hub.request.undecodable` (decision 0288's amendment of
    // 2026-12-10).
    (
        "tradehub.session.undecodable_request",
        "unrecognized/undecodable request: {why}",
        "vike-tradehub",
    ),
    // A canceled record carries no words (SPEC_NO_TEXT §5, 4c step 2), so the close tracker has none to put in the
    // error: a removed close leg is `fxcm.close.leg_removed` alone.
    (
        "fxcm.close.leg_removed_said",
        "fxcm: the venue removed the close of {owed} units (order {oid}) without filling it ({said}): nothing of it \
         closed",
        "vike-fxcm",
    ),
    // Decision 0325 (2026-12-15): `engine.leverage` merged into `[risk] max_leverage`, so its two refusals left.
    (
        "profile.engine.leverage.not_positive",
        "engine.leverage must be > 0, got {l} — omit the key for unlevered",
        "vike-backtest",
    ),
    (
        "profile.engine.leverage.with_risk",
        "engine.leverage and [risk] are two different margin sources for the same gate — set exactly one. With \
         clamp_to_leverage off (the default) there are three configurations and [risk] wins all of them: \
         OrderBrokerSimulator::build_risk_gate's (Some(l), _) arm takes risk_limits unconditionally, so a [risk] \
         that sets max_leverage answers with ITS number, a [risk] that does not sets no margin requirement at all, \
         and either way engine.leverage's 1/L initial_margin_requirement is silently discarded. (With \
         clamp_to_leverage on, neither reaches a gate — that combination is refused separately.) Set \
         risk.max_leverage instead, or remove [risk] to use engine.leverage's 1/L margin mapping",
        "vike-backtest",
    ),
    // `vike-trader backtest path` was removed (2026-12-15): it was the one reading verb that dialed no backtesthub, so
    // its `--addr` refusal left with it.
    (
        "cli.backtest.only_on_strategies",
        "{flag} does not apply to `backtest {sub}` — that flag names the backtesthub, and `{sub}` dials none: it \
         answers on this machine",
        "vike-trader",
    ),
    // A research-cloud tariff counts CPU units (decision 0330, 2026-12-15): a count of 0 of any figure is
    // `config.tariff_limits.zero` now, which names the figure.
    (
        "config.tariff_limits.no_runs",
        "credits `{name}` 0 runs, which refuses every run: leave the tariff out instead",
        "vike-config",
    ),
    // The trading-names step 2 (2026-12-17): a cost param is a table of one kind (`commission = { percent = 0.05 }`),
    // so the unit keys and their refusals left `vike_fills::refusals::RefusalFillsCost`; the retired spellings are
    // `profile.strategy.params.commission_retired` and `slippage_retired` now.
    (
        "profile.strategy.params.not_a_word",
        "strategy.params.{key} must be a word, got {got}",
        "vike-fills",
    ),
    (
        "profile.strategy.params.commission_unit_unknown",
        "strategy.params.commission_unit = {w:?} is not a unit: percent (of the fill's value, 0.05 is 0.05%), \
         per_contract, per_order or probability_scaled",
        "vike-fills",
    ),
    (
        "profile.strategy.params.commission_unit_without_commission",
        "strategy.params.commission_unit is set without strategy.params.commission, and the strategy states its \
         commission as {own}: the unit alone would read that amount in another unit. Set strategy.params.commission \
         beside strategy.params.commission_unit",
        "vike-fills",
    ),
    (
        "profile.strategy.params.commission_stated_without_unit",
        "strategy.params.commission is set, and the strategy states a commission no unit names ({s:?}): name \
         strategy.params.commission_unit (percent, per_contract, per_order or probability_scaled) beside it",
        "vike-fills",
    ),
    (
        "profile.strategy.params.slippage_unit_unknown",
        "strategy.params.slippage_unit = {w:?} is not a unit: percent (of the price, 0.05 is 0.05%) or ticks (of \
         strategy.params.slippage_tick, the price of one tick)",
        "vike-fills",
    ),
    (
        "profile.strategy.params.slippage_stated_without_unit",
        "strategy.params.slippage is set, and the strategy states the {model} slippage model, which no unit names: \
         name strategy.params.slippage_unit (percent or ticks) beside it",
        "vike-fills",
    ),
    (
        "profile.strategy.params.slippage_unit_without_slippage",
        "strategy.params.slippage_unit is set without strategy.params.slippage, and the strategy states its slippage \
         as {own}: the unit alone would read that amount in another unit. Set strategy.params.slippage beside \
         strategy.params.slippage_unit",
        "vike-fills",
    ),
    (
        "profile.strategy.params.slippage_ticks_without_tick",
        "strategy.params.slippage_unit = \"ticks\" needs strategy.params.slippage_tick, the price of one tick (0.25)",
        "vike-fills",
    ),
    (
        "profile.strategy.params.slippage_tick_zero",
        "strategy.params.slippage_tick must be the price of one tick, above zero, got 0",
        "vike-fills",
    ),
    // fxcm's and dukascopy's price lanes moved onto the one market-data engine (decision 0333, 2026-12-20): the engine
    // owns which stream is current and how many a lane holds, and its own threads, so the lanes' refusals of a replaced
    // stream, of a full lane and of a poller that would not start left with them.
    (
        "dukascopy.price_lane.not_current",
        "dukascopy: this price stream was replaced by a newer one that still holds the lane (or ended after a fault in \
         its consumer, see the log), so it prices nothing",
        "vike-dukascopy",
    ),
    (
        "fxcm.price.not_current",
        "fxcm: this price stream was replaced by a newer one that still holds the desk (or ended after a fault in its \
         consumer, see the log), so it prices nothing",
        "vike-fxcm",
    ),
    (
        "fxcm.price.at_cap",
        "fxcm: the price lane already prices {cap} pairs (the most it reads at once); `{symbol}` is not priced until \
         one is let go",
        "vike-fxcm",
    ),
    (
        "fxcm.price.poller_not_started",
        "fxcm: the price poller could not start ({error})",
        "vike-fxcm",
    ),
    // oanda's market data moved onto the one market-data engine (decision 0333, 2026-12-20): the engine is built only
    // with an account's config, and its connection threads are its own, so a feed with no config and a refused
    // subscription thread left with the per-subscription feed.
    (
        "oanda.feed.no_config",
        "oanda {label}: no credentials configured (absent credentials ARE the live gate) — build the feed with \
         Feeds::with_config(load_oanda_config_from(…))",
        "vike-oanda",
    ),
    ("oanda.feed.thread_refused", "oanda {subject}: {why}", "vike-oanda"),
    // The simulator's four bar-lane gates had ONE id (the owner's yes of 2026-12-21 typed the four causes): the open
    // cap, the long cap, the short cap and the shared-cash pre-check are `backtest.order.gate_open_cap`, `_long_cap`,
    // `_short_cap` and `_cash` now. A run saved with the old id reads back as its kind's words (`OrderDrop`'s reader).
    ("backtest.order.gate_by_kind", "{kind}", "vike-model"),
    // oanda's exec read its own instrument list for an order's grid; it signs on the gatewayhub's lent grid alone now
    // (decision 0337, 2026-12-22), and a symbol lent none is refused `oanda.order.grid`, carrying the shared reason.
    (
        "oanda.order.grid_unlisted",
        "oanda: {instrument} is not in the account's instrument list, so its price grid is unknown; the order is \
         refused rather than written on a guessed grid",
        "vike-oanda",
    ),
    (
        "oanda.order.grid_unread",
        "oanda: {instrument} has no known price grid, because the account's instrument list could not be read \
         ({why}); the order is refused rather than written on a guessed grid",
        "vike-oanda",
    ),
    // ibkr's exec held an order's price to the market rules its facts noted in a table of its own; the rule rides the
    // datahub's row now and the core's gate judges it (`execution.risk.price_off_band`, 2026-12-22).
    (
        "ibkr.order.price_off_grid",
        "ibkr: the price {price} of the order on {symbol} is off the venue's price grid: IB's market rule steps \
         by {steps} at that price, and {price} is not a multiple of it, so the order would be refused by the \
         venue (a price that left the band the node's grid tick was read for: the facts were read at a price of \
         {facts_price}). Correct the price to a multiple of {coarsest}",
        "vike-ibkr",
    ),
    (
        "ibkr.order.price_off_grid_unpriced",
        "ibkr: the price {price} of the order on {symbol} is off the venue's price grid: IB's market rule steps \
         by {steps} at that price, and {price} is not a multiple of it, so the order would be refused by the \
         venue (a price that left the band the node's grid tick was read for with no price known). Correct the \
         price to a multiple of {coarsest}",
        "vike-ibkr",
    ),
    // Each paper account runs an engine of its own (decision 0338's known gap, amended 2026-12-24), so the paper node's
    // two start refusals that its one book per venue justified left `RefusalTradehubMountProfile`.
    (
        "tradehub.profile.mount.paper_cash_beside_margin_book",
        "vike-tradehub: setup needed: the profile mounts strategies on {cash}, a CASH account (its \
         `account.margin_mode` is `Cash`), and on {margin}, a margin account of the same venue; the paper \
         simulator keeps one book per venue, so {margin} would be booked `Cash` too. State both accounts alike \
         (`vike-trader account set-margin-mode --id <N> --margin-mode Cash`, or `Cross`), or drop the mounts on \
         one of them",
        "vike-tradehub",
    ),
    (
        "tradehub.profile.mount.paper_default_beside_paper_book",
        "vike-tradehub: setup needed: the profile mounts a strategy on {key}'s DEFAULT account, which does NOT \
         RUN on this paper node, beside a mount whose paper book on {key} runs; the paper simulator keeps one \
         book per venue, so the waiting mount would trade it. Give the default account a `paper` row \
         (`vike-trader account add --venue {key} --tier paper --no-label`), arm the live switch (`vike-trader \
         config set flags.tradehub_live true`), or drop one of the mounts",
        "vike-tradehub",
    ),
    // The PC's half of the research cloud's door was renamed `vike-relay` -> `vike-cloud-tunnel` (the owner, 2026-12-26),
    // its whole family with it: these five are `connect.cloud.tunnel_*` and `cli.cloud.tunnel_not_run` now.
    (
        "connect.cloud.relay_missing",
        "vike-relay is not beside this program ({path}): every release ships it with vike-trader, in the same folder. \
         This install is incomplete: put the same release's vike-relay there (or install that release again). \
         Nothing was done.",
        "vike-client",
    ),
    (
        "connect.cloud.relay_port_taken",
        "local port {port} already answers, so the relay cannot listen there: `vike-trader backend disconnect` \
         closes a tunnel this box raised; otherwise a datahub or backtesthub of this computer holds it. Nothing \
         was started.",
        "vike-client",
    ),
    (
        "connect.cloud.relay_record",
        "could not write the relay's record {path} ({why}): the relay runs only while it is there. Nothing was \
         started.",
        "vike-client",
    ),
    (
        "connect.cloud.relay_not_up",
        "vike-relay did not carry this computer's hub ports to {door} ({why}). Nothing was left running.",
        "vike-client",
    ),
    ("cli.cloud.relay_not_run", "could not run {path}: {why}", "vike-trader"),
    // An emulated order's law refused or ended it in words a backtest dropped it with under this one id; its refusals
    // and stops are typed now (TYP-1 part 2, 2026-12-26): a drop carries `execution.emulated.refusal.*` or the law's
    // stop id. A run saved with the old id reads back as the law's words (`OrderDrop`'s reader).
    ("backtest.order.emulation_law", "{why}", "vike-model"),
    // The cloud tunnel runs inside vike-trader and vike-desktop (decision 0320's amendment, the owner, 2026-12-27): no
    // separate program can be missing, and the desktop's Server line takes a web address now.
    (
        "connect.cloud.not_yet",
        "a server's web address is not taken here: run `vike-trader connect https://…` on this computer, which \
         registers it through the browser and starts the cloud tunnel (the desktop then dials what it records); \
         here give the address line the server printed (`vikectl status`: user@host:/folder), or a bare ssh host \
         for the device key this box already holds. Nothing was done.",
        "vike-client",
    ),
    (
        "connect.cloud.tunnel_missing",
        "vike-cloud-tunnel is not beside this program ({path}): every release ships it with vike-trader, in the \
         same folder. This install is incomplete: put the same release's vike-cloud-tunnel there (or install that \
         release again). Nothing was done.",
        "vike-client",
    ),
    // The cloud tunnel listens on ONE port, a free one when its own is taken (decision 0342, step 3): a taken port
    // refuses nothing.
    (
        "connect.cloud.tunnel_port_taken",
        "local port {port} already answers, so the cloud tunnel cannot listen there: `vike-trader backend \
         disconnect` closes a tunnel this box raised; otherwise a datahub or backtesthub of this computer holds \
         it. Nothing was started.",
        "vike-client",
    ),
    // A strategy file's entry is `events` whichever form it takes (the owner's word of 2026-12-27), so a file can no
    // longer export two: the builder refuses an old name with `strategy.build.old_entry_name` instead.
    (
        "strategy.build.two_entries",
        "this file exports both `pub fn build` and `pub fn rule`: a strategy file exports one entry — `build` \
         for a strategy, `rule` for the order language",
        "vike-strategy-builder",
    ),
];
