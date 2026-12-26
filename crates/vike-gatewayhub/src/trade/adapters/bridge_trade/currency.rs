//! The account's currency a start reads and states: dukascopy's mount and sidecar, the bounded venue reads, and the stamp of what was stated.

use super::*;

impl TradeLaneBridge {
    /// The symbol the process's dukascopy engine was started on: the last SUCCESSFUL start's `AdapterStart::symbol`
    /// this lane saw for the venue, else (a lookup before any start) the symbol `account`'s row STATES
    /// (`vike_config::account_arming::account_symbol`; owner, 2026-11-13: no symbol is compiled in), else nothing (an
    /// account that states none does not run). The money the ledger books at par is that pair's.
    pub(in crate::trade::adapters) fn dukascopy_mount(&self, account: AccountRef) -> String {
        self.dukascopy_mount.lock().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_else(
            || {
                vike_config::account_arming::account_symbol(
                    Some(&self.snapshot().accounts),
                    "dukascopy",
                    &account.label,
                )
                .unwrap_or_default()
                .to_string()
            },
        )
    }

    /// The venue's own answer to "what currency is this account in?" for oanda, ig and ctrader, before any policy:
    /// `None` when this venue/ask reads nothing here, else the read (`Err` is the failure's words). ig reads only
    /// for a start that asks ([`Self::currency_read_is_budgeted`]); an ig row that states no readable currency (the
    /// facts then read it as USD, `IgPropertiesSource::currency_is_assumed`) is a silence, not a statement.
    pub(super) fn account_currency_raw(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<Result<String, String>> {
        Some(match account.venue {
            // ⚠ Bounded like ig's: the start (and a same-start re-ask) holds the session's adapter lock while this
            // asks, and `GET /summary` waits up to the shared agent's 30 s. Nothing is kept of a read that was
            // given up on (the catalog holds no row), so the next ask reads again.
            Venue::Oanda => self.listed_currency::<vike_oanda::CatalogProviderOanda>(account, tier),
            // ⚠ The start holds the session's adapter lock while this asks, and the login and `GET /accounts`
            // each wait up to 30 s: bounded to `CURRENCY_READ_WAIT`. The read is not abandoned (the kept
            // login and row serve the next ask), and only the FIRST start of a source pays for it.
            Venue::Ig if start.read_account_currency => {
                self.ig_account_source(account, tier).and_then(|(_, source)| {
                    let read = source
                        .account_currency_within(CURRENCY_READ_WAIT)
                        .map_err(|e| e.text().to_string())?;
                    if source.currency_is_assumed() {
                        return Err("ig: the account's row states no readable currency".to_string());
                    }
                    Ok(read)
                })
            }
            // Bounded like oanda's: the handshake keeps its own deadline between reads, and this bounds the whole
            // ask (its connect included) under the adapter lock.
            Venue::Ctrader => {
                self.listed_currency::<vike_ctrader::CatalogProviderCtrader>(account, tier)
            }
            _ => return None,
        })
    }

    /// An account-listed venue's statement of the account's currency ([`SymbolPropertiesAccountSource::currency`]: oanda's
    /// `GET /summary`, ctrader's trader-record handshake) on a thread of its own, waited on for [`CURRENCY_READ_WAIT`].
    pub(in crate::trade::adapters) fn listed_currency<C: SymbolPropertiesAccountSource>(
        &self,
        account: AccountRef,
        tier: AccountTier,
    ) -> Result<String, String> {
        self.account_catalog::<C>(account, tier).and_then(|catalog| {
            read_within(CURRENCY_READ_WAIT, "account-currency read", move || catalog.currency())
        })
    }

    /// **What the lane's read of the account's currency came to, for the owner's USD default**
    /// ([`assumed_currency`](super::super::assumed_currency)): `None` where nothing is ever assumed (a tier other than `demo`, a venue with no
    /// currency source, ibkr while the node did not ask for the budgeted read, a dukascopy read that declined, a word
    /// no `Asset` holds: nothing to say, nothing to assume over), else the read as stated or silent (failed or empty:
    /// USD fills in).
    pub(super) fn account_currency_read(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<AccountCurrency> {
        if tier != AccountTier::Demo {
            return None;
        }
        #[cfg(feature = "ibkr")]
        if account.venue == Venue::Ibkr {
            if !start.read_account_currency {
                return None;
            }
            // A word no `Asset` holds tells nothing, as `read_as_asset` reads one.
            return match self.ibkr_account_currency(account, tier, start) {
                Some(currency) => vike_model::Asset::from_word(&currency).map(AccountCurrency::Stated),
                None => Some(AccountCurrency::Assumed {
                    why: "the gateway's account summary stated no base currency (the data lane refused the dial, \
                          the gateway was silent, or the summary carries none)"
                        .into(),
                }),
            };
        }
        if account.venue == Venue::Dukascopy {
            return self.dukascopy_currency_read(account, tier);
        }
        Some(match read_as_asset(self.account_currency_raw(account, tier, start)?)? {
            Ok(currency) => AccountCurrency::Stated(currency),
            Err(why) => AccountCurrency::Assumed { why: why.into() },
        })
    }

    /// What the dukascopy sidecar says about the account's currency, for a `demo` account only
    /// (`vike_dukascopy::ledger::currency_read`): the currency it STATES (whether or not the mounted pair is quoted in
    /// it: the node's mount fence declines an anchor the mount cannot carry, in its own words, as it does for
    /// every other venue), silence from an attached jar that predates the field, and nothing (`None`) while no
    /// sidecar is attached.
    pub(super) fn dukascopy_currency_read(
        &self,
        account: AccountRef,
        tier: AccountTier,
    ) -> Option<AccountCurrency> {
        (tier == AccountTier::Demo)
            .then(|| {
                vike_dukascopy::ledger::currency_read(
                    &vike_dukascopy::feed::process_bus(),
                    &self.dukascopy_mount(account),
                )
            })
            .flatten()
    }

    /// **Add the proof a currency stamp lacks** (`SymbolPropertiesWire::account_currency_stated`): an answer that states the
    /// ledger it is in (`account_currency`) says whether the VENUE named that currency, or the lane's USD default filled
    /// it in (`assumed_currency`: the stamp reads `USD` either way). oanda and ctrader keep what the venue stated in
    /// the currency memory ([`AssumedCurrencySaid::has_stated`]); fxcm's session knows its own decision
    /// (`vike_fxcm::symbol_properties::currency_stated`); every other venue proves nothing (`false`: the node lifts nothing).
    pub(in crate::trade::adapters) fn stamp_stated(
        &self,
        account: AccountRef,
        tier: AccountTier,
        mut wire: SymbolPropertiesWire,
    ) -> SymbolPropertiesWire {
        let Some(asset) = wire.account_currency else { return wire };
        let currency = asset.word();
        wire.account_currency_stated = match account.venue {
            Venue::Fxcm => vike_fxcm::symbol_properties::currency_stated(account.label.text())
                .is_some_and(|stated| stated.eq_ignore_ascii_case(currency.trim())),
            Venue::Oanda | Venue::Ctrader => self.said_for(account, tier).has_stated(
                account.venue.word(),
                account_key(account),
                currency,
            ),
            _ => false,
        };
        wire
    }
}
