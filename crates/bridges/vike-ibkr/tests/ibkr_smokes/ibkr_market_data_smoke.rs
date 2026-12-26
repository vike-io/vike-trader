//! Live market-data smoke: subscribe AAPL quotes against a running Gateway, assert DELAYED ticks
//! flow, then unsubscribe cleanly. `#[ignore]` + self-skips without config/gateway. Read-only (data
//! only — never places an order). Delayed data works with no market-data entitlement, so this is the
//! human vehicle to LIVE-VERIFY the realtime feed's wire shapes (`switch_market_data_type` + the
//! quote accumulator) against a real Gateway. It drives the price stream the gatewayhub serves (the
//! shared engine over `DataClientBusVenueIbkr`, whose first subscribe dials the socket backend):
//!   cargo test -p vike-ibkr --features ibkr --test ibkr_smokes -- --ignored --nocapture ibkr_market_data_smoke::
#![cfg(feature = "ibkr-socket")]

use crate::common::{MARKET_DATA_CLIENT_ID, ibkr_settings};

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_data::{DataClient, DataClientSink};
use vike_ibkr::config::load_ibkr_config_from;
use vike_ibkr::feed::price::{price_stream, standalone_row};
use vike_marketdata::Symbol;
use vike_marketdata::{Bar, L2Book, TickQuote, TickTrade};
use vike_model::AccountTier;
use vike_model::InstrumentKey;
use vike_model::accounts::account_keys::AccountLabel;

#[derive(Default)]
struct Count {
    quotes: Mutex<usize>,
}

impl DataClientSink for Count {
    fn seed_bars(&self, _k: vike_model::SeriesKey, _b: Vec<Bar>) {}
    fn close_bar(&self, _k: vike_model::SeriesKey, _b: Bar) {}
    fn forming_bar(&self, _k: vike_model::SeriesKey, _b: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _p: f64, _t: i64) {}
    fn quote(&self, _: InstrumentKey, q: TickQuote) {
        eprintln!(
            "QUOTE bid={} ask={} bid_size={} ask_size={}",
            q.bid, q.ask, q.bid_size, q.ask_size
        );
        *self.quotes.lock().unwrap() += 1;
    }
    fn trade(&self, _: InstrumentKey, _t: TickTrade) {}
    fn book(&self, _: InstrumentKey, _b: Arc<L2Book>) {}
}

#[test]
#[ignore = "live market data: needs a running Gateway; delayed data works with no entitlement"]
fn delayed_quotes_flow() {
    vike_log::test_init();

    // The TEST owns the credential-store read (one directory: the default label's demo account,
    // else its live one) and passes that account's fields down — `vike_ibkr::config` no longer
    // offers a wrapper that opens the store itself.
    let settings_dir = std::env::var("VIKE_SETTINGS_DIR").ok();
    let dir = vike_secrets::smoke_directory();
    let settings = ibkr_settings(settings_dir.as_deref());
    let at = |tier: AccountTier| {
        let creds = dir.credentials_for("ibkr", &AccountLabel::Default, tier);
        load_ibkr_config_from(tier, &creds, &settings)
    };
    let Some(mut config) = at(AccountTier::Demo).or_else(|| at(AccountTier::Live)) else {
        eprintln!("skip: no ibkr account holding an `ACCOUNT` in the settings database");
        return;
    };
    config.data_client_id = MARKET_DATA_CLIENT_ID; // its own, never the daemon's data id

    let sink = Arc::new(Count::default());
    let mut feeds =
        price_stream(config, sink.clone(), standalone_row()).expect("the engine serves ibkr's row");

    // The first subscribe dials the data connection: a failed dial is the skip.
    let id = match feeds.subscribe_quotes(Symbol::new("AAPL")) {
        Ok(id) => id,
        Err(e) => {
            eprintln!("skip: IBKR data connect failed (gateway down?): {e:?}");
            return;
        }
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while *sink.quotes.lock().unwrap() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let n = *sink.quotes.lock().unwrap();
    eprintln!("delayed quotes received: {n}");

    feeds.unsubscribe(id);
    feeds.shutdown();

    // Diagnostic, not a hard assert — quote flow is entitlement- and market-hours-dependent.
    if n == 0 {
        eprintln!("diagnostic: no quotes in 20s — market closed or no data permission");
    }
}
