//! Pure, header-name-driven Tardis CSV parsers (no I/O — fixture-tested). Tardis timestamps are
//! microseconds (`/US_PER_MS` → ms). Trades `side` is `buy`/`sell` (sell taker ⇒ buyer is maker).
//! `incremental_book_L2` rows are single-level: `is_snapshot` ⇒ Snapshot else Delta; `side` bid/ask
//! routes the level; `amount` is the absolute size (0 = level removed). A monotonic per-symbol `seq`
//! is assigned in file order so `scan_book_updates` reproduces file order.

use vike_marketdata::{L2BookLevel, L2BookUpdate, L2BookUpdateKind, TickQuote, TickTrade};

use crate::csvutil::{Header, f64_of, header_and_rows, split_line, ts_ms as csv_ts_ms};

pub const US_PER_MS: i64 = 1_000;

/// µs column → ms (the shared [`crate::csvutil::ts_ms`] with Tardis's `US_PER_MS` divisor).
fn ts_ms(row: &[&str], h: &Header, name: &str) -> Option<i64> {
    csv_ts_ms(row, h, name, US_PER_MS)
}

/// The first `exchange` cell of a day's file that is not `exchange`, or `None` when every row names it (a file
/// with no `exchange` column names none). Tardis states each row's exchange id: the ingest keeps it as the proof
/// that the file is the exchange whose market leaf it is written into.
pub fn foreign_exchange(csv: &str, exchange: &str) -> Option<String> {
    let (h, rows) = header_and_rows(csv)?;
    rows.map(split_line)
        .find_map(|row| h.get(&row, "exchange").filter(|e| *e != exchange).map(str::to_string))
}

pub fn parse_trades(csv: &str) -> Vec<TickTrade> {
    let Some((h, rows)) = header_and_rows(csv) else { return Vec::new() };
    let mut out = Vec::new();
    for line in rows {
        let row = split_line(line);
        let (Some(ts), Some(price), Some(size)) =
            (ts_ms(&row, &h, "timestamp"), f64_of(&row, &h, "price"), f64_of(&row, &h, "amount"))
        else {
            continue;
        };
        out.push(TickTrade {
            timestamp: ts,
            local_timestamp: ts_ms(&row, &h, "local_timestamp").unwrap_or(0),
            price,
            size,
            is_buyer_maker: h.get(&row, "side") == Some("sell"),
            symbol: h.get(&row, "symbol").unwrap_or("").into(),
        });
    }
    out
}

pub fn parse_quotes(csv: &str) -> Vec<TickQuote> {
    let Some((h, rows)) = header_and_rows(csv) else { return Vec::new() };
    let mut out = Vec::new();
    for line in rows {
        let row = split_line(line);
        let (Some(ts), Some(bid), Some(ask)) = (
            ts_ms(&row, &h, "timestamp"),
            f64_of(&row, &h, "bid_price"),
            f64_of(&row, &h, "ask_price"),
        ) else {
            continue;
        };
        out.push(TickQuote {
            timestamp: ts,
            local_timestamp: ts_ms(&row, &h, "local_timestamp").unwrap_or(0),
            bid,
            ask,
            bid_size: f64_of(&row, &h, "bid_amount").unwrap_or(0.0),
            ask_size: f64_of(&row, &h, "ask_amount").unwrap_or(0.0),
            symbol: h.get(&row, "symbol").unwrap_or("").into(),
        });
    }
    out
}

pub fn parse_book_l2(csv: &str) -> Vec<L2BookUpdate> {
    let Some((h, rows)) = header_and_rows(csv) else { return Vec::new() };
    let mut out = Vec::new();
    let mut seq: u64 = 0;
    for line in rows {
        let row = split_line(line);
        let (Some(ts), Some(price), Some(amount), Some(side)) = (
            ts_ms(&row, &h, "timestamp"),
            f64_of(&row, &h, "price"),
            f64_of(&row, &h, "amount"),
            h.get(&row, "side"),
        ) else {
            continue;
        };
        let level = L2BookLevel { price, qty: amount };
        let (bids, asks) =
            if side == "bid" { (vec![level], Vec::new()) } else { (Vec::new(), vec![level]) };
        let kind = if h.get(&row, "is_snapshot") == Some("true") {
            L2BookUpdateKind::Snapshot
        } else {
            L2BookUpdateKind::Delta
        };
        out.push(L2BookUpdate {
            timestamp: ts,
            local_timestamp: ts_ms(&row, &h, "local_timestamp").unwrap_or(0),
            sequence: seq,
            kind,
            tick_size: 0.0,
            bids,
            asks,
            symbol: h.get(&row, "symbol").unwrap_or("").into(),
        });
        seq += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trades_us_to_ms_and_maker_flag() {
        let csv = "exchange,symbol,timestamp,local_timestamp,id,side,price,amount\n\
                   deribit,BTC-PERPETUAL,1700000000123456,1700000000200000,42,sell,35000.5,3\n";
        let t = parse_trades(csv);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].timestamp, 1_700_000_000_123, "µs → ms (truncating)");
        assert_eq!(t[0].local_timestamp, 1_700_000_000_200);
        assert!((t[0].price - 35000.5).abs() < 1e-9);
        assert!((t[0].size - 3.0).abs() < 1e-9);
        assert!(t[0].is_buyer_maker, "sell taker → buyer is maker");
        assert_eq!(t[0].symbol, "BTC-PERPETUAL");
    }

    #[test]
    fn quotes_maps_bbo() {
        let csv = "exchange,symbol,timestamp,local_timestamp,ask_amount,ask_price,bid_price,bid_amount\n\
                   deribit,BTC-PERPETUAL,1700000000000000,1700000000050000,5,35001,34999,3\n";
        let q = parse_quotes(csv);
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].timestamp, 1_700_000_000_000);
        assert!((q[0].bid - 34999.0).abs() < 1e-9);
        assert!((q[0].ask - 35001.0).abs() < 1e-9);
        assert!((q[0].bid_size - 3.0).abs() < 1e-9);
        assert!((q[0].ask_size - 5.0).abs() < 1e-9);
        assert_eq!(q[0].symbol, "BTC-PERPETUAL");
    }

    #[test]
    fn book_l2_snapshot_delta_side_and_removal() {
        let csv = "exchange,symbol,timestamp,local_timestamp,is_snapshot,side,price,amount\n\
                   deribit,BTC-PERPETUAL,1700000000000000,1700000000000001,true,bid,34999,10\n\
                   deribit,BTC-PERPETUAL,1700000000001000,1700000000001002,false,ask,35001,0\n";
        let b = parse_book_l2(csv);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].kind, L2BookUpdateKind::Snapshot);
        assert_eq!(b[0].bids, vec![L2BookLevel::new(34999.0, 10.0)]);
        assert_eq!(b[0].asks, vec![]);
        assert_eq!(b[0].sequence, 0);
        assert_eq!(b[1].kind, L2BookUpdateKind::Delta);
        assert_eq!(
            b[1].asks,
            vec![L2BookLevel::new(35001.0, 0.0)],
            "amount 0 = level removed (kept as size 0)"
        );
        assert_eq!(b[1].bids, vec![]);
        assert_eq!(b[1].sequence, 1, "monotonic per-symbol seq in file order");
    }

    #[test]
    fn empty_csv_is_empty() {
        assert!(parse_trades("").is_empty());
        assert!(parse_book_l2("exchange,symbol\n").is_empty());
    }
}
