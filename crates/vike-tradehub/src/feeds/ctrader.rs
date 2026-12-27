//! cTrader's feed arm: the daemon's own dedicated data socket, then the arming disclosure.

use std::sync::Arc;

use vike_core::CoreHandle;
use vike_data::DataClientSink;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2Book, L2BookLevel, L2BookUpdate, Symbol, TickQuote, TickTrade};
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{InstrumentKey, SeriesKey, StreamDelay, StreamStatus, StreamWord};
use vike_tradehub_core::MountPlacement;

use super::live::{DataClientTracking, StrategyLaneQuote};
use super::price_tap::{DataClientSinkPriceTap, PriceTap};
use super::{FeedRefusal, StrategyLaneFactories};
use crate::venue_arming::arming::{
    ctrader_arming, data_only_arming, mounts_execution_live, other_live_accounts,
    with_labelled_mount_remedy, with_other_live_accounts,
};

/// **The sink in front of the mount's `TickSink`: it keeps a symbol other than the mount's OUT of the
/// mount's bar synthesizer.** A `TickSink` folds EVERY quote's mid into ITS token's synthesized bars
/// whatever symbol the quote names (`crates/vike-tradehub-core/src/run/sink.rs`'s `TickSink::quote`), and
/// a quote subscription for a symbol the control door admitted (decision 0174) delivers that symbol's
/// quotes through this same sink, so a foreign quote would corrupt the mounted symbol's paper-fill bars.
/// So a verb naming the MOUNT symbol goes to the `TickSink` untouched (the mounted path is
/// byte-identical to the one before any-symbol), and a verb naming any other symbol goes to the plain
/// core-lane sink, which forwards quote, trade, book and stream status to the core (the admitted
/// symbol's engine takes its mark there) and synthesizes nothing. The symbol a quote carries is the
/// broker's name for the id the subscription resolved, so it equals the mount's token exactly.
///
/// A BAR verb of the mount symbol at an interval other than the mounts' one synthesized window (an input's
/// higher timeframe, decision 0271: the venue's own trendbars, `crates/bridges/ctrader/src/feed/bar.rs`)
/// goes to the plain core lane too, where the core files it into the inputs; the `TickSink`'s bar verbs are
/// no-ops, so through it that input was never fed. At the mounts' own interval a bar verb still goes to the
/// `TickSink`.
struct MountScopedSink {
    mount: Arc<dyn DataClientSink>,
    foreign: Arc<dyn DataClientSink>,
    /// The symbols the mounts trade (every ctrader mount names the symbol its default account states), interned once
    /// here: a tick or bar verb picks by comparing handles, never text.
    mounted: Vec<Symbol>,
    /// The mounts' one synthesized window (`check_ctrader_intervals` refused two before the core spawned).
    interval: BarInterval,
}

impl MountScopedSink {
    fn pick(&self, symbol: &str) -> &dyn DataClientSink {
        if self.mounted.iter().any(|m| *m == symbol) {
            self.mount.as_ref()
        } else {
            self.foreign.as_ref()
        }
    }

    /// [`Self::pick`] for a tick verb: the key's symbol is a handle, compared as one.
    fn pick_key(&self, key: InstrumentKey) -> &dyn DataClientSink {
        if self.mounted.contains(&key.symbol) { self.mount.as_ref() } else { self.foreign.as_ref() }
    }

    /// [`Self::pick_key`] for a bar verb: another interval is never the mount's.
    fn pick_bars(&self, key: SeriesKey) -> &dyn DataClientSink {
        if key.interval == self.interval {
            self.pick_key(key.instrument)
        } else {
            self.foreign.as_ref()
        }
    }
}

impl DataClientSink for MountScopedSink {
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.pick_bars(key).seed_bars(key, bars);
    }
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        self.pick_bars(key).close_bar(key, bar);
    }
    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.pick_bars(key).fill_bars(key, bars);
    }
    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        self.pick_bars(key).forming_bar(key, bar);
    }
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.pick_key(key).mark_tick(key, px, ts);
    }
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.pick_key(key).bar_close_tick(key, px, ts);
    }
    fn top_of_book_tick(&self, key: InstrumentKey, bid: f64, ask: f64, ts: i64) {
        self.pick_key(key).top_of_book_tick(key, bid, ask, ts);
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
        self.pick(symbol).l2_snapshot(venue, symbol, tick_size, bids, asks, ts);
    }
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        self.pick_key(key).quote(key, quote);
    }
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        self.pick_key(key).trade(key, trade);
    }
    fn book(&self, key: InstrumentKey, book: Arc<L2Book>) {
        self.pick_key(key).book(key, book);
    }
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        self.pick_key(key).book_update(key, update);
    }
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        self.pick(symbol).stream_status(venue, symbol, stream, status);
    }
    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        self.pick(symbol).data_delay(venue, symbol, stream, delay);
    }
}

/// cTrader's feed: the gatewayhub's dedicated data socket (its connect + auth is SYNCHRONOUS at the
/// open, and a failure refuses to start), with closed bars SYNTHESIZED from quote mids by a
/// `TickSink`, and one quote subscription per distinct symbol across this venue's mounts.
///
/// The feed is held as a [`StrategyLaneQuote`] (as alpaca's): a tap in front of the sinks records the last price
/// per symbol, and the [`StrategyLaneQuote::watcher`] subscribes the QUOTE lane of a symbol the control door
/// admits (decision 0174), so a foreign cTrader position has a mark. The data socket subscribes any
/// symbol its handshake listed at runtime (a quote key's `DataClientBusVenueCtrader::borrow_subscribe`), on the one multiplexed
/// connection, so an admitted symbol costs a subscription and no socket; the venue's own subscription
/// cap is UNMEASURED.
pub(super) fn wire_ctrader_feed(
    config: &MountPlacement,
    configs: &[&MountPlacement],
    handle: &CoreHandle,
    wrap: &dyn Fn(Arc<dyn DataClientSink>) -> Arc<dyn DataClientSink>,
    make: &dyn StrategyLaneFactories,
) -> Result<StrategyLaneQuote, FeedRefusal> {
    // The feed is a credentialed stream at the gatewayhub, over its OWN dedicated data socket
    // (`connect_and_auth`, data-only: no `EventSender`), isolated from the exec socket cTrader's mount
    // (`crates/bridges/ctrader/src/adapter.rs`'s `VenueAdapterCtrader`) opens, the same
    // one-connection-per-plane rule every recon client follows. The sink is a `TickSink` (the polymarket
    // shape), NOT a bare `CoreLaneSink`: the mount's own closed bars are synthesized from quote mids at
    // the mount interval, and every ctrader mount shares its one window (`check_ctrader_intervals`
    // refused disagreement before the core spawned). The mount's own trendbars are deliberately NOT
    // subscribed: the venue's are bid-priced, and mixing them into a mid-priced synth series helps
    // nothing. A trendbar series the bar keeper opens for an INPUT (decision 0271; the bridge closes a
    // live trendbar when the next period begins, `crates/bridges/ctrader/src/feed/bar.rs`) is
    // another interval or symbol, and `MountScopedSink` hands it to the plain core lane.
    //
    // ⚠ MOUNT-FAILURE SEMANTICS, and they deliberately DIVERGE from exec: the handshake is SYNCHRONOUS
    // at the gatewayhub's open, so a connect/auth failure is the open's refusal, reaches this arm as the
    // first `subscribe_quotes`'s error text, and FAILS `live_runtime` — the daemon refuses
    // to start. The exec side demotes a failed ctrader connect to paper for the session
    // (a working paper mount is still a mount), but a live daemon whose FEED never
    // connected would hold a core that ticks nothing and watches nothing, the
    // silent-do-nothing this repo refuses to ship. Loud at startup beats dead at 3am.
    //
    // The rotation home (the project state directory, where a refreshed token pair is written back) is
    // the gatewayhub's now: it is the one writer of the rotated pair.
    let maker = Arc::new(vike_tradehub_core::TickSink::new(
        handle,
        config.venue,
        config.symbol.clone(),
        config.interval,
    )) as Arc<dyn DataClientSink>;
    // A symbol other than the mount's goes to the plain core lane, never into the mount's synth
    // (`MountScopedSink`); the tap in front only RECORDS the last price per symbol so the control door can
    // tell whether a symbol it admitted has a price yet (every verb is forwarded unchanged).
    let foreign = Arc::new(vike_tradehub_core::CoreLaneSink::new(
        handle.bar_sender(),
        handle.market_sender(),
        handle.tick_sender(),
    )) as Arc<dyn DataClientSink>;
    let scoped = Arc::new(MountScopedSink {
        mount: maker,
        foreign,
        mounted: configs.iter().map(|c| Symbol::new(&c.symbol)).collect(),
        interval: config.interval,
    }) as Arc<dyn DataClientSink>;
    let tap = Arc::new(PriceTap::default());
    let sink =
        wrap(Arc::new(DataClientSinkPriceTap::new(scoped, Arc::clone(&tap)))
            as Arc<dyn DataClientSink>);
    let mut data = DataClientTracking::new(make.client("ctrader", None, sink)?);
    // One QUOTE subscription per distinct symbol (every ctrader mount was pinned to the
    // one stated symbol by `venue_feed_plan`, so this is one subscription today; the loop is
    // the same dedup shape as every other arm). The quote stream is the whole feed: it
    // drives `on_tick_quote` AND the bar synth above.
    let mut quote_keys: Vec<&str> = Vec::new();
    for c in configs {
        if !quote_keys.contains(&c.symbol.as_str()) {
            quote_keys.push(&c.symbol);
            // Retried on a transient and refused on a cap: this stream is the mount's bars too, so there is no
            // "runs on candle closes without quotes" here (`super::subscribe_quotes_surviving`) to fall back to.
            // The class is kept; only the words grow the remedy.
            super::subscribe_quotes_retrying("ctrader", &mut data, &c.symbol, make).map_err(
                |refusal| FeedRefusal {
                    class: refusal.class,
                    text: format!(
                        "{} — the daemon refuses to start rather than mount a feed-less \
                         live core; check the DEMO token pair and the gatewayhub's reach of the \
                         ctrader demo trade socket (`vike-trader config url ls --venue ctrader`), then \
                         restart",
                        refusal.text
                    ),
                },
            )?;
        }
    }
    Ok(StrategyLaneQuote::new(data, tap))
}

/// cTrader's arming disclosure: exec LIVE or PAPER (or paper by `data_only` declaration), with the
/// venue's other live accounts folded in.
pub(super) fn announce_ctrader_arming(
    config: &MountPlacement,
    configs: &[&MountPlacement],
    live_venues: &std::collections::HashSet<vike_model::accounts::account_keys::AccountRef>,
    venue_arming: &[vike_config::ArmingAccount],
    mount_accounts: &[AccountLabel],
    data_only: &std::collections::HashSet<String>,
) {
    let execution_live = mounts_execution_live("ctrader", mount_accounts, live_venues);
    let arming = with_other_live_accounts(
        if data_only.contains("ctrader") && !execution_live {
            // Paper-by-declaration — here it REPLACES the "restart to retry the handshake"
            // remedy, which would be doubly false: no handshake failed, and a restart would
            // change nothing (the withhold is deliberate and repeats every boot).
            data_only_arming(ctrader_arming(false), "ctrader")
        } else {
            with_labelled_mount_remedy(ctrader_arming(execution_live), "ctrader", mount_accounts)
        },
        "ctrader",
        other_live_accounts("ctrader", venue_arming, live_venues, mount_accounts),
    );
    let message = match &arming.remedy {
        None => format!(
            "LIVE assemble_runtime core up; ctrader feed subscribed (spot quotes over the \
             dedicated data socket; closed bars SYNTHESIZED from quote mids) — ⚠ EXEC IS \
             LIVE ON {network}: orders from this mount are REAL orders against the \
             ctrader {network} account whose tokens were found",
            network = arming.network
        ),
        Some(remedy) => format!(
            "LIVE assemble_runtime core up; ctrader feed subscribed (spot quotes over the \
             dedicated data socket; closed bars SYNTHESIZED from quote mids) — but EXEC \
             IS NOT LIVE for ctrader and NO ORDER FROM THIS MOUNT WILL EVER REACH THE \
             VENUE: {remedy}",
        ),
    };
    warn_arming_banner!(config.venue, config, configs, arming, live_venues, message);
}

#[cfg(test)]
mod scoped_sink_tests {
    use std::sync::Mutex;

    use vike_model::{StreamLabel, Venue};

    use super::*;

    /// A sink that records `"<name>:<verb>:<symbol>"` for the verbs the door's price lane carries.
    struct Rec {
        name: &'static str,
        log: Arc<Mutex<Vec<String>>>,
    }

    impl Rec {
        fn note(&self, verb: &str, symbol: &str) {
            self.log.lock().unwrap().push(format!("{}:{verb}:{symbol}", self.name));
        }
    }

    impl DataClientSink for Rec {
        fn seed_bars(&self, k: SeriesKey, _: Vec<Bar>) {
            self.note("seed", k.instrument.symbol.as_str());
        }
        fn close_bar(&self, k: SeriesKey, _: Bar) {
            self.note("close", k.instrument.symbol.as_str());
        }
        fn forming_bar(&self, k: SeriesKey, _: Bar) {
            self.note("forming", k.instrument.symbol.as_str());
        }
        fn mark_tick(&self, key: InstrumentKey, _: f64, _: i64) {
            let s = key.symbol.as_str();
            self.note("mark", s);
        }
        fn quote(&self, key: InstrumentKey, _: TickQuote) {
            self.note("quote", key.symbol.as_str());
        }
        fn trade(&self, key: InstrumentKey, _: TickTrade) {
            let s = key.symbol.as_str();
            self.note("trade", s);
        }
        fn book(&self, key: InstrumentKey, _: Arc<L2Book>) {
            let s = key.symbol.as_str();
            self.note("book", s);
        }
        fn stream_status(&self, _: &str, s: &str, _: StreamWord, _: StreamStatus) {
            self.note("status", s);
        }
    }

    /// The sink of a `1h` mount on EURUSD over two recorders, `maker` and `core`.
    fn scoped(log: &Arc<Mutex<Vec<String>>>) -> MountScopedSink {
        MountScopedSink {
            mount: Arc::new(Rec { name: "maker", log: Arc::clone(log) }),
            foreign: Arc::new(Rec { name: "core", log: Arc::clone(log) }),
            mounted: vec![Symbol::new("EURUSD")],
            interval: vike_marketdata::test_support::bar_interval("1h"),
        }
    }

    /// The ctrader series `symbol:interval`, typed as the bridge's subscription holds it.
    fn series(symbol: &str, interval: &str) -> SeriesKey {
        SeriesKey::from_words("ctrader", symbol, interval).expect("a series key")
    }

    fn bar() -> Bar {
        Bar { timestamp: 0, open: 1.0, high: 1.0, low: 1.0, close: 1.0, volume: 0.0, symbol: None }
    }

    fn quote() -> TickQuote {
        TickQuote {
            timestamp: 1,
            local_timestamp: 0,
            bid: 1.0,
            ask: 1.2,
            bid_size: 0.0,
            ask_size: 0.0,
            symbol: Default::default(),
        }
    }

    /// **A foreign symbol never reaches the mount's synthesizer.** The mount's own verbs go to the
    /// `TickSink` stand-in exactly as before; every verb naming another symbol (a quote, a stream
    /// status, a mark) goes to the plain core lane stand-in and to nothing else.
    #[test]
    fn a_foreign_symbols_verbs_never_reach_the_mounts_sink() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = scoped(&log);
        sink.quote(InstrumentKey::new(Venue::Ctrader, "EURUSD"), quote());
        sink.quote(InstrumentKey::new(Venue::Ctrader, "GBPUSD"), quote());
        sink.mark_tick(InstrumentKey::new(Venue::Ctrader, "GBPUSD"), 1.1, 2);
        sink.stream_status(
            "ctrader",
            "GBPUSD",
            StreamWord::Lane(StreamLabel::Quotes),
            StreamStatus::GapStart { at_timestamp_ms: 1 },
        );
        sink.stream_status(
            "ctrader",
            "EURUSD",
            StreamWord::Lane(StreamLabel::Quotes),
            StreamStatus::Live { gap_started_timestamp_ms: None },
        );
        // A different case is another name, never the mount's.
        sink.quote(InstrumentKey::new(Venue::Ctrader, "eurusd"), quote());
        assert_eq!(
            *log.lock().unwrap(),
            [
                "maker:quote:EURUSD",
                "core:quote:GBPUSD",
                "core:mark:GBPUSD",
                "core:status:GBPUSD",
                "maker:status:EURUSD",
                "core:quote:eurusd",
            ]
        );
    }

    /// **A typed quote is picked by its key and handed on typed**: the mount's symbol to the `TickSink` stand-in,
    /// another to the core lane, each through `quote`, so the core sink reads no name per quote.
    #[test]
    fn a_typed_quote_is_picked_by_its_key_and_stays_typed() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = scoped(&log);
        let key = |symbol| InstrumentKey::new(vike_model::Venue::Ctrader, symbol);
        sink.quote(key("EURUSD"), quote());
        sink.quote(key("GBPUSD"), quote());
        sink.quote(key("eurusd"), quote());
        assert_eq!(
            *log.lock().unwrap(),
            ["maker:quote:EURUSD", "core:quote:GBPUSD", "core:quote:eurusd"]
        );
    }

    /// **An input's trendbars of the mount symbol at another interval reach the core lane** (decision 0271): the
    /// `TickSink`'s bar verbs are no-ops, so a `4h` input of a `1h` mount was never fed. At the mount's own
    /// interval a bar verb still goes to the `TickSink`, and another symbol's to the core lane at any interval.
    #[test]
    fn a_bar_verb_at_another_interval_goes_to_the_core_lane() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = scoped(&log);
        sink.seed_bars(series("EURUSD", "4h"), vec![bar()]);
        sink.forming_bar(series("EURUSD", "4h"), bar());
        sink.close_bar(series("EURUSD", "4h"), bar());
        sink.seed_bars(series("EURUSD", "1h"), vec![bar()]);
        sink.forming_bar(series("EURUSD", "1h"), bar());
        sink.close_bar(series("EURUSD", "1h"), bar());
        sink.close_bar(series("GBPUSD", "1h"), bar());
        assert_eq!(
            *log.lock().unwrap(),
            [
                "core:seed:EURUSD",
                "core:forming:EURUSD",
                "core:close:EURUSD",
                "maker:seed:EURUSD",
                "maker:forming:EURUSD",
                "maker:close:EURUSD",
                "core:close:GBPUSD",
            ]
        );
    }
}
