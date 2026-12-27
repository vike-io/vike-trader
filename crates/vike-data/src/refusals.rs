//! The refusals this crate's doors answer a person with, declared once (`vike_errors::error_enum!`,
//! decision 0301): each variant carries its ONE text and its id, published in the release's
//! `refusals.json` (`crates/vike-backend/tests/refusal_catalog.rs`). Code and tests decide on the
//! variant, never on its words; an id stays when its text is reworded.

vike_errors::error_enum! {
    /// A word a data door cannot read: this module's doc.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalData with ids RefusalDataId {
        /// A text-kind word no `vike_model::Feed` spells, at a door that reads one
        /// (`crate::text_log::feed_of`): `known` is every feed's word.
        FeedUnknown { word: String, known: String }
            => "data.feed.unknown":
               "`{word}` is no text feed this build knows (one of {known}): a kind=text or kind=text_score \
                series is kept under its feed's word",
        /// A bar subscription whose interval word no `vike_marketdata::interval::BarInterval` names
        /// (`crate::bar_interval`): nothing was asked of the venue.
        IntervalUnknown { word: String }
            => "data.interval.unknown":
               "`{word}` names no bar interval: an interval is a count with no leading zero and one unit letter \
                (s, m, h, d, w or M, as in `1m`, `4h`, `1d`), a trade count (`60t`) or `funding`. Nothing was \
                subscribed",
        /// A write naming a market under a `venue=` word that is no provider of several markets (a venue's
        /// own data, whose market is the venue, or no provider at all): `providers` is every provider that
        /// is no venue.
        MarketOfNoProvider { venue: String, market: String, providers: String }
            => "data.market.no_provider":
               "`market={market}` is kept only under a data provider that is no venue (one of {providers}), and \
                `{venue}` is not one: a venue's own data is kept under the venue alone. Nothing was written",
        /// A read naming a market from a store that addresses none (`crate::HistoryStore::in_market`'s default).
        MarketNotServed { market: String }
            => "data.market.not_served":
               "this store reads no market's series, so `market={market}` is refused rather than answered from the \
                series that names no market, whose rows came from no recorded market",
        /// Words naming no series the store keeps (`crate::SeriesId::of_words` answered `None`): a `venue=` word
        /// that is no origin a `kind` series is kept under (`vike_model::SeriesOrigin::of_kind`), or an interval
        /// no `vike_marketdata::interval::BarInterval` spells. `series` is the words as the door was handed them;
        /// `known` is every origin's word.
        SeriesUnaddressable { series: String, kind: String, known: String }
            => "data.series.unaddressable":
               "{series} names no {kind} series the store keeps: its venue is no data provider or feed a series \
                is kept under (a text kind takes a feed, every other kind a provider: {known}), or its interval \
                is no stored spelling (a count with no leading zero, then a unit: 1m, 4h, 1d). Nothing was read \
                or written",
        /// A verb other than a bar or tick read, asked of a market's handle (`crate::HistoryStore::in_market`).
        MarketVerbNotRead { verb: &'static str } => "data.market.verb_not_read":
            "{verb} is not read through a market's handle, which reads that market's bars and ticks alone",
        /// A trade-count bar run (`"60t"`) asking a store that cannot count its trades
        /// (`crate::HistoryStore::trade_ordinal`'s default).
        TradeOrdinalNotServed => "data.trade_ordinal.not_served":
            "this store cannot count a series' stored trades, so a trade-count bar (`<n>t`) cannot be numbered \
             from it: read the run's history from a datahub",
        /// A trade-count run starting before its market's recorded trades became single fills (one tick is one single
        /// fill, decision 0315): `since` is that instant, `HistoryStoreDataFusion`'s `single_fills_since`.
        TradeCountAggregated { venue: String, symbol: String, since: String }
            => "data.trade_ordinal.aggregated":
               "trades of ({venue:?}, {symbol:?}) before {since} are aggregated; count bars start at {since}: start \
                the run at or after it",
        /// A study file's kept-row commission (`vike_user_research::StudyContext::kept_commission_schedule`) whose
        /// host's answer it cannot read: a host older than the verb answers nothing, and one newer than the file's SDK
        /// may send a schedule the SDK does not know. Crosses as a `crate::HistoryStoreError`; `error` is the decode's.
        KeptCommissionNotAnswered { venue: String, symbol: String, error: String }
            => "data.kept_commission.not_answered":
               "kept_commission_schedule of {venue} {symbol}: {error} (this study file cannot read its host's answer: \
                a host older than the verb sends none, and one newer than the file's SDK may send a schedule it does \
                not know)",
    }
}

impl RefusalData {
    /// [`RefusalData::SeriesUnaddressable`] of a `kind` series that `series` names, every origin's word
    /// (`vike_model::SeriesOrigin::WORDS`) its `known`.
    #[must_use]
    pub fn series_unaddressable(kind: vike_model::StoreKindId, series: String) -> RefusalData {
        let known = vike_model::SeriesOrigin::WORDS.join(", ");
        RefusalData::SeriesUnaddressable { series, kind: kind.to_string(), known }
    }
}
