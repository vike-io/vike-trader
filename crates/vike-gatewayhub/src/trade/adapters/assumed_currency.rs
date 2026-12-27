//! `assumed_currency` — the owner's USD default on the gatewayhub side, for the venues whose own read of the account's
//! currency can come back with nothing (decision 0183, amended 2026-10-19): **the account currency is what the
//! venue API states; if the API does not state it, or the read fails, USD.** Never a refusal because a currency
//! is unknown, never silent.
//!
//! This is the generalisation of what FXCM's lane has done since v0.1.81 (`vike_fxcm::symbol_properties`, `vike_fxcm::account::reads`): the
//! currency a start tells the node travels with a flag, `AdapterReply::Running::account_currency_assumed`, and the
//! assumption is said at `warn` in FXCM's words. Two readers use it: the START (`TradeLane::account_currency_stated`,
//! [`start_currency`]) and each venue's RATE SOURCE, which reads the currency for itself ([`source_currency`]). A
//! venue that STATES a currency is passed through untouched, byte for byte: only silence is filled in.
//!
//! **Two rules keep the readers from contradicting each other** (second review, HIGH-1):
//!
//! * **Only a START writes what the engine was told** ([`AssumedCurrencySaid::is_assumed`], which the lane's reconcile
//!   balance reads): the engine's label is fixed at its start, so a rate source that reads the currency again
//!   later and gets one must not clear "the engine is on an assumed USD", or the next pass would adopt the real
//!   currency's cash as dollars. The facts it answers STATE the ledger they are in instead
//!   (`SymbolPropertiesWire::account_currency`), and the node refuses a ledger that is not the engine's. The one thing a
//!   later statement DOES end is a statement of the assumed currency itself: the venue then confirms the label the
//!   engine was started with, the cash is in that currency, and the belt follows the node's own lift
//!   ([`AssumedCurrencySaid::is_assumed`]). ⚠ This gate is a BELT: it follows the last start THIS process saw, and the node's
//!   re-teach after a gatewayhub restart is a start no engine consumes. The authority is the node's own gate over
//!   the reconcile client it binds (`vike-tradehub`'s `venue_backend::gateway::balance_gate`), which follows what the
//!   engine was bound with.
//! * **A currency the venue STATED is never downgraded** to an assumption by a later silent read, whoever asks
//!   and whoever stated it: a transient failure on an account the venue already named answers the named
//!   currency, unflagged. The memory is the process's and is keyed `(venue, account label)` AND bound to the
//!   credentials it was made under ([`AssumedCurrencySaid::bind`], a one-way [`CredentialFingerprint`] the lane takes at
//!   every ask): keys re-pointed under one label to an account in another currency start the memory afresh, so
//!   neither a stated currency nor an assumption of the OLD account answers for the new one. A restart forgets it
//!   too, and the next read decides afresh.
//!
//! ⚠ **A rate stamp alone never proves the venue stated the currency, and the answer says it separately.** The
//! lanes stamp their answers with the ledger the rates are in (`SymbolPropertiesWire::account_currency`), and that ledger is
//! the lister's currency, which [`source_currency`] fills in with this module's USD, unflagged, whenever its own
//! read failed: an assumed USD stamps `USD` exactly as a stated one does (fxcm's `assumed.account_currency ==
//! Some("USD")` is pinned). So the lane adds the proof beside the stamp: `SymbolPropertiesWire::account_currency_stated`
//! ([`AssumedCurrencySaid::has_stated`], and fxcm's session for its own), true only when the VENUE named that currency to
//! some reader. The node lifts the hold on an assumed engine's balance (`vike-tradehub`'s
//! `venue_backend::gateway::balance_gate`) only on a stamp that is stated AND equals the anchor, i.e. when the venue now
//! confirms the very USD the engine only assumed; a stamp that merely equals its anchor still proves nothing.
//!
//! The node uses an assumed currency only for a `demo` account with `policy.account_positions_value_max` armed (the
//! conversion's own gates); a `live` or `paper` account, or one with no ceiling, is told nothing it acts on.
//! ⚠ The gateway cannot know the ceiling, so its own assumption (a lister or a listing that read nothing) applies
//! to every `demo` account of these venues; the node's door still refuses what it cannot anchor.
//!
//! One `warn` per account while an assumption stands ([`AssumedCurrencySaid`]): a read that keeps coming back silent says
//! so once; once the venue has stated the currency there is nothing left to assume.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use vike_model::{AccountCurrency, Asset, DEFAULT_CURRENCY, same_currency};
use vike_secrets::account_credentials::CredentialFingerprint;

/// What is known of one account's currency.
#[derive(Default)]
struct Entry {
    /// The currency the venue last STATED to any reader, its word as the venue wrote it. Once there, a silent read
    /// is answered with it.
    stated: Option<Asset>,
    /// Whether the last START told the node an assumed USD: the only thing the balance gate reads.
    told_assumed: bool,
    /// Whether an assumption was already said at `warn`.
    warned: bool,
    /// The key set everything above was learned under ([`AssumedCurrencySaid::bind`]): `None` = not bound yet,
    /// `Some(None)` = bound to an account that holds no credentials.
    credentials: Option<Option<CredentialFingerprint>>,
}

/// What was said per `(venue, account)`, so a silent read is warned about once and a stated one is not undone.
#[derive(Default)]
pub(crate) struct AssumedCurrencySaid(Mutex<HashMap<(String, String), Entry>>);

/// The process's one memory of what it has said ([`start_currency`] and [`source_currency`] of production).
pub(crate) static CURRENCY_SAID: LazyLock<AssumedCurrencySaid> =
    LazyLock::new(AssumedCurrencySaid::default);

impl AssumedCurrencySaid {
    fn with<R>(&self, venue: &str, account: &str, f: impl FnOnce(&mut Entry) -> R) -> R {
        let mut said = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        f(said.entry((venue.to_string(), account.to_string())).or_default())
    }

    /// Whether `(venue, account)`'s engine was last TOLD an assumed currency AND the venue has not since STATED that
    /// very currency: what the lane's reconcile balance reads to withhold a figure it cannot show to be in the
    /// ledger's currency. Written only by a start ([`start_currency`], [`Self::note_told`]); a currency stated
    /// later by a rate source ends it only when it IS the assumed one ([`DEFAULT_CURRENCY`]: the venue confirms the
    /// engine's label, so its cash is in that currency after all, which is what the node's own gate lifts on),
    /// and a statement of any OTHER currency leaves it standing (the cash is in a currency the label is not).
    pub(crate) fn is_assumed(&self, venue: &str, account: &str) -> bool {
        let said = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        said.get(&(venue.to_string(), account.to_string())).is_some_and(|entry| {
            entry.told_assumed
                && !entry
                    .stated
                    .is_some_and(|currency| same_currency(currency.word(), DEFAULT_CURRENCY))
        })
    }

    /// A start told the node `assumed` about `(venue, account)`'s currency, by a path that does its own saying
    /// (fxcm's session decides and warns for itself, `vike_fxcm::account::reads`).
    pub(crate) fn note_told(&self, venue: &str, account: &str, assumed: bool) {
        self.with(venue, account, |entry| entry.told_assumed = assumed);
    }

    /// **Bind `(venue, account)`'s memory to the credentials it is read with NOW** (`credentials`: the one-way
    /// fingerprint of the key set the lane holds for the account; `None` = it holds none). The first bind only
    /// records them. A LATER bind to a different key set means the keys were re-pointed under this label (an
    /// account in another currency, maybe): everything remembered under the old keys (a stated currency, an
    /// assumption, what the engine was told, that a warning was said) is forgotten, so the next read decides
    /// afresh and the new account's silence is warned about once again. Called by the lane before every use of
    /// the memory; a test that drives the memory directly never binds and sees no change.
    pub(crate) fn bind(
        &self,
        venue: &str,
        account: &str,
        credentials: Option<CredentialFingerprint>,
    ) {
        let forgot = self.with(venue, account, |entry| match entry.credentials {
            Some(held) if held == credentials => false,
            Some(_) => {
                let had = entry.stated.is_some() || entry.told_assumed || entry.warned;
                *entry = Entry { credentials: Some(credentials), ..Entry::default() };
                had
            }
            None => {
                entry.credentials = Some(credentials);
                false
            }
        });
        if forgot {
            tracing::warn!(
                venue,
                account,
                "{venue}: this account's credentials changed under its label: what the gatewayhub remembered of \
                 its currency (a stated one, an assumed USD) belonged to the old keys and is forgotten; the \
                 next read of the currency decides afresh"
            );
        }
    }

    /// Whether the VENUE has STATED `currency` as `(venue, account)`'s currency to some reader since the credentials
    /// were bound: the proof a rate stamp in `currency` lacks on its own (`SymbolPropertiesWire::account_currency_stated`).
    pub(crate) fn has_stated(&self, venue: &str, account: &str, currency: &str) -> bool {
        let said = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        said.get(&(venue.to_string(), account.to_string()))
            .and_then(|entry| entry.stated)
            .is_some_and(|stated| stated.word().eq_ignore_ascii_case(currency.trim()))
    }
}

/// The warn line of an assumption, in FXCM's words (`vike_fxcm::account::reads`' `assumed_words`), pure so it is pinned.
pub(crate) fn assumed_words(venue: &str, why: &str) -> String {
    format!(
        "{venue} account currency not reported by the venue: assuming {DEFAULT_CURRENCY}, verify with the drill \
         ({why}). The node uses this only for a `demo` account with `policy.account_positions_value_max` set; a \
         live or paper account, or one with no ceiling, keeps refusing a symbol quoted in another currency. \
         Until a start reads the currency from the venue, oanda, ig and fxcm hand the engine no reconcile \
         balance (a figure in the account's real currency would be labelled {DEFAULT_CURRENCY})"
    )
}

/// The venue stated `currency`: remembered for every reader, and said at `info` only when it replaces an assumption.
fn stated(said: &AssumedCurrencySaid, venue: &str, account: &str, currency: Asset) {
    let replaced = said.with(venue, account, |entry| {
        let replaced = entry.warned && entry.stated.is_none();
        entry.stated = Some(currency);
        replaced
    });
    if replaced {
        tracing::info!(
            venue,
            account,
            "{venue}: the venue now states the account's currency ({currency}); the assumed {DEFAULT_CURRENCY} is \
             replaced by it for the next engine"
        );
    }
}

/// The venue stated none (`why`): the currency it stated before, if it ever did (never downgraded, nothing said);
/// else the ruling's USD, [`AccountCurrency::Assumed`] with `why`, and said at `warn` once.
fn fill_in(
    said: &AssumedCurrencySaid,
    venue: &str,
    account: &str,
    why: vike_utility::errors::CarriedRefusal,
) -> AccountCurrency {
    let (stated_before, first) = said.with(venue, account, |entry| match entry.stated {
        Some(currency) => (Some(currency), false),
        None => {
            let first = !entry.warned;
            entry.warned = true;
            (None, first)
        }
    });
    if let Some(currency) = stated_before {
        return AccountCurrency::Stated(currency);
    }
    if first {
        tracing::warn!(venue, account, "{}", assumed_words(venue, &why.rendered()));
    }
    AccountCurrency::Assumed { why }
}

/// **The account's currency for a start's reply.** A stated currency is [`AccountCurrency::Stated`], its bytes as the
/// venue wrote them; a silent read ([`AccountCurrency::Assumed`]) is the currency the venue stated before when it ever
/// did, else the ruling's USD, assumed, said at `warn` once. A read that declined never reaches here (the lane
/// answers `None` for it and writes nothing). The start is the one writer of what the engine was told
/// ([`AssumedCurrencySaid::is_assumed`]).
pub(crate) fn start_currency(
    said: &AssumedCurrencySaid,
    venue: &str,
    account: &str,
    read: AccountCurrency,
) -> AccountCurrency {
    let told = match read {
        AccountCurrency::Stated(currency) => {
            stated(said, venue, account, currency);
            AccountCurrency::Stated(currency)
        }
        AccountCurrency::Assumed { why } => fill_in(said, venue, account, why),
    };
    said.note_told(venue, account, told.is_assumed());
    told
}

/// **The account's currency for a venue's rate source**, which reads it for itself. A stated currency passes through
/// byte for byte (and is remembered, so a later silence cannot undo it); a failed or silent read is the currency the
/// venue stated before, else the ruling's USD (assumed, said once). Never a refusal where the ruling fills in. It
/// writes nothing the balance gate reads: only a start does ([`start_currency`]).
pub(crate) fn source_currency(
    said: &AssumedCurrencySaid,
    venue: &str,
    account: &str,
    read: Result<Asset, String>,
) -> AccountCurrency {
    match read {
        Ok(currency) => {
            stated(said, venue, account, currency);
            AccountCurrency::Stated(currency)
        }
        Err(why) => fill_in(said, venue, account, why.into()),
    }
}

/// **A venue's read of the account's currency as a value**: the word the venue wrote, byte for byte, in an [`Asset`];
/// a failed read keeps its own words. `None` for a word no `Asset` holds (empty, or past [`Asset::MAX_WORD_LEN`]: no
/// venue names one): the venue stated no currency the wire can carry, so a start tells none and assumes none.
pub(crate) fn read_as_asset(read: Result<String, String>) -> Option<Result<Asset, String>> {
    read.map(|word| Asset::from_word(&word)).transpose()
}

/// [`source_currency`] as the facts listers' text. A word no [`Asset`] holds passes through as the venue wrote it,
/// remembered by nobody: no symbol quotes in it.
fn source_word(
    said: &AssumedCurrencySaid,
    venue: &str,
    account: &str,
    read: Result<String, String>,
) -> String {
    let read = match read {
        Ok(word) => match Asset::from_word(&word) {
            Some(currency) => Ok(currency),
            None => return word,
        },
        Err(why) => Err(why),
    };
    source_currency(said, venue, account, read).code().to_string()
}

/// **The currency a venue's FACTS listing reads for itself, with the owner's USD default** (the bridge's
/// `SymbolPropertiesAccountSource::listing` hands it the venue's word the moment it reads it: oanda's `GET /summary`
/// beside its instrument list, the deposit cTrader's asset list NAMES, or in the venue's own words why it names
/// none, `vike_ctrader::symbol_properties::deposit_named`). With credentials it is [`source_currency`]: a named
/// currency passes through untouched, byte for byte, and an unnamed one is the ruling's USD, ASSUMED (flagged to the
/// node by the start's reply, said at `warn` once per state change), where a strict listing refused the WHOLE listing
/// (a same-currency symbol included). With none nothing was asked, so there is no silent API to assume over and the
/// read's own refusal ("no usable credentials") stands. A listing that could not be read at all (the session failed)
/// stays an error, the bridge's: there is nothing to price in any currency then.
///
/// # Errors
/// The read's own words, when the account has no credentials to ask with.
pub(crate) fn lister_currency(
    said: &AssumedCurrencySaid,
    venue: &str,
    account: &str,
    credentialed: bool,
    read: Result<String, String>,
) -> Result<String, String> {
    if credentialed { Ok(source_word(said, venue, account, read)) } else { read }
}

#[path = "assumed_currency_tests.rs"]
#[cfg(test)]
mod assumed_currency_tests;
