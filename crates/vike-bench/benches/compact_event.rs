//! **One order event through the trade lease's compact form**: `encode_compact_down` then `decode_trade_down` of a
//! `TradeDown::Event`, the work the gatewayhub and the tradehub do together per event on a lease of one program
//! (`src/proto/compact.rs`'s module doc). The four hot events of an order (`OrderSubmitted`, `OrderAccepted`, `Fill`,
//! `OrderFilled`) in turn, for the account named on the command line. Each crosses as both hubs cross it: written
//! through the lease's `LeaseKeysOut` (the first one declares the order's row, taken in by the reader's `LeaseKeysIn`)
//! and read back through its `LeaseKeysIn`.
//!
//! The measure is an instruction count: run it under callgrind at `n` and at `0` events and divide the difference by
//! `n`, so the set-up both runs share drops out. It prints one line, a sum of the read-back sequences that keeps the
//! loop's work alive.
//!
//! ```sh
//! cargo bench -p vike-bench --bench compact_event -- 100000 bybit#DEMO
//! ```

use std::hint::black_box;
use std::sync::Arc;

use vike_gatewayhub_client::proto::{
    GATEWAY_TRADE_EVENT_FRAME_CEILING_BYTES, LeaseKeysIn, LeaseKeysOut, TradeDown,
    decode_trade_down, encode_compact_down,
};
use vike_model::accounts::account_keys::AccountRef;
use vike_model::events::{
    Event, FillEvent, LiquiditySide, OrderAccepted, OrderFilled, OrderSubmitted, PositionSide,
    TradeId,
};
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

fn fill(id: OrderIdKey) -> FillEvent {
    FillEvent {
        trade_id: TradeId::new("5233849823").expect("an id"),
        order_client_id: id,
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT.P".into(),
        side: 1,
        last_qty: 0.002,
        last_price: 65_972.8,
        commission: 0.052,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: LiquiditySide::Taker,
        timestamp: 1_784_710_420_755,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

/// The four events of one market order that fills at once, on `account`'s ring, the order `id`.
fn events(account: AccountRef, id: OrderIdKey) -> Vec<TradeDown> {
    let events = [
        Event::OrderSubmitted(OrderSubmitted { order_client_id: id, timestamp: 7 }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: id,
            venue_order_id: Some("8389765591357413651".into()),
            timestamp: 8,
        }),
        Event::Fill(fill(id)),
        Event::OrderFilled(OrderFilled { order_client_id: id, fill: fill(id), timestamp: 9 }),
    ];
    (1043..)
        .zip(events)
        .map(|(sequence, event)| TradeDown::Event {
            account,
            gateway_epoch: 0x5a3c_9e1f_77d2_4b10,
            sequence,
            timestamp_ms: 1_784_710_420_755,
            replayed: false,
            event,
        })
        .collect()
}

fn main() {
    // `cargo bench` appends `--bench`: every word that is not a flag is ours.
    let words: Vec<String> = std::env::args().skip(1).filter(|w| !w.starts_with("--")).collect();
    let n: usize = words.first().map_or(100_000, |w| w.parse().expect("a count of events"));
    let account = AccountRef::from_word(words.get(1).map_or("binance", String::as_str))
        .expect("an account key");
    // The table the events' orders are named in, the one both ends of a lease name them in.
    let sessions = Arc::new(OrderSessions::new());
    let frames = events(account, sessions.parse("S00A307k3x9q2m7d1p4CSSLR2"));
    let (out, keys) = (LeaseKeysOut::default(), LeaseKeysIn::default());
    let mut buffer = Vec::with_capacity(1024);
    let mut sum = 0u64;
    for i in 0..n {
        let frame = black_box(&frames[i % frames.len()]);
        buffer.clear();
        // The events are on the lease's own account, as on every real lease. A declaration goes straight to the
        // reader, so `buffer` holds the event alone.
        let compact = out
            .write_frame(
                &mut buffer,
                &sessions,
                |buffer| {
                    Ok(encode_compact_down(
                        buffer,
                        frame,
                        GATEWAY_TRADE_EVENT_FRAME_CEILING_BYTES,
                        black_box(account),
                    ))
                },
                |_, declared| keys.take(declared, &sessions),
            )
            .expect("declares");
        assert!(compact);
        let back =
            decode_trade_down(black_box(&buffer[4..]), black_box(Some(account)), &sessions, &keys)
                .expect("reads back");
        if let TradeDown::Event { sequence, .. } = back {
            sum = sum.wrapping_add(sequence);
        }
    }
    println!("compact_event events={n} account={account} sum={sum}");
}
