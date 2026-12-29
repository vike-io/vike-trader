//! The connection's limits: the config's defaults, a limiter's construction and the node facts it carries, and the RATE token.

use super::*;
use vike_model::orders::client_id::OrderSessionsRead;

impl Default for ControlLimitsConfig {
    /// No policy ceiling + [`DEFAULT_CONTROL_RATE`] commands/sec — exactly what
    /// [`Self::from_policy`] resolves with no `policy.order_value_max` row and the rate
    /// variable unset.
    fn default() -> Self {
        ControlLimitsConfig { max_notional: None, rate_per_sec: DEFAULT_CONTROL_RATE }
    }
}

impl ControlLimitsConfig {
    /// Combine the resolved POLICY ceiling with the RAW rate value (`None` = no ceiling / variable
    /// unset) — both already obtained by the caller, so the binary owns the I/O and this stays a
    /// pure, unit-testable resolver.
    ///
    /// `max_notional_per_order` arrives already typed and already validated (`vike_config` rejects
    /// a non-positive or non-finite ceiling when loading the `policy` rows, naming the section and key);
    /// the guard here is the belt to that braces, for a caller that built a `Policy` some other
    /// way — `0.0` would refuse every order, a silent halt. The rate keeps the old string
    /// semantics exactly: trimmed `f64` parse, garbage/non-positive treated as unset, defaulting
    /// to [`DEFAULT_CONTROL_RATE`].
    ///
    /// ⚠ Was `from_values(Option<&str>, Option<&str>)`, whose first argument was
    /// `VIKE_TRADEHUB_MAX_ORDER_NOTIONAL` — see [`ControlLimitsConfig`]'s doc for why that
    /// variable no longer exists.
    pub fn from_policy(max_notional_per_order: Option<f64>, rate_per_sec: Option<&str>) -> Self {
        let max_notional = max_notional_per_order.filter(|n| n.is_finite() && *n > 0.0);
        let rate_per_sec = rate_per_sec
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|r| *r > 0.0)
            .unwrap_or(DEFAULT_CONTROL_RATE);
        ControlLimitsConfig { max_notional, rate_per_sec }
    }
}

impl ControlLimits {
    /// A fresh per-surface limiter over `config` — the token bucket starts full (`rate_bucket`).
    pub fn new(config: ControlLimitsConfig) -> Self {
        ControlLimits {
            max_notional: config.max_notional,
            rate_per_sec: config.rate_per_sec,
            bucket: rate_bucket(config.rate_per_sec, Instant::now()),
            recent_modify_price: Vec::new(),
            now_ms: vike_model::now_ms,
            session_rows: crate::tradehub_cli::settings::session_rows,
            boot_order_client_ids: std::sync::Arc::default(),
            order_client_id_session: std::sync::Arc::from(""),
            order_sessions: <vike_order_sessions::OrderSessions as vike_model::orders::client_id::OrderSessionsNew>::new_order_sessions(),
            identity: None,
            fed_series: Vec::new(),
        }
    }

    /// Tell this surface the series its node's feeds were wired for at its start: the boot mounts' `(venue, symbol,
    /// interval)` (`PublisherHandle::mounts`). On a paper-only node no other series gets a price ([`Self::fed_series`]).
    #[must_use]
    pub fn with_fed_series(mut self, series: Vec<vike_model::SeriesKey>) -> Self {
        self.fed_series = series;
        self
    }

    /// The series a PAPER-ONLY node's feeds reach (wired once, at its start, for its boot mounts:
    /// `tradehub_cli/paper_feeds.rs`'s `wire_paper_feeds`), or `None` on any other node, whose feeds follow its mounts.
    pub(crate) fn fed_series(&self) -> Option<&[vike_model::SeriesKey]> {
        self.paper_only().then_some(self.fed_series.as_slice())
    }

    /// Tell this surface its node's identity block (`HubIdentityWire::priced_venues` says which venues it prices): an
    /// order on a venue it does not price is refused in [`no_price_feed_refusal`]'s words instead of resting silent.
    #[must_use]
    pub fn with_identity(
        mut self,
        identity: Option<vike_tradehub_client::wire::HubIdentityWire>,
    ) -> Self {
        self.identity = identity;
        self
    }

    /// Whether the node dials a price feed for `venue` (`HubIdentityWire::prices_venue`); `true` on a surface never told.
    /// Typed on both sides: the caller reads a command's venue once at the door, as `lowering`'s `lower_venue` does.
    pub(crate) fn prices(&self, venue: vike_model::Venue) -> bool {
        self.identity.as_ref().is_none_or(|identity| identity.prices_venue(venue))
    }

    /// Whether the node is a paper-only one that states what it prices (`HubIdentityWire::priced_venues`).
    pub(crate) fn paper_only(&self) -> bool {
        self.identity.as_ref().is_some_and(|identity| identity.priced_venues.is_some())
    }

    /// Hand this surface the node's LATE-RETRY memory (decision 0270, D7): the order client ids its orders used
    /// before the last restart (within 24 h), built once at boot from the journal (`vike_core`'s
    /// `RestoreReport::recent_order_client_ids`) and shared read-only. [`super::super::refusal::order_client_id_reuse_refusal`] refuses a command
    /// that names one; a surface never handed it refuses nothing on that ground.
    #[must_use]
    pub fn with_boot_order_client_ids(
        mut self,
        ids: std::sync::Arc<std::collections::HashSet<String>>,
    ) -> Self {
        self.boot_order_client_ids = ids;
        self
    }

    /// The late-retry memory [`Self::with_boot_order_client_ids`] handed in (empty when none was).
    pub(crate) fn boot_order_client_ids(&self) -> &std::collections::HashSet<String> {
        &self.boot_order_client_ids
    }

    /// Hand this surface the session the core mints its own order client ids under
    /// (`vike_core::CoreHandle::order_client_id_session`): [`super::super::refusal::minted_space_refusal`] refuses a command
    /// bringing an id of its space (decision 0207's amendment of 2026-11-28).
    #[must_use]
    pub fn with_order_client_id_session(mut self, session: std::sync::Arc<str>) -> Self {
        self.order_client_id_session = session;
        self
    }

    /// The session [`Self::with_order_client_id_session`] handed in, `None` when none was.
    pub(crate) fn order_client_id_session(&self) -> Option<&str> {
        Some(&*self.order_client_id_session).filter(|s| !s.is_empty())
    }

    /// Hand this surface the core's order table (`vike_core::CoreHandle::order_sessions`, the snapshots'
    /// `order_sessions`): every door gate looks a command's id up in it to find the published rows the id names.
    #[must_use]
    pub fn with_order_sessions(mut self, sessions: std::sync::Arc<dyn OrderSessionsRead>) -> Self {
        self.order_sessions = sessions;
        self
    }

    /// The order table [`Self::with_order_sessions`] handed in.
    pub(crate) fn order_sessions(&self) -> &dyn OrderSessionsRead {
        &self.order_sessions
    }

    /// This surface's clock now: the wall clock, or the instant a test stood it on (`Self::set_clock`).
    pub(crate) fn now_ms(&self) -> i64 {
        (self.now_ms)()
    }

    /// Stand this surface's clock on `now_ms` (a test of the closed-market note).
    #[cfg(test)]
    pub(crate) fn set_clock(&mut self, now_ms: fn() -> i64) {
        self.now_ms = now_ms;
    }

    /// Hand this surface the kept rows the closed-market note reads (a test of the note).
    #[cfg(test)]
    pub(crate) fn set_session_rows(&mut self, rows: fn() -> Vec<vike_model::Instrument>) {
        self.session_rows = rows;
    }

    /// **The RATE token alone** — `Some(reason)` ⇒ REFUSE, `None` ⇒ allow.
    ///
    /// For a verb that is not a [`CommandWire`] at all and therefore has no notional to size: the
    /// account-admin plane (`docs/decisions/0065`). A flood is still a flood — this surface opens
    /// a SQLite transaction per frame — and the cap being n/a is the `SetSetting` vetting decision
    /// verbatim: the one policy key it enforces is defined over ONE ORDER's notional.
    ///
    /// ⚠ It shares the CONNECTION's bucket rather than owning a second one, so an Admin peer
    /// cannot spend an account-verb budget and an order budget at once.
    pub fn vet_rate(&mut self) -> Option<HubRefusal> {
        (!self.take_token())
            .then(|| RefusalTradehubLimit::RateLimited { rate_per_sec: self.rate_per_sec }.into())
    }

    /// The connection's one rate token, from [`rate_bucket`]'s bucket: whole-period refill, a burst of one second of
    /// rate (a short burst, never an unbounded backlog after an idle period).
    fn take_token(&mut self) -> bool {
        self.bucket.take(Instant::now())
    }
}

/// The connection's bucket over `rate_per_sec`: one token per `1/rate` s, a burst of the whole tokens of one second of
/// rate (at least one), full at the start (`vike_utility::token_bucket`'s module doc states the whole-period choice).
/// A rate no period expresses keeps its old answer: zero or below admits nothing, NaN or `+inf` admits everything.
pub(in crate::server) fn rate_bucket(rate_per_sec: f64, now: Instant) -> TokenBucket {
    if rate_per_sec.is_nan() || rate_per_sec == f64::INFINITY {
        return TokenBucket::fresh(now, 1, Duration::ZERO); // a zero period is full at every call
    }
    if rate_per_sec <= 0.0 {
        return TokenBucket::fresh(now, 0, Duration::ZERO); // a zero burst admits nothing
    }
    // `try_`: `1/rate` of a subnormal rate overflows `Duration`, and `from_secs_f64` would PANIC on it.
    let refill = Duration::try_from_secs_f64(1.0 / rate_per_sec).unwrap_or(Duration::MAX);
    TokenBucket::fresh(now, (rate_per_sec as u32).max(1), refill) // `as` truncates (floor) and saturates
}
