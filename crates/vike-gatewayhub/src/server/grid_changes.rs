//! **The `grid_changes` class** (decision 0337): the trade lane's grid detector
//! (`crate::trade::adapters::grid_watch`) hands the datahub every difference it saw, and the datahub answers each one it
//! recorded. The wire is `vike_gatewayhub_client::proto`'s (`proto/grid.rs`'s module doc).
//!
//! `GridChangesOpen` is a MODE SWITCH like `OptionsFeedOpen`: after the `GridChangesOpened` reply this connection's thread
//! writes [`GridChangesDown`] and reads [`GridChangesUp`] until the client goes, the daemon stops or a frame does not
//! decode. Served by a daemon whose trade lane is mounted (the detector is the lane's); a lane that lends no grid opens
//! the class and sends heartbeats only.
//!
//! * **Every unrecorded difference is sent on a new stream**, then each new one (or a symbol's newer one) within
//!   [`TICK`]; a [`GridRecorded`](vike_gatewayhub_client::proto::GridRecorded) read from the client ends its symbol's
//!   superseded window (`GridCells::recorded`).
//! * **Liveness**: a `Heartbeat` after the stated period of silence, the write timeout for a peer that stopped reading.

use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_gatewayhub_client::proto::{
    FEATURE_GATEWAY_GRID_CHANGES, GATEWAY_DOWN_FRAME_CEILING_BYTES, GATEWAY_UP_FRAME_CEILING_BYTES,
    GridChangesDown, GridChangesUp, Response,
};
use vike_market_stream::frame::{StreamFrameReady, read_capped, wait_readable, write_capped_in};

use super::features::not_served;
use super::shared::{Connection, ServerAfter, refuse};

/// How often the loop looks for a new difference and at the stop flag while the client says nothing.
pub const TICK: Duration = Duration::from_millis(200);

/// `GridChangesOpen`: refuse (no trade lane is mounted), or open the class and run it to its end.
pub fn serve(conn: &mut Connection) -> ServerAfter {
    let Some(trade) = conn.shared.trade.clone() else {
        return refuse(conn, not_served("GridChangesOpen", FEATURE_GATEWAY_GRID_CHANGES));
    };
    run(conn, trade.grid_cells().as_ref())
}

fn run(
    conn: &mut Connection,
    grids: Option<&Arc<crate::trade::adapters::grid_cells::GridCells>>,
) -> ServerAfter {
    let heartbeat = conn.shared.config.timings.stream_heartbeat;
    let opened = Response::GridChangesOpened {
        heartbeat_ms: u64::try_from(heartbeat.as_millis()).unwrap_or(u64::MAX),
    };
    if conn.reply(&opened).is_err() {
        return ServerAfter::Close;
    }
    tracing::info!(peer = ?conn.peer, "vike-gatewayhub grid changes: opened");
    let codec = conn.codec;
    let (mut sent, mut last_write) = (0u64, Instant::now());
    loop {
        if conn.control.is_stopping() {
            break;
        }
        let mut wrote = false;
        for (seq, change) in grids.map(|g| g.unrecorded(sent)).unwrap_or_default() {
            let frame = GridChangesDown::Change(Box::new(change));
            if write_capped_in(&mut conn.stream, codec, &frame, GATEWAY_DOWN_FRAME_CEILING_BYTES)
                .is_err()
            {
                return ServerAfter::Close;
            }
            (sent, wrote) = (seq, true);
        }
        if wrote {
            last_write = Instant::now();
        } else if last_write.elapsed() >= heartbeat {
            let beat = GridChangesDown::Heartbeat;
            if write_capped_in(&mut conn.stream, codec, &beat, GATEWAY_DOWN_FRAME_CEILING_BYTES)
                .is_err()
            {
                break;
            }
            last_write = Instant::now();
        }
        match wait_readable(&conn.stream, TICK) {
            Ok(StreamFrameReady::Timeout) => {}
            Ok(StreamFrameReady::Data) => {
                match read_capped::<_, GridChangesUp>(
                    &mut conn.stream,
                    GATEWAY_UP_FRAME_CEILING_BYTES,
                ) {
                    Ok(GridChangesUp::Recorded(recorded)) => {
                        if let Some(grids) = grids {
                            grids.recorded(&recorded);
                        }
                    }
                    Err(e) => {
                        tracing::warn!(peer = ?conn.peer, error = %e, "vike-gatewayhub grid changes: a frame did not read; closing");
                        break;
                    }
                }
            }
            Ok(StreamFrameReady::Eof) | Err(_) => break,
        }
    }
    tracing::info!(peer = ?conn.peer, "vike-gatewayhub grid changes: closed");
    ServerAfter::Close
}
