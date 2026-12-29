//! **The gatewayhub's grid detector reads an account's grids over its RUNNING exec session** (decision 0337's
//! periodic pass and its instant re-read): ONE `ProtoOASymbolByIdReq` for the symbols asked, on the socket the account
//! already trades on, never a session of its own. The one-shot listing session it used before cost a dial, an
//! application auth and an account auth on the trading account at every pass, against the venue's session and auth
//! limits.
//!
//! * **Only the symbols asked**, by the ids the socket's handshake map holds: no list request (the map already names
//!   them), and a name the map does not list has no grid (the session lists no such symbol).
//! * **The actor never waits for the answer** ([`GridReads`]): it writes the request under an envelope id of its own
//!   ([`GRID_READ_PREFIX`] and a number) and goes straight back to its frames and commands, so an order or a cancel
//!   written meanwhile leaves at once. The frame dispatch notes the answer on the map wherever it is read (the main
//!   loop or a round trip that buffered it: `crate::instrument::symbols::SymbolMap::note_read_answer`), and the actor
//!   matches it between two frames, by its envelope id, else by the ids it answers (a venue that echoed none). A
//!   waiting reduce order's positions read works the same way (`super::reconcile::PositionsReads`).
//! * **The asker waits on its own side** ([`read`], at most [`RATE_ASK_DEADLINE`], the bound the one-shot listing ran
//!   under). A read the venue refused, one whose socket died (a reconnect drops every read in flight) and one whose
//!   actor ended answer nothing, which the asker reads as [`RefusalCtraderCatalog::SessionUnanswered`].
//!
//! The exec start registers its actor here under the account's label ([`register`], called by
//! `crate::adapter::live_runtime_for_account`); a later start of the account replaces it. No session registered, or
//! one that has ended, is [`RefusalCtraderCatalog::SessionNotRunning`], and NOTHING is dialled: the pass skips the
//! venue and says so.
//!
//! shortcut: an ended session's sender stays registered until the account starts again (each read of it fails at
//! once, with no network); drop the entry on the exec client's drop if a process ever holds many stopped accounts.

use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use vike_model::SymbolProperties;
use vike_model::accounts::account_keys::AccountLabel;

use prost::Message;

use super::{ActorHandle, ConnectionCommand, RATE_ASK_DEADLINE, Reader, send};
use crate::instrument::names::wire_name;
use crate::instrument::symbols::SymbolMap;
use crate::refusals::{RefusalCtraderCatalog, RefusalCtraderName};
use crate::transport::proto::{
    ProtoMessage, ProtoOaLightSymbol, ProtoOaSymbol, ProtoOaSymbolByIdReq, ProtoOaSymbolByIdRes, pt,
};

/// The envelope id a grid read is written under, before its number (`rd-grid-7`): one of the actor's own reads
/// (`super::session::OWN_READ_PREFIX`), so neither its answer nor its refusal is taken for another request's
/// (`super::reconcile::read_reply`) or an order's (`super::inbound::on_inbound`).
pub(super) const GRID_READ_PREFIX: &str = "rd-grid-";

/// Each account's running exec session (its actor's command channel), by the label's text (`""`: the default).
static SESSIONS: Mutex<BTreeMap<String, mpsc::Sender<ConnectionCommand>>> =
    Mutex::new(BTreeMap::new());

fn sessions() -> MutexGuard<'static, BTreeMap<String, mpsc::Sender<ConnectionCommand>>> {
    SESSIONS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn key(account: &AccountLabel) -> String {
    account.text().unwrap_or_default().to_string()
}

/// **`handle`'s actor is `account`'s running exec session** from now on, in place of an earlier start's.
pub fn register(account: &AccountLabel, handle: &ActorHandle) {
    sessions().insert(key(account), handle.tx.clone());
}

/// **One read of an account's grids**: the symbols asked that the session lists now, by the broker's name.
#[derive(Debug, Clone, Default)]
pub struct SessionGrids(HashMap<String, SymbolProperties>);

impl SessionGrids {
    /// The grid of the USER name `user` (decision 0290: its kept row's broker name), `None` when the session lists no
    /// such symbol now.
    ///
    /// # Errors
    /// No kept row answers the name (the translator's words).
    pub fn of(&self, user: &str) -> Result<Option<SymbolProperties>, RefusalCtraderName> {
        Ok(self.0.get(&wire_name(user)?).copied())
    }
}

/// **`account`'s grids of the USER names `users`, read over its running exec session** (the module doc). A name no kept
/// row answers is not asked; [`SessionGrids::of`] refuses it in its own words.
///
/// # Errors
/// No running session of the account, or no answer within [`RATE_ASK_DEADLINE`]; nothing is dialled either way.
pub fn read(account: &AccountLabel, users: &[&str]) -> Result<SessionGrids, RefusalCtraderCatalog> {
    let shown = account.text().unwrap_or("default").to_string();
    let Some(tx) = sessions().get(&key(account)).cloned() else {
        return Err(RefusalCtraderCatalog::SessionNotRunning { account: shown });
    };
    let names = users.iter().filter_map(|user| wire_name(user).ok()).collect();
    let (reply, answer) = mpsc::channel();
    if tx.send(ConnectionCommand::ReadGrids { names, reply }).is_err() {
        return Err(RefusalCtraderCatalog::SessionNotRunning { account: shown });
    }
    match answer.recv_timeout(RATE_ASK_DEADLINE) {
        Ok(grids) => Ok(SessionGrids(grids.into_iter().collect())),
        // A dropped reply is a read the venue refused, or whose socket or actor ended meanwhile.
        Err(_) => Err(RefusalCtraderCatalog::SessionUnanswered {
            account: shown,
            waited_s: RATE_ASK_DEADLINE.as_secs(),
        }),
    }
}

/// One grid read written and not answered yet.
struct PendingGridRead {
    /// Its envelope id.
    id: String,
    /// The broker names asked, with their ids.
    asked: Vec<(String, i64)>,
    /// Its asker: the grid of each name the venue answered for, by the broker's name.
    reply: mpsc::Sender<Vec<(String, SymbolProperties)>>,
    /// Past this its asker has stopped waiting, and it is forgotten.
    until: Instant,
}

/// **The actor's grid reads in flight** (the module doc): written at once, matched when their answer is noted on the
/// map. Dropped with the socket (a reconnect starts a new set) and with the actor: every read still in flight then
/// answers nothing.
#[derive(Default)]
pub(super) struct GridReads {
    numbered: u64,
    in_flight: Vec<PendingGridRead>,
}

impl GridReads {
    /// **Write the read of `names` (broker names) on `reader` and go on**: ONE `ProtoOASymbolByIdReq` for the ids
    /// `symbols`, the socket's handshake map, holds; a name it does not list is not asked and has no grid. Nothing to
    /// ask is answered at once, with nothing. A write that failed drops `reply` (the next read finds the socket dead).
    pub(super) fn ask(
        &mut self,
        reader: &mut Reader,
        ctid: i64,
        symbols: &SymbolMap,
        names: Vec<String>,
        reply: mpsc::Sender<Vec<(String, SymbolProperties)>>,
    ) {
        let asked: Vec<(String, i64)> = names
            .into_iter()
            .filter_map(|name| symbols.id_of(&name).map(|id| (name, id)))
            .collect();
        if asked.is_empty() {
            let _ = reply.send(Vec::new());
            return;
        }
        self.numbered += 1;
        let id = format!("{GRID_READ_PREFIX}{}", self.numbered);
        let req = ProtoOaSymbolByIdReq {
            ctid_trader_account_id: ctid,
            symbol_id: asked.iter().map(|(_, id)| *id).collect(),
            ..Default::default()
        };
        if send(reader, pt::SYMBOL_BY_ID_REQ, &req, &id).is_ok() {
            let until = Instant::now() + RATE_ASK_DEADLINE;
            self.in_flight.push(PendingGridRead { id, asked, reply, until });
        }
    }

    /// **`msg`, a frame the dispatch noted on `symbols`, answers a read**: a `SYMBOL_BY_ID_RES` under a read's envelope
    /// id, else (one that echoed no read's id) the oldest read that asked every id it answers; or a refusal under a
    /// read's id, which drops the read (its asker reads no answer). Anything else is not this set's.
    pub(super) fn answer(&mut self, msg: &ProtoMessage, symbols: &SymbolMap) {
        let tagged = msg.client_msg_id.as_deref().filter(|id| id.starts_with(GRID_READ_PREFIX));
        let full = (msg.payload_type == pt::SYMBOL_BY_ID_RES)
            .then(|| ProtoOaSymbolByIdRes::decode(msg.payload.as_deref().unwrap_or(&[])).ok())
            .flatten()
            .map(|res| res.symbol);
        let at = match (msg.payload_type, tagged, &full) {
            (pt::SYMBOL_BY_ID_RES | pt::ERROR_RES, Some(id), _) => {
                self.in_flight.iter().position(|read| read.id == id)
            }
            (pt::SYMBOL_BY_ID_RES, None, Some(full)) if !full.is_empty() => {
                self.in_flight.iter().position(|read| {
                    full.iter().all(|s| read.asked.iter().any(|(_, asked)| *asked == s.symbol_id))
                })
            }
            _ => None,
        };
        let Some(at) = at else { return };
        let read = self.in_flight.remove(at);
        if let Some(full) = full {
            let _ = read.reply.send(grids_of(&read.asked, &full, symbols));
        }
    }

    /// A read past its asker's wait at `now` is forgotten.
    pub(super) fn expire(&mut self, now: Instant) {
        self.in_flight.retain(|read| read.until > now);
    }
}

/// The grid of each asked name the full records answer for, by the rule the catalog's rows are built by
/// (`crate::catalog::instruments_from_map`: `SymbolMap::risk_properties`), its asset class off `held`, the
/// handshake's map (a full record names no category). A name the records do not answer for has none.
fn grids_of(
    asked: &[(String, i64)],
    full: &[ProtoOaSymbol],
    held: &SymbolMap,
) -> Vec<(String, SymbolProperties)> {
    let light: Vec<ProtoOaLightSymbol> = asked
        .iter()
        .map(|(name, id)| ProtoOaLightSymbol {
            symbol_id: *id,
            symbol_name: Some(name.clone()),
            ..Default::default()
        })
        .collect();
    let fresh = SymbolMap::from_symbols(&light, full);
    asked
        .iter()
        .filter_map(|(name, id)| {
            fresh.volume_grid(*id)?;
            let mut grid = fresh.risk_properties(name)?;
            grid.asset_class = held.risk_properties(name).and_then(|held| held.asset_class);
            Some((name.clone(), grid))
        })
        .collect()
}

#[cfg(test)]
mod live_grids_tests {
    use std::sync::Arc;
    use std::time::Duration;

    use vike_execution::ExecutionClient;
    use vike_order_sessions::test_support::table;

    use super::*;
    use crate::test_support::{self, FakeCtrader, NoopSink, market_buy};
    use crate::transport::connection::{ConnectionConfig, connect_and_auth_execution};

    /// **Two passes' reads ride the account's ONE running session and dial nothing**: each is one
    /// `ProtoOASymbolByIdReq` for the names asked, on the socket the exec start authorized (no list read: the session's
    /// map names the ids), so the fake venue sees one login; a name the session does not list is not asked and has no
    /// grid; a session that has ended is refused, and nothing is dialled for it.
    #[test]
    fn two_passes_ride_the_running_session_and_dial_nothing() {
        let server = FakeCtrader::start_scripted();
        let config = ConnectionConfig::for_test(server.addr(), "cid", "secret", "token");
        let (events, _ingest) = vike_execution::event_channel(64);
        let handle =
            connect_and_auth_execution(config, Arc::new(NoopSink), events).expect("auth ok");
        let account = AccountLabel::parse("GRIDREAD").expect("a label");
        register(&account, &handle);
        for pass in 1..=2 {
            let grids = read(&account, &["EURUSD", "GBPUSD"])
                .unwrap_or_else(|why| panic!("pass {pass}: {why}"));
            let eurusd = grids.of("EURUSD").expect("a kept row").expect("listed by the session");
            assert_eq!(eurusd.tick_size, 1e-5, "pass {pass}: the broker's five digits");
            assert_eq!(grids.of("GBPUSD").expect("a kept row"), None, "pass {pass}: not listed");
        }
        // The handshake's own requests, then one by-id request per pass, all on the one connection: ONE login.
        assert_eq!(server.count_seen("SYMBOLS_LIST_REQ"), 1, "the session's map named the ids");
        assert_eq!(server.count_seen("SYMBOL_BY_ID_REQ"), 3);
        assert_eq!(server.count_seen("APPLICATION_AUTH_REQ"), 1, "no session opened for a read");
        assert_eq!(server.count_seen("ACCOUNT_AUTH_REQ"), 1, "no session opened for a read");

        drop(handle);
        assert_eq!(
            read(&account, &["EURUSD"]).map(|_| ()),
            Err(RefusalCtraderCatalog::SessionNotRunning { account: "GRIDREAD".to_string() })
        );
        assert_eq!(server.count_seen("APPLICATION_AUTH_REQ"), 1, "nothing dialled for a gone one");
    }

    /// **A grid read never holds an order back**: while the venue holds the read's answer, an order sent on the same
    /// session is written to the venue at once, before that answer; the answer, released, still reaches its asker
    /// (matched by the envelope id the venue echoed).
    #[test]
    fn an_order_is_written_at_once_while_a_grid_read_waits_for_its_answer() {
        let (server, hold) = FakeCtrader::start_holding_answers(pt::SYMBOL_BY_ID_REQ);
        let config = ConnectionConfig::for_test(server.addr(), "cid", "secret", "token");
        let (events, _ingest) = vike_execution::event_channel(64);
        let handle = connect_and_auth_execution(config, Arc::new(NoopSink), events.clone())
            .expect("auth ok");
        let account = AccountLabel::parse("GRIDHOLD").expect("a label");
        register(&account, &handle);
        let mut exec = test_support::execution_with_no_halt(
            handle,
            events,
            &std::env::temp_dir(),
            module_path!(),
        );
        let asking = std::thread::spawn(move || read(&account, &["EURUSD"]));
        server.wait_until_count_at_least("SYMBOL_BY_ID_REQ", 2, Duration::from_secs(5));

        exec.submit(&market_buy("c-grid-hold"), &table()).expect("submitted");
        server.wait_until_count_at_least("NEW_ORDER_REQ", 1, Duration::from_secs(2));
        assert!(!asking.is_finished(), "the grid read still waits for its held answer");

        hold.release();
        let grids = asking.join().expect("the asker ends").expect("answered");
        let eurusd = grids.of("EURUSD").expect("a kept row").expect("listed by the session");
        assert_eq!(eurusd.tick_size, 1e-5);
        assert_eq!(server.count_seen("SYMBOLS_LIST_REQ"), 1, "the session's map named the id");
    }
}
