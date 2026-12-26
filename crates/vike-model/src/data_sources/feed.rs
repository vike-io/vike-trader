//! [`Feed`]: what a series of TEXT is. Its module doc is `crates/vike-model/src/data_sources/mod.rs`'s.

vike_utility::word_enum! {
    /// A feed of TEXT, the `kind=text` and `kind=text_score` series key (the store's `venue=` word of
    /// those kinds): neither market data nor a venue (owner, 2026-11-28). Its word is the text kind a
    /// stored row's `kind` column carries, byte-identical to the text it replaces; serde, `Debug` and
    /// `Display` are that word. A new feed is a new row here, never a schema change: the row columns are
    /// the same for every feed.
    ///
    /// The SEC rows are one per EDGAR base form the SEC text history keeps; an `/A` amendment shares its
    /// form's feed.
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    pub enum Feed {
        /// A news item: an RSS headline and its description.
        News => "news",
        /// An economic-calendar event: a scheduled release and its numbers.
        EconomicCalendar => "economic_calendar",
        /// A prediction market's RULES: one Polymarket market as Gamma states it. Its columns: `source_id`
        /// the market's condition id (so every row of one market is one text), `subject` its outcome token
        /// ids in outcome order, space-separated (the symbols vike records and trades it under), `title` the
        /// question, `body` the rules (Gamma's `description`), `summary` the resolution source, `url` the
        /// market's page, `period` its scheduled end as Gamma spells it, `tags` its outcomes in order,
        /// `published_ms` its start, `actual` the final outcome once it has resolved (the winning outcome,
        /// or every outcome's payout when none pays whole), and `amends` the condition id again on a LATER
        /// row of a market already stored: its CHANGED rules (the recorder), or its outcome (the archive).
        /// Rows are written by the datahub alone, into two series that a study reads side by side, the
        /// recorder's and the archive's (`vike_data::text_log`'s two collector words).
        PolymarketRules => "polymarket_rules",
        /// An SEC annual report, Form 10-K.
        Sec10k => "sec_10k",
        /// An SEC quarterly report, Form 10-Q.
        Sec10q => "sec_10q",
        /// An SEC current report, Form 8-K.
        Sec8k => "sec_8k",
        /// An SEC annual report of a foreign private issuer, Form 20-F.
        Sec20f => "sec_20f",
        /// An SEC report of a foreign private issuer, Form 6-K.
        Sec6k => "sec_6k",
        /// An SEC registration statement, Form S-1.
        SecS1 => "sec_s1",
        /// An SEC registration statement of a foreign issuer, Form F-1.
        SecF1 => "sec_f1",
        /// An SEC proxy statement, Schedule 14A (`DEF 14A`).
        SecDef14a => "sec_def14a",
        /// An SEC beneficial-ownership report, Schedule 13D.
        Sec13d => "sec_13d",
        /// An SEC passive beneficial-ownership report, Schedule 13G.
        Sec13g => "sec_13g",
    }
}

crate::venues::word_serde!(Feed, "a feed's word", Feed::WORDS);
