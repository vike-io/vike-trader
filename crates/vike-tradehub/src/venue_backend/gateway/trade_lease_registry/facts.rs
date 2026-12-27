//! A symbol's facts over a lease: the look-up and its re-read, the commit to the daemon behind the lease, and the
//! leverage a commit confirmed.

use super::*;
use crate::refusals::NoteTradehubOwnMark;

impl TradeLeaseRegistry {
    /// Whether this node ADMITTED `symbol` into `route_key`'s engine but the account's current
    /// daemon was not told (`TradeLease::has_told`): the daemon behind the lease was replaced, or a
    /// re-teaching it refused. A symbol only looked at (never admitted) is not owed anything. `false`
    /// when the account has no lease: the lookup then names that.
    pub(super) fn daemon_missed(&self, route_key: AccountRef, symbol: &str) -> bool {
        let admitted = self
            .admitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&(route_key, symbol.to_string()));
        admitted
            && self
                .sessions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&route_key)
                .is_some_and(|session| !session.has_told(symbol))
    }

    /// Tell the daemon behind `route_key`'s lease that `symbol` is admitted
    /// (`TradeLease::admit_symbol_confirmed`), one round trip with no lock held, at the bound of the boot
    /// window or the thread's retry round. `None`: the account has no open lease.
    ///
    /// The commit is the one request that may ask the exchange anything: on a venue that posts a leverage the
    /// daemon makes it hold the account's figure for the symbol and reads it back, and the reply names the
    /// figure it SAW. That figure is kept for [`SymbolAdmitter::confirmed_leverage`] (set on `Some`, removed on
    /// `None`; a commit that fails says nothing and leaves what is kept).
    ///
    /// ⚠ **The commit takes seconds on a venue that posts a leverage** (three or four signed reads, at most one
    /// write, a poll to see it took), where it used to be one round trip. Two rules keep that off the paths
    /// that cannot afford it: a symbol the daemon was told and the node holds a figure for is NOT committed
    /// again ([`Self::settled`]: a repeat commit on an actively traded symbol is the one that could move the
    /// leverage under an open position); and a commit that times out or fails is "unconfirmed" and nothing
    /// else: the symbol stays at the engine's own rate, and the daemon, which keeps going, is read back by the
    /// next commit that runs.
    pub(super) fn commit_to_daemon(
        &self,
        route_key: AccountRef,
        symbol: &str,
    ) -> Option<Result<(), String>> {
        self.commit(route_key, symbol).map(|told| told.map_err(|e| e.text().to_string()))
    }

    /// [`Self::commit_to_daemon`], saying whether a failure may heal ([`SymbolPropertiesRequestError::Unavailable`]) or is the
    /// daemon's answer about the symbol ([`SymbolPropertiesRequestError::Refused`]).
    pub(super) fn commit(
        &self,
        route_key: AccountRef,
        symbol: &str,
    ) -> Option<Result<(), SymbolPropertiesRequestError>> {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&route_key)
            .cloned()?;
        // The engine this commit is FOR: a stop (and a start) during the seconds it takes ends it unheard.
        let generation = self.generation(route_key);
        let told = self.ask(route_key, |bound| match bound {
            Some(bound) => session.admit_symbol_confirmed_within(symbol, bound),
            None => session.admit_symbol_confirmed(symbol),
        });
        Some(match told {
            Ok(_) if self.generation(route_key) != generation => {
                tracing::debug!(
                    %route_key, %symbol,
                    "the account's engine changed while the commit ran; its figure is not kept"
                );
                Ok(())
            }
            Ok(figure) => {
                self.keep_leverage(route_key, symbol, figure);
                Ok(())
            }
            Err(e) => Err(e),
        })
    }

    /// Whether a commit for `symbol` has nothing left to do: the account's CURRENT daemon was told the symbol
    /// (`TradeLease::has_told`) and the venue was SEEN holding a leverage for it ([`Self::leverage`]). The
    /// figure is the account's own and fixed for the engine's life (it is read when the engine starts, and a
    /// stop forgets it), so asking again could only find the same answer, or, if the venue's position has
    /// moved meanwhile, move the leverage under it. Residual: a leverage changed at the exchange by hand is
    /// not seen until the engine restarts.
    pub(super) fn settled(&self, route_key: AccountRef, symbol: &str) -> bool {
        self.leverage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&(route_key, symbol.to_string()))
            && self
                .sessions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&route_key)
                .is_some_and(|session| session.has_told(symbol))
    }

    /// Keep (`Some`) or forget (`None`) the leverage a commit confirmed. A figure that is no leverage (below
    /// 1x or not finite: the engine would refuse the whole admission it rides) is no figure.
    ///
    /// `None` after a `Some` removes the figure and says so: the engine cannot be told to forget the row it
    /// holds (a repeat `None` leaves the old per-symbol row), so the symbol stays at the rate last stated, and
    /// the node simply stops restating a figure the venue was not seen holding this time.
    fn keep_leverage(&self, route_key: AccountRef, symbol: &str, figure: Option<f64>) {
        let key = (route_key, symbol.to_string());
        let mut kept = self.leverage.lock().unwrap_or_else(PoisonError::into_inner);
        match figure.filter(|x| x.is_finite() && *x >= 1.0) {
            Some(x) => {
                kept.insert(key, x);
            }
            None => {
                if let Some(was) = kept.remove(&key) {
                    tracing::warn!(
                        %route_key, %symbol,
                        "the venue confirmed no leverage this time (it was seen at {was}x); the engine \
                         keeps the margin rate it has for the symbol"
                    );
                }
            }
        }
    }

    /// `admission` stating the symbol's own margin rate (`1 / leverage`) when a commit confirmed a leverage for
    /// it, else the rate the VENUE states for the symbol (`admission.initial_margin_requirement` as [`Self::lookup`] left it:
    /// IG's `marginFactor`, the facts' `margin_rate`; `None` for every venue that states none), and none
    /// otherwise: what a facts answer carries out, so a refresh restates the rate. A leverage the venue was SEEN
    /// holding is the account's own choice and wins over the venue's standing figure.
    pub(super) fn with_leverage(&self, mut admission: SymbolAdmission) -> SymbolAdmission {
        let confirmed = self
            .leverage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(admission.route_key, admission.symbol.clone()))
            .map(|x| 1.0 / x);
        admission.initial_margin_requirement = confirmed.or(admission.initial_margin_requirement);
        admission
    }

    /// **`admission` under its ACCOUNT's terms, as every reader hands it out** ([`Self::with_leverage`], then the
    /// account's margin mode, decision 0338). On a CASH account ([`Self::is_cash_account`]) the account's mode comes
    /// before the venue's: the symbol is booked `Cash` and margined at no less than 1x, and a perpetual or a dated
    /// future (`vike_catalog::on_futures_lane`) is refused, which a cash account cannot hold
    /// (`crate::refusals::RefusalTradehubSymbol::CashAccountDerivative`). Every other account's admission is
    /// [`Self::with_leverage`]'s, untouched.
    pub(super) fn with_account_terms(
        &self,
        admission: SymbolAdmission,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        let mut admission = self.with_leverage(admission);
        let route_key = admission.route_key;
        if !self.is_cash_account(route_key) {
            return Ok(admission);
        }
        if vike_catalog::on_futures_lane(route_key.venue.word(), &admission.symbol) {
            let refusal = crate::refusals::RefusalTradehubSymbol::CashAccountDerivative {
                symbol: admission.symbol,
                account: route_key.to_string(),
            };
            return Err(SymbolPropertiesRequestError::Refused(refusal.rendered()));
        }
        let cash = vike_model::MarginMode::Cash;
        admission.margin_mode = Some(cash);
        admission.initial_margin_requirement =
            admission.initial_margin_requirement.map(|im| cash.margin_rate_floor(im));
        Ok(admission)
    }

    /// The facts of `symbol` over `route_key`'s lease, ignoring the cache.
    pub(super) fn lookup(
        &self,
        route_key: AccountRef,
        symbol: &str,
    ) -> Result<SymbolAdmission, SymbolPropertiesRequestError> {
        let venue = route_key.venue;
        let session =
            self.sessions.lock().unwrap_or_else(PoisonError::into_inner).get(&route_key).cloned();
        let Some(session) = session else {
            // An account with no trade lease (a `paper` one: it never logs in) is answered by the keyless look-up the
            // root bound (the owner, 2026-11-16: a polymarket paper account's token, like every other venue's
            // symbol, fills at the current quote).
            if let Some(facts) = self.keyless.get().and_then(|keyless| keyless(route_key, symbol)) {
                // ...under the account's terms too: a `paper` cash account's symbol is `Cash`.
                let mut admission = self
                    .keyless_admission(facts, route_key, symbol)
                    .and_then(|admission| self.with_account_terms(admission))?;
                // A PAPER engine's OWN-MARK MOUNT (decision 0243 item 5: its start noted it,
                // [`Self::note_foreign_mount`]) is rated by the pair's own price, the one this node already holds
                // (a read that starts nothing): the ledger's currency is the pair's base, so the rate is one over
                // the mid (`AccountPerQuote::of_mid`, the one orientation law). No price held, or a name the two
                // codes do not orient: no answer, so the engine keeps the rate it has (none yet: an opening order
                // is denied, a closing one never) and nothing is ever rated at par.
                let quote = self
                    .mounts
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&route_key)
                    .filter(|mount| mount.symbol == symbol)
                    .map(|mount| mount.currency);
                if let Some(quote) = quote {
                    let anchor = self
                        .anchored
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .get(&route_key)
                        .cloned();
                    let watcher = self.watcher(venue);
                    let price = watcher
                        .as_ref()
                        .map_err(String::clone)
                        .and_then(|watcher| watcher.door_price(venue.word(), symbol));
                    // The carrier holds words: the note rendered under its id, which the mount timer's warn line says.
                    let (rate, mid) = own_mark_rate(venue, symbol, quote, anchor.as_deref(), price)
                        .map_err(|note| {
                            SymbolPropertiesRequestError::Unavailable(note.rendered())
                        })?;
                    admission.quote_currency = Some(quote);
                    admission.quote_rate = Some(rate.get());
                    admission.rate_as_of_ms = Some(
                        watcher
                            .ok()
                            .and_then(|watcher| {
                                watcher.door_price_made_ms(venue.word(), symbol, mid)
                            })
                            .unwrap_or_else(vike_model::now_ms),
                    );
                }
                return Ok(admission);
            }
            return Err(SymbolPropertiesRequestError::Unavailable(format!(
                "`{route_key}` has no open trade lease at the gatewayhub on this node, so \
                 {venue} cannot be asked about `{symbol}`"
            )));
        };
        let facts = self.ask(route_key, |bound| match bound {
            Some(bound) => session.symbol_facts_within(symbol, bound),
            None => session.symbol_facts(symbol),
        })?;
        // The venue may have just NAMED the currency the engine only assumed: that ends the hold on its cash.
        self.confirm_assumed_anchor(route_key, &facts);
        // THE SYMBOL'S CURRENCY (decision 0183, phase 1). An answer that names none is a symbol quoted in
        // the account's own currency (the daemon's fence is what keeps that true); one that names another
        // is admitted only with a usable, fresh rate, and only for an account the rule lets convert: a
        // refusal here is the symbol NOT admitted, at the boot's re-admission and at the timer as well as
        // at the door, because every one of them asks through this function.
        let quote =
            match super::super::quoted::judge(venue.word(), symbol, &facts, vike_model::now_ms()) {
                Ok(quote) => quote,
                Err(super::super::quoted::SymbolPropertiesVerdict::Refused(why)) => {
                    return Err(SymbolPropertiesRequestError::Refused(why));
                }
                Err(super::super::quoted::SymbolPropertiesVerdict::Unavailable(why)) => {
                    return Err(SymbolPropertiesRequestError::Unavailable(why));
                }
            };
        if quote.is_some()
            && let Some(why) = crate::server::symbol_admission::currency::quote_conversion_refusal(
                venue.word(),
                Some(session.account().tier),
                self.exposure_cap_armed(route_key),
            )
        {
            return Err(SymbolPropertiesRequestError::Refused(format!(
                "{venue}: `{symbol}` is quoted in {} and cannot be admitted: {why}",
                quote.as_ref().map_or("another currency", |q| q.currency.word())
            )));
        }
        if let Some(q) = &quote {
            let anchor = self
                .anchored
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&route_key)
                .cloned();
            let unconfirmed = self
                .unconfirmed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&route_key);
            let Some(anchor) = anchor else {
                // The venue DID state a currency; the engine's mount fence declined to anchor the ledger to it.
                if let Some(why) =
                    self.unanchorable.lock().unwrap_or_else(PoisonError::into_inner).get(&route_key)
                {
                    return Err(SymbolPropertiesRequestError::Refused(format!(
                        "{venue}: `{symbol}` is quoted in {} and is NOT admitted: this account's ledger is not \
                         anchored to its currency, so no rate can be tied to it: {why}",
                        q.currency
                    )));
                }
                return Err(SymbolPropertiesRequestError::Refused(format!(
                    "{venue}: `{symbol}` is quoted in {} and this account's own currency is not known (the \
                     venue's account summary was not read when the account started, or the gatewayhub \
                     predates it), so the rate cannot be tied to a currency the ledger is in. The symbol is \
                     NOT admitted: set the account's `account.active` off and on to start it again",
                    q.currency
                )));
            };
            // A gatewayhub that states the ledger currency its rate is expressed in (ibkr's, which reads the
            // account's currency apart from the start) is held to the one the engine was anchored to: the
            // anchor may have come from the journal when the start could not read it, and a currency that
            // changed meanwhile would put every rate in a unit the engine does not count in.
            match facts.account_currency.as_ref().map(vike_model::Asset::word) {
                Some(stated) if !vike_model::same_currency(stated, &anchor) => {
                    return Err(SymbolPropertiesRequestError::Refused(format!(
                        "{venue}: `{symbol}`'s rate is expressed in {} and this account's engine is anchored \
                         to {anchor}, so the rate is NOT used and the symbol is NOT admitted: the account's \
                         currency changed since the engine was built, or the engine's {anchor} was only \
                         ASSUMED (the venue stated none at its start) and the venue states another one now; \
                         set the account's `account.active` off and on to start it again",
                        stated.trim()
                    )));
                }
                // A venue whose rate always states its ledger (its row's `rate_ledger_stamp` is `Required`: ibkr):
                // one that does not is an answer nobody checked against the anchor (an older or different
                // gatewayhub), and no rate is booked on a unit nobody confirmed. Likewise on an anchor taken from the
                // journal that no stated rate can confirm (`anchor_unconfirmed`): the account may have been
                // re-pointed to another currency since.
                None if unconfirmed
                    || vike_venues::venue_currency::venue_currency_for(venue.word())
                        .rate_ledger_stamp
                        == vike_venues::venue_currency::VenueRateLedgerStamp::Required =>
                {
                    let from = if unconfirmed {
                        ", taken from the journal because the venue did not state the account's currency \
                         when the account started"
                    } else {
                        ""
                    };
                    return Err(SymbolPropertiesRequestError::Refused(format!(
                        "{venue}: `{symbol}`'s rate does not say which currency it is expressed in, so it cannot \
                         be checked against the currency this account's engine is anchored to (the engine is \
                         anchored to {anchor}{from}): the rate is NOT used and the symbol is NOT admitted. \
                         Set the account's `account.active` off and on to start it again"
                    )));
                }
                _ => {}
            }
        }
        // A symbol quoted in the account's OWN money carries no rate, but a gatewayhub that STATES the ledger its
        // answer is in (oanda's, ctrader's, fxcm's and ibkr's) is held to the engine's anchor here too: the
        // notional and the P/L of such a symbol are in that ledger's money, and an engine anchored to another one
        // (an ASSUMED USD the start fell back on, while the venue states EUR now) would book them as its own.
        // An engine with no anchor has nothing to compare with, and an answer that states none is an older
        // gatewayhub's: both are admitted as before.
        if quote.is_none()
            && let Some(stated) = facts.account_currency.as_ref().map(vike_model::Asset::word)
            && let Some(anchor) = self
                .anchored
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&route_key)
                .cloned()
            && !vike_model::same_currency(stated, &anchor)
        {
            return Err(SymbolPropertiesRequestError::Refused(format!(
                "{venue}: `{symbol}` is quoted in the account's own currency, but the gatewayhub's answer is \
                 expressed in {} and this account's engine is anchored to {anchor}, so the answer is NOT used \
                 and the symbol is NOT admitted: the account's currency changed since the engine was built, \
                 or the engine's {anchor} was only ASSUMED (the venue stated none at its start) and the venue \
                 states another one now; set the account's `account.active` off and on to start it again",
                stated.trim()
            )));
        }
        // The symbol the facts are FOR: the one asked, unless the daemon spelled it otherwise (polymarket: a market
        // NAME asked, the outcome's token id answered). The admission, the answer cache and everything the door
        // does next are under THAT spelling, so one position keeps one name.
        let symbol = facts.symbol.as_deref().unwrap_or(symbol);
        let admission = SymbolAdmission {
            route_key,
            symbol: symbol.to_string(),
            grid: SymbolGrid::from_properties(&facts.properties),
            contract_value: facts.contract_value,
            initial_mark: None,
            initial_mark_ms: None,
            quote_currency: quote.as_ref().map(|q| q.currency),
            quote_rate: quote.as_ref().map(|q| q.rate),
            rate_as_of_ms: quote.as_ref().map(|q| q.as_of_ms),
            // The rate the VENUE states for the symbol (IG's `marginFactor`), none for a venue that states none; a
            // figure a COMMIT confirmed (a look asks the exchange nothing) is laid over it just below.
            initial_margin_requirement: facts.margin_rate,
            release: false,
            // The margin mode the venue holds the symbol in, when it is not cross (an isolated-only coin, a
            // spot pair): a daemon sends it only to a lease that asked for it (`modes`, decision 0218).
            margin_mode: facts.margin_mode,
        };
        // The cache keeps the answer BEFORE the leverage and the account's mode are laid over it (the venue's own rate
        // and mode, if any), and every reader lays the CURRENT terms over it ([`Self::with_account_terms`]): a figure
        // forgotten since is not restated from an old answer, and an engine restarted on a cash account reads its own.
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((route_key, symbol.to_string()), (Instant::now(), admission.clone()));
        self.with_account_terms(admission)
    }

    /// The facts of an admitted symbol read AGAIN, whatever their age: the body of [`SymbolAdmitter::refresh`] once
    /// it is due, and what the rate timer ([`Self::refresh_held_rates`]) asks. `None` when the lookup failed,
    /// said at `warn`, with the next try pushed back (a minute for facts, [`RATE_RETRY_AFTER`] for a rate)
    /// instead of repeated on every order while the venue is failing.
    pub(super) fn reread(&self, route_key: AccountRef, symbol: &str) -> Option<SymbolAdmission> {
        let key = (route_key, symbol.to_string());
        match self.lookup(route_key, symbol) {
            Ok(fresh) => Some(fresh),
            Err(why) => {
                let rated = self
                    .answers
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_mut(&key)
                    .map(|entry| {
                        let rated = entry.1.quote_rate.is_some();
                        let rewind = if rated {
                            RATE_FRESH_FOR - RATE_RETRY_AFTER
                        } else {
                            REFRESH_AFTER - RETRY_AFTER
                        };
                        if let Some(at) = Instant::now().checked_sub(rewind) {
                            entry.0 = at;
                        }
                        rated
                    })
                    .unwrap_or(false);
                if rated {
                    tracing::warn!(
                        %route_key, %symbol,
                        "could not re-read an admitted symbol's conversion rate ({why}); the engine \
                         keeps the rate it has, and an opening order is denied once that is 120 s old"
                    );
                } else {
                    tracing::warn!(
                        %route_key, %symbol,
                        "could not refresh an admitted symbol's facts ({why}); the engine keeps its grid"
                    );
                }
                None
            }
        }
    }
}

/// **The rate of a `paper` engine's own-mark mount from the price this node holds of the pair** (decision 0243 item
/// 5), with the mid it was read off, or the note that says why there is none ([`NoteTradehubOwnMark`]). `anchor` is
/// the account's currency as the node noted it, `price` the venue watcher's answer for the pair
/// (`StrategyLaneCexWatcher::door_price`, or why this node has no watcher). The ledger's currency is the pair's base,
/// so the rate is one over the mid (`vike_model::AccountPerQuote::of_mid`, the one orientation law).
/// How often: once per noted paper mount per read of the mount timer, never per message.
pub(super) fn own_mark_rate(
    venue: vike_model::Venue,
    symbol: &str,
    quote: vike_model::Asset,
    anchor: Option<&str>,
    price: Result<Option<f64>, String>,
) -> Result<(vike_model::AccountPerQuote, f64), NoteTradehubOwnMark> {
    let mount = vike_marketdata::Symbol::new(symbol);
    let leg = anchor
        .and_then(|anchor| {
            vike_model::AccountPerQuoteLeg::of_pair_name(symbol, quote.word(), anchor)
        })
        .ok_or_else(|| NoteTradehubOwnMark::NotAPair {
            venue,
            symbol: mount,
            quote,
            account: anchor.unwrap_or("not stated").to_string(),
        })?;
    let mid = price
        .map_err(|error| NoteTradehubOwnMark::PriceUnread { venue, symbol: mount, error })?
        .ok_or(NoteTradehubOwnMark::NoPrice { venue, symbol: mount })?;
    let rate = vike_model::AccountPerQuote::of_mid(leg, mid)
        .map_err(|rate| NoteTradehubOwnMark::NotARate { venue, symbol: mount, rate })?;
    Ok((rate, mid))
}
