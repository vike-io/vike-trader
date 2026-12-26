//! The ROW an `account` action addresses: `--id`, the row, its echo and keys, an unrecorded write.

use super::*;

/// `--id`, or the refusal that names the listing verb. Every `account` action but `add` addresses a
/// ROW, and there is no default: a verb that guessed would be guessing which account it edits.
/// (Spelled as "every one but `add`" rather than as a fraction — the fraction here was written as
/// *four of five* and went stale the moment [`ACCOUNT_ACTIONS`] grew a sixth.)
pub(super) fn require_account_id(args: &Args, action: &str) -> CommandResult<i64> {
    args.account_id.ok_or_else(|| {
        CliError::usage(format!(
            "`account {action}` needs --id N — the `id` column `vike-trader account ls` prints \
             with each row's venue, tier and CREDENTIAL KEY NAMES beside it. The id is the \
             identity; a label is not."
        ))
    })
}

/// The row, or the refusal `set_venue_account_id` makes for the same input: an id no row carries is
/// a TYPO, never an instruction to create one.
pub(super) fn require_row(
    rows: &[vike_secrets::AccountRow],
    id: i64,
) -> CommandResult<&vike_secrets::AccountRow> {
    rows.iter().find(|a| a.id == id).ok_or_else(|| {
        CliError::usage(format!(
            "no account with id {id} in this store — and none was created, because the id IS the \
             identity. `vike-trader account ls` lists the {} row(s) this store holds.",
            rows.len()
        ))
    })
}

/// Print the row an action is about, plus its credential key NAMES.
///
/// ⚠ The key names are the point, for `run_accounts`' reason: on two rows of one venue at one tier
/// with both labels blank — which is what a migration leaves — every other cell is identical, so
/// the echo would confirm nothing an operator could check `--id` against. **NAMES only, never a
/// value**: `vike_secrets::AccountKeys`' statement has no `value` column in it.
pub(super) fn echo_row(
    credentials: &vike_secrets::CredentialStore,
    row: &vike_secrets::AccountRow,
) {
    println!(
        "account {}  venue={}  tier={}  label={}  active={}  venue_account_id={}  \
         max_exposure={}  leverage={}  margin_mode={}  symbol={}",
        row.id,
        row.venue,
        row.tier,
        row.label.as_deref().unwrap_or("(none)"),
        if row.active { "yes" } else { "no" },
        row.venue_account_id.as_deref().unwrap_or("(not yet known)"),
        exposure_text(row.max_exposure),
        leverage_text(row.leverage),
        super::columns::margin_mode_text(row.margin_mode),
        symbol_text(row.symbol.as_deref())
    );
    match credentials.account_keys() {
        Ok(Some(map)) => match map.get(&row.id) {
            Some(keys) if !keys.names.is_empty() => {
                println!("  credential keys: {}", keys.names.join(", "));
            }
            _ => println!(
                "  credential keys: (none — no live credential row names this account, so nothing \
                 but the id identifies it)"
            ),
        },
        // Loud, never a blank line: this echo is the only check the operator has on `--id`.
        Ok(None) | Err(_) => println!(
            "  credential keys: ⚠ could not be read — this row is identified by its id alone here"
        ),
    }
}

/// Does this row still own live credential keys? The REHEARSAL's half of the remove refusal — the
/// apply asks the same question inside its own transaction, which is the one that decides.
pub(super) fn done_keys_block(credentials: &vike_secrets::CredentialStore, id: i64) -> bool {
    matches!(
        credentials.account_keys(),
        Ok(Some(map)) if map.get(&id).is_some_and(|k| !k.names.is_empty())
    )
}

/// Say that an account lifecycle write landed and its change-journal record did not.
///
/// `vike_secrets::edit_account_in` records the write itself — `Change::account_lifecycle`, with the
/// actor this verb handed it (`ChangeActor::cli`, because a human at a keyboard performed it), key NAMES
/// only, and nothing at all for an edit that changed nothing — and hands a ledger failure back as
/// data. This is that failure's line, naming the row that EXISTS after the act or, for an `rm`,
/// the one that went.
pub(super) fn report_lifecycle_unrecorded(
    done: &vike_secrets::AccountWrite,
    journal_error: Option<vike_secrets::ChangeAppendError>,
) {
    if let Some(row) = done.after.as_ref().or(done.before.as_ref()) {
        report_unrecorded_account(row.id, journal_error);
    }
}
