//! `DatahubClient`'s backfill verbs: backfill-on-demand (`backfill`), the running-backfill registry
//! (`list_backfills`, `cancel_backfill`) and the history-channels read (`history_channels`) — each
//! capability-checked and refused locally, sending nothing, when the server does not advertise it
//! (`docs/decisions/0112-an-additive-verb-is-negotiated-by-a-feature-string-never-by-a-version-bump.md`).
//! `use super::*` reaches the parent module's imports and shared helpers.

use super::*;

use vike_marketdata::interval::BarInterval;

impl DatahubClient {
    /// Backfill-on-demand: ask the SERVER to fetch `(venue, symbol, interval)` history — through
    /// whichever of [`Request::Backfill`]'s three lanes serves it: klines, Dukascopy's
    /// tick-resampled bars, or the funding-rate series — over the inclusive `[start_ms, end_ms]`
    /// epoch-ms range into ITS store, and return the [`BackfillDone`] outcome once the rows are
    /// written ("clients request, never fetch"). Synchronous per request over a BOUNDED range (see
    /// [`Request::Backfill`] for why there is no job/progress story).
    ///
    /// ⚠ Refused CLIENT-SIDE, sending nothing, unless the server advertised [`FEATURE_BACKFILL`],
    /// which only a `backfill-serve` build with collectors mounted does. Both a transport failure
    /// and a server-side [`Response::Error`] surface through the ONE `Err(String)` channel.
    ///
    /// ⚠ An `interval` naming `BarInterval::Funding` is checked a SECOND time, against
    /// [`FEATURE_BACKFILL_FUNDING`]: a server predating the funding lane refuses that label as an
    /// unmeasurable bar step, which would read as a verdict on funding rather than on the server.
    pub fn backfill(
        &mut self,
        venue: &str,
        symbol: &str,
        interval: &str,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<BackfillDone, String> {
        if !self.features().iter().any(|f| f == FEATURE_BACKFILL) {
            return Err(format!(
                "datahub server does not advertise `{FEATURE_BACKFILL}` (advertised: {:?}) — \
                 nothing was sent. Backfill needs a server built with `--features backfill-serve` \
                 (or a newer server; this verb is capability-negotiated, not version-gated).",
                self.features()
            ));
        }
        if BarInterval::from_word(interval) == Some(BarInterval::Funding)
            && !self.features().iter().any(|f| f == FEATURE_BACKFILL_FUNDING)
        {
            return Err(format!(
                "datahub server does not advertise `{FEATURE_BACKFILL_FUNDING}` (advertised: \
                 {:?}) — nothing was sent. A funding-rate backfill (`VENUE:SYMBOL:funding`) needs \
                 a `backfill-serve` server from a release that carries the funding lane.",
                self.features()
            ));
        }
        // ...and the option-trades label against its own string, for the same reason.
        if interval == vike_data::source::OPTION_TRADES_INTERVAL
            && !self.features().iter().any(|f| f == FEATURE_BACKFILL_OPTION_TRADES)
        {
            return Err(format!(
                "datahub server does not advertise `{FEATURE_BACKFILL_OPTION_TRADES}` (advertised: \
                 {:?}) — nothing was sent. An option-trades backfill (`VENUE:CURRENCY:option-trades`) \
                 needs a `backfill-serve` server from a release that carries the option-trades lane.",
                self.features()
            ));
        }
        // ...and the market-rules label against its own string, for the same reason.
        if interval == vike_data::source::RULES_INTERVAL
            && !self.features().iter().any(|f| f == FEATURE_BACKFILL_MARKET_RULES)
        {
            return Err(format!(
                "datahub server does not advertise `{FEATURE_BACKFILL_MARKET_RULES}` (advertised: \
                 {:?}) — nothing was sent. A market-rules backfill (`polymarket:archive:rules`, or one \
                 series: `polymarket:btc-updown-5m:rules`) needs a \
                 `backfill-serve` server from a release that carries the market-rules lane.",
                self.features()
            ));
        }
        self.backfill_request(Request::Backfill {
            venue: venue.to_string(),
            symbol: symbol.to_string(),
            interval: interval.to_string(),
            start: start_ms,
            end: end_ms,
            market: None,
        })
    }

    /// [`Self::backfill`] of a DATA VENDOR's history (`vendor`: `tardis`, `databento`, `yahoo`), of the `market` it
    /// fetches in the vendor's own word (tardis' exchange id, databento's dataset, a MIC for yahoo, which reads its
    /// own when none is named): the rows are stored under the vendor and that market (`market=`). The datahub reads
    /// `market` through the vendor's closed table and answers the vendor's own refusals.
    ///
    /// ⚠ Refused CLIENT-SIDE, sending nothing, unless the server advertised [`FEATURE_BACKFILL_VENDORS`]
    /// ([`crate::refusals::RefusalDatahub::BackfillVendorsUnserved`]).
    pub fn backfill_vendor(
        &mut self,
        (vendor, market): (&str, Option<&str>),
        symbol: &str,
        interval: &str,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<BackfillDone, String> {
        if !self.features().iter().any(|f| f == FEATURE_BACKFILL_VENDORS) {
            let refusal = crate::refusals::RefusalDatahub::BackfillVendorsUnserved {
                vendor: vendor.to_string(),
                advertised: format!("{:?}", self.features()),
            };
            return Err(refusal.rendered());
        }
        self.backfill_request(Request::Backfill {
            venue: vendor.to_string(),
            symbol: symbol.to_string(),
            interval: interval.to_string(),
            start: start_ms,
            end: end_ms,
            market: market.map(str::to_string),
        })
    }

    /// **Import a venue account's trade-history export** (`export`, the file's text, Binance's `myTrades` JSON for
    /// `binance`) into the datahub's `kind=exec_fill` series of `(venue, symbol)` ([`Request::ImportExecFills`]): the
    /// datahub parses it and appends its fills once, under the fill window's key. Answered with the rows written and
    /// the window's first and last `ts` ([`BackfillDone`]).
    ///
    /// ⚠ Refused CLIENT-SIDE, sending nothing, unless the server advertised [`FEATURE_IMPORT_EXEC_FILLS`], and for an
    /// export over [`crate::upload::UPLOAD_CHUNK_BYTES`] (one frame's worth at JSON's worst escape).
    pub fn import_exec_fills(
        &mut self,
        venue: &str,
        symbol: &str,
        export: &str,
    ) -> Result<BackfillDone, String> {
        if !self.features().iter().any(|f| f == FEATURE_IMPORT_EXEC_FILLS) {
            let advertised = format!("{:?}", self.features());
            return Err(
                crate::refusals::RefusalDatahub::ImportExecFillsUnserved { advertised }.rendered()
            );
        }
        let cap = crate::upload::UPLOAD_CHUNK_BYTES;
        if export.len() > cap {
            let refusal = crate::refusals::RefusalDatahub::ImportExecFillsTooLarge {
                bytes: export.len(),
                cap,
            };
            return Err(refusal.rendered());
        }
        self.backfill_request(Request::ImportExecFills {
            venue: venue.to_string(),
            symbol: symbol.to_string(),
            export: export.to_string(),
        })
    }

    /// One `Backfill` exchanged, its answer read.
    fn backfill_request(&mut self, request: Request) -> Result<BackfillDone, String> {
        match self.exchange_shown(&request)? {
            Response::BackfillDone(done) => Ok(done),
            Response::Error(msg) => Err(msg),
            other => Err(format!(
                "protocol desync: expected BackfillDone, got {}",
                response_kind(&other)
            )),
        }
    }

    /// Whether this server advertised [`FEATURE_BACKFILL_CANCEL`] — the operator's door onto running
    /// backfills ([`Self::list_backfills`], [`Self::cancel_backfill`]).
    pub fn serves_backfill_cancel(&self) -> bool {
        self.features().iter().any(|f| f == FEATURE_BACKFILL_CANCEL)
    }

    /// The ONE local refusal both backfill-registry verbs give a server that does not advertise
    /// [`FEATURE_BACKFILL_CANCEL`].
    fn refuse_without_backfill_cancel(&self, verb: &str) -> Result<(), String> {
        if self.serves_backfill_cancel() {
            return Ok(());
        }
        Err(format!(
            "datahub server does not advertise `{FEATURE_BACKFILL_CANCEL}` (advertised: {:?}) — \
             nothing was sent, so no {verb} happened. Either the server predates the verbs that list \
             and stop a running backfill, or it mounts no collector table (a build without \
             `--features backfill-serve`) and so runs no backfill to list or stop. On a server that \
             predates them, a restart of the data daemon is the only stop for a running backfill.",
            self.features()
        ))
    }

    /// **List every `Backfill` this server is running** — [`Request::ListBackfills`], on every
    /// connection rather than this one, in the order the server began them. An empty list is the
    /// truthful "nothing is running".
    ///
    /// ⚠ Refused LOCALLY, sending nothing, unless the server advertised
    /// [`FEATURE_BACKFILL_CANCEL`]. A `VerbScope::Read` verb, so an Observe connection may send it
    /// (`docs/decisions/0101-cancelling-a-backfill-is-a-control-verb-served-wherever-backfill-is.md`).
    pub fn list_backfills(&mut self) -> Result<Vec<BackfillRunWire>, String> {
        self.refuse_without_backfill_cancel("listing")?;
        match self.exchange_shown(&Request::ListBackfills)? {
            Response::RunningBackfills(running) => Ok(running),
            Response::Error(msg) => Err(msg),
            other => Err(format!(
                "protocol desync: expected RunningBackfills, got {}",
                response_kind(&other)
            )),
        }
    }

    /// **Stop every running `Backfill` on `venue`/`symbol`/`interval`** at its next chunk boundary —
    /// [`Request::CancelBackfill`]. Returns at once, with which requests were flagged and which no
    /// cancel can stop ([`BackfillCancelDone`]); it does not wait for any of them to stop, so a later
    /// [`Self::list_backfills`] is how a caller watches them go.
    ///
    /// Nothing stored is touched: every chunk a request committed before its boundary stays, and
    /// repeating that request resumes after it. The cancelled request's OWN client is answered with
    /// a `Response::Error` naming the cancel.
    ///
    /// ⚠ Refused LOCALLY, sending nothing, unless the server advertised
    /// [`FEATURE_BACKFILL_CANCEL`]. A `VerbScope::Write` verb: an Observe connection to a KEYED
    /// server is refused by the server, and a key-less loopback server serves it as it serves
    /// `Backfill` (0101's verdict 1).
    pub fn cancel_backfill(
        &mut self,
        venue: &str,
        symbol: &str,
        interval: &str,
    ) -> Result<BackfillCancelDone, String> {
        self.refuse_without_backfill_cancel("cancel")?;
        let request = Request::CancelBackfill {
            venue: venue.to_string(),
            symbol: symbol.to_string(),
            interval: interval.to_string(),
        };
        match self.exchange_shown(&request)? {
            Response::BackfillsCancelled(done) => Ok(done),
            Response::Error(msg) => Err(msg),
            other => Err(format!(
                "protocol desync: expected BackfillsCancelled, got {}",
                response_kind(&other)
            )),
        }
    }

    /// Whether this server advertised [`FEATURE_HISTORY_CHANNELS`] — whether it is NEWER than the
    /// history-channels read. A build fact: a server that advertises it answers whatever it mounts.
    pub fn serves_history_channels(&self) -> bool {
        self.features().iter().any(|f| f == FEATURE_HISTORY_CHANNELS)
    }

    /// **Every roster venue's history channels as this server's build declares them, with the
    /// server's overlay** — [`Request::HistoryChannels`]. The request names nothing; see
    /// [`crate::history`] for what the reply is and is not.
    ///
    /// ⚠ Refused LOCALLY, sending nothing, unless the server advertised
    /// [`FEATURE_HISTORY_CHANNELS`]. A caller that gets that refusal has a server OLDER than the
    /// verb, and renders [`crate::history::compiled_report`] under
    /// [`crate::history::COMPILED_TABLE_CAPTION`] — this client's own table, the overlay marked not
    /// known — rather than an error. [`Self::serves_history_channels`] asks first, without a round
    /// trip. A `VerbScope::Read` verb, so an Observe connection may send it
    /// (`docs/decisions/0102-the-history-channels-read-is-an-observe-verb.md`).
    pub fn history_channels(&mut self) -> Result<HistoryChannelsReport, String> {
        if !self.serves_history_channels() {
            return Err(format!(
                "datahub server does not advertise `{FEATURE_HISTORY_CHANNELS}` (advertised: {:?}) \
                 — nothing was sent. The server predates the history-channels read; this client's \
                 own compiled table is the answer it can give, without the server's overlay.",
                self.features()
            ));
        }
        match self.exchange_shown(&Request::HistoryChannels)? {
            Response::HistoryChannels(report) => Ok(report),
            Response::Error(msg) => Err(msg),
            other => Err(format!(
                "protocol desync: expected HistoryChannels, got {}",
                response_kind(&other)
            )),
        }
    }
}
