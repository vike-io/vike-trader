//! Per column of the `account` row: what its flag accepts, its refusal, its print, what it arms.

/// An `account` action that takes `--tier` and was given none — pulled into its own function so the
/// pinning test below calls the exact string production sends rather than a hand-copied twin of it.
///
/// ⚠ **This used to deny `paper` by name while printing the very roster that contains it** — the
/// 2026-09-23 `sim` -> `paper` rename (ruling 7) put `paper` INTO the tier vocabulary
/// (`vike_model::AccountTier` since decision 0129),
/// and this message's old text (*"there is no `paper` here and there must not be"*) was never
/// swept, so the rendered refusal contradicted itself in one sentence and `--tier paper` silently
/// started succeeding under it. Corrected to state what the code does: an active row at tier
/// `paper` trades on the paper simulator only. And since decision 0156 item 6 this flag is the ONE
/// place an account's tier is written — no credential write creates an account or chooses its
/// tier — so the message says that too.
///
/// ⚠ `action` is a PARAMETER because two actions take `--tier` now (`add` and `set-tier`), and a
/// message hard-coding `add` would send the operator of the other one to the wrong command.
pub(crate) fn tier_missing_message(action: &str) -> String {
    format!(
        "`account {action}` needs --tier, one of: {}. The tier is what this account TRADES at \
         while it is active: a RUNNING tradehub follows the row within a second and restarts the \
         account at a changed tier (decision 0169). `paper` is a tier too: the paper simulator. \
         The tier is written here and nowhere else — no credential write creates an account or \
         chooses its tier.",
        vike_model::AccountTier::legal_words()
    )
}

/// `--tier` naming a word `vike_model::AccountTier`'s parser refuses — same reason as
/// [`tier_missing_message`], and the same rename left the same contradiction in this twin.
///
/// ⚠ It DOES echo the word: the token came off the command line the operator is still looking at,
/// so naming it back is what turns a refusal into a fix. This is the ONE refusal of a bad tier
/// word on this path: the store takes an `AccountTier` (decision 0129), so its old
/// `AccountTierUnknown`, which deliberately did not echo, has no input left to answer.
pub(crate) fn tier_unknown_message(action: &str, tier: &str) -> String {
    format!(
        "unknown tier '{tier}'. `account {action} --tier` takes one of: {}. `paper` IS one of \
         them — the paper simulator.",
        vike_model::AccountTier::legal_words()
    )
}

/// `tier` as the operator reads it beside `venue`: the word, and for `demo` what the venue ITSELF
/// calls that environment — `demo (ibkr: paper account)` — from `vike_venues::venue_demo_word`
/// (decision 0156 item 8). A display hint, never parsed: the tier's one spelling stays
/// `paper`/`demo`/`live`. A venue with no word of its own (polymarket) prints the tier alone.
pub(crate) fn tier_with_venue_word(venue: &str, tier: vike_model::AccountTier) -> String {
    match (tier, vike_venues::venue_demo_word(venue)) {
        (vike_model::AccountTier::Demo, Some(word)) => format!("{tier} ({venue}: {word})"),
        _ => tier.to_string(),
    }
}

/// The warning `account add|set-tier --tier paper` owes on a venue whose own word for our `demo`
/// says "paper" (IBKR's "paper account"; decision 0156 item 8): our `paper` is the LOCAL simulator
/// and reaches no venue, so an operator who meant the venue's paper account typed the wrong tier.
/// A warning, never a refusal — a `paper` row there is legal and may be exactly what was meant.
pub(crate) fn paper_tier_warning(venue: &str, tier: vike_model::AccountTier) -> Option<String> {
    let word = vike_venues::venue_demo_word(venue)?;
    (tier == vike_model::AccountTier::Paper && word.contains("paper")).then(|| {
        format!(
            "⚠ `paper` is vike's LOCAL simulator: no order of this account reaches {venue}. What \
             {venue} itself calls its \"{word}\" is our `demo` tier — if you meant that, use \
             `--tier demo`."
        )
    })
}

/// What `account set-exposure` without `--max-exposure` is refused with — a function for
/// [`tier_missing_message`]'s reason: the pinning test calls the string production sends.
pub(crate) fn max_exposure_missing_message() -> String {
    "`account set-exposure` needs --max-exposure: a finite figure greater than 0 (this account's \
     own exposure ceiling), or `none` to clear it. The tighter of it and the box-wide \
     policy.account_positions_value_max is the one the runtime applies. Nothing was written."
        .to_string()
}

/// `--max-exposure`'s token, read: `none` (any case) clears the figure, anything else must be a
/// number [`vike_secrets::AccountRowMaxExposure::new`] accepts — finite and `> 0.0`, the column's own CHECK.
///
/// ⚠ **`none` is a word, never an empty token.** An empty `--max-exposure=` is refused rather than
/// read as *clear*: removing an account's ceiling makes it UNBOUNDED but for the box-wide figure,
/// and that is an act somebody types, not what a blank shell variable expands to.
///
/// It echoes the token, as [`tier_unknown_message`] does and for its reason: a figure is not a
/// secret, and it came off the command line the operator is still looking at.
pub(crate) fn parse_max_exposure(
    raw: &str,
) -> Result<Option<vike_secrets::AccountRowMaxExposure>, String> {
    let token = raw.trim();
    if token.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    token
        .parse::<f64>()
        .ok()
        .and_then(vike_secrets::AccountRowMaxExposure::new)
        .map(Some)
        .ok_or_else(|| {
            format!(
                "--max-exposure '{token}' is not a figure this column accepts: it takes a finite \
             number greater than 0, or `none` to clear the ceiling. Nothing was written."
            )
        })
}

/// What `account set-leverage` without `--leverage` is refused with.
pub(crate) fn leverage_missing_message() -> String {
    "`account set-leverage` needs --leverage: a figure from 1 to 1000 (the leverage this account's \
     engine sizes its orders against; the venue must confirm it and the engine stays at 1x if it \
     does not), or `none` to clear it. Nothing was written."
        .to_string()
}

/// `--leverage`'s token, read: `none` (any case) clears the figure, anything else must be a number
/// [`vike_secrets::AccountLeverage::new`] accepts, the column's own CHECK. `none` is a word, never an
/// empty token, as for [`parse_max_exposure`]: a blank shell variable must not clear a leverage.
pub(crate) fn parse_leverage(raw: &str) -> Result<Option<vike_secrets::AccountLeverage>, String> {
    let token = raw.trim();
    if token.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    match token.parse::<f64>().ok().and_then(vike_secrets::AccountLeverage::new) {
        Some(leverage) => Ok(Some(leverage)),
        None => Err(format!(
            "--leverage '{token}' is not a figure this column accepts: it takes a finite number \
             from 1 to {}, or `none` to clear the leverage. Nothing was written.",
            vike_secrets::AccountLeverage::MAX
        )),
    }
}

/// A row's `leverage` as the echo and the reply print it: the figure, or `none (1x)`.
pub(super) fn leverage_text(figure: Option<vike_secrets::AccountLeverage>) -> String {
    figure.map_or_else(|| "none (1x)".to_string(), |f| f.to_string())
}

/// `--margin-mode`'s token, read (decision 0338): `Cash` or `Cross`, the type's own words and their one spelling
/// (owner, 2026-12-21), or `none` to clear it. `Isolated` is refused by name in any case (no account is isolated),
/// any other word, a lower-case `cash` included, without being quoted back. `none` is a word, never an empty token,
/// as for [`parse_max_exposure`].
pub(crate) fn parse_margin_mode(
    raw: &str,
) -> Result<Option<vike_model::MarginMode>, crate::refusals::RefusalCliAccountPlane> {
    let token = raw.trim();
    if token.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    if token.eq_ignore_ascii_case("isolated") {
        return Err(crate::refusals::RefusalCliAccountPlane::MarginModeIsolated);
    }
    vike_secrets::margin_mode_from_column(token)
        .map(Some)
        .ok_or(crate::refusals::RefusalCliAccountPlane::MarginModeUnknown)
}

/// A row's `margin_mode` as the echo, the reply and the listing print it: the type's word, or `none` (the
/// venue's own marks).
pub(crate) fn margin_mode_text(mode: Option<vike_model::MarginMode>) -> &'static str {
    mode.map_or("none", vike_secrets::margin_mode_column_word)
}

/// **What `account set-margin-mode` sets in motion elsewhere**, said on the rehearsal as well as the apply
/// (decision 0338): when it binds, what `Cash` refuses, and, on an unlabelled row of a venue with a lane twin
/// (`vike_venues::lane_twin`: binance's `PERP`), that the twin is a perpetual and so does not run on a cash account.
pub(crate) fn margin_mode_consequence(row: &vike_secrets::AccountRow) -> String {
    let twin = vike_venues::lane_twin(&row.venue)
        .filter(|_| row.label.is_none())
        .map(|t| {
            format!(
                " `Cash` also stops this account's perpetual lane twin, `{}#{}` on the `{}` lane: it is a \
                 perpetual, so it does NOT RUN on a cash account.",
                row.venue, t.label, t.lane
            )
        })
        .unwrap_or_default();
    format!(
        "  the account's engine takes it from its NEXT START (a RUNNING engine keeps the margin modes it \
         started with): deactivate then activate the account to apply it, with no restart (decision 0169). \
         `Cash`: every symbol the engine trades (its symbol, a strategy's declared legs and a symbol admitted \
         while it runs) is booked `Cash` and margined at 1x, live and paper: a sell past what the account \
         holds (a short) is refused by the engine itself, and a perpetual or a future is refused (at the \
         mount the account does NOT RUN on one). A buy past the cash is refused by the engine on paper \
         always; on live only from flat (the 1x gate), and a second one once the first has filled only by \
         the broker (decision 0338's known gap).{twin} `Cross` or `none`: each symbol takes \
         the venue's own marks. A position already open keeps the mode it was opened with."
    )
}

/// What `account set-symbol` without its SYMBOL is refused with.
pub(super) fn symbol_missing_message() -> String {
    "`account set-symbol` needs a SYMBOL after the action: the instrument this account's engine is \
     mounted on (a strategy mount that names a labelled account still decides), spelled as the venue's \
     engine names it (`vike-trader account set-symbol --id 19 BTCUSD`), or `none` to clear it (the \
     account then does not run). Nothing was written."
        .to_string()
}

/// What `account set-fact` without its FACT and VALUE is refused with.
pub(super) fn fact_missing_message() -> String {
    format!(
        "`account set-fact` needs a FACT and a VALUE after the action: one of {}, then its value as the \
         venue spells it, or `none` to clear it (`vike-trader account set-fact --id 19 \
         lane_twin_symbol BTCUSDT.P`). Nothing was written.",
        fact_words()
    )
}

/// The account facts' words, for a refusal.
pub(super) fn fact_words() -> String {
    vike_secrets::AccountFact::ALL.map(vike_secrets::AccountFact::as_str).join(" | ")
}

/// **The symbol to store for `symbol` on this row, in the venue's spelling, or why it cannot be stated**, with no
/// venue round trip, each refusal naming the symbol: a venue whose engine is mounted on no symbol or that the node
/// mounts no engine for (`vike_venues::venue_wiring::mount_of`: polymarket's account-wide engine); and a name the
/// door refuses (`vike_catalog::venue_engine_symbol` over `kept`, the rows of the datahub's
/// `<project>/instruments/<venue>.json`, decision 0290): refused by its shape, no row of it (`BTCUSDX`, an old
/// spelling such as `BTC-PERPETUAL`), or no list kept, in words naming the refresh that keeps one. What is stored is
/// the row's canonical user name (`btcusdt.p` is `BTCUSDT.P`). A venue whose list its running account's session reads
/// (oanda, ctrader, dukascopy, fxcm) and that keeps none yet stores the name's shape: its account must start for the
/// list to exist. Every row states its own, the unlabelled one included (owner, 2026-11-13: no symbol is compiled in).
pub(crate) fn stated_symbol(
    row: &vike_secrets::AccountRow,
    symbol: &str,
    kept: &[vike_model::Instrument],
) -> Result<String, String> {
    use vike_venues::venue_wiring::EngineMount;
    match vike_venues::venue_wiring::mount_of(&row.venue) {
        // The door's reading (decision 0290): the user name the venue's kept row answers is what is stored, so the
        // engine is mounted on the name every door reads.
        Some(EngineMount::Symbol | EngineMount::Pair) => {
            vike_catalog::venue_engine_symbol(&row.venue, symbol, kept)
        }
        Some(EngineMount::Account) => Err(format!(
            "`{symbol}` is not a {} engine symbol: a {} engine is mounted on no symbol (it is \
             account-wide), so an account of it states none",
            row.venue, row.venue
        )),
        None => Err(format!(
            "`{symbol}` cannot be stated for {}: the node mounts no {} engine for an account to be \
             mounted on",
            row.venue, row.venue
        )),
    }
}

/// A row's `symbol` as the echo and the reply print it: the symbol, or `none (does not run)`.
pub(super) fn symbol_text(symbol: Option<&str>) -> String {
    symbol.map_or_else(|| "none (does not run)".to_string(), str::to_string)
}

/// `set-fact`'s VALUE, read: `none` (any case) clears it, anything else must pass the store's floor (the symbol's,
/// [`vike_secrets::normalized_account_symbol`]). A malformed token is not echoed.
pub(super) fn parse_fact_value(raw: &str) -> Result<Option<String>, String> {
    if raw.trim().eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    vike_secrets::normalized_account_symbol(raw).map(Some).ok_or_else(|| {
        format!(
            "that VALUE is not one an account fact holds: one token of printable ASCII (no spaces), at most \
             {} bytes, as the venue spells it, or `none` to clear it. Nothing was written.",
            vike_secrets::ACCOUNT_SYMBOL_MAX_BYTES
        )
    })
}

/// A row's fact as the echo and the reply print it: the value, or `none`.
pub(super) fn fact_text(value: Option<&str>) -> String {
    value.map_or_else(|| "none".to_string(), str::to_string)
}

/// The sentence `add`, `activate` and `set-tier` owe the operator: what an ACTIVE row at `tier`
/// does in a running tradehub (decision 0169). `id` is the row's id, or a placeholder before an
/// insert assigns one.
///
/// ⚠ It names the TierConflict rule as well, because `add` and `set-tier` are exactly the acts
/// that create one: two ACTIVE rows of one venue and label at two non-paper tiers trade
/// NEITHER — and for a venue-scoped tier (`vike_venues::TierScope::Venue`: ibkr, decision 0140)
/// two ACTIVE rows of the venue under ANY labels.
pub(crate) fn arming_consequence(venue: &str, tier: vike_model::AccountTier, id: &str) -> String {
    if tier == vike_model::AccountTier::Paper {
        return format!(
            "an ACTIVE {venue} row at tier `paper` trades on the paper simulator only: it arms \
             nothing real."
        );
    }
    let money = if tier == vike_model::AccountTier::Live { " — REAL MONEY" } else { "" };
    // A VENUE-scoped tier (decision 0140: ibkr rides ONE session per box) conflicts over EVERY
    // label; every other venue keeps 0119's per-label rule.
    let conflict = if vike_venues::venue_tier_scope(venue) == vike_venues::TierScope::Venue {
        format!(
            "{venue} rides ONE session per box: another ACTIVE {venue} row at another tier, \
             under ANY label, holds every {venue} account NOT RUNNING until one is deactivated"
        )
    } else {
        "If another ACTIVE row of this venue and label sits at a different non-paper tier, the \
         account trades NEITHER and is not running until one is deactivated"
            .to_string()
    };
    // Decision 0169: a running tradehub starts the account (the `paper` tier returned above); decision 0314: a start
    // it refused is asked again by `trade account restart`, never by a restart of the tradehub.
    let running = "A RUNNING tradehub starts it within a second, on any venue, with no restart \
                   (decision 0169); if it refuses the start, `vike-trader trade account restart` asks again.";
    format!(
        "⚠ this ARMS the account: an ACTIVE {venue} row at tier `{tier}` trades {tier} with its \
         own credentials{money}. {conflict}. {running} To keep it from running: `vike-trader account \
         deactivate --id {id}`."
    )
}

/// Whether `row` STATES a margin leverage on a venue whose bridge POSTS it to the account at its start
/// (`LeverageMeans::Posted`: bybit, okx, binance, aster), which is the case where the figure becomes a WRITE
/// to the venue account (a REAL one at `live`).
pub(crate) fn states_posted_leverage(row: &vike_secrets::AccountRow) -> bool {
    row.leverage.is_some()
        && vike_venues::leverage_venue(&row.venue)
            .is_some_and(|v| v.means == vike_venues::LeverageMeans::Posted)
}

/// **What a `live` account that states a posted leverage sets in motion**, line by line, for the replies of
/// `set-leverage`, `activate` and `set-tier` (empty below `live`): the figure is written to the REAL
/// (mainnet) account at the start, and a default binance account also STARTS a second real-money engine, its
/// lane twin, which shares the parent's exposure ceiling.
pub(crate) fn live_leverage_lines(
    venue: &str,
    label_is_none: bool,
    tier: vike_model::AccountTier,
) -> Vec<String> {
    if tier != vike_model::AccountTier::Live {
        return Vec::new();
    }
    // Closed at `live` (bybit, okx) or open for the lane TWIN only (a labelled binance row): the figure is
    // dropped from the node's view and nothing is written to the real account.
    let twin_venue = vike_venues::lane_twin(venue).filter(|t| t.tiers.contains(&tier));
    if vike_venues::leverage_venue_at(venue, tier).is_none()
        || (twin_venue.is_some() && !label_is_none)
    {
        return vec![format!(
            "  ⚠ at `live` {venue} honours a stated leverage on the default account's lane twin only: this \
             figure is IGNORED (nothing is written to the venue; the node says so at ERROR)."
        )];
    }
    let mut lines = vec![format!(
        "  ⚠⚠ this account is `live`: the figure is written to the REAL (mainnet) {venue} \
         account at the start, and nothing asks you again."
    )];
    if let Some(twin) = vike_venues::lane_twin(venue).filter(|t| t.tiers.contains(&tier))
        && label_is_none
    {
        lines.push(format!(
            "  ⚠⚠ it also STARTS a second real-money engine on the same keys, \
             `{venue}#{}` on the symbol this row states for it (its `lane_twin_symbol` fact, on the \
             `{}` lane), with its own orders; the two engines share this \
             account's exposure ceiling (each order is judged against its own book \
             plus the other engine's, refreshed about once a second). Clearing the \
             figure (`none`) does not stop that engine while it holds a position or \
             an order.",
            twin.label, twin.lane
        ));
    }
    lines
}

/// A row's `max_exposure` as the echo and the reply print it: the figure, or `none (unbounded)`.
pub(super) fn exposure_text(figure: Option<vike_secrets::AccountRowMaxExposure>) -> String {
    figure.map_or_else(|| "none (unbounded)".to_string(), |f| f.to_string())
}
