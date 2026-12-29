//! MOUNT (strategy registry) rows: [`MountRow`], its projection, its notes, and its table and JSON forms.

use vike_execution::MountStopCause;
use vike_model::accounts::account_keys::AccountNamed;
use vike_model::{AccountTier, Named};
use vike_tradehub_client::wire::{MountViewWire, StrategyStatusWire};

use super::col_width;
use crate::cmd::trade::describe::blank_or;

// -------------------------------------------------------------------------------------------
// MOUNT (strategy registry) rows
// -------------------------------------------------------------------------------------------

/// One row of the rendered mount registry — `crate::cmd::trade::strategy`'s `ls` projection of
/// [`StrategyStatusWire::mounts`].
///
/// ⚠ **`asset_class: None` has THREE meanings, and this row does NOT resolve which — see
/// [`MountViewWire::asset_class`]'s own doc.** Two are indistinguishable by looking at the field
/// alone: a node too old to carry it at all, and a current node whose mount is still TOML-backed and
/// has genuinely named no product. Only `vike_tradehub_client::proto::FEATURE_MOUNT_CLASS` (a fact
/// about the ANSWERING NODE, carried nowhere on this row) tells them apart, which is why
/// [`mounts_table`] takes that capability as an explicit parameter rather than reading it off
/// `asset_class` — see that function's own doc for the defect this guards against.
///
/// ⚠ **[`mounts_table`] carries no aggregate.** A mount is addressed by venue+symbol+interval, and
/// none of this row's numeric-shaped data (there is none; `live` is a bool and `asset_class` a
/// label) sums to a figure that could be misread as one account's balance the way summed
/// `unrealized` can. So the aggregate rule [`positions_table`] carries has nothing to apply to here.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MountRow {
    pub strategy: String,
    pub venue: String,
    pub symbol: String,
    pub interval: String,
    pub live: bool,
    /// The cell the tables print ([`mount_mode`]).
    pub mode: String,
    /// `MountViewWire::route_key`; empty from a node that predates it, and then no key in the JSON.
    pub route_key: String,
    /// `MountViewWire::tier`.
    pub tier: Option<String>,
    /// `MountViewWire::not_running`. ⚠ Only `true` is a claim, like [`Self::latched`].
    pub not_running: bool,
    pub asset_class: Option<String>,
    pub params: String,
    /// The id `trade strategy reset-budget` takes (`MountViewWire::mount_id`; empty from a node that predates it).
    pub mount_id: String,
    /// The mount's budget latch is spent (`MountViewWire::latched`, decision 0239). ⚠ Only `true` is a claim: a node that
    /// predates `FEATURE_MOUNT_UNLATCH` writes no flag, so `false` is not "not latched" and the renderers print
    /// nothing for it.
    pub latched: bool,
    /// The mount is stopped (`MountViewWire::stopped`, decision 0305). ⚠ Only `true` is a claim, like
    /// [`Self::latched`]: a node that predates `FEATURE_MOUNT_RESUME` writes no flag.
    pub stopped: bool,
    /// Why it is stopped (`MountViewWire::stop_cause`); `None` from a node that predates the field.
    pub stop_cause: Option<Named<MountStopCause>>,
}

/// The note a LATCHED mount's row ends with: its budget is breached and it is liquidate-only until the operator
/// clears it (decision 0239). EMPTY for every other row, so a node with no latched mount renders byte-identically to
/// before the flag existed.
pub(crate) fn latch_note(latched: bool, mount_id: &str) -> String {
    if latched {
        format!(
            "  [BUDGET LATCHED: liquidate-only; `vike-trader trade strategy reset-budget {mount_id}` clears it once the mount is flat]"
        )
    } else {
        String::new()
    }
}

/// The note a STOPPED mount's row ends with, saying why (`MountViewWire::stop_cause`): its `stop` not-active policy
/// stopped it when its route stopped trading (decision 0305) or the operator did, until the operator runs it again; or
/// his stop-and-close is closing it. A row that states no cause (an older node) claims none, and a cause this build
/// does not know is shown by its word. EMPTY for every other row, as [`latch_note`] is.
pub(crate) fn stop_note(
    stopped: bool,
    cause: Option<&Named<MountStopCause>>,
    mount_id: &str,
) -> String {
    if !stopped {
        return String::new();
    }
    let who = match cause {
        Some(Named::Known(MountStopCause::Closing)) => {
            return format!(
                "  [CLOSING: the operator's stop-and-close closes its share and unmounts it once it is flat; \
                 `vike-trader trade strategy unmount {mount_id}` ends the close and keeps the rest]"
            );
        }
        Some(Named::Known(MountStopCause::Policy)) => " by its not-active policy".to_string(),
        Some(Named::Known(MountStopCause::Operator)) => " by the operator".to_string(),
        Some(Named::Unknown(word)) => format!(" ({word})"),
        None => String::new(),
    };
    format!(
        "  [STOPPED{who}: no strategy call reaches it; `vike-trader trade strategy resume {mount_id}` runs it again]"
    )
}

/// The MODE cell of a mount: the tier its account runs at NOW and which account that is
/// (`demo (bybit#DEMO)`), `LIVE` uppercase because it is the one that matters. A demo and a live mount of one venue
/// used to read alike here, and a tier change did not show at all. A row that states no tier (a node from before the
/// field, a row derived from the identity block, no block yet) reads `?`, decision 0156's word for "the node did not
/// say": `live` is true for a demo account and false for a stopped one, so neither `LIVE` nor `paper` follows from it.
///
/// The tier is read typed: a word this build does not read is shown as it came, never as `LIVE` nor as unsaid.
pub(crate) fn mount_mode(m: &MountViewWire) -> String {
    let word = match &m.tier {
        _ if m.not_running => "NOT RUNNING".to_string(),
        Some(Named::Known(AccountTier::Live)) => "LIVE".to_string(),
        Some(tier) => tier.to_string(),
        None => "?".to_string(),
    };
    match &m.route_key {
        Some(key) => format!("{word} ({})", key.word()),
        None => word,
    }
}

/// Project a [`StrategyStatusWire`]'s mounts into rows. PURE — the read itself is
/// `crate::cmd::trade::strategy`'s `run_ls`, over the SAME `vike_tradehub_client::
/// strategy_status_with_features` call `crate::cmd::trade::status`'s registry half already makes;
/// this function opens no second connection and takes no node address.
///
/// ⚠ Deliberately does NOT take `knows_class`: `asset_class` rides through VERBATIM, whatever the
/// wire said (which is already `None` from an old node — that field's own `#[serde(default)]`
/// guarantees it). The capability question belongs to the RENDERER
/// ([`mounts_table`]'s `knows_class` parameter), not to this projection — folding it in here would
/// still leave a caller needing to know the capability separately for the EMPTY-`rows` case, where
/// there is no row left to carry it.
pub(crate) fn mount_rows(key: vike_errors::HubKey, status: &StrategyStatusWire) -> Vec<MountRow> {
    status.mounts.iter().map(|m| mount_row(key, m)).collect()
}

fn mount_row(key: vike_errors::HubKey, m: &MountViewWire) -> MountRow {
    MountRow {
        strategy: m.strategy.to_string(),
        venue: blank_or(m.venue.as_ref()),
        symbol: blank_or(m.symbol.as_ref()),
        interval: blank_or(m.interval.as_ref()),
        live: m.live,
        mode: mount_mode(m),
        route_key: m.route_key.as_ref().map_or_else(String::new, AccountNamed::word),
        tier: m.tier.as_ref().map(ToString::to_string),
        not_running: m.not_running,
        asset_class: m.asset_class.as_ref().map(ToString::to_string),
        params: m.shown_params(key),
        mount_id: blank_or(m.mount_id.as_ref()),
        latched: m.latched,
        stopped: m.stopped,
        stop_cause: m.stop_cause,
    }
}

/// The human table form. The header row survives an empty `rows`, the same rule [`positions_table`]
/// and `crate::cmd::trade::order::rows_table` both keep. `PARAMS` is left unpadded on purpose — it is
/// prose-length, the same choice `crate::cmd::trade::status::registry_lines` makes for the identical
/// cell.
///
/// ⚠ **`knows_class` GATES the PRODUCT column's very PRESENCE, and an earlier version of this
/// function did not take it — that was a defect, not a simplification.** It rendered an em dash for
/// every `asset_class: None` unconditionally, which collapses two of the three meanings
/// [`MountViewWire::asset_class`]'s own doc names into one: "an old node that cannot carry the field"
/// read exactly like "a current, unmigrated mount that genuinely names no product," and the
/// consequence that doc states in as many words is an operator sent to upgrade a daemon that is
/// already current. `crate::cmd::trade::status::registry_lines(status, knows_class)` had already
/// solved this — it OMITS the column entirely when `knows_class` is false, on the argument that "a
/// column of dashes would claim no mount here names a product, which a client talking to a node that
/// cannot carry the field is in no position to say." This function copied that function's cosmetics
/// (the em dash, the char-count width handling) while first shipping without the gate that makes them
/// honest; it now mirrors `registry_lines` exactly, including the early return.
///
/// `knows_class` is a property of the ANSWERING NODE (`Welcome.features` advertising
/// `vike_tradehub_client::proto::FEATURE_MOUNT_CLASS`), not of any one row, so it cannot be read off
/// `rows` — an empty result carries no row to read it from, which is exactly why
/// `crate::cmd::trade::strategy::run_ls` reads it once, off the SAME `strategy_status_with_features`
/// call that fetched `rows`, and passes it here explicitly rather than this function guessing.
pub(crate) fn mounts_table(rows: &[MountRow], knows_class: bool) -> String {
    let w_strategy = col_width("STRATEGY", rows.iter().map(|r| r.strategy.as_str()));
    let w_venue = col_width("VENUE", rows.iter().map(|r| r.venue.as_str()));
    let w_symbol = col_width("SYMBOL", rows.iter().map(|r| r.symbol.as_str()));
    let w_interval = col_width("INTERVAL", rows.iter().map(|r| r.interval.as_str()));
    let w_mode = col_width("MODE", rows.iter().map(|r| r.mode.as_str()));

    if !knows_class {
        let mut out = format!(
            "{:<w_strategy$} {:<w_venue$} {:<w_symbol$} {:<w_interval$} {:<w_mode$} PARAMS",
            "STRATEGY", "VENUE", "SYMBOL", "INTERVAL", "MODE"
        );
        if rows.is_empty() {
            out.push_str("\n  (none)");
            return out;
        }
        for r in rows {
            out.push('\n');
            out.push_str(&format!(
                "{:<w_strategy$} {:<w_venue$} {:<w_symbol$} {:<w_interval$} {:<w_mode$} {}{}{}",
                r.strategy,
                r.venue,
                r.symbol,
                r.interval,
                r.mode,
                r.params,
                latch_note(r.latched, &r.mount_id),
                stop_note(r.stopped, r.stop_cause.as_ref(), &r.mount_id),
            ));
        }
        return out;
    }

    // ⚠ Materialized once, up front: the em-dash placeholder must be measured by CHARACTER count,
    // not byte length (the em dash is 3 bytes and 1 column) — the same trap
    // `crate::cmd::trade::status::registry_lines` names for this exact cell.
    let products: Vec<String> =
        rows.iter().map(|r| r.asset_class.clone().unwrap_or_else(|| "—".to_string())).collect();
    let w_product =
        products.iter().map(|p| p.chars().count()).chain(["PRODUCT".len()]).max().unwrap_or(0);

    let mut out = format!(
        "{:<w_strategy$} {:<w_venue$} {:<w_symbol$} {:<w_interval$} {:<w_mode$} {:<w_product$} \
         PARAMS",
        "STRATEGY", "VENUE", "SYMBOL", "INTERVAL", "MODE", "PRODUCT"
    );
    if rows.is_empty() {
        out.push_str("\n  (none)");
        return out;
    }
    for (r, product) in rows.iter().zip(products.iter()) {
        out.push('\n');
        out.push_str(&format!(
            "{:<w_strategy$} {:<w_venue$} {:<w_symbol$} {:<w_interval$} {:<w_mode$} {:<w_product$} \
             {}{}{}",
            r.strategy,
            r.venue,
            r.symbol,
            r.interval,
            r.mode,
            product,
            r.params,
            latch_note(r.latched, &r.mount_id),
            stop_note(r.stopped, r.stop_cause.as_ref(), &r.mount_id),
        ));
    }
    out
}

/// The flat JSON form — one object per mount, no nesting, no total row (see this module's doc for
/// why a rendering-only aggregate never becomes a row).
///
/// ⚠ **`asset_class_known` carries the SAME `knows_class` fact [`mounts_table`] gates its PRODUCT
/// column on, and this parameter is not optional.** `mounts_table`'s own doc names the defect: an
/// `asset_class: None` this function serialized with no capability marker collapsed the SAME
/// three-way ambiguity `MountViewWire::asset_class` warns about into one JSON value — and for a
/// machine consumer that is arguably WORSE than the table's dash was for a human, because an agent
/// parsing `--json` has no outside context about its own fleet's age and no review step before
/// acting on the false inference ("N mounts have no asset class, migrate them" against a node that
/// is already current). Matching `crate::cmd::trade::status`'s own `--json` shape (which omits this
/// marker entirely) would PROPAGATE that gap rather than defend it — that shape's silence is a
/// known pre-existing hole, not a considered decision that the ambiguity is fine there.
///
/// The flag rides PER-ROW rather than as a top-level object field: this function's output is a bare
/// ARRAY with nowhere to hang a node-level flag without a breaking shape change (breaking
/// [`mounts_json_is_flat_with_no_nesting_and_no_total_row`]'s own flat-array contract), and a
/// per-row placement sidesteps the empty-result question entirely — an empty array conveys no
/// mounts either way, under either `knows_class` value, so there is no header-like case here the
/// way [`mounts_table`] has to solve for zero rows.
pub(crate) fn mounts_json(rows: &[MountRow], knows_class: bool) -> String {
    let arr: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            let mut row = serde_json::json!({
                "strategy": r.strategy,
                "venue": r.venue,
                "symbol": r.symbol,
                "interval": r.interval,
                "live": r.live,
                "asset_class": r.asset_class,
                "asset_class_known": knows_class,
                "params": r.params,
                "mount_id": r.mount_id,
            });
            // Only `true` is a claim (a node that predates the flag writes none, `MountRow::latched`), so the key
            // is written for a latched mount alone and a machine reader never mistakes silence for "not latched".
            if r.latched {
                row["latched"] = serde_json::Value::Bool(true);
            }
            if r.stopped {
                row["stopped"] = serde_json::Value::Bool(true);
            }
            if let Some(cause) = &r.stop_cause {
                row["stop_cause"] = serde_json::Value::String(cause.to_string());
            }
            // The same rule: a key only for what the node said.
            if !r.route_key.is_empty() {
                row["route_key"] = serde_json::Value::String(r.route_key.clone());
            }
            if let Some(tier) = &r.tier {
                row["tier"] = serde_json::Value::String(tier.clone());
            }
            if r.not_running {
                row["not_running"] = serde_json::Value::Bool(true);
            }
            row
        })
        .collect();
    serde_json::to_string_pretty(&serde_json::Value::Array(arr))
        .expect("every field is a String/bool/Option; serialization is total")
}
