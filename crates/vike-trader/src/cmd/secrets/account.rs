//! `vike-trader account ACTION` — the account table's LIFECYCLE: `add`, `rename`, `set-tier`,
//! `set-exposure`, `set-leverage`, `set-symbol`, `set-fact`, `deactivate`, `activate` and `rm`.
//!
//! ⚠ **An ACTIVE row trades at its own tier, and a RUNNING tradehub follows the rows within a
//! second, with no restart** (`docs/decisions/0169-an-account-follows-its-active-flag-in-the-running-tradehub.md`):
//! the `account` table's `tier` and `active` ARE the arming, and no per-venue ceiling stands above them
//! (`crates/vike-config/src/account_arming.rs`'s `account_tier` reads them).
//! So `add`, `activate` and `set-tier` each ARM an account, and every reply here says so.
//!
//! One subcommand with an ACTION positional rather than one subcommand per action, for the reason
//! `Sub::Account` carries. Split out of `cmd/secrets.rs` (code-layout phase 2, task 10); the
//! design is `docs/decisions/0065-accounts-are-managed-and-the-barrier-is-declared.md` §5. This
//! file holds the call sites of `vike_secrets::edit_account_in`, which is what
//! `crates/vike-ops/tests/settings_secrets/credential_writer_gate.rs` pins.
//!
//! `copy-credentials` is routed from here too, after the shared refusals, but its writer call lives
//! in `crates/vike-trader/src/cmd/secrets/account/copy_credentials.rs`, whose module doc is its fence.
//! The plane's other verbs are children too: `ls` ([`ls`]), `set-book` and `confirm` ([`book`]).

use vike_change_journal::ChangeActor;

use super::*;
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliAccountPlane;
use columns::{
    arming_consequence, exposure_text, fact_missing_message, fact_text, fact_words,
    leverage_missing_message, leverage_text, live_leverage_lines, margin_mode_consequence,
    margin_mode_text, max_exposure_missing_message, paper_tier_warning, parse_fact_value,
    parse_leverage, parse_margin_mode, parse_max_exposure, stated_symbol, states_posted_leverage,
    symbol_missing_message, symbol_text, tier_missing_message, tier_unknown_message,
    tier_with_venue_word,
};
use rows::{
    done_keys_block, echo_row, report_lifecycle_unrecorded, require_account_id, require_row,
};

pub(super) mod book;
pub(super) mod columns;
mod copy_credentials;
pub(super) mod ls;
mod rows;

/// **THE `account` ACTION LIST — ONE spelling, and it was two until `set-tier` was added.**
///
/// ⚠ [`account_action_missing`]'s doc has always claimed the list was *"spelled once, because the
/// parser and the run path both need it and a second copy would drift"*, and the claim was FALSE
/// when it was written: `parse`'s second-positional refusal (*"`account` takes ONE action: add |
/// rename | …"*) carried a hand copy, and the comment above it called an action *"one of five
/// words"*. Two copies and a count, none of them derived. Adding a sixth action is exactly the edit
/// that would have drifted them, so the claim is made TRUE here rather than left as a comment about
/// an intention — both refusals and the `unknown action` message now render this array.
///
/// It is NOT the dispatcher: `run_account`'s `match` is still spelled out, because a list cannot
/// say what each action DOES. What this removes is a roster that can disagree with itself, and its
/// `other =>` arm is what catches a word that is in neither.
pub(super) const ACCOUNT_ACTIONS: [&str; 12] = [
    "add",
    "rename",
    "set-tier",
    "set-exposure",
    "set-leverage",
    "set-margin-mode",
    "set-symbol",
    "set-fact",
    "deactivate",
    "activate",
    "rm",
    "copy-credentials",
];

/// What `account` with no ACTION — or with a word that is no action — is refused with. A function
/// rather than a `const` so it can render [`ACCOUNT_ACTIONS`]; the examples below stay literal
/// because an example is a whole command line, not a word in a list.
pub(super) fn account_action_missing() -> String {
    format!(
        "`account` needs an ACTION: {}.\n  vike-trader account add --venue binance --tier \
         live --label HEDGE\n  vike-trader account rename --id 7 --label SWISS\n  vike-trader \
         account set-tier --id 7 --tier demo\n  vike-trader account set-exposure \
         --id 7 --max-exposure 5000\n  vike-trader account set-leverage --id 7 \
         --leverage 10\n  vike-trader account set-margin-mode --id 7 --margin-mode Cash\n  \
         vike-trader account set-symbol --id 7 BTCUSD\n  vike-trader account \
         set-fact --id 7 lane_twin_symbol BTCUSDT.P\n  vike-trader \
         account deactivate --id 7\n  vike-trader \
         account rm --id 7 --confirm 7\n  vike-trader account \
         copy-credentials --from-id 4 --to-id 9 --confirm 9\nRun `vike-trader account ls` \
         for the ids, and add --dry-run to any of these to see the row without changing it.",
        ACCOUNT_ACTIONS.join(" | ")
    )
}

/// `set-symbol`'s SYMBOL, read: `none` (any case) clears it, anything else must pass the store's floor
/// ([`vike_secrets::normalized_account_symbol`]). A malformed token is not echoed (the store does not
/// echo it either).
pub(super) fn parse_symbol(raw: &str) -> Result<Option<String>, String> {
    if raw.trim().eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    vike_secrets::normalized_account_symbol(raw).map(Some).ok_or_else(|| {
        format!(
            "that SYMBOL is not one this column accepts: one token of printable ASCII (no spaces), at \
             most {} bytes, as the venue's engine spells it, or `none` to clear it. Nothing was \
             written.",
            vike_secrets::ACCOUNT_SYMBOL_MAX_BYTES
        )
    })
}

/// **`account ACTION` — the account table's LIFECYCLE**, through
/// `vike_secrets::edit_account_in`: the Backend-aware router, never the db function directly, so
/// this verb exercises the store choice as well as the write.
///
/// # What this verb is FOR, and what it deliberately is not
///
/// It is the ONE way an account comes into being, and the ONE place its tier is written (decision
/// 0156 item 6): a credential write never creates an account or chooses its tier — `vike-trader secrets
/// set --id ID FIELD` writes a field of a row that already exists, and refuses an id no row
/// carries, naming this verb.
///
/// ⚠ **It ARMS.** A row is born `active`, and an active row is what the runtime trades at its own
/// tier — a RUNNING tradehub starts it within a second (decision 0169) — and with that account's
/// credentials in the store, a `live` row is real money. The reply says so on every `add`,
/// `activate` and `set-tier`, rehearsal included, because the operator who writes the row and the
/// one who watches the tradehub need not be the same person.
///
/// # The ceremony, and whose shape it is
///
/// `rm` requires `--confirm` to equal the `--id` EXACTLY. That is
/// `crates/vike-tradehub/src/server/settings.rs`'s `apply_set_setting` contract verbatim — the client's job
/// is to make the operator TYPE it, never pre-fill it, and the acceptance path's job is to refuse
/// anything else, *because the friction IS the protection*. Missing and mismatched confirms get
/// distinct messages, the same split that arm makes.
///
/// # `set-tier`, and why it has no ceremony of its own
///
/// It moves `account.tier`, the cure for a row `add`ed at the wrong one — which until it existed
/// could only be reached through `rm`, itself refused the moment the row owned a credential.
/// It takes no `--confirm` because the act is reversible by running it again. The row's credentials
/// are filed against its `id` and no credential name spells a tier (decision 0156 item 6), so the
/// keys MOVE WITH the row. What it DOES owe the operator is the consequence that lands elsewhere —
/// an active row now trades at the NEW tier, with those keys: a RUNNING tradehub stops the account
/// and starts it at the new tier (decision 0169) — and the reply says so on every run, rehearsal
/// included.
///
/// # `set-exposure`
///
/// It writes `account.max_exposure`, this one account's own exposure ceiling, or clears it with
/// `none`. The runtime applies the TIGHTER of it and the box-wide `policy.account_positions_value_max`, so
/// the figure can only narrow what the box allows. It takes no `--confirm` for `set-tier`'s
/// reason: it is reversible by running it again.
///
/// # What it never does
///
/// It creates no database (`vike-trader secrets init` is the only thing that may), writes
/// and reads no `credential` row's VALUE,
/// and prints no value on any path. The one credential fact it prints is key NAMES, which
/// `vike-trader secrets ls` already prints by an explicit decision.
/// The rows of `venue`'s KEPT list in the project of `settings` (the datahub's `<project>/instruments/<venue>.json`,
/// `vike_catalog::read_kept_list`): what `account set-symbol` reads a name's user name off (decision 0290). None when no
/// project or no list.
fn kept_rows(settings: &std::path::Path, venue: &str) -> Vec<vike_model::Instrument> {
    vike_paths::state_path::instruments_dir_beside(Some(settings))
        .and_then(|dir| vike_catalog::read_kept_list(&dir, venue))
        .map(|list| list.instruments)
        .unwrap_or_default()
}

pub(super) fn run_account(args: &Args, ctx: &Context<'_>) -> CommandResult<()> {
    let action = args.account_action.as_deref().expect("parse refuses `account` with no action");
    let settings = settings_dir_of(ctx.settings_dir, ctx.settings_dir_override);
    let store = vike_secrets::db_path_in(&settings);
    // The handle every read below goes through: the same directory, under the process's scope.
    let credentials = credential_store(ctx.settings_dir, ctx.settings_dir_override, ctx.scope);

    // ⚠ THE STORE IS NAMED BEFORE ANYTHING ELSE, and on the REHEARSAL as much as on the apply —
    // `run_set_book`'s rule, for its reason: a rehearsal on the wrong box (the wrong checkout, an
    // inherited `VIKE_SETTINGS_DIR`, an ssh session one hop from where the operator thinks they
    // are) reads exactly like a rehearsal on the right one.
    println!("store: {}", store.display());

    // The table, and the `Backend::Absent` refusal — asked BEFORE anything is validated, so an
    // unmigrated box is told the one thing it needs rather than being walked through a grammar
    // lesson about a table it does not have.
    let accounts = credentials.accounts().map_err(|e| {
        CliError::failed(format!(
            "{e} — the store is THERE and could not be read, which is a different problem from \
             having none. Nothing was written."
        ))
    })?;
    let rows = match &accounts {
        vike_secrets::AccountRows::Known(rows) => rows,
        vike_secrets::AccountRows::Unanswerable(why) => {
            return Err(CliError::failed(format!(
                "{why} — so there is no account table to edit. NOTHING WAS WRITTEN and no database \
                 was created. The repair is named above; rehearse it first with `--dry-run`."
            )));
        }
    };

    // The LABEL, through `vike_model::accounts::account_keys::AccountLabel::parse` — the AUTHORITY for the
    // grammar. Its `AccountKeyError` names the rule that was broken, which is why this refusal does
    // not restate one. `vike_secrets::normalized_account_label` is the store's own floor under it
    // and refuses the same set (`crates/vike-bridge-core/tests/account_label_spellings.rs`).
    //
    // ⚠ The refusal does NOT echo the token. On this verb the label flag sits beside nothing that
    // carries a secret — but the WIRE verb this shares a store with does, and a message that
    // quoted its argument is the shape `ARGV_VALUE_REFUSAL` exists to refuse. One rule, both
    // surfaces.
    let label: Option<&str> = match (args.label.as_deref(), args.no_label) {
        (Some(raw), _) => {
            let trimmed = raw.trim();
            if let Err(e) = vike_model::accounts::account_keys::AccountLabel::parse(trimmed) {
                return Err(CliError::usage(format!(
                    "--label: {e} Nothing was written, and what you typed is deliberately not \
                     quoted back here."
                )));
            }
            Some(trimmed)
        }
        (None, _) => None,
    };

    // `--max-exposure` is `set-exposure`'s alone. The parser admits it on every `account` action
    // (one guard, `sub != Sub::Account`), so it is refused here rather than dropped: an operator
    // who typed it beside `add` would believe the new row was born capped.
    if args.max_exposure.is_some() && action != "set-exposure" {
        return Err(CliError::usage(format!(
            "`account {action}` does not take --max-exposure: only `account set-exposure --id N \
             --max-exposure <n|none>` writes it. Nothing was written."
        )));
    }

    // `--leverage` is `set-leverage`'s alone, refused beside any other action for the reason above.
    if args.leverage.is_some() && action != "set-leverage" {
        return Err(CliError::usage(format!(
            "`account {action}` does not take --leverage: only `account set-leverage --id N \
             --leverage <x|none>` writes it. Nothing was written."
        )));
    }
    // `--margin-mode` is `set-margin-mode`'s alone, for the same reason.
    if args.margin_mode.is_some() && action != "set-margin-mode" {
        return Err(CliError::usage(
            RefusalCliAccountPlane::MarginModeOnOtherAction {
                action: format!("`account {action}`"),
            }
            .rendered(),
        ));
    }

    // `--tier` and `--venue` on an action that does not read them are refused for the same reason, and the
    // cost of dropping one is a real account: `activate --id 7 --tier demo` on a live row armed it at LIVE,
    // and a running tradehub starts it within a second. (`set-exposure` and `set-leverage` refuse `--tier`
    // in their own arms.)
    if args.tier.is_some()
        && matches!(action, "rename" | "deactivate" | "activate" | "rm" | "copy-credentials")
    {
        return Err(CliError::usage(format!(
            "`account {action}` does not take --tier: an account runs at the tier its row holds, and \
             only `account add` and `account set-tier --id N --tier <tier>` write it. Nothing was \
             written."
        )));
    }
    if args.venue.is_some() && action != "add" {
        return Err(CliError::usage(format!(
            "`account {action}` does not take --venue: --id is the whole address of a row, and only \
             `account add` names a venue. Nothing was written."
        )));
    }
    // The label flags on an action that reads none, for the same reason: `activate --id 7 --label ALT`
    // would read as naming the row or renaming it, and do neither. (`set-tier`, `set-exposure` and
    // `set-leverage` refuse them in their own arms.)
    if (args.label.is_some() || args.no_label)
        && matches!(action, "deactivate" | "activate" | "rm" | "copy-credentials")
    {
        let flag = if args.no_label { "--no-label" } else { "--label" };
        return Err(CliError::usage(format!(
            "`account {action}` does not take {flag}: --id is the whole address of a row, and only \
             `account add` and `account rename` write a label. Nothing was written."
        )));
    }
    // `--confirm` is `rm`'s and `copy-credentials`' typed ceremony, and typed on any other action
    // it reads as one performed.
    if args.confirm.is_some() && action != "rm" && action != "copy-credentials" {
        return Err(CliError::usage(format!(
            "`account {action}` does not take --confirm: only `account rm` and `account \
             copy-credentials` ask for a typed confirm. Nothing was written."
        )));
    }
    // `copy-credentials`' own flags, refused off it by the same rule: `--replace` typed beside
    // another action reads as permission granted, and a `--from-id`/`--to-id` as a copy performed.
    if action != "copy-credentials"
        && (args.from_id.is_some() || args.to_id.is_some() || args.replace)
    {
        return Err(CliError::usage(format!(
            "`account {action}` takes none of --from-id, --to-id or --replace: only `account \
             copy-credentials` reads them. Nothing was written."
        )));
    }
    if action == "copy-credentials" && args.account_id.is_some() {
        return Err(CliError::usage(
            "`account copy-credentials` does not take --id: it names its two rows with --from-id \
             and --to-id, so neither can be read as the other. Nothing was written."
                .to_string(),
        ));
    }

    match action {
        "add" => {
            let Some(venue) = args.venue.as_deref() else {
                return Err(CliError::usage(
                    "`account add` needs --venue: an account belongs to exactly one venue, and \
                     there is no default. `vike-trader account ls` prints the venues this store \
                     already has rows for."
                        .to_string(),
                ));
            };
            // The roster check is here rather than in `parse` so the refusal can PRINT the roster —
            // the same late-validation rule every roster-checked flag here obeys.
            if !vike_model::VENUES.contains(&venue) {
                return Err(CliError::usage(format!(
                    "unknown venue '{venue}'. The roster is: {}",
                    vike_model::VENUES.join(", ")
                )));
            }
            let Some(word) = args.tier.as_deref() else {
                return Err(CliError::usage(tier_missing_message("add")));
            };
            let Ok(tier) = word.parse::<vike_model::AccountTier>() else {
                return Err(CliError::usage(tier_unknown_message("add", word)));
            };
            if args.account_id.is_some() {
                return Err(CliError::usage(
                    "`account add` does not take --id: the id is assigned BY the insert and is \
                     the identity, so a caller naming one is naming a row that already exists. \
                     Nothing was written."
                        .to_string(),
                ));
            }
            if args.label.is_none() && !args.no_label {
                return Err(CliError::usage(
                    "`account add` needs --label LABEL or --no-label. An unlabelled row is the \
                     venue's DEFAULT account, and there may be only one per (venue, tier) — so \
                     which of the two you meant is not a thing this command will guess at. Nothing \
                     was written."
                        .to_string(),
                ));
            }
            println!(
                "would add: venue={venue}  tier={}  label={}",
                tier_with_venue_word(venue, tier),
                label.unwrap_or("(none)")
            );
            if let Some(warning) = paper_tier_warning(venue, tier) {
                println!("{warning}");
            }
            // ⚠ THE SENTENCE THE VERB OWES, on the rehearsal too: a row is born ACTIVE, so the
            // apply below is the arming act itself.
            println!("{}", arming_consequence(venue, tier, "N"));
            if args.dry_run {
                println!(
                    "\nthis was a DRY RUN — nothing was written to {}. Apply it with the same \
                     command without --dry-run.",
                    store.display()
                );
                return Ok(());
            }
            let (done, journal_error) = vike_secrets::edit_account_in(
                &settings,
                vike_secrets::AccountEdit::Create { venue, tier, label },
                account_journal(ctx, ChangeActor::cli("vike-trader")),
            )
            .map_err(|e| CliError::failed(e.to_string()))?;
            report_lifecycle_unrecorded(&done, journal_error);
            let row = done.after.as_ref().expect("a create returns its row");
            println!("\nadded account {} in {}", row.id, store.display());
            println!("{}", arming_consequence(venue, tier, &row.id.to_string()));
            println!(
                "The account holds no credentials yet — `vike-trader secrets set --id {} \
                 <FIELD>` is what puts them there, and until it does a `demo` or `live` account is \
                 not running.",
                row.id
            );
            Ok(())
        }
        "rename" => {
            let id = require_account_id(args, "rename")?;
            let row = require_row(rows, id)?;
            echo_row(&credentials, row);
            if args.label.is_none() && !args.no_label {
                return Err(CliError::usage(
                    "`account rename` needs --label LABEL or --no-label. ⚠ --no-label CLEARS the \
                     label, which is an act with consequences — the account's arming moves with \
                     its label, so whatever addresses the old one stops resolving to this row at \
                     the next restart — and it is not what a forgotten flag does. Nothing was \
                     written."
                        .to_string(),
                ));
            }
            println!(
                "  label: {} -> {}",
                row.label.as_deref().unwrap_or("(none)"),
                label.unwrap_or("(none)")
            );
            // ⚠ The consequences a rehearsal must state, because they land ELSEWHERE and LATER:
            // `crates/vike-tradehub-core/src/node/accounts.rs`'s `unstarted_mount_accounts` and `vike_dukascopy::resolve_account`
            // both address by the label STRING, and the account table's arming is keyed on it, so
            // renaming a row a mount names turns an armed account into a mount HALTED on an account that
            // does not run at the next restart — and the operator who renames and the operator who restarts need not be the
            // same person.
            //
            // ⚠ That failure is an outage only because the writer refuses the second rename
            // (`vike_secrets::StoreErrorKind::AccountLabelGivenUp`): every catch fires on a label that
            // STOPS resolving, and none looks at one that now resolves to a DIFFERENT row.
            // `crates/vike-tradehub/src/server/accounts.rs`'s `Rename` arm carries the sequence.
            if let Some(old) = row.label.as_deref() {
                println!(
                    "  ⚠ this row's arming moves WITH its label: from the next restart a mount or \
                     strategy addressing {} account `{old}` no longer finds it and is REFUSED. \
                     Update whatever addresses it too. `{old}` stays this account's: no other {} \
                     account may take it.",
                    row.venue, row.venue
                );
            }
            if args.dry_run {
                println!(
                    "\nthis was a DRY RUN — nothing was written to {}. Apply it with the same \
                     command without --dry-run.",
                    store.display()
                );
                return Ok(());
            }
            let (done, journal_error) = vike_secrets::edit_account_in(
                &settings,
                vike_secrets::AccountEdit::Rename { id, label },
                account_journal(ctx, ChangeActor::cli("vike-trader")),
            )
            .map_err(|e| CliError::failed(e.to_string()))?;
            report_lifecycle_unrecorded(&done, journal_error);
            if done.changed {
                println!("\nrenamed account {id} in {}", store.display());
            } else {
                println!("\nunchanged — that row already carried this label. Nothing was written.");
            }
            Ok(())
        }
        "set-tier" => {
            let id = require_account_id(args, "set-tier")?;
            let row = require_row(rows, id)?;
            echo_row(&credentials, row);
            // ⚠ The LABEL flags are refused on this action rather than ignored. `parse` admits both
            // on every `account` action (one guard, `sub != Sub::Account`), so an operator who
            // reached for `rename`'s muscle memory and typed `--label` beside `--tier` would have
            // it silently dropped — which is how somebody comes to believe a row was renamed. This
            // verb moves a tier and nothing else; renaming is its own action, and a row cannot be
            // moved and renamed in one transaction because each has its own refusal to make.
            if args.label.is_some() || args.no_label {
                return Err(CliError::usage(
                    "`account set-tier` takes neither --label nor --no-label: it moves the TIER \
                     and nothing else. Rename with `account rename --id N --label LABEL`. Nothing \
                     was written."
                        .to_string(),
                ));
            }
            let Some(word) = args.tier.as_deref() else {
                return Err(CliError::usage(tier_missing_message("set-tier")));
            };
            let Ok(tier) = word.parse::<vike_model::AccountTier>() else {
                return Err(CliError::usage(tier_unknown_message("set-tier", word)));
            };
            println!(
                "  tier: {} -> {}",
                tier_with_venue_word(&row.venue, row.tier),
                tier_with_venue_word(&row.venue, tier)
            );
            if let Some(warning) = paper_tier_warning(&row.venue, tier) {
                println!("  {warning}");
            }
            // ⚠ THE KEYS MOVE WITH THE ROW, stated at the REHEARSAL because the row's key names are
            // on the screen directly above and this is where an operator can read them: they are
            // filed against the row's `id`, and no credential name spells a tier (decision 0156
            // item 6), so a moved row trades its OWN keys at the new tier — on a venue whose
            // network IS the tier (binance's mainnet against its testnet), keys issued for the old
            // network are refused by the new one until they are replaced.
            if done_keys_block(&credentials, id) {
                println!(
                    "\n⚠ this row owns the credential keys listed above, and they MOVE WITH IT: \
                     a running tradehub restarts an active account within a second, and from \
                     then on the account presents them at `{tier}`. Keys a venue \
                     issued for another tier's network are refused there — replace them with \
                     `vike-trader secrets set --id {id} <FIELD>`."
                );
            }
            // ⚠ The consequence that lands ELSEWHERE, and the one an operator must not learn later:
            // the row's tier IS what the mount trades it at while it is active, so moving it moves
            // the account between the paper simulator, the demo network and real money.
            if row.active {
                println!("  {}", arming_consequence(&row.venue, tier, &id.to_string()));
            } else {
                println!(
                    "  this row is INACTIVE, so it trades nothing at any tier — `account activate \
                     --id {id}` is what would arm it at `{tier}`."
                );
            }
            // ⚠ A stated margin leverage does NOT cross onto `live` (the store clears it in the same write,
            // `AccountEdit::SetTier`): at `live` a posted figure is a WRITE to the real account and derives a
            // mainnet lane twin, which nobody stated at `live`. Said on the rehearsal and the apply.
            if tier == vike_model::AccountTier::Live && states_posted_leverage(row) {
                println!(
                    "  ⚠ this row states a margin leverage of {}: a stated leverage does NOT cross \
                     onto `live`, so this move CLEARS it (in the same write). State a live figure on \
                     purpose afterwards with `vike-trader account set-leverage --id {id} \
                     --leverage <x>`.",
                    leverage_text(row.leverage)
                );
            }
            if args.dry_run {
                println!(
                    "\nthis was a DRY RUN — nothing was written to {}. Apply it with the same \
                     command without --dry-run.",
                    store.display()
                );
                return Ok(());
            }
            let (done, journal_error) = vike_secrets::edit_account_in(
                &settings,
                vike_secrets::AccountEdit::SetTier { id, tier },
                account_journal(ctx, ChangeActor::cli("vike-trader")),
            )
            .map_err(|e| CliError::failed(e.to_string()))?;
            report_lifecycle_unrecorded(&done, journal_error);
            if done.changed {
                println!("\nmoved account {id} to tier {tier} in {}", store.display());
                // The write cleared a figure the row stated (the store's rule, above): say so in the reply.
                if let (Some(was), Some(now)) = (&done.before, &done.after)
                    && was.leverage.is_some()
                    && now.leverage.is_none()
                {
                    println!(
                        "⚠ this row's stated leverage ({}) was CLEARED by the move: the account \
                         states none at `live`, so no figure is written to the venue account. State \
                         one on purpose with `vike-trader account set-leverage --id {id} \
                         --leverage <x>`.",
                        leverage_text(was.leverage)
                    );
                }
            } else {
                println!("\nunchanged — that row was already at this tier. Nothing was written.");
            }
            Ok(())
        }
        "set-exposure" => {
            let id = require_account_id(args, "set-exposure")?;
            let row = require_row(rows, id)?;
            echo_row(&credentials, row);
            // ⚠ The tier and label flags are refused rather than ignored, for `set-tier`'s reason:
            // a flag typed beside this action and silently dropped is how somebody comes to
            // believe a row was moved or renamed as well.
            if args.label.is_some() || args.no_label || args.tier.is_some() {
                return Err(CliError::usage(
                    "`account set-exposure` takes none of --tier, --label or --no-label: it writes \
                     the account's exposure ceiling and nothing else. Nothing was written."
                        .to_string(),
                ));
            }
            let Some(raw) = args.max_exposure.as_deref() else {
                return Err(CliError::usage(max_exposure_missing_message()));
            };
            let max_exposure = parse_max_exposure(raw).map_err(CliError::usage)?;
            println!(
                "  max_exposure: {} -> {}",
                exposure_text(row.max_exposure),
                exposure_text(max_exposure)
            );
            // The consequence that lands ELSEWHERE: the mount applies the TIGHTER of this figure
            // and the box-wide one, and reads both once, at boot.
            println!(
                "  the runtime applies the tighter of this figure and the box-wide \
                 policy.account_positions_value_max, from the next restart. A RUNNING daemon keeps the \
                 figure it booted with."
            );
            if args.dry_run {
                println!(
                    "\nthis was a DRY RUN — nothing was written to {}. Apply it with the same \
                     command without --dry-run.",
                    store.display()
                );
                return Ok(());
            }
            let (done, journal_error) = vike_secrets::edit_account_in(
                &settings,
                vike_secrets::AccountEdit::SetMaxExposure { id, max_exposure },
                account_journal(ctx, ChangeActor::cli("vike-trader")),
            )
            .map_err(|e| CliError::failed(e.to_string()))?;
            report_lifecycle_unrecorded(&done, journal_error);
            if done.changed {
                println!(
                    "\nset account {id}'s max_exposure to {} in {}",
                    exposure_text(max_exposure),
                    store.display()
                );
            } else {
                println!(
                    "\nunchanged — that row already carried this max_exposure. Nothing was written."
                );
            }
            Ok(())
        }
        "set-leverage" => {
            let id = require_account_id(args, "set-leverage")?;
            let row = require_row(rows, id)?;
            echo_row(&credentials, row);
            if args.label.is_some()
                || args.no_label
                || args.tier.is_some()
                || args.max_exposure.is_some()
            {
                return Err(CliError::usage(
                    "`account set-leverage` takes none of --tier, --label, --no-label or \
                     --max-exposure: it writes the account's leverage and nothing else. Nothing \
                     was written."
                        .to_string(),
                ));
            }
            let Some(raw) = args.leverage.as_deref() else {
                return Err(CliError::usage(leverage_missing_message()));
            };
            let leverage = parse_leverage(raw).map_err(CliError::usage)?;
            // ⚠ A figure on a venue the platform cannot confirm it against is REFUSED, never stored to be
            // ignored later (decision 0181); clearing one is always allowed.
            // The table also decides the tier (a `live` row of a demo-only venue) and whether the
            // venue takes a fraction (decision 0182); deribit has its own sentence. At `live` only the DEFAULT
            // row of a lane-twin venue takes one (the owner opened the twin only): a labelled live row is refused.
            if let Some(figure) = leverage
                && let Some(why) = vike_venues::row_leverage_refusal(
                    &row.venue,
                    row.tier,
                    row.label.as_deref(),
                    figure.get(),
                )
            {
                return Err(CliError::usage(format!(
                    "`account set-leverage` is not available for account {id}: {why}. Nothing was \
                     written."
                )));
            }
            println!("  leverage: {} -> {}", leverage_text(row.leverage), leverage_text(leverage));
            // The consequence that lands ELSEWHERE, said on the rehearsal as well as the apply.
            println!(
                "  the account's engine sizes its orders against this figure from its NEXT \
                 START (a RUNNING engine keeps the margin rate it started with): deactivate then \
                 activate the account to apply it, with no restart (decision 0169). The venue is \
                 asked at that start: a figure above what it lets the account use is NOT applied \
                 and the engine stays at 1x, with the reason in the tradehub's log. It moves no \
                 exposure cap."
            );
            // The one place the venue's own account IS changed: the venues whose bridge POSTs a
            // leverage at its start post THIS figure (floored to a whole number and lowered by
            // `policy.leverage_max` and the run profile's `[risk] leverage_max`) instead of the
            // run profile's number or the venue default.
            if vike_venues::leverage_venue(&row.venue)
                .is_some_and(|v| v.means == vike_venues::LeverageMeans::Posted)
                && leverage.is_some()
            {
                println!(
                    "  ⚠ {} is a venue whose bridge POSTS the account's leverage at its start: at \
                     that start the venue account is set to this figure (once, for the mounted \
                     symbol only, and never under an open position at another leverage), instead \
                     of the run profile's number or the default 2x. A figure the venue does not \
                     then hold exactly is NOT applied and the engine stays at 1x. `none` clears the \
                     figure, and the NEXT start posts the profile/default number again.",
                    row.venue
                );
                // A `live` row is MAINNET: say what stating the figure sets in motion, as plainly as
                // the rehearsal can (the owner's consent is this very command).
                for line in live_leverage_lines(&row.venue, row.label.is_none(), row.tier) {
                    println!("{line}");
                }
            } else {
                println!("  the venue's own leverage on the account is not changed.");
            }
            if args.dry_run {
                println!(
                    "\nthis was a DRY RUN — nothing was written to {}. Apply it with the same \
                     command without --dry-run.",
                    store.display()
                );
                return Ok(());
            }
            let (done, journal_error) = vike_secrets::edit_account_in(
                &settings,
                vike_secrets::AccountEdit::SetLeverage { id, leverage },
                account_journal(ctx, ChangeActor::cli("vike-trader")),
            )
            .map_err(|e| CliError::failed(e.to_string()))?;
            report_lifecycle_unrecorded(&done, journal_error);
            if done.changed {
                println!(
                    "\nset account {id}'s leverage to {} in {}",
                    leverage_text(leverage),
                    store.display()
                );
            } else {
                println!(
                    "\nunchanged — that row already carried this leverage. Nothing was written."
                );
            }
            Ok(())
        }
        "set-margin-mode" => {
            let id = require_account_id(args, "set-margin-mode")?;
            let row = require_row(rows, id)?;
            echo_row(&credentials, row);
            if args.label.is_some()
                || args.no_label
                || args.tier.is_some()
                || args.max_exposure.is_some()
                || args.leverage.is_some()
            {
                return Err(CliError::usage(
                    RefusalCliAccountPlane::MarginModeTakesNoOther.rendered(),
                ));
            }
            let Some(raw) = args.margin_mode.as_deref() else {
                return Err(CliError::usage(RefusalCliAccountPlane::MarginModeMissing.rendered()));
            };
            let margin_mode = parse_margin_mode(raw).map_err(|r| CliError::usage(r.rendered()))?;
            println!(
                "  margin_mode: {} -> {}",
                margin_mode_text(row.margin_mode),
                margin_mode_text(margin_mode)
            );
            println!("{}", margin_mode_consequence(row));
            if args.dry_run {
                println!(
                    "\nthis was a DRY RUN — nothing was written to {}. Apply it with the same \
                     command without --dry-run.",
                    store.display()
                );
                return Ok(());
            }
            let (done, journal_error) = vike_secrets::edit_account_in(
                &settings,
                vike_secrets::AccountEdit::SetMarginMode { id, margin_mode },
                account_journal(ctx, ChangeActor::cli("vike-trader")),
            )
            .map_err(|e| CliError::failed(e.to_string()))?;
            report_lifecycle_unrecorded(&done, journal_error);
            if done.changed {
                println!(
                    "\nset account {id}'s margin_mode to {} in {}",
                    margin_mode_text(margin_mode),
                    store.display()
                );
            } else {
                println!(
                    "\nunchanged — that row already carried this margin_mode. Nothing was written."
                );
            }
            Ok(())
        }
        "set-symbol" => {
            let id = require_account_id(args, "set-symbol")?;
            let row = require_row(rows, id)?;
            echo_row(&credentials, row);
            if args.label.is_some()
                || args.no_label
                || args.tier.is_some()
                || args.max_exposure.is_some()
            {
                return Err(CliError::usage(
                    "`account set-symbol` takes none of --tier, --label, --no-label or \
                     --max-exposure: it writes the account's symbol and nothing else. Nothing was \
                     written."
                        .to_string(),
                ));
            }
            let Some(raw) = args.account_symbol.as_deref() else {
                return Err(CliError::usage(symbol_missing_message()));
            };
            // Refused on the rehearsal too, by name; clearing is always allowed.
            let kept = kept_rows(&settings, &row.venue);
            let symbol = match parse_symbol(raw).map_err(CliError::usage)? {
                None => None,
                Some(typed) => Some(stated_symbol(row, &typed, &kept).map_err(|why| {
                    CliError::usage(format!(
                        "`account set-symbol` is not available for account {id}: {why}. Nothing \
                         was written."
                    ))
                })?),
            };
            println!(
                "  symbol: {} -> {}",
                symbol_text(row.symbol.as_deref()),
                symbol_text(symbol.as_deref())
            );
            // The consequences that land ELSEWHERE, said on the rehearsal as well as the apply.
            println!(
                "  the account's engine is mounted on this symbol from its NEXT START (a strategy mount \
                 that names a labelled account still decides): an account that did not run for want of \
                 a symbol is started by a running tradehub once the row is written, and activating the \
                 row, or deactivating then activating it, starts it with no restart (decision 0169). A \
                 RUNNING engine keeps the symbol it started on. With no symbol the account does NOT RUN. \
                 The venue's own instrument row is read at that start: a name the venue does not list \
                 does not trade."
            );
            // The kept row states the margining a user name (`BTCUSD.P`) does not (decision 0290).
            if let Some(s) = symbol.as_deref()
                && let Some(coin) = vike_catalog::kept_row_of_user_name(&kept, &row.venue, s)
                    .ok()
                    .and_then(|kept_row| kept_row.contract.settle_coin_if_inverse())
            {
                println!(
                    "  `{s}` reads as a coin-margined (INVERSE) contract: the engine keeps its books in \
                     {coin} and holds {coin} contracts only (decision 0258)."
                );
            }
            if args.dry_run {
                println!(
                    "\nthis was a DRY RUN — nothing was written to {}. Apply it with the same \
                     command without --dry-run.",
                    store.display()
                );
                return Ok(());
            }
            let (done, journal_error) = vike_secrets::edit_account_in(
                &settings,
                vike_secrets::AccountEdit::SetSymbol { id, symbol: symbol.as_deref() },
                account_journal(ctx, ChangeActor::cli("vike-trader")),
            )
            .map_err(|e| CliError::failed(e.to_string()))?;
            report_lifecycle_unrecorded(&done, journal_error);
            if done.changed {
                println!(
                    "\nset account {id}'s symbol to {} in {}",
                    symbol_text(symbol.as_deref()),
                    store.display()
                );
            } else {
                println!(
                    "\nunchanged — that row already carried this symbol. Nothing was written."
                );
            }
            Ok(())
        }
        "set-fact" => {
            let id = require_account_id(args, "set-fact")?;
            let row = require_row(rows, id)?;
            echo_row(&credentials, row);
            if args.label.is_some()
                || args.no_label
                || args.tier.is_some()
                || args.max_exposure.is_some()
            {
                return Err(CliError::usage(
                    "`account set-fact` takes none of --tier, --label, --no-label or \
                     --max-exposure: it writes one fact of the account and nothing else. Nothing was \
                     written."
                        .to_string(),
                ));
            }
            let (Some(word), Some(raw)) =
                (args.account_fact.as_deref(), args.account_fact_value.as_deref())
            else {
                return Err(CliError::usage(fact_missing_message()));
            };
            let Some(fact) = vike_secrets::AccountFact::parse(word) else {
                return Err(CliError::usage(format!(
                    "`{word}` is no account fact: one of {}. Nothing was written.",
                    fact_words()
                )));
            };
            let value = parse_fact_value(raw).map_err(CliError::usage)?;
            println!(
                "  {}: {} -> {}",
                fact.as_str(),
                fact_text(row.fact(fact)),
                fact_text(value.as_deref())
            );
            println!(
                "  read at the account's NEXT START (a lane twin's symbol: the start of the twin its row \
                 derives); a RUNNING engine keeps what it started with."
            );
            if args.dry_run {
                println!(
                    "\nthis was a DRY RUN — nothing was written to {}. Apply it with the same \
                     command without --dry-run.",
                    store.display()
                );
                return Ok(());
            }
            let (done, journal_error) = vike_secrets::edit_account_in(
                &settings,
                vike_secrets::AccountEdit::SetFact { id, fact, value: value.as_deref() },
                account_journal(ctx, ChangeActor::cli("vike-trader")),
            )
            .map_err(|e| CliError::failed(e.to_string()))?;
            report_lifecycle_unrecorded(&done, journal_error);
            if done.changed {
                println!(
                    "\nset account {id}'s {} to {} in {}",
                    fact.as_str(),
                    fact_text(value.as_deref()),
                    store.display()
                );
            } else {
                println!("\nunchanged — that row already stated this. Nothing was written.");
            }
            Ok(())
        }
        verb @ ("deactivate" | "activate") => {
            let id = require_account_id(args, verb)?;
            let row = require_row(rows, id)?;
            echo_row(&credentials, row);
            let active = verb == "activate";
            // ⚠ Activating IS arming: said on the rehearsal as well as the apply.
            if active {
                println!("  {}", arming_consequence(&row.venue, row.tier, &id.to_string()));
                // A `live` row that STATES a posted leverage (a hand edit of the store, or a figure stated
                // before the row was moved) is armed with a WRITE to the real account: said here too.
                if row.tier == vike_model::AccountTier::Live && states_posted_leverage(row) {
                    println!(
                        "  ⚠⚠ this row STATES a margin leverage of {}.",
                        leverage_text(row.leverage)
                    );
                    for line in live_leverage_lines(&row.venue, row.label.is_none(), row.tier) {
                        println!("{line}");
                    }
                }
            }
            if args.dry_run {
                println!(
                    "\nwould set active={} on account {id}.\nthis was a DRY RUN — nothing was \
                     written to {}.",
                    if active { "yes" } else { "no" },
                    store.display()
                );
                return Ok(());
            }
            let (done, journal_error) = vike_secrets::edit_account_in(
                &settings,
                vike_secrets::AccountEdit::SetActive { id, active },
                account_journal(ctx, ChangeActor::cli("vike-trader")),
            )
            .map_err(|e| CliError::failed(e.to_string()))?;
            report_lifecycle_unrecorded(&done, journal_error);
            if !done.changed {
                println!("\nunchanged — that row was already {verb}d. Nothing was written.");
                return Ok(());
            }
            println!("\n{verb}d account {id} in {}", store.display());
            if !active {
                // ⚠ The two residuals `AccountEdit::SetActive`'s own doc names, said to the
                // operator rather than left in a doc comment they are not reading.
                println!(
                    "⚠ a RUNNING tradehub stops this account within a second, with no restart \
                     (decision 0169): its resting orders are cancelled and its session closes. It \
                     does NOT close a position it holds: if there is one, close it first (`vike-trader \
                     trade`, then `close-all {}/{}`) and deactivate after.",
                    row.venue,
                    row.label.as_deref().unwrap_or("DEFAULT")
                );
                println!(
                    "⚠ the row and its credential keys are still there — that is what makes this \
                     reversible (`account activate --id {id}`), and it is why this is the act to \
                     reach for rather than `rm`."
                );
            }
            Ok(())
        }
        "rm" => {
            let id = require_account_id(args, "rm")?;
            let row = require_row(rows, id)?;
            echo_row(&credentials, row);
            // ⚠ THE CEREMONY, server-side-shaped: `apply_set_setting`'s policy contract verbatim.
            // Missing and mismatched get DISTINCT messages, each naming the expected spelling, and
            // nothing pre-fills it — the friction IS the protection.
            match args.confirm.as_deref() {
                None => {
                    return Err(CliError::usage(format!(
                        "`account rm` DELETES a row — a typed confirm is required: re-send \
                         with --confirm {id}. (Deactivating is the reversible act and the one to \
                         reach for: `vike-trader account deactivate --id {id}`.)"
                    )));
                }
                Some(c) if c.trim() != id.to_string() => {
                    return Err(CliError::usage(format!(
                        "confirm mismatch: --confirm must equal the exact id being removed \
                         ({id}) — nothing was written."
                    )));
                }
                Some(_) => {}
            }
            if args.dry_run {
                if done_keys_block(&credentials, id) {
                    println!(
                        "\n⚠ the apply would be REFUSED: this row still owns live credential keys \
                         (listed above). DEACTIVATE this account instead — deleting the keys \
                         (`secrets rm`) RETIRES their rows, and a retired row still names this \
                         account."
                    );
                } else {
                    println!(
                        "\nthe apply would DELETE account {id}, unless RETIRED credential rows \
                         (a `secrets rm` keeps them as evidence) still name it — the apply \
                         refuses then, naming them. This cannot be undone."
                    );
                }
                println!("this was a DRY RUN — nothing was written to {}.", store.display());
                return Ok(());
            }
            let (done, journal_error) = vike_secrets::edit_account_in(
                &settings,
                vike_secrets::AccountEdit::Remove { id },
                account_journal(ctx, ChangeActor::cli("vike-trader")),
            )
            .map_err(|e| CliError::failed(e.to_string()))?;
            report_lifecycle_unrecorded(&done, journal_error);
            println!("\nremoved account {id} from {}", store.display());
            Ok(())
        }
        "copy-credentials" => {
            copy_credentials::run_copy_credentials(args, ctx, rows, &credentials, &settings, &store)
        }
        other => Err(CliError::usage(format!(
            "unknown `account` action '{other}'.\n{}",
            account_action_missing()
        ))),
    }
}
