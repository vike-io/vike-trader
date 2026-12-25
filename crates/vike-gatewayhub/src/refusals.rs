//! The refusals this daemon raises and records itself, declared once (`vike_errors::error_enum!`, decision 0301).
//! The ones that cross its wire are `vike_gatewayhub_client::refusals`'.
//!
//! [`RefusalGatewayhubUrlProbe`]: what the venue-address probe (`url_probe`'s module doc) found at a row that did not answer,
//! recorded beside the row (`vike_secrets::venue_url::UrlProbe::words`) and printed by `vike-trader config url probes`
//! and `trade health`. The column holds the BARE text: those readers tell "refused for now" from "down" by the words'
//! `vike_secrets::venue_url::PROBE_REFUSED_FOR_NOW` start (`crates/vike-trader/src/cmd/config/url.rs`'s
//! `refused_for_now`), so the id is published in `refusals.json` and shown once the row carries it in a column of
//! its own.

use vike_utility::errors::CarriedRefusal;

vike_errors::error_enum! {
    /// A venue address that did not answer the probe. The `rate-limited or temporarily refused` ones are a `429` or
    /// a timeout (`vike_secrets::venue_url::PROBE_REFUSED_FOR_NOW`): a venue pacing this box, not a dead endpoint.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalGatewayhubUrlProbe with ids RefusalGatewayhubUrlProbeId {
        /// A socket row whose `host:port` does not split.
        NoAddress { error: String } => "gatewayhub.url_probe.no_address": "no address: {error}",
        /// A resource answered a status that is not 2xx or 3xx.
        Status { status: u16 } => "gatewayhub.url_probe.status": "{status}",
        /// A resource answered `429`.
        RateLimited { status: u16 } => "gatewayhub.url_probe.rate_limited":
            "rate-limited or temporarily refused: {status}",
        /// A resource's GET timed out.
        NoAnswerInTime { error: String } => "gatewayhub.url_probe.no_answer_in_time":
            "rate-limited or temporarily refused: no answer: {error}",
        /// A resource's GET failed otherwise.
        NoAnswer { error: String } => "gatewayhub.url_probe.no_answer": "no answer: {error}",
        /// A rest, stream or ws row that is not `scheme://host[:port][/base]` of a known scheme.
        NotABaseAddress { url: String } => "gatewayhub.url_probe.not_a_base_address":
            "not a base address: {url}",
        /// The lookup or the TCP connect ran out of time.
        ConnectTimedOut { error: String } => "gatewayhub.url_probe.connect_timed_out":
            "rate-limited or temporarily refused: connect timed out ({error})",
        /// The TCP connect failed (refused, no route, a name that does not resolve).
        ConnectFailed { error: String } => "gatewayhub.url_probe.connect_failed": "connect failed: {error}",
        /// The verified TLS handshake failed (a bad certificate, a server that stopped answering).
        TlsFailed { error: String } => "gatewayhub.url_probe.tls_failed": "TLS handshake failed: {error}",
        /// The TLS handshake got no answer in time.
        NoTlsAnswer => "gatewayhub.url_probe.no_tls_answer":
            "rate-limited or temporarily refused: no TLS answer: timeout",
    }
}

vike_errors::error_enum! {
    /// The cure a grid-start refusal names ([`RefusalGatewayhubGridStart`]'s `cure`): what writes the symbol's row into
    /// the datahub's kept list for its venue (`crate::trade::adapters::grid_start`'s `cure_of`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteGatewayhubGridCure with ids NoteGatewayhubGridCureId {
        /// A venue whose list the datahub reads (`vike_catalog::CatalogAvailability::is_served`): its refresh.
        CatalogRefresh { venue: vike_model::Venue } => "gatewayhub.grid_cure.catalog_refresh":
            "run `vike-trader data catalog refresh --venue {venue}`",
        /// A venue that publishes no list (alpaca, ibkr; decision 0290's O-10): its kept list is the operator's rows.
        OperatorRow { venue: vike_model::Venue } => "gatewayhub.grid_cure.operator_row":
            "write its row with its tick: `vike-trader data instruments add --venue {venue} <name> --tick <T> ...` \
             (docs/ops/operator-instruments.md)",
    }
}

vike_errors::error_enum! {
    /// Why a mount did not start for want of a grid (decision 0337's auto-fetch,
    /// `crate::trade::adapters::grid_start`): the words of the account's block, each naming the cure that works for the
    /// venue ([`NoteGatewayhubGridCure`]). One whose outcome is `NotNow` blocks the account
    /// `ArmingBlock::VenueUnreachable`, which the tradehub asks again on its backoff; any other `ArmingBlock::NoGrid`,
    /// asked again once the venue's kept list moves (`crate::trade::adapters::grid_start`'s `start_block`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalGatewayhubGridStart with ids RefusalGatewayhubGridStartId {
        /// The venue's read answered nothing the start could hand over, and nothing says it lasts (a silence: a
        /// timeout or a dropped read is the door's transient refusal, `VenueNotNow`).
        VenueSilent { symbol: vike_marketdata::Symbol, venue: vike_model::Venue, cure: NoteGatewayhubGridCure }
            => outcome NotNow, "gatewayhub.grid_start.venue_silent":
            "the venue did not answer for {symbol} on {venue}, and the datahub holds no grid for it, so the account \
             does not start yet: it is asked again, or {cure}",
        /// The venue's live list, which a public-list venue's start reads for every network's account (decision 0337
        /// item 1), lists no such symbol: final, never asked again on the backoff.
        VenueNotListed { symbol: vike_marketdata::Symbol, venue: vike_model::Venue, cure: NoteGatewayhubGridCure }
            => "gatewayhub.grid_start.venue_not_listed":
            "{venue}'s live list, which a demo account trades on too (decision 0337 item 1), lists no {symbol}, and \
             the datahub holds no grid for it, so the account does not start: once the venue lists it, {cure}",
        /// The venue stated the grid and the datahub did not record it within the start's wait: a matter of time (a
        /// datahub slow or down), so it rides the backoff, and the next try finds the row kept.
        NotRecorded {
            symbol: vike_marketdata::Symbol,
            venue: vike_model::Venue,
            secs: u64,
            cure: NoteGatewayhubGridCure,
        } => outcome NotNow, "gatewayhub.grid_start.not_recorded":
            "the venue stated {symbol}'s grid on {venue}, but the datahub did not record it within {secs}s (is it \
             running?), and the account never starts on a grid the datahub does not hold: it is asked again, and \
             starts once the datahub records it, or {cure}",
        /// The datahub recorded the change and its kept list still holds no grid of the symbol.
        RecordedNoRow { symbol: vike_marketdata::Symbol, venue: vike_model::Venue, cure: NoteGatewayhubGridCure }
            => "gatewayhub.grid_start.recorded_no_row":
            "the datahub recorded {symbol} on {venue}, but its kept list holds no grid of it (no row, or a row that \
             states no tick or lot), so the account does not start: {cure}",
        /// This daemon's REST read budget refused the start's read of the venue: the venue was not asked.
        BudgetRefused { symbol: vike_marketdata::Symbol, venue: vike_model::Venue, cure: NoteGatewayhubGridCure }
            => outcome NotNow, "gatewayhub.grid_start.budget_refused":
            "the datahub holds no grid for {symbol} on {venue}, and this daemon's REST read budget for {venue} is over \
             its split, so the venue was not asked and the account does not start yet: it is asked again, or {cure}",
        /// The venue's read of the symbol's grid was refused for a reason that lasts (no such instrument, a verdict on
        /// it): the door's refusal, carried.
        VenueRefused {
            symbol: vike_marketdata::Symbol,
            venue: vike_model::Venue,
            why: CarriedRefusal,
            cure: NoteGatewayhubGridCure,
        } => carries why, "gatewayhub.grid_start.venue_refused":
            "the datahub holds no grid an order can stand on for {symbol} on {venue}, and the venue's read of it was \
             refused ({why}), so the account does not start: once the venue answers it, {cure}",
        /// The venue's read of the symbol's grid could not be had NOW (a transient code: busy, a list or rate not read).
        VenueNotNow {
            symbol: vike_marketdata::Symbol,
            venue: vike_model::Venue,
            why: CarriedRefusal,
            cure: NoteGatewayhubGridCure,
        } => carries why, outcome NotNow, "gatewayhub.grid_start.venue_not_now":
            "the datahub holds no grid an order can stand on for {symbol} on {venue}, and the venue's read of it could \
             not be had now ({why}), so the account does not start yet: it is asked again, or {cure}",
        /// The start's one window ended before the symbol's read began: the venue was not asked.
        NotReadInTime {
            symbol: vike_marketdata::Symbol,
            venue: vike_model::Venue,
            secs: u64,
            cure: NoteGatewayhubGridCure,
        } => outcome NotNow, "gatewayhub.grid_start.not_read_in_time":
            "the datahub holds no grid for {symbol} on {venue}, and the start's {secs}s window ended before the venue \
             was asked for it, so the account does not start yet: it is asked again, or {cure}",
        /// The venue answered with a tick or lot no order can stand on (a zero, negative or NaN one).
        NoUsableGrid { symbol: vike_marketdata::Symbol, venue: vike_model::Venue, cure: NoteGatewayhubGridCure }
            => "gatewayhub.grid_start.no_usable_grid":
            "the venue states no tick or lot an order can stand on for {symbol} on {venue}, and the datahub holds none \
             either, so the account does not start: a symbol never trades on another symbol's grid; once the venue \
             states one, {cure}",
        /// The datahub keeps no row of the symbol, and the venue's read handed none over: a start never builds a row
        /// from a read that states no base, quote or contract (an account-read venue's facts).
        NoKeptRow { symbol: vike_marketdata::Symbol, venue: vike_model::Venue, cure: NoteGatewayhubGridCure }
            => "gatewayhub.grid_start.no_kept_row":
            "the datahub keeps no row of {symbol} on {venue}, and a start never builds one from the venue's read (it \
             states no base, quote or contract), so the account does not start: {cure}",
        /// A declared leg's own refusal at the start: the mount does not start, and the leg is never rounded on the
        /// mounted symbol's grid.
        LegNoGrid { leg: vike_marketdata::Symbol, refusal: Box<RefusalGatewayhubGridStart> } => carries refusal,
            "gatewayhub.grid_start.leg_no_grid": "the declared leg {leg}: {refusal}",
        /// The venue's facts of a declared leg could not be had NOW (a transient code: busy, a list or rate not read).
        LegFactsNotNow { leg: vike_marketdata::Symbol, venue: vike_model::Venue, why: CarriedRefusal }
            => carries why, outcome NotNow,
            "gatewayhub.grid_start.leg_facts_not_now":
            "the venue's facts of the declared leg {leg} on {venue} could not be had now, so the account does not \
             start yet: {why}",
        /// The venue's facts of a declared leg refused it (no such instrument, no grid an order can stand on, a
        /// contract this daemon does not trade).
        LegFacts { leg: vike_marketdata::Symbol, venue: vike_model::Venue, why: CarriedRefusal } => carries why,
            "gatewayhub.grid_start.leg_facts":
            "the venue's facts of the declared leg {leg} on {venue} give no grid an order can stand on, so the account \
             does not start: {why}",
    }
}

#[cfg(test)]
#[path = "refusals_tests.rs"]
mod tests;
