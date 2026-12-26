//! Per-lane pump-thread bodies for the socket backend (`super::DataClientBusSpecBackendIbkrSocket`). Each drains an ibapi `Subscription<T>` via
//! `next_timeout` (polling `ctx.stop`) and maps items through `super::map` to the sink.
//!
//! ⚠ `depth_pump` (the `reqMktDepth` row ladder that fed both the book and the depth lane) is
//! DELETED by docs/decisions/0140: the accounts hold no depth entitlement, and `subscribe_book` /
//! `subscribe_depth` now answer `Unsupported` off the caps row. Decision 0045 and the
//! order-level-replay spec cite it as it stood when they were written.
use std::sync::atomic::Ordering;
use std::time::Duration;

use ibapi::client::blocking::Client;
use ibapi::market_data::realtime::TickTypes;
use ibapi::subscriptions::{Subscription, SubscriptionItem};
use vike_marketdata::interval::BarInterval;
use vike_model::{InstrumentKey, SeriesKey, StreamLabel, StreamWord};

use super::quote_retry::{self, Next, QuoteDrain, QuoteTransport};
use super::{FeedCtx, VENUE, apply_data_type};
use crate::config::MarketDataType;
use crate::instrument::contract::contract_of_user_name;

/// Bounded poll so the pump checks `ctx.stop` even when the market is quiet.
const POLL: Duration = Duration::from_millis(200);

/// The shared `ibapi` client as the quote loop's wire (`super::quote_retry`).
struct QuoteTransportClient<'a> {
    client: &'a Client,
    contract: ibapi::contracts::Contract,
    market_data: MarketDataType,
}

impl QuoteTransport for QuoteTransportClient<'_> {
    fn apply_data_type(&self) {
        apply_data_type(self.client, self.market_data, "quotes");
    }

    fn open(&self) -> Result<Box<dyn QuoteDrain>, ibapi::Error> {
        let sub = self.client.market_data(&self.contract).streaming().subscribe()?;
        Ok(Box::new(QuoteDrainClient(sub)))
    }
}

/// One `ibapi` quote subscription.
struct QuoteDrainClient(Subscription<TickTypes>);

impl QuoteDrain for QuoteDrainClient {
    fn next(&mut self, wait: Duration) -> Next {
        quote_next(self.0.next_timeout(wait))
    }
}

/// One read of a quote subscription as the retry loop sees it. **A `[10197]` competing-session notice ENDS the stream
/// here**, as it did in `ibapi` 5: `ibapi` 6 yields it as a notice and reads on (TWS resumes the ticks once the other
/// login leaves), but the loop's ladder and its `GapStart` from the second refusal are what make a refusal that never
/// ends trip the link dead-man (decision 0180, `quote_retry`'s module doc), so the stream is dropped (cancelled) and
/// re-opened as before. A gap (`ibapi`'s own re-dial; only a resubscribing stream gets one) carries no tick: quiet.
pub(crate) fn quote_next(item: Option<Result<SubscriptionItem<TickTypes>, ibapi::Error>>) -> Next {
    match item {
        Some(Ok(SubscriptionItem::Data(tick))) => Next::Tick(tick),
        Some(Ok(SubscriptionItem::Notice(notice)))
            if notice.code == quote_retry::COMPETING_SESSION =>
        {
            Next::Ended(ibapi::Error::Notice(notice))
        }
        Some(Ok(SubscriptionItem::Notice(notice))) => Next::Notice(notice),
        Some(Ok(SubscriptionItem::Gap(_))) | None => Next::Quiet,
        Some(Err(e)) => Next::Ended(e),
    }
}

pub(crate) fn quotes_pump(symbol: String, ctx: FeedCtx) {
    let contract = match contract_of_user_name(&symbol) {
        Ok(c) => c,
        Err(why) => {
            tracing::warn!(%symbol, reason = %why, "ibkr quotes: unusable symbol");
            ctx.sink.stream_status(
                VENUE.word(),
                &symbol,
                StreamWord::Lane(StreamLabel::Quotes),
                stale_now(),
            );
            return;
        }
    };
    let wire = QuoteTransportClient {
        client: &ctx.client,
        contract: super::pump_contract(&contract),
        market_data: ctx.market_data,
    };
    quote_retry::run_quotes(
        &wire,
        &symbol,
        ctx.sink.as_ref(),
        &ctx.stop,
        &ctx.lost,
        &quote_retry::PRODUCTION,
    );
}

fn stale_now() -> vike_model::StreamStatus {
    vike_model::StreamStatus::Stale { newest_data_timestamp_ms: 0, now_ms: vike_model::now_ms() }
}

pub(crate) fn trades_pump(symbol: String, ctx: FeedCtx) {
    let contract = match contract_of_user_name(&symbol) {
        Ok(c) => c,
        Err(why) => {
            tracing::warn!(%symbol, reason = %why, "ibkr trades: unusable symbol");
            return;
        }
    };
    let ibkr = super::pump_contract(&contract);
    // No `.history(n)`: 0 ticks replayed, live streaming only.
    let sub = match ctx.client.tick_by_tick(&ibkr).all_last() {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(%symbol, error = %e, "ibkr tick_by_tick(all_last) failed");
            return;
        }
    };
    let instrument = InstrumentKey::new(VENUE, &symbol);
    while !ctx.stop.load(Ordering::Relaxed) {
        match sub.next_timeout(POLL) {
            Some(Ok(SubscriptionItem::Data(tr))) => {
                let mut t = super::map::trade_from(&tr);
                t.symbol = Default::default();
                ctx.sink.trade(instrument, t);
            }
            Some(Ok(SubscriptionItem::Notice(_) | SubscriptionItem::Gap(_))) => {} // advisory; stream stays open
            Some(Err(e)) => {
                ctx.ended("trades", &symbol, &e);
                break;
            }
            None => {
                // Bounded sleep: on a clean stream-end, next_timeout returns None instantly,
                // so a bare `None => {}` would busy-spin a core. Cap it at POLL.
                std::thread::sleep(POLL);
            }
        }
    }
}
/// Seeds one interval's worth of history via `historical_data` (best-effort — a failed/empty
/// fetch does not stop the live stream), then streams IBKR's fixed 5-second realtime bars,
/// aggregating them up to `interval` via `BarAggregator`. `interval_ms` is `interval` already
/// validated by the socket backend's `want` of a bars key (`super::live_bar_interval_ms`). The seed is
/// skipped, with a warning, when IB serves no historical bar of exactly that length
/// (`super::hist_bar_size`): seeding a nearby size would store bars of the wrong length under
/// this interval.
pub(crate) fn bars_pump(symbol: String, interval: BarInterval, interval_ms: i64, ctx: FeedCtx) {
    let contract = match contract_of_user_name(&symbol) {
        Ok(c) => c,
        Err(why) => {
            tracing::warn!(%symbol, reason = %why, "ibkr bars: unusable symbol");
            return;
        }
    };
    let ibkr = super::pump_contract(&contract);
    // The series typed once: every bar of it goes to the sink under this key.
    let instrument = InstrumentKey::new(VENUE, &symbol);
    let series = SeriesKey { instrument, interval };
    // Seed: one interval's worth of history via historical_data (best-effort; delayed-ok).
    let bar_size = super::hist_bar_size(interval_ms);
    if bar_size.is_none() {
        tracing::warn!(
            %symbol,
            %interval,
            "ibkr bars: IB serves no historical bar of this length — no seed, live bars only"
        );
    }
    if let Some(Ok(hist)) = bar_size.map(|size| {
        ctx.client
            .historical_data(&ibkr, size)
            .duration(ibapi::market_data::historical::Duration::days(1))
            .fetch()
    }) {
        let bars: Vec<vike_marketdata::Bar> =
            hist.bars.iter().map(super::map::bar_from_historical).collect();
        if !bars.is_empty() {
            ctx.sink.seed_bars(series, bars);
        }
    }

    let sub = match ctx.client.realtime_bars(&ibkr).subscribe() {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(%symbol, error = %e, "ibkr realtime_bars failed");
            return;
        }
    };
    let mut agg = crate::feed::bar::BarAggregator::new(interval_ms);
    while !ctx.stop.load(Ordering::Relaxed) {
        match sub.next_timeout(POLL) {
            Some(Ok(SubscriptionItem::Data(b5))) => {
                let vb5 = super::map::bar_from_realtime(&b5);
                // `bar_close_tick`, NOT `mark_tick`: a 5s-bar close is not a venue mark
                // (mark-slot semantics); IBKR streams no mark price on this pump, so the
                // bar-close slot is this venue's only conflated price lane.
                ctx.sink.bar_close_tick(instrument, vb5.close, vb5.timestamp);
                let (forming, closed) = agg.fold(&vb5);
                if let Some(c) = closed {
                    ctx.sink.close_bar(series, c);
                }
                ctx.sink.forming_bar(series, forming);
            }
            Some(Ok(SubscriptionItem::Notice(_) | SubscriptionItem::Gap(_))) => {} // advisory; stream stays open
            Some(Err(e)) => {
                ctx.ended("bars", &symbol, &e);
                break;
            }
            None => {
                // Bounded sleep: on a clean stream-end, next_timeout returns None instantly,
                // so a bare `None => {}` would busy-spin a core. Cap it at POLL.
                std::thread::sleep(POLL);
            }
        }
    }
}
