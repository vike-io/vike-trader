//! The refusal of a NAME plain `set` does not write: who reads it, the hub-key routes, the nearest.

// The workspace's gated catalog of every environment variable it reads — the authority behind
// `set`'s read-but-not-settable refusal. See [`registry_readers`] for why the answer is derived
// from it rather than from a table of this command's own.
use vike_config::settings::all_settings;

use super::*;

/// The refusal for a NAME plain `set` does not write, with the nearest real names.
///
/// PURE, so the shape is unit-tested below. It names the offending name — a key NAME is not a
/// secret (`list` prints them, by an explicit decision in the root `CLAUDE.md`) — and never a
/// value, because it never has one: [`run_set`] validates before it reads stdin.
///
/// # Every arm points at `--id`
///
/// Plain `set NAME` writes the DEPLOYMENT's own names ([`name_owner`], [`deployment_rotation`]),
/// and an ACCOUNT's credential is written by its account and FIELD (decision 0156 item 6). The
/// commonest name refused here is a venue key in the old `{VENUE}_{TIER}_{FIELD}` shape, and the
/// operator typing it wants that account's field — so [`ACCOUNT_ROUTE`] closes every arm but the
/// hub-key one, which has a command of its own.
///
/// # ⚠ THREE arms, because ONE sentence used to be FALSE
///
/// The SENTENCE that explained a refusal once made a claim about the whole WORKSPACE ("setting it
/// would write a line nothing would ever load") on the strength of a fact about this one command.
/// For a name the workspace genuinely reads through some other loader that sentence is simply
/// untrue, and it was measured untrue on `VIKE_TRADEHUB_OBSERVE_KEY`. So the message splits on the
/// only question that makes the old sentence safe: **does anything in this workspace read this NAME
/// at all?** [`registry_readers`] is the answer, and the split is DERIVED rather than a second
/// roster — see that function for why the registry is the authority and for the one thing it
/// deliberately does not claim.
///
/// The hub keys are separated by [`vike_venues::credential_keys::platform_key_service`], the
/// names-only table that exists for exactly this distinction, and their message names the minting
/// command and which BOX to run it on.
pub(crate) fn unknown_key_message(key: &str) -> String {
    // ⚠ **THE PLATFORM-KEY ARM, and it names a COMMAND rather than an editor.** The hub keys are
    // read by this workspace and are not something an operator writes by hand at all — telling
    // somebody to invent a 256-bit HMAC key is exactly the advice the minting verbs exist to
    // delete.
    if let Some(service) = vike_venues::credential_keys::platform_key_service(key) {
        // ⚠ A RETIRED name first: it is read by nothing, so the "IS read" sentence below would lie.
        if vike_venues::credential_keys::is_retired_hub_key(key) {
            return retired_hub_key_message(key);
        }
        // ⚠ THE KEYS THAT ARE NOT HALF OF A PAIR route to their OWN command, or to none: the
        // gatewayhub's `Trade` key is minted beside its pair, the datahub's strategy-lane key by
        // `mint-missing`, and
        // the gatewayhub's `Admin` key by nothing. The pair's sentence below describes "that
        // service's hub keys", which is false for these three.
        if let Some(message) = single_key_message(key) {
            return message;
        }
        // What is left is the gatewayhub's pair, the one pair a verb still mints. ⚠ It is held by
        // the DATAHUB as a client, and there is no `gatewayhub connect`: the client line names the
        // one route that exists. A name the registry carries is told WHO reads it from the
        // registry; the gatewayhub's pair is looked up through `PLATFORM_KEYS` and has no
        // `vike_config::settings` row, so it is told what the table says instead — the sentence
        // may not claim a row that does not exist.
        let read_by = registry_readers(key).map_or_else(
            || "the gatewayhub daemon reads it out of the hub-key store".to_string(),
            |readers| format!("`vike_config::settings` records {readers} reading it"),
        );
        return format!(
            "'{key}' IS read by this workspace — {read_by} — so \
             this is NOT a line nothing would load. `set` refuses it because it is not a credential \
             you should ever TYPE: it is a 256-bit HMAC key, and a hand-pasted one that is \
             truncated fails as an opaque auth denial rather than as anything readable.\n→ On the \
             {service} box — the one RUNNING it — `vike-trader gatewayhub setup` MINTS that \
             service's hub keys and prints each key's id. It never accepts a key and never prints \
             one.\n→ The datahub that dials this gatewayhub holds the SAME pair: on one box that is \
             one project's store, and a datahub on another project takes it with `vike-trader secrets \
             copy-hub-keys --from-settings-dir <DIR> --only gatewayhub` (database to database, \
             never a value in hand)."
        );
    }
    // ⚠ **THE REGISTRY ARM, and it exists because the tail below would otherwise LIE.** A name the
    // registry DOES carry, that plain `set` does not admit and this store does not hold as a
    // deployment row, is read by SOMETHING — a setting off the process environment
    // (`VIKE_HIST_STORE`), or an account's credential under its old name — so "nothing would ever
    // load" would be false, and the measured lie this area exists to remove.
    if let Some(readers) = registry_readers(key) {
        return format!(
            "'{key}' IS read by this workspace — `vike_config::settings` records {readers} reading it \
             — but it is not a name `secrets set` writes by NAME, and this box's store does not \
             hold it as a deployment row to rotate.\n{ACCOUNT_ROUTE}\n→ If it is a SETTING rather \
             than a credential, `vike-trader config show` prints where this key's value actually \
             comes from, and `vike-trader config set` is what writes a settings key."
        );
    }
    let near = nearest_keys(key);
    let tail = if near.is_empty() {
        "`vike-trader config show` lists every key name this workspace reads".to_string()
    } else {
        format!("did you mean: {}", near.join(", "))
    };
    // The ORIGINAL sentence, printed ONLY where the arm above proved it true: no registry row
    // names this key, so nothing the settings gate can resolve reads it under any spelling.
    format!(
        "'{key}' is not a credential key this workspace reads — no `vike_config::settings` row names \
         it at all — so setting it would write a line nothing would ever load — {tail}.\n\
         {ACCOUNT_ROUTE}"
    )
}

/// **The refusal for a hub key that is not half of a pair** (`PLATFORM_KEYS[7]`, `[8]`, `[9]`): the
/// command that mints it, named exactly, or the fact that none does. `None` for every other name, so
/// the pair arm of [`unknown_key_message`] keeps its sentence for the gatewayhub's pair.
///
/// ⚠ The names are compared through the table's own accessors (`gatewayhub_trade_key`,
/// `datahub_trade_key`) and its index `[8]`, never spelled here: a hand copy of a hub key name is the
/// gap `vike_venues::credential_keys::PLATFORM_KEYS` exists to close.
fn single_key_message(key: &str) -> Option<String> {
    use vike_venues::credential_keys as ck;
    let (service, route, who) = if key == ck::gatewayhub_trade_key() {
        (
            ck::GATEWAYHUB_SERVICE,
            "`vike-trader gatewayhub setup` MINTS the gatewayhub's pair and this order-scope key together \
             and prints each key's id",
            "The TRADEHUB that places orders through the gatewayhub holds the SAME key as a client: a \
             tradehub on another project takes it with `vike-trader secrets copy-hub-keys \
             --from-settings-dir <DIR> --only gatewayhub` (database to database, never a value in hand).",
        )
    } else if key == ck::datahub_trade_key() {
        (
            ck::DATAHUB_SERVICE,
            "`vike-trader backend mint-missing` MINTS this strategy-lane key when the store lacks it (the \
             server install runs it at every start) and prints its id",
            "The TRADEHUB that opens the strategy lane holds the SAME key as a client: a tradehub on \
             another project takes it with `vike-trader secrets copy-hub-keys --from-settings-dir <DIR> \
             --only datahub` (database to database, never a value in hand).",
        )
    } else if key == ck::PLATFORM_KEYS[8] {
        return Some(format!(
            "'{key}' is the gatewayhub's ADMIN key: it is NAMED in the hub-key table and MINTED BY \
             NOTHING today, because the gatewayhub's `Account` scope stays refused. There is no \
             command to run, and `set` refuses it because it is not a credential you should ever \
             TYPE."
        ));
    } else {
        return None;
    };
    Some(format!(
        "'{key}' IS read by this workspace - the {service} reads it out of the hub-key store - so \
         this is NOT a line nothing would load. `set` refuses it because it is not a credential you \
         should ever TYPE: it is a 256-bit HMAC key, and a hand-pasted one that is truncated fails as \
         an opaque auth denial rather than as anything readable.\n→ On the {service} box - the \
         one RUNNING it - {route}. It never accepts a key and never prints one.\n→ {who}"
    ))
}

/// The route every refusal of a NAME ends with: what plain `set NAME` writes, and how an ACCOUNT's
/// credential is written instead.
const ACCOUNT_ROUTE: &str = "⚠ Plain `set NAME` writes the DEPLOYMENT's own names only — the \
closed list of names the workspace reads out of the store by name (the pager, the Telegram bot, \
the collector and data-API keys, the JForex tool paths, the builder fees), an attribution code \
({VENUE}_BROKER_CODE / {VENUE}_BUILDER_CODE), the IBKR gateway logins, or a deployment name this \
box's store already holds. An ACCOUNT's credential is written by its account and FIELD, never by \
a name, and no name carries a tier (decision 0156 item 6):\n  vike-trader secrets set --id <ID> \
<FIELD>\n  vike-trader secrets set --venue <VENUE> [--label <LABEL>] <FIELD>\n`vike-trader account \
ls` lists the account ids. An account that does not exist yet is created with its tier \
first: `vike-trader account add --venue <VENUE> --tier <paper|demo|live> --no-label` (or \
--label <LABEL>).";

/// **The crates `vike_config::settings` records as READING `key`**, deduplicated and rendered — or
/// `None` when no row names it at all.
///
/// `None` is the whole point: it is the one state in which [`unknown_key_message`]'s original
/// sentence ("setting it would write a line nothing would ever load") is a true claim about the
/// workspace rather than about this command.
///
/// ⚠ **The registry is the authority here rather than a table of our own, and that is the design.**
/// A hand-kept "these names are read elsewhere" list is exactly the shape this repository has
/// watched rot: `vike_config::settings::all_settings` is the workspace's own catalog of every environment
/// variable a resolvable call site reads, and `crates/vike-ops/tests/settings_secrets/settings_registry.rs` fails CI
/// in BOTH directions over it — an undeclared read is red, and so is a row nothing reads any more.
/// A second roster here would go stale between those two gates with nothing to notice. It also
/// costs no dependency: this crate already links `vike-ops` (taken plainly — `crates/vike-trader/Cargo.toml`
/// carries why) for `config show`, whose env half is driven by the same table.
///
/// ⚠ **What it deliberately does NOT answer: WHICH store the reader consults.** The tempting
/// refinement is to split the message on
/// `vike_config::settings::Setting::naming` — `MapLookup` ⇒ a caller-supplied map (so the credential
/// store is a plausible route), `Literal`/`Konst` ⇒ a direct `env::var` (so it is not). The first
/// half holds; **the second does not**, and a message built on it would have shipped a fresh
/// instance of the very lie this function exists to remove. `settings.rs`' own tie-break says
/// `naming` records the DIRECT read when one name is read at BOTH kinds of site, and the deleted
/// `databento_backfill` bin's `api_key` was the counterexample: its key's row was declared `Naming::Literal`,
/// and that function asked the credential STORE first and only then fell back to `env::var`. So a
/// `Literal` row proves a direct read exists and
/// proves nothing about the store. The message states the hedge instead and sends the operator to
/// `vike-trader config show`, which resolves both stores and prints the answer for real —
/// `crates/vike-trader/src/cmd/config/show/resolve.rs`'s `Reads` carries the same limitation from its own side.
///
/// The crate names are rendered here rather than returned as a list because there is exactly one
/// RENDERING caller and one sentence; a `Vec` would be a second shape for it.
pub(crate) fn registry_readers(key: &str) -> Option<String> {
    let mut krates: Vec<&'static str> =
        all_settings().filter(|s| s.name == key).map(|s| s.krate).collect();
    krates.sort_unstable();
    krates.dedup();
    (!krates.is_empty()).then(|| krates.join(", "))
}

/// The settable names closest to `key` — at most three, and only when they are genuinely close.
///
/// The candidates are the names plain `set` writes by name ([`name_owner`]'s three families): a typo
/// of the pager token is offered the real spelling exactly as a typo of an attribution code is.
///
/// Case first, edit distance second. An operator typing a name in lower case is the single most
/// likely near-miss and is an exact match one `to_uppercase` away, while Levenshtein scores it as
/// far away as a different venue — every letter differs.
///
/// The distance CEILING is what keeps this honest: with no bound, a nonsense key returns three
/// unrelated names presented as guesses, which is worse than the bare refusal. It scales with the
/// name's length, because these names are long and a one-character slip should still be caught.
pub(crate) fn nearest_keys(key: &str) -> Vec<String> {
    use super::ibkr_login::{LIVE_LOGIN_NAMES, LOGIN_NAMES};
    let mut all = vike_venues::credential_keys::attribution_keys();
    all.extend(
        vike_venues::credential_keys::STORE_KEYS_OUTSIDE_THE_GRID
            .iter()
            .map(|(name, ..)| (*name).to_string()),
    );
    all.extend(
        [LOGIN_NAMES.0, LOGIN_NAMES.1, LIVE_LOGIN_NAMES.0, LIVE_LOGIN_NAMES.1]
            .iter()
            .map(|name| (*name).to_string()),
    );
    let upper = key.to_uppercase();
    if let Some(exact) = all.iter().find(|k| **k == upper) {
        return vec![exact.clone()];
    }
    let ceiling = (key.len() / 3).clamp(2, 6);
    let mut scored: Vec<(usize, String)> = all
        .into_iter()
        .map(|k| (edit_distance(&upper, &k), k))
        .filter(|(d, _)| *d <= ceiling)
        .collect();
    // Distance first, then the NAME, so the list is deterministic — two candidates at the same
    // distance must not reorder between runs.
    scored.sort();
    scored.into_iter().take(3).map(|(_, k)| k).collect()
}

/// Levenshtein distance, two rows. Written out rather than pulled in: this crate's identity is
/// adding no dependency, and the whole algorithm is nine lines.
pub(crate) fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0usize; b.len() + 1];
    for (i, ca) in a.chars().enumerate() {
        current[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            current[j + 1] = (previous[j] + cost).min(previous[j + 1] + 1).min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}
