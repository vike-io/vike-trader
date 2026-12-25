# vike-marketdata

The market-data vocabulary: the plain value types a market feed produces — candles, ticks, order books,
derivatives feed values, option chains — and the small arithmetic that turns one into another.
Pure Rust, one dependency (`serde`), no `unsafe`.

It is the input type of [`vike-indicators`](https://crates.io/crates/vike-indicators) (every indicator
reads a `Bar`), and it works on its own wherever you need a shared, serializable shape for market data.

```toml
[dependencies]
vike-marketdata = "0.1"
```

## What is in it

| Module | What it holds |
|---|---|
| `Bar` | One OHLCV candle: `timestamp` (epoch ms, UTC, the bar's open), open/high/low/close/volume, plus optional funding, bid, ask and symbol. `Bar::ohlcv(..)` builds the plain case. |
| `TickQuote`, `TickTrade` | One best-bid/ask update and one trade, with an optional receive timestamp for latency replay. |
| `Symbol` | The interned instrument name a bar or tick carries: 8 bytes, `Copy`, compared and hashed by its text, serialized as that text. `Symbol::new("BTCUSDT")`; `Symbol::default()` is empty. |
| `BarConsolidator`, `consolidate_trades`, `consolidate_quotes` | Ticks to bars, and bars to coarser bars (1m to 1h). A window closes only when a strictly later one starts, so a jittery live feed can never step backwards in time. |
| `TradeCountFold` | Trades to bars of every `n` trades (`"60t"`), counted continuously from an ordinal the caller gives; each bar's close (its `n`th trade's time) comes beside it. Streaming, or over a slice with `TradeCountFold::from_trades`. |
| `L2Book`, `L2BookUpdate` | A level-2 order book and the delta payload that updates it, with sequence-gap handling and walk-the-book price estimators. |
| `feed` values | Mark price, index price, funding rate, open interest, liquidation, volatility-index tick. |
| Option types | `OptionKind`, `OptionTicker` and the option-chain snapshot types (`OptionChain`, `OptionChainExpiry`, `OptionChainStrike`, `OptionQuote`). |
| `aggressor` | Which side of a trade crossed the spread (`TickAggressor`, `classify`, `signed`), and the tick rule that estimates it from prices alone (`tick_rule`). |
| `interval` | Bar intervals: `BarInterval::from_word("5m")` (the typed interval: exact, `Copy`, serialized as its word), `interval_ms("5m")`, `bar_step_ms("5m")` (a positive width or `None`), `count_of("60t")` (a trade count, never a width), `KLINE_MENU`. |

## Example

```rust
use vike_marketdata::{consolidate_trades, Bar, Symbol, TickTrade};

// Three trades, folded into 60-second candles.
let trade = |timestamp: i64, price: f64, size: f64| TickTrade {
    timestamp,
    local_timestamp: 0,
    price,
    size,
    is_buyer_maker: false,
    symbol: Symbol::default(),
};
let ticks = [trade(1_000, 100.0, 1.0), trade(31_000, 101.0, 2.0), trade(61_000, 99.5, 1.0)];
let bars: Vec<Bar> = consolidate_trades(&ticks, 60_000);

// Or build a candle by hand:
let bar = Bar::ohlcv(0, 100.0, 101.5, 99.0, 100.8, 1250.0);
assert_eq!(bar.close, 100.8);
```

## Compatibility

- The types derive `Serialize` and `Deserialize`. Fields added after the first release carry
  `#[serde(default)]`, so older payloads keep deserializing.
- This is a `0.x` crate: the API can change between minor versions.

## License

FSL-1.1-ALv2 (Functional Source License, converting to Apache-2.0 two years after each release).
See the `license` field in `Cargo.toml` and the license file in the repository.
