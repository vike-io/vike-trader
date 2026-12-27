//! `DatahubClient`'s strategy-lane verbs: the dial under [`Scope::Trade`] and `strategy_open`, the wire's
//! second mode switch (`Request::StrategyOpen`), which CONSUMES the client and hands back the raw socket.
//!
//! What follows the open reply is the TUBE's (`vike_market_stream::wire`), read and written by its
//! receiving engine; the dial-and-open as an `Opener` is `crate::strat::StreamOpenerStrategyLane`. These two methods
//! are in the `client` module because the socket and the handshake state are its private fields.

use super::*;
use crate::proto::{
    FEATURE_FORECASTS, FEATURE_FUNDING_HISTORY, FEATURE_INPUT_BAR_COLUMNS, FEATURE_INPUT_BARS,
    FEATURE_PERP_METRICS, FEATURE_STRATEGY_LANE, FEATURE_STREAM_BAR_FILL, FEATURE_STREAM_CLASS,
    FEATURE_STREAM_FUNDING, FEATURE_SYMBOL_FACTS, FORECAST_COLUMNS, advertised_strategy_venues,
};
use vike_data::ExecForecastRow;

/// What a successful [`DatahubClient::strategy_open`] learned: the positional answer, unpacked, so a caller
/// never matches `Response` again on a socket that has stopped carrying one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StrategyLaneOpenedInfo {
    /// The daemon's name for this lane session (a log and diagnostics key, nothing else).
    pub session: u64,
    /// The daemon's own heartbeat period, UNCLAMPED: the caller clamps it into
    /// `STRATEGY_LANE_HEARTBEAT_MIN..=STRATEGY_LANE_HEARTBEAT_MAX` and arms `max(STRATEGY_LANE_READ_FLOOR, 3 x period)`.
    pub heartbeat_ms: u64,
    /// Whether the daemon advertised [`FEATURE_STREAM_CLASS`] (a `class` on a `Sub`, the `Delivery`
    /// frame): without it the daemon ignores a class it is sent.
    pub delivery_class: bool,
    /// Whether the daemon advertised [`FEATURE_STREAM_FUNDING`]: the tube then asks it for the venue's
    /// funding frames; without it nothing is asked, so a daemon that predates the frame never sees it.
    pub funding: bool,
    /// Whether the daemon advertised [`FEATURE_STREAM_BAR_FILL`]: the tube then asks it for fill frames; without it
    /// nothing is asked, and the daemon sends each missed close as a plain close.
    pub bar_fill: bool,
}

impl DatahubClient {
    /// **Does this daemon serve a strategy lane for `venue`?** Read off the features its `Welcome` advertised and
    /// nothing else (no byte is sent): `Err` of kind [`io::ErrorKind::Unsupported`] naming the string when it
    /// advertises no [`FEATURE_STRATEGY_LANE`] or no `strategy_venue=` entry for the venue. [`Self::strategy_open`] asks
    /// it before it sends anything, and the tradehub's feed gate asks it for every mounted venue BEFORE a core
    /// exists, so a daemon that cannot serve a mounted venue (an older or smaller build during a rolling deploy)
    /// is a held feed with the words, not a start that dies after its core is up.
    pub fn check_strategy_lane(&self, venue: &str) -> io::Result<()> {
        if !self.features().iter().any(|f| f == FEATURE_STRATEGY_LANE) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "datahub does not advertise `{FEATURE_STRATEGY_LANE}` (advertised: {:?}) - it \
                     serves no strategy lane. Nothing was sent.",
                    self.features()
                ),
            ));
        }
        if !advertised_strategy_venues(self.features()).iter().any(|v| v == venue) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "datahub serves no strategy lane for {venue} (it serves {:?}). Nothing was sent.",
                    advertised_strategy_venues(self.features())
                ),
            ));
        }
        Ok(())
    }

    /// Dial `addr` and authenticate under [`Scope::Trade`] to the DATA daemon, handing `observe` the
    /// freshly dialled socket BEFORE the handshake reads from it.
    ///
    /// Refused BEFORE anything is dialled with [`HubCallError::AccessDenied`] when `keys` holds no
    /// Trade key (a mac signed with the empty key would otherwise be sent), and after the handshake with
    /// the same variant when the daemon authenticated nothing: a key-less datahub serves no lane, and a
    /// connect that quietly degraded to unauthenticated would be a `StrategyOpen` the daemon must refuse.
    pub fn connect_strategy_lane(
        addr: &str,
        keys: &HubKeys,
        observe: impl FnOnce(&TcpStream),
    ) -> Result<Self, HubCallError> {
        if !keys.has(Scope::Trade) {
            // No address in the words: every caller writes it once (`crate::strat`'s `datahub_text`).
            return Err(HubCallError::AccessDenied(
                "no trade hub key is configured for this link, so a strategy lane cannot be opened \
                 (nothing was dialled)"
                    .to_string(),
            ));
        }
        let conn = HubConnection::connect_authed_observed(
            addr,
            keys,
            Scope::Trade,
            Some(Plane::Data),
            DATAHUB_DOMAIN,
            PROTO_VERSION,
            observe,
        )?;
        if conn.authenticated_scope() != Some(Scope::Trade) {
            return Err(HubCallError::AccessDenied(
                "the datahub authenticated nothing (it holds no hub keys), so it serves no strategy lane"
                    .to_string(),
            ));
        }
        Ok(Self::negotiated(conn))
    }

    /// **The stored funding settlements of `(venue, symbol)` in `[start, end]`** (epoch-ms, inclusive) on this
    /// strategy-lane connection ([`crate::proto::Request::StrategyFundingHistory`]): the store's `perp_metrics`
    /// settlements (decision 0328), one row per settlement, each carrying its rate. Refused LOCALLY, nothing sent, by a
    /// daemon that does not advertise [`FEATURE_FUNDING_HISTORY`]; a daemon-side refusal is its text.
    pub fn strategy_funding_history(
        &mut self,
        venue: &str,
        symbol: &str,
        start: i64,
        end: i64,
    ) -> Result<Vec<PerpMetric>, String> {
        if !self.features().iter().any(|f| f == FEATURE_FUNDING_HISTORY) {
            return Err(format!(
                "datahub does not advertise `{FEATURE_FUNDING_HISTORY}` (an older build, or no strategy lane): \
                 its stored funding cannot be read on the lane. Nothing was sent."
            ));
        }
        let request = Request::StrategyFundingHistory {
            venue: venue.to_string(),
            symbol: symbol.to_string(),
            start,
            end,
        };
        match self.exchange_shown(&request)? {
            Response::PerpMetrics(rows) => Ok(rows),
            Response::Error(msg) => Err(msg),
            other => {
                Err(format!("protocol desync: expected PerpMetrics, got {}", response_kind(&other)))
            }
        }
    }

    /// **The stored bars of `(venue, symbol, interval)` in `[start, end]`** (epoch-ms, inclusive) on this
    /// strategy-lane connection ([`crate::proto::Request::StrategyInputBars`]): the venue's own candles, or the
    /// `source` lane of them (a user's `user-<label>` import), the read a live strategy mount's input makes
    /// (decision 0271's live half). Refused LOCALLY, nothing sent, by a daemon that does not advertise
    /// [`FEATURE_INPUT_BARS`]; a daemon-side refusal is its text.
    pub fn strategy_input_bars(
        &mut self,
        venue: &str,
        symbol: &str,
        interval: &str,
        source: Option<&str>,
        start: i64,
        end: i64,
    ) -> Result<Vec<Bar>, String> {
        if !self.features().iter().any(|f| f == FEATURE_INPUT_BARS) {
            return Err(format!(
                "datahub does not advertise `{FEATURE_INPUT_BARS}` (an older build, or no strategy lane): \
                 a strategy input's stored bars cannot be read on the lane. Nothing was sent."
            ));
        }
        // As the bar columns from a datahub that answers them (the same rows, no float as text), else JSON.
        let columns = self
            .features()
            .iter()
            .any(|f| f == FEATURE_INPUT_BAR_COLUMNS)
            .then(|| self.bar_columns_body());
        let request = Request::StrategyInputBars {
            venue: venue.to_string(),
            symbol: symbol.to_string(),
            interval: interval.to_string(),
            source: source.map(str::to_string),
            start,
            end,
            columns,
        };
        if columns.is_some() {
            let mut bars = Vec::new();
            self.columns_exchange(&request, &crate::proto::BAR_COLUMNS, &mut bars)?;
            return Ok(bars);
        }
        match self.exchange_shown(&request)? {
            Response::Bars(bars) => Ok(bars),
            Response::Error(msg) => Err(msg),
            other => Err(format!("protocol desync: expected Bars, got {}", response_kind(&other))),
        }
    }

    /// **The facts of `symbol` on `venue` for a paper account that holds no trade lease**
    /// ([`crate::proto::Request::StrategySymbolFacts`]): the store's recorded row, else the venue's public catalog
    /// row the datahub reads once through the gatewayhub. Refused LOCALLY, nothing sent, by a daemon that does not
    /// advertise [`FEATURE_SYMBOL_FACTS`] ([`HubCallError::NotOffered`]); a daemon-side refusal (neither source
    /// answered) is [`HubCallError::Refused`] with its text; a link that carried no answer is the exchange's own
    /// error, so [`HubCallError::failure_outcome`] tells the datahub's answer about the symbol from its absence.
    pub fn strategy_symbol_facts(
        &mut self,
        venue: &str,
        symbol: &str,
    ) -> Result<SymbolProperties, HubCallError> {
        if !self.features().iter().any(|f| f == FEATURE_SYMBOL_FACTS) {
            return Err(HubCallError::NotOffered {
                feature: FEATURE_SYMBOL_FACTS.to_string(),
                text: format!(
                    "datahub does not advertise `{FEATURE_SYMBOL_FACTS}` (an older build, or no strategy lane): \
                     a symbol's facts cannot be read on the lane. Nothing was sent."
                ),
            });
        }
        let request =
            Request::StrategySymbolFacts { venue: venue.to_string(), symbol: symbol.to_string() };
        match self.exchange(&request)? {
            Response::Properties(Some(facts)) => Ok(*facts),
            Response::Properties(None) => Err(HubCallError::Refused {
                id: None,
                text: format!("datahub states no facts of `{symbol}` on {venue}"),
                error: None,
            }),
            Response::Error(text) => Err(HubCallError::Refused { id: None, text, error: None }),
            Response::Refused(refusal) => Err(HubCallError::Refused {
                id: Some(refusal.id),
                text: refusal.text,
                error: refusal.error,
            }),
            other => Err(HubCallError::Protocol(
                format!("protocol desync: expected Properties, got {}", response_kind(&other))
                    .into(),
            )),
        }
    }

    /// **The stored forecasts the live strategies published for `(venue, symbol)`, decided in `[start, end]`**
    /// (epoch-ms, inclusive) on this strategy-lane connection ([`crate::proto::Request::StrategyForecasts`]): the
    /// `kind=exec_forecast` rows, every mount's, ts-ascending. Refused LOCALLY, nothing sent, by a daemon that does
    /// not advertise [`FEATURE_FORECASTS`]; a daemon-side refusal is its text.
    pub fn strategy_forecasts(
        &mut self,
        venue: &str,
        symbol: &str,
        start: i64,
        end: i64,
    ) -> Result<Vec<ExecForecastRow>, String> {
        if !self.features().iter().any(|f| f == FEATURE_FORECASTS) {
            return Err(format!(
                "datahub does not advertise `{FEATURE_FORECASTS}` (an older build, or no strategy lane): \
                 the published forecasts cannot be read on the lane. Nothing was sent."
            ));
        }
        // As columns where the daemon answers them (`FEATURE_SCAN_COLUMNS`), else JSON.
        let columns = self.scan_columns_body();
        let request = Request::StrategyForecasts {
            venue: venue.to_string(),
            symbol: symbol.to_string(),
            start,
            end,
            columns,
        };
        if columns.is_some() {
            return self.columns_rows(&request, &FORECAST_COLUMNS);
        }
        match self.exchange_shown(&request)? {
            Response::Forecasts(rows) => Ok(rows),
            Response::Error(msg) => Err(msg),
            other => {
                Err(format!("protocol desync: expected Forecasts, got {}", response_kind(&other)))
            }
        }
    }

    /// **The stored perp metrics of `(venue, symbol)` in `[start, end]`** (epoch-ms, inclusive) on this strategy-lane
    /// connection ([`crate::proto::Request::StrategyPerpMetrics`]): the `kind=perp_metrics` rows, every producer's,
    /// ts-ascending as the store holds them (the caller merges one `ts`'s rows,
    /// `vike_data::perp_metrics_log::merged_by_ts`). Refused LOCALLY, nothing sent, by a daemon that does not
    /// advertise [`FEATURE_PERP_METRICS`] ([`HubCallError::NotOffered`]); a daemon-side refusal (a history longer
    /// than one reply among them) is [`HubCallError::Refused`] with its id and text.
    pub fn strategy_perp_metrics(
        &mut self,
        venue: &str,
        symbol: &str,
        start: i64,
        end: i64,
    ) -> Result<Vec<PerpMetric>, HubCallError> {
        if !self.features().iter().any(|f| f == FEATURE_PERP_METRICS) {
            return Err(HubCallError::NotOffered {
                feature: FEATURE_PERP_METRICS.to_string(),
                text: format!(
                    "datahub does not advertise `{FEATURE_PERP_METRICS}` (an older build, or no strategy lane): \
                     its stored perp metrics cannot be read on the lane. Nothing was sent."
                ),
            });
        }
        let request = Request::StrategyPerpMetrics {
            venue: venue.to_string(),
            symbol: symbol.to_string(),
            start,
            end,
        };
        match self.exchange(&request)? {
            Response::PerpMetrics(rows) => Ok(rows),
            Response::Error(text) => Err(HubCallError::Refused { id: None, text, error: None }),
            Response::Refused(refusal) => Err(HubCallError::Refused {
                id: Some(refusal.id),
                text: refusal.text,
                error: refusal.error,
            }),
            // not-a-refusal: a reply of another shape is a desync of one build's two halves, a bug for the log
            other => Err(HubCallError::Protocol(
                format!("protocol desync: expected PerpMetrics, got {}", response_kind(&other))
                    .into(),
            )),
        }
    }

    /// **Open a STRATEGY-LANE stream on this connection**, CONSUMING the client: on success the socket
    /// speaks the tube's frames and no positional verb may ever be sent on it again (see
    /// [`crate::proto::Request::StrategyOpen`]), so the raw [`TcpStream`] is handed back with its WRITE bound
    /// armed (a client frame is tens of bytes: a write blocked this long is a peer that stopped reading) and
    /// its read bound CLEARED for the tube's reader to arm from the stated heartbeat.
    ///
    /// Checked LOCALLY, naming the string, before a byte is sent: the daemon must advertise
    /// [`FEATURE_STRATEGY_LANE`] and the venue's `strategy_venue=` entry ([`io::ErrorKind::Unsupported`]).
    /// A daemon-side refusal ([`Response::Error`]: an unserved venue, a network the venue does not take, a
    /// full lane) is an [`io::ErrorKind::Other`] error carrying the daemon's text unchanged. `reply` bounds
    /// the open reply (a pure lookup: nothing the daemon does there waits on a venue).
    pub fn strategy_open(
        mut self,
        venue: &str,
        network: Option<&str>,
        reply: Duration,
        write_timeout: Duration,
    ) -> io::Result<(StrategyLaneOpenedInfo, TcpStream)> {
        self.check_strategy_lane(venue)?;
        self.set_reply_timeout(Some(reply));
        let request = Request::StrategyOpen {
            venue: venue.to_string(),
            network: network.map(str::to_string),
        };
        match self.exchange(&request)? {
            Response::StrategyOpened { session, heartbeat_ms } => {
                self.stream().set_read_timeout(None)?;
                self.stream().set_write_timeout(Some(write_timeout))?;
                let delivery_class = self.features().iter().any(|f| f == FEATURE_STREAM_CLASS);
                let funding = self.features().iter().any(|f| f == FEATURE_STREAM_FUNDING);
                let bar_fill = self.features().iter().any(|f| f == FEATURE_STREAM_BAR_FILL);
                Ok((
                    StrategyLaneOpenedInfo {
                        session,
                        heartbeat_ms,
                        delivery_class,
                        funding,
                        bar_fill,
                    },
                    self.conn.into_stream(),
                ))
            }
            Response::Error(text) => Err(io::Error::other(text)),
            // The refusal frame, decided by its id: the lane's cap is a `StreamOpenCapped`.
            Response::Refused(refusal) => Err(crate::refusals::open_refused(refusal)),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("datahub: expected StrategyOpened, got {}", response_kind(&other)),
            )),
        }
    }
}
