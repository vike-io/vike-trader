//! The two small relays: the forwarder into the ring and the reconcile trigger.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use vike_execution::Ingest;
use vike_utility::mutex::lock;

use super::{AccountSession, event_key, link};

// ---- the two small relays ------------------------------------------------------------------------------

/// The forwarder: every event the adapter's pumps push is stamped into the ring in order.
pub(super) fn spawn_forwarder(
    mut next: impl FnMut() -> Option<Ingest> + Send + 'static,
    session: Arc<AccountSession>,
    reported: Arc<Mutex<Option<String>>>,
    learning: Arc<link::BridgeLearning>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name("gw-trade-events".into()).spawn(move || {
        while let Some(ingest) = next() {
            match ingest {
                // The event names its order by its key in this daemon's table, the one the bridge's start was handed
                // (`AdapterInputs::order_sessions`): nothing is parsed.
                Ingest::Event(event) => {
                    // The order client ids the bridge announces are what a hold is judged against (`link` module).
                    learning.note(&event, event_key(&event));
                    session.emit_event(event);
                }
                // The adapter disclosing its venue link (the IBKR bridge does both, W14c B). DOWN: the
                // supervisor tears the adapter down and rebuilds it, without waiting for a probe. UP: the
                // bridge has LEARNED the venue (its open orders are rebound, the day's executions
                // replayed), which releases a session held because a rebuilt bridge could not manage the
                // orders of the one before it. The daemon consumes both here and forwards neither: a core
                // would read them as a trade link to defer its watchdog for.
                Ingest::TradeLink(update) => {
                    if update.up {
                        learning.mark_learned();
                        session.bridge_learned(&learning);
                    } else {
                        let mut said = lock(&reported);
                        if said.is_none() {
                            *said = Some(format!(
                                "the {} bridge reported its venue link down",
                                session.account.venue
                            ));
                        }
                    }
                }
                other => {
                    let mut inner = lock(&session.inner);
                    if !inner.foreign_ingest_warned {
                        inner.foreign_ingest_warned = true;
                        tracing::warn!(
                            "TRADE-LINK: a venue adapter pushed an ingest that is not an execution event; it is not forwarded ({})",
                            ingest_name(&other)
                        );
                    }
                }
            }
        }
    })
}

fn ingest_name(ingest: &Ingest) -> &'static str {
    match ingest {
        Ingest::Event(_) => "Event",
        Ingest::GatewayEvent(_) => "GatewayEvent",
        Ingest::TradeLink(_) => "TradeLink",
        Ingest::TradingStatusFact(_) => "TradingStatusFact",
        Ingest::Command(_) => "Command",
        Ingest::Market => "Market",
        Ingest::BarSeed(_) => "BarSeed",
        Ingest::BarClose(_) => "BarClose",
        Ingest::CountBarClose { .. } => "CountBarClose",
        Ingest::CountBarSeed { .. } => "CountBarSeed",
        Ingest::Quote(_) => "Quote",
        Ingest::Trade(_) => "Trade",
        Ingest::Book(_) => "Book",
        Ingest::Watchdog => "Watchdog",
        Ingest::StreamStatus(_) => "StreamStatus",
        Ingest::Flow(_) => "Flow",
        Ingest::DataDelay(_) => "DataDelay",
        Ingest::FundingRate(_) => "FundingRate",
        Ingest::Accounts(_) => "Accounts",
        Ingest::MountReply(_) => "MountReply",
        Ingest::PerpMetricSeed(_) => "PerpMetricSeed",
        Ingest::BarFill(_) => "BarFill",
    }
}

/// The trigger relay: a bridge's reconcile trigger becomes a `ReconcileNow` for the attached client.
pub(super) fn spawn_trigger(
    rx: mpsc::Receiver<()>,
    session: Arc<AccountSession>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new().name("gw-trade-trigger".into()).spawn(move || {
        while rx.recv().is_ok() {
            session.reconcile_now("the venue adapter asked for a reconcile pass");
        }
    })
}
