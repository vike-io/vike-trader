//! A close that waited: the position read that cuts or refuses it, the write of a sized order, and the closes parked
//! until the venue answers.

use super::*;

/// One close this loop has written.
struct CloseOut {
    order_id: i32,
    symbol: String,
    side: i32,
    /// What had executed of it when this loop last looked, and when that last moved.
    executed: f64,
    executed_at: Option<Instant>,
}

/// **The closes this loop has written whose effect on the position read is not settled**: not ended on this connection, or
/// ended with an execution younger than [`ROW_SETTLE`]. A write to IB returns before the venue has seen the order, so the
/// position read just behind it still shows what it will close, and two closes side by side would each read the whole
/// position and flip it. Only a close counts: an order the core marked [`closes_at_once`].
#[derive(Default)]
pub(super) struct ClosesOut(Vec<CloseOut>);

impl ClosesOut {
    /// Keep the order just written when it is a close.
    fn note(&mut self, order_id: i32, req: &OrderRequest, mapper: &mut EventMapper) {
        if closes_at_once(req) {
            mapper.watch_executions(order_id);
            self.0.push(CloseOut {
                order_id,
                symbol: req.symbol.to_string(),
                side: req.side,
                executed: 0.0,
                executed_at: None,
            });
        }
    }

    /// Stamp what has executed since the last look (the mapper has no clock), and forget what is settled. Every pass.
    pub(super) fn observe(&mut self, mapper: &mut EventMapper, row_settle: Duration) {
        if self.0.is_empty() {
            return;
        }
        let now = Instant::now();
        self.0.retain_mut(|close| {
            let executed = mapper.executed(close.order_id);
            if executed > close.executed {
                close.executed = executed;
                close.executed_at = Some(now);
            }
            let settled = close.executed_at.is_none_or(|at| at + row_settle <= now);
            let keep = !settled || mapper.unexecuted(close.order_id).is_some();
            if !keep {
                mapper.unwatch_executions(close.order_id);
            }
            keep
        });
    }

    /// What may still come off a position read that was asked at `asked`, of the closes on `req`'s symbol and side: what has
    /// not executed, and what executed too recently to be sure the row shows it ([`ROW_SETTLE`]).
    fn still_out(
        &self,
        req: &OrderRequest,
        mapper: &EventMapper,
        asked: Instant,
        row_settle: Duration,
    ) -> f64 {
        self.0
            .iter()
            .filter(|close| close.symbol == req.symbol && close.side == req.side)
            .map(|close| {
                let in_row = close.executed_at.is_none_or(|at| at + row_settle <= asked);
                mapper.unexecuted(close.order_id).unwrap_or(0.0)
                    + if in_row { 0.0 } else { close.executed }
            })
            .sum()
    }
}

/// What [`size_late_close`] says of a close.
pub(super) enum CloseSize {
    /// Send it: as it is, or cut to this.
    Go(Option<f64>),
    /// A refusal, with nothing sent.
    Refuse(RefusalIbkrOrder),
    /// Its size depends on how a close still out ends, or on what the row does not show yet: ask again.
    Wait(String),
    /// The position could not be read, in these words: ask again, and read nothing more this round.
    NoRead(String),
}

/// **What the close `req`, which must read the position ([`ExecutionClientActorLateCloses`]), may carry.** What is still out ([`ClosesOut`]) is taken
/// off what the venue says it holds, the figure that cannot flip the position while a row lags less than [`ROW_SETTLE`]. When
/// that gives a smaller answer than the row alone the close waits ([`CloseSize::Wait`]) to see how those closes end, unless this
/// is its `last_try`: then the smaller answer stands. So a pending commission neither refuses nor cuts it, and it goes at once
/// when it fits either way.
///
/// ⚠ **A failed read never sends** ([`CloseSize::NoRead`]), where `late_close_size` lets a close go on the other venues. Their POST
/// answers: a venue that cannot answer a read mostly fails the POST as well, in words. IB's write is a bare write, which
/// returns `Ok` from the kernel buffer on the very socket that just failed to answer, so the order would go out when the
/// gateway wakes up, the closes behind it too, and nothing on the wire stops them opening the other way. It is asked again
/// ([`ParkedCloses`]), and past that refused, loudly, with the position still open. One loop serves both backends, so cpapi,
/// whose POST does answer, refuses too.
pub(super) fn size_late_close(
    req: &OrderRequest,
    contract: &crate::instrument::contract::IbkrContract,
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    closes_out: &mut ClosesOut,
    row_settle: Duration,
    last_try: bool,
) -> CloseSize {
    closes_out.observe(mapper, row_settle);
    // Before the read: the row is at best as young as the question.
    let asked = Instant::now();
    let held = match transport.held_position(contract) {
        Ok(held) if held.is_finite() => held,
        Ok(held) => return CloseSize::NoRead(format!("the position read as {held}")),
        Err(why) => return CloseSize::NoRead(why),
    };
    let out = closes_out.still_out(req, mapper, asked, row_settle);
    let sized = late_close_size(req, Ok(held + f64::from(req.side) * out)).map_err(|why| {
        if out > 0.0 {
            RefusalIbkrOrder::LateCloseWithOut { why, held, out }
        } else {
            RefusalIbkrOrder::LateClose { why }
        }
    });
    if !last_try && out > 0.0 && sized != Ok(None) && late_close_size(req, Ok(held)).is_ok() {
        return CloseSize::Wait(format!("held {held}, and {out} on its way decides its size"));
    }
    match sized {
        Ok(cut) => CloseSize::Go(cut),
        Err(why) => CloseSize::Refuse(why),
    }
}

/// Give `req` (`key` in the loop's table) an order id and write it, at `cut` when [`size_late_close`] cut it.
pub(super) fn write_order(
    req: &OrderRequest,
    key: OrderIdKey,
    contract: &crate::instrument::contract::IbkrContract,
    cut: Option<f64>,
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    events: &EventSender,
    closes_out: &mut ClosesOut,
) {
    // price_magnifier 1: bonds resolve theirs via contractDetails (Task
    // 9+). No magnifier scaling on the equity/forex/derivative paths.
    let sessions = mapper.ids().sessions();
    let spec = match cut {
        Some(qty) => {
            map_order_request(&OrderRequest { qty, ..req.clone() }, key, sessions, contract, 1)
        }
        None => map_order_request(req, key, sessions, contract, 1),
    };
    // A kind this bridge builds no IB order for is refused before an id is
    // spent or bound: it used to go out as MARKET.
    let spec = match spec {
        Ok(spec) => spec,
        Err(why) => {
            tracing::error!(
                order_client_id = %sessions.display(key),
                reason = %why,
                "ibkr: REFUSING submit — an order kind this bridge does not build"
            );
            let rejected = rejection(req, key, &why);
            let _ = events.blocking_send(Event::OrderRejected(rejected));
            return;
        }
    };
    let Some(order_id) = mapper.ids_mut().next_order_id() else {
        // The id space is spent: placing under a reused id would MODIFY a live
        // order. Refuse the intent instead, terminally.
        tracing::error!(
            order_client_id = %mapper.ids().sessions().display(key),
            "ibkr: REFUSING submit — this connection has no order id left"
        );
        refuse_unsent(events, req, key, &RefusalIbkrOrder::OrderIdsSpent);
        return;
    };
    mapper.ids_mut().bind(order_id, key);
    // Track as unacked: a refusal before the accept is this order's reject (an
    // accepted one ends as a cancel), and an id-less one can still be attributed here.
    // A cut close completes at its cut size, so its last fill is final.
    mapper.on_submit(order_id, cut.unwrap_or(req.qty));
    // The fills of this order carry THIS symbol, not the instrument IB echoes on
    // the execution (see `EventMapper::fill_symbol`).
    mapper.register_symbol_key(key, &req.symbol);
    closes_out.note(order_id, req, mapper);
    transport.place_order(order_id, &spec, contract);
}

/// Refuse the close `req` (`key` in the loop's table, `sessions`), terminally, with nothing sent.
pub(super) fn refuse_close(
    events: &EventSender,
    sessions: &OrderSessions,
    req: &OrderRequest,
    key: OrderIdKey,
    why: &RefusalIbkrOrder,
) {
    tracing::error!(
        order_client_id = %sessions.display(key),
        symbol = %req.symbol,
        reason = %why,
        "ibkr: REFUSING a close that waited"
    );
    refuse_unsent(events, req, key, why);
}

/// The refusal of a close that ends without ever being sized.
pub(super) fn never_sized(req: &OrderRequest, why: &str) -> RefusalIbkrOrder {
    RefusalIbkrOrder::NeverSized { why: why.to_string(), symbol: req.symbol.to_string() }
}

/// A close [`size_late_close`] could not size yet.
pub(super) struct ParkedClose {
    pub(super) req: Box<OrderRequest>,
    /// Its key in the loop's table.
    key: OrderIdKey,
    contract: crate::instrument::contract::IbkrContract,
    /// The last thing that stopped it.
    why: String,
    give_up_at: Instant,
}

/// **The closes waiting to be sized**, oldest first, asked about again every [`LoopTimes::close_retry`] by [`retry_parked`] for
/// [`LoopTimes::close_retry_for`] each. Kept here rather than waited for, so the loop keeps folding what the venue sends and
/// serving the commands behind them. Each ends in an event: written, refused, or refused at the shutdown.
#[derive(Default)]
pub(super) struct ParkedCloses {
    pub(super) list: Vec<ParkedClose>,
    next_try: Option<Instant>,
}

impl ParkedCloses {
    pub(super) fn park(
        &mut self,
        req: Box<OrderRequest>,
        key: OrderIdKey,
        sessions: &OrderSessions,
        contract: crate::instrument::contract::IbkrContract,
        why: String,
        times: &LoopTimes,
    ) {
        tracing::warn!(
            order_client_id = %sessions.display(key),
            symbol = %req.symbol,
            reason = %why,
            waits_s = times.close_retry_for.as_secs_f32(),
            "ibkr: a close that waited cannot be sized yet: it is NOT sent, and is asked about again"
        );
        let now = Instant::now();
        self.next_try.get_or_insert(now + times.close_retry);
        let give_up_at = now + times.close_retry_for;
        self.list.push(ParkedClose { req, key, contract, why, give_up_at });
    }

    pub(super) fn take(&mut self, key: OrderIdKey) -> Option<ParkedClose> {
        let at = self.list.iter().position(|close| close.key == key)?;
        Some(self.list.remove(at))
    }

    pub(super) fn refuse_all(&mut self, events: &EventSender, sessions: &OrderSessions, why: &str) {
        self.next_try = None;
        for close in std::mem::take(&mut self.list) {
            let why = never_sized(&close.req, &format!("{why}; before that: {}", close.why));
            refuse_close(events, sessions, &close.req, close.key, &why);
        }
    }
}

/// One round of [`ParkedCloses`], when one is due; a dead stream ends them at once, as nothing can answer any more. A gateway
/// that says it has no link, and a connection learning the venue again, could not take the order the answer sizes (a fresh
/// submit is refused for both), so they read nothing and the closes wait on.
pub(super) fn retry_parked(
    parked: &mut ParkedCloses,
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    events: &EventSender,
    closes_out: &mut ClosesOut,
    times: &LoopTimes,
) {
    let Some(due) = parked.next_try else { return };
    if let Some(reason) = mapper.ids().stream_death_reason() {
        let why = format!("the order-update stream is dead: {reason}");
        parked.refuse_all(events, mapper.ids().sessions(), &why);
        return;
    }
    if Instant::now() < due {
        return;
    }
    let mut no_read = if transport.server_link_broken() {
        Some("the gateway says it has no link to IBKR's servers".to_string())
    } else if mapper.orders_unknown() {
        Some("this connection is learning the venue's open orders again".to_string())
    } else {
        None
    };
    let mut waiting = Vec::new();
    for mut close in std::mem::take(&mut parked.list) {
        let last_try = Instant::now() >= close.give_up_at;
        let sized = match &no_read {
            Some(why) => CloseSize::Wait(why.clone()),
            None => size_late_close(
                &close.req,
                &close.contract,
                mapper,
                transport,
                closes_out,
                times.row_settle,
                last_try,
            ),
        };
        close.why = match sized {
            CloseSize::Go(cut) => {
                write_order(
                    &close.req,
                    close.key,
                    &close.contract,
                    cut,
                    mapper,
                    transport,
                    events,
                    closes_out,
                );
                continue;
            }
            CloseSize::Refuse(why) => {
                refuse_close(events, mapper.ids().sessions(), &close.req, close.key, &why);
                continue;
            }
            CloseSize::NoRead(why) => {
                no_read = Some(why.clone());
                why
            }
            CloseSize::Wait(why) => why,
        };
        if last_try {
            let why = never_sized(&close.req, &close.why);
            refuse_close(events, mapper.ids().sessions(), &close.req, close.key, &why);
        } else {
            waiting.push(close);
        }
    }
    parked.next_try = (!waiting.is_empty()).then(|| Instant::now() + times.close_retry);
    parked.list = waiting;
}
