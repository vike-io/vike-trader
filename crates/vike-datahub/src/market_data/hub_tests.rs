//! The pre-framed market-data frame against the reply it stands for.

use super::*;

/// A frame framed BORROWED (`MarketDataReply`) is byte for byte `Response::MarketData` of it, in every form: its name
/// in JSON, its code in msgpack (`vike_hub_protocol::wire_code`), so a client reads the one as the other.
#[test]
fn a_borrowed_frame_is_the_responses_bytes() {
    let frames = [
        MarketDataFrame::Heartbeat,
        MarketDataFrame::Trades {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            ticks: Vec::new(),
            sequence: 8,
        },
    ];
    for frame in frames {
        for codec in [BodyCodec::Json, BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
            let borrowed = frame_bytes(&frame, codec).expect("frames");
            let mut owned = encode_reply(codec, &Response::MarketData(Box::new(frame.clone())))
                .expect("encodes");
            let len = u32::try_from(owned.len() - 4).expect("fits");
            owned[..4].copy_from_slice(&len.to_be_bytes());
            assert_eq!(*borrowed, owned, "{frame:?} via {codec:?}");
        }
    }
}
