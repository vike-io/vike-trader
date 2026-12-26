//! The session thread's request port: the queries it serves, their replies, the serve loop and the handle that asks.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use vike_bridge_core::transport::ErrorKind;

use crate::account::quote_rate::PropertiesRead;
use crate::account::reads::SessionReads;
use crate::instrument::subscription::Failure;
use crate::refusals::{FaultFxcmSession, RefusalFxcmSubscribe};
use crate::transport::sys::FxcmError;

/// One reconcile query for the session thread to serve.
pub(super) enum Query {
    Orders,
    Trades,
    /// The open trades WITH their open time (`forex_connect_open_trades`): the fill report's stamp ([`with_open_times`]).
    OpenTrades,
    Balance,
    /// The login's system properties (the account's currency: decision 0183). Read-only, local.
    SystemProperties,
    /// The CURRENT Offers table (a conversion rate and a symbol's grid: decision 0183). Read-only.
    Offers,
    /// Make this instrument (`EUR/USD`) tradable on the login: the ONE write this session makes
    /// (`crate::instrument::subscription`; FXCM's `SetSubscriptionStatus`).
    Subscribe(String),
}

/// The session thread's reply to a [`Query`].
pub(super) enum Reply {
    /// A table snapshot JSON array string (Orders / Trades / Offers) or object (system properties).
    Json(String),
    /// The account balance (home-currency cash).
    Balance(f64),
    /// The installed shim exports no such read (it predates it): the entry point's name.
    Missing(&'static str),
    /// How a [`Query::Subscribe`] came out (the refusal carries FXCM's words).
    Subscribed(Result<(), Failure>),
    /// A [`Query::Offers`] the venue's library failed, TYPED so its kind (`crate::transport::sys::FxcmError::kind`)
    /// reaches a start's read (`Port`'s `offers_with_kind`); every other read answers its failure as text.
    Failed(FxcmError),
}

/// A query plus the oneshot channel the session thread answers on.
pub(super) struct Request {
    pub(super) query: Query,
    pub(super) reply: Sender<Result<Reply, String>>,
    /// When the asker stops waiting (`None` = it waits for the answer however long it takes: the reconcile
    /// worker's own passes). The session thread skips a request that is past it: nobody is listening, and
    /// serving it would spend a venue refresh on an answer that goes nowhere (a wedged-then-recovered thread
    /// would otherwise work through every ask that timed out meanwhile).
    pub(super) expires: Option<Instant>,
}

/// The session thread's request port: a sender that can be CLOSED from outside (so the registry's copy of
/// the port cannot keep the thread alive past the client's drop), and the [`SessionReads`] the facts lane
/// uses.
pub(super) struct Port {
    pub(super) tx: Mutex<Option<Sender<Request>>>,
}

impl Port {
    /// Send one query to the session thread and block for its reply. `Err` when the session thread is gone
    /// (login failed / no shim / dropped) or the port was closed. Waits however long the session takes: the
    /// login probe and the reconcile worker's passes, which have no deadline of their own. The gatewayhub's
    /// facts lane asks through [`Self::ask_within`].
    pub(super) fn query(&self, query: Query) -> Result<Reply, String> {
        self.ask(query, None).map_err(|(_, why)| why.to_string()).and_then(|answer| answer)
    }

    /// [`Self::query`] that gives up after `within` of the session thread not answering (the wedged-session
    /// case: it is mid-FFI-call and answers nothing), with the request marked expired so that thread skips it
    /// if it ever comes back to it. The deadline covers the WHOLE call: the queue behind earlier requests, the
    /// venue read and the reply. The OUTER `Err` is "nobody answered" (timeout, thread gone, port closed); the
    /// inner `Result` is the session's own answer, a failed read included: the two are different facts (a
    /// venue that says it cannot state something is not a session that said nothing).
    pub(super) fn ask_within(
        &self,
        query: Query,
        within: Duration,
    ) -> Result<Result<Reply, String>, FaultFxcmSession> {
        self.ask(query, Some(within)).map_err(|(_, why)| why)
    }

    /// [`Self::ask_within`] (`within` set) or [`Self::query`] (`None`), the outer `Err` with its kind:
    /// `ErrorKind::Timeout` for a session that did not answer in time (busy, or stuck in a call into the venue's
    /// library: a later ask can pass), `ErrorKind::Unknown` for one that is gone.
    pub(super) fn ask(
        &self,
        query: Query,
        within: Option<Duration>,
    ) -> Result<Result<Reply, String>, (ErrorKind, FaultFxcmSession)> {
        let gone = |why: FaultFxcmSession| (ErrorKind::Unknown, why);
        let by = within.map(|within| Instant::now() + within);
        // `None` only after `close`, i.e. inside `Drop`, where nothing can still be calling this through the
        // client; a registry caller racing the drop gets the same "gone" answer the send failure produces.
        let tx = self
            .tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| gone(FaultFxcmSession::ClientDropping))?;
        // one-shot: at most 1 message (the session thread's reply to this one query).
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send(Request { query, reply: reply_tx, expires: by })
            .map_err(|_| gone(FaultFxcmSession::ThreadGone))?;
        // The clone goes BEFORE the wait: a queued request is still served after the last sender is gone,
        // and a clone held through the wait would keep the session thread's `recv` open and make `Drop`'s
        // join wait on a caller that is itself waiting on the thread.
        drop(tx);
        let heard = match by {
            None => reply_rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(by) => reply_rx.recv_timeout(by.saturating_duration_since(Instant::now())),
        };
        match heard {
            Ok(answer) => Ok(answer),
            Err(RecvTimeoutError::Disconnected) => Err(gone(FaultFxcmSession::ReplyDropped)),
            Err(RecvTimeoutError::Timeout) => Err((
                ErrorKind::Timeout,
                FaultFxcmSession::Unanswered { seconds: within.map_or(0, |w| w.as_secs()) },
            )),
        }
    }

    /// Drop the sender: `run_session`'s `rx.recv()` then fails once the queue is empty and the thread leaves.
    pub(super) fn close(&self) {
        *self.tx.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// The text of a read the installed shim cannot do, naming the file and the remedy.
fn missing_export(symbol: &str) -> String {
    format!(
        "the shim this process opened ({}) exports no `{symbol}`; reinstall the shim built from this \
         release with `just fxcm-package <root> <shim>`",
        crate::sdk_shim_path()
            .map_or_else(|| "none".to_string(), crate::transport::loader::describe_shim_path)
    )
}

impl SessionReads for Port {
    fn system_properties(&self) -> PropertiesRead {
        match self
            .ask_within(Query::SystemProperties, crate::account::reads::SYSTEM_PROPERTIES_WAIT)
        {
            // Nobody answered: not the venue's silence, so nothing is assumed over it.
            Err(why) => PropertiesRead::Failed(why.to_string()),
            Ok(Ok(Reply::Json(json))) => PropertiesRead::Json(json),
            Ok(Ok(Reply::Missing(symbol))) => PropertiesRead::Unreadable(missing_export(symbol)),
            Ok(Ok(Reply::Balance(_) | Reply::Subscribed(_) | Reply::Failed(_))) => {
                PropertiesRead::Failed(
                    "fxcm reconcile: expected the system properties, got another answer"
                        .to_string(),
                )
            }
            // The session answered that the venue's library could not give them: the API cannot say.
            Ok(Err(why)) => PropertiesRead::Unreadable(why),
        }
    }

    fn offers(&self) -> Result<String, String> {
        self.offers_with_kind().map_err(|(_, why)| why)
    }

    /// A session that did not answer in time and a refresh FXCM did not answer inside the shim's wait
    /// (`crate::transport::sys::FxcmError::kind`) are `ErrorKind::Timeout`, which a start asks again; a session that is
    /// gone, a read the venue failed, a shim without the export and another answer are `ErrorKind::Unknown`.
    fn offers_with_kind(&self) -> Result<String, (ErrorKind, String)> {
        let unknown = |why: String| Err((ErrorKind::Unknown, why));
        let asked = self.ask(Query::Offers, Some(crate::account::reads::OFFERS_WAIT));
        match asked.map_err(|(kind, why)| (kind, why.to_string()))? {
            Ok(Reply::Json(json)) => Ok(json),
            Ok(Reply::Failed(error)) => Err((error.kind(), error.to_string())),
            Ok(Reply::Missing(symbol)) => unknown(missing_export(symbol)),
            Ok(Reply::Balance(_) | Reply::Subscribed(_)) => {
                unknown("fxcm reconcile: expected the Offers table, got another answer".into())
            }
            Err(why) => unknown(why),
        }
    }

    /// The Orders table the reconcile pass reads (`Query::Orders`), asked with a deadline: an operator's read.
    fn orders(&self) -> Result<String, String> {
        let asked = self.ask_within(Query::Orders, crate::account::reads::ORDERS_WAIT);
        match asked.map_err(|why| why.to_string())?? {
            Reply::Json(json) => Ok(json),
            Reply::Balance(_) | Reply::Missing(_) | Reply::Subscribed(_) | Reply::Failed(_) => {
                Err("fxcm reconcile: expected the Orders table, got another answer".into())
            }
        }
    }

    fn subscribe(&self, instrument: &str) -> Result<(), Failure> {
        // Nobody answering is not FXCM's refusal: the outcome is UNKNOWN, so it is transient.
        let unknown = |why: RefusalFxcmSubscribe| Failure { why, transient: true };
        let not_known = |said: String| {
            unknown(RefusalFxcmSubscribe::NotKnownToHaveApplied {
                instrument: instrument.to_string(),
                said,
            })
        };
        match self.ask_within(
            Query::Subscribe(instrument.to_string()),
            crate::account::reads::SUBSCRIBE_WAIT,
        ) {
            Err(why) => Err(not_known(why.to_string())),
            Ok(Err(why)) => Err(not_known(why)),
            Ok(Ok(Reply::Subscribed(result))) => result,
            Ok(Ok(_)) => Err(unknown(RefusalFxcmSubscribe::OtherAnswer)),
        }
    }
}
