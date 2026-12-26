//! Shared fixtures: the seeded loopback datahubs, their bar/fill rows and the dead address.

use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::thread;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_datahub::serve;
use vike_marketdata::Bar;
use vike_model::{AssetClass, SymbolProperties};

// ─── the read half, against a REAL loopback datahub ─────────────────────────────────────────────

/// Epoch-ms per UTC day — the seeded fixture's step, so its three bars land on three distinct days
/// and the `DAYS` column has something to count.
pub(super) const DAY_MS: i64 = 86_400_000;

/// A bar for the seeded store. The prices are irrelevant; the TIMESTAMP is not — the coverage this
/// verb renders is folded from it.
pub(super) fn bar(ts: i64) -> Bar {
    vike_marketdata::test_support::distinct_ohlc_bar(ts, 10.0)
}

/// Bind an ephemeral loopback listener, seed an in-memory store with TWO series of DIFFERENT kinds
/// — a `bar` series (which sub-partitions by interval) and a `properties` series (which has none) —
/// and serve it on a detached thread.
///
/// Two kinds is the point rather than convenience: a listing that assumed one shape would render
/// the other wrongly, and a single-series fixture could not tell a real `interval` column from a
/// hardcoded one.
///
/// ⚠ **`properties` rather than `trade`, and that is a measurement rather than a taste.**
/// `HistoryStoreMemory::append_trades` is a NO-OP returning `Ok(0)` — the double holds no tick maps at
/// all — so a trade-seeded fixture reports a successful seed, enumerates ONE series, and leaves
/// every assertion below silently weaker than it reads. `HistoryStoreMemory::catalog` is the authority
/// for which kinds this double can actually enumerate; `properties` is one of them and, like every
/// tick-shaped kind, carries no interval, which is the property this fixture needs.
pub(super) fn spawn_seeded_datahub() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let store = HistoryStoreMemory::new();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &[bar(0), bar(DAY_MS), bar(2 * DAY_MS)],
            None,
        )
        .expect("seed bars");
    store
        .append_symbol_properties(
            SeriesOrigin::venue(Venue::Okx),
            "BTC-USDT",
            &[(DAY_MS, SymbolProperties::default())],
            None,
        )
        .expect("seed properties");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(store);
    thread::spawn(move || {
        let _ = serve(listener, store);
    });
    addr
}

/// A datahub over a store seeded to hold ALL THREE class outcomes at once — the fixture for
/// `--asset-class`, and a SECOND one rather than a widening of [`spawn_seeded_datahub`] because two of
/// this file's cases pin that store's series COUNT and a third instrument would break them for a
/// reason having nothing to do with what they test.
///
/// * `binance/BTCUSDT` — bars, and NO properties row anywhere. The `no-properties` verdict: nothing
///   has ever recorded an instrument grid for it.
/// * `bybit/BTCUSDT` — one properties row whose `asset_class` is `None`. The `unclassified`
///   verdict, and the signal this whole flag exists for: a producer recorded a grid and named no
///   class. `SymbolProperties::default()` genuinely leaves it `None`, so this is the real shape a
///   not-yet-wired venue writes rather than a mock of one.
/// * `okx/BTC-USDT-SWAP` — TWO properties rows, the earlier naming no class and the later naming
///   [`AssetClass::CryptoPerp`]. Two rather than one, so the case also proves the as-of rule: the
///   probe asks `properties_as_of` at `i64::MAX` and must come back with the LATER answer. A
///   single-row fixture would pass identically whether the code took the first or the last.
pub(super) fn spawn_class_probe_datahub() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let store = HistoryStoreMemory::new();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &[bar(0), bar(DAY_MS)],
            None,
        )
        .expect("seed bars");
    store
        .append_symbol_properties(
            SeriesOrigin::venue(Venue::Bybit),
            "BTCUSDT",
            &[(DAY_MS, SymbolProperties::default())],
            None,
        )
        .expect("seed a class-less grid");
    store
        .append_symbol_properties(
            SeriesOrigin::venue(Venue::Okx),
            "BTC-USDT-SWAP",
            &[
                (DAY_MS, SymbolProperties::default()),
                (
                    2 * DAY_MS,
                    SymbolProperties {
                        asset_class: Some(AssetClass::CryptoPerp),
                        ..SymbolProperties::default()
                    },
                ),
            ],
            None,
        )
        .expect("seed a classified grid");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(store);
    thread::spawn(move || {
        let _ = serve(listener, store);
    });
    addr
}

/// A loopback address nothing listens on, by construction: port 1 is below every ephemeral range, so
/// no test's listener can be handed it. A port bound and released can be, and was (run 34941165673:
/// the CLI reached another test's server on the port a case here had just let go of).
pub(super) const DEAD: &str = "127.0.0.1:1";

/// One fill for the SHARED-store fixture. The numbers are irrelevant; what matters is that the
/// row lands under `kind=exec_fill` at the SAME `(venue, symbol)` as the bars.
pub(super) fn fill(ts: i64) -> vike_data::ExecFillRow {
    vike_data::ExecFillRow {
        ts,
        trade_id: "t-1".to_string(),
        order_client_id: "c-1".to_string(),
        venue: "binance".to_string(),
        symbol: "BTCUSDT".to_string(),
        side: 1,
        qty: 1.0,
        px: 100.0,
        commission: 0.0,
        mark_price: None,
        liquidity_side: String::new(),
        commission_asset: String::new(),
        venue_order_id: None,
        account: None,
        position_side: None,
        corrects_trade_id: None,
        correction_seq: None,
        mount_id: None,
        received_ms: None,
        ownership: None,
        journal_sequence: None,
        journal_generation: None,
        quote_currency: None,
        account_per_quote: None,
    }
}

/// A datahub over a SHARED store — market data and this account's own activity under ONE
/// `(venue, symbol)`, which is the shape a real box has: the account plane writes beside the
/// market plane in the same tree.
///
/// A THIRD fixture rather than a widening of [`spawn_seeded_datahub`], for
/// [`spawn_class_probe_datahub`]'s stated reason: two of this file's cases pin that store's series
/// COUNT, and an extra series would break them for a reason having nothing to do with what they
/// test.
pub(super) fn spawn_shared_account_store_datahub() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let store = HistoryStoreMemory::new();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &[bar(0), bar(DAY_MS), bar(2 * DAY_MS)],
            None,
        )
        .expect("seed bars");
    store
        .append_exec_fills(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", &[fill(DAY_MS)], None)
        .expect("seed a fill");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(store);
    thread::spawn(move || {
        let _ = serve(listener, store);
    });
    addr
}

/// Every line of a `--format jsonl` stdout, as documents — and the assertion that each one IS one.
pub(super) fn jsonl_rows(text: &str) -> Vec<serde_json::Value> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            serde_json::from_str(l)
                .unwrap_or_else(|e| panic!("every jsonl line is one document ({e}): {l}"))
        })
        .collect()
}

/// Midnight UTC of `y-m-d`, in epoch-ms.
pub(super) fn utc_day(y: i64, m: u32, d: u32) -> i64 {
    vike_utility::calendar::days_from_civil(y, m, d) * DAY_MS
}
