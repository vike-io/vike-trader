//! **Every "no" this bridge answers in its own words, one id each** (`vike_errors::error_enum!`, decision 0301):
//! the symbol facts a converting node asks ([`RefusalFxcmSymbol`]) and the subscriptions behind them
//! ([`RefusalFxcmSubscribe`]), the price lane ([`RefusalFxcmPrice`]), the candle archive's history answers
//! ([`RefusalFxcmHistory`], the file reasons [`RefusalFxcmArchiveFile`]), an operator's read of the open orders
//! ([`RefusalFxcmVenueRead`]) and the instrument list ([`RefusalFxcmCatalog`]); and, for code and tests to decide on,
//! why the reconcile session's port answered nothing ([`FaultFxcmSession`]).
//!
//! Each text is byte-identical to the sentence the site built before. Code and tests decide on the VARIANT, never on
//! the words. The seams this crate answers through (`vike_bridge_core::symbol_properties`'s errors,
//! `vike_data::source::SourceError`, `VenueAdapter::venue_read`, `vike_catalog::CatalogError`, the price stream's
//! `vike_data::DataClientError`) carry the refusal with its id (`carried()`). On the price stream a pair held with no
//! session crosses as [`RefusalFxcmPrice::SourceNotReady`] over the source's own words
//! ([`RefusalFxcmPrice::NoSession`]'s): that is the id its wire carries for it.
//!
//! Not here: an order's rejection (its own typed cause, `vike_model::RefusalOrderId`), a log line, and the venue's own
//! words (`crate::reconcile::redial`'s `refuses_credentials`).

use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_model::CONVERSION_HUB;

vike_errors::error_enum! {
    /// Why the facts of a symbol (its row, its quote currency, its conversion rate, the account's currency) are not
    /// answered: `crate::account::quote_rate`, `crate::account::reads`, `crate::symbol_properties`.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalFxcmSymbol with ids RefusalFxcmSymbolId {
        /// The session did not answer the account's currency: nothing is assumed over it.
        CurrencyUnanswered { why: String } => "fxcm.symbol.currency_unanswered":
            "fxcm: the session did not answer the account's currency ({why}); it is not assumed over a \
             session that said nothing",
        PropertiesNotJson { error: String } => "fxcm.symbol.properties_not_json":
            "fxcm: the venue's system properties are not JSON ({error}); the account's currency is not \
             assumed over a malformed answer",
        PropertiesNotObject => "fxcm.symbol.properties_not_object":
            "fxcm: the venue's system properties are not a JSON object; the account's currency is not \
             assumed over a malformed answer",
        OffersNotJson { error: String } => "fxcm.symbol.offers_not_json":
            "fxcm: the Offers table is not JSON ({error})",
        OffersNotArray => "fxcm.symbol.offers_not_array": "fxcm: the Offers table is not a JSON array",
        /// The session's own failure to read the Offers table, in its words.
        OffersUnread { why: String } => "fxcm.symbol.offers_unread": "{why}",
        UnknownType { instrument: String, instrument_type: i32 } => "fxcm.symbol.unknown_type":
            "fxcm: `{instrument}` is an instrument of type {instrument_type}, which is none of the nine the SDK \
             names, so its quote currency is not determinable and it is not admitted",
        ForexMultiplier { instrument: String, multiplier: f64 } => "fxcm.symbol.forex_multiplier":
            "fxcm: `{instrument}` has a contract multiplier of {multiplier} (a forex instrument's is 1), so one \
             unit is not one unit of its base currency and its money is not converted",
        NotAPair { instrument: String } => "fxcm.symbol.not_a_pair":
            "fxcm: `{instrument}` is not a `BASE/QUOTE` pair of two currency codes, so it names no quote currency",
        ContractCurrencyDisagrees { instrument: String, contract_currency: String, base: String } =>
            "fxcm.symbol.contract_currency_disagrees":
            "fxcm: `{instrument}` states ContractCurrency `{contract_currency}` (the base currency of the \
             instrument) and its name says {base}; the two disagree, so its quote currency is not trusted",
        CfdMultiplier { instrument: String, class: &'static str, multiplier: f64 } =>
            "fxcm.symbol.cfd_multiplier":
            "fxcm: `{instrument}` ({class}) has a contract multiplier of {multiplier}, which is not a positive \
             number, so what one unit of it is worth is unknown and it is not admitted",
        CfdCurrencyNotACode { instrument: String, class: &'static str, contract_currency: String } =>
            "fxcm.symbol.cfd_currency_not_a_code":
            "fxcm: `{instrument}` ({class}) states ContractCurrency `{contract_currency}`, which is not a \
             currency code, so its quote currency is not determinable and it is not admitted",
        CfdNameDisagrees { instrument: String, class: &'static str, named: String, native: String } =>
            "fxcm.symbol.cfd_name_disagrees":
            "fxcm: `{instrument}` ({class}) is named like a pair quoted in {named} and states ContractCurrency \
             `{native}`; the two disagree, so its quote currency is not trusted",
        NotInOffers { symbol: String } => "fxcm.symbol.not_in_offers":
            "fxcm: `{symbol}` is not in the venue's Offers table",
        MountTypeUnknown { instrument: String, instrument_type: i32 } => "fxcm.symbol.mount_type_unknown":
            "fxcm: `{instrument}` is of InstrumentType {instrument_type}, a class this bridge does not know, so \
             what one unit of it stands for is unknown",
        SeveralRows { symbol: String, first: String, second: String } => "fxcm.symbol.several_rows":
            "fxcm: `{symbol}` names more than one row of the Offers table (`{first}` and `{second}`), so it is \
             not admitted",
        MarketNotOpen { instrument: String, status: String } => "fxcm.symbol.market_not_open":
            "fxcm: the market for `{instrument}` is not open (trading status `{status}`), so it states no live \
             rate",
        SideNotTradable { instrument: String, bid: String, ask: String } => "fxcm.symbol.side_not_tradable":
            "fxcm: `{instrument}` is not available for trading on a side (bid `{bid}`, ask `{ask}`; only `T` is \
             tradable, not indicative `I` or unavailable `N`), so its quote is not a price or a rate",
        NotTwoSided { instrument: String, bid: f64, ask: f64 } => "fxcm.symbol.not_two_sided":
            "fxcm: `{instrument}` has no two-sided positive quote (bid {bid}, ask {ask})",
        Crossed { instrument: String, bid: f64, ask: f64 } => "fxcm.symbol.crossed":
            "fxcm: the quote of `{instrument}` is crossed (bid {bid} above ask {ask})",
        QuoteUntimed { instrument: String } => "fxcm.symbol.quote_untimed":
            "fxcm: the quote of `{instrument}` carries no time of its own, so its age is not known and it is \
             not a rate",
        QuoteStale { instrument: String, age_s: i64, limit_s: i64 } => "fxcm.symbol.quote_stale":
            "fxcm: the quote of `{instrument}` is {age_s} s old by its own time (the limit is {limit_s} s), so \
             it is not a live rate",
        QuoteAhead { instrument: String, ahead_s: i64 } => "fxcm.symbol.quote_ahead":
            "fxcm: the quote of `{instrument}` is stamped {ahead_s} s ahead of the server clock; the row time \
             and the server time do not share a time frame, so no age is trusted and it is not a rate",
        /// FXCM lists no pair of `from` and `to` in either orientation.
        NoPair { from: String, to: String } => "fxcm.symbol.no_pair":
            "fxcm lists no {from}/{to} or {to}/{from} pair, so one {from} cannot be converted to {to}",
        BothListed { from: String, to: String } => "fxcm.symbol.both_listed":
            "fxcm lists BOTH {from}/{to} and {to}/{from}, so the conversion pair is ambiguous and no rate is \
             chosen",
        NotCurrencyCodes { quote: String, account: String } => "fxcm.symbol.not_currency_codes":
            "fxcm: `{quote}` / `{account}` are not both currency codes, so no pair converts them",
        SameCurrency { quote: String } => "fxcm.symbol.same_currency":
            "fxcm: {quote} is the account's own currency; there is nothing to convert",
        /// A rate composed through the hub whose leg `from -> to` has none, and why.
        ThroughHub { quote: String, account: String, from: String, to: String, why: Box<RefusalFxcmSymbol> } =>
            carries why, "fxcm.symbol.through_hub":
            "fxcm: {quote} is converted to {account} through {CONVERSION_HUB} (no {quote}/{account} or \
             {account}/{quote} pair is listed), and the {from} to {to} leg has no rate: {why}",
        ComposedRateNotFinite { quote: String, account: String } => "fxcm.symbol.composed_rate_not_finite":
            "fxcm: the rate of {quote} in {account} composed through {CONVERSION_HUB} is not a finite \
             positive number",
        PairNotSubscribed { from: String, to: String, instrument: String, subscription: String } =>
            "fxcm.symbol.pair_not_subscribed":
            "fxcm's conversion pair for {from} and {to} is not subscribed for trading: {instrument} \
             (subscription `{subscription}`)",
        DerivedRateNotFinite { instrument: String } => "fxcm.symbol.derived_rate_not_finite":
            "fxcm: the rate derived from `{instrument}` is not a finite positive number",
        NotSubscribed { name: String, subscription: String } => "fxcm.symbol.not_subscribed":
            "fxcm: `{name}` is not subscribed for trading on this login (subscription `{subscription}`)",
        /// Not subscribed, and of a kind the bridge does not subscribe itself (`why`).
        NotSubscribedNotOurs { name: String, subscription: String, why: Box<RefusalFxcmSymbol> } =>
            "fxcm.symbol.not_subscribed_not_ours":
            "fxcm: `{name}` is not subscribed for trading on this login (subscription `{subscription}`); the \
             bridge does not subscribe it: {why}",
        UnusablePrecision { name: String, digits: i32 } => "fxcm.symbol.unusable_precision":
            "fxcm: `{name}` reports an unusable price precision ({digits})",
        NoBaseUnit { name: String } => "fxcm.symbol.no_base_unit":
            "fxcm: `{name}` has no base unit size on the tradable account, so it has no lot",
        NoTerms { name: String, class: &'static str } => "fxcm.symbol.no_terms":
            "fxcm: `{name}` is {class} and the installed shim sends no trading terms (the minimum and maximum \
             order), so it is not admitted: install the shim of this release",
        NoForexForQuote { name: String, class: &'static str, quote: String, account: String } =>
            "fxcm.symbol.no_forex_for_quote":
            "fxcm: `{name}` ({class}) is quoted in {quote}, which no forex pair FXCM lists carries, so it has no \
             conversion to {account} and is not admitted",
        /// A refusal, with what FXCM said about the subscriptions it needed (`said`, joined).
        WithSubscriptionRefusals { why: Box<RefusalFxcmSymbol>, said: String } =>
            carries why, "fxcm.symbol.with_subscription_refusals": "{why}; {said}",
        NoReconcileSession => "fxcm.symbol.no_reconcile_session":
            "fxcm: no reconcile session is running for this account, so the venue's quotes cannot be \
             read (a second login is not opened: FXCM sessions are scarce), and a symbol quoted in \
             another currency stays refused",
        DemoOnly => "fxcm.symbol.demo_only":
            "fxcm: this adapter trades its demo account only (a `demo` account), so no \
             instrument is looked up for any other tier",
        NotAnAccountLabel { text: String } => "fxcm.symbol.not_an_account_label":
            "fxcm: `{text}` is not an account label, so there is no session to ask",
    }
}

vike_errors::error_enum! {
    /// Why a subscription (`SetSubscriptionStatus`, `crate::instrument::subscription`) did not come to pass, or why a
    /// session cannot make one (the gap words, [`Self::GapConnection`] and [`Self::GapOldShim`]).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalFxcmSubscribe with ids RefusalFxcmSubscribeId {
        NotListed { instrument: String } => "fxcm.subscribe.not_listed":
            "fxcm: `{instrument}` is not in the venue's Offers table, so it cannot be subscribed",
        Unbuildable { instrument: String, said: String } => "fxcm.subscribe.unbuildable":
            "fxcm: ForexConnect could not build the request that subscribes `{instrument}`: {said}",
        NotNow { instrument: String, said: String } => "fxcm.subscribe.not_now":
            "fxcm: FXCM could not subscribe `{instrument}` for trading just now (an internal error, a code its \
             list does not name, or the account locked or in the daily rollover); the venue said: {said}",
        Refused { instrument: String, said: String } => "fxcm.subscribe.refused":
            "fxcm: FXCM refused to subscribe `{instrument}` for trading; the venue said: {said}",
        TypeRefused { instrument: String, said: String } => "fxcm.subscribe.type_refused":
            "fxcm: the shim refused to subscribe `{instrument}` for trading ({said}): either its instrument type \
             is none of the nine the SDK names, or the installed shim is older than this binary and subscribes \
             regular forex pairs only (install the shim of this release, or subscribe it in the FXCM platform)",
        OrdersNotPermitted { instrument: String, said: String } => "fxcm.subscribe.orders_not_permitted":
            "fxcm: the account may not trade `{instrument}`: {said}; the bridge does not subscribe an instrument \
             FXCM refuses this account's orders on, so use an account FXCM has enabled for it",
        NotKnownToHaveApplied { instrument: String, said: String } =>
            "fxcm.subscribe.not_known_to_have_applied":
            "fxcm: the subscription of `{instrument}` is not known to have applied: {said}",
        StillReads { instrument: String, status: String } => "fxcm.subscribe.still_reads":
            "fxcm: FXCM answered the request that subscribes `{instrument}` but its Offers row still reads \
             {status} after the wait",
        FailedWithCode { instrument: String, code: i32, said: String } => "fxcm.subscribe.failed_with_code":
            "fxcm: the subscription of `{instrument}` failed with code {code}: {said}",
        Undone { instrument: String, status: String } => "fxcm.subscribe.undone":
            "fxcm: `{instrument}` was subscribed by this bridge earlier in this session and its Offers row \
             reads {status} again, so it was changed at the venue since; the bridge does not subscribe it a \
             second time",
        SessionCannot { instrument: String } => "fxcm.subscribe.session_cannot":
            "fxcm: this session cannot subscribe `{instrument}` for trading",
        CannotItself { instrument: String, gap: String } => "fxcm.subscribe.cannot_itself":
            "fxcm: the bridge cannot subscribe `{instrument}` for trading itself: {gap}",
        NoExport => "fxcm.subscribe.no_export":
            "fxcm: the shim exports no `forex_connect_set_subscription`",
        /// The instrument or the status could not be handed to the shim (an interior NUL), in that error's words.
        BadName { error: String } => "fxcm.subscribe.bad_name": "{error}",
        OtherAnswer => "fxcm.subscribe.other_answer": "fxcm reconcile: expected a subscription answer",
        GapConnection { connection: String, write_connection: &'static str } => "fxcm.subscribe.gap.connection":
            "the session is on the `{connection}` connection and the bridge writes a subscription on \
             `{write_connection}` only (whether a real account may change its own subscription is not \
             measured), so a symbol that is not tradable must be subscribed in the FXCM platform",
        GapOldShim { shim: String } => "fxcm.subscribe.gap.old_shim":
            "the shim this process opened — {shim} — is older than this binary and exports no \
             `forex_connect_set_subscription`; the deploy installs the release's shim from the next deploy on \
             (`docs/ops/fxcm-forexconnect.md`, \"How the shim reaches a box\"), and until then a symbol that is \
             not tradable must be subscribed in the FXCM platform",
    }
}

vike_errors::error_enum! {
    /// Why the price lane (`crate::feed`) prices nothing for a symbol, or refuses a stream's ask.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalFxcmPrice with ids RefusalFxcmPriceId {
        NotAUserName { symbol: String } => "fxcm.price.not_a_user_name":
            "fxcm: `{symbol}` is not an instrument's user name (letters, digits and dots, like EURUSD, XAUUSD or \
             US30.CFD), the name the price lane finds its Offers row by, so it is not priced",
        NotListed { symbol: String } => "fxcm.price.not_listed":
            "fxcm: `{symbol}` is not in the venue's Offers table, so it has no price",
        UnknownType { name: String, instrument_type: i32 } => "fxcm.price.unknown_type":
            "fxcm: `{name}` is an instrument of type {instrument_type}, which is none of the nine the SDK names: \
             the price lane does not price it",
        NotSubscribed { name: String, subscription: String } => "fxcm.price.not_subscribed":
            "fxcm: `{name}` is not subscribed for trading on this login (subscription `{subscription}`), so it \
             has no price",
        /// The row is no live quote (or names several rows), or the lane's source could not read the Offers table, in
        /// the facts' own words.
        Row { why: RefusalFxcmSymbol } => "fxcm.price.row_refused": "{why}",
        Frozen { symbol: String, bid: f64, ask: f64, seconds: u64 } => "fxcm.price.frozen":
            "fxcm: `{symbol}` has shown the same bid {bid} and ask {ask} for {seconds} s while its market reads \
             open: a frozen quote (the row's own time may be a clock that kept moving), so it has no price until \
             either side moves",
        NoSession => "fxcm.price.no_session":
            "fxcm: no reconcile session is running for the default account, so the venue's quotes cannot be read \
             (the price lane asks that session and never opens a login of its own: FXCM sessions are scarce); \
             reconciliation is off, its login failed, or the box's only FXCM account is labelled",
        /// The lane's source has no session to ask, in its own words.
        SourceNotReady { why: String } => "fxcm.price.source_not_ready": "{why}",
    }
}

vike_errors::error_enum! {
    /// The candle archive's answer to a history fetch (`crate::history`): a REFUSAL before anything is sent
    /// ([`Self::is_refused`]), else a fetch that was made and failed.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalFxcmHistory with ids RefusalFxcmHistoryId {
        IntervalNotHeld { interval: String } => "fxcm.history.interval_not_held":
            "fxcm candle archive: {interval:?} is not an interval it holds (only 1m, 1h and 1d: \
             `m1` and `H1` weekly files, `D1` yearly ones)",
        NotAPairName { shown: String } => "fxcm.history.not_a_pair_name":
            "fxcm candle archive: {shown:?} is not a pair name the archive could hold (six upper-case \
             letters, like EURUSD; the store symbol is the archive's folder name)",
        BeforeArchive { start: String } => "fxcm.history.before_archive":
            "fxcm candle archive: the window starts at {start}, before the archive does: its earliest \
             sample is the week of Monday 2012-01-02 (`2012/1`, first row 2012-01-02 03:00 UTC) and \
             nothing was found for 2011. Start the window on or after 2012-01-01 \
             (`--from 2012-01-01`)",
        AfterLastYear { last_year: i64, held_until: i64, to: String } => "fxcm.history.after_last_year":
            "fxcm candle archive: the window reaches {last_year}, and FXCM's yearly 1d files \
             stop at {held_until}: it holds none for a later year.\nFrom the command line: \
             end the window on or before {to} (`--to {to}`), with a `--from` before it; \
             `--days N` windows always end now and always land here.",
        TooManyWeeks {
            start_ms: i64, end_ms: i64, weeks: i64, interval: String, max: i64, span: &'static str
        } => "fxcm.history.too_many_weeks":
            "fxcm candle archive: [{start_ms}, {end_ms}) needs {weeks} weekly {interval} files \
             and one fetch holds at most {max} (about {span}): the call cannot be cancelled once \
             started, so it holds a gatewayhub worker and its bars until the last file is in. \
             Ask for a shorter window, and keep the pieces from overlapping, because a \
             different window over the same days stores them again",
        UnpublishedWeek { end: String, monday: String, hours: i64, minutes: i64, saturday: String } =>
            "fxcm.history.unpublished_week":
            "fxcm candle archive: the window ends at {end}, in or after the trading week of Monday {monday}, \
             which FXCM has not published yet: it publishes a week on the Monday after it ends, and \
             this source counts it as there from {hours:02}:{minutes:02} UTC that Monday.\nFrom the \
             command line: end the window on or before the Saturday before \
             it, {saturday} (`--to {saturday}`); `--days N` windows always end now and always land here.",
        Overlap { what: String, next: i64, previous: i64 } => "fxcm.history.overlap":
            "fxcm candle archive {what}: its first row ({next}) is not after the previous file's last \
             ({previous}); two files overlap, and storing both would duplicate bars",
        /// One file asked could not be used, and why: it shows the file's id (`why`).
        File { url: String, why: RefusalFxcmArchiveFile } => carries why, "fxcm.history.file":
            "fxcm candle archive {url}: {why}",
        /// Weeks or years of the window with no usable file (`count` of them, `listed`, with how many more were not
        /// spelled out), the walk's stop (`not_asked`, empty when it reached the end) and the pieces the archive holds.
        Holes { count: usize, listed: String, not_asked: String, pieces: String } =>
            "fxcm.history.holes":
            "fxcm candle archive: {count} NOT AVAILABLE: {listed}{not_asked}. That is not proof that \
             there were no candles: the archive has holes and truncated weeks, and publishes a week only after \
             it ends. Nothing was stored for this window. The pieces of it the archive holds, as \
             `vike-trader data history fetch` arguments (UTC; keep them from overlapping, because a \
             different window over the same days stores them again): {pieces}",
        /// [`Self::Holes`] where every file asked answered 404 and none was usable: `pair` may be NOT ARCHIVED.
        HolesNotArchived { count: usize, listed: String, not_asked: String, pieces: String, pair: String } =>
            "fxcm.history.holes_not_archived":
            "fxcm candle archive: {count} NOT AVAILABLE: {listed}{not_asked}. That is not proof that \
             there were no candles: the archive has holes and truncated weeks, and publishes a week only after \
             it ends. Nothing was stored for this window. The pieces of it the archive holds, as \
             `vike-trader data history fetch` arguments (UTC; keep them from overlapping, because a \
             different window over the same days stores them again): {pieces}. {pair}: Every file asked \
             answered 404: a symbol the archive does not hold answers exactly this for every window, so it \
             may be NOT ARCHIVED at all (FXCM's public archive holds a few major and cross pairs, the 21 its \
             README lists); a pair it holds answers so only for a window inside one of its holes",
    }
}

impl RefusalFxcmHistory {
    /// Whether this is a refusal made before anything was sent (`SourceError::Refused`), not a fetch that failed.
    #[must_use]
    pub fn is_refused(&self) -> bool {
        matches!(
            self,
            Self::IntervalNotHeld { .. }
                | Self::NotAPairName { .. }
                | Self::BeforeArchive { .. }
                | Self::AfterLastYear { .. }
                | Self::TooManyWeeks { .. }
                | Self::UnpublishedWeek { .. }
        )
    }
}

vike_errors::error_enum! {
    /// Why one archive file (or the request for it) gave no usable rows: inside a [`RefusalFxcmHistory::File`] or a
    /// hole's listing.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalFxcmArchiveFile with ids RefusalFxcmArchiveFileId {
        NotGzip { error: String } => "fxcm.history.file.not_gzip": "not a readable gzip text file ({error})",
        DecompressesPast { cap: u64 } => "fxcm.history.file.decompresses_past": "decompresses past {cap} bytes",
        UnexpectedHeader { got: String, want: &'static str } => "fxcm.history.file.unexpected_header":
            "unexpected header {got:?} (want {want:?})",
        FieldCount { row: usize, fields: usize } => "fxcm.history.file.field_count":
            "row {row}: {fields} fields, want 9",
        BadTime { row: usize, stamp: String } => "fxcm.history.file.bad_time": "row {row}: bad time {stamp:?}",
        BadPrice { row: usize, raw: String } => "fxcm.history.file.bad_price": "row {row}: bad price {raw:?}",
        NotAfter { row: usize, stamp: String } => "fxcm.history.file.not_after":
            "row {row}: time {stamp:?} is not after the previous row's",
        NotNewYorkClose { row: usize, stamp: String } => "fxcm.history.file.not_new_york_close":
            "row {row}: D1 stamp {stamp:?} is not 17:00 New York (21:00 UTC in US summer \
             time, 22:00 otherwise); the file's convention changed or it predates 2007",
        PastOneWeek => "fxcm.history.file.past_one_week": "its rows run past one trading week; not a weekly file",
        TooLarge { max: u64 } => "fxcm.history.file.too_large": "more than {max} bytes",
        Status { status: u16 } => "fxcm.history.file.status": "HTTP {status}",
        /// Every attempt failed transiently; the last failure's words (`HTTP <status>` or the transport's).
        GaveUp { last: String, retries: usize } => "fxcm.history.file.gave_up": "{last} (after {retries} retries)",
        NoRowsKept => "fxcm.history.file.no_rows_kept": "no rows kept: a truncated week",
        ShortWeek { rows: usize, hours: i64, min_hours: i64 } => "fxcm.history.file.short_week":
            "{rows} rows over {hours} hours: a truncated week, a week runs at least {min_hours} hours",
        EndsEarly { end: String } => "fxcm.history.file.ends_early":
            "a week that opens on Sunday but ends {end} UTC: a truncated week, a whole week \
             reaches at least Thursday 12:00 UTC",
        TruncatedYear { bars: usize } => "fxcm.history.file.truncated_year": "{bars} bars kept: a truncated year",
    }
}

vike_errors::error_enum! {
    /// Why an operator's read of the account's open orders (`crate::reconcile::venue_read`) is not answered.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalFxcmVenueRead with ids RefusalFxcmVenueReadId {
        NotRunning => "fxcm.venue_read.not_running":
            "fxcm: this account's reconcile session is not running in this daemon \
             (reconciliation off, or its login has not opened), and this read opens no ForexConnect login of its \
             own (FXCM sessions are scarce); read it while the account's reconcile runs",
        OrdersUnread { error: String } => "fxcm.venue_read.orders_unread":
            "fxcm: the account's orders could not be read: {error}",
        /// The Orders table could not be parsed, in the parser's words.
        OrdersUnparsed { error: String } => "fxcm.venue_read.orders_unparsed": "{error}",
        OrdersNotList => "fxcm.venue_read.orders_not_list": "fxcm's Orders table is not a list",
        CannotListOrders => "fxcm.venue_read.cannot_list_orders":
            "fxcm: this session cannot list the account's orders",
    }
}

vike_errors::error_enum! {
    /// Why the instrument list (`crate::catalog`) cannot be read.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalFxcmCatalog with ids RefusalFxcmCatalogId {
        NoSession => "fxcm.catalog.no_session":
            "no fxcm account's reconcile session is open in this gatewayhub (no fxcm account runs, its \
             reconciliation is off, or its login has not opened yet), so FXCM's Offers table cannot be read; \
             a login of its own is never opened for a list",
    }
}

vike_errors::error_enum! {
    /// Why the reconcile session's port answered nothing (`crate::reconcile::port`'s `Port`): the session's OWN answer, a
    /// failed read included, is not this.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum FaultFxcmSession with ids FaultFxcmSessionId {
        ClientDropping => "fxcm.session.client_dropping": "fxcm reconcile client is being dropped",
        ThreadGone => "fxcm.session.thread_gone": "fxcm reconcile session thread is gone",
        ReplyDropped => "fxcm.session.reply_dropped": "fxcm reconcile session dropped the reply",
        Unanswered { seconds: u64 } => "fxcm.session.unanswered":
            "fxcm reconcile session did not answer within {seconds} s (it is busy or stuck in a call into \
             the venue's library); nothing is assumed about the answer",
    }
}

vike_errors::error_enum! {
    /// **An order, cancel or modify the exec thread refuses in its own words** (decision 0319): each literal is the words
    /// the event always carried, so its `reason` is the refusal's `Display` byte for byte and its `error` the refusal's
    /// `checked_error()`. The session's refusals open with `crate::SESSION_UNAVAILABLE`, the marker a consumer tells a
    /// dead session from a venue reject by (`crate::execution::session`'s `open_session`); a cancel of an order an
    /// earlier process placed says so after it, as `vike_bridge_core::rest::VenueRestRefusing` words it.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalFxcmOrder with ids RefusalFxcmOrderId {
        /// A command while the ForexConnect session is not open; `error` is the login's failure.
        SessionUnavailable { error: String } => outcome NotSent, "fxcm.order.session_unavailable":
            "fxcm session unavailable: {error}",
        /// [`RefusalFxcmOrder::SessionUnavailable`]'s cancel of an order an earlier process placed.
        SessionUnavailableCancel { error: String } => outcome NotSent, "fxcm.cancel.session_unavailable":
            "fxcm session unavailable: {error}; this cancel was NOT sent, and an earlier process placed this order, so \
             the venue may still hold it",
        /// A command that queued during the login that finally opened the session; `error` is the last failure's.
        SessionOpenedLate { error: String } => outcome NotSent, "fxcm.order.session_opened_late":
            "fxcm session unavailable: {error}; the session opened only after this command was sent, so it was not \
             placed: send it again",
        /// [`RefusalFxcmOrder::SessionOpenedLate`]'s cancel of an order an earlier process placed.
        SessionOpenedLateCancel { error: String } => outcome NotSent, "fxcm.cancel.session_opened_late":
            "fxcm session unavailable: {error}; the session opened only after this command was sent, so it was not \
             placed: send it again; this cancel was NOT sent, and an earlier process placed this order, so the venue \
             may still hold it",
        /// A cancel or a modify of an order the exec thread holds no row of (`crate::execution`'s `no_resting_order`).
        NoRestingOrder { order_client_id: String } => outcome NotSent, "fxcm.order.no_resting_order":
            "no resting order for {order_client_id}: this bridge holds none under that id (never placed here, or \
             already ended: filled, cancelled, or removed by the venue, as the other exit of a trade is when one of \
             its exits fills)",
        /// A cancel or a modify of an order re-taught after a gatewayhub restart whose route could not be rebuilt
        /// (`why`).
        Unbuilt { order_client_id: String, why: String } => outcome NotSent, "fxcm.order.unbuilt":
            "fxcm: {order_client_id} was placed before the gatewayhub restarted and may still rest at the venue, but \
             what reaching it needs could not be rebuilt ({why}); this bridge cannot cancel or modify it: do it by \
             hand in the FXCM platform",
        /// The ForexConnect shim is not loaded (`crate::transport::sys::FxcmError::Unavailable`).
        ShimNotLoaded => outcome NotSent, "fxcm.order.shim_not_loaded":
            "FXCM ForexConnect shim not loaded (see `vike_fxcm::sdk_unavailable_reason`)",
        /// A login the venue refused in its own words (`message`).
        LoginRefused { message: String } => outcome NotSent, "fxcm.order.login_refused":
            "FXCM login failed — the venue said: {message}",
        /// A login that failed as the shim observed it (`class`, `crate::transport::sys::LoginFailureClass::label`).
        LoginFailed { class: &'static str, message: String } => outcome NotSent, "fxcm.order.login_failed":
            "FXCM login failed ({class}): {message}",
        /// A native call that returned `code` with the SDK's `message`: a request the VENUE failed
        /// (`crate::execution::event_mapper::REQUEST_FAILED`, `crate::transport::sys::FxcmError::refused`).
        Native { code: i32, message: String } => "fxcm.order.native_error":
            "FXCM native error {code}: {message}",
        /// [`Self::Native`]'s words for a call the shim refused BEFORE the send (no session, no offer, a rate off the
        /// grid, a permission that reads disabled: any code but the venue's and the post-send ones), so nothing was
        /// sent (`crate::transport::sys::FxcmError::refused`).
        NativeNotSent { code: i32, message: String } => outcome NotSent, "fxcm.order.native_error_not_sent":
            "FXCM native error {code}: {message}",
        /// [`Self::Native`]'s words for a write SENT with no usable answer (the shim's post-send codes, FXCM's internal
        /// error): it may have happened (`crate::transport::sys::FxcmError::refused`).
        NativeOutcomeUnknown { code: i32, message: String } => outcome OutcomeUnknown,
            "fxcm.order.native_error_outcome_unknown":
            "FXCM native error {code}: {message}",
        /// The venue deleted an order it had accepted with status `R`; `words` are its reason.
        RejectedAfterAccepting { words: String } => "fxcm.order.rejected_after_accepting":
            "fxcm: the venue rejected the order after accepting it (Orders table status R: {words})",
        /// A close by trade whose time bound ran out before the leg of `trade_id` and `more` legs after it were sent
        /// (`crate::execution::close::close_by_trade`; the order ends canceled after the fills of the legs that were).
        CloseTimeRanOut { trade_id: String, more: usize } => "fxcm.close.time_ran_out":
            "the time bound of one order ran out before trade {trade_id} and {more} more were closed",
        /// A close leg of `units` base units, more than the shim's amount takes.
        CloseAmountNotAFigure { units: i64, trade_id: String } => "fxcm.close.amount_not_a_figure":
            "the amount {units} of trade {trade_id} is not a figure the shim takes",
        /// A later close leg sent with no usable answer (`why`): it may have happened, so no leg follows it.
        CloseLegUnknown { trade_id: String, why: Box<RefusalFxcmOrder> } => outcome OutcomeUnknown,
            "fxcm.close.leg_unknown":
            "trade {trade_id}: the close was sent and its outcome is UNKNOWN ({why}); it may have happened",
        /// A later close leg the shim or the venue refused (`why`).
        CloseLegNotClosed { trade_id: String, why: Box<RefusalFxcmOrder> } => "fxcm.close.leg_not_closed":
            "trade {trade_id} was not closed: {why}",
        /// The venue removed a sent close leg (`oid`, owing `owed` units) unfilled, saying nothing
        /// (`crate::execution::close::CloseTracker`'s miss).
        CloseLegRemoved { owed: i64, oid: String } => "fxcm.close.leg_removed":
            "fxcm: the venue removed the close of {owed} units (order {oid}) without filling it: nothing of it closed",
        /// Two reasons one close ends for, the `earlier` first: legs not sent, or legs the venue removed.
        CloseAndThen { earlier: Box<RefusalFxcmOrder>, then: Box<RefusalFxcmOrder> } => "fxcm.close.and_then":
            "{earlier}; {then}",
        /// A Close Limit every leg of which `missed`, whose limit could not rest as the trade's take-profit either
        /// (`why`, the exit binding's words; `crate::execution::exit_session`'s `rest_missed`).
        MissedCannotRest { missed: Box<RefusalFxcmOrder>, why: Box<RefusalFxcmOrder> } =>
            "fxcm.close.missed_cannot_rest":
            "{missed}; and the limit could not rest as the trade's take-profit: {why}",
        /// A cancel of an exit bound to several trades that left `left` of its `of` legs resting; `legs` names each with
        /// its failure (`crate::execution::exit::group::ExitGroup::cancel`).
        ExitsResting { left: usize, of: usize, legs: String } => "fxcm.cancel.exits_resting":
            "fxcm: {left} of the {of} exits of this order are still resting: {legs}",
        /// [`Self::ExitsResting`] where every leg left was sent a cancel with no answer: each MAY still rest.
        ExitsMayRest { left: usize, of: usize, legs: String } => outcome OutcomeUnknown, "fxcm.cancel.exits_may_rest":
            "fxcm: {left} of the {of} exits of this order may still rest: {legs}",
        /// [`Self::ExitsResting`] where every leg left is one the venue no longer holds (it fired, or was removed).
        ExitsGone { left: usize, of: usize, legs: String } => "fxcm.cancel.exits_gone":
            "fxcm: {left} of the {of} exits of this order are no longer held by the venue: {legs}",
        /// The command's time bound ran out before the legs left were tried.
        ExitsUntried { left: usize, of: usize } => outcome NotSent, "fxcm.cancel.exits_untried":
            "fxcm: {left} of the {of} exits of this order are still resting; the time bound of one command ran out \
             before the rest were tried",
        /// [`Self::ExitsUntried`] after some legs (`legs`) failed.
        ExitsSomeUntried { left: usize, of: usize, legs: String } => "fxcm.cancel.exits_some_untried":
            "fxcm: {left} of the {of} exits of this order are still resting: {legs}; the time bound of one command \
             ran out before the rest were tried",
        /// [`Self::MissedCannotRest`] where an order sent for the take-profit has no answer: it MAY rest.
        MissedCannotRestMayRest { missed: Box<RefusalFxcmOrder>, why: Box<RefusalFxcmOrder> } =>
            outcome OutcomeUnknown, "fxcm.close.missed_cannot_rest_may_rest":
            "{missed}; and the limit could not rest as the trade's take-profit: {why} (an order sent for the \
             take-profit has no answer: it MAY rest at the venue, and reconcile reports it)",
        // ---- The placement and modify seam (`crate::execution::event_mapper`'s `map_placement` and `map_modify`). ----
        /// One of the shared exec loop's refusals (`vike_bridge_core::exec_actor`: an order too old to send, a late close
        /// sized against the venue's trades).
        Shared { why: RefusalBridgeCoreOrder } => carries why, outcome NotSent, "fxcm.order.shared": "{why}",
        /// The instrument could not be subscribed for trading, a DEFINITE refusal (`crate::instrument::subscription`).
        Subscribe { why: RefusalFxcmSubscribe } => carries why, outcome NotSent, "fxcm.order.subscribe": "{why}",
        /// An order the venue refused, with why the bridge did not subscribe its instrument either (`note`, an unknown
        /// outcome of the subscription that let the order go to the venue).
        WithSubscriptionNote { why: Box<RefusalFxcmOrder>, note: RefusalFxcmSubscribe } => carries why,
            "fxcm.order.with_subscription_note": "{why}; {note}",
        /// [`Self::WithSubscriptionNote`] on an order that was NOT SENT (`crate::execution`'s `with_subscription_note`:
        /// a check before the send, or the shim's refusal before it).
        WithSubscriptionNoteNotSent { why: Box<RefusalFxcmOrder>, note: RefusalFxcmSubscribe } => carries why,
            outcome NotSent, "fxcm.order.with_subscription_note_not_sent": "{why}; {note}",
        /// The order's USER name names no kept row (no list, no row, or two), in the catalog's words
        /// (`crate::instrument::names::names_among`).
        KeptName { why: String } => outcome NotSent, "fxcm.order.kept_name": "fxcm: {why}",
        /// The session could not read the instrument's base unit size (`error`), so no lot count is known.
        BaseUnitUnread { instrument: String, error: Box<RefusalFxcmOrder> } => outcome NotSent,
            "fxcm.order.base_unit_unread":
            "fxcm could not read the base unit size for {instrument} ({error}), so `qty` cannot be converted to a lot \
             count. Refusing rather than assuming a multiplier",
        /// The venue's base unit size is not a positive finite number (`crate::execution::event_mapper::lots_for`).
        BaseUnitNotPositive { base_unit_size: f64 } => outcome NotSent, "fxcm.order.base_unit_not_positive":
            "fxcm cannot size an order: the venue reported a base unit size of {base_unit_size} for this instrument, \
             which is not a positive finite number. Nothing can be converted from it, and guessing a multiplier is how \
             a size nobody chose gets placed",
        QtyNotPositive { qty: f64 } => outcome NotSent, "fxcm.order.qty_not_positive":
            "fxcm: qty {qty} is not a positive, finite size in base units",
        /// `qty` is no whole number of lots; `below` and `above` are the placeable sizes on either side.
        NotWholeLots { base_unit_size: f64, qty: f64, below: f64, above: f64 } => outcome NotSent,
            "fxcm.order.not_whole_lots":
            "fxcm places whole LOTS of {base_unit_size} base units: qty {qty} is not a multiple of that, and this \
             venue has no way to place a fraction of a lot (the shim sets `Amount = base_unit * lots` with an integer \
             lot count). The nearest placeable sizes are {below} and {above}. Rounding to one of them is what this \
             adapter used to do silently, which is why it refuses instead",
        TooManyLots { qty: f64, lots: f64, base_unit_size: f64 } => outcome NotSent, "fxcm.order.too_many_lots":
            "fxcm: qty {qty} is {lots} lots of {base_unit_size} base units, which exceeds the shim's i32 `lots` \
             parameter",
        /// An order type word this build does not know (`crate::execution::event_mapper::kind_refusal`).
        KindUnrecognized { word: String } => outcome NotSent, "fxcm.order.kind_unrecognized":
            "fxcm cannot place an unrecognised order type `{word}` — it would rest as a plain limit entry, which is \
             not what that kind means; order refused",
        /// A known kind this adapter places no order of.
        KindNotPlaced { order_type: String } => outcome NotSent, "fxcm.order.kind_not_placed":
            "fxcm places only `market`, `limit` and (as a trade's protective order) `stop` orders; `{order_type}` is \
             not one of them and would otherwise rest as a plain limit entry, which is not what that kind means",
        /// A kind the routing has no shape for (`crate::execution::close::CloseDesk::route_order`).
        NoSuchKind { order_type: String } => outcome NotSent, "fxcm.order.no_such_kind":
            "fxcm places no `{order_type}` order",
        LimitPriceNotARate { px: f64 } => outcome NotSent, "fxcm.order.limit_price_not_a_rate":
            "fxcm: limit price {px} is not a positive, finite rate; order refused",
        /// A modify that names a new size (`new_qty`) other than the order's (`order_qty`): fxcm moves the rate only.
        ModifySize { new_qty: f64, order_qty: f64 } => outcome NotSent, "fxcm.modify.size":
            "fxcm modifies the price of a resting order only: a new size ({new_qty}, was {order_qty}) is not \
             supported. Cancel it and place a new order at the new size",
        ModifyPriceNotARate { px: f64 } => outcome NotSent, "fxcm.modify.price_not_a_rate":
            "fxcm: modify price {px} is not a positive, finite rate",
        ModifyNoPrice => outcome NotSent, "fxcm.modify.no_price":
            "fxcm modifies the price of a resting order only, and this modify names none",
        /// A modify to `requested` whose reply was lost (`why`) and whose read-back still shows `rate`
        /// (`crate::execution::event_mapper::resolve_unknown_modify`).
        ModifyNotConfirmed { requested: f64, why: String, rate: f64 } => outcome OutcomeUnknown,
            "fxcm.modify.not_confirmed":
            "fxcm modify to {requested} got no confirmed answer ({why}); NOT confirmed: the venue still shows {rate} \
             but the edit may still apply, reconcile decides",
        /// [`Self::ModifyNotConfirmed`] on a shim that cannot read the order back.
        ModifyUnreadable { requested: f64, why: String } => outcome OutcomeUnknown, "fxcm.modify.unreadable":
            "fxcm modify to {requested} got no confirmed answer ({why}) and this shim cannot read the order back: its \
             rate is UNKNOWN until reconcile reports it",
        /// [`Self::ModifyNotConfirmed`] whose read-back failed (`error`).
        ModifyReadBackFailed { requested: f64, why: String, error: String } => outcome OutcomeUnknown,
            "fxcm.modify.read_back_failed":
            "fxcm modify to {requested} got no confirmed answer ({why}) and the order could not be read back \
             ({error}): its rate is UNKNOWN until reconcile reports it",
        // ---- Routing a reduce-only order on a hedging account (`crate::execution::close::route`). ----
        StopOnNetting => outcome NotSent, "fxcm.exit.stop_on_netting":
            "fxcm places a stop only as an order bound to a trade, and a netting account has no per-trade orders: a \
             stop is not available on this account",
        /// A stop that is not reduce-only, on an account of `mode` (`crate::execution::close::position_mode_words`).
        StopNotReduceOnly { mode: &'static str } => outcome NotSent, "fxcm.exit.stop_not_reduce_only":
            "fxcm refuses a stop that is not reduce-only on {mode}: it would rest as an entry order, which OPENS a new \
             trade when it is hit. Its stop is the protective order of a trade: send it reduce-only",
        LimitUnpriced { mode: &'static str } => outcome NotSent, "fxcm.close.limit_unpriced":
            "fxcm refuses a reduce-only LIMIT order with no price on {mode}: unpriced, it would rest as an entry order \
             at a fixed distance from the quote, which OPENS a new trade when it is hit. Name the price it rests at, or \
             close with a reduce-only market order",
        /// A close of `instrument` of UNKNOWN outcome `age_s` ago holds further reduce-only closes for `left_s` more
        /// seconds of `hold_s` (`crate::execution::close::CloseHolds`).
        CloseHeld { instrument: String, age_s: u64, left_s: u64, hold_s: u64 } => outcome NotNow,
            "fxcm.close.held":
            "fxcm: a close of {instrument} was sent {age_s} s ago and the venue gave no usable answer, so it MAY have \
             happened (only its request id came back, so its fill cannot be routed and the node may still show the \
             position). A further reduce-only close of {instrument} is refused for {left_s} more s (the hold is \
             {hold_s} s) rather than risk closing a second trade; the venue's open trades are the truth (`trade \
             reconcile ls` shows the difference), and a close sent after the hold is planned against them",
        /// The shim (`shim`, `crate::transport::loader::describe_shim_path`) exports none of `missing` (joined), so it
        /// cannot close a trade by its id (`crate::transport::sys::FxcmSession::close_gap`).
        CloseGap { shim: String, missing: String } => outcome NotSent, "fxcm.close.gap":
            "the shim this process opened — {shim} — exports no `{missing}`, so it cannot close a trade by its id. On \
             a hedging account an opposite market order OPENS a second trade instead of closing the first, so this \
             order is refused rather than sent. Reinstall the shim built from this release with `just fxcm-package \
             <root> <shim>`; `docs/ops/fxcm-forexconnect.md` is the operator page",
        /// [`Self::CloseGap`] for a close under a price (`crate::transport::sys::FxcmSession::close_limit_gap`).
        CloseLimitGap { shim: String, missing: String } => outcome NotSent, "fxcm.close.limit_gap":
            "the shim this process opened — {shim} — exports no `{missing}`, so it cannot close a trade by its id \
             never worse than a price. The market already reaches this reduce-only LIMIT, so the trade's own \
             take-profit would sit on the wrong side of it and the venue refuses that: this order is refused rather \
             than sent. Reinstall the shim built from this release with `just fxcm-package <root> <shim>`; \
             `docs/ops/fxcm-forexconnect.md` is the operator page",
        /// [`Self::CloseGap`] for a trade-bound exit (`crate::transport::sys::FxcmSession::exit_gap`).
        ExitGap { shim: String, missing: String } => outcome NotSent, "fxcm.exit.gap":
            "the shim this process opened — {shim} — exports no `{missing}`, so it cannot place a stop or a \
             take-profit bound to a trade. On a hedging account the only order it could send instead is an ENTRY \
             order, which OPENS a new trade when it is hit, so this order is refused rather than sent. Reinstall the \
             shim built from this release with `just fxcm-package <root> <shim>`; `docs/ops/fxcm-forexconnect.md` is \
             the operator page",
        // ---- A close by trade id (`crate::execution::close::close_by_trade`) and an exit's bind (`crate::execution::exit`).
        /// The open trades could not be read (`error`): nothing was sent.
        OpenTradesUnread { error: Box<RefusalFxcmOrder> } => outcome NotSent, "fxcm.order.open_trades_unread":
            "fxcm could not read the account's open trades, so nothing was sent: {error}",
        /// The open trades could not be parsed (`crate::execution::close::parse_open_trades`'s words).
        OpenTradesUnparsed { why: String } => "fxcm.order.open_trades_unparsed": "fxcm: {why}",
        /// The exits resting on the trades could not be read (`error`): nothing was sent.
        OpenExitsUnread { error: Box<RefusalFxcmOrder> } => outcome NotSent, "fxcm.exit.open_exits_unread":
            "fxcm could not read the account's resting exits, so nothing was sent: {error}",
        /// The resting exits could not be parsed (`crate::execution::exit::parse_open_exits`'s words).
        OpenExitsUnparsed { why: String } => "fxcm.exit.open_exits_unparsed": "fxcm: {why}",
        /// No `held` (`long`/`short`) trade on `instrument` faces a reduce-only `order` (`buy`/`sell`) of `units`.
        NoTradeToClose { held: &'static str, instrument: String, order: &'static str, units: i64 } =>
            "fxcm.close.no_trade":
            "fxcm: no open {held} trade on {instrument} for a reduce-only {order} of {units} to close; a reduce-only \
             order never opens one",
        NoClosingOrderSent => "fxcm.close.none_sent": "fxcm: no closing order was sent",
        /// The `what` (`trigger price`, `limit price`) of an exit is not a rate (`crate::execution::exit::exit_shape`).
        ExitRateNotARate { what: &'static str, p: f64 } => outcome NotSent, "fxcm.exit.rate_not_a_rate":
            "fxcm: the {what} {p} is not a positive, finite rate; order refused",
        ExitRateMissing { what: &'static str } => outcome NotSent, "fxcm.exit.rate_missing":
            "fxcm: the {what} is missing; order refused",
        StopWithLimitPrice => outcome NotSent, "fxcm.exit.stop_with_limit_price":
            "fxcm refuses a stop that also names a limit `price` (a stop-LIMIT): its stop is a market stop that closes \
             its trade at the venue's price",
        StopTriggerSource => outcome NotSent, "fxcm.exit.stop_trigger_source":
            "fxcm triggers a stop on its own quote (the bid for a sell, the ask for a buy): a mark or index trigger \
             cannot be chosen, and the venue's own is not substituted for it",
        ExitKindNotBound { order_type: String } => outcome NotSent, "fxcm.exit.kind_not_bound":
            "fxcm binds only a `stop` and a `limit` to a trade; `{order_type}` is neither",
        /// No `held` trade on `instrument` for a reduce-only `order` `word` (`stop`/`limit`) of `units` to bind to
        /// (`crate::execution::exit::plan_exits`).
        NoTradeToBind {
            held: &'static str, instrument: String, order: &'static str, word: &'static str, units: i64
        } => "fxcm.exit.no_trade":
            "fxcm: no open {held} trade on {instrument} for a reduce-only {order} {word} of {units} to bind to; a \
             reduce-only order never opens one, and this venue's {word} is bound to a trade",
        /// Every facing trade already carries a `word`; `blocking` names those exits.
        EveryTradeBound { held: &'static str, instrument: String, word: &'static str, blocking: String } =>
            "fxcm.exit.every_trade_bound":
            "fxcm: every open {held} trade on {instrument} already has a {word} bound to it ({blocking}); the venue \
             allows one stop and one take-profit per trade: modify or cancel that one instead of placing another. (An \
             exit this node did not place, as after a restart, is taken over by a {word} of its own rate and trade \
             size)",
        /// No free trade, nor the oldest added up, holds `units`; `sizes` lists the free ones.
        NoWholeTrades {
            word: &'static str, held: &'static str, instrument: String, units: i64, sizes: String
        } => "fxcm.exit.no_whole_trades":
            "fxcm: a {word} binds to WHOLE trades and neither one of the free {held} trades on {instrument} nor the \
             oldest of them added up holds exactly {units} units (free, oldest first: {sizes}). The venue refuses an \
             exit for a part of a trade (ORA-20134), so ask for the size of one trade, or of the oldest trades added up",
        /// An exit leg of `units` base units, more than the shim's amount takes (`crate::execution::exit::place_plan`).
        ExitAmountNotAFigure { units: i64, trade_id: String } => "fxcm.exit.amount_not_a_figure":
            "fxcm: the amount {units} of trade {trade_id} is not a figure the shim takes",
        /// The time bound ran out before the leg on `trade_id`, `done` of `of` placed.
        ExitTimeRanOut { word: &'static str, trade_id: String, done: usize, of: usize } =>
            "fxcm.exit.time_ran_out":
            "fxcm: the time bound of one order ran out before the {word} on trade {trade_id} ({done} of {of} trades \
             were done), so the order is refused whole",
        /// A later leg of an exit over `trades` trades was sent with no usable answer: it MAY rest.
        ExitLegUnknown { word: &'static str, trades: usize, trade_id: String } => outcome OutcomeUnknown,
            "fxcm.exit.leg_unknown":
            "fxcm: the {word} covers {trades} trades and the {word} sent for trade {trade_id} got no usable answer and \
             MAY rest at the venue, so the order's outcome is UNKNOWN",
        /// A later leg of an exit over `trades` trades was refused (`error`).
        ExitLegRefused { word: &'static str, trades: usize, trade_id: String, error: Box<RefusalFxcmOrder> } =>
            "fxcm.exit.leg_refused":
            "fxcm: the {word} covers {trades} trades and the {word} for trade {trade_id} was refused: {error}, so the \
             order is refused whole",
        /// A bind that failed after placing legs (`why`), with what became of them (`tail`,
        /// `crate::execution::exit::remove_placed`'s words).
        Abandoned { why: Box<RefusalFxcmOrder>, tail: String } => carries why, "fxcm.exit.abandoned": "{why}{tail}",
        ExitBoundNoTrade => "fxcm.exit.bound_no_trade": "fxcm: the exit bound no trade",
        /// A Close Limit never worse than `rate` the venue refused (`missed`) whose limit could not rest as the trade's
        /// take-profit either (`why`; `crate::execution::exit_session`'s `rest_refused`).
        CloseLimitRefusedCannotRest {
            rate: f64, missed: Box<RefusalFxcmOrder>, why: Box<RefusalFxcmOrder>
        } => "fxcm.close.limit_refused_cannot_rest":
            "fxcm: the close never worse than {rate} was refused ({missed}), and the limit could not rest as the \
             trade's take-profit either: {why}",
        /// The venue rejected a sent close leg (`oid`, owing `owed` units) after accepting it (`why`, its
        /// [`Self::RejectedAfterAccepting`]; `crate::execution::close::CloseTracker`'s miss).
        CloseLegRejected { owed: i64, oid: String, why: Box<RefusalFxcmOrder> } => "fxcm.close.leg_rejected":
            "fxcm: the venue removed the close of {owed} units (order {oid}) without filling it ({why}): nothing of \
             it closed",
        // ---- A modify of an exit (`crate::execution::exit::group`). ----
        ExitSizeNotWhole { new_qty: f64 } => outcome NotSent, "fxcm.modify.exit_size_not_whole":
            "fxcm: the new size {new_qty} is not a positive whole number of base units; modify refused",
        ExitModifyNamesNeither => outcome NotSent, "fxcm.modify.exit_names_neither":
            "fxcm modifies the price or the size of a resting exit, and this modify names neither",
        /// An exit rebuilt after a restart beside others of its rate on `instrument` that no order names.
        ExitTakenOverModify { word: &'static str, instrument: String } => "fxcm.modify.exit_taken_over":
            "fxcm: this {word} was taken over after a gatewayhub restart, and other {word}s of its rate rest on \
             {instrument} that no order of this node names: it may be one leg of several whose others cannot be \
             found, and a modify would move this one alone. Cancel it and place the {word} again",
        RepriceTimeRanOut { word: &'static str, trade_id: String } => "fxcm.modify.reprice_time_ran_out":
            "the time bound of one command ran out before the {word} on trade {trade_id} was moved",
        RepriceLegRefused { word: &'static str, trade_id: String, error: Box<RefusalFxcmOrder> } =>
            "fxcm.modify.reprice_leg_refused": "the {word} on trade {trade_id} was not moved: {error}",
        /// A reprice that stopped (`why`) and put back every leg it had moved.
        RepricePutBack { why: Box<RefusalFxcmOrder> } => "fxcm.modify.reprice_put_back":
            "fxcm: {why}; the exits that had moved were put back, so no rate changed",
        /// A reprice that stopped (`why`) and could not put back the legs `stuck` names.
        RepriceStuck { why: Box<RefusalFxcmOrder>, stuck: String } => "fxcm.modify.reprice_stuck":
            "fxcm: {why}; these could NOT be put back, so the exits rest at different rates until the next modify: \
             {stuck}",
        ExitSizeLeavesNothing { total: i64, word: &'static str, filled: i64 } =>
            "fxcm.modify.exit_size_leaves_nothing":
            "fxcm: the new size {total} leaves nothing for the {word} to cover ({filled} already fired); cancel the \
             order instead",
        ExitTooFewFree { got: i64, word: &'static str, need: i64 } => "fxcm.modify.exit_too_few_free":
            "fxcm: only {got} more units of open trades are free for the {word} (asked for {need} more): a {word} never \
             covers more than the position holds",
        /// A grow whose placement (`why`) was sent with no answer: a leg MAY rest.
        ExitGrowMayRest { why: Box<RefusalFxcmOrder>, word: &'static str } => outcome OutcomeUnknown,
            "fxcm.modify.exit_grow_may_rest":
            "{why} (a {word} it sent MAY rest at the venue: reconcile will list it)",
        /// A smaller size that is no sum of the legs' whole trades (`trades`, the reachable `totals`).
        ExitNotWholeTotals { word: &'static str, trades: String, totals: String } =>
            "fxcm.modify.exit_not_whole_totals":
            "fxcm: the {word} covers whole trades ({trades}), so a smaller size must be one of these totals: {totals}; \
             the venue refuses an exit for a part of a trade (ORA-20134)",
        ShrinkTimeRanOut => "fxcm.modify.shrink_time_ran_out": "the time bound of one command ran out",
        ShrinkLegGone { order_id: String, trade_id: String } => "fxcm.modify.shrink_leg_gone":
            "order {order_id} on trade {trade_id} is no longer held by the venue (it fired or was removed; its own \
             event follows)",
        ShrinkLegNotRemoved { order_id: String, trade_id: String, error: Box<RefusalFxcmOrder> } =>
            "fxcm.modify.shrink_leg_not_removed": "order {order_id} on trade {trade_id} was not removed: {error}",
        /// A shrink that stopped (`why`) with the order at `total`.
        ShrinkStopped { total: i64, why: Box<RefusalFxcmOrder> } => "fxcm.modify.shrink_stopped":
            "fxcm: the size was lowered only as far as {total}: {why}",
    }
}

vike_errors::error_enum! {
    /// **What this bridge says of the account's ForexConnect session on its link** (`crate::account::venue_link`'s
    /// `from_status` and `login_failed`): the SDK's session status in words, and what each costs the orders. A note, not
    /// a refusal (decision 0319, the observe spec's §3 row L). A failed login's reason rides as a `Text` param
    /// ([`NoteFxcmLink::LoginSaid`]).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteFxcmLink with ids NoteFxcmLinkId {
        /// `O2GSessionStatus::Disconnected`.
        SessionDisconnected => "fxcm.link.session.disconnected": "the ForexConnect session is Disconnected",
        /// `Connecting`.
        SessionConnecting => "fxcm.link.session.connecting": "the ForexConnect session is Connecting",
        /// `TradingSessionRequested`.
        SessionTradingRequested => "fxcm.link.session.trading_requested":
            "the ForexConnect session is asking for a trading session this bridge never selects",
        /// `Reconnecting`.
        SessionReconnecting => "fxcm.link.session.reconnecting":
            "the ForexConnect session is Reconnecting (the SDK reconnects by itself)",
        /// `Disconnecting`.
        SessionDisconnecting => "fxcm.link.session.disconnecting": "the ForexConnect session is Disconnecting",
        /// `SessionLost`.
        SessionLost => "fxcm.link.session.lost": "the ForexConnect session is SessionLost",
        /// `PriceSessionReconnecting`.
        SessionPriceReconnecting => "fxcm.link.session.price_reconnecting":
            "the ForexConnect session is reconnecting its PRICE session",
        /// `ConnectedWithNeedToChangePassword`.
        SessionPasswordChange => "fxcm.link.session.password_change":
            "the ForexConnect session is connected, but FXCM requires the login's password to be changed",
        /// The exec thread's refusal reason for a login that failed.
        LoginSaid { words: String } => "fxcm.link.login_said": "{words}",
        /// What a session the SDK gave up on costs (a FINAL state).
        Lost => "fxcm.link.lost":
            "every order is refused: the ForexConnect SDK reconnects no more, and the gatewayhub rebuilds the session \
             (it logs in again, at the FX open while the market is closed)",
        /// What a price session reconnecting costs.
        PricesStale => "fxcm.link.prices_stale":
            "the trading session may still take orders, but prices read off the session may be stale until FXCM's \
             price session is back",
        /// What a password FXCM wants changed costs.
        PasswordRefusals => "fxcm.link.password_refusals": "orders may be refused until the password is changed",
        /// What a refused credential costs: nothing logs in again.
        LoginRefused => "fxcm.link.login_refused":
            "every order is refused and nothing logs in again: change the key, then set the account's \
             `account.active` off and on",
        /// What a failed login the bridge retries costs.
        LoginRetrying => "fxcm.link.login_retrying":
            "every order is refused while the bridge logs in again by itself, at growing pauses",
    }
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;
