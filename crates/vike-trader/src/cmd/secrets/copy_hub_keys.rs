//! `vike-trader secrets copy-hub-keys --from-settings-dir DIR [--only datahub|gatewayhub]
//! [--dry-run] [--replace]` — COPY the daemons' hub keys out of ANOTHER project's settings database
//! into this one.
//!
//! # Why it exists
//!
//! A daemon's hub key (a `vike_venues::credential_keys::PLATFORM_KEYS` name that is not one of its
//! `RETIRED_HUB_KEYS`: the gatewayhub's HMAC pair, its `Trade` and `Admin` keys and the datahub's
//! strategy-lane key; `--only` selects the keys a SERVICE verifies) authenticates every client daemon
//! of a service by being held IDENTICALLY on both sides.
//! ⚠ The names decision 0288 RETIRED (`vike_venues::credential_keys::RETIRED_HUB_KEYS`, the shared keys a
//! PERSON once dialled with) are never copied: a row a source still holds under one is read by nothing,
//! and copying it would write a dead row. `--only tradehub` is refused for the same reason:
//! the tradehub verifies no hub key of its own now, and the keys it HOLDS as a client are filed under
//! the service that verifies them. Until this verb there was one way to put one into a box's store: a
//! setup verb, each of which MINTED a fresh key — so re-homing a service onto a new project, or giving a second box on the
//! same host the pair the first already serves with, broke every client holding the old key.
//! `secrets set` refuses node names on
//! purpose (`docs/decisions/0051-node-keys-live-in-their-own-store.md`; a hand-pasted 256-bit key
//! that is truncated fails as an opaque auth denial), and the credential FILE store a key used to be
//! carried in by hand was removed on 2026-10-07. This verb is the copy that touches no human hand:
//! database to database, in-process.
//!
//! # The fence, and which test holds each part
//!
//! * **NO FILES.** The input is a settings DIRECTORY holding its store (`rows/settings.db` and
//!   `db/keys.db`, or `db/vike.db` before the split), and nothing else is
//!   read; no key file, export or dump is written anywhere, and stdout carries names and counts.
//! * **The SOURCE is opened READ-ONLY** — `vike_secrets::CredentialStore::hub_keys` on a handle
//!   over the source directory, whose open is `SQLITE_OPEN_READ_ONLY` and creates nothing. The
//!   ABSENT-source refusal is that handle's own `Source::None` answer (one `is_file` probe, the
//!   backend decision every reader and writer shares), and neither the probe nor the read can
//!   create the source: `crates/vike-trader/tests/cli_verbs/secrets_cli/copy_hub_keys.rs`'s
//!   `a_missing_source_is_refused_loudly_and_nothing_is_created_there` goes red the moment either
//!   could write.
//! * **It reads ONLY hub-key rows, and hands on only the names it may copy** — the `hub_key`
//!   table, narrowed to [`selected_names`] by the read's own predicate, so a venue credential never
//!   enters this process. ⚠ The narrowing is a FILTER over the `hub_key` table rather than a bound
//!   statement (`vike_secrets` offers no scoped hub-key read), so under `--only` the other
//!   service's hub-key rows are selected and dropped before the map is returned. Decision 0051's
//!   NAMESPACE holds on both sides: node table in, node table out.
//! * **A source it cannot read is an ERROR, never "no keys"** — a missing database, a foreign
//!   schema, a database without a `hub_key` table each refuse, naming the path.
//! * **The source cannot be the destination** ([`same_store`]).
//! * **The write is the hub-key writer `backend mint-missing` / `gatewayhub setup` already use** —
//!   `vike_secrets::save_credentials_to_store` into `Table::HubKey`, one call, one transaction, so
//!   a pair is never half-copied. An ABSENT destination store is refused (the shared `open_store`).
//! * **A DIFFERENT value already held is REFUSED, naming the names** ([`Fate::Differs`]); `--replace`
//!   is the operator saying the ROTATION is intended. An identical value is a no-op.
//! * **No VALUE is printed, logged, journalled or errored with** — not even a prefix, and not the
//!   non-reversible `key_id` either: the owner's order for this verb is names and counts only.
//! * **Journalled** — one `credential_write`, `Actor::cli`, the key NAMES written.
//! * **CLI only**: no MCP tool reaches it (`crates/vike-mcp/src/tests/credential_fence.rs`'s
//!   `the_mcp_surface_advertises_no_credential_writer` holds a needle for this module's entry).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use super::{Args, Context, settings_dir_of};
use crate::exit::{CliError, CommandResult};

/// What happens to ONE hub key name. PURE data, so the whole decision is unit-tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fate {
    /// The destination holds no value under this name: the source's is written.
    Add,
    /// The destination holds the SAME value (compared trimmed — the servers trim what they read):
    /// nothing is written.
    Same,
    /// The destination holds a DIFFERENT value. Refused without `--replace`; with it, written.
    Differs,
    /// The source holds no value under this name: nothing to copy.
    AbsentInSource,
}

/// `copy-hub-keys` itself. The ORDER is the argument: every refusal that can be decided before
/// the source is read is, the source is read before anything is written, and the write is one call.
pub(super) fn run_copy_hub_keys(args: &Args, ctx: &Context<'_>) -> CommandResult<()> {
    let from = args
        .from_settings_dir
        .as_deref()
        .expect("parse refuses `copy-hub-keys` with no --from-settings-dir");
    let names = selected_names(args.only.as_deref()).map_err(CliError::usage)?;

    // 1. The DESTINATION — this project's store, which must exist: absent is refused, unreadable is
    //    an error, by the same `open_store` every hub-key writer asks.
    let dir = settings_dir_of(ctx.settings_dir, ctx.settings_dir_override);
    let destination_db = vike_secrets::db_path_in(&dir);
    let held = crate::cmd::backend::open_store(&dir, ctx.scope)?;

    // 2. The SOURCE — a directory, never a file, and never this project's own store.
    let source_dir = PathBuf::from(from);
    if !source_dir.is_dir() {
        return Err(CliError::failed(format!(
            "--from-settings-dir {} is not a directory. It names the SOURCE project's settings \
             DIRECTORY (`<project>/settings`, the one holding rows/settings.db and db/keys.db, or \
             db/vike.db before the split) — a database is read \
             from it and nothing else; no key file is ever an input. Nothing was written.",
            source_dir.display()
        )));
    }
    let source_db = vike_secrets::db_path_in(&source_dir);
    if same_store(&source_db, &destination_db) {
        return Err(CliError::failed(format!(
            "--from-settings-dir names THIS project's own store ({}) — the source and the \
             destination are the same database, so there is nothing to copy. Nothing was written.",
            destination_db.display()
        )));
    }

    // 3. Read the source: read-only, hub_key table only, the selected names only.
    let source = read_source(&source_dir, &names)?;
    if source.values().all(|v| v.trim().is_empty()) {
        return Err(CliError::failed(format!(
            "the source store {} holds none of the hub keys asked for ({}) — nothing to copy. \
             Nothing was written.",
            source_db.display(),
            names.join(", ")
        )));
    }

    // 4. Decide, purely.
    let steps = plan(&names, &source, &held);
    let differs: Vec<&str> =
        steps.iter().filter(|(_, f)| *f == Fate::Differs).map(|(n, _)| *n).collect();
    let would_write = |f: Fate| f == Fate::Add || (f == Fate::Differs && args.replace);

    // A run about to be REFUSED writes nothing, so its per-name lines are worded as a rehearsal's
    // ("would be added") — a line reading "added" above a refusal would claim a write that did not
    // happen.
    let refusing = !differs.is_empty() && !args.replace;
    // The files the hub keys are in (`keys.db` on a split store), both stores read by now.
    let hub_file =
        |db: &Path| vike_secrets::hub_key_file_of(db).map_err(|e| CliError::failed(e.to_string()));
    println!(
        "copy-hub-keys: {} -> {}",
        hub_file(&source_db)?.display(),
        hub_file(&destination_db)?.display()
    );
    for (name, fate) in &steps {
        println!("  {name}  {}", fate_word(*fate, args.replace, args.dry_run || refusing));
    }
    if !differs.is_empty() && !args.replace {
        return Err(CliError::failed(differs_refusal(&differs, &destination_db)));
    }
    println!("{}", summary(&steps, args.replace, args.dry_run));
    if args.dry_run {
        println!("--dry-run: nothing was written");
        return Ok(());
    }

    let updates: Vec<(String, String)> = steps
        .iter()
        .filter(|(_, f)| would_write(*f))
        .filter_map(|(n, _)| source.get(*n).map(|v| ((*n).to_string(), v.clone())))
        .collect();
    if updates.is_empty() {
        // Every key the source holds is already here, identically. Nothing changed, so nothing is
        // journalled — the ledger records changes, not visits.
        return Ok(());
    }

    // 5. The write — the hub-key writer `backend mint-missing` and `gatewayhub setup` call, one call so the
    //    copy lands whole or not at all.
    //    The writer also records it: ONE `credential_write`, `Actor::cli`, the key NAMES written —
    //    `venue` and `tier` empty, because a hub key belongs to no venue (the cells `crate::cmd::
    //    node`'s writers fill the same way). A ledger failure does not fail the call: the keys ARE
    //    written, and it comes back as data for the line below.
    let (_landed, journal_error) = vike_secrets::save_credentials_to_store(
        &dir,
        vike_secrets::StoreTable::HubKey,
        &updates,
        // `Add`: the destination may not hold the name yet. A hub key has no account and no
        // classification (decision 0051) — the same intent `backend mint-missing` passes.
        vike_secrets::CredentialUpsertIntent::Add,
        crate::cmd::backend::hub_key_journal(ctx.now_ms),
    )
    .map_err(|e| CliError::failed(format!("could not write {}: {e}", destination_db.display())))?;
    if let Some(e) = journal_error {
        eprintln!(
            "vike-trader secrets: ⚠ the hub keys were copied, but the change journal in {} could not \
             record the write: {}",
            e.dir.display(),
            e.source
        );
    }
    println!(
        "restart the service whose keys moved: a running vike-tradehub / vike-datahub / \
         vike-gatewayhub keeps the keys it booted with"
    );
    Ok(())
}

/// The hub key NAMES this run may copy: every live [`vike_venues::credential_keys::PLATFORM_KEYS`]
/// entry (never a retired one), or one service's when `--only` names it. Taken from the table, never
/// spelled here — the table is what every hub-key writer validates against.
pub(super) fn selected_names(only: Option<&str>) -> Result<Vec<&'static str>, String> {
    use vike_venues::credential_keys::{
        DATAHUB_SERVICE, GATEWAYHUB_SERVICE, PLATFORM_KEYS, platform_key_service,
    };
    let service = match only {
        None => None,
        // Refused BY NAME, never as an unknown word: a script that copied the tradehub's pair learns why.
        Some("tradehub") => {
            return Err(
                "--only tradehub copies nothing since decision 0288: the tradehub verifies \
                 no hub key of its own (a person signs with its own device key, on the \
                 server's access list), and the keys a tradehub HOLDS as a client are \
                 filed under the service that verifies them — `--only gatewayhub` (its \
                 order-scope key) and `--only datahub` (the strategy-lane key). Nothing \
                 was written."
                    .to_string(),
            );
        }
        Some("datahub") => Some(DATAHUB_SERVICE),
        Some("gatewayhub") => Some(GATEWAYHUB_SERVICE),
        Some(other) => {
            return Err(format!(
                "--only takes `datahub` or `gatewayhub` (the service whose hub keys to copy), not \
                 '{other}'"
            ));
        }
    };
    Ok(PLATFORM_KEYS
        .iter()
        .copied()
        .filter(|k| !vike_venues::credential_keys::is_retired_hub_key(k))
        .filter(|k| service.is_none_or(|s| platform_key_service(k) == Some(s)))
        .collect())
}

/// Read the selected hub keys out of the SOURCE database — read-only, `hub_key` only, narrowed to
/// `names`.
///
/// Through the one store handle, `vike_secrets::CredentialStore::hub_keys`, opened over the SOURCE
/// settings directory under `CredentialScope::Full` (the source is another project's store, read for
/// its hub keys alone, and no hub-key name carries a live token). Its predicate is `names`, so the
/// map that comes back holds those names and no other.
///
/// ⚠ An ABSENT source is the handle's own answer — `Source::None`, from the same one-`is_file`
/// backend probe every read and writer in the workspace asks — and is named as absent here. Neither
/// the probe nor the read can bring a database into existence: the read's open is read-only and
/// creates nothing, which `a_missing_source_is_refused_loudly_and_nothing_is_created_there` holds.
fn read_source(
    source_dir: &Path,
    names: &[&'static str],
) -> CommandResult<BTreeMap<String, String>> {
    let source_db = vike_secrets::db_path_in(source_dir);
    let source = vike_secrets::CredentialStore::open(
        Some(vike_secrets::StoreLocation::new(source_dir)),
        vike_secrets::CredentialScope::Full,
    );
    match source.hub_keys(|n| names.contains(&n)) {
        Ok(r) if matches!(r.source, vike_secrets::CredentialSource::None) => {
            Err(CliError::failed(format!(
                "no settings database in {} (neither rows/settings.db nor db/vike.db) — \
             --from-settings-dir must name a settings directory holding rows/settings.db and \
             db/keys.db, or db/vike.db before the split. Nothing was read and nothing was written.",
                source_dir.display()
            )))
        }
        Ok(r) => Ok(r.secrets.into_map().into_iter().collect()),
        Err(e) => Err(CliError::failed(format!(
            "the source {} could not be read as a settings store with a hub_key table: {e}. That \
             is a store this verb cannot read, not a store with no keys. Nothing was written.",
            source_db.display()
        ))),
    }
}

/// Is `a` the same database file as `b`? Both are canonicalized, so a relative path, a `..` or a
/// symlink into this project's own settings directory is still recognised. A path that does not
/// resolve is not the destination (which exists — `open_store` already said so).
pub(super) fn same_store(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// What happens to each selected name. PURE — values are compared here and never leave.
pub(super) fn plan(
    names: &[&'static str],
    source: &BTreeMap<String, String>,
    held: &HashMap<String, String>,
) -> Vec<(&'static str, Fate)> {
    names
        .iter()
        .map(|name| {
            let src = source.get(*name).map(|v| v.trim()).filter(|v| !v.is_empty());
            let dst = held.get(*name).map(|v| v.trim()).filter(|v| !v.is_empty());
            let fate = match (src, dst) {
                (None, _) => Fate::AbsentInSource,
                (Some(_), None) => Fate::Add,
                (Some(s), Some(d)) if s == d => Fate::Same,
                (Some(_), Some(_)) => Fate::Differs,
            };
            (*name, fate)
        })
        .collect()
}

/// The word printed beside a name. Names only — a fate is a fact about two values, never one.
fn fate_word(fate: Fate, replace: bool, dry_run: bool) -> &'static str {
    match (fate, replace, dry_run) {
        (Fate::Add, _, false) => "added",
        (Fate::Add, _, true) => "would be added",
        (Fate::Same, _, _) => "unchanged (already identical)",
        (Fate::Differs, true, false) => "REPLACED (rotated for every client)",
        (Fate::Differs, true, true) => "would be REPLACED (rotated for every client)",
        (Fate::Differs, false, _) => "DIFFERS — refused without --replace",
        (Fate::AbsentInSource, _, _) => "not in the source (skipped)",
    }
}

/// The count line. Counts only.
fn summary(steps: &[(&'static str, Fate)], replace: bool, dry_run: bool) -> String {
    let count = |f: Fate| steps.iter().filter(|(_, x)| *x == f).count();
    let replaced = if replace { count(Fate::Differs) } else { 0 };
    format!(
        "{}{} added, {replaced} replaced, {} unchanged, {} not in the source",
        if dry_run { "would copy: " } else { "copied: " },
        count(Fate::Add),
        count(Fate::Same),
        count(Fate::AbsentInSource)
    )
}

/// The refusal for a destination holding a DIFFERENT value. PURE; names only.
pub(super) fn differs_refusal(differs: &[&str], destination_db: &Path) -> String {
    format!(
        "{} already in {} with a DIFFERENT value than the source — refusing to replace {} \
         without --replace. Replacing a hub key ROTATES it: every client of that service still \
         holding the old key stops authenticating once the server restarts. Nothing was written.",
        differs.join(" and "),
        destination_db.display(),
        if differs.len() == 1 { "it" } else { "them" }
    )
}
