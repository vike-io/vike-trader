//! dukascopy's refusals, declared once (`vike_errors::error_enum!`, decision 0301): each has its id and its ONE
//! text, and code and tests decide on the variant, never on the words. Every id is published in the workspace's
//! `refusals.json` (`crates/vike-backend/tests/refusal_catalog.rs`). The account-resolution refusal is
//! `crate::account::pick`'s `RefusalDukascopy`, declared where it is resolved.
//!
//! A refusal leaves this crate as its text where the shared seam carries a `String`
//! (`vike_bridge_core::symbol_properties::SymbolPropertiesError`, `vike_model::QuoteRateError`,
//! `vike_bridge_core::ticks::TicksError`, the reconcile client, `venue_read`, a `ProcessExclusive` sentence): its
//! `Display`, byte for byte the words it had before it was typed.

vike_errors::error_enum! {
    /// Why an account does NOT RUN, in the words the start logs and the gatewayhub's status reads.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDukascopyStart with ids RefusalDukascopyStartId {
        /// Another account of this process holds the one JForex sidecar (`ProcessExclusive::held_by_another`).
        SidecarHeldByAnother { label: String, holder: String } => "dukascopy.start.sidecar_held_by_another":
            "dukascopy account `{label}` is NOT RUNNING: this process runs ONE JForex sidecar and `{holder}` holds it. \
             Two sidecars share one JForex platform cache (the Java bridge sets no cache directory) and a corrupted \
             cache makes EVERY login fail until the directory is deleted, so exactly one dukascopy account is armed \
             per process. WHICH one is the account table's to choose: an ACTIVE labelled dukascopy row above `paper` \
             takes it, and with no such row the DEFAULT account keeps it. To trade both at once, give the second \
             account its own project folder (its own VIKE_SETTINGS_DIR and credential store) and run a second \
             process there; `crates/vike-gatewayhub/src/trade/adapters/exclusive.rs`'s `pick_holder` carries the rule \
             and `crates/bridges/dukascopy/src/adapter.rs`'s module doc names the measurement that retires it",
        /// The process-level backstop: a second account asks for a sidecar (`ProcessExclusive::already_claimed`).
        SidecarAlreadyClaimed { label: String } => "dukascopy.start.sidecar_already_claimed":
            "dukascopy account `{label}` is NOT RUNNING: this process already runs a JForex sidecar and a SECOND one \
             is refused. Two sidecars share one JForex platform cache (the Java bridge sets no cache directory), and a \
             corrupted cache makes EVERY login fail until the directory is deleted — so admitting the second account \
             could take the FIRST one off the venue. Run the second account in its own project folder (its own \
             VIKE_SETTINGS_DIR and credential store) until per-sidecar cache directories are proven; \
             `crates/bridges/dukascopy/src/adapter.rs`'s module doc names the measurement that retires this",
        /// The JNLP address row is no JNLP: the sidecar would hang on it, so nothing is started.
        JnlpNotAJnlp { url: String } => "dukascopy.start.jnlp_not_a_jnlp":
            "dukascopy: the demo login rest jnlp address row `{url}` is not a JNLP URL (it does not end in `.jnlp`); \
             the sidecar would hang on it, so nothing is started. Fix it with `vike-trader config url unset dukascopy \
             demo login rest --product jnlp` or `config url set`",
        /// The account's sidecar is down; `why` is what it said when it ended (`crate::feed::start_failure`).
        SidecarWouldNotStart { why: String } => "dukascopy.start.sidecar_would_not_start":
            "the JForex sidecar would not start: {why}",
    }
}

vike_errors::error_enum! {
    /// Why an instrument the gatewayhub asks this venue's facts of is not admitted, or its facts cannot be had now
    /// (`crate::instrument::any_symbol`, `crate::ledger`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalDukascopyProperties with ids RefusalDukascopyPropertiesId {
        /// The account's list carries no row of the wire name; `count` is the list's size.
        NotOnList { wire: String, count: usize } => "dukascopy.properties.not_on_list":
            "dukascopy: `{wire}` is not on the account's instrument list ({count} instruments, as the JForex sidecar \
             stated them at its login), so there is no statement of its price grid and quote currency; it is not an \
             instrument this account can trade",
        /// A coin, which the SDK types `kind`; `group` is the venue's grouping of it.
        Coin { pair: String, kind: &'static str, group: String } => "dukascopy.properties.coin":
            "dukascopy: `{pair}` is a coin typed {kind} in the SDK (the venue lists it in {group}), and the SDK's FOREX \
             amount defaults are not a statement about a coin's unit",
        /// Quoted in a minor unit (pence) no conversion pair carries; `unit_words` names it.
        MinorUnit { pair: String, unit_words: String } => "dukascopy.properties.minor_unit":
            "dukascopy: `{pair}` is quoted in {unit_words} and no conversion pair carries it, so a position in it \
             would be booked a hundred times off; it is not admitted",
        /// A metal or a CFD (`class`) asked of an answer that has no sidecar to read the venue's terms from.
        NeedsVenueTerms { pair: String, class: &'static str } => "dukascopy.properties.needs_venue_terms":
            "dukascopy: `{pair}` is a {class}: its amounts and its price grid are the venue's own, which the JForex \
             sidecar states once the instrument is subscribed, and this answer has no sidecar to read them from; it is \
             admitted only for a `demo` account with an account-wide exposure ceiling armed (the converting lane) on a \
             sidecar jar that states the venue's terms",
        /// The row's tick scale gives no price step.
        NoPriceStep { pair: String } => "dukascopy.properties.no_price_step":
            "dukascopy: `{pair}`: the list's tick scale gives no price step",
        /// A currency pair quoted in another money than the ledger's, on a node that converts nothing.
        QuoteNotLedger { pair: String, quote: String, ledger: String } => "dukascopy.properties.quote_not_ledger":
            "dukascopy: `{pair}` is quoted in {quote} and this account's money is {ledger} (the ledger is one currency \
             and nothing converts); only {ledger}-quoted instruments are admitted",
        /// The venue's terms state another class than the account's list row.
        TermsClass { name: String, stated: String, class: &'static str } => "dukascopy.properties.terms_class":
            "dukascopy: `{name}`: the sidecar states it as a `{stated}` and the account's list has it as a `{class}`; \
             it is not admitted until the two agree",
        /// A figure of the venue's terms (`what`) is missing or not a positive number.
        TermsNotUsable { name: String, what: &'static str, figure: Option<f64> } =>
            "dukascopy.properties.terms_not_usable":
            "dukascopy: `{name}`: the venue's terms state no usable {what} ({figure:?}), so it is not admitted on them",
        /// More than one unit of the underlying per contract.
        PerContract { name: String, per_contract: f64 } => "dukascopy.properties.per_contract":
            "dukascopy: `{name}`: the venue states {per_contract} units of the underlying per contract; what one \
             contract is worth per price point is unmeasured (no demo fill has shown it), so only an instrument stated \
             at one per contract is admitted",
        /// The terms state no pip scale or tick scale.
        TermsNoScale { name: String } => "dukascopy.properties.terms_no_scale":
            "dukascopy: `{name}`: the venue's terms state no pip scale or tick scale, so its price grid is not known",
        /// A tick grid that is not the SDK's (tick scale = pip scale + 1).
        TermsGrid { name: String, pip_scale: u32, tick_scale: u32, pip: f64 } => "dukascopy.properties.terms_grid":
            "dukascopy: `{name}`: the venue states pip scale {pip_scale} and tick scale {tick_scale} (pip {pip}); the \
             SDK's tick is a tenth of a pip, so this is not a grid the engine can round to",
        /// The minimum is not a whole number of increments.
        MinNotWhole { name: String, min: f64, step: f64 } => "dukascopy.properties.min_not_whole":
            "dukascopy: `{name}`: the minimum {min} is not a whole number of the increment {step}, so the venue's \
             sizes ({min}, {min} + {step}, ...) are not multiples of a step the engine can round to",
        /// The largest order is below the smallest.
        MaxBelowMin { name: String, max: f64, min: f64 } => "dukascopy.properties.max_below_min":
            "dukascopy: `{name}`: the venue's largest order {max} is below its smallest {min}",
        /// The terms state another quote currency than the list row.
        TermsQuote { name: String, stated: String, quote: String } => "dukascopy.properties.terms_quote":
            "dukascopy: `{name}`: the sidecar states the quote currency {stated} and its list row has {quote}; it is \
             not admitted until the two agree",
        /// Only a `demo` account is answered.
        TierNotDemo => "dukascopy.properties.tier_not_demo":
            "dukascopy: any-symbol admission is wired for a `demo` account only (the JForex sidecar logs into a demo \
             server only), so no instrument is admitted for any other tier",
        /// The stated money is not the mount's, and the mount is no pair (`crate::ledger::Ledger::Elsewhere`).
        MountNotAPair { symbol: String, stated: String, mounted: String } => "dukascopy.properties.mount_not_a_pair":
            "dukascopy: this account's money is {stated} but the engine is mounted on {mounted}, which is not a pair, \
             so the money it is booked in is not known; its numbers are not {stated}, so `{symbol}` and every other \
             symbol beyond the mounted one are NOT admitted for it. Use an account mounted on a pair quoted in {stated}",
        /// The venue's terms of a metal or a CFD could not be read NOW (the price lane's words).
        TermsUnread { pair: String, why: String } => "dukascopy.properties.terms_unread":
            "the terms of `{pair}`: {why}",
        /// No sidecar is attached, so the ledger's currency is not known YET.
        LedgerNotKnownYet { symbol: String } => "dukascopy.properties.ledger_not_known_yet":
            "the JForex sidecar is not up (it is starting or restarting, or this account is not armed), so the \
             ledger's currency is not known yet and `{symbol}` cannot be placed against it",
        /// No rate of the quote currency in the ledger's could be had NOW (the rate's words).
        NoRate { quote: String, ledger: String, why: String } => "dukascopy.properties.no_rate":
            "no rate for {quote} in {ledger} ({why})",
    }
}

vike_errors::error_enum! {
    /// Why the rate that converts a quote currency into the account's has none (`crate::account::quote_rate`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalDukascopyRate with ids RefusalDukascopyRateId {
        /// Not both currency codes.
        NotCurrencyCodes { quote_ccy: String, account_ccy: String } => "dukascopy.rate.not_currency_codes":
            "dukascopy: `{quote_ccy}` / `{account_ccy}` are not both currency codes, so no pair converts them",
        /// One currency: nothing to convert.
        SameCurrency { quote: String } => "dukascopy.rate.same_currency":
            "dukascopy: {quote} is the account's own currency; there is nothing to convert",
        /// The list carries the pair both ways round.
        BothOrientations { from: String, to: String } => "dukascopy.rate.both_orientations":
            "dukascopy: the account's instrument list carries both {from}/{to} and {to}/{from}, so which one the rate \
             is read from would be a guess",
        /// No pair, nor two through USD, converts the two.
        NoPair { quote: String, account: String } => "dukascopy.rate.no_pair":
            "dukascopy: the account's instrument list carries neither {quote}/{account} nor {account}/{quote}, nor a \
             pair of each with USD, so no pair converts {quote} into the account's {account}",
        /// A tick of another symbol than the leg's pair.
        WrongTick { tick: String, pair: String } => "dukascopy.rate.wrong_tick":
            "dukascopy: a tick of {tick} cannot price the conversion pair {pair}",
        /// The tick's mid is not a finite positive number.
        UnusableTick { pair: String, bid: f64, ask: f64 } => "dukascopy.rate.unusable_tick":
            "dukascopy: the tick of {pair} (bid {bid}, ask {ask}) states no usable rate",
        /// The tick is stamped further ahead of this box's clock than a rate may be.
        TickAhead { pair: String, ahead_secs: f64, max_secs: i64 } => "dukascopy.rate.tick_ahead":
            "dukascopy: the tick of {pair} is stamped {ahead_secs:.1} s AHEAD of this box's clock (a skewed or \
             drifting clock); a rate may be stamped at most {max_secs} s ahead of it, so this tick is not used as a rate",
        /// One leg of a cross through USD has no rate; `why` is the leg's.
        LegHasNoRate { from: String, to: String, leg_from: String, leg_to: String, why: String } =>
            "dukascopy.rate.leg_has_no_rate":
            "dukascopy: {from} is converted into {to} through USD, and the {leg_from} to {leg_to} leg has no rate: {why}",
        /// The product of the two legs is not a finite positive number.
        ComposedNotFinite { from: String, to: String } => "dukascopy.rate.composed_not_finite":
            "dukascopy: the rate of {from} in {to} composed through USD is not a finite positive number",
        /// The quote currency is no code.
        NotACurrencyCode { quote_ccy: String } => "dukascopy.rate.not_a_currency_code":
            "dukascopy: `{quote_ccy}` is not a currency code, so no pair converts it",
    }
}

vike_errors::error_enum! {
    /// Why the price lane (`crate::feed::QuoteBus`) prices nothing for a symbol, or reads no terms of it: the data
    /// lane's subscribe refusal, and the "not now" of a rate or a facts lookup. `purpose` ends "`SYMBOL` cannot be ..."
    /// (`priced`, `priced for a conversion`, `subscribed to read its trade terms`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDukascopyPriceLane with ids RefusalDukascopyPriceLaneId {
        /// No sidecar runs on this node.
        NoSidecar { symbol: String, purpose: &'static str } => "dukascopy.price_lane.no_sidecar":
            "dukascopy: no JForex sidecar is running on this node, so `{symbol}` cannot be {purpose} (the account is \
             not armed at `demo`, its sidecar did not start, or it is not up yet); the price lane never starts one",
        /// The jar predates the price lane (its `ready` announces no `ticks`: `crate::feed::FEATURE_TICKS`).
        JarPredatesTicks { symbol: String, purpose: &'static str } => "dukascopy.price_lane.jar_predates_ticks":
            "dukascopy: the installed JForex sidecar jar predates the price lane (its ready line announces no \
             `ticks`), so `{symbol}` cannot be {purpose}; install the jar from this release (`just fetch-tools`) and \
             restart",
        /// The jar predates the venue's terms (its `ready` announces no `terms`: `crate::feed::FEATURE_TERMS`).
        JarPredatesTerms { symbol: String } => "dukascopy.price_lane.jar_predates_terms":
            "dukascopy: the installed JForex sidecar jar predates the venue's terms (its ready line announces no \
             `terms`), so the terms of `{symbol}` cannot be read; install the jar from this release (`just \
             fetch-tools`) and restart",
        /// Every one of the sidecar's `max` places is taken.
        AtMostPriced { max: usize, symbol: String } => "dukascopy.price_lane.at_most_priced":
            "dukascopy: at most {max} instruments are priced at once (the JForex subscription limit is unmeasured); \
             `{symbol}` was not subscribed",
        /// Every one of the rate reader's `max` pairs has a lookup waiting on its tick.
        RatedPairsBusy { max: usize, symbol: String } => "dukascopy.price_lane.rated_pairs_busy":
            "dukascopy: {max} conversion pairs are being priced right now, each with a lookup waiting on its tick; \
             `{symbol}` was not subscribed (ask again)",
        /// The sidecar's command pipe is closed.
        SidecarGone { symbol: String } => "dukascopy.price_lane.sidecar_gone":
            "dukascopy: the JForex sidecar is gone (its command pipe is closed), so `{symbol}` was not subscribed",
        /// The sidecar declined to price the symbol, in its words.
        DeclinedToPrice { symbol: String, reason: String } => "dukascopy.price_lane.declined_to_price":
            "dukascopy: the JForex sidecar declined to price `{symbol}`: {reason}",
        /// The sidecar declined to subscribe the symbol whose terms were asked, in its words.
        DeclinedToSubscribe { symbol: String, reason: String } => "dukascopy.price_lane.declined_to_subscribe":
            "dukascopy: the JForex sidecar declined to subscribe `{symbol}`: {reason}",
        /// The sidecar ended while the symbol was being priced.
        WentAwayPricing { symbol: String } => "dukascopy.price_lane.went_away_pricing":
            "dukascopy: the JForex sidecar went away while `{symbol}` was being priced",
        /// The sidecar ended while the symbol's terms were being read.
        WentAwayReadingTerms { symbol: String } => "dukascopy.price_lane.went_away_reading_terms":
            "dukascopy: the JForex sidecar went away while the terms of `{symbol}` were being read",
        /// No tick arrived within `millis` of asking for it.
        NoTickInTime { symbol: String, millis: u128 } => "dukascopy.price_lane.no_tick_in_time":
            "dukascopy: no tick of `{symbol}` arrived within {millis} ms of asking the sidecar for it (a closed \
             market, or its price feed is not live yet)",
        /// No `terms` line arrived within `millis` of asking for it.
        NoTermsInTime { symbol: String, millis: u128 } => "dukascopy.price_lane.no_terms_in_time":
            "dukascopy: the sidecar stated no terms of `{symbol}` within {millis} ms of asking it to subscribe it (a \
             closed market: the SDK states an instrument's terms at its first tick; or an instrument this account \
             cannot trade; or its price feed is not live yet)",
        /// The stream's key names no kept row; `why` is the name translator's words.
        NotPriced { why: String } => "dukascopy.price_lane.not_priced": "{why}; it is not priced",
    }
}

vike_errors::error_enum! {
    /// Why a `.bi5` history fetch has no answer (`crate::history`, `crate::ticks`, the point value of
    /// `crate::instrument::grid::history_point_value`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDukascopyHistory with ids RefusalDukascopyHistoryId {
        /// A 429, or a connect that did not complete (the ban that follows a 429).
        Throttled => "dukascopy.history.throttled":
            "Dukascopy's datafeed throttled this box (429); try again in ~20 min or use the S3 archive",
        /// The ban this process saw at `at` (`HH:MM` UTC) still stands.
        ThrottledSince { at: String } => "dukascopy.history.throttled_since":
            "Dukascopy's datafeed throttled this box (429); try again in ~20 min or use the S3 archive (banned at {at} \
             UTC)",
        /// An hour still failed after every retry; `failure` is the last try's answer.
        Overloaded { tries: u32, failure: String } => "dukascopy.history.overloaded":
            "Dukascopy's datafeed is overloaded: the last of {tries} tries answered {failure}",
        /// Any other HTTP status, in the feed's number.
        Status { status: u16 } => "dukascopy.history.status": "dukascopy {status}",
        /// An hour file that does not decompress; `why` is the format's words (`vike_bi5::decompress`).
        Undecodable { why: String } => "dukascopy.history.undecodable": "{why}",
        /// The name is not on the account's list with a price step; `count` is the list's size.
        NotOnList { name: String, count: usize } => "dukascopy.history.not_on_list":
            "dukascopy: `{name}` is not on the account's instrument list with a price step ({count} instruments, as \
             the JForex sidecar stated them), so the point value of its .bi5 prices is not known and its history is \
             not decoded",
        /// The symbol is no plain code (`bytes` were sent); the gatewayhub's words, which reach its peer.
        SymbolNotPlain { max: usize, bytes: usize } => "dukascopy.history.symbol_not_plain":
            "gatewayhub: a tick symbol is 1 to {max} ASCII letters, digits, `_` or `-`; {bytes} bytes were sent; \
             nothing was asked of the venue",
        /// The window is wider than one fetch may name.
        SpanTooWide { hours: i128, max_hours: i64 } => "dukascopy.history.span_too_wide":
            "gatewayhub: a tick fetch spans {hours} hours and one request may name at most {max_hours} (one hour file \
             is one CDN request); ask in chunks; nothing was asked of the venue",
    }
}

vike_errors::error_enum! {
    /// Why the venue's orders and positions were NOT read (`crate::reconcile::query`, the reconcile client and the
    /// operator's `venue_read`). Never an empty answer: an empty one reads as a flat venue.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDukascopyReconcile with ids RefusalDukascopyReconcileId {
        /// The jar does not announce `recon`.
        JarPredatesRecon => "dukascopy.reconcile.jar_predates_recon":
            "dukascopy: the installed JForex sidecar jar predates the reconcile query (its `ready` line does not \
             announce `recon`), so the venue's orders and positions cannot be read; install the jar of this release \
             (`just fetch-tools`) and restart",
        /// The write to the sidecar failed.
        NotSent => "dukascopy.reconcile.not_sent":
            "dukascopy: the reconcile query was NOT sent: the write to the JForex sidecar failed (it has exited and \
             the node is restarting it)",
        /// No answer within `wait`.
        NoAnswer { wait: std::time::Duration } => "dukascopy.reconcile.no_answer":
            "dukascopy: the JForex sidecar did not answer the reconcile query within {wait:?}; the venue's orders and \
             positions were NOT read",
        /// The question was dropped before it was answered.
        Dropped => "dukascopy.reconcile.dropped":
            "dukascopy: the reconcile query was dropped before it was answered",
        /// The sidecar ended with the question open; `why` says how.
        SidecarEnded { why: String } => "dukascopy.reconcile.sidecar_ended":
            "dukascopy: {why}; the venue's orders and positions were NOT read",
        /// The sidecar answered `error`, in its words.
        VenueUnread { error: String } => "dukascopy.reconcile.venue_unread":
            "dukascopy: the JForex sidecar could not read the venue: {error}",
        /// The answer carried neither its lists nor an error.
        AnswerMalformed => "dukascopy.reconcile.answer_malformed":
            "dukascopy: the JForex sidecar's reconcile answer carried neither its lists nor an error, so it is not \
             read as an empty venue",
        /// No sidecar runs (the supervisor is starting another); `words` are its down state's.
        SidecarDown { words: String } => "dukascopy.reconcile.sidecar_down":
            "dukascopy: bridge unavailable: {words}; the venue's orders and positions were NOT read",
        /// A symbol the node holds names no kept row; `why` is the name translator's words.
        SymbolUnnamed { why: String, symbol: String } => "dukascopy.reconcile.symbol_unnamed":
            "dukascopy recon: {why}, so the orders, fills and position of {symbol} cannot be read",
        /// The operator's read of an account whose exec client is not running in this daemon.
        NotRunningHere => "dukascopy.reconcile.not_running_here":
            "dukascopy: this account's JForex sidecar is not running in this daemon, and this read starts none of its \
             own (a process holds one sidecar); read it while the account runs",
    }
}

vike_errors::error_enum! {
    /// **An order, cancel or modify this client refuses in its own words** (decision 0319;
    /// `crate::execution::ExecutionClientDukascopy`): each literal is the words the event carried until it carried none,
    /// and its `error` is the refusal's `checked_error()`. What the
    /// sidecar relays as JForex's own refusal (a line with no code) is the sidecar's event, not a variant here: its words
    /// travel as the shared `vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said` (`crate::execution`'s `jar_said`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalDukascopyOrder with ids RefusalDukascopyOrderId {
        /// A reduce-only LIMIT on a jar that does not announce `take-profit`.
        TakeProfitOldJar => outcome NotSent, "dukascopy.order.take_profit_old_jar":
            "dukascopy: a reduce-only LIMIT order is not wired on the installed JForex sidecar jar: it predates the \
             native take-profit, so a resting limit would OPEN an opposite position when hit instead of closing the \
             open one; install the jar of the release that adds it (`just fetch-tools`) and restart, or close with a \
             reduce-only market order or protect with a reduce-only stop; this order was NOT sent",
        /// A stop-limit or an if-touched order (`kind`) on a jar that does not announce `trigger-entry`.
        TriggerEntryOldJar { kind: vike_model::OrderType } =>
            outcome NotSent, "dukascopy.order.trigger_entry_old_jar":
            "dukascopy: a {kind} order is not wired on the installed JForex sidecar jar: it predates the native \
             stop-limit and if-touched orders (its `ready` does not announce `trigger-entry`); install a jar that \
             does and restart the gatewayhub; this order was NOT sent",
        /// A reduce-only stop-limit or if-touched order (`kind`): JForex holds it as an entry order.
        TriggerEntryReduceOnly { kind: vike_model::OrderType } =>
            outcome NotSent, "dukascopy.order.trigger_entry_reduce_only":
            "dukascopy: a reduce-only {kind} order is refused: the venue holds it as an ENTRY order (JForex has no \
             reduce-only form), which would OPEN a position when hit; protect the position with a reduce-only stop \
             (the venue's stop-loss) or a reduce-only limit (its take-profit); this order was NOT sent",
        /// A submit while no sidecar runs; `words` are its down state's.
        DownSubmit { words: String } => outcome NotSent, "dukascopy.order.sidecar_down":
            "bridge unavailable: {words}; this order was NOT sent",
        /// A cancel while no sidecar runs; `words` are its down state's.
        DownCancel { words: String } => outcome NotSent, "dukascopy.cancel.sidecar_down":
            "dukascopy: bridge unavailable: {words}; the cancel was NOT sent",
        /// A modify while no sidecar runs; `words` are its down state's.
        DownModify { words: String } => outcome NotSent, "dukascopy.modify.sidecar_down":
            "dukascopy: bridge unavailable: {words}; the modify was NOT sent",
        /// The order's USER name has no kept row to name it on the wire (decision 0290); `why` is the translator's.
        NameRefused { why: String } => outcome NotSent, "dukascopy.order.name_refused":
            "{why}; this order was NOT sent",
        /// The order, or a modify's new terms, has no lent grid to sign on (`vike_bridge_core::grid_cell::GridBookLent`).
        Grid { why: vike_bridge_core::refusals::RefusalBridgeCoreOrder } =>
            carries why, outcome NotSent, "dukascopy.order.grid": "{why}",
        /// A submit whose write to the sidecar failed.
        WriteFailedSubmit => outcome NotSent, "dukascopy.order.write_failed":
            "bridge unavailable: the write to the JForex sidecar failed (it has exited and the node is restarting \
             it); this order was NOT sent",
        /// A cancel whose write to the sidecar failed.
        WriteFailedCancel => outcome NotSent, "dukascopy.cancel.write_failed":
            "dukascopy: bridge unavailable: the write to the JForex sidecar failed (it has exited and the node is \
             restarting it); the cancel was NOT sent",
        /// A modify whose write to the sidecar failed.
        WriteFailedModify => outcome NotSent, "dukascopy.modify.write_failed":
            "dukascopy: bridge unavailable: the write to the JForex sidecar failed (it has exited and the node is \
             restarting it); the modify was NOT sent",
        /// A cancel of an order in flight at a sidecar's death, which the new sidecar does not track.
        StrandedCancel => outcome NotSent, "dukascopy.cancel.stranded":
            "dukascopy: the JForex sidecar was restarted after this order was placed and the new one does not track \
             it, so the cancel was NOT sent; the order may still rest at the venue: cancel it in the JForex platform",
        /// A modify of an order in flight at a sidecar's death, which the new sidecar does not track.
        StrandedModify => outcome NotSent, "dukascopy.modify.stranded":
            "dukascopy: the JForex sidecar was restarted after this order was placed and the new one does not track \
             it, so the modify was NOT sent; the order may still rest at the venue: modify it in the JForex platform",
        /// A modify naming no new quantity, price or trigger.
        ModifyEmpty => outcome NotSent, "dukascopy.modify.empty":
            "dukascopy: a modify names neither a new quantity nor a new price",
        /// A modify on a jar that predates the `modify` command.
        ModifyOldJar => outcome NotSent, "dukascopy.modify.old_jar":
            "dukascopy: the installed JForex sidecar jar predates the modify command; install the jar from this \
             release (`just fetch-tools`) and restart",
        /// An order the sidecar had answered, in flight when it died (or a clean stop ended it).
        BridgeDied => outcome OutcomeUnknown, "dukascopy.order.bridge_died":
            "bridge died: the JForex sidecar exited while this order was in flight, so the venue's state of it is \
             unknown (look at the JForex platform)",
        /// **A native stop-loss RESTING (the sidecar had accepted it) when its sidecar died**: the `OrderCanceled` it
        /// ends with (`CancelCause::Node`). Not a `Rejected`: the core folds a rejection only from
        /// `Initialized`/`Submitted` and DROPS it on an `Accepted` order, which then stayed `Accepted` for ever, a stop
        /// the node believed in and nobody tracked. It opens with the words of [`Self::BridgeDied`]. ⚠ It only changes
        /// what the NODE believes: nothing takes the stop-loss off at the venue (a restart never cancels a resting
        /// order), and the words say so.
        StopBridgeDied => outcome OutcomeUnknown, "dukascopy.order.stop_bridge_died":
            "bridge died: the JForex sidecar exited while this stop-loss was resting, so the node no longer tracks it \
             and will not hear it fire. The venue may STILL hold the stop-loss (nothing took it off): check the \
             JForex platform, and count the position as unprotected by the node until a stop at the same price is \
             sent again to take it over",
        /// A native TAKE-PROFIT resting when a sidecar that does not adopt died: [`Self::StopBridgeDied`]'s twin, for
        /// the same reason and with the same limit (the node's belief only, nothing sent).
        TakeProfitBridgeDied => outcome OutcomeUnknown, "dukascopy.order.take_profit_bridge_died":
            "bridge died: the JForex sidecar exited while this take-profit was resting, so the node no longer tracks \
             it and will not hear it fire. The venue may STILL hold the take-profit (nothing took it off): check the \
             JForex platform, and count the position as unprotected by the node until a take-profit at the same \
             price is sent again to take it over",
        /// **A REDUCE-ONLY MARKET close** (a flatten, a margin call, a market exit, a liquidation) the sidecar had
        /// taken up (its synthetic net-accept) when it died. Not a `Rejected`, for the same reason as
        /// [`Self::StopBridgeDied`]: the close would stay `Accepted` for ever, counted as cover by `closes_in_flight`
        /// while the venue's state is unknown. ⚠ It changes what the NODE believes and sends nothing: a close that
        /// went through leaves the node's position open (the fill died with the sidecar), which only a look settles.
        CloseBridgeDied => outcome OutcomeUnknown, "dukascopy.order.close_bridge_died":
            "bridge died: the JForex sidecar exited while this reduce-only close was under way, so the venue may have \
             executed it, wholly or in part, and the node was never told (a close that went through leaves the \
             node's position open while the venue's is smaller or gone). Look at the position in the JForex \
             platform. This order is ended here so that it does not stay open for ever and keep the node counting a \
             close in flight; a new close is served, or refused by the venue in words when nothing is left to close",
        /// **A plain MARKET order (an entry) the sidecar had acknowledged when it died, when no venue read settles
        /// it**: the dying or the next jar does not adopt or cannot be asked (`recon`), or a part of its fill was
        /// already reported (the read cannot say which part of the venue's row is new). Not a `Rejected`, for the
        /// same reason as [`Self::StopBridgeDied`]. ⚠ It sends nothing and books nothing (a cancel carries no fill):
        /// a fill that went through is a position at the venue the node does not hold.
        EntryBridgeDied => outcome OutcomeUnknown, "dukascopy.order.entry_bridge_died":
            "bridge died: the JForex sidecar exited after the venue had accepted this market order and before its \
             fill reached the node, so the venue may have FILLED it, wholly or in part, and the node was never told. \
             Nothing was booked for it here, and no read of the venue could settle it: a fill that went through is a \
             position at the venue that the node does not hold. Look at the positions in the JForex platform. This \
             order is ended here so that it does not stay open for ever",
        /// A protection whose cancel was in flight when its sidecar died, when the next sidecar's jar cannot list the
        /// venue's open orders (its `ready` does not announce `recon`): it is not sent again blind.
        CancelInFlightUnread => outcome OutcomeUnknown, "dukascopy.cancel.in_flight_unread":
            "canceled in the node's books only: the JForex sidecar exited while this cancel was in flight, and the \
             installed jar cannot list the venue's open orders (its `ready` does not announce `recon`), so nothing \
             was set again. The venue may STILL hold the price: check the JForex platform and take it off there",
        /// **A cancel JForex answered neither way, which the venue read that followed shows took** (`crate::execution`'s
        /// `settle_unsettled`): the `OrderCanceled` it ends with (`CancelCause::Node`: the node's own read ended it).
        CancelUnsettledTook => "dukascopy.cancel.unsettled_took":
            "canceled: JForex answered the cancel neither way within the sidecar's bound, and the venue read that \
             followed shows it took (the order is gone, or its price is on none of the open orders it protected)",
        /// An order a dead sidecar left with no end that the next sidecar's read found FILLED short of its `qty`:
        /// `filled` units under its label, the `rest` NOT executed under it.
        ReadFilledShort { filled: f64, qty: f64, rest: f64 } => "dukascopy.order.read_filled_short":
            "the JForex sidecar exited before it reported this order's fill; the next sidecar read the venue, which \
             filled {filled} of its {qty} units under its label: the other {rest} were NOT executed under it (a \
             market order may have closed orders facing it, a close the read cannot see): look at the position in \
             the JForex platform",
        /// The venue refused an order after the sidecar had acknowledged it; `words` are the refusal's (the core
        /// drops a rejection of an `Accepted` order, so it ends `OrderCanceled`, `CancelCause::Refused`).
        EndedAfterAccepting { words: String } => "dukascopy.order.ended_after_accepting":
            "dukascopy: the venue ended this order after accepting it: {words}",
        // The jar's own refusals and guards it ends an order it had accepted with: its `OrderCanceled`'s `code`
        // (`crate::transport::JarCode`, mapped by `crate::execution`'s `jar_canceled`). Each renders the line's
        // sentence byte for byte: `words` are the whole sentence, which holds the SDK's or JForex's words.
        /// Every close leg of a net-close threw at the SDK (`IOrder.close`), with nothing else pending: nothing
        /// reached the venue. The jar's one fixed sentence (`StrategyBridge.java`'s `handleSubmit`).
        NetCloseNoLeg => outcome NotSent, "dukascopy.order.net_close_no_leg":
            "net-close failed: no close leg accepted",
        /// A net-close's remainder order threw at the SDK's submit, after its close legs: nothing of it reached the
        /// venue.
        NetRemainderSubmitFailed { words: String } => outcome NotSent,
            "dukascopy.order.net_remainder_submit_failed": "{words}",
        /// A stop-loss or take-profit JForex refused (or the SDK, or its order closed) on one of its orders: the stop
        /// ends here, its other legs' prices taken back (its `OrderCanceled` after another of its legs fired, else its
        /// `OrderRejected`).
        ProtectionNotSet { words: String } => outcome Refused, "dukascopy.order.protection_not_set": "{words}",
        /// A stop-loss or take-profit whose change on one of its orders JForex answered neither way within the jar's
        /// wait: the jar's bound ended it (its `OrderCanceled`, `CancelCause::Node`, after another of its legs fired,
        /// else its `OrderRejected`), and that order may hold the price (decision 0303).
        ProtectionUnanswered { words: String } => outcome OutcomeUnknown,
            "dukascopy.order.protection_unanswered": "{words}",
        // The jar's own refusals of an order, a cancel or a modify: its `OrderRejected`'s, `OrderCancelRejected`'s or
        // `OrderModifyRejected`'s `code` (`crate::transport::JarCode`, mapped by `crate::execution`'s `jar_refused`),
        // each the line's whole sentence. Unmarked (`Refused`): the outcome they had while they read as the venue's.
        /// An order naming an instrument the SDK does not know.
        UnknownInstrument { words: String } => "dukascopy.order.unknown_instrument": "{words}",
        /// An order the jar does not wire: an order type it does not know, a stop or take-profit that is not
        /// reduce-only.
        NotWired { words: String } => "dukascopy.order.not_wired": "{words}",
        /// A quantity, of an order or a modify, outside the venue's terms of the instrument.
        OutsideTerms { words: String } => "dukascopy.order.outside_terms": "{words}",
        /// A price or trigger, of an order or a modify, that is not a positive number (on the instrument's grid).
        PriceNotPositive { words: String } => "dukascopy.order.price_not_positive": "{words}",
        /// A stop-limit or if-touched order, or a move of one, the venue cannot hold as asked.
        TriggerEntryRefused { words: String } => "dukascopy.order.trigger_entry_refused": "{words}",
        /// A market order the net-position plan refuses whole: a reduce-only order with nothing open to reduce, a
        /// remainder under the venue's minimum. Nothing was sent.
        NettingRefused { words: String } => "dukascopy.order.netting_refused": "{words}",
        /// A stop-loss or take-profit the open orders cannot carry as asked: none open to protect, too few free of
        /// another price, a size that lands inside an order.
        ProtectionPlanRefused { words: String } => "dukascopy.order.protection_plan_refused": "{words}",
        /// A cancel or a modify of an order the sidecar does not know (placed before it and not adopted, or over).
        UnknownOrder { words: String } => "dukascopy.order.unknown_order": "{words}",
        /// A cancel or a modify of an order that no longer rests at the venue (filled or closed).
        NotResting { words: String } => "dukascopy.order.not_resting": "{words}",
        /// A modify that asks nothing the order can change: nothing named, a stop's size, a trigger the order does not
        /// have or moves by its price.
        ModifyNotApplicable { words: String } => "dukascopy.modify.not_applicable": "{words}",
        /// A trigger modify of a kind that has no conditional entry here (the engine sends only a stop-limit or a
        /// take-profit; a stop's trigger rides `modify`'s price).
        TriggerModifyNoEntry => outcome NotSent, "dukascopy.modify.trigger_no_entry":
            "dukascopy: only a stop-limit or an if-touched (take_profit) order has a trigger this adapter moves in \
             place; nothing was sent and the order keeps its terms",
        /// A trigger modify on a jar that does not announce `trigger-entry` (`crate::execution`'s `FEATURE_TRIGGER_ENTRY`).
        TriggerModifyOldJar => outcome NotSent, "dukascopy.modify.trigger_old_jar":
            "dukascopy: the installed JForex sidecar jar predates the native stop-limit and if-touched orders \
             (`trigger-entry`), so it cannot move a trigger; nothing was sent and the order keeps its terms",
        /// A limit added to a market-if-touched order by a trigger modify.
        TriggerModifyMitHasNoLimit => outcome NotSent, "dukascopy.modify.trigger_mit_has_no_limit":
            "dukascopy: a market-if-touched order has no limit price to set (the venue holds it as one, by its \
             comment): move its trigger alone, or cancel it and place a limit-if-touched order; nothing was sent",
        /// A trigger modify with no limit known to keep (a stop-limit restored with none).
        TriggerModifyLimitUnknown => outcome NotSent, "dukascopy.modify.trigger_limit_unknown":
            "dukascopy: the order's limit price is not known here, and the venue states none back (only a slippage \
             from the trigger, unreadable), so the trigger cannot be moved with the limit kept; name the limit in the \
             modify; nothing was sent",
    }
}

vike_errors::error_enum! {
    /// **What this bridge says of its JForex sidecar on the account's link** (`crate::execution`'s `sidecar_down` and its
    /// supervisor): why the sidecar is down, and what a dead supervisor costs. A note, not a refusal (decision 0319, the
    /// observe spec's §3 row L). The sidecar's own words, and a failed start's, ride as a `Text` param
    /// ([`NoteDukascopyLink::SidecarSaid`]).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteDukascopyLink with ids NoteDukascopyLinkId {
        /// What the sidecar said when it ended (its `fatal` reason, a wedge's or a dead reader's words), or why a start
        /// was refused.
        SidecarSaid { words: String } => "dukascopy.link.sidecar_said": "{words}",
        /// The sidecar's output ended with no `fatal` said.
        OutputEnded => "dukascopy.link.output_ended": "its output ended and the process exited",
        /// A first start that never heard `ready` within its bound, every sidecar tried killed.
        NoReady { secs: u64 } => "dukascopy.link.no_ready":
            "it sent no ready in {secs} s, and every sidecar tried was killed",
        /// The supervisor found a dead sidecar the link said nothing of.
        ItsOutputEnded => "dukascopy.link.its_output_ended": "its output ended",
        /// A restart that failed after a death: the death's words, then the failed restart's.
        RestartFailed { died_of: String, reason: String } => "dukascopy.link.restart_failed":
            "{died_of}; the last restart failed: {reason}",
        /// The client's supervisor thread panicked.
        SupervisorPanicked => "dukascopy.link.supervisor_panicked":
            "the JForex sidecar's supervisor thread panicked (a bug; the log has its message)",
        /// What a dead supervisor costs.
        SupervisorPanickedEffect => "dukascopy.link.supervisor_panicked_effect":
            "the sidecar that runs now still serves orders, but one that dies or wedges is NOT started again until the \
             adapter restarts (set the account's `account.active` off and on)",
    }
}

#[path = "refusals_tests.rs"]
#[cfg(test)]
mod refusals_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// The feature words the price-lane refusals spell are the jar's (`crate::feed`'s constants).
    #[test]
    fn the_jar_words_the_refusals_spell_are_the_features() {
        let symbol = String::new();
        let ticks =
            RefusalDukascopyPriceLane::JarPredatesTicks { symbol: symbol.clone(), purpose: "" };
        assert!(ticks.to_string().contains(&format!("`{}`", crate::feed::FEATURE_TICKS)));
        let terms = RefusalDukascopyPriceLane::JarPredatesTerms { symbol };
        assert!(terms.to_string().contains(&format!("`{}`", crate::feed::FEATURE_TERMS)));
    }
}
