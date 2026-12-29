//! Halt-admit reporting, the PAPER TIER's engine, and the report for an account that does not run.
//!
//! An account runs at the tier its active row states or not at all (decision 0156): a `paper` row
//! gets [`paper_engine`] — the paper simulator, built without reading a credential — and every
//! account that does not run gets NO engine, only [`report_not_running`]'s line naming why. No
//! venue that cannot go live degrades to a paper client any more; the name of this file is older
//! than that rule.

use vike_model::accounts::account_keys::{AccountLabel, AccountRef};

use crate::paper_terms::with_slippage;
use crate::{
    AdapterPolicy, EngineAndReconcile, account_max_exposure, arm_universal_defaults,
    merge_operator_budget, resolve_commission_schedule, symbol_grid,
};

/// **Whether any `account` row of `(venue, label)` holds a credential** — the question
/// [`report_table_decision`] asks. A credential belongs to its account row (decision 0156 item
/// 6), so the answer is the rows' own credentials, whatever their tier and whether or not active.
///
/// Two witnesses, either suffices: the directory's credential BOOK (a process that holds values: the
/// gatewayhub, a test's planted fixture) and the key NAMES the account owns
/// (`AccountDirectory::keys`, which names no value). The second is the tradehub's: it holds no venue
/// credential value (decision 0146's second reopener), so its book is empty by design and the
/// level of the `ARMING:` line would otherwise read `debug` for an account that does hold keys.
/// One live `credential` row per `(account, field)`: a name is a field, so the two agree wherever
/// both are read.
fn holds_credentials(policy: Option<&AdapterPolicy>, venue: &str, label: &AccountLabel) -> bool {
    let directory = crate::arming::directory_of(policy);
    let (Some(Ok(accounts)), Some(Ok(book))) = (directory.rows(), directory.credentials()) else {
        return false;
    };
    let keys = directory.keys().and_then(Result::ok).flatten();
    accounts.known().is_some_and(|rows| {
        rows.iter().any(|r| {
            r.venue == venue
                && r.label.as_deref() == label.text()
                && (book.account(r.id).is_some_and(|fields| !fields.is_empty())
                    || keys.is_some_and(|k| k.get(&r.id).is_some_and(|k| !k.names.is_empty())))
        })
    })
}

/// Resolve the halt-admit mode in force at `venue`, and SAY SO when the venue cannot honour it.
///
/// ⚠ **The report is the feature.** An operator who set `policy.halt_admit verify` believes the
/// kill switch verifies positions; on every roster venue but cTrader no position book exists at
/// that boundary, and a SILENT degrade would leave that belief standing until an incident. So the
/// line lands at START, with venue and reason — as `vike_boot::halt::halt_path_arming_error`
/// reports an unarmable sentinel at start, not at the first order.
///
/// ⚠ **Only this half is answerable up front**: "no position book in this adapter" is a fact about
/// CODE. Whether `verify` ARMED is a fact about the START — [`crate::make_engine_for_account`]
/// calls this before credentials and cTrader's handshake, either of which can leave the account
/// not running — and is [`report_halt_admit_armed`]'s job.
///
/// Silent under the DEFAULT (`HaltAdmit::Admit` degrades nowhere): a box with no
/// `policy.halt_admit` row gains no log line — byte-identical in the trace file too.
pub(crate) fn report_halt_admit(
    venue: &str,
    policy: Option<&AdapterPolicy>,
) -> vike_model::HaltAdmit {
    let requested = policy.map(|p| p.halt_admit).unwrap_or_default();
    let (effective, degraded) = vike_model::effective_halt_admit(
        requested,
        // A word that names no venue reads the fallback row (`user`'s: no position book is claimed for it).
        vike_venues::venue_halt_verify::halt_verify_support(
            vike_model::Venue::from_word(venue).unwrap_or(vike_model::Venue::User),
        ),
    );
    if let Some(why) = degraded {
        tracing::warn!(
            venue,
            requested = %requested.as_str(),
            effective = %effective.as_str(),
            reason = %why,
            "`policy.halt_admit` is `verify`, but this venue cannot honour it → DEGRADING \
             to admit (the HALT sentinel still stops opening orders here; it just cannot check a \
             reduce_only claim against a position). See docs/ops/kill-switches.md"
        );
    }
    effective
}

/// Say whether `verify` actually ARMED, from the one place that knows: after the venue client came
/// up (`assemble_engine`, under [`crate::make_engine_for_account`]).
///
/// ⚠ **Announcing it from [`report_halt_admit`] was a claim the start could not keep**: that runs
/// at the TOP of [`crate::make_engine_for_account`], before credentials and cTrader's synchronous
/// `connect_and_auth_execution`, either of which can leave the account NOT RUNNING (decision 0156: no
/// paper client in its place) — so an operator would be told `verify` was armed on an account that
/// runs nothing.
///
/// Called only for a venue client that came up, so it asks `vike_model::halt_admit_arming` the
/// LIVE question; an account that does not run says why through [`report_not_running`] instead, and
/// `HaltAdmit::Admit` logs nothing on any path. The DECISION is `vike_model::halt_admit_arming`,
/// pure and exhaustively tested; this is only its `tracing` shell.
pub(crate) fn report_halt_admit_armed(venue: &str, effective: vike_model::HaltAdmit) {
    match vike_model::halt_admit_arming(effective, true) {
        vike_model::ArmingHaltAdmit::Silent => {}
        vike_model::ArmingHaltAdmit::Armed => tracing::info!(
            venue,
            "halt_admit=verify is ARMED on this venue: under an engaged HALT a reduce_only submit \
             is checked against the venue's own position book, and refused only when that book \
             PROVES it opens risk (an unknown book still admits — a halt must never trap you)"
        ),
        vike_model::ArmingHaltAdmit::NotRunning => tracing::warn!(
            venue,
            "`policy.halt_admit` is `verify` and this venue's adapter CAN honour it, but \
             the account does not run (no credentials, or the exec handshake failed) — no client \
             holds a position book for it, so nothing is verified this session. See \
             docs/ops/kill-switches.md"
        ),
    }
}

/// The paper exchange behind the paper engine this crate builds for a `paper` account
/// ([`paper_engine`]) — built ONCE here so it is armed ONCE here.
///
/// ⚠ **The arming is why this exists.** A paper book is still a START: what a `paper` account runs,
/// what `vike-tradehub`'s paper variant runs, and so where an operator REHEARSES
/// `touch <project>/settings/state/HALT` — which did nothing on a paper start before this.
/// `crates/vike-paper/src/client.rs`'s `with_halt_path` says why the sentinel is a parameter and why a
/// BACKTEST must never get one. The path is `crates/vike-boot/src/halt.rs`'s
/// `halt_path_from_env`, the once-per-process resolution every adapter on the shared `ExecutionClientActor`
/// uses, so a mixed live/paper node has exactly ONE sentinel to `touch`.
///
/// `slippage` is the flat fraction of price the book is built with: [`paper_book_for`] passes `0`, and the slippage its
/// strategies state then prices it (`crate::paper_terms::with_slippage`, decision 0327). `commission_schedule` is what its
/// fills are charged ([`paper_commission_of`]: the strategies' commission, else the venue's table by the symbol's kept
/// row, else none).
pub(crate) fn paper_client(
    venue: vike_model::Venue,
    symbol: &str,
    slippage: f64,
    commission_schedule: vike_model::CommissionSchedule,
) -> vike_paper::ExecutionClientPaper {
    vike_paper::ExecutionClientPaper::with_commission_schedule(
        venue,
        symbol,
        slippage,
        commission_schedule,
    )
    .with_halt_path(vike_boot::halt::halt_path_from_env())
}

/// **The commission a paper book of `symbol` on `account` at `venue` charges** (the owner's law of 2026-12-25,
/// `crate::engine`'s `kept_commission_schedule`): what the account's strategies state (`terms`), else the venue's
/// commission table by the symbol's KEPT row, else none, a missing row said here, once
/// (`crate::engine`'s `warn_commission_row_missing`).
/// How often: once a book, at its build.
fn paper_commission_of(
    venue: vike_model::Venue,
    symbol: &str,
    account: &AccountLabel,
    terms: Option<&crate::PaperBookTerms>,
) -> vike_model::CommissionSchedule {
    let costs = terms.and_then(|t| t.costs.get(&AccountRef { venue, label: *account }));
    let (schedule, row_missing) =
        crate::engine::kept_commission_schedule(venue.word(), symbol, costs);
    if row_missing {
        let paper = vike_model::AccountTier::Paper;
        crate::engine::warn_commission_row_missing(venue.word(), symbol, paper);
    }
    schedule.unwrap_or(vike_model::CommissionSchedule::Free)
}

/// The paper book of `symbol` on `account`'s engine at `venue` (decision 0327, `crate::paper_terms`): charged
/// `commission` ([`paper_commission_of`], read once by its caller); priced by the slippage the account's strategies
/// state, else none; and given the run part's `[exchange]` keys the paper book honours. No terms (no policy) is no
/// slippage and no cap. A function of its own so the terms-to-book leg is a test on the CONCRETE client (the engine
/// owns it as a trait object, which a test cannot ask for its slippage).
fn paper_book_for(
    venue: vike_model::Venue,
    symbol: &str,
    account: &AccountLabel,
    terms: Option<&crate::PaperBookTerms>,
    commission: vike_model::CommissionSchedule,
) -> vike_paper::ExecutionClientPaper {
    let key = AccountRef { venue, label: *account };
    let costs = terms.and_then(|t| t.costs.get(&key));
    let book = with_slippage(paper_client(venue, symbol, 0.0, commission), costs);
    match terms {
        Some(terms) => {
            vike_paper::exchange_terms(book, &terms.exchange, terms.quotes_maker.contains(&key))
        }
        None => book,
    }
}

/// **The contract values a PAPER engine books `symbols` on `venue` with**: each one's by its name
/// (`vike_paper::paper_contract_value`, the answer the paper book's commissions read too), since a paper start
/// reads no instrument row. Deribit's `BTC-PERPETUAL` is `Inverse(1.0)`, the value its live mount books by,
/// where every paper engine used to read it linear. Sparse like every grid (`contract_value_grid`): `None`
/// while every symbol is linear 1.0, so a linear paper engine is the engine it always was. A symbol the
/// book refuses (a unit only its row states) is left out; it never fills.
pub(crate) fn paper_contract_value_grid<'a>(
    venue: vike_model::Venue,
    symbols: impl IntoIterator<Item = &'a str>,
) -> Option<indexmap::IndexMap<String, vike_model::ContractValue>> {
    let grid: indexmap::IndexMap<_, _> = symbols
        .into_iter()
        .filter_map(|s| {
            let value =
                vike_paper::paper_contract_value(venue, vike_marketdata::Symbol::new(s)).ok()?;
            (!value.is_default()).then(|| (s.to_string(), value))
        })
        .collect();
    (!grid.is_empty()).then_some(grid)
}

/// **The quote currency a `paper` account's MOUNT is booked through** (decision 0243 item 5), or `None`: the paper
/// account it always was. `Some` only when the account's row states its money is `USD` (the `account_currency`
/// fact, `vike_secrets::AccountFact::AccountCurrency`, of its ACTIVE `paper` row with the lowest id: the row the
/// mount picks, `vike_secrets::AccountRows::stated_symbol`) AND `symbol` is the dollar's own-mark pair
/// (`vike_paper::own_mark_quote`: `USDJPY`, never a cross, an epic or an unknown quote). A row that states any
/// other currency is said once at `error` and is not honoured: a paper account converts from `USD` alone.
/// How often: once per paper start.
fn own_mark_mount(
    policy: Option<&AdapterPolicy>,
    venue: vike_model::Venue,
    symbol: &str,
    account: &AccountLabel,
) -> Option<vike_model::Asset> {
    let directory = crate::arming::directory_of(policy);
    let Some(Ok(accounts)) = directory.rows() else { return None };
    let stated = accounts
        .known()?
        .iter()
        .filter(|a| {
            a.active
                && a.venue == venue.word()
                && a.label.as_deref() == account.text()
                && a.tier == vike_model::AccountTier::Paper
        })
        .min_by_key(|a| a.id)?
        .fact(vike_secrets::AccountFact::AccountCurrency)?;
    if vike_model::currency_asset(stated) != Some(vike_model::Asset::USD) {
        tracing::error!(
            venue = venue.word(),
            account = %account,
            "{venue}: this paper account's row states `account_currency = {stated}`, and a paper account converts              from USD alone (decision 0243): the fact is NOT honoured and the account is the paper account it is              without it. State USD (`vike-trader account set-fact --id <N> account_currency USD`) or clear it              (`... account_currency none`)"
        );
        return None;
    }
    vike_paper::own_mark_quote(venue, vike_marketdata::Symbol::new(symbol), vike_model::Asset::USD)
}

/// **The whole engine a `paper` account gets** — the paper simulator, assembled WITHOUT reading a
/// credential, fetching an instrument grid or opening a socket. The one paper engine the start
/// builds: an account at `demo`/`live` that does not arm gets NONE (decision 0156). Its
/// `vike_execution::Engine::tier` is `Paper`, TOLD (`set_tier`) and not left at `new`'s seed:
/// the journal's snapshot then says `paper`, which is what lets a boot restore refuse a paper book
/// the account's `demo` successor would otherwise adopt.
///
/// A separate assembly, not a fall-through: a paper-tier account reaching
/// [`make_engine_for_account`]'s
/// match would already have resolved credentials — the exposure being closed. Each step is the
/// shared tail's call in the same (load-bearing) order, with a paper arm's values: no leg grids, no
/// venue-fetched limits, no reconcile handle, each symbol's contract value read off its name
/// ([`paper_contract_value_grid`]), `MarginMode::Cross` except a spot pair, `Cash` as live
/// (`crate::arming`'s `admit_spot_cash`), and every symbol of a CASH account `Cash` (decision 0338).
///
/// ⚠ **Takes `account` for the SAME reason the live twin does — a real defect until 2026-09-27.**
/// A paper account got a MORE PERMISSIVE risk engine than its live twin: only the BOX-WIDE
/// `account_positions_value_max` was folded, never the per-account figure (now the account rows'
/// `max_exposure`, `crate::arming`'s `account_max_exposure`). The guard test missed it: neither
/// `AdapterPolicy` it builds set an account figure.
///
/// **An account whose row states its money is `USD`, mounted on the dollar's own-mark pair (`USDJPY`), is booked in
/// dollars through that pair's own price** (decision 0243 item 5, [`own_mark_mount`]): the engine is told `USD`
/// (`Engine::set_account_currency`), its mount is DECLARED quoted in the pair's quote with no rate
/// (`Engine::declare_mount_quote_currency`: an opening order is denied `quote-rate-stale` until the node's first
/// rate lands, a covered reduce passes) and the mount's book is told the account's currency
/// (`vike_paper::ExecutionClientPaper::with_account_currency`: it takes the pair and states each fill's commission
/// in the quote; a MONEY AMOUNT the account's strategies state, `per_order` or `per_contract`, is the account's
/// money, `vike_model::Commission::is_in_account_currency`, so the book is told
/// `with_commission_in_account_currency` and states `USD`, which the engine books as stated with no rate; a
/// venue table row that names the dollar for its money amount, where the strategies state no commission, goes
/// through the same door and is written in the quote at each rate the engine states, so ibkr's FX minimum books as
/// two dollars). The two calls the live assembly makes (`crate::engine`'s `assemble_engine`); the node keeps the
/// mount rated ([`crate::HotAccounts::with_foreign_mount_notice`]). No such row, or any other mount: the engine
/// below, byte for byte.
pub(crate) fn paper_engine(
    venue: vike_model::Venue,
    symbol: &str,
    account: &AccountLabel,
    declared_legs: &[String],
    risk_profile: Option<&vike_model::ProfileRisk>,
    policy: Option<&crate::AdapterPolicy>,
) -> EngineAndReconcile {
    let own_mark = own_mark_mount(policy, venue, symbol, account);
    paper_engine_on(venue, symbol, account, declared_legs, risk_profile, policy, own_mark)
}

/// [`paper_engine`]'s body; `own_mark` is the quote currency its mount is booked through ([`own_mark_mount`]),
/// `None` for the paper account with no conversion.
fn paper_engine_on(
    venue: vike_model::Venue,
    symbol: &str,
    account: &AccountLabel,
    declared_legs: &[String],
    risk_profile: Option<&vike_model::ProfileRisk>,
    policy: Option<&crate::AdapterPolicy>,
    own_mark: Option<vike_model::Asset>,
) -> EngineAndReconcile {
    // The engine and its books take the venue; the tables and the lines below still take its word.
    let (id, venue) = (venue, venue.word());
    // The account's costs, its strategies' (decision 0327): the commission they state is every book's commission and the
    // engine's, else each book's venue table by its kept row, else none (`paper_commission_of`).
    let terms = policy.map(|p| &p.paper);
    let static_default = paper_commission_of(id, symbol, account, terms);
    // A paper book is one dollar ledger with no rate source and no instrument row: it REFUSES every
    // order on a symbol whose name says another fiat quote (`vike_paper::foreign_quote_refusal`,
    // decision 0183) and on a contract whose unit only its row states (a coin-margined face, a deribit
    // coin option, an ibkr future, an fxcm CFD, an ig epic: `vike_paper::paper_contract_value`), and on an
    // option its schedule charges on an underlying it has no price for (`vike_paper::unpriced_option_refusal`:
    // this book is built with no underlying source). Say so once at START, for the engine symbol and each
    // declared leg, so the operator does not learn it from a rejected order. Nothing is changed here:
    // the refusal is the book's, on the order path. EXCEPT a unit the node states over the venue's demo
    // login (an ig epic, `vike_venues::venue_paper_unit::unit_stated_over_demo_login`): nothing can have stated it before the
    // engine exists, so it is no refusal yet (the CI box, 2026-11-19: this said `no price: no demo login for ig`
    // at `error` on every boot, the demo login up a millisecond before); the node says it when no demo
    // login runs (`TradeLeaseRegistry::state_paper_units`). AND EXCEPT the mount of an account that states its
    // money, an own-mark pair (`own_mark`): its book takes it, and the one `info` line below says how it is booked.
    let stated = vike_venues::venue_paper_unit::unit_stated_over_demo_login(id);
    let names = || std::iter::once(symbol).chain(declared_legs.iter().map(String::as_str));
    for name in names() {
        let taken = own_mark.is_some() && name == symbol;
        let symbol = vike_marketdata::Symbol::new(name);
        let unit = vike_paper::paper_contract_value(id, symbol).err();
        if let Some(why) = vike_paper::foreign_quote_refusal(id, symbol)
            .filter(|_| !taken)
            .or_else(|| unit.clone().filter(|_| !stated))
            .or_else(|| vike_paper::unpriced_option_refusal(id, symbol, Some(static_default)))
        {
            tracing::error!(venue, symbol = name, "{why}");
        } else if unit.is_some() {
            tracing::info!(
                venue,
                symbol = name,
                "{venue}: this paper book refuses `{name}` until the node states its unit, \
                 read over a running {venue} demo login"
            );
        }
    }
    let mut limits = vike_model::RiskLimits::new();
    // No per-leg grid, like every paper arm: a declared leg is judged on the engine symbol's
    // grid, and says so. `NoGrid`: these limits carry no venue grid, so the source is never read.
    symbol_grid::warn_ungridded_legs(
        venue,
        vike_model::GridSource::NoGrid,
        symbol,
        declared_legs,
        &limits.symbol_rows,
        &limits,
    );
    // The PAPER tier's grid source (decision 0156 item 7): no grid was fetched, so a profile's
    // instrument fields are this engine's grid, the same answer the paper daemon's
    // `vike_config::ProfileRun::apply_risk` gives a `paper` account.
    limits = merge_operator_budget(venue, limits, risk_profile, vike_model::AccountTier::Paper);
    limits = arm_universal_defaults(limits);
    limits.initial_margin_requirement = limits.initial_margin_requirement.or(Some(1.0));
    // The ACCOUNT-aggregate ceiling: **a paper start must not be the PERMISSIVE side of the start
    // it rehearses** — a gate admitting what the live arm refuses teaches an operator an unsafe
    // configuration is safe (`vike_simulator::OrderBrokerSimulator::gate_order` states the rule for the backtest,
    // which was measured to be the permissive side once already). `None` is off and costs nothing.
    //
    // ⚠ From `policy`, not `risk_profile`, hence the parameter
    // (`vike_config::Policy::account_positions_value_max` argues why the number lives in the policy).
    // ⚠ `narrow_account_exposure`, not an assignment (as at `crate::make_engine_for_account`): the
    // fold is a `min`, so no later writer of the field can RAISE this ceiling.
    limits.narrow_account_exposure(policy.and_then(|p| p.account_positions_value_max));
    // …AND THE SAME CEILING FOR THIS ONE ACCOUNT (missing until 2026-09-27; the fn doc). Two folds,
    // as the live twin: `min(box, account)`, either side absent falling through.
    limits.narrow_account_exposure(account_max_exposure(policy, venue, account));
    // The SIZING-EQUITY ceiling, same reason: a rehearsal sizing against a bigger equity than the
    // live arm gives position sizes the operator will not get. `None` is off.
    limits.narrow_sizing_equity(policy.and_then(|p| p.sizing_equity_max));
    // ⚠ `require_live_risk_budget` is NOT called, and must not be: the refusal is scoped to a start
    // intended LIVE, and refusing an account its paper tier just disarmed is the false refusal
    // oanda's
    // `resolve` and fxcm's (`VenueAdapterFxcm` in `crates/bridges/fxcm/src/adapter.rs`) exist to avoid.
    let commission_schedule = resolve_commission_schedule(venue, None, static_default);
    tracing::info!(venue, ?commission_schedule, "effective commission schedule");
    // A declared leg (one broker plan, step 12) is admitted below, so it gets a paper book of its own, at
    // its own commission lane: one single-symbol book would fill the leg's orders on the engine symbol's bars,
    // fill its own resting orders on the leg's, and stamp its own symbol on every fill. No leg: the one
    // book this engine always had.
    let legs = crate::engine::admitted_legs(symbol, declared_legs);
    // A CASH account (decision 0338) books every symbol `Cash`, as its live twin does; any other keeps `Cross`
    // except a spot pair (below).
    let cash_account = crate::arming::is_cash_account(policy, venue, account);
    let mode =
        if cash_account { vike_model::MarginMode::Cash } else { vike_model::MarginMode::Cross };
    // The MOUNT's book, told the account's currency when the mount is its own-mark pair; a leg's book never is.
    // A money amount its strategies state (`per_order`, `per_contract`) is that currency's, so the book is told
    // that too and states it on each fill. So is the money amount of the venue's table row, where its strategies
    // state no commission and the row names the dollar for it (`vike_venues::commission_currency_for_row`: ibkr's FX
    // minimum of 2.00, the owner's word of 2026-12-27): the book is told at the same door, and writes that amount
    // in the quote at each rate the engine states (`vike_execution::ExecutionClient::on_quote_rate`).
    let costs = terms.and_then(|t| t.costs.get(&AccountRef { venue: id, label: *account }));
    let row_in_dollars = own_mark.is_some()
        && vike_fills::costs::commission_schedule_of(costs, None).is_none()
        && vike_catalog::kept_row_of(venue, symbol)
            .as_ref()
            .and_then(vike_venues::commission_currency_for_row)
            .is_some_and(vike_model::Asset::is_dollar);
    let in_account_currency =
        row_in_dollars || costs.is_some_and(|c| c.commission.is_in_account_currency());
    let mount_book = || {
        let book = paper_book_for(id, symbol, account, terms, static_default);
        match own_mark {
            Some(_) if in_account_currency => book
                .with_account_currency(vike_model::Asset::USD)
                .with_commission_in_account_currency(vike_model::Asset::USD),
            Some(_) => book.with_account_currency(vike_model::Asset::USD),
            None => book,
        }
    };
    // Spelled out: with one arm, inference would pin `Box<ExecutionClientPaper>` and hand back a
    // different `Engine<_>` from the one `EngineAndReconcile` names.
    let client: Box<
        dyn vike_execution::ExecutionClient<Sessions = vike_order_sessions::OrderSessions> + Send,
    > = if symbol.is_empty() {
        // An ACCOUNT-WIDE paper account (polymarket's: mounted on no market, every token an admission) opens a book
        // per token as the door admits it, at the token's own commission (the owner, 2026-11-16: the same for ALL),
        // priced and capped as every other paper book (`paper_book_for`).
        let (terms, account) = (terms.cloned(), *account);
        Box::new(vike_paper::ExecutionClientPaperMulti::new().with_book_maker(move |token| {
            let token = token.as_str();
            let commission = paper_commission_of(id, token, &account, terms.as_ref());
            paper_book_for(id, token, &account, terms.as_ref(), commission)
        }))
    } else if legs.is_empty() {
        Box::new(mount_book())
    } else {
        let mut books = vike_paper::ExecutionClientPaperMulti::new();
        books.add_book(mount_book());
        for leg in &legs {
            let commission = paper_commission_of(id, leg, account, terms);
            books.add_book(paper_book_for(id, leg, account, terms, commission));
        }
        Box::new(books)
    };
    let mut engine = vike_execution::Engine::new(
        vike_execution::Account::new(
            1.0,
            id,
            paper_contract_value_grid(id, names()),
            vike_execution::BalanceMode::Delta,
        )
        .with_default_margin_modes(crate::arming::account_margin_mode_grid(
            symbol,
            legs.iter().map(std::ops::Deref::deref),
            mode,
            cash_account,
        )),
        vike_risk::RiskGate::new(limits),
        client,
        id,
        symbol,
    );
    // …and the legs are symbols this engine trades, as the live arm admits them (`assemble_engine`).
    engine.set_extra_symbols(legs);
    engine.commission_schedule = Some(commission_schedule);
    // A spot pair is `Cash`, as its live twin books it (the spot rule): paper never sells coins it did not buy.
    // The engine symbol and every admitted leg.
    let legs = engine.extra_symbols().to_vec();
    for name in std::iter::once(symbol).chain(legs.iter().map(std::ops::Deref::deref)) {
        crate::arming::admit_spot_cash(&mut engine.account, venue, name, mode);
    }
    engine.set_tier(vike_model::AccountTier::Paper);
    // The account's number in its order client ids (decision 0270), off its `paper` row.
    engine.account_code =
        crate::arming::account_code(policy, venue, account, vike_model::AccountTier::Paper);
    // THE OWN-MARK MOUNT (decision 0243 item 5; the fn doc of `paper_engine`): the ledger told `USD`, then the mount
    // declared quoted in its own money with no rate, the live assembly's two calls in its order.
    if let Some(quote) = own_mark {
        let told = engine
            .set_account_currency(vike_model::Asset::USD.word())
            .and_then(|()| engine.declare_mount_quote_currency(quote.word()));
        match told {
            Ok(()) => tracing::info!(
                venue,
                account = %account,
                mounted = symbol,
                mount_money = %quote,
                "{venue}: this paper account's row states its money is USD and its mounted `{symbol}` is quoted                  in {quote}: the mount is booked in USD through its own price, declared here with no rate yet. An                  opening order on it waits for the node's first rate (`quote-rate-stale` until then), a closing                  one never"
            ),
            // ⚠ Fail closed, the live assembly's belt: a book told the currency over an engine that did not
            // declare the mount would book yen as dollars. Neither call has a reachable refusal on an engine
            // just built; the account is rebuilt as the paper account it is without the fact, whose book
            // refuses the mount.
            Err(why) => {
                tracing::error!(
                    venue,
                    account = %account,
                    mounted = symbol,
                    mount_money = %quote,
                    "{venue}: the paper engine refused to book its mounted `{symbol}` through a conversion rate                      ({why}): the account's `account_currency` fact is NOT honoured"
                );
                return paper_engine_on(
                    id,
                    symbol,
                    account,
                    declared_legs,
                    risk_profile,
                    policy,
                    None,
                );
            }
        }
    }
    (engine, None)
}

/// Say, once per account the `account` table decides — a `paper` account, which runs the paper
/// simulator, and one the table does NOT RUN (no row, inactive, two active tiers, an unreadable
/// store) — naming the account, the CAUSE (`block`) and the commands that change it, so "why does
/// this account not run?" needs no grep. The line keeps its `ARMING:` prefix:
/// `docs/ops/kill-switches.md` tells operators to read it.
///
/// ⚠ **The LEVEL is the design.** A `warn!` per unconfigured account would fire ~14 times on every
/// start of a never-configured box — the shape `crates/vike-config/src/arming.rs` names as how a
/// refusal list teaches operators to work around it. So: `warn!` when credentials would have armed
/// it (an outcome CHANGED), `debug!` when it has none (absent credentials were already the gate) —
/// and `error!` for `TierConflict` whatever the keys say: the operator activated two tiers of one
/// account, and the start refuses to pick between a demo and a mainnet key set.
///
/// That question is [`holds_credentials`] — PURE (the account rows' own credentials, as the
/// composition root read them; no file, no dial, no signature), worth it so the line can tell an
/// operator whether the account table held anything back.
///
/// An account whose row states `demo`/`live` and that its venue's start did not arm says so through
/// [`report_not_running`] instead, at a level that does not depend on its keys.
///
/// (Named `report_capped_to_paper` until decision 0156, when every one of these accounts was
/// started on paper; none is capped to anything now.)
pub(crate) fn report_table_decision(
    venue: &str,
    account: &AccountLabel,
    block: vike_model::ArmingBlock,
    policy: Option<&AdapterPolicy>,
) {
    let subject = vike_model::accounts::account_keys::route_key_of(venue, account);
    let id = id_arg(policy, venue, account);
    let remedy = format!(
        "`vike-trader account ls` lists the account rows; `vike-trader account activate \
         --id {id}` and `vike-trader account set-tier --id {id} --tier <paper|demo|live>` run \
         one at the next restart"
    );
    let why = block.as_str();
    // What the table did with it, in words: a `paper` row runs the simulator; everything else does
    // not run (decision 0156 — never a paper engine in its place).
    let outcome = if block == vike_model::ArmingBlock::PaperTier {
        "its tier is `paper`: it runs the paper simulator"
    } else {
        "the account table does NOT RUN it"
    };
    if block == vike_model::ArmingBlock::TierConflict {
        // A venue-scoped tier (decision 0140) conflicts over the rows of EVERY label.
        let rows = if vike_venues::venue_tier_scope(venue) == vike_venues::TierScope::Venue {
            "of this venue, of any label (it rides ONE session per box),"
        } else {
            "of this account"
        };
        tracing::error!(
            venue,
            account = %account,
            block = why,
            "ARMING: {subject}: {outcome} — {why}: two ACTIVE account rows {rows} name different \
             non-paper tiers, and the mount will not pick one. Deactivate one: `vike-trader account \
             deactivate --id {id}`. {remedy}."
        );
    } else if holds_credentials(policy, venue, account) {
        tracing::warn!(
            venue,
            account = %account,
            block = why,
            "ARMING: {subject}: {outcome} — {why}; {remedy}. It has credentials, and no credential \
             was read, no instrument grid fetched and no socket opened for it."
        );
    } else {
        tracing::debug!(
            venue,
            account = %account,
            block = why,
            "ARMING: {subject}: {outcome} — {why}; it has no credentials either, so nothing was \
             refused"
        );
    }
}

/// **Say that an account whose row states `demo`/`live` does NOT RUN** (decision 0156), once, with
/// its reason: the venue's arm did not arm it at that tier (no usable key set, a demo-only arm, the
/// SDK, a box switch), the startup preflight hard-failed its venue, or its start did not come up.
/// No engine is built for it and no paper engine in its place, so an order addressed to it is
/// refused with this same reason (`vike_model::accounts::account_ambiguity`'s `unheld_account_refusal`).
///
/// `warn!`: the operator asked for this account to trade, and it does not. `error!` for the four
/// causes only the network or the box could produce — a failed preflight, a start that did not
/// come up, a gatewayhub that did not answer and a price path (the datahub) that did not — which is
/// where an operator looks first after a start that "did nothing". The full
/// sentence is `vike_config::ArmingAccount::why`'s, the one `vike-backend venues` renders.
///
/// **Once per reason**: `already_said` is the block this account was last reported with
/// (`crate::AdapterEnv`'s `already_said`). A retry that meets the same block is `debug!`: a venue asked
/// again on a backoff would otherwise bury every other error under one line per attempt.
pub(crate) fn report_not_running(
    not_running: &crate::ArmingNotRunning,
    policy: Option<&AdapterPolicy>,
    already_said: Option<vike_model::ArmingBlock>,
) {
    let crate::ArmingNotRunning { venue, account, tier, block } = not_running;
    let subject = not_running.route_key();
    let why = block.as_str();
    if already_said == Some(*block) {
        tracing::debug!(
            venue = %venue,
            account = %account,
            block = why,
            "ARMING: {subject} still does NOT RUN — {why} (asked again, the same answer)"
        );
        return;
    }
    // The row's own sentence for a roster venue (a `ArmingAccount` names a roster id); the bare
    // reason word for an id the roster does not carry (a test's planted venue).
    let roster = vike_model::Venue::from_word(venue).filter(|v| v.has_bridge());
    let sentence = roster.map_or_else(
        || why.to_string(),
        |roster_id| {
            vike_config::ArmingAccount {
                venue: roster_id,
                label: *account,
                tier: *tier,
                effective: None,
                block: *block,
                account_ids: vike_config::account_arming::account_ids(
                    policy.map(|p| &p.accounts),
                    venue,
                    account,
                ),
            }
            .why()
        },
    );
    match block {
        vike_model::ArmingBlock::PreflightFailed
        | vike_model::ArmingBlock::AdapterFailed
        | vike_model::ArmingBlock::VenueUnreachable
        | vike_model::ArmingBlock::GatewayUnavailable
        | vike_model::ArmingBlock::FeedsUnavailable => {
            tracing::error!(
                venue = %venue,
                account = %account,
                block = why,
                "ARMING: {subject} does NOT RUN — {why}: {sentence}"
            );
        }
        _ => tracing::warn!(
            venue = %venue,
            account = %account,
            block = why,
            "ARMING: {subject} does NOT RUN — {why}: {sentence}"
        ),
    }
}

/// The `--id` a remedy names: the account's own active row ids, else a placeholder.
fn id_arg(policy: Option<&AdapterPolicy>, venue: &str, account: &AccountLabel) -> String {
    let ids = vike_config::account_arming::account_ids(policy.map(|p| &p.accounts), venue, account);
    match ids.as_slice() {
        [] => "<N>".to_string(),
        ids => ids.iter().map(i64::to_string).collect::<Vec<_>>().join("|"),
    }
}

#[path = "paper_fallback_tests.rs"]
#[cfg(test)]
mod paper_fallback_tests;
