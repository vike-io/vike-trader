//! `vike-backend catalog` — **list a CREDENTIALED venue's instruments with the operator's OWN
//! credentials, on the operator's OWN box.**
//! `docs/decisions/0066-the-venue-catalog-is-on-by-default-and-the-switch-is-its-refusal.md`,
//! decision 9.
//!
//! ```text
//! vike-backend catalog refresh <venue>
//! vike-backend catalog list
//! ```
//!
//! # The problem this closes, and the two routes that were open
//!
//! alpaca, oanda and ctrader are refused from a datahub's provider table BY CONSTRUCTION — 0062's
//! decision 3: listing them means authenticating as the OPERATOR, a rate limit bounds spending a
//! public budget and nothing bounds spending an identity. So the Data Manager's Instruments row for
//! those three carried a sentence and no control, and until 0066 that sentence ended there. An
//! operator who HELD the keys was being told nothing could be done.
//!
//! **This is a different ACTOR, not a wider server.** The person who owns the identity spends it,
//! on their own box, on their own command. The route where their own datahub does the fetch is
//! REFUSED by that record (0062 made decision 3 a property of what the table can CONTAIN "not as a
//! runtime check that could be relaxed by configuration", and *it is the operator's own server* is
//! exactly such a relaxation), and so is a wire verb of any shape — a client causing a server to
//! authenticate is the hazard, whoever the client is.
//!
//! # ⚠ Where the fetch runs now (wave 2, W11; decision 0164)
//!
//! The venue bridges, and with them the operator's credentials, are the gatewayhub's: this command
//! no longer reads a credential or builds a provider. It ASKS the gatewayhub, on the operator's own
//! box and over the operator's own client keys: `CredentialPresence` (is the credential stored?, a
//! word) and then `FetchCredentialed` of the catalog list (`Scope::Write`, the one scope that spends
//! the operator's identity). The wire verb 0062 refused for a *server-initiated* fetch is this
//! one-shot's, and the keys that sign it are read out of the hub-key store by the person who runs
//! the command; nothing else holds a reason to ask. What stays here is everything the operator
//! reads: the document, its path, the three answers and their exit codes.
//!
//! # ⚠ Why it lives HERE, in the trading daemon's crate, and not in `vike-trader`
//!
//! 0066's decision 9 named the constraint without choosing: re-linking the three bridges into the
//! DESKTOP reverses `crates/vike-desktop/Cargo.toml`'s tombstone (they were deleted on the ground
//! that a catalog fetch is a venue REST call), while running the fetch in a local operator-facing
//! binary that already reads credentials preserves it. The obvious second binary was `vike-trader` —
//! and it is REFUSED by a gate that already exists: `crates/vike-boot/tests/dependency_floor.rs`
//! holds that crate DataFusion-free **and transport-free**, and a gatewayhub client edge drags
//! the hub-protocol stack into the 9.6 MB binary every daemon unit's `ExecStartPre=` runs.
//! MEASURED constraint, not a preference.
//!
//! `vike-tradehub` already links the gatewayhub client and already runs on the operator's own box.
//! So the verb rides the multicall — `vike-backend catalog` — and costs no crate a dependency it did
//! not have. What it pays instead is that the command lives in a DAEMON's crate while starting no
//! daemon, which is stated here rather than discovered: this module mounts nothing, spawns nothing,
//! signs no order and places no order.
//!
//! # What a run does, and the three answers it distinguishes
//!
//! | what happened | exit | what the operator reads |
//! |---|---|---|
//! | no credentials for the venue in the gatewayhub's store | 3 | the keys that would arm it, by name |
//! | credentials, fetch failed (or the gatewayhub could not be asked) | 1 | the error, and the list it KEPT |
//! | credentials, fetch succeeded | 0 | the count, and where it was written |
//!
//! ⚠ **The first row is the whole reason this cannot be a bare provider call.**
//! `crates/bridges/alpaca/src/catalog.rs`, `crates/bridges/oanda/src/catalog.rs` and
//! `crates/bridges/ctrader/src/catalog.rs` each return `Ok(vec![])` — never an error — when
//! credentials are absent, which is the bridge-wide "absent credentials is the live gate" rule and
//! correct for THEM. Reading that as a venue with no instruments is the exact lie 0062's decision 5
//! exists to prevent, so this verb asks whether the credentials are there BEFORE it fetches, and an
//! absent credential is a refusal that names what would arm it rather than an empty list.
//!
//! # Where it writes, and why not into the desktop's cache
//!
//! ONE row of the settings database's `operator_instrument_list` table, the venue's
//! (`vike_secrets::operator_instrument_list`'s `write_operator_instrument_list`): a
//! `vike_catalog::InstrumentList` as columns, so every stamp and qualifier rule is checked on read
//! (`vike_catalog::InstrumentLists::check`). A write touches that venue's row and no other.
//!
//! ⚠ **The owner's ruling of 2026-11-12 moved it out of `settings/state/venue-catalog-local.json`**
//! (symbol lists live in the one `vike.db`). The table starts empty: nothing imports that file and
//! nothing reads it any more, so a leftover copy is ignored.
//!
//! ⚠ **NOT the desktop's `vike_catalog::CatalogCache`.** The desktop writes that cache whole from its
//! in-memory state, so rows added there would be erased by its next successful refresh, silently.
//!
//! # ⚠ The TIER is DEMO, and that is a property of the bridges rather than a choice here
//!
//! All three providers' constructors resolve `AccountTier::Demo` — `CatalogProviderAlpaca::new`,
//! `CatalogProviderOanda::new` and `CatalogProviderCtrader::new` each say so in their own docs — and the
//! credentials they are handed are the venue's DEFAULT account at the `demo` tier (a credential
//! belongs to its ACCOUNT, decision 0156 item 6: `AccountDirectory::credentials_for`). So the
//! qualifier written into every row is `demo`, and that is the honest value: a list fetched with
//! demo keys is the demo universe. A `--live` form needs three new bridge constructors and is not
//! smuggled in here under a flag that would silently write `demo` beside a live list.

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;

use vike_catalog::{CatalogLocalUpsert, InstrumentList, InstrumentLists, upsert_local};
use vike_gatewayhub_client::client::{
    FetchError, GatewayClient, GatewayLink, gateway_text, gateway_words,
};
use vike_gatewayhub_client::credential::credential_presence;
use vike_gatewayhub_client::proto::FetchWhat;
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_model::{CredentialPresence, Instrument, InstrumentRowUnread};
use vike_secrets::operator_instrument_list::{
    OperatorInstrumentList, read_operator_instrument_lists, write_operator_instrument_list,
};
use vike_utility::cli::{CliExit, Program};

/// The venues this verb can fetch — exactly the ones a server refuses by construction.
///
/// ⚠ **DERIVED from `vike_catalog::catalog_availability`, never listed**: a venue is here when that
/// table calls it `Credentialed`, so a venue reclassified there joins or leaves this verb without
/// anybody remembering to edit a list (oanda and ctrader left it on 2026-11-13: the datahub keeps
/// their lists from a running account's own session, decision 0062's decision 3 as amended). A PUBLIC venue is deliberately absent — it has a live route
/// already (the desktop's own button, or the backend's datahub), and a second way to fetch it would
/// be a second source for a venue that has a first one.
fn credentialed_venues() -> Vec<&'static str> {
    vike_model::VENUES
        .iter()
        .copied()
        .filter(|v| {
            matches!(
                vike_catalog::catalog_availability(v),
                vike_catalog::CatalogAvailability::Credentialed
            )
        })
        .collect()
}

/// The qualifier written into every row this verb produces. It names the TIER, which for alpaca is
/// the one axis on which its list is not common per venue.
const QUALIFIER: &str = "demo";

/// The program name every message of this verb carries: `vike-backend catalog: <message>`, and the
/// `Usage:` line.
const BIN: &str = "vike-backend catalog";

/// The command line, as `clap` reads it (decision 0155). The doc comments on the FIELDS and
/// variants are the `--help` text, so notes sit in plain comments.
//
// `catalog` alone, and `catalog help`, print the page and succeed (`clap`'s own `help` subcommand
// answers the second).
#[derive(clap::Parser, Debug)]
#[command(
    about = "List one CREDENTIALED venue's instruments with THIS BOX'S OWN credentials, and record \
             the result where the symbol picker reads it.",
    long_about = None,
    after_help = "\
A data server will not list these venues on a client's request -- doing so means
authenticating as you, and nothing bounds spending an identity
(docs/decisions/0062). This command is the other actor: you, on your own box,
with your own keys. It opens no server and answers no client.

venues:  the ones `vike_catalog::catalog_availability` calls Credentialed --
         run `vike-backend catalog list` to see them and which have keys here.

It writes that venue's row of the settings database (operator_instrument_list)
and nothing else.
A venue with no credentials on this box is REFUSED by name (exit 3) rather than
recorded as a venue with no instruments, which would be false.

The tier is DEMO: the provider resolves it. A list fetched
with demo keys is the demo universe, and the row says so."
)]
struct CatalogArgs {
    #[command(subcommand)]
    command: Option<CatalogCommand>,
}

#[derive(clap::Subcommand, Debug)]
enum CatalogCommand {
    /// Fetch one credentialed venue's instruments and record them.
    Refresh {
        /// The venue to list (alpaca: oanda and ctrader are listed by the backend's datahub, from a
        /// running account's own session).
        venue: String,
    },
    /// Show the credentialed venues, whether this box holds keys for each, and what is recorded.
    List,
}

/// The help page, as a bare `catalog` prints it.
fn help_text() -> String {
    Program::new(BIN, "").command::<CatalogArgs>().render_help().to_string()
}

/// Read the command line. `-h`/`--help`, `help` and `-V`/`--version` come back as the [`CliExit`]
/// (code 0, stdout), like every refusal (code 2, stderr).
fn read_command(args: &[String]) -> Result<Option<CatalogCommand>, CliExit> {
    let version = vike_buildinfo::version_line(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
    let parsed: CatalogArgs = Program::new(BIN, &version).try_parse_from(args.iter().cloned())?;
    Ok(parsed.command)
}

/// The multicall's entry point.
pub fn run(env: &HashMap<String, String>, cwd: Option<&Path>, args: &[String]) -> ExitCode {
    match read_command(args) {
        Ok(command) => dispatch(env, cwd, command),
        // `--help`, `--version` and every refusal are printed and the process exits (a refusal is 2).
        Err(exit) => exit.emit(),
    }
}

/// Run a parsed command. No subcommand is the help page, as it always was.
fn dispatch(
    env: &HashMap<String, String>,
    cwd: Option<&Path>,
    command: Option<CatalogCommand>,
) -> ExitCode {
    match command {
        Some(CatalogCommand::Refresh { venue }) => refresh(env, cwd, &venue),
        Some(CatalogCommand::List) => list(env, cwd),
        None => {
            println!("{}", help_text());
            ExitCode::SUCCESS
        }
    }
}

/// The startup this verb needs and no more: the ONE project walk, the settings it answers with (the
/// gatewayhub's address is a row), and the hub-key store read through the boot's store handle.
///
/// ⚠ `RemovedEnv::Ignore`, a departure with its reason and an arm the gate can see: this command
/// resolves no ceiling, mounts nothing and can place no order, so a retired variable —
/// `vike_config::REMOVED_ENV` holds the removed risk ceilings AND the venue settings decision 0095
/// moved onto database rows — could not have affected a single thing it does, and refusing to start
/// over one would stop an operator listing their own instruments.
///
/// ⚠ **`Credentials::DeferredNoVenueKeys`: this process reads no venue credential any more.** The
/// operator's own demo credentials are the gatewayhub's to read (it holds the bridges); what this
/// command holds is the gatewayhub's CLIENT pair, read below out of the hub-key store.
fn boot(env: &HashMap<String, String>, cwd: Option<&Path>) -> Result<vike_boot::Booted, String> {
    vike_boot::boot(&vike_boot::BootSpec {
        fence: vike_boot::Fence::None("an operator's one-shot catalog refresh, run and gone"),
        env,
        cwd,
        identity: vike_boot::Identity {
            name: env!("CARGO_PKG_NAME"),
            version: env!("CARGO_PKG_VERSION"),
        },
        removed_env: vike_boot::RemovedEnv::Ignore(
            "this command resolves no ceiling, mounts no venue and can place no order, so a \
             retired variable (a removed risk ceiling or a venue setting that now lives on a \
             database row) cannot have affected anything it does — and refusing to start over one \
             would stop an operator listing their own instruments.",
        ),
        settings: vike_boot::SettingsLoad::Load,
        credentials: vike_boot::Credentials::DeferredNoVenueKeys(
            "the operator's own credentials are read by the gatewayhub, which holds the bridges; \
             this command asks it with the gatewayhub's client pair, read out of the hub-key \
             store, and holds no venue credential.",
        ),
        log_home: vike_boot::LogHome::Elsewhere(
            "a one-shot command builds no subscriber: it prints its result and exits, so there is \
             no rolling file to place.",
        ),
        disclosure: vike_boot::Disclosure::Skip(
            "the whole output IS the disclosure, in a form built to be read rather than a banner \
             scrolled past.",
        ),
    })
}

/// Read the operator's own lists out of the settings database under `settings_dir` (the boot's OWN
/// walk), or none. A store that is present and UNREADABLE, or a row that breaks a list's rules, is a
/// refusal rather than an empty start: recording over lists this process could not read would hide
/// them. The instruments that did not read are said here and handed back beside the lists, so a refresh
/// knows which venue still HOLDS a list it could not take in whole ([`empty_over_an_unread_list`]).
fn read_local(settings_dir: &Path) -> Result<(InstrumentLists, Vec<InstrumentRowUnread>), String> {
    let (rows, unread) = read_operator_instrument_lists(settings_dir)
        .map_err(|e| format!("the recorded lists are present and unreadable: {e}"))?;
    // An instrument that does not read is left out of its list (the store logs nothing): said here, with its cure.
    for row in &unread {
        let venue = row.venue.as_deref().unwrap_or_default();
        eprintln!(
            "vike-backend catalog: error: a recorded instrument {row}, so it is left out; record the list again \
             (`vike-backend catalog refresh {venue}`)"
        );
    }
    let doc = InstrumentLists {
        venues: rows
            .into_iter()
            .map(|r| InstrumentList {
                venue: r.venue,
                fetched: r.fetched,
                qualifier: r.qualifier,
                instruments: r.instruments,
            })
            .collect(),
    };
    doc.check().map_err(|e| format!("the recorded lists are present and unreadable: {e}"))?;
    Ok((doc, unread))
}

/// **The empty-over-a-list guard for a list that did not read whole** (`CatalogLocalUpsert::KeptExisting`'s rule,
/// which counts only the rows that read): a venue with a recorded row that did not read HOLDS a list, so an empty
/// answer is refused as the transient it is and never written over that row; only a non-empty answer replaces it.
/// `None`: the answer goes on to `upsert_local`.
fn empty_over_an_unread_list(
    instruments: &[Instrument],
    unread: &[InstrumentRowUnread],
    venue: &str,
) -> Option<String> {
    let held = unread.iter().filter(|u| u.venue.as_deref() == Some(venue)).count();
    (instruments.is_empty() && held > 0).then(|| {
        format!(
            "`{venue}` answered with nothing and its recorded list holds {held} row(s) that do not read, so the \
             row was NOT rewritten. An empty answer from a venue that had a list is far more likely to be a \
             transient than a universe that emptied; a non-empty answer replaces it."
        )
    })
}

/// **The link this command dials the gatewayhub from**: `config.gatewayhub_addr` (default loopback)
/// and the gatewayhub's CLIENT pair — the observe key signs the presence question (`Scope::Read`),
/// the control key signs the credentialed fetch (`Scope::Write`) — read out of the hub-key store and
/// never out of the venue credential namespace.
///
/// ⚠ **The fetch is the one wire verb that spends the OPERATOR's identity**, which is why it needs the
/// control scope and why this command, run by the person who owns the account, holds it (decision
/// 0066). A pair that is missing, or a store that exists and cannot be read (said at `error`), gives
/// a link that signs nothing; the calls then name the missing key instead of dialling unsigned.
fn gateway_link(booted: &vike_boot::Booted) -> GatewayLink {
    let addr = booted
        .settings
        .config
        .gatewayhub_addr
        .clone()
        .unwrap_or_else(|| vike_config::config::DEFAULT_GATEWAYHUB_ADDRESS.to_string());
    let [observe, control] = vike_venues::credential_keys::gatewayhub_key_pair();
    let resolved =
        booted.store.hub_keys(vike_venues::credential_keys::is_datahub_gatewayhub_client_key);
    let keys = match resolved {
        Ok(resolved) => {
            resolved.report();
            HubKeys::from_vars_named(&resolved.secrets.into_map(), observe, control)
                .unwrap_or_else(|| HubKeys::new(Vec::new(), Vec::new()))
        }
        Err(e) => {
            tracing::error!(
                error = %e,
                "the hub-key store is PRESENT but UNREADABLE — the gatewayhub client keys were NOT \
                 loaded, which is NOT the same as their being absent"
            );
            HubKeys::new(Vec::new(), Vec::new())
        }
    };
    GatewayLink::new(addr, keys)
}

/// One credentialed venue's whole instrument list, fetched by the gatewayhub with the operator's OWN
/// credentials (`FetchCredentialed` of `FetchWhat::CatalogList`, the control scope).
///
/// ⚠ A transport failure or a daemon-side failure is an `Err` with its text — never an empty list: an
/// empty answer is a legitimate venue fact the document would then record.
fn fetch_instruments(link: &GatewayLink, venue: &str) -> Result<Vec<Instrument>, String> {
    let mut client =
        GatewayClient::connect(link, Scope::Write).map_err(|e| gateway_text(link.addr(), &e))?;
    let reply = client
        .fetch(&FetchWhat::CatalogList { venue: venue.to_string() }, true, None)
        .map_err(FetchError::into_text)?;
    reply
        .assembler
        .finish_instruments(reply.pages, reply.rows)
        .map_err(|why| gateway_words(link.addr(), &why))
}

fn refresh(env: &HashMap<String, String>, cwd: Option<&Path>, venue: &str) -> ExitCode {
    // ⚠ The venue is checked BEFORE the boot, so a typo costs no hub-key store open. The store
    // is the most sensitive thing this command touches, and there is no reason to open it to answer
    // a question about a roster compiled into the binary.
    if !credentialed_venues().contains(&venue) {
        eprintln!(
            "vike-backend catalog: `{venue}` is not a credentialed venue, so this command is not \
             what lists it. Credentialed venues on this roster: {}. Everything else is listed by \
             the Data Manager's own Refresh (a linked bridge) or by the backend's datahub.",
            credentialed_venues().join(", ")
        );
        return ExitCode::from(2);
    }
    let booted = match boot(env, cwd) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("vike-backend catalog: {e}");
            return ExitCode::from(2);
        }
    };
    let link = gateway_link(&booted);
    // ⚠ The gatewayhub's own word on whether it holds this venue's credentials, asked BEFORE the
    // fetch and only through the presence verb (a word, never a value). Anything but a plain
    // `Present` or `Absent` is NOT a statement about the keys: the gatewayhub could not say.
    match credential_presence(&link, venue) {
        CredentialPresence::Present => {}
        CredentialPresence::Absent => {
            // ⚠ EXIT 3 and a NAMED refusal — never an empty list. The provider would answer
            // `Ok(vec![])` here, and recording that would write a measured zero for a venue nothing
            // measured: the picker would then show `{venue}` as a venue with no instruments, which
            // is false, and the operator would have no way to tell it from a venue that really
            // lists none.
            // ⚠ It names WHERE to put them and not WHICH FIELDS, deliberately. All three of these
            // venues have a BESPOKE credential shape — alpaca a client id/secret/account triple,
            // oanda a key plus an account id, ctrader an OAuth grant plus the venue's application
            // pair — and `crates/vike-account-manager/src/grid/mod.rs` holds each venue's real shape
            // and the desktop's Connections screen renders it; a fourth hand copy here is what that
            // module's own doc argues against.
            eprintln!(
                "vike-backend catalog: no `{}` credentials are saved on this box for its DEFAULT \
                 `demo` account, so nothing was fetched and nothing was recorded — a venue nobody \
                 could ask must not be recorded as a \
                 venue with no instruments. Enter, save and verify them first: `vike-trader secrets \
                 path` prints the store this box reads, and the desktop's Connections screen \
                 edits it and shows this venue's own required keys.",
                venue.to_uppercase()
            );
            return ExitCode::from(3);
        }
        other => {
            eprintln!(
                "vike-backend catalog: could not learn from the gatewayhub at {} whether it holds \
                 `{venue}` credentials ({other:?}), so nothing was fetched and nothing was \
                 recorded. Is the gatewayhub up, and does this box hold its client keys? \
                 (`vike-trader gatewayhub setup` mints them.)",
                link.addr()
            );
            return ExitCode::from(1);
        }
    }
    let Some(settings_dir) = booted.settings_dir.as_deref() else {
        eprintln!(
            "vike-backend catalog: no project was found above this directory, so there is nowhere \
             to record a list. Run it inside the project, or set VIKE_SETTINGS_DIR."
        );
        return ExitCode::from(2);
    };
    let (mut doc, unread) = match read_local(settings_dir) {
        Ok(read) => read,
        Err(e) => {
            eprintln!("vike-backend catalog: {e}");
            return ExitCode::from(1);
        }
    };
    let instruments = match fetch_instruments(&link, venue) {
        Ok(v) => v,
        Err(e) => {
            // ⚠ The venue's own error, and the list that was KEPT — the `merge_refresh` rule: a
            // fetch that failed must never replace the list it already had, and the operator needs
            // to know which of the two states they are in.
            let kept = doc.venue(venue).map_or(0, |v| v.instruments.len());
            eprintln!(
                "vike-backend catalog: `{venue}` could not be listed ({e}) — kept the {kept} \
                 already recorded."
            );
            return ExitCode::from(1);
        }
    };
    if let Some(words) = empty_over_an_unread_list(&instruments, &unread, venue) {
        eprintln!("vike-backend catalog: {words}");
        return ExitCode::from(1);
    }
    let row = InstrumentList {
        venue: venue.to_string(),
        // Today, from the wall clock at the moment of the fetch: the stamp claims WHEN this list was
        // obtained (a build-time constant would say the binary's age instead), and
        // `vike_catalog::InstrumentLists::parse_as` refuses a row without one.
        fetched: vike_model::time::epoch_ms_to_utc_date(vike_model::now_ms()),
        qualifier: QUALIFIER.to_string(),
        instruments,
    };
    // ONE venue's row is what gets written: no other venue's row is touched, so no other writer's
    // list can be lost.
    let stored = OperatorInstrumentList {
        venue: row.venue.clone(),
        fetched: row.fetched.clone(),
        qualifier: row.qualifier.clone(),
        instruments: row.instruments.clone(),
    };
    match upsert_local(&mut doc, row) {
        CatalogLocalUpsert::Recorded { count, previous } => {
            if let Err(e) = write_operator_instrument_list(settings_dir, &stored) {
                eprintln!("vike-backend catalog: {e}");
                return ExitCode::from(1);
            }
            println!(
                "{venue}: {previous} -> {count} instruments (tier {QUALIFIER}), recorded in the \
                 settings database"
            );
            println!(
                "The symbol picker reads it at the desktop's next start. It is YOUR list, fetched \
                 with YOUR credentials — no server was asked and none could have been."
            );
        }
        CatalogLocalUpsert::KeptExisting { kept } => {
            eprintln!(
                "vike-backend catalog: `{venue}` answered with nothing and {kept} were already \
                 recorded, so the row was NOT rewritten. An empty answer from a venue that had a \
                 list is far more likely to be a transient than a universe that emptied."
            );
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

fn list(env: &HashMap<String, String>, cwd: Option<&Path>) -> ExitCode {
    let booted = match boot(env, cwd) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("vike-backend catalog: {e}");
            return ExitCode::from(2);
        }
    };
    let link = gateway_link(&booted);
    let doc = booted
        .settings_dir
        .as_deref()
        .map(|d| read_local(d).map(|(doc, _)| doc).unwrap_or_default())
        .unwrap_or_default();
    println!("venue      keys on this box   recorded here");
    let mut unasked = false;
    for venue in credentialed_venues() {
        // `yes` and `NO` are the two answers this column always gave. A gatewayhub that could not
        // say is a THIRD, and it is said: reading it as `NO` would send an operator to store keys
        // they may have stored.
        let keys = match credential_presence(&link, venue) {
            CredentialPresence::Present => "yes",
            CredentialPresence::Absent => "NO",
            CredentialPresence::NotNeeded
            | CredentialPresence::Unreadable
            | CredentialPresence::NotChecked => {
                unasked = true;
                "NOT CHECKED"
            }
        };
        let recorded = match doc.venue(venue) {
            Some(v) => format!(
                "{} instruments, fetched {} ({})",
                v.instruments.len(),
                v.fetched,
                v.qualifier
            ),
            None => "-".to_string(),
        };
        println!("{venue:<10} {keys:<18} {recorded}");
    }
    println!(
        "\nA venue with no keys here is refused by name rather than recorded as a venue with no \
         instruments. Nothing on this list can be served by a datahub at any setting."
    );
    if unasked {
        eprintln!(
            "vike-backend catalog: the gatewayhub at {} could not say whether it holds keys for \
             the venues marked NOT CHECKED (it is down, this box holds no client keys for it, or \
             it serves no credential lane for that venue).",
            link.addr()
        );
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    // The `venues` verb's suite owns the one copy of the temp-project fixture both verbs boot over.
    use crate::venues_cli::venues_cli_tests::project_with;

    /// The venue set is DERIVED, and it is exactly the three a server refuses by construction.
    #[test]
    fn the_venue_set_is_the_credentialed_one_and_nothing_else() {
        // ⚠ Compared as a SET, sorted here rather than asserted in roster order: the order is
        // `vike_model::VENUES`', which is a fact about when each bridge landed and is none of this
        // command's business. Pinning it would make a roster re-order redden a verb it cannot
        // affect.
        let mut v = credentialed_venues();
        v.sort_unstable();
        assert_eq!(v, ["alpaca"], "derived from catalog_availability");
        for held in ["oanda", "ctrader"] {
            assert!(!v.contains(&held), "{held} is listed by the datahub from a held session");
        }
        for public in ["binance", "deribit", "polymarket"] {
            assert!(!v.contains(&public), "{public} has a live route and must not be here");
        }
        for none in ["ig", "ibkr"] {
            assert!(!v.contains(&none), "{none} publishes no bulk list at any price");
        }
    }

    /// The stamp is a real date, and it is the shape `InstrumentLists::parse_as` demands.
    #[test]
    fn the_stamp_is_an_iso_date_the_parser_accepts() {
        // 2026-09-16T00:00:00Z, and a few boundaries either side.
        assert_eq!(vike_model::time::epoch_ms_to_utc_date(1_789_516_800_000), "2026-09-16");
        assert_eq!(vike_model::time::epoch_ms_to_utc_date(1_789_516_800_000 - 1), "2026-09-15");
        assert_eq!(vike_model::time::epoch_ms_to_utc_date(0), "1970-01-01");
        assert_eq!(
            vike_model::time::epoch_ms_to_utc_date(1_709_164_800_000),
            "2024-02-29",
            "a leap day"
        );

        // …and a list stamped with it passes the loader's rules, which is the property that
        // matters: a stamp the loader refuses would make every recorded list unreadable at the next
        // start.
        let doc = InstrumentLists {
            venues: vec![InstrumentList {
                venue: "alpaca".into(),
                fetched: vike_model::time::epoch_ms_to_utc_date(1_789_516_800_000),
                qualifier: QUALIFIER.into(),
                instruments: vec![],
            }],
        };
        doc.check().expect("what this verb writes must be what the loader reads");
    }

    fn stored(venue: &str, fetched: &str) -> OperatorInstrumentList {
        OperatorInstrumentList {
            venue: venue.into(),
            fetched: fetched.into(),
            qualifier: QUALIFIER.into(),
            instruments: vec![],
        }
    }

    /// A recorded row that breaks a list's rules is a REFUSAL, never an empty start — otherwise one
    /// bad row would hide every list the operator had recorded.
    #[test]
    fn an_unreadable_row_refuses_rather_than_starting_empty() {
        let (dir, _env) = project_with("");
        // An EMPTY table is the ordinary first run.
        assert!(read_local(dir.path()).unwrap().0.venues.is_empty());
        write_operator_instrument_list(dir.path(), &stored("alpaca", "not a date")).unwrap();
        let err = read_local(dir.path()).expect_err("must refuse");
        assert!(err.contains("present and unreadable"), "{err}");
    }

    #[test]
    fn a_written_row_round_trips_through_the_loader() {
        let (dir, _env) = project_with("");
        write_operator_instrument_list(dir.path(), &stored("ctrader", "2026-09-16")).unwrap();
        let (back, _) = read_local(dir.path()).expect("what was written must read back");
        assert_eq!(back.venue("ctrader").unwrap().qualifier, QUALIFIER);
    }

    /// **A recorded list that did not read whole still HOLDS a list**: an empty answer for its venue is refused (the
    /// empty-over-a-list guard, which counts only the rows that read, would otherwise record it over the unread
    /// row), a non-empty answer goes on, and another venue's unread row stops nothing.
    #[test]
    fn an_empty_answer_never_replaces_a_list_that_did_not_read() {
        let unread = [InstrumentRowUnread {
            index: None,
            venue: Some("alpaca".into()),
            raw_symbol: None,
            error: "expected value at line 1 column 3".into(),
        }];
        let why = empty_over_an_unread_list(&[], &unread, "alpaca").expect("refused");
        assert!(
            why.contains("NOT rewritten") && why.contains("1 row(s) that do not read"),
            "{why}"
        );
        let one = [Instrument::new(
            vike_model::Venue::Alpaca,
            "SPY",
            "SPY",
            "USD",
            vike_model::Contract::CryptoSpot,
        )];
        assert_eq!(
            empty_over_an_unread_list(&one, &unread, "alpaca"),
            None,
            "a real list replaces it"
        );
        assert_eq!(empty_over_an_unread_list(&[], &unread, "oanda"), None, "another venue's row");
        assert_eq!(
            empty_over_an_unread_list(&[], &[], "alpaca"),
            None,
            "the guard upsert_local keeps"
        );
    }

    /// **A leftover `venue-catalog-local.json` is read by nothing and stops nothing** (the owner's
    /// ruling of 2026-11-12 moved the lists into the settings database, with no import): `list`
    /// succeeds over it, and the lists are the table's.
    #[test]
    fn a_leftover_local_file_is_ignored() {
        let (dir, env) = project_with("");
        let state = dir.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let leftover = state.join("venue-catalog-local.json");
        std::fs::write(&leftover, b"{ not json, and never read").unwrap();
        assert!(read_local(dir.path()).unwrap().0.venues.is_empty(), "the file is not a source");
        assert_eq!(
            format!("{:?}", dispatch(&env, Some(dir.path()), Some(CatalogCommand::List))),
            format!("{:?}", ExitCode::SUCCESS)
        );
        assert_eq!(std::fs::read(&leftover).unwrap(), b"{ not json, and never read", "untouched");
    }

    /// Every command line `catalog` ACCEPTS today, pinned as POSITIVE cases (decision 0155): the
    /// verb is driven through `run` over an empty project, and the exit code says which branch the
    /// line reached. The case table is the pin and does not change with the reader.
    ///
    /// ⚠ The project's `config.gatewayhub_addr` is the DEFAULT here and nothing listens on it in a
    /// test, so a command that reaches the gatewayhub is the gatewayhub-could-not-be-asked branch
    /// (exit 1); the answers of a gatewayhub that DOES answer are `tests/catalog_wire.rs`'s.
    #[test]
    fn every_accepted_command_line_stays_accepted() {
        let (dir, env) = project_with("");
        let exit = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
            // The reader's own answers (help, a refusal) end the process in `run`, so they are read
            // here as the exit code they would earn; everything else is dispatched.
            let code = match read_command(&args) {
                Ok(command) => dispatch(&env, Some(dir.path()), command),
                Err(exit) => ExitCode::from(u8::try_from(exit.code).expect("a small exit code")),
            };
            format!("{code:?}")
        };
        let code = |n: u8| format!("{:?}", ExitCode::from(n));
        let success = format!("{:?}", ExitCode::SUCCESS);
        // The help words print the usage and succeed; a bare `catalog` is the same answer.
        for line in [&[][..], &["-h"][..], &["--help"][..], &["help"][..]] {
            assert_eq!(exit(line), success, "help: {line:?}");
        }
        // `catalog list` asks the gatewayhub per venue and reads the local document, and succeeds
        // whether or not the gatewayhub answered (it says so on stderr).
        assert_eq!(exit(&["list"]), success, "list");
        // `catalog refresh <venue>` for a credentialed venue with no gatewayhub to ask is the
        // could-not-ask refusal, exit 1: nothing was fetched and nothing was recorded.
        assert_eq!(exit(&["refresh", "alpaca"]), code(1), "refresh alpaca");
        // A venue this verb does not list is refused by name, exit 2, before any boot: a public one, and a
        // held-session one the datahub lists from a running account's session.
        assert_eq!(exit(&["refresh", "binance"]), code(2), "refresh binance");
        assert_eq!(exit(&["refresh", "oanda"]), code(2), "refresh oanda");
        // …and a malformed line is a usage error, exit 2.
        assert_eq!(exit(&["refresh"]), code(2), "refresh with no venue");
        assert_eq!(exit(&["bogus"]), code(2), "an unknown subcommand");
    }

    /// **A venue setting filed under its old credential name is read by nothing and stops nothing**
    /// (`docs/decisions/0117-there-are-no-migrations.md`): `catalog` starts on such a store, and
    /// reads no venue credential from it.
    #[test]
    fn a_store_holding_an_old_setting_name_still_starts_the_verb() {
        const LEAK: &str = "sk-do-not-print-me";
        // A DEPLOYMENT name — read by name — as the read probe: an account's credential has no
        // name to probe by (decision 0156 item 6).
        const CREDENTIAL: &str = vike_venues::credential_keys::DATA_PROVIDER_KEYS[0];
        let old_name = concat!("IBKR", "_DEMO_PORT");
        let (dir, env) = project_with(&format!("{old_name}={LEAK}\n{CREDENTIAL}={LEAK}\n"));
        let booted = boot(&env, Some(dir.path()))
            .unwrap_or_else(|why| panic!("a row nothing reads must not stop the verb: {why}"));
        assert!(booted.credentials.is_none(), "this verb reads no venue credential at all");
    }

    /// **A row under a retired arming switch's name is read by nothing and stops nothing** either:
    /// the boot's credential-row arming refusal was deleted
    /// (`docs/decisions/0117-there-are-no-migrations.md`), so `BYBIT_MAINNET` is an unknown
    /// credential name like any other.
    #[test]
    fn a_retired_arming_switch_row_no_longer_refuses_the_boot() {
        const CREDENTIAL: &str = vike_venues::credential_keys::DATA_PROVIDER_KEYS[0];
        let retired = concat!("BYBIT", "_MAINNET");
        let (dir, env) = project_with(&format!("{retired}=1\n{CREDENTIAL}=k\n"));
        let booted = boot(&env, Some(dir.path()))
            .unwrap_or_else(|why| panic!("a row nothing reads must not stop the verb: {why}"));
        assert!(booted.credentials.is_none(), "this verb reads no venue credential at all");
    }
}
