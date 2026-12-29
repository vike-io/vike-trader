//! OANDA transactions stream — the delayed LIMIT/STOP fills the order-POST response can't
//! carry. `GET /v3/accounts/{acct}/transactions/stream` delivers one JSON transaction per line
//! (plus HEARTBEATs); `ORDER_FILL` → a fill, `ORDER_CANCEL` → a cancel. The decode is pure
//! ([`decode_transaction_events`]); the lane ([`stream_transactions`]) runs the chunked body on the shared
//! private-stream pump (`vike_bridge_core::websocket_session::user`'s `run_user`, the body read as lines), keeps its
//! own open (the floor, the GET, the `sinceid` backfill) and reports the pump's stream link, as every lane on the pump.
//!
//! The fill references the order by `orderID` (venue id) and echoes the order's
//! `clientExtensions.id` when set (vike sets it = order_client_id), so both ids are available.

use std::cell::{Cell, RefCell};
use std::io::BufReader;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use vike_bridge_core::exec_actor::submit_fence::SubmitFence;
use vike_bridge_core::transport::ErrorKind;
use vike_bridge_core::websocket_session::user::line_stream::{LineFraming, LineStream};
use vike_bridge_core::websocket_session::user::reconnect::RECONNECT_LOG;
use vike_bridge_core::websocket_session::user::stream_link::{
    VenueLinkStream, report_on_this_thread,
};
use vike_bridge_core::websocket_session::user::{
    USER_DATA_POLL, WebsocketSessionUserAuthenticationError, WebsocketSessionUserOpenOutcome,
    run_user,
};
use vike_execution::EventSender;
use vike_model::OrderClientId;
use vike_model::events::{CancelCause, Event, FillEvent, OrderCanceled, TradeId};
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;
use vike_venues::reconnect::ReconnectBackoff;
use vike_venues::venue_timings;

use crate::config::OandaConfig;
use crate::execution::funding::{FinancingLane, read_home_currency};
use crate::execution::submitted_symbols::settle;
use crate::reconcile::{AUTH_RETRY_PAUSES, read_past_401, require_array};
use crate::transport::OandaTransport;
use vike_bridge_core::per_symbol::OrderClientIdSymbols;
use vike_bridge_core::transport::http_error::VenueApiHttpError;

const VENUE: vike_model::Venue = vike_model::Venue::Oanda;

/// How many opens the venue may reject TERMINALLY, back to back, before this lane gives up, and the
/// count of 401s in a row from which the pump's stream link reads the stream down (the shared pump's rule: a refusal
/// the ladder's refusal wait still spares is a reopen, `ReconnectBackoff::refusal_spared`).
///
/// A bound rather than stop-on-first because a single rejection can be a momentary venue- or
/// edge-side answer, and a bound rather than none because a genuinely bad request answers
/// the same way forever: unbounded retry is what made this failure invisible. Counted since the
/// last SUCCESSFUL open, NOT since the last failure of any kind — a 500 interleaved between
/// rejections says nothing about them, and resetting on one would let `403, 500, 403, 500, …`
/// loop past the bound, which is the shape being closed.
///
/// ⚠ **A 401 never spends this budget's end.** OANDA answers it now and then to a token it accepts
/// (`crate::reconcile`'s module doc has the measurements, up to eight minutes in a row), so three
/// in a row, about two seconds apart, ended resting fills and venue-side cancels until a restart and
/// blamed the credentials for it. Past this many a 401 is asked again every [`REFUSED_REOPEN_EVERY`].
const MAX_TERMINAL_OPENS: u32 = 3;

/// The wait between opens once OANDA has refused [`MAX_TERMINAL_OPENS`] of them with a 401 in a row. A dead
/// token costs a few requests per wait for as long as the node runs; a fill during the gap arrives at most this
/// much later than the refusal's end, through the reopen's backfill.
const REFUSED_REOPEN_EVERY: Duration = Duration::from_secs(30);

/// The lane's waits on a 401; a loopback test passes them shortened.
#[derive(Debug, Clone, Copy)]
struct AuthWaits {
    /// Between opens, past the budget.
    reopen: Duration,
    /// Inside the backfill's read ([`read_past_401`]).
    read: [Duration; 2],
}

const AUTH_WAITS: AuthWaits = AuthWaits { reopen: REFUSED_REOPEN_EVERY, read: AUTH_RETRY_PAUSES };

/// The pump's waits between opens, by the one rule every private stream follows (owner ruling B-13), on this lane's
/// values: the exec row's FIXED wait (`initial` = `max`, so the ladder never grows and never needs to start over), and
/// from the [`MAX_TERMINAL_OPENS`]-th 401 in a row on, `waits.reopen` (the pump's `Refused` open, the ladder's
/// refusal wait). An open that works ends a run of 401s, and the 401s before the refusal wait are the ones the pump's
/// link reads as a reopen.
fn transactions_backoff(
    exec: venue_timings::VenueTimingsLane,
    waits: AuthWaits,
) -> ReconnectBackoff {
    ReconnectBackoff::from_row(&exec.reconnect())
        .with_refusal_wait(MAX_TERMINAL_OPENS, waits.reopen)
}

/// The client id a transaction carries, EMPTY when it carries none (a trade placed by hand): OANDA's `orderID` is a
/// venue id, never our client id, and an empty one is what names a fill as not ours, as the reconcile's fill report
/// says it (`crate::reconcile`'s `parse_fill_reports`; owner ruling D5).
fn order_client_id(v: &serde_json::Value) -> OrderClientId {
    v.pointer("/clientExtensions/id")
        .and_then(|c| c.as_str())
        .or_else(|| v.get("clientOrderID").and_then(|c| c.as_str()))
        .unwrap_or_default()
        .into()
}

/// Whether an `ORDER_CANCEL` is the cancel half of an order REPLACE: OANDA stamps the replaced order's
/// cancel with `replacedByOrderID` and the reason `CLIENT_REQUEST_REPLACED`. Either marks it; a
/// plain cancel carries neither.
///
/// ⚠ A replace done OUTSIDE this process (the OANDA web platform, another API client) is skipped the
/// same way, so the platform's order stays resting under its old terms and venue id until reconcile
/// reads the venue's open orders; the alternative, terminating a possibly still-resting order,
/// is the worse error for a replacement that keeps the client id.
pub(crate) fn is_replace_cancel(v: &serde_json::Value) -> bool {
    v.get("replacedByOrderID").is_some()
        || v.get("reason").and_then(|r| r.as_str()) == Some("CLIENT_REQUEST_REPLACED")
}

/// The cause of an `ORDER_CANCEL` in OANDA's `reason` word (v20's `OrderCancelReason`,
/// <https://developer.oanda.com/rest-live-v20/transaction-df/>, read 2026-12-13): the user's cancel, its lifetime run out
/// (a market order is fill-or-kill, so too little liquidity to fill it, or none inside its own `priceBound`, is its
/// lifetime's end), the margin check, a halted (or closed: `crate::execution`'s tests meet it on a closed market)
/// market or side of one, the venue's lock of the account, an exit order whose trade closed (a closing order with
/// nothing left to close, as bybit's `CancelByTpSlTsClear`); any other word is [`CancelCause::VenueUnknown`], said at
/// WARN with the order (`vike_bridge_core::event_map::unmapped_cancel_cause`), its words in that line alone.
/// `LINKED_TRADE_CLOSED`, `BOUNDS_VIOLATION`, the four `ACCOUNT_*LOCKED` words and the six side-halted words are the
/// enum's documented words, never met in a capture.
pub(crate) fn cancel_cause(reason: &str, order_client_id: OrderIdKey) -> CancelCause {
    match reason {
        "CLIENT_REQUEST" => CancelCause::User,
        "TIME_IN_FORCE_EXPIRED" | "INSUFFICIENT_LIQUIDITY" | "BOUNDS_VIOLATION" => {
            CancelCause::Expired
        }
        "INSUFFICIENT_MARGIN" => CancelCause::Margin,
        // The `*_HALTED` words: the side the fill (or its guaranteed stop's) would use is halted.
        "MARKET_HALTED"
        | "INSTRUMENT_BID_HALTED"
        | "INSTRUMENT_ASK_HALTED"
        | "STOP_LOSS_ON_FILL_GUARANTEED_BID_HALTED"
        | "STOP_LOSS_ON_FILL_GUARANTEED_ASK_HALTED"
        | "GUARANTEED_STOP_LOSS_ON_FILL_BID_HALTED"
        | "GUARANTEED_STOP_LOSS_ON_FILL_ASK_HALTED" => CancelCause::MarketHalted,
        "ACCOUNT_LOCKED"
        | "ACCOUNT_NEW_POSITIONS_LOCKED"
        | "ACCOUNT_ORDER_CREATION_LOCKED"
        | "ACCOUNT_ORDER_FILL_LOCKED" => CancelCause::VenueAdmin,
        "LINKED_TRADE_CLOSED" => CancelCause::ReduceOnly,
        // Unmapped, no cause names them: `INTERNAL_SERVER_ERROR` and `MIGRATION` say nothing of the order;
        // `POSITION_CLOSEOUT_FAILED` says a closeout fell short, not why; the `FIFO_VIOLATION*` words a US FIFO rule;
        // the `*_ALLOWED_EXCEEDED`, `POSITION_SIZE_EXCEEDED` and `ACCOUNT_POSITION_VALUE_LIMIT_EXCEEDED` words an
        // account's caps; `INSTRUMENT_*_REDUCE_ONLY` an instrument's close-only side (as ctrader's `TRADING_DISABLED`);
        // the other `*_ON_FILL_*` words, `LOSING_TAKE_PROFIT`, `HEDGING_GSLO_VIOLATION` and
        // `CLIENT_TRADE_ID_ALREADY_EXISTS` an invalid trade or exit order the fill would create.
        words => vike_bridge_core::event_map::unmapped_cancel_cause(
            vike_model::Venue::Oanda,
            words,
            order_client_id,
        ),
    }
}

/// Parse an `ORDER_FILL` transaction into its [`FillEvent`] under the order keyed `order_client_id` (the ONE fill parser
/// of the stream, which names the key of the order client id the transaction carries ([`order_client_id`]), and of the
/// order-POST and order-REPLACE replies, which name the request's, so a delayed fill and an inline fill build
/// identically).
///
/// `None` when the transaction carries no `id`. That field is OANDA's transaction id — unique and
/// monotonic per account, present on every v20 transaction — and it is this venue's ONLY per-fill
/// identity: `orderID` is shared by every fill of a multi-fill order, and `time` is not an identity
/// at all, so there is nothing here to synthesize a replay-stable id FROM. The honest answer is
/// therefore to refuse the frame rather than mint one.
///
/// ⚠ This used to read `s("id").unwrap_or_default()`, i.e. an absent `id` became `""` — and an empty
/// `trade_id` did not dedup badly, it SKIPPED `Engine`'s dedup entirely, so every
/// reconnect replay of that fill re-booked its commission and realized PnL. This venue replays by
/// design (the A3 `sinceid` backfill re-decodes the exact missed transactions through this very
/// function), so the id being real is what makes that backfill safe.
///
/// `None` too when the transaction states no usable `units` (finite, not zero) or no price above zero: `price`,
/// else `fullVWAP` (the v20 docs mark `OrderFillTransaction.price` deprecated). The engine drops only a non-finite
/// fill, so a defaulted 0 would open a position at price 0; the fill is refused instead, never priced by us.
pub(crate) fn fill_from_transaction(
    v: &serde_json::Value,
    order_client_id: OrderIdKey,
    symbols: &OrderClientIdSymbols,
) -> Option<FillEvent> {
    let s = |k: &str| v.get(k).and_then(|x| x.as_str());
    let number = |k: &str| s(k).and_then(|x| x.parse::<f64>().ok()).filter(|x| x.is_finite());
    let ts = crate::feed::decode::ts_ms(v);
    let units = number("units").filter(|u| *u != 0.0);
    let price = ["price", "fullVWAP"].into_iter().filter_map(number).find(|p| *p > 0.0);
    let commission = crate::execution::funding::fill_charges(v);
    let trade_id = match TradeId::new(s("id").unwrap_or_default()) {
        Ok(t) => t,
        Err(_) => {
            tracing::warn!(
                venue = VENUE.word(),
                order_client_id = ?order_client_id,
                "fill transaction carries no `id` — dropping the fill rather than folding an \
                 un-dedupable one (it would re-book on every replay of it)"
            );
            return None;
        }
    };
    let (Some(units), Some(price)) = (units, price) else {
        tracing::error!(
            venue = VENUE.word(),
            order_client_id = ?order_client_id,
            %trade_id,
            "fill transaction states no usable `units` or price (`price`, `fullVWAP`) — refusing the fill \
             rather than booking it at 0"
        );
        return None;
    };
    // The name the order was submitted under, else the instrument's user name (`EUR_USD` books as `EURUSD`).
    let symbol = symbols
        .symbol_of(order_client_id)
        .unwrap_or_else(|| crate::names::user_name_or_wire(s("instrument").unwrap_or_default()));
    Some(FillEvent {
        trade_id,
        order_client_id,
        venue: VENUE,
        symbol: symbol.into(),
        side: if units >= 0.0 { 1 } else { -1 },
        last_qty: units.abs(),
        last_price: price,
        commission,
        commission_asset: None,
        liquidity_side: String::new().into(),
        timestamp: ts,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    })
}

/// Decode one transaction-stream line into the vike events it implies. An `ORDER_FILL`
/// dual-publishes the bare [`Event::Fill`] (the Account folds it into position/PnL) AND the
/// [`Event::OrderFilled`] wrap (the order FSM applies it) — the same contract the crypto WS
/// mappers honor, so a live fill folds identically to a replayed one. `ORDER_CANCEL` → one
/// [`Event::OrderCanceled`], EXCEPT the cancel half of an order REPLACE (`replacedByOrderID`),
/// which ends nothing: the replacement keeps the client id. HEARTBEAT / echoes → empty.
///
/// A fill carries the symbol its order was SUBMITTED under (`symbols`, see `crate::execution::submitted_symbols`), the
/// instrument's user name when nobody recorded the order (`crate::names::user_name_or_wire`). The client id the line
/// carries is read into its key in `sessions`, the host's table (an id-less line is the empty key).
pub fn decode_transaction_events(
    v: &serde_json::Value,
    symbols: &OrderClientIdSymbols,
    sessions: &OrderSessions,
) -> Vec<Event> {
    let s = |k: &str| v.get(k).and_then(|x| x.as_str());
    let ts = crate::feed::decode::ts_ms(v);
    let order = || sessions.parse(order_client_id(v).as_str());
    match s("type") {
        Some("ORDER_FILL") => {
            // An id-less fill yields NO events at all — not a half-published pair. The bare Fill
            // and its wrap must stand or fall together (they are the Account's copy and the FSM's
            // copy of one execution), so a refused frame drops both.
            let order_client_id = order();
            let Some(fill) = fill_from_transaction(v, order_client_id, symbols) else {
                return Vec::new();
            };
            let ts = fill.timestamp;
            vike_bridge_core::terminal_events(order_client_id, fill, ts, true)
        }
        // The cancel half of an order REPLACE ends the REPLACED order, not the logical one: the
        // replacement carries the same client id (`crate::execution::build_replace_body`) and the
        // `OrderModified` from the replace reply is what the platform folds. Emitting it as an
        // `OrderCanceled` would terminate an order that is still resting.
        Some("ORDER_CANCEL") if is_replace_cancel(v) => Vec::new(),
        Some("ORDER_CANCEL") => {
            let (words, order_client_id) = (s("reason").unwrap_or_default(), order());
            vec![Event::OrderCanceled(OrderCanceled {
                order_client_id,
                timestamp: ts,
                error: None,
                cause: cancel_cause(words, order_client_id),
                filled_qty: None,
            })]
        }
        _ => Vec::new(), // HEARTBEAT, ORDER_CREATE echoes, etc.
    }
}

/// The transactions-stream agent, built by `crates/vike-transport/src/http.rs`'s `stream_agent` (no total
/// timeout, no redirect) for the same reason [`crate::feed`]'s is: a chunked GET cannot live under
/// `vike_transport::http::blocking_agent`'s global request timeout.
///
/// ⚠ **`StatusPolicy::Response` is this lane's own decision, stated here at its call** — the builder is shared,
/// each chunked-GET lane states its own status policy, and this one used
/// to differ: without it a 401/403 arrives as a transport ERROR indistinguishable from a dead
/// route, which is how a rejected open came to be retried forever with nothing logged. Non-2xx as
/// a RESPONSE is what lets [`open_failure_kind`] tell "the token is wrong" from "the network
/// blinked", and only the first of those is worth giving up on.
///
/// ⚠ **Three bounds, three different waits, all read from the exec lane of
/// `vike_venues::venue_timings::OANDA`** (the row carries each one's reason): `dial_timeout`
/// bounds the connect so a black-holed route can never hold the exec event lane for the OS's own
/// SYN ladder; `response_timeout` bounds the wait for the response HEAD, which is NOT the dial (the
/// two are both 10 s today and are separate facts); `idle_threshold` is `timeout_per_read`, the
/// bound on each read wait of the chunked body (4 missed ~5 s heartbeats), the same mechanism the
/// quote lane's agent in `crate::feed` uses.
///
/// ⚠ **The head wait is `timeout_recv_response`, the idle bound `timeout_per_read`, and
/// `timeout_recv_body` is NEVER set.** In ureq 3.5 each phase knob is a TOTAL budget for its own
/// phase and stops when the phase ends: `recv_response` bounds the wait for the head and never
/// reaches the body, while `recv_body` would cap the whole body and end a healthy stream that long
/// after its head. ureq 3.4.0 behaved the other way round (`recv_response` capped every body read at
/// `<head arrival> + recv_response`, and `recv_body` restarted per read), which is why this agent
/// spelled the head wait `timeout_send_request` until the 3.5 bump; in 3.5 `send_request` bounds only
/// the writing of the request head, so the head wait would fall to the per-read bound (`idle_threshold`,
/// which caps the read that waits for the head too) and fail as a per-read timeout after 20 s, not as
/// the head wait after 10 s.
///
/// `exec` is the exec lane of `vike_venues::venue_timings::OANDA` on every production path
/// ([`stream_transactions`]); a loopback test passes the row with its bounds shortened.
fn transactions_agent(exec: venue_timings::VenueTimingsLane) -> ureq::Agent {
    vike_transport::http::stream_agent(
        exec.dial_timeout(),
        Some(exec.response_timeout()),
        exec.idle_threshold(),
        vike_transport::http::StatusPolicy::Response,
    )
}

/// Classify one failed stream open into the SHARED taxonomy
/// (`vike_bridge_core::transport::ErrorKind`) rather than a vocabulary local to this venue:
/// `Some(status)` is the venue's own answer, `None` a pre-send transport failure (the `code == 0`
/// case that taxonomy already spells [`ErrorKind::Network`]).
///
/// The verdict this lane acts on is [`ErrorKind::is_terminal`] — "re-issuing as-is cannot help".
/// 401/403 → [`ErrorKind::Auth`] is terminal and bounded by [`MAX_TERMINAL_OPENS`]; 429/5xx and a
/// dead route are retryable and loop unchanged. An unmapped status falls to `Unknown`, which that
/// taxonomy makes terminal BY DESIGN — the safe posture is to stop and say so, never to spin.
fn open_failure_kind(status: Option<u16>) -> ErrorKind {
    match status {
        Some(s) => ErrorKind::from_http_status(s),
        None => ErrorKind::Network,
    }
}

/// Describe a failed stream open (either chunked-GET lane: this one and the pricing stream in
/// `crate::feed`) WITHOUT echoing the URL (it carries the account id). A non-2xx is surfaced BY
/// STATUS, a TIMEOUT by the bound that fired and the lane's configured value, and anything else stays the
/// generic transport line.
///
/// Why a timeout is its own sentence: on 2026-10-18 the OANDA practice stream hosts (behind Cloudflare)
/// answered about one open in three and left the rest without a response head until the wait ran out
/// (then an HTTP 520), and the journal said only "transport error on stream open", which hid the cause.
/// ureq 3.5 reports the head wait as `Timeout::RecvResponse` (`timeout_recv_response` is what both agents
/// set); `Connect` is the dial (TCP and TLS). Any other bound, the per-read idle bound's `PerRead` included,
/// is named as ureq names it.
/// `lane` is the row the agent was built from, so the number named is the bound that actually applied.
pub(crate) fn describe_dial_error(e: ureq::Error, lane: venue_timings::VenueTimingsLane) -> String {
    match e {
        ureq::Error::StatusCode(401) => {
            "HTTP 401 on stream open (OANDA says this now and then to a good token; if it lasts: bad or \
             expired token / wrong account)"
                .to_string()
        }
        ureq::Error::StatusCode(code) => {
            format!("HTTP {code} on stream open (401/403: bad or expired token / wrong account)")
        }
        ureq::Error::Timeout(ureq::Timeout::Connect) => format!(
            "no TCP connection within {} s (the OANDA stream host did not accept)",
            lane.dial_timeout().as_secs_f64()
        ),
        ureq::Error::Timeout(ureq::Timeout::RecvResponse) => format!(
            "no response head within {} s (the OANDA stream host did not answer)",
            lane.response_timeout().as_secs_f64()
        ),
        ureq::Error::Timeout(which) => format!("{which} timeout on stream open"),
        _ => "transport error on stream open".to_string(),
    }
}

/// Persistent transactions-stream driver: hold `GET /v3/accounts/{id}/transactions/stream`, decode
/// each line via [`decode_transaction_events`], and emit fills/cancels via `events` until `stop`.
/// Blocks — run on a dedicated thread. The lane runs on the shared private-stream pump
/// (`vike_bridge_core::websocket_session::user`'s `run_user`): the chunked body is a `LineStream` of newline-delimited
/// JSON, the pump reopens on [`transactions_backoff`]'s waits, and the open it calls is this
/// lane's: the floor, the GET and the backfill below. HEARTBEATs (~5s) keep the read loop ticking so `stop` is
/// honoured; a silently dead connection is bounded by the agent's `timeout_per_read` (the row's idle threshold), whose
/// expiry the line reader hands the pump as a timed-out read, so the idle watchdog ends the session and the pump
/// reopens. This thread reports the account's stream link (`report_on_this_thread`, by the route key `events`
/// carries), so the pump's reading and its `link_history` sessions are the lane's, as on every pump.
///
/// **A REJECTED open is bounded and audible.** Every failed open is said by the pump in [`describe_dial_error`]'s
/// words, on the one pace every private stream speaks a failure that holds at (owner ruling B-13); a retryable one
/// (429/5xx/unreachable, by [`open_failure_kind`]) backs off and loops as before, while [`MAX_TERMINAL_OPENS`]
/// consecutive terminal ones (a 403 or another status the taxonomy makes terminal) END the lane at `error!` (the
/// pump's `Auth` open). This function previously retried a
/// rejection forever with no log at all: the exec thread's REST path kept working, so MARKET orders
/// filled normally while every delayed LIMIT/STOP fill and every venue-side cancel silently stopped
/// arriving — a failure no test in this crate can see (its stream coverage is offline decode) and
/// no operator could either.
///
/// **A 401 keeps the lane** ([`MAX_TERMINAL_OPENS`]'s note): past the budget it says one `error!`, asks again every
/// [`REFUSED_REOPEN_EVERY`] and says one line when an open works. The 401s inside the budget read as a reopen on the
/// pump's stream link and the one that spends it as the stream down, like any other failed open, which `trade health`
/// reads.
///
/// **What the gap costs, for any lost stream, this one included.** Orders still go out on the REST path, and a MARKET
/// order's fill rides its reply. A resting order stays `Accepted`, which the stuck-order ladder (pre-ack orders only)
/// does not touch; its fill or cancel waits for the reopen's backfill below, and reconcile's own `sinceid` read names
/// it meanwhile (held under `quarantine`, and the engine's `trade_id` dedup absorbs the second copy). Neither dead-man
/// hears this lane: it discloses no `StreamStatus` and the transport's silence is the market lanes'.
///
/// Audit A3: the stream carries only transactions from connect-time and never replays, so a
/// terminal (fill/cancel) that lands while no stream is open is lost unless it is read back. So EVERY open, the first
/// too, backfills `GET /transactions/sinceid?id={floor}` — the EXACT missed transactions — before its first line,
/// through the SAME decode path, and the core's `trade_id`/FSM dedup absorbs the overlap with what the stream or an
/// order POST also delivered.
///
/// **The floor is the lane's own**, a local of this thread, so nothing else can move it:
/// - **Seeded once, from `GET /summary`'s `lastTransactionID`, before the first open**, so that open's backfill reads
///   what lands between the two. A heartbeat has no `id`, so the lines alone leave a lane that adopted an order with
///   no floor at all. A seed that fails is a failed open and is asked again before the next one: no line is read
///   without a floor (the line's id would become it, past the gap behind it). A fill before the first seed that
///   answers lies below the floor like a fill made while the node was down, and reconcile names it (a reconcile row,
///   held under `quarantine`).
/// - **Moved only by this lane's lines and by a backfill that answered.** Never by an order POST, whose
///   `lastTransactionID` can lie past a fill nobody read. `last_seen` is the EXEC path's watermark, the floor of an
///   ambiguous submit's scan (`crate::execution`'s `ensure_watermark`): the lane still advances it and never reads it.
/// - **A failed backfill is a failed open**: the response is dropped unread, the lane pauses and reopens, and the link
///   says the stream is down (a 401 inside the budget, a reopen). The cost, on purpose: during a REST outage the live
///   lines wait too, but no fill is skipped.
///
/// A REST read never ends the lane, whatever it answers: only a rejected stream open does, so a 401 keeps the slow
/// clock and anything else retries on the fixed pause.
pub(crate) fn stream_transactions(
    config: OandaConfig,
    events: EventSender,
    stop: Arc<AtomicBool>,
    last_seen: Arc<AtomicU64>,
    symbols: Arc<OrderClientIdSymbols>,
    fence: Arc<SubmitFence>,
    sessions: Arc<OrderSessions>,
) {
    stream_transactions_on(
        venue_timings::OANDA.exec(),
        AUTH_WAITS,
        config,
        events,
        stop,
        last_seen,
        symbols,
        fence,
        sessions,
    );
}

/// [`stream_transactions`] on the bounds of `exec` — the exec lane of `vike_venues::venue_timings::OANDA` from
/// [`stream_transactions`], its only production caller — and on `waits`; a loopback test passes them with the
/// bounds it waits out shortened, so it does not sit through the production seconds.
fn stream_transactions_on(
    exec: venue_timings::VenueTimingsLane,
    waits: AuthWaits,
    config: OandaConfig,
    events: EventSender,
    stop: Arc<AtomicBool>,
    last_seen: Arc<AtomicU64>,
    symbols: Arc<OrderClientIdSymbols>,
    fence: Arc<SubmitFence>,
    sessions: Arc<OrderSessions>,
) {
    let agent = transactions_agent(exec);
    let rest = OandaTransport::new(config.api_token.expose().clone()); // bounded (30s global) backfill transport
    let url =
        format!("{}/v3/accounts/{}/transactions/stream", config.stream_base, config.account_id);
    let bearer = format!("Bearer {}", config.api_token.expose());
    // The lane's floor, read and moved by the opens and moved by every line that carries an id (the pump reads the lines).
    let floor = Cell::new(None);
    // The cash a fill does not carry (`crate::execution::funding`): booked here and only here, once per transaction.
    let financing = RefCell::new(FinancingLane::default());
    let (mut terminal_opens, mut refused_opens) = (0_u32, 0_u32);
    let mut refusal_said = false;

    let open = || {
        // Before the open: its backfill then reads what lands between this answer and the stream.
        let known = floor.get().map_or_else(|| read_floor(&rest, &config, waits), Ok);
        floor.set(known.as_ref().ok().copied());
        let opened = match agent
            .get(&url)
            .header("Authorization", &bearer)
            .header("Accept-Datetime-Format", "UNIX")
            .call()
        {
            // `http_status_as_error(false)`: a rejection arrives HERE, as a response carrying its
            // status, so it is classified rather than blurred into the transport arm below.
            Ok(r) => {
                let status = r.status().as_u16();
                if (200..300).contains(&status) {
                    Ok(r)
                } else {
                    Err((Some(status), describe_dial_error(ureq::Error::StatusCode(status), exec)))
                }
            }
            // pre-send / connect / TLS / a head that never came: no status exists
            Err(e) => Err((None, describe_dial_error(e, exec))),
        };
        // A3 resync: the stream is already open (so nothing after it is missed); it counts as open once what lies
        // behind it is read, and the backfill + stream overlap is deduped by the core.
        let opened = opened.and_then(|response| {
            let since = known?;
            let gap = resync_gap(
                &rest,
                &config,
                &events,
                since,
                &last_seen,
                &symbols,
                &fence,
                &sessions,
                &mut financing.borrow_mut(),
                waits,
            )?;
            Ok((response, gap))
        });
        match opened {
            // The core went away during the backfill.
            Ok((_, ControlFlow::Break(()))) => WebsocketSessionUserOpenOutcome::Stopped,
            Ok((response, ControlFlow::Continue(read_to))) => {
                floor.set(floor.get().max(read_to));
                // The token works; any earlier rejection is not standing.
                (terminal_opens, refused_opens) = (0, 0);
                if std::mem::take(&mut refusal_said) {
                    tracing::warn!(
                        target: "vike_oanda::execution::user_data",
                        venue = VENUE.word(),
                        "transactions stream accepted again after the 401s; what the gap held has been read back"
                    );
                }
                WebsocketSessionUserOpenOutcome::Ready(LineStream::new(
                    BufReader::new(response.into_body().into_reader()),
                    LineFraming::NewlineDelimitedJson,
                ))
            }
            Err((status, cause)) => {
                let refused = status == Some(401);
                refused_opens += u32::from(refused);
                if refused
                    && refused_opens >= MAX_TERMINAL_OPENS
                    && !std::mem::replace(&mut refusal_said, true)
                {
                    // From this 401 on the pump waits the ladder's refusal wait, the slow clock.
                    tracing::error!(
                        target: "vike_oanda::execution::user_data",
                        venue = VENUE.word(),
                        attempts = refused_opens,
                        retry_s = waits.reopen.as_secs(),
                        "transactions stream (its open, or a read that open needs) still answered 401. OANDA says \
                         this now and then to a good \
                         token, so this lane keeps asking on the slow clock and says one line when it is back. \
                         Until then resting LIMIT/STOP fills and venue-side cancels wait (the reopen reads them \
                         back); orders still go out. If this lasts for hours, OANDA refuses this account's \
                         API_KEY or ACCOUNT_ID."
                    );
                }
                if !refused && open_failure_kind(status).is_terminal() {
                    terminal_opens += 1;
                    if terminal_opens >= MAX_TERMINAL_OPENS {
                        // ⚠ The asymmetry is the reason the pump's line is an `error!` and spells the consequence out:
                        // MARKET orders keep working (their fill rides the order POST reply), so the venue looks
                        // healthy from the exec thread while every resting LIMIT/STOP fill and every venue-side cancel
                        // stops arriving and the orders sit accepted forever.
                        return WebsocketSessionUserOpenOutcome::Auth(
                            WebsocketSessionUserAuthenticationError(format!(
                                "transactions-stream open REJECTED {terminal_opens} times in a row and not \
                                 retryable ({cause}) — giving up on this lane. Delayed LIMIT/STOP fills and \
                                 venue-side cancels will NOT arrive for the rest of this session; MARKET fills \
                                 are unaffected (they ride the order POST reply). Fix the account's OANDA \
                                 credentials (API_KEY / ACCOUNT_ID) and restart."
                            )),
                        );
                    }
                }
                if refused {
                    WebsocketSessionUserOpenOutcome::Refused(cause)
                } else {
                    WebsocketSessionUserOpenOutcome::Transport(cause)
                }
            }
        }
    };
    let decode = |v: &serde_json::Value| {
        crate::execution::note_max_id(&last_seen, v, "id"); // the exec path's watermark
        let id = v.get("id").and_then(|id| id.as_str()).and_then(|id| id.parse().ok());
        floor.set(floor.get().max(id));
        let mut evs = decode_transaction_events(v, &symbols, &sessions);
        evs.extend(financing.borrow_mut().events(v, &mut || read_home_currency(&rest, &config)));
        evs
    };
    let _span = tracing::info_span!("user_data_pump", venue = VENUE.word()).entered();
    // The account's stream link (a bare lane, which names no account, reports nothing): the pump writes its reading and
    // its `link_history` sessions there.
    report_on_this_thread(VenueLinkStream::of(&events));
    // No keepalive: the venue heartbeats and HTTP has no ping. No `on_reconnect`: every open reads its own gap back.
    // A refused key ends the pump with its `Auth` open, which the pump says at `error!`.
    let _ = run_user(
        open,
        decode,
        |event| publish(&events, &symbols, &fence, [event]).is_continue(),
        &stop,
        USER_DATA_POLL,
        transactions_backoff(exec, waits),
        None,
        || {},
        Some(exec.idle_threshold()),
        Some(RECONNECT_LOG),
    );
    report_on_this_thread(None);
}

/// Publish what this lane decoded, in order: the live line (one event at a time, as the pump emits it) and the A3
/// backfill alike. An event of an order whose submit the exec thread has not
/// answered yet is kept back (the shared [`SubmitFence::hold`], owner ruling B-17) and goes out behind the exec thread's own
/// events for it: OANDA writes a market order's `ORDER_FILL` before the POST's reply is read, and a
/// fill that reaches the engine ahead of the `OrderAccepted` meets a `Submitted` order, which the FSM
/// refuses (`closing_events_dropped_order_still_live`). `Break` when the core is gone.
fn publish(
    events: &EventSender,
    symbols: &OrderClientIdSymbols,
    fence: &SubmitFence,
    evs: impl IntoIterator<Item = Event>,
) -> ControlFlow<()> {
    for event in evs {
        // `settle` runs per event, as the event goes out: a held fill must not drop its order's
        // symbol before the exec thread's own copy of the fill has been labelled with it (the held
        // ones are settled by the exec thread's `enter_with` hook as the fence lets them go).
        let Some(event) = fence.hold(event) else { continue };
        settle(symbols, std::slice::from_ref(&event));
        if events.blocking_send(event).is_err() {
            return ControlFlow::Break(());
        }
    }
    ControlFlow::Continue(())
}

/// A failed open: the status to judge it by, and its description.
type OpenFailure = (Option<u16>, String);

/// A failed REST read of an open, in the open's terms. Only a 401 keeps its status, for the slow clock: everything
/// else reads as retryable, because only a rejected stream OPEN may end the lane ([`stream_transactions`]).
fn rest_failure(what: &str, e: &VenueApiHttpError) -> OpenFailure {
    ((e.status == 401).then_some(401), format!("{what}: {e}"))
}

/// The lane's floor: the account's last transaction now ([`stream_transactions`]). A 401 is asked again
/// ([`read_past_401`]), and a body that states no id is a failed read.
fn read_floor(
    rest: &OandaTransport,
    config: &OandaConfig,
    waits: AuthWaits,
) -> Result<u64, OpenFailure> {
    const WHAT: &str = "the read of the stream's floor";
    let path = format!("/v3/accounts/{}/summary", config.account_id);
    let v = read_past_401(rest, &config.rest_base, &path, "", WHAT, &waits.read)
        .map_err(|e| rest_failure(WHAT, &e))?;
    v.pointer("/account/lastTransactionID")
        .or_else(|| v.get("lastTransactionID"))
        .and_then(|id| id.as_str())
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| (None, format!("{WHAT}: OANDA answered without a lastTransactionID")))
        .inspect(|floor| {
            tracing::info!(
                target: "vike_oanda::execution::user_data",
                venue = VENUE.word(),
                floor,
                "transactions stream: every open reads back from this floor"
            );
        })
}

/// Backfill and replay what a stream open missed: `GET /transactions/sinceid?id={since}` (exclusive of `since`),
/// mapped through the live decode path. `Continue` carries the id the body reads up to, which the caller's floor moves
/// to; `Break` means the core went away mid-replay (caller stops). A 401 is asked again ([`read_past_401`]: the refusal
/// the stream just came out of can outlast its open), and any failed read is a failed open, a 200 with no
/// `transactions` array included: its `lastTransactionID` would move the floor past what it did not state.
fn resync_gap(
    rest: &OandaTransport,
    config: &OandaConfig,
    events: &EventSender,
    since: u64,
    last_seen: &Arc<AtomicU64>,
    symbols: &OrderClientIdSymbols,
    fence: &SubmitFence,
    sessions: &OrderSessions,
    financing: &mut FinancingLane,
    waits: AuthWaits,
) -> Result<ControlFlow<(), Option<u64>>, OpenFailure> {
    const WHAT: &str = "the read of what the stream missed";
    let path = format!("/v3/accounts/{}/transactions/sinceid", config.account_id);
    let query = format!("id={since}");
    let response = read_past_401(rest, &config.rest_base, &path, &query, WHAT, &waits.read)
        .map_err(|e| rest_failure(WHAT, &e))?;
    require_array(&response, "transactions", WHAT).map_err(|why| (None, why))?;
    let read_to = crate::execution::resync::max_transaction_id(&response);
    if let Some(max) = read_to {
        last_seen.fetch_max(max, Ordering::Relaxed);
    }
    let mut evs = crate::execution::resync::map_transactions_since(&response, symbols, sessions);
    // The gap's financing goes through the SAME lane as the live line, so a rollover the reopened
    // stream also delivered is booked once.
    for tx in response.get("transactions").and_then(|t| t.as_array()).into_iter().flatten() {
        evs.extend(financing.events(tx, &mut || read_home_currency(rest, config)));
    }
    if publish(events, symbols, fence, evs).is_break() {
        return Ok(ControlFlow::Break(()));
    }
    Ok(ControlFlow::Continue(read_to))
}

#[path = "user_data_tests.rs"]
#[cfg(test)]
mod user_data_tests;
