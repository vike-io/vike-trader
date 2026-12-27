//! **The tool-feeds lane: the news, the economic calendar, and the equity calendars (earnings,
//! dividends, IPOs) this process HOLDS and polls — what
//! [`Request::NewsFeed`](vike_datahub_client::proto::Request::NewsFeed),
//! [`Request::EconomicCalendar`](vike_datahub_client::proto::Request::EconomicCalendar) and
//! [`Request::EquityCalendar`](vike_datahub_client::proto::Request::EquityCalendar) answer from.**
//!
//! The desktop's News, Economic Calendar, Earnings, Dividends and IPO windows used to call sixteen
//! RSS providers, ForexFactory, Finnhub, FMP and Nasdaq with `ureq` from the UI process, each
//! desktop on its own, with the provider keys on the desktop. They now ask this daemon, which does
//! the provider work ONCE for every client, with the keys on THIS box. The answer SHAPE and the
//! week rule both ends need are `crates/vike-datahub-client/src/tool_feeds/mod.rs`'s; what lives here is
//! everything only the server can have. [`crate::options`] is the model, and its rule is the rule:
//! the TYPE is feature-free, the transport that names the providers is not.
//!
//! # What is feature-free and what is not
//!
//! The verbs must DECODE and ANSWER on every build — a build without the lane answers `NotArmed` —
//! so [`ToolFeedLane`], the parsers (`news`, `econ`, `equity`), the poller cache (`worker`), the
//! once-per-transition failure log (`health`) and the
//! two seams ([`ToolFeedHttp`], [`ToolFeedKeyReader`]) are compiled everywhere, and the parsers' tests run in the
//! default `test` job over scripted seams. Only `http` — the one module that links `ureq` and names
//! the providers' real URLs in a transport — sits behind `tool-feeds-serve`.
//!
//! # ⚠ It polls NOTHING until somebody asks
//!
//! Each feed's poll thread is started by the first request for that feed (`worker`'s module doc), so
//! a datahub whose clients never open the tool windows spends no provider budget, and an entry
//! nobody asks for within two hours stops being polled. ⚠ The one exception is the operator's: with
//! the `flags.record_texts` row on, the text recorder ([`record`]) asks the news and the economic
//! calendar every half minute and stores what is new into `kind=text`, so those two feeds are polled
//! from startup and never pause (decision 0143's amendment of 2026-11-16).
//!
//! # The bounds, every one a server constant
//!
//! | bound | where |
//! |---|---|
//! | which providers | [`ToolFeedEndpoints`] (the production table: [`news::FEEDS`], one calendar URL, three bases) |
//! | news cadence / calendar cadence | [`NEWS_CADENCE`] / [`CALENDAR_CADENCE`], the equity feeds' [`EQUITY_CADENCE`]: the DEFAULTS of [`ToolFeedCadences`], which the box's three `config.datahub_*_poll_secs` rows replace (60 to 86400 seconds, refused outside it) |
//! | retry after a failure | [`MIN_RETRY`], doubling to the cadence; an absent key is asked again every [`KEY_RECHECK`], of the boot's held read |
//! | how many items / how long a summary | `vike_datahub_client::tool_feeds::{MAX_NEWS_ITEMS, NEWS_SUMMARY_CHARS}` |
//! | which equity weeks | `vike_datahub_client::tool_feeds::validate_equity_week`, `EQUITY_WEEKS_AHEAD` either side |
//!
//! A request SELECTS from what is held and never moves a provider call: no request names a URL, a key
//! or a cadence, and the equity week the poller fetches is a validated Monday — digits and dashes,
//! so it cannot shape a URL. That is why the three verbs are `Observe` and why the keyed providers'
//! budget is the operator's to spend on the server's schedule (decision 0097's reopener, argued in
//! the decision record for this lane).

use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use vike_config::config::{MAX_FEED_POLL_SECS, MIN_FEED_POLL_SECS};
use vike_datahub_client::tool_feeds::{
    CalendarEconomicEvent, CalendarEquityDividendRow, CalendarEquityEarningsRow,
    CalendarEquityIpoRow, CalendarEquityReply, DatahubPollOutcome, NewsItem,
};
use vike_model::secret::Secret;

pub mod econ;
pub mod equity;
pub mod health;
#[cfg(feature = "tool-feeds-serve")]
pub mod http;
pub mod news;
pub mod record;
pub mod worker;

use self::worker::{ToolFeedGenerationBoard, ToolFeedSchedule, ToolFeedWorker};

/// The credential-store key of the Finnhub earnings key — the NAME only; a value is never held in a
/// `const`. ⚠ The settings registry reads this literal as THIS crate reading the credential
/// (`crates/vike-config/src/settings/rows/daemons.rs`).
pub const FINNHUB_API_KEY: &str = "FINNHUB_API_KEY";

/// The credential-store key of the FMP dividends key (see [`FINNHUB_API_KEY`]).
pub const FMP_API_KEY: &str = "FMP_API_KEY";

/// How long after a good news poll the next one is due (the desktop's). The DEFAULT: the box's
/// `config.datahub_news_poll_secs` row replaces it through [`ToolFeedCadences`].
pub const NEWS_CADENCE: Duration = Duration::from_secs(300);

/// How long after a good ForexFactory poll the next one is due (the desktop's). The DEFAULT:
/// `config.datahub_calendar_poll_secs` replaces it through [`ToolFeedCadences`].
pub const CALENDAR_CADENCE: Duration = Duration::from_secs(1800);

/// How long after a good Finnhub / FMP / Nasdaq poll the next one is due (the desktop's). The
/// DEFAULT: `config.datahub_equity_poll_secs` replaces it through [`ToolFeedCadences`].
pub const EQUITY_CADENCE: Duration = Duration::from_secs(1800);

/// The first retry after a failed poll (and after an empty IPO answer, the desktop's 60 s); doubles
/// per consecutive failure up to the feed's cadence. ⚠ It is also the SHORTEST cadence a row may ask
/// for, built from that floor (`vike_config::config::MIN_FEED_POLL_SECS`), so a retry never outruns
/// the cadence it backs off toward.
pub const MIN_RETRY: Duration = Duration::from_secs(MIN_FEED_POLL_SECS as u64);

/// **The three poll cadences of one lane**, a PARAMETER of [`ToolFeedLane::new`]: this library reads
/// no setting. [`ToolFeedCadences::default`] is the lane's own ([`NEWS_CADENCE`] and its two siblings);
/// `crate::datahub_cli`'s `lanes::load_feed_cadences` builds the box's from the three
/// `config.datahub_*_poll_secs` rows through [`ToolFeedCadences::from_rows`].
///
/// A cadence is how long after a GOOD poll the next one is due. It also rides every `Snapshot` reply
/// (`cadence_secs`), which is how the desktop derives how stale a feed may be before it says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolFeedCadences {
    /// The news RSS feeds.
    pub news: Duration,
    /// ForexFactory's economic calendar.
    pub calendar: Duration,
    /// The three equity feeds (Finnhub earnings, FMP dividends, Nasdaq IPOs), one cadence for all.
    pub equity: Duration,
}

impl Default for ToolFeedCadences {
    fn default() -> Self {
        Self { news: NEWS_CADENCE, calendar: CALENDAR_CADENCE, equity: EQUITY_CADENCE }
    }
}

impl ToolFeedCadences {
    /// The cadences the three rows say, in seconds; an absent row keeps that feed's default.
    ///
    /// A value outside `vike_config::config::MIN_FEED_POLL_SECS..=MAX_FEED_POLL_SECS` is REFUSED here
    /// too, naming the row: the settings loader already refused it at the write and at the load, so
    /// this is the lane's own guard against a zero cadence, which would poll a provider in a tight
    /// loop. It never clamps.
    pub fn from_rows(
        news_secs: Option<u32>,
        calendar_secs: Option<u32>,
        equity_secs: Option<u32>,
    ) -> Result<Self, String> {
        let pick = |key: &str, row: Option<u32>, default: Duration| match row {
            None => Ok(default),
            Some(secs) if (MIN_FEED_POLL_SECS..=MAX_FEED_POLL_SECS).contains(&secs) => {
                Ok(Duration::from_secs(u64::from(secs)))
            }
            Some(secs) => Err(format!(
                "config.{key} = {secs} is outside {MIN_FEED_POLL_SECS} to {MAX_FEED_POLL_SECS} \
                 seconds"
            )),
        };
        let defaults = Self::default();
        Ok(Self {
            news: pick("datahub_news_poll_secs", news_secs, defaults.news)?,
            calendar: pick("datahub_calendar_poll_secs", calendar_secs, defaults.calendar)?,
            equity: pick("datahub_equity_poll_secs", equity_secs, defaults.equity)?,
        })
    }
}

/// How often an ABSENT key is looked for again — no provider call. The answer comes from the read the
/// datahub's boot made of its declared deployment names (`crates/vike-boot/src/lib.rs`'s `boot`, step
/// 3), so a key stored after start takes effect at the datahub's next start, not at this recheck.
pub const KEY_RECHECK: Duration = Duration::from_secs(60);

/// What reading one credential name came to — three states, never folded (a store that exists and
/// cannot be read is not "no key": that is a permissions bug wearing the unconfigured answer).
#[derive(Debug)]
pub enum ToolFeedKeyRead {
    /// The store holds a non-blank value (`Secret::non_blank`: a key held only long enough to put
    /// it on the wire, with a `Debug` that prints no value).
    Present(Secret<String>),
    /// The store answered and holds none (or there is no store at all).
    Absent,
    /// The store exists and would not read; the reader has logged why.
    Unreadable,
}

/// **The scoped credential read, as the lane sees it**: ask for ONE name, get one answer. A trait so
/// the lane's key handling is tested over a scripted reader, and so the lane holds no store.
pub trait ToolFeedKeyReader: Send + Sync {
    fn read(&self, name: &str) -> ToolFeedKeyRead;
}

/// **The real reader: a scoped read of the settings database, one name at a time.**
///
/// Decision 0097's pattern, narrowed to this lane: the read declares exactly the name it is asked
/// for (`vike_secrets::CredentialKeyScope::of([name])`), and the lane holds nothing between calls —
/// the poller asks again each cycle. The handle answers a name the datahub's boot declared from that
/// boot's one read of `keys.db` (`vike_secrets::CredentialStore::hold_deployment_keys`), so a key
/// stored, rotated or removed after start is what the datahub's NEXT START sees. A directory-less
/// process has no store, which is `Absent` (the live gate's answer). The value reaches no log line: the
/// lines this logs carry the store's error text (paths and OS reasons) and the NAME.
pub struct ToolFeedKeyReaderStore {
    store: vike_secrets::CredentialStore,
}

impl ToolFeedKeyReaderStore {
    /// Over the boot's credential store handle (`vike_boot::Booted::store`); a handle with no
    /// location is the directory-less process.
    pub fn new(store: vike_secrets::CredentialStore) -> Self {
        Self { store }
    }
}

impl ToolFeedKeyReader for ToolFeedKeyReaderStore {
    fn read(&self, name: &str) -> ToolFeedKeyRead {
        if self.store.location().is_none() {
            return ToolFeedKeyRead::Absent;
        }
        let scope = vike_secrets::CredentialKeyScope::of([name]);
        match self.store.read(&scope) {
            Ok(scoped) => match scoped.get(name).declared() {
                Ok(Some(value)) => Secret::non_blank(value)
                    .map_or(ToolFeedKeyRead::Absent, ToolFeedKeyRead::Present),
                Ok(None) => ToolFeedKeyRead::Absent,
                Err(e) => {
                    // Unreachable (the scope declares `name`), but a defect must not read as absent.
                    tracing::error!(error = %e, "vike-datahub tool feeds: a credential read left its own scope");
                    ToolFeedKeyRead::Unreadable
                }
            },
            Err(e) => {
                tracing::error!(
                    error = %e,
                    key = name,
                    "the credential store could not be read for a tool feed's API key; the feed keeps \
                     its last good rows, and this is NOT the same as the key being absent"
                );
                ToolFeedKeyRead::Unreadable
            }
        }
    }
}

/// **One GET** the lane asks its transport to make. No `Debug`: a request may carry a credential
/// (a header value or a query parameter) and none must ever be formatted into a log line.
pub struct ToolFeedHttpGet {
    url: String,
    headers: Vec<(&'static str, String)>,
    timeout: Duration,
    carries_key: bool,
}

impl ToolFeedHttpGet {
    pub fn new(url: impl Into<String>, timeout: Duration) -> Self {
        Self { url: url.into(), headers: Vec::new(), timeout, carries_key: false }
    }

    /// Marks a request that carries a provider key (a header or a query parameter): the transport follows NO
    /// redirect for it, so the key never reaches a host the `Location` names.
    #[must_use]
    pub fn carrying_a_key(mut self) -> Self {
        self.carries_key = true;
        self
    }

    pub fn carries_key(&self) -> bool {
        self.carries_key
    }

    /// A JSON `Accept`. The `User-Agent` is the transport agent's own (`vike_transport::http::USER_AGENT`), never
    /// a request's.
    #[must_use]
    pub fn accepting_json(self) -> Self {
        self.with_header("Accept", "application/json, text/plain, */*")
    }

    #[must_use]
    pub fn with_header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn headers(&self) -> &[(&'static str, String)] {
        &self.headers
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }
}

/// **The source seam: how the lane reaches a provider.** `Ok` is a 2xx body as text; `Err` is a
/// short reason that names no URL and no credential. The real implementation is `http::ToolFeedHttpUreq`
/// (`tool-feeds-serve`); tests script it, or stand it in front of a loopback server.
pub trait ToolFeedHttp: Send + Sync {
    fn get(&self, request: &ToolFeedHttpGet) -> Result<String, String>;
}

/// **The provider addresses**, injectable so a test points the whole lane at a loopback stand-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolFeedEndpoints {
    /// The news RSS providers.
    pub news: Vec<news::NewsPollerSpec>,
    /// ForexFactory's weekly calendar JSON, the whole URL.
    pub calendar_url: String,
    /// Finnhub's origin (`https://finnhub.io`); the lane appends `/api/v1/calendar/earnings?..`.
    pub finnhub_base: String,
    /// FMP's origin; the lane appends `/stable/dividends-calendar?..`.
    pub fmp_base: String,
    /// Nasdaq's origin; the lane appends `/api/ipo/calendar?date=..`.
    pub nasdaq_base: String,
}

impl ToolFeedEndpoints {
    /// The real providers.
    pub fn production() -> Self {
        Self {
            news: news::production_feeds(),
            calendar_url: "https://nfs.faireconomy.media/ff_calendar_thisweek.json".to_string(),
            finnhub_base: "https://finnhub.io".to_string(),
            fmp_base: "https://financialmodelingprep.com".to_string(),
            nasdaq_base: "https://api.nasdaq.com".to_string(),
        }
    }
}

/// **The lane the three verbs read**: one [`ToolFeedWorker`] per feed. Its mere EXISTENCE is the arming —
/// a build without `tool-feeds-serve` mounts none and the verbs answer `NotArmed`.
pub struct ToolFeedLane {
    news: Arc<ToolFeedWorker<(), NewsItem>>,
    economic: Arc<ToolFeedWorker<(), CalendarEconomicEvent>>,
    earnings: Arc<ToolFeedWorker<String, CalendarEquityEarningsRow>>,
    dividends: Arc<ToolFeedWorker<String, CalendarEquityDividendRow>>,
    ipos: Arc<ToolFeedWorker<String, CalendarEquityIpoRow>>,
    now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl ToolFeedLane {
    /// A lane over `http` and `keys` against `endpoints`, polling each feed on `cadences`
    /// ([`ToolFeedCadences::default`] for the lane's own). `now_ms` is the clock (the lane's only source of
    /// "today" and of every `fetched_at_ms`); `autostart: false` is the test seam that spawns no
    /// thread (see [`ToolFeedWorker::new`]). Nothing is polled by constructing it.
    pub fn new(
        http: Arc<dyn ToolFeedHttp>,
        keys: Arc<dyn ToolFeedKeyReader>,
        endpoints: ToolFeedEndpoints,
        cadences: ToolFeedCadences,
        now_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
        autostart: bool,
    ) -> Self {
        // Seeded from the start time: a generation from a previous run of this daemon equals no
        // number this run mints (`worker`'s module doc).
        let counter = Arc::new(AtomicU64::new(u64::try_from(now_ms()).unwrap_or(0)));
        let single = |cadence: Duration| ToolFeedSchedule {
            cadence,
            min_retry: MIN_RETRY,
            key_recheck: KEY_RECHECK,
            retry_when_empty: false,
        };

        let news_poller = news::NewsPoller::new(endpoints.news.clone(), Arc::clone(&http));
        let news = ToolFeedWorker::new(
            "news",
            single(cadences.news),
            ToolFeedGenerationBoard::new(Arc::clone(&counter)),
            Arc::clone(&now_ms),
            autostart,
            move |_: &()| news_poller.poll(),
        );

        let (calendar_http, calendar_url) = (Arc::clone(&http), endpoints.calendar_url.clone());
        let calendar_health = health::ToolFeedProviderHealth::new();
        let economic = ToolFeedWorker::new(
            "economic",
            single(cadences.calendar),
            ToolFeedGenerationBoard::new(Arc::clone(&counter)),
            Arc::clone(&now_ms),
            autostart,
            move |_: &()| econ::poll(calendar_http.as_ref(), &calendar_health, &calendar_url),
        );

        // The three equity feeds of one week serve ONE generation (`worker`'s module doc).
        let week_board = ToolFeedGenerationBoard::new(Arc::clone(&counter));
        let (earn_http, earn_keys, finnhub) =
            (Arc::clone(&http), Arc::clone(&keys), endpoints.finnhub_base.clone());
        let earn_health = health::ToolFeedProviderHealth::new();
        let earnings = ToolFeedWorker::new(
            "earnings",
            single(cadences.equity),
            Arc::clone(&week_board),
            Arc::clone(&now_ms),
            autostart,
            move |week: &String| {
                equity::poll_earnings(
                    earn_http.as_ref(),
                    earn_keys.as_ref(),
                    &earn_health,
                    &finnhub,
                    week,
                )
            },
        );
        let (div_http, div_keys, fmp) =
            (Arc::clone(&http), Arc::clone(&keys), endpoints.fmp_base.clone());
        let div_health = health::ToolFeedProviderHealth::new();
        let dividends = ToolFeedWorker::new(
            "dividends",
            single(cadences.equity),
            Arc::clone(&week_board),
            Arc::clone(&now_ms),
            autostart,
            move |week: &String| {
                equity::poll_dividends(
                    div_http.as_ref(),
                    div_keys.as_ref(),
                    &div_health,
                    &fmp,
                    week,
                )
            },
        );
        let (ipo_http, ipo_poller) =
            (Arc::clone(&http), equity::CalendarIpoPoller::new(endpoints.nasdaq_base));
        let ipos = ToolFeedWorker::new(
            "ipos",
            ToolFeedSchedule { retry_when_empty: true, ..single(cadences.equity) },
            week_board,
            Arc::clone(&now_ms),
            autostart,
            move |week: &String| ipo_poller.poll(ipo_http.as_ref(), week),
        );

        Self { news, economic, earnings, dividends, ipos, now_ms }
    }

    /// The news feed's current state, for a request carrying `if_generation`.
    pub fn news(&self, if_generation: Option<u64>) -> DatahubPollOutcome<NewsItem> {
        self.news.read(&(), if_generation)
    }

    /// The economic calendar's current state.
    pub fn economic_calendar(
        &self,
        if_generation: Option<u64>,
    ) -> DatahubPollOutcome<CalendarEconomicEvent> {
        self.economic.read(&(), if_generation)
    }

    /// The three equity feeds' current state for `week_start`, a Monday the caller has already
    /// validated against [`Self::today_iso`] (`validate_equity_week`): nothing else may reach the
    /// pollers, whose URLs it is part of.
    pub fn equity_calendar(
        &self,
        week_start: &str,
        if_generation: Option<u64>,
    ) -> CalendarEquityReply {
        // ⚠ THREE reads, no common lock: a poll landing between them would leave one feed answered
        // at the old generation and another at the new, and a client holding the newer number would
        // then be told "unchanged" about rows it never received. The week's feeds share one board, so
        // a consistent reply is one whose generations all agree; a change is rare (a poll per half
        // hour), so one more pass settles it.
        let mut reply = self.read_equity(week_start, if_generation);
        for _ in 0..EQUITY_CONSISTENCY_RETRIES {
            if equity_generations_agree(&reply) {
                break;
            }
            reply = self.read_equity(week_start, if_generation);
        }
        reply
    }

    fn read_equity(&self, week_start: &str, if_generation: Option<u64>) -> CalendarEquityReply {
        let week = week_start.to_string();
        CalendarEquityReply {
            earnings: self.earnings.read(&week, if_generation),
            dividends: self.dividends.read(&week, if_generation),
            ipos: self.ipos.read(&week, if_generation),
        }
    }

    /// The server's current UTC date, ISO — what the equity week rule measures from.
    pub fn today_iso(&self) -> String {
        match chrono::DateTime::from_timestamp_millis((self.now_ms)()) {
            Some(now) => now.format("%Y-%m-%d").to_string(),
            None => String::new(),
        }
    }

    /// Whether any feed's poll thread has started — false until the first request (a test probe of
    /// the lazy-start rule).
    pub fn any_started(&self) -> bool {
        self.news.started()
            || self.economic.started()
            || self.earnings.started()
            || self.dividends.started()
            || self.ipos.started()
    }
}

/// How many times [`ToolFeedLane::equity_calendar`] re-reads a reply whose feeds disagree about the
/// week's generation before giving up and sending it.
const EQUITY_CONSISTENCY_RETRIES: usize = 4;

/// Whether every outcome of `reply` that carries a generation carries the same one.
fn equity_generations_agree(reply: &CalendarEquityReply) -> bool {
    let generations =
        [reply.earnings.generation(), reply.dividends.generation(), reply.ipos.generation()];
    let mut present = generations.iter().flatten();
    match present.next() {
        Some(first) => present.all(|g| g == first),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECS: fn(u64) -> Duration = Duration::from_secs;

    /// **The settings loader's range is this lane's own** ([`MIN_RETRY`] is built from its floor):
    /// the first retry after a failure is a minute, and every default sits inside the range.
    #[test]
    fn the_config_range_is_the_lanes_own() {
        assert_eq!(MIN_RETRY, SECS(60), "the first retry is a minute");
        for default in [NEWS_CADENCE, CALENDAR_CADENCE, EQUITY_CADENCE] {
            let secs = default.as_secs();
            assert!(
                (u64::from(MIN_FEED_POLL_SECS)..=u64::from(MAX_FEED_POLL_SECS)).contains(&secs),
                "{default:?} is outside the range a row is allowed"
            );
        }
    }

    /// With no row the lane polls as it always did.
    #[test]
    fn absent_rows_are_the_default_cadences() {
        let none = ToolFeedCadences::from_rows(None, None, None).unwrap();
        assert_eq!(none, ToolFeedCadences::default());
        assert_eq!((none.news, none.calendar, none.equity), (SECS(300), SECS(1800), SECS(1800)));
    }

    /// Each row replaces its own feed's cadence and no other.
    #[test]
    fn each_row_replaces_only_its_own_feed() {
        let d = ToolFeedCadences::default();
        let news = ToolFeedCadences::from_rows(Some(61), None, None).unwrap();
        assert_eq!(news, ToolFeedCadences { news: SECS(61), ..d });
        let calendar = ToolFeedCadences::from_rows(None, Some(3_600), None).unwrap();
        assert_eq!(calendar, ToolFeedCadences { calendar: SECS(3_600), ..d });
        let equity = ToolFeedCadences::from_rows(None, None, Some(7_200)).unwrap();
        assert_eq!(equity, ToolFeedCadences { equity: SECS(7_200), ..d });
    }

    /// Both ends of the range are taken; one second outside either end, and zero, are refused
    /// naming the row, never clamped.
    #[test]
    fn the_ends_are_taken_and_one_outside_each_is_refused_naming_the_row() {
        for ok in [MIN_FEED_POLL_SECS, MAX_FEED_POLL_SECS] {
            let c = ToolFeedCadences::from_rows(Some(ok), Some(ok), Some(ok)).unwrap();
            assert_eq!(c.news, SECS(u64::from(ok)));
            assert!(c.news == c.calendar && c.calendar == c.equity, "{c:?}");
        }
        for bad in [0, MIN_FEED_POLL_SECS - 1, MAX_FEED_POLL_SECS + 1, u32::MAX] {
            for (row, key) in [
                (ToolFeedCadences::from_rows(Some(bad), None, None), "datahub_news_poll_secs"),
                (ToolFeedCadences::from_rows(None, Some(bad), None), "datahub_calendar_poll_secs"),
                (ToolFeedCadences::from_rows(None, None, Some(bad)), "datahub_equity_poll_secs"),
            ] {
                let msg = row.expect_err("outside the range");
                assert!(msg.contains(&format!("config.{key} = {bad} ")), "{bad}: {msg}");
            }
        }
    }
}
