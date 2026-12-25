//! **What a venue's stored HISTORY means**: what a stored series' volume counts ([`stored_volume_for`]), whether
//! the venue publishes a funding history, and over what period one published point accrues
//! ([`funding_history_for`]), and which tick lane its stored tape leads with ([`tick_tape_lead_for`]). Facts of each
//! bridge's `history.rs` and of the store's writers, read by the backtest's volume rule and funding charge, which link
//! no bridge, by the paper book's impact charge, and by the live core's lane order.
//!
//! Every roster venue is a NAMED row citing the code it was read from (`crates/vike-venues/CLAUDE.md`'s
//! "Per-venue capability maps (the playbook)"). The readers: `crates/vike-backtest/src/run/dispatch.rs`'s
//! `volume_unit`, `crates/vike-paper/src/client/slippage.rs`'s `coin_counted`,
//! `crates/vike-backtest/src/run/dispatch/funding.rs`'s `FundingAccrual::of_venue`, deribit's funding
//! history (`crates/bridges/deribit/src/history.rs`), the client crate's funding roster
//! (`crates/vike-gatewayhub-client/src/history.rs`) and `crates/vike-core/src/emulator.rs`'s `LaneOrder`. An unknown
//! venue string answers the empty row (no coin volume, no instrument size, no funding history, quotes first).

use vike_model::{StreamLabel, Venue};

/// What a venue's stored series' VOLUME counts, where it is not the order's own unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VenueStoredVolume {
    /// The venue's INVERSE candles (the bar lane) count the settle COIN, not the contracts its orders count.
    pub inverse_candles_count_the_coin: bool,
    /// The venue's LINEAR derivative trade prints (the tick lane) count contracts of a per-instrument size only the
    /// instrument's row states.
    pub linear_prints_count_an_instrument_size: bool,
    /// Why, citing the bridge code (a `path`'s `symbol`, never a line number).
    pub why: &'static str,
}

impl VenueStoredVolume {
    /// Whether the venue's BARS of a contract, `inverse` or not, count the settle coin: the ONE bar-lane
    /// coin rule, read by the backtest's `volume_unit` (`crates/vike-backtest/src/run/dispatch.rs`) and
    /// the paper book's impact charge and volume cap (`crates/vike-paper/src/client/slippage.rs`'s
    /// `coin_counted`).
    #[must_use]
    pub const fn bars_count_the_coin(&self, inverse: bool) -> bool {
        inverse && self.inverse_candles_count_the_coin
    }
}

/// Whether a venue publishes a funding history this tree reads, and how a published point is owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VenueFundingHistory {
    /// The venue's bridge serves a funding-rate history (a `vike_data::source::FundingRateSource`).
    pub publishes_history: bool,
    /// `Some(period)`: a point ACCRUES continuously over the period ending at its timestamp; `None`: it is SETTLED at
    /// its timestamp (or the venue publishes none).
    pub accrual_period_ms: Option<i64>,
    /// Why, citing the bridge code.
    pub why: &'static str,
}

const fn volume(coin: bool, instrument_size: bool, why: &'static str) -> VenueStoredVolume {
    VenueStoredVolume {
        inverse_candles_count_the_coin: coin,
        linear_prints_count_an_instrument_size: instrument_size,
        why,
    }
}

/// The row of a venue whose stored volume is the order's own unit everywhere.
const ORDER_UNIT: &str = "every stored series' volume is the order's own unit: the base of a linear series, the contracts of an inverse one";

/// What `venue`'s stored volume counts; an unknown venue string counts the order's own unit.
#[must_use]
pub fn stored_volume_for(venue: Venue) -> VenueStoredVolume {
    match venue {
        Venue::Binance => volume(
            true,
            false,
            "a COIN-M candle counts the coin (the kline's base-asset column, \
             `crates/bridges/binance/src/history.rs`'s `BINANCE_KLINE_COIN_M`); its prints count contracts",
        ),
        Venue::Okx => volume(
            true,
            true,
            "an inverse candle counts the coin (`volCcy`) and a derivative's the base \
             (`crates/bridges/okx/src/history.rs`'s `volume_column`), while a linear swap's, future's or option's \
             print counts contracts of the instrument's `ctVal` (`sz`)",
        ),
        Venue::Deribit => volume(
            true,
            false,
            "an inverse candle counts the coin (`volume`, `cost` being the dollars: \
             `crates/bridges/deribit/src/history.rs`'s `parse_deribit_klines`); a print counts dollars, the order's unit",
        ),
        Venue::Bybit => volume(
            false,
            false,
            "an inverse candle counts contracts of one dollar, the order's unit (`volume`, `turnover` being the coin: \
             `crates/bridges/bybit/src/history.rs`'s `parse_bybit_klines`)",
        ),
        Venue::Aster
        | Venue::Hyperliquid
        | Venue::Polymarket
        | Venue::Oanda
        | Venue::Ig
        | Venue::Fxcm
        | Venue::Dukascopy
        | Venue::Ctrader
        | Venue::Alpaca
        | Venue::Ibkr => volume(false, false, ORDER_UNIT),
        // vike:new-venue:row Venue::{Venue} => volume(false, false, ORDER_UNIT), // TODO(new-venue: {venue}): does its bridge store a volume in another unit than its orders'?
        Venue::User | Venue::Sim => volume(false, false, "not a roster venue"),
    }
}

const fn settled(why: &'static str) -> VenueFundingHistory {
    VenueFundingHistory { publishes_history: true, accrual_period_ms: None, why }
}

const fn not_published(why: &'static str) -> VenueFundingHistory {
    VenueFundingHistory { publishes_history: false, accrual_period_ms: None, why }
}

/// The row of a venue that publishes no funding history this tree reads.
const NO_FUNDING_HISTORY: &str = "the bridge serves no funding-rate history";

/// Whether `venue` publishes a funding history, and how a point is owed; an unknown venue string publishes none.
#[must_use]
pub fn funding_history_for(venue: Venue) -> VenueFundingHistory {
    match venue {
        Venue::Binance => settled(
            "settled at each point (`crates/bridges/binance/src/history.rs`'s `FundingRateSourceBinance`)",
        ),
        Venue::Hyperliquid => settled(
            "settled at each point (`crates/bridges/hyperliquid/src/history/funding.rs`'s \
             `FundingRateSourceHyperliquid`)",
        ),
        Venue::Bybit => settled(
            "settled at each point (`crates/bridges/bybit/src/history.rs`'s `FundingRateSourceBybit`)",
        ),
        Venue::Okx => settled(
            "settled at each point (`crates/bridges/okx/src/history.rs`'s `FundingRateSourceOkx`)",
        ),
        Venue::Deribit => VenueFundingHistory {
            publishes_history: true,
            accrual_period_ms: Some(vike_model::MS_PER_HOUR),
            why: "funding accrues continuously and the venue publishes the hour ending at each point, MEASURED \
                  against `BTC-PERPETUAL` (`crates/bridges/deribit/src/history.rs`'s `FundingRateSourceDeribit`, \
                  which reads this period)",
        },
        Venue::Aster => settled(
            "settled at each point (`crates/bridges/aster/src/history.rs`'s `FundingRateSourceAster`)",
        ),
        Venue::Polymarket
        | Venue::Oanda
        | Venue::Ig
        | Venue::Fxcm
        | Venue::Dukascopy
        | Venue::Ctrader
        | Venue::Alpaca
        | Venue::Ibkr => not_published(NO_FUNDING_HISTORY),
        // vike:new-venue:row Venue::{Venue} => not_published(NO_FUNDING_HISTORY), // TODO(new-venue: {venue}): does its bridge serve a funding-rate history?
        Venue::User | Venue::Sim => not_published("not a roster venue"),
    }
}

/// **The tick lane a TICK backtest of `venue` replays first**, so the lane its live arms are judged by first (backtest =
/// live: `crates/vike-core/src/emulator.rs`'s `LaneOrder`). [`StreamLabel::Trades`] where the store's tick tape of the
/// venue holds its prints and no quotes; [`StreamLabel::Quotes`] everywhere else, where it holds quotes or nothing. Never
/// a book: a book's top ranks last on every venue.
///
/// The tick run reads every lane the store holds (`crates/vike-backtest/src/run/tick_replay.rs`'s `lanes_read`), so the
/// answer is what the store's writers write: the recorder's profile venues (`crates/vike-datahub/src/recording.rs`'s
/// `supported`), the quote keys it follows on the credentialed venues (`strategy_followed` there), a counted pair's
/// trades on any shared venue (`crates/vike-datahub/src/strat/count_bars.rs`), and the backfill sources
/// (`crates/vike-backfill/src/capabilities.rs`'s `backfill_capabilities`).
#[must_use]
pub const fn tick_tape_lead_for(venue: Venue) -> StreamLabel {
    match venue {
        // the recorder's binance feed writes its trades and a conflated depth (`binance_feed` in
        // `crates/vike-datahub/src/recording.rs`), and the operator's archive import writes trades; the quotes
        // it records since its top of book reached the one market-data engine (decision 0333) leave the lead
        // where it is
        Venue::Binance => StreamLabel::Trades,
        // no recording profile and no quote follow, so the one tick tape a writer makes is a counted pair's trades (their
        // feed serves quotes since decision 0333, and nothing records them)
        Venue::Bybit | Venue::Okx | Venue::Aster => StreamLabel::Trades,
        // not credentialed, so its quotes are never followed: a counted pair's trades, "the tape a tick backtest of the
        // same coin replays" (`crates/vike-tradehub/src/feeds/hyperliquid.rs`'s `wire_hyperliquid_feed`)
        Venue::Hyperliquid => StreamLabel::Trades,
        // the archives and the recorder write its quotes, prints and book; the backtest judges quotes and prints both
        Venue::Polymarket => StreamLabel::Quotes,
        // `.bi5` quotes (backfill), and the recorder's followed quote keys
        Venue::Dukascopy => StreamLabel::Quotes,
        // the recorder follows their strategy quote keys (decision 0193, verdict 7)
        Venue::Oanda | Venue::Ig | Venue::Fxcm | Venue::Ibkr | Venue::Ctrader | Venue::Alpaca => {
            StreamLabel::Quotes
        }
        // nothing records deribit and no source backfills its ticks: no tape, the default
        Venue::Deribit => StreamLabel::Quotes,
        // vike:new-venue:row // TODO(new-venue: {venue}): `Trades` when the store's tick tape of the venue holds its prints
        // vike:new-venue:row // and no quotes, `Quotes` otherwise (the default, also for a venue nothing records).
        // vike:new-venue:row Venue::{Venue} => StreamLabel::Quotes,
        Venue::User | Venue::Sim => StreamLabel::Quotes,
    }
}

#[path = "venue_history_facts_tests.rs"]
#[cfg(test)]
mod venue_history_facts_tests;
