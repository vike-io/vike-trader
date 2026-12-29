//! `DataClientSinkRouting` — the ONE sink every `Shared` venue client is built with. The strategy lane is called
//! FIRST (a lock-and-enqueue and nothing slower: the tradehub's prices are the latency-critical
//! consumer, and this sink calls its holders serially from one reader thread, so whatever sits ahead of
//! a holder delays it), then the recorder, which gets exactly the keys it holds, then market data, which gets
//! every verb (its `crate::market_data::sink::DataClientSinkMarketDataHub` looks each key up itself). Every verb is spelled out, never
//! inherited — the omission `DataClientSinkTee`'s comments record.
//!
//! # What each holder is admitted to
//!
//! * **market data** is called for every verb and decides by its own key table, called last, so a quote lane it
//!   holds delays no other holder's quote. Once the plane attached its per-lane counts (`market_data_lanes`: the
//!   sink is then the hub's), two verbs are the exceptions, both to spare a copy of a whole book: a book DELTA,
//!   which the hub's sink spells as a no-op (`crate::market_data::sink::DataClientSinkMarketDataHub::book_update`),
//!   and a depth snapshot while it holds no depth key at all.
//! * **the recorder** is admitted by `rec_keys`, a set of lane bits per key the broker
//!   publishes BEFORE the real subscribe. A key is the instrument's USER name, and the recorder is handed its
//!   STORE name (`vike_paths::store_path::store_name_of_user_name`, decision 0290: `XYZ:TSLAUSDC.P` is `XYZ-TSLAUSDC.P`), the
//!   name its series is filed under.
//! * **the strategy lane** is admitted by `strategy_keys`, the same shape plus the bar intervals it holds
//!   ([`DataClientBrokerStrategyKeys`]), published by the broker the same way. It is the only holder that is also handed a
//!   status or a delay word that is a BAR INTERVAL, and the kline lane's two per-symbol ticks
//!   (`mark_tick`, `bar_close_tick`) when it holds any bar lane of the symbol.
//!
//! **A tape hole ([`StreamWord::TapeHole`]) goes to the recorder and nowhere else.** The word exists so that a venue can
//! say its socket is down without telling a strategy, which is what `quotes` would do: past the strategy lane
//! that is the venue's own socket to the link dead-man, and a venue whose row arms it would cancel and HALT.
//!
//! # What the recorder is NOT handed: a stream labelled delayed or frozen (decision 0193 verdict 7)
//!
//! The recorder stores no delay label, so a stream whose LAST label is `Delayed` or `Frozen` would be
//! written as if it were real time (IBKR's demo stock quotes are delayed). The sink's `data_delay`
//! therefore records, per key and lane, that the recorder is to be withheld the lane's frames
//! until a `RealTime` label arrives. The strategy lane and market data are untouched: the label is information
//! for them, never a gate (`vike_model::StreamDelay`). The state lives in the recorder's own key entry
//! (`RecKey`), so the check is the lookup the recorder's admission already makes, and it is kept
//! whether or not the recorder holds the key yet: a label is sent when it is first known and when it
//! changes, never again for a holder that joins later.
//!
//! # Who is handed a book, and who a copy
//!
//! A depth snapshot and a book delta are owned, whole books. The LAST holder that may take one is handed the
//! value itself and each earlier one a copy, so a frame one holder takes is never copied. Whether a later
//! holder may take it is asked of what costs nothing ahead of the strategy lane (an attached recorder, market
//! data's counts), never of the recorder's key table, whose lock would then sit ahead of the lane.
//!
//! # Every key is typed, and every frame is the main network's
//!
//! The holders' key sets are flat maps keyed by [`FeedKey`] (the instrument and its network), hashed by the venue's
//! byte, the symbol's stored hash and the network's byte (`vike_marketdata::WordHash`): a frame is looked up with
//! no text read. A tick verb comes TYPED (`quote` and the other tick verbs: the stream receiver bound the key once)
//! and is handed on typed; a depth snapshot, a status or a delay is still named by text and is typed once at this
//! sink's door (`super::venues::feed_key_of`, the name's route cached per thread). A client on a network other than the
//! venue's main one is never `Shared` (`super::FeedBroker`'s `client_key`), so every frame here is the main
//! network's: the door drops any other, and the recorder and market data, which never hold a test network's key,
//! are handed nothing of one.
#[cfg(feature = "record")]
use std::collections::BTreeSet;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use vike_data::DataClientSink;
use vike_gatewayhub_client::credentialed_limits::first_price_comes_with_a_new_stream;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{
    Bar, FundingRate, L2Book, L2BookLevel, L2BookUpdate, Symbol, TickQuote, TickTrade, WordHash,
};
use vike_model::{
    DataLane, FeedKey, InstrumentKey, SeriesKey, StreamLabel, StreamWord, Venue, VenueNetwork,
};
use vike_model::{StreamDelay, StreamStatus, now_ms};

use vike_paths::store_path::store_name_of_user_name;

use super::venues::feed_key_of;
use super::{DataClientBrokerHolder, lane_bit};
use crate::market_data::sink::MarketDataLaneKeys;

/// One holder's share of an owned frame: a copy while a later holder may still take it, the frame itself
/// for the last (the module doc). `None` once the frame was handed on.
fn share<T: Clone>(frame: &mut Option<T>, later: bool) -> Option<T> {
    if later { frame.clone() } else { frame.take() }
}

/// The main network's feed of `instrument`: every frame this sink is handed (the module doc).
fn main_feed(instrument: InstrumentKey) -> FeedKey {
    FeedKey { instrument, network: VenueNetwork::Mainnet }
}

/// The TEXT door: a frame's names as its main-network feed (`feed_key_of`), or `None` for a name no venue is or
/// a feed of another network (the module doc).
fn door(venue: &str, symbol: &str) -> Option<FeedKey> {
    feed_key_of(venue, symbol).filter(|key| key.network == VenueNetwork::Mainnet)
}

/// What ONE strategy-lane view holds of one feed: its tick lanes (the broker's filter bits) and its bar intervals.
/// The shape the broker publishes for the lane as a whole and each strat SESSION keeps for itself (`crate::strat`),
/// so one set of admission rules answers both.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct DataClientBrokerStrategyKeys {
    lanes: u8,
    bars: Vec<BarInterval>,
}

impl DataClientBrokerStrategyKeys {
    /// Nothing is held: the key can be forgotten.
    pub(crate) fn is_empty(&self) -> bool {
        self.lanes == 0 && self.bars.is_empty()
    }

    /// Mark `lane` held (`on`) or released.
    pub(crate) fn set(&mut self, lane: &DataLane, on: bool) {
        match lane {
            DataLane::Tick(label) => {
                if on {
                    self.lanes |= lane_bit(*label);
                } else {
                    self.lanes &= !lane_bit(*label);
                }
            }
            DataLane::Bars(interval) => {
                let held = self.bars.iter().position(|b| b == interval);
                match (on, held) {
                    (true, None) => self.bars.push(*interval),
                    (false, Some(i)) => {
                        self.bars.swap_remove(i);
                    }
                    (true, Some(_)) | (false, None) => {}
                }
            }
        }
    }

    fn holds(&self, label: StreamLabel) -> bool {
        self.lanes & lane_bit(label) != 0
    }

    /// A quote is admitted under `Quotes` OR `Book`: a book pump may derive L1 (polymarket's
    /// `FeedLane::Book`), so a book subscription's quotes are its own. The recorder's rule, and the
    /// lane's.
    pub(crate) fn admits_quote(&self) -> bool {
        self.lanes & (lane_bit(StreamLabel::Quotes) | lane_bit(StreamLabel::Book)) != 0
    }

    pub(crate) fn admits_trade(&self) -> bool {
        self.holds(StreamLabel::Trades)
    }

    /// Both the folded book and the raw delta ride the `Book` lane.
    pub(crate) fn admits_book(&self) -> bool {
        self.holds(StreamLabel::Book)
    }

    pub(crate) fn admits_depth(&self) -> bool {
        self.holds(StreamLabel::Depth)
    }

    /// A bar verb of `interval`.
    pub(crate) fn admits_bars(&self, interval: BarInterval) -> bool {
        self.bars.contains(&interval)
    }

    /// The kline lane's per-symbol ticks (`mark_tick`, `bar_close_tick`) carry no interval: they
    /// belong to any holder of a bar lane of the symbol.
    pub(crate) fn admits_bar_tick(&self) -> bool {
        !self.bars.is_empty()
    }

    /// A status or delay for `stream`: a tick lane's label is admitted when the lane is held, a bar
    /// interval when it is held, and a reserved word (the pump's link, a tape hole, the strategy or trade link)
    /// is not the broker's.
    pub(crate) fn admits_stream_word(&self, stream: StreamWord) -> bool {
        match stream {
            StreamWord::Lane(label) => self.holds(label),
            StreamWord::Bars(interval) => self.bars.contains(&interval),
            StreamWord::TapeHole
            | StreamWord::TickLink
            | StreamWord::StrategyLink
            | StreamWord::TradeLink => false,
        }
    }
}

/// What the recorder is admitted to for one feed, as [`lane_bit`] sets.
#[derive(Debug)]
struct RecKey {
    /// The STORE name of the key's symbol (`store_name_of_user_name`), spelled once when the key is made
    /// and handed to the recorder with every row, instead of a new `String` per row.
    store: Symbol,
    /// Whether the key's venue is one whose first price comes with a new stream (`first_price_comes_with_a_new_stream`,
    /// a fixed table): read once, when the key is made, so a recorder-only quote reads no venue word.
    clocked: bool,
    /// The tick lanes the recorder HOLDS.
    held: u8,
    /// The tick lanes whose last delay label is not real time: the recorder is withheld their frames.
    withheld: u8,
    /// The wall-clock millisecond of the last QUOTE that reached the recorder while no strategy took it
    /// (`DataClientSinkRouting::quote`'s recorder-only branch, and nowhere else: the strategy's path writes
    /// nothing), or the instant the strategy lane let the key go to the recorder alone; `0` for a key that has not
    /// had one. A strategy that joins a key only the recorder holds asks whether it has gone quiet
    /// ([`DataClientSinkRouting::rec_quote_quiet`], decision 0193).
    last_quote_ms: AtomicI64,
}

impl RecKey {
    /// The entry of `key` (its symbol the user name): nothing held, nothing withheld, no quote yet.
    fn new(key: FeedKey) -> RecKey {
        RecKey {
            store: Symbol::new(&store_name_of_user_name(key.instrument.symbol.as_str())),
            clocked: first_price_comes_with_a_new_stream(key.instrument.venue.word()),
            held: 0,
            withheld: 0,
            last_quote_ms: AtomicI64::new(0),
        }
    }

    /// The lanes of `mask` the recorder holds and is not withheld.
    fn admits(&self, mask: u8) -> bool {
        (self.held & !self.withheld & mask) != 0
    }
}

/// What builds the strategy lane's sink for a client on a non-main network (`DataClientSinkRouting::sink_of`). A named
/// type because the inline form trips `clippy::type_complexity`.
pub(crate) type StrategySinkOnNetwork =
    dyn Fn(VenueNetwork) -> Arc<dyn DataClientSink> + Send + Sync;

#[derive(Default)]
pub(crate) struct DataClientSinkRouting {
    market_data: OnceLock<Arc<dyn DataClientSink>>,
    /// The market-data plane's per-lane key counts, when it attached them: a depth snapshot goes to market data
    /// only while it holds some depth key. Unattached, market data is handed every snapshot, as its sink decides.
    market_data_lanes: OnceLock<Arc<MarketDataLaneKeys>>,
    rec: OnceLock<Arc<dyn DataClientSink>>,
    strat: OnceLock<Arc<dyn DataClientSink>>,
    /// The strategy lane's sink for a client on a NON-main network ([`Self::sink_of`]): a bar is named by a
    /// `SeriesKey`, which carries no network, so such a client is handed a view of the lane that knows its own
    /// (`crate::strat::sink`'s `DataClientSinkStrategyLaneOn`). Unattached, no such client is built.
    strat_on: OnceLock<Box<StrategySinkOnNetwork>>,
    /// What the recorder holds and is withheld, per feed (the module doc's "Every key is typed").
    rec_keys: RwLock<HashMap<FeedKey, RecKey, BuildHasherDefault<WordHash>>>,
    /// What the strategy lane holds, per feed.
    strategy_keys:
        RwLock<HashMap<FeedKey, DataClientBrokerStrategyKeys, BuildHasherDefault<WordHash>>>,
    /// The keys a `config.datahub_live_resident` row names: market data's hold of one is the operator's own
    /// (`FeedBroker::pin_market_data_key`, rule nine). Written at the plane's start, read per attach or release.
    market_data_pins: RwLock<HashSet<(String, String, StreamLabel)>>,
    /// The last delay label of each key, for a window that attaches after it was said: a label is sent
    /// when it is first known and when it changes, never again for a holder that joins later. Touched
    /// by `data_delay` and by an attach, never by a quote.
    market_data_delays: Mutex<HashMap<(String, String, StreamLabel), StreamDelay>>,
}

impl DataClientSinkRouting {
    pub(crate) fn attach(&self, holder: DataClientBrokerHolder, sink: Arc<dyn DataClientSink>) {
        let slot = match holder {
            DataClientBrokerHolder::MarketData => &self.market_data,
            DataClientBrokerHolder::Rec => &self.rec,
            DataClientBrokerHolder::Strategy => &self.strat,
        };
        let _ = slot.set(sink);
    }

    /// Attach the market-data plane's per-lane key counts. Once; a second call is ignored.
    #[cfg(any(feature = "datafusion-serve", test))]
    pub(crate) fn attach_market_data_lanes(&self, lanes: Arc<MarketDataLaneKeys>) {
        let _ = self.market_data_lanes.set(lanes);
    }

    /// Market data's sink, when it may take a frame of `lane`: attached, and holding a key of the lane (or not
    /// saying how many it holds).
    fn market_data_on(&self, lane: StreamLabel) -> Option<&Arc<dyn DataClientSink>> {
        let market_data = self.market_data.get()?;
        let held = self.market_data_lanes.get().is_none_or(|lanes| lanes.count(lane) > 0);
        held.then_some(market_data)
    }

    /// Market data's sink for a book DELTA: none once the plane attached its counts, because that sink is the hub's,
    /// which spells a delta as a no-op; any other market-data sink is handed every delta.
    fn market_data_for_deltas(&self) -> Option<&Arc<dyn DataClientSink>> {
        self.market_data.get().filter(|_| self.market_data_lanes.get().is_none())
    }

    /// Attach the strategy lane's sink for a client on a non-main network (`strat_on`). Once; a second call is
    /// ignored.
    pub(crate) fn attach_strategy_on(&self, on: Box<StrategySinkOnNetwork>) {
        let _ = self.strat_on.set(on);
    }

    /// The sink `holder`'s own client on `network` delivers into. A strategy client on a non-main network is
    /// handed the lane's view of that network (`strat_on`), never the lane itself: the lane's typed frames are
    /// the main network's, so a test network's bars would reach the main network's sessions.
    pub(crate) fn sink_of(
        &self,
        holder: DataClientBrokerHolder,
        network: VenueNetwork,
    ) -> Option<Arc<dyn DataClientSink>> {
        match holder {
            DataClientBrokerHolder::MarketData => self.market_data.get().cloned(),
            DataClientBrokerHolder::Rec => self.rec.get().cloned(),
            DataClientBrokerHolder::Strategy if network != VenueNetwork::Mainnet => {
                self.strat_on.get().map(|on| on(network))
            }
            DataClientBrokerHolder::Strategy => self.strat.get().cloned(),
        }
    }

    /// Whether an operator-owned holder holds this key right now (rule nine): the strategy lane, the
    /// recorder or a resident row. Reads the key sets alone and never the broker's venue lock, which a
    /// credentialed subscribe holds for seconds, so a `MarketDataSubscribe` reply waits on no venue.
    ///
    /// Asked for a window's subscription BEFORE it is admitted, so the key is matched by its words and nothing is
    /// interned (an interned text is never freed): the venue's byte first, the symbol's text only on a match.
    pub(crate) fn operator_holds(&self, venue: &str, symbol: &str, label: StreamLabel) -> bool {
        if self.market_data_pinned(venue, symbol, label) {
            return true;
        }
        let Some(venue) = Venue::from_word(venue) else { return false };
        let names = |key: &FeedKey| {
            key.network == VenueNetwork::Mainnet
                && key.instrument.venue == venue
                && key.instrument.symbol.as_str() == symbol
        };
        self.strategy_keys
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(key, held)| names(key) && held.holds(label))
            || self
                .rec_keys
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .any(|(key, rec)| names(key) && rec.held & lane_bit(label) != 0)
    }

    pub(crate) fn pin_market_data(&self, venue: &str, symbol: &str, label: StreamLabel) {
        self.market_data_pins.write().unwrap_or_else(PoisonError::into_inner).insert((
            venue.to_string(),
            symbol.to_string(),
            label,
        ));
    }

    pub(crate) fn market_data_pinned(&self, venue: &str, symbol: &str, label: StreamLabel) -> bool {
        self.market_data_pins.read().unwrap_or_else(PoisonError::into_inner).contains(&(
            venue.to_string(),
            symbol.to_string(),
            label,
        ))
    }

    /// Tell market data the status of a key whose stream the broker itself opened or closed under it.
    pub(crate) fn market_data_status(
        &self,
        venue: &str,
        symbol: &str,
        stream: StreamWord,
        status: StreamStatus,
    ) {
        if let Some(market_data) = self.market_data.get() {
            market_data.stream_status(venue, symbol, stream, status);
        }
    }

    /// Tell market data the delay label this key's stream last said, if it said one: market data has just joined.
    pub(crate) fn restate_delay_to_market_data(
        &self,
        venue: &str,
        symbol: &str,
        label: StreamLabel,
    ) {
        let delay = self
            .market_data_delays
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(venue.to_string(), symbol.to_string(), label))
            .copied();
        if let (Some(delay), Some(market_data)) = (delay, self.market_data.get()) {
            market_data.data_delay(venue, symbol, StreamWord::Lane(label), delay);
        }
    }

    pub(crate) fn set_rec(&self, key: FeedKey, lane: StreamLabel, on: bool) {
        let mut keys = self.rec_keys.write().unwrap_or_else(PoisonError::into_inner);
        let rec = keys.entry(key).or_insert_with(|| RecKey::new(key));
        if on {
            rec.held |= lane_bit(lane);
        } else {
            rec.held &= !lane_bit(lane);
        }
    }

    /// Record that `lane` of `key` is (`withheld`) or is no longer labelled delayed or frozen, whether or not the
    /// recorder holds the key.
    fn set_rec_withheld(&self, key: FeedKey, lane: StreamLabel, withheld: bool) {
        // Read first: a label that changes nothing (the usual one, a real-time label for a lane never
        // withheld) must not take the write lock the hot path's `rec` lookups wait on.
        let was = self
            .rec_keys
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .is_some_and(|k| k.withheld & lane_bit(lane) != 0);
        if withheld == was {
            return;
        }
        let mut keys = self.rec_keys.write().unwrap_or_else(PoisonError::into_inner);
        let rec = keys.entry(key).or_insert_with(|| RecKey::new(key));
        if withheld {
            rec.withheld |= lane_bit(lane);
        } else {
            rec.withheld &= !lane_bit(lane);
        }
    }

    /// Whether the recorder holds `key`'s lane `label` and is not withheld it: whether its rows reach the recorder
    /// now. The strategy lane's trade-count bars ask it of the trades lane (`crate::strat::count_bars`).
    #[cfg(feature = "record")]
    pub(crate) fn rec_records(&self, key: FeedKey, label: StreamLabel) -> bool {
        let keys = self.rec_keys.read().unwrap_or_else(PoisonError::into_inner);
        keys.get(&key).is_some_and(|k| k.admits(lane_bit(label)))
    }

    /// The symbols the strategy lane holds `venue` (its main network) in tick lane `label` for: the key set its
    /// frames are admitted by, read for the recorder's "held by strategies" resolver.
    #[cfg(feature = "record")]
    pub(crate) fn strategy_symbols(&self, venue: &str, label: StreamLabel) -> BTreeSet<String> {
        let Some(venue) = Venue::from_word(venue) else { return BTreeSet::new() };
        let keys = self.strategy_keys.read().unwrap_or_else(PoisonError::into_inner);
        keys.iter()
            .filter(|(key, held)| {
                key.network == VenueNetwork::Mainnet
                    && key.instrument.venue == venue
                    && held.holds(label)
            })
            .map(|(key, _)| key.instrument.symbol.as_str().to_string())
            .collect()
    }

    pub(crate) fn set_strategy(&self, key: FeedKey, lane: &DataLane, on: bool) {
        let mut keys = self.strategy_keys.write().unwrap_or_else(PoisonError::into_inner);
        keys.entry(key).or_default().set(lane, on);
    }

    /// The recorder's sink, and the key under the store name it files the key's rows by, when it holds any lane in
    /// `mask` for `key` and is not withheld it.
    fn rec(&self, key: FeedKey, mask: u8) -> Option<(&Arc<dyn DataClientSink>, InstrumentKey)> {
        let rec = self.rec.get()?;
        let keys = self.rec_keys.read().unwrap_or_else(PoisonError::into_inner);
        let held = keys.get(&key)?;
        let stored = InstrumentKey { venue: key.instrument.venue, symbol: held.store };
        held.admits(mask).then_some((rec, stored))
    }

    /// [`Self::rec`] for a QUOTE, which also writes the key's quote clock when no strategy took the quote
    /// (`strategy_took_it` false) and the venue is one whose first price comes with a new stream: one relaxed
    /// store, on the recorder-only branch alone, so the strategy lane's path pays nothing for the question a
    /// joining strategy asks ([`Self::rec_quote_quiet`]) and no other venue pays the clock read.
    fn rec_quote(
        &self,
        key: FeedKey,
        mask: u8,
        strategy_took_it: bool,
    ) -> Option<(&Arc<dyn DataClientSink>, InstrumentKey)> {
        let rec = self.rec.get()?;
        let keys = self.rec_keys.read().unwrap_or_else(PoisonError::into_inner);
        let held = keys.get(&key)?;
        if !held.admits(mask) {
            return None;
        }
        // Only a venue whose first price comes with a new stream is ever asked the question the clock answers.
        if !strategy_took_it && held.clocked {
            held.last_quote_ms.store(now_ms(), Ordering::Relaxed);
        }
        Some((rec, InstrumentKey { venue: key.instrument.venue, symbol: held.store }))
    }

    /// Write the quote clock of the recorder's hold of `key` to `at_ms`: the strategy lane has just let the key go
    /// to the recorder alone, and the key was live up to this instant. A key the recorder does not hold has no clock
    /// to write.
    pub(crate) fn stamp_rec_quote(&self, key: FeedKey, at_ms: i64) {
        let keys = self.rec_keys.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = keys.get(&key) {
            held.last_quote_ms.store(at_ms, Ordering::Relaxed);
        }
    }

    /// Whether the recorder's hold of `key` has had NO quote for more than `quiet_ms` as of `now`: no strategy took
    /// the last one (or the key was handed to the recorder) longer ago than that. A key that has never had one, or
    /// that the recorder does not hold, is quiet.
    pub(crate) fn rec_quote_quiet(&self, key: FeedKey, now: i64, quiet_ms: i64) -> bool {
        let keys = self.rec_keys.read().unwrap_or_else(PoisonError::into_inner);
        keys.get(&key).is_none_or(|held| {
            now.saturating_sub(held.last_quote_ms.load(Ordering::Relaxed)) > quiet_ms
        })
    }

    /// The strategy lane's sink when `admits` says its view of `key` takes the frame.
    fn strat(
        &self,
        key: FeedKey,
        admits: impl FnOnce(&DataClientBrokerStrategyKeys) -> bool,
    ) -> Option<&Arc<dyn DataClientSink>> {
        let strat = self.strat.get()?;
        let keys = self.strategy_keys.read().unwrap_or_else(PoisonError::into_inner);
        keys.get(&key).filter(|held| admits(held)).map(|_| strat)
    }
}

impl DataClientSink for DataClientSinkRouting {
    // ---- market data, and the strategy lane when it holds a bar lane of the key: no plane RECORDS bars or
    // marks through the broker. A bar verb comes TYPED, so it is the main network's ----
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        if let Some(strat) = self.strat(main_feed(key.instrument), |k| k.admits_bars(key.interval))
        {
            strat.seed_bars(key, bars.clone());
        }
        if let Some(market_data) = self.market_data.get() {
            market_data.seed_bars(key, bars);
        }
    }
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        if let Some(strat) = self.strat(main_feed(key.instrument), |k| k.admits_bars(key.interval))
        {
            strat.close_bar(key, bar.clone());
        }
        if let Some(market_data) = self.market_data.get() {
            market_data.close_bar(key, bar);
        }
    }
    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        if let Some(strat) = self.strat(main_feed(key.instrument), |k| k.admits_bars(key.interval))
        {
            strat.fill_bars(key, bars.clone());
        }
        if let Some(market_data) = self.market_data.get() {
            market_data.fill_bars(key, bars);
        }
    }
    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        if let Some(strat) = self.strat(main_feed(key.instrument), |k| k.admits_bars(key.interval))
        {
            strat.forming_bar(key, bar.clone());
        }
        if let Some(market_data) = self.market_data.get() {
            market_data.forming_bar(key, bar);
        }
    }
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        let feed = main_feed(key);
        if let Some(strat) = self.strat(feed, DataClientBrokerStrategyKeys::admits_bar_tick) {
            strat.mark_tick(key, px, ts);
        }
        if let Some(market_data) = self.market_data.get() {
            market_data.mark_tick(key, px, ts);
        }
    }
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        let feed = main_feed(key);
        if let Some(strat) = self.strat(feed, DataClientBrokerStrategyKeys::admits_bar_tick) {
            strat.bar_close_tick(key, px, ts);
        }
        if let Some(market_data) = self.market_data.get() {
            market_data.bar_close_tick(key, px, ts);
        }
    }
    /// The venue's funding rate rides its mark lane, so it goes to the strategy lane where the mark does
    /// (a paper engine books funding from it). Neither market data nor the recorder takes it: the market-data
    /// plane shows no funding rate and the `interval=funding` series is filled from the venue's REST lane.
    fn funding(&self, key: InstrumentKey, funding: FundingRate) {
        if let Some(strat) =
            self.strat(main_feed(key), DataClientBrokerStrategyKeys::admits_bar_tick)
        {
            strat.funding(key, funding);
        }
    }
    // ---- the holders of a tick lane ----
    /// Admitted to the recorder and the strategy lane under `Quotes` OR `Book`: a book pump may derive
    /// L1 (polymarket's `FeedLane::Book`), so a quote can ride a book subscription. market data is called for
    /// every quote and drops the ones it holds no key for. What admits each holder is its own key set,
    /// never another holder's silence.
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        let feed = main_feed(key);
        let strat = self.strat(feed, DataClientBrokerStrategyKeys::admits_quote);
        if let Some(strat) = strat {
            strat.quote(key, quote.clone());
        }
        // The recorder-only branch also writes the key's quote clock (`RecKey::last_quote_ms`); a quote a
        // strategy took writes nothing.
        if let Some((rec, stored)) = self.rec_quote(
            feed,
            lane_bit(StreamLabel::Quotes) | lane_bit(StreamLabel::Book),
            strat.is_some(),
        ) {
            rec.quote(stored, quote.clone());
        }
        if let Some(market_data) = self.market_data.get() {
            market_data.quote(key, quote);
        }
    }
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        let feed = main_feed(key);
        if let Some(strat) = self.strat(feed, DataClientBrokerStrategyKeys::admits_trade) {
            strat.trade(key, trade.clone());
        }
        if let Some((rec, stored)) = self.rec(feed, lane_bit(StreamLabel::Trades)) {
            rec.trade(stored, trade.clone());
        }
        if let Some(market_data) = self.market_data.get() {
            market_data.trade(key, trade);
        }
    }
    fn book(&self, key: InstrumentKey, book: Arc<L2Book>) {
        let feed = main_feed(key);
        if let Some(strat) = self.strat(feed, DataClientBrokerStrategyKeys::admits_book) {
            strat.book(key, Arc::clone(&book));
        }
        if let Some((rec, stored)) = self.rec(feed, lane_bit(StreamLabel::Book)) {
            rec.book(stored, Arc::clone(&book));
        }
        if let Some(market_data) = self.market_data.get() {
            market_data.book(key, book);
        }
    }
    /// The strategy lane, the recorder, and market data unless its sink is the hub's (`market_data_for_deltas`); the
    /// last holder that may take the delta is handed it, uncopied (the module doc).
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        let feed = main_feed(key);
        let market_data = self.market_data_for_deltas();
        let mut update = Some(update);
        if let Some(strat) = self.strat(feed, DataClientBrokerStrategyKeys::admits_book)
            && let Some(update) =
                share(&mut update, self.rec.get().is_some() || market_data.is_some())
        {
            strat.book_update(key, update);
        }
        if let Some((rec, stored)) = self.rec(feed, lane_bit(StreamLabel::Book))
            && let Some(update) = share(&mut update, market_data.is_some())
        {
            rec.book_update(stored, update);
        }
        if let Some(market_data) = market_data
            && let Some(update) = update
        {
            market_data.book_update(key, update);
        }
    }
    fn l2_snapshot(
        &self,
        venue: &str,
        symbol: &str,
        tick_size: f64,
        bids: Vec<L2BookLevel>,
        asks: Vec<L2BookLevel>,
        ts: i64,
    ) {
        let Some(key) = door(venue, symbol) else { return };
        // The last holder that may take the levels is handed them, uncopied (the module doc).
        let market_data = self.market_data_on(StreamLabel::Depth);
        let mut levels = Some((bids, asks));
        if let Some(strat) = self.strat(key, DataClientBrokerStrategyKeys::admits_depth)
            && let Some((bids, asks)) =
                share(&mut levels, self.rec.get().is_some() || market_data.is_some())
        {
            strat.l2_snapshot(venue, symbol, tick_size, bids, asks, ts);
        }
        if let Some((rec, stored)) = self.rec(key, lane_bit(StreamLabel::Depth))
            && let Some((bids, asks)) = share(&mut levels, market_data.is_some())
        {
            rec.l2_snapshot(venue, stored.symbol.as_str(), tick_size, bids, asks, ts);
        }
        if let Some(market_data) = market_data
            && let Some((bids, asks)) = levels
        {
            market_data.l2_snapshot(venue, symbol, tick_size, bids, asks, ts);
        }
    }
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        let Some(key) = door(venue, symbol) else { return };
        // The recorder's alone, whichever lanes the others hold: a strategy told this has a dead link to judge.
        if stream == StreamWord::TapeHole {
            let quote_lanes = lane_bit(StreamLabel::Quotes) | lane_bit(StreamLabel::Book);
            if let Some((rec, stored)) = self.rec(key, quote_lanes) {
                rec.stream_status(venue, stored.symbol.as_str(), stream, status);
            }
            return;
        }
        if let Some(strat) = self.strat(key, |k| k.admits_stream_word(stream)) {
            strat.stream_status(venue, symbol, stream, status);
        }
        if let StreamWord::Lane(lane) = stream
            && let Some((rec, stored)) = self.rec(key, lane_bit(lane))
        {
            rec.stream_status(venue, stored.symbol.as_str(), stream, status);
        }
        if let Some(market_data) = self.market_data.get() {
            market_data.stream_status(venue, symbol, stream, status);
        }
    }
    // ---- market data and the strategy lane: the recorder stores no delay label, so it is WITHHELD a stream
    // that is not real time instead (the module doc) ----
    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        let Some(key) = door(venue, symbol) else { return };
        if let Some(strat) = self.strat(key, |k| k.admits_stream_word(stream)) {
            strat.data_delay(venue, symbol, stream, delay);
        }
        if let StreamWord::Lane(lane) = stream {
            self.set_rec_withheld(key, lane, !delay.is_real_time());
            self.market_data_delays
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert((venue.to_string(), symbol.to_string(), lane), delay);
        }
        if let Some(market_data) = self.market_data.get() {
            market_data.data_delay(venue, symbol, stream, delay);
        }
    }
}

#[cfg(test)]
mod tests {
    use vike_data::RecordingSink;
    use vike_model::SeriesOrigin;
    use vike_model::Venue;

    use super::*;

    fn quote() -> TickQuote {
        vike_marketdata::test_support::quote(1, 1.0, 2.0)
    }

    /// The main network's feed of `venue`'s `symbol`: the key the broker publishes a hold under.
    fn feed(venue: &str, symbol: &str) -> FeedKey {
        main_feed(InstrumentKey::new(Venue::from_word(venue).expect("a venue word"), symbol))
    }

    fn rec_holds_eurusd() -> DataClientSinkRouting {
        let routing = DataClientSinkRouting::default();
        routing.attach(DataClientBrokerHolder::Rec, Arc::new(RecordingSink::default()));
        routing.attach(DataClientBrokerHolder::Strategy, Arc::new(RecordingSink::default()));
        routing.set_rec(feed("oanda", "EURUSD"), StreamLabel::Quotes, true);
        routing
    }

    /// The quiet window is judged from the key's quote clock: a key that never had a quote is quiet, one that
    /// had one is quiet only once MORE than the window has passed, and a key the recorder does not hold has no
    /// clock to write and is quiet.
    #[test]
    fn a_recorder_held_key_is_quiet_before_its_first_quote_and_after_the_window() {
        let routing = rec_holds_eurusd();
        assert!(routing.rec_quote_quiet(feed("oanda", "EURUSD"), 10_000, 3_000), "no quote yet");
        routing.stamp_rec_quote(feed("oanda", "EURUSD"), 10_000);
        assert!(!routing.rec_quote_quiet(feed("oanda", "EURUSD"), 10_000, 3_000));
        assert!(
            !routing.rec_quote_quiet(feed("oanda", "EURUSD"), 13_000, 3_000),
            "exactly the window"
        );
        assert!(routing.rec_quote_quiet(feed("oanda", "EURUSD"), 13_001, 3_000), "past it");

        routing.stamp_rec_quote(feed("oanda", "GBPUSD"), 10_000);
        assert!(
            routing.rec_quote_quiet(feed("oanda", "GBPUSD"), 10_000, 3_000),
            "not held: no clock"
        );
    }

    /// **The recorder files a held key under its STORE name** (decision 0290): a builder-dex `XYZ:TSLAUSDC.P` is
    /// written `XYZ-TSLAUSDC.P` (a `:` is no store path's), its tape hole too, while the strategy lane keeps the
    /// user name it subscribed; a spot `HYPEUSDC` is its own store name.
    #[test]
    fn the_recorder_writes_a_held_key_under_its_store_name() {
        let (rec, strat) = (Arc::new(RecordingSink::default()), Arc::new(RecordingSink::default()));
        let routing = DataClientSinkRouting::default();
        routing.attach(DataClientBrokerHolder::Rec, rec.clone());
        routing.attach(DataClientBrokerHolder::Strategy, strat.clone());
        for user in ["XYZ:TSLAUSDC.P", "HYPEUSDC"] {
            let quotes = DataLane::Tick(StreamLabel::Quotes);
            routing.set_strategy(feed("hyperliquid", user), &quotes, true);
            routing.set_rec(feed("hyperliquid", user), StreamLabel::Quotes, true);
            routing.quote(InstrumentKey::new(Venue::Hyperliquid, user), quote());
        }
        let gap = StreamStatus::GapStart { at_timestamp_ms: 5 };
        routing.stream_status("hyperliquid", "XYZ:TSLAUSDC.P", StreamWord::TapeHole, gap);

        let named = |calls: Vec<(String, String, TickQuote)>| -> Vec<String> {
            calls.into_iter().map(|(_, symbol, _)| symbol).collect()
        };
        assert_eq!(named(rec.quotes()), ["XYZ-TSLAUSDC.P", "HYPEUSDC"]);
        assert_eq!(named(strat.quotes()), ["XYZ:TSLAUSDC.P", "HYPEUSDC"]);
        assert_eq!(rec.stream_statuses()[0].1, "XYZ-TSLAUSDC.P");
    }

    /// Every holder attached, the strategy lane and market data holding every lane of the key and a bar lane, so nothing
    /// but the rule can keep a tape hole from them (no bar lane can be spelled `tape-hole`: it is no `BarInterval`).
    fn all_holders()
    -> (DataClientSinkRouting, Arc<RecordingSink>, Arc<RecordingSink>, Arc<RecordingSink>) {
        let (rec, strat, market_data) = (
            Arc::new(RecordingSink::default()),
            Arc::new(RecordingSink::default()),
            Arc::new(RecordingSink::default()),
        );
        let routing = DataClientSinkRouting::default();
        routing.attach(DataClientBrokerHolder::Rec, rec.clone());
        routing.attach(DataClientBrokerHolder::Strategy, strat.clone());
        routing.attach(DataClientBrokerHolder::MarketData, market_data.clone());
        for label in StreamLabel::ALL {
            routing.set_strategy(feed("ctrader", "EURUSD"), &DataLane::Tick(label), true);
        }
        let bars = DataLane::Bars(BarInterval::from_word("1m").expect("an interval word"));
        routing.set_strategy(feed("ctrader", "EURUSD"), &bars, true);
        (routing, rec, strat, market_data)
    }

    /// **A tape hole reaches the recorder and no strategy, no window and no core.** What the strategy lane does
    /// not get cannot reach the tradehub's fold or its link dead-man, and every other word still does.
    #[test]
    fn a_tape_hole_reaches_the_recorder_and_never_a_strategy_or_a_window() {
        let (routing, rec, strat, market_data) = all_holders();
        routing.set_rec(feed("ctrader", "EURUSD"), StreamLabel::Quotes, true);
        let gap = StreamStatus::GapStart { at_timestamp_ms: 5 };
        let live = StreamStatus::Live { gap_started_timestamp_ms: Some(5) };
        routing.stream_status("ctrader", "EURUSD", StreamWord::TapeHole, gap);
        routing.stream_status("ctrader", "EURUSD", StreamWord::TapeHole, live);

        let told = rec.stream_statuses();
        assert_eq!(told.len(), 2, "{told:?}");
        let hole = StreamWord::TapeHole.to_string();
        assert!(told.iter().all(|(_, _, word, _)| *word == hole), "{told:?}");
        assert_eq!(told[0].3, gap);
        assert_eq!(told[1].3, live);
        assert!(strat.stream_statuses().is_empty(), "a strategy's link is not the tape's");
        assert!(market_data.stream_statuses().is_empty(), "a window holds no tape");
        assert!(strat.quotes().is_empty(), "and a mark is no price");

        // The rule is the word's: the strategy lane still gets the lane word it holds.
        routing.stream_status("ctrader", "EURUSD", StreamWord::Lane(StreamLabel::Quotes), gap);
        assert_eq!(strat.stream_statuses().len(), 1);

        // A quote may ride a book hold (`Self::quote`), so a tape may too.
        routing.set_rec(feed("polymarket", "TOKEN"), StreamLabel::Book, true);
        routing.stream_status("polymarket", "TOKEN", StreamWord::TapeHole, gap);
        let last = rec.stream_statuses().pop().expect("the recorder was told");
        assert_eq!((last.1, last.2), ("TOKEN".to_string(), StreamWord::TapeHole.to_string()));
    }

    /// A key the recorder does not hold, or is withheld, has no tape to have a hole in.
    #[test]
    fn a_tape_hole_of_a_key_the_recorder_does_not_record_goes_nowhere() {
        let (routing, rec, strat, _market_data) = all_holders();
        let gap = StreamStatus::GapStart { at_timestamp_ms: 5 };
        routing.stream_status("ctrader", "EURUSD", StreamWord::TapeHole, gap);
        assert!(rec.stream_statuses().is_empty());

        routing.set_rec(feed("ctrader", "EURUSD"), StreamLabel::Quotes, true);
        routing.data_delay(
            "ctrader",
            "EURUSD",
            StreamWord::Lane(StreamLabel::Quotes),
            StreamDelay::Delayed { lag_ms: None },
        );
        routing.stream_status("ctrader", "EURUSD", StreamWord::TapeHole, gap);
        assert!(rec.stream_statuses().is_empty());
        assert!(strat.stream_statuses().is_empty());
    }

    /// **The whole datahub half over a real store:** the word through this sink and the recorder into the
    /// lane; the tape's own read, and what the strategy holder got, exactly what they would have been with no
    /// outage; and the mark still there when the store is opened again by the next recorder.
    #[cfg(feature = "record")]
    #[test]
    fn a_tape_hole_through_the_routing_sink_lands_in_the_lane_and_nowhere_else() {
        use vike_data::store::store_kind::QUOTE_HOLES_LANE;
        use vike_data::{HistoryStore, TimestampRange};
        use vike_store::{HistoryStoreDataFusion, RecorderConfig, RecorderSink};

        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).expect("store"));
        let (sink, handle) =
            RecorderSink::spawn(store.clone(), RecorderConfig::default()).expect("writer");
        let (routing, strat) =
            (DataClientSinkRouting::default(), Arc::new(RecordingSink::default()));
        routing.attach(DataClientBrokerHolder::Rec, sink);
        routing.attach(DataClientBrokerHolder::Strategy, strat.clone());
        routing.set_rec(feed("ctrader", "EURUSD"), StreamLabel::Quotes, true);
        routing.set_strategy(feed("ctrader", "EURUSD"), &DataLane::Tick(StreamLabel::Quotes), true);

        routing.quote(InstrumentKey::new(Venue::Ctrader, "EURUSD"), quote());
        let at_ts_ms = 86_400_000;
        routing.stream_status(
            "ctrader",
            "EURUSD",
            StreamWord::TapeHole,
            StreamStatus::GapStart { at_timestamp_ms: at_ts_ms },
        );
        handle.shutdown();

        let reopened = HistoryStoreDataFusion::open(dir.path()).expect("the next recorder's store");
        let tape = reopened
            .scan_quotes(SeriesOrigin::venue(Venue::Ctrader), "EURUSD", TimestampRange::all())
            .expect("tape");
        assert_eq!(tape.len(), 1, "the tape's own read holds the quote and nothing else: {tape:?}");
        let marks = reopened
            .scan_quotes_sourced_capped(
                SeriesOrigin::venue(Venue::Ctrader),
                QUOTE_HOLES_LANE,
                "EURUSD",
                TimestampRange::all(),
                None,
            )
            .expect("lane");
        assert_eq!(
            marks.iter().map(|q| (q.timestamp, q.local_timestamp)).collect::<Vec<_>>(),
            [(at_ts_ms, 0)]
        );
        assert!(strat.stream_statuses().is_empty());
        assert_eq!(strat.quotes().len(), 1, "the strategy's price path carries the price, no mark");
    }

    /// **A whole book reaches every holder that takes it, unchanged, and market data only while it holds a depth
    /// key** (the module doc's "Who is handed a book, and who a copy"). The strategy lane and the recorder each
    /// get the snapshot and the delta exactly as the venue said them, the last of them the value itself; market
    /// data, whose counts say it holds no depth key, is handed no snapshot, then one once it holds a key; and it is
    /// never handed a delta, which its sink spells as a no-op. A lone strategy holder gets the same frames.
    #[test]
    fn a_whole_book_reaches_each_holder_that_takes_it_and_market_data_only_on_a_held_lane() {
        use vike_marketdata::L2BookUpdateKind;

        let levels = (vec![L2BookLevel::new(1.0, 2.0)], vec![L2BookLevel::new(1.1, 3.0)]);
        let update = L2BookUpdate {
            timestamp: 7,
            local_timestamp: 8,
            sequence: 9,
            kind: L2BookUpdateKind::Delta,
            tick_size: 0.1,
            bids: levels.0.clone(),
            asks: levels.1.clone(),
            symbol: vike_marketdata::Symbol::default(),
        };
        let snapshots = |sink: &RecordingSink| -> Vec<(f64, Vec<L2BookLevel>, Vec<L2BookLevel>)> {
            sink.l2_snapshots().into_iter().map(|(_, _, tick, b, a, _)| (tick, b, a)).collect()
        };
        type Delta = (i64, u64, f64, Vec<L2BookLevel>, Vec<L2BookLevel>);
        let deltas = |sink: &RecordingSink| -> Vec<Delta> {
            sink.book_updates()
                .into_iter()
                .map(|(_, _, u)| (u.timestamp, u.sequence, u.tick_size, u.bids, u.asks))
                .collect()
        };
        let said_snapshot = (0.1, levels.0.clone(), levels.1.clone());
        let said_delta = (7, 9, 0.1, levels.0.clone(), levels.1.clone());

        let (routing, rec, strat, market_data) = all_holders();
        let lanes = Arc::new(MarketDataLaneKeys::default());
        routing.attach_market_data_lanes(Arc::clone(&lanes));
        routing.set_rec(feed("ctrader", "EURUSD"), StreamLabel::Depth, true);
        routing.set_rec(feed("ctrader", "EURUSD"), StreamLabel::Book, true);
        routing.l2_snapshot("ctrader", "EURUSD", 0.1, levels.0.clone(), levels.1.clone(), 7);
        routing.book_update(InstrumentKey::new(Venue::Ctrader, "EURUSD"), update.clone());
        for holder in [&strat, &rec] {
            assert_eq!(snapshots(holder), std::slice::from_ref(&said_snapshot));
            assert_eq!(deltas(holder), std::slice::from_ref(&said_delta));
        }
        assert!(market_data.l2_snapshots().is_empty(), "no depth key, no snapshot");
        lanes.added(StreamLabel::Depth);
        routing.l2_snapshot("ctrader", "EURUSD", 0.1, levels.0.clone(), levels.1.clone(), 7);
        let handed = snapshots(&market_data);
        assert_eq!(handed, std::slice::from_ref(&said_snapshot), "a depth key, the snapshot");
        assert_eq!(snapshots(&strat).len(), 2);
        assert_eq!(snapshots(&rec).len(), 2);
        assert!(market_data.book_updates().is_empty(), "a delta is never the hub's");

        let (routing, strat) =
            (DataClientSinkRouting::default(), Arc::new(RecordingSink::default()));
        routing.attach(DataClientBrokerHolder::Strategy, strat.clone());
        for label in [StreamLabel::Depth, StreamLabel::Book] {
            routing.set_strategy(feed("ctrader", "EURUSD"), &DataLane::Tick(label), true);
        }
        routing.l2_snapshot("ctrader", "EURUSD", 0.1, levels.0.clone(), levels.1.clone(), 7);
        routing.book_update(InstrumentKey::new(Venue::Ctrader, "EURUSD"), update);
        assert_eq!(snapshots(&strat), [said_snapshot]);
        assert_eq!(deltas(&strat), [said_delta]);
    }

    /// A venue nobody asks the question of keeps no clock: the store reads the wall clock on every
    /// recorder-only quote (20 to 30 ns on the recorder's leg), so only a venue whose first price comes with
    /// a new stream pays it.
    #[test]
    fn a_venue_whose_first_price_does_not_wait_for_a_new_stream_keeps_no_quote_clock() {
        let routing = DataClientSinkRouting::default();
        routing.attach(DataClientBrokerHolder::Rec, Arc::new(RecordingSink::default()));
        routing.set_rec(feed("binance", "BTCUSDT"), StreamLabel::Quotes, true);
        routing.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT"), quote());
        assert!(
            routing.rec_quote_quiet(feed("binance", "BTCUSDT"), now_ms(), 3_000),
            "a recorder-only quote of a venue nobody asks about wrote a clock"
        );
    }

    /// **Only the recorder-only branch of a quote writes the clock**: a quote the strategy lane takes writes
    /// nothing (the strategy's path gains no store), and the same quote with no strategy holding the key does.
    #[test]
    fn only_a_quote_no_strategy_took_writes_the_clock() {
        let routing = rec_holds_eurusd();
        routing.set_strategy(feed("oanda", "EURUSD"), &DataLane::Tick(StreamLabel::Quotes), true);
        routing.quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote());
        assert!(
            routing.rec_quote_quiet(feed("oanda", "EURUSD"), now_ms(), 3_000),
            "a quote the strategy took must leave the clock alone"
        );

        routing.set_strategy(feed("oanda", "EURUSD"), &DataLane::Tick(StreamLabel::Quotes), false);
        routing.quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote());
        assert!(
            !routing.rec_quote_quiet(feed("oanda", "EURUSD"), now_ms(), 3_000),
            "a quote only the recorder took writes it"
        );
    }
}
