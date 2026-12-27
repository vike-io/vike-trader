//! `AssembledFeed` — the ONE `VenueFeed` implementation: a venue label, a resolver, a client.
//! Every venue-specific decision is made by whoever CONSTRUCTS it (the data daemon's recording
//! table, `crates/vike-datahub/src/recording.rs`'s `build_recording_feed`), never here.
use std::collections::BTreeSet;

use vike_data::{DataClient, live::SymbolResolver};
use vike_model::StreamLabel;

use crate::runtime::VenueFeed;

pub struct AssembledFeed {
    venue: String,
    /// The venue's book pump already emits derived L1 quotes (polymarket's `FeedLane::Book`, per
    /// `crates/bridges/polymarket/src/feed/mod.rs`'s module doc), so subscribing `Quotes` beside
    /// `Book` would open a second socket and write every quote row twice.
    book_carries_quotes: bool,
    resolver: Box<dyn SymbolResolver>,
    client: Box<dyn DataClient + Send>,
    /// The streams this feed asks for, when its constructor chose them (see [`Self::streams`]); `None` asks for every
    /// requested stream.
    chosen: Option<Vec<StreamLabel>>,
}

impl AssembledFeed {
    pub fn new(
        venue: impl Into<String>,
        book_carries_quotes: bool,
        resolver: Box<dyn SymbolResolver>,
        client: Box<dyn DataClient + Send>,
    ) -> Self {
        Self { venue: venue.into(), book_carries_quotes, resolver, client, chosen: None }
    }

    /// This feed subscribes only the streams in `chosen`, whatever the runtime requests; `None` keeps the whole
    /// request.
    ///
    /// A profile subscription's `streams` (decision 0334), and `[Quotes]` for a followed venue's feed, which
    /// declares quotes alone: the recorder probes every requested stream of every key it holds and learns an
    /// `Unsupported` once per stream, and a broker that checks a stream ceiling BEFORE the bridge's capability
    /// refusal answers those probes with the ceiling's refusal instead once it is full, so the recorder would retry
    /// and log three refusals per held key on every tick, for ever.
    #[must_use]
    pub fn streams(mut self, chosen: Option<Vec<StreamLabel>>) -> Self {
        self.chosen = chosen;
        self
    }
}

impl VenueFeed for AssembledFeed {
    fn venue(&self) -> &str {
        &self.venue
    }
    fn family(&self) -> Option<&str> {
        self.resolver.group()
    }
    fn desired(&mut self, now_ms: i64) -> Result<BTreeSet<String>, String> {
        self.resolver.desired(now_ms)
    }
    fn client(&mut self) -> &mut dyn DataClient {
        self.client.as_mut()
    }
    /// The requested streams the feed chose, then: drop `Quotes` whenever `Book` is also asked for AND this venue's
    /// book carries quotes; keep it otherwise — without `Book`, the quote-only pump is exactly what was asked for.
    fn narrow(&self, requested: &[StreamLabel]) -> Vec<StreamLabel> {
        let asked: Vec<StreamLabel> = requested
            .iter()
            .copied()
            .filter(|s| self.chosen.as_ref().is_none_or(|chosen| chosen.contains(s)))
            .collect();
        if !self.book_carries_quotes {
            return asked;
        }
        let has_book = asked.contains(&StreamLabel::Book);
        asked.into_iter().filter(|s| !(has_book && *s == StreamLabel::Quotes)).collect()
    }
}

#[path = "assembled_tests.rs"]
#[cfg(test)]
mod assembled_tests;
