//! The `FakeCtrader` handle: one constructor per scripted venue behaviour, and its serve entry points.

use std::collections::HashSet;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::transport::proto::{ProtoOaTradeSide, pt};

use super::answer_hold_script::{AnswerHold, spawn_answer_hold};
use super::close_script::{
    CLOSE_POSITION_ID_BASE, CloseServePolicy, ExitLookup, ReconcileFidelity, UnheardOrder,
    UnheardVenue, serve_close, serve_unheard,
};
use super::foreign_book::{ForeignBook, serve_foreign_book};
use super::serve::{AcceptedToken, ModifyReply, RejectMode, TrendbarsFault, pt_name, serve_inner};
use super::symbol_state_script::{SymbolStateControl, spawn_symbol_state};
use super::trendbar_outage::{TrendbarOutage, spawn_trendbar_outage};

/// Which `GetAccountListByAccessToken` response the fake server scripts for a given run — lets
/// tests exercise both the happy path and the "no demo account" (`ConnectionError::NoAccounts`) path.
#[derive(Clone, Copy)]
pub enum AccountsScript {
    /// One demo (non-live) account, ctid=99 — the handshake happy path.
    OneDemo,
    /// One LIVE-only account, zero demo accounts — must surface `ConnectionError::NoAccounts`.
    OnlyLive,
}

/// Where [`FakeCtrader::start_unheard_close`] holds the exec's reconnect: a dead socket's settle not yet begun.
#[derive(Debug, Default)]
pub struct ReconnectGate {
    open: AtomicBool,
    waiting: AtomicBool,
}

impl ReconnectGate {
    /// Whether a reconnect is waiting at the gate by `within`: the exec has called its socket dead by then.
    pub fn wait_for_a_reconnect(&self, within: Duration) -> bool {
        let until = Instant::now() + within;
        while !self.waiting.load(Ordering::SeqCst) {
            if Instant::now() >= until {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
        true
    }

    /// Let the waiting reconnect, and every later connection, through.
    pub fn open(&self) {
        self.open.store(true, Ordering::SeqCst);
    }
}

/// A running fake cTrader server. The listener thread is detached; the test drives it purely via
/// the connecting client (`transport::connection::connect_and_auth`) and inspects [`FakeCtrader::assert_saw`]
/// afterwards.
pub struct FakeCtrader {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<u32>>>,
    /// Decoded `(position_id, volume)` of every `ProtoOAClosePositionReq` the server received — the
    /// close-scripted serve loop records them so `tests/offline/execution_close.rs` can assert the exact
    /// close-by-position-id legs the bridge sent. Empty for every non-close serve mode.
    closes: Arc<Mutex<Vec<(i64, i64)>>>,
    /// `position_id`s still OPEN at the fake venue — populated by [`FakeCtrader::start_close_preseeded`]
    /// and dropped as `serve_close` fully closes each, so a `close_all` flatten test can observe the
    /// venue reaching zero positions ([`FakeCtrader::open_position_count`]). Empty for every other mode.
    open_ids: Arc<Mutex<HashSet<i64>>>,
}

impl FakeCtrader {
    /// Bind an ephemeral port and serve the scripted handshake (one demo account) to the first
    /// client that connects.
    pub fn start_scripted() -> Self {
        Self::start(AccountsScript::OneDemo)
    }

    /// Bind an ephemeral port and serve the scripted handshake to the first client that connects,
    /// with the given `GetAccountListByAccessToken` response script.
    pub fn start(script: AccountsScript) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader".into())
            .spawn(move || {
                if let Ok((stream, _peer)) = listener.accept() {
                    serve(stream, seen_thread, script);
                }
            })
            .expect("spawn fake ctrader");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and serve the full scripted handshake — then answer `RECONCILE_REQ`
    /// with SILENCE, forever, keeping the socket open and every other request answered normally.
    ///
    /// This is the ONE venue behavior that costs the client its whole reconcile deadline, which is
    /// why it exists: a rejection comes back as an `ERROR_RES` on the spot and a dead venue is EOF,
    /// so neither can pin a TIMEOUT. Used by `tests/offline/execution_close.rs`'s
    /// `a_mute_venue_costs_the_start_the_seed_bound_not_the_reconnect_one` to hold
    /// `transport::connection::SEED_TIMEOUT` to the synchronous start path.
    pub fn start_mute_reconcile() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader-mute-reconcile".into())
            .spawn(move || {
                if let Ok((stream, _peer)) = listener.accept() {
                    serve_mute_reconcile(stream, seen_thread, AccountsScript::OneDemo);
                }
            })
            .expect("spawn fake ctrader-mute-reconcile");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and serve the scripted handshake, with limit orders that REST (an
    /// `ORDER_ACCEPTED` and no fill, so they stay modifiable) and `AMEND_ORDER_REQ` answered as `reply` says —
    /// replaced, refused by an `ERROR_RES`, or refused by an `ORDER_ERROR_EVENT`. Used by
    /// `tests/offline/execution_modify.rs` to prove the whole modify path end to end.
    pub fn start_resting_modifies(reply: ModifyReply) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader-modifies".into())
            .spawn(move || {
                if let Ok((stream, _peer)) = listener.accept() {
                    serve_inner(
                        stream,
                        seen_thread,
                        AccountsScript::OneDemo,
                        None,
                        RejectMode::RestingModifies(reply),
                        false,
                        false,
                        None,
                    );
                }
            })
            .expect("spawn fake ctrader-modifies");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and serve the scripted handshake, then reply to any `NEW_ORDER_REQ`
    /// with an `ERROR_RES` echoing the order's envelope `clientMsgId` (mirrors cTrader rejecting a
    /// submit at the protocol level) instead of the accepted/filled execution events. Used by
    /// `tests/offline/execution_reject.rs` to prove a venue reject surfaces as a terminal `OrderRejected` so the
    /// order never sits in `Submitted` forever.
    pub fn start_reject_scripted() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader-reject".into())
            .spawn(move || {
                if let Ok((stream, _peer)) = listener.accept() {
                    serve_reject(stream, seen_thread, AccountsScript::OneDemo);
                }
            })
            .expect("spawn fake ctrader-reject");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and serve the scripted handshake, then reply to any
    /// `GET_TRENDBARS_REQ` with an `ERROR_RES` echoing the request's envelope `clientMsgId`
    /// (empty since the F2b fix — see `transport::connection::write_command`'s doc) instead of the scripted
    /// `GET_TRENDBARS_RES`. Used by `tests/offline/data_bars.rs` to prove a failing NON-order request on a
    /// combined data+exec connection does NOT synthesize a phantom `Event::OrderRejected` (the F2b
    /// regression: `on_error_res` used to fire for ANY non-empty `clientMsgId`, and the old static
    /// per-verb label "gtb" would have tripped it).
    pub fn start_reject_trendbars_scripted() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader-reject-tb".into())
            .spawn(move || {
                if let Ok((stream, _peer)) = listener.accept() {
                    serve_reject_trendbars(stream, seen_thread, AccountsScript::OneDemo);
                }
            })
            .expect("spawn fake ctrader-reject-tb");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and serve the scripted handshake, except that the three broker
    /// reference-list requests (symbol categories, asset classes, assets) each get an `ERROR_RES`.
    /// Used by `tests/offline/handshake.rs` to prove a broker that declines them still completes the
    /// handshake, its symbols uncategorised.
    pub fn start_reject_reference_lists() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader-reject-ref".into())
            .spawn(move || {
                if let Ok((stream, _peer)) = listener.accept() {
                    serve_inner(
                        stream,
                        seen_thread,
                        AccountsScript::OneDemo,
                        None,
                        RejectMode::ReferenceLists,
                        false,
                        false,
                        None,
                    );
                }
            })
            .expect("spawn fake ctrader-reject-ref");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and, for the FIRST `fail_count` connections, accept then IMMEDIATELY
    /// close the socket (no handshake reply) — a transient connect/handshake blip the client sees
    /// as `ConnectionError::Io` (a reset or EOF mid-handshake). The (`fail_count`+1)-th and every later
    /// connection is served the full happy-path handshake. Used by `tests/offline/connection_retry.rs` to prove
    /// the bounded connect-retry rides out N transient failures and still connects.
    pub fn start_transient_then_serve(fail_count: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader-transient".into())
            .spawn(move || {
                let mut failed = 0usize;
                while let Ok((stream, _peer)) = listener.accept() {
                    if failed < fail_count {
                        failed += 1;
                        // Drop the socket without replying — the client's handshake read hits a
                        // reset/EOF, i.e. a TRANSIENT `ConnectionError::Io` the retry loop backs off on.
                        drop(stream);
                        continue;
                    }
                    serve(stream, seen_thread.clone(), AccountsScript::OneDemo);
                }
            })
            .expect("spawn fake ctrader-transient");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and answer EVERY connection's `APPLICATION_AUTH_REQ` with an
    /// auth-rejection `ERROR_RES` (`ConnectionError::Venue`) — a PERMANENT failure. One serve thread per
    /// connection, so a (buggy) retry would show as MULTIPLE `APPLICATION_AUTH_REQ`s; correct
    /// fail-fast behavior leaves exactly one. Used by `tests/offline/connection_retry.rs`.
    pub fn start_reject_app_auth() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader-reject-appauth".into())
            .spawn(move || {
                while let Ok((stream, _peer)) = listener.accept() {
                    let seen_connection = seen_thread.clone();
                    thread::Builder::new()
                        .name("fake-ct-conn".into())
                        .spawn(move || {
                            serve_inner(
                                stream,
                                seen_connection,
                                AccountsScript::OneDemo,
                                None,
                                RejectMode::AppAuth,
                                false,
                                false,
                                None,
                            );
                        })
                        .expect("spawn fake ctrader connection");
                }
            })
            .expect("spawn fake ctrader-reject-appauth");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and serve the full scripted handshake on EVERY connection (one serve
    /// thread each), except that `ACCOUNT_AUTH_REQ` is admitted only when it carries the access
    /// token the returned [`AcceptedToken`] currently names — any other gets the superseded-token
    /// `ERROR_RES` a venue sends once a grant was refreshed. The handle switches the admitted token
    /// while the server runs and lists every token presented. Used by `tests/offline/shared_grant.rs` to
    /// model "a sibling socket rotated the grant" without a network or an OAuth endpoint.
    pub fn start_gated_on_access_token(initial: &str) -> (Self, AcceptedToken) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        let gate = AcceptedToken::new(initial);
        let gate_thread = gate.clone();
        thread::Builder::new()
            .name("fake-ctrader-gated".into())
            .spawn(move || {
                while let Ok((stream, _peer)) = listener.accept() {
                    let seen_connection = seen_thread.clone();
                    let gate_connection = gate_thread.clone();
                    thread::Builder::new()
                        .name("fake-ct-conn".into())
                        .spawn(move || {
                            serve_inner(
                                stream,
                                seen_connection,
                                AccountsScript::OneDemo,
                                None,
                                RejectMode::None,
                                false,
                                false,
                                Some(gate_connection),
                            );
                        })
                        .expect("spawn fake ctrader connection");
                }
            })
            .expect("spawn fake ctrader-gated");
        let fake = FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        };
        (fake, gate)
    }

    /// Bind an ephemeral port and serve, on EVERY connection, the scripted handshake followed by
    /// one `RECONCILE_RES` — then CLOSE. That is exactly what a cTrader server does to a socket
    /// that goes idle between reconcile passes: the first pass succeeds, and the connection is
    /// gone by the next one. Used by `tests/offline/reconcile_client_revive.rs` to prove
    /// `ReconcileClientCtrader`'s lazy idle-revive re-handshakes and completes the SECOND pass
    /// (and, with revive disabled, that the second pass genuinely fails without it).
    pub fn start_close_after_each_reconcile() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader-idle-close".into())
            .spawn(move || {
                while let Ok((stream, _peer)) = listener.accept() {
                    // ONE serve thread per connection. The client's lazy revive opens a fresh
                    // socket and re-runs the full handshake on it BEFORE dropping the old reader
                    // (`revive_if_idle`), so during a revive TWO connections are briefly open at
                    // once; a single-threaded accept loop, still blocked serving the first, would
                    // never accept the second and its handshake would time out. Real cTrader serves
                    // connections concurrently, so the fake must too.
                    let seen_connection = seen_thread.clone();
                    thread::Builder::new()
                        .name("fake-ct-conn".into())
                        .spawn(move || {
                            serve_drop_after(
                                stream,
                                seen_connection,
                                AccountsScript::OneDemo,
                                pt::RECONCILE_REQ,
                            );
                        })
                        .expect("spawn fake ctrader connection");
                }
            })
            .expect("spawn fake ctrader-idle-close");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and serve, on EVERY connection, an account that trades three forex pairs
    /// (EURUSD, GBPUSD, USDJPY; deposit USD) with the orders, positions and deals `book` scripts across
    /// them — the any-symbol reconcile tests (`tests/offline/reconcile_admitted.rs`).
    pub fn start_foreign_book(book: ForeignBook) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader-foreign-book".into())
            .spawn(move || {
                while let Ok((stream, _peer)) = listener.accept() {
                    let (seen_connection, book_connection) = (seen_thread.clone(), book.clone());
                    thread::Builder::new()
                        .name("fake-ct-conn".into())
                        .spawn(move || serve_foreign_book(stream, seen_connection, book_connection))
                        .expect("spawn fake ctrader connection");
                }
            })
            .expect("spawn fake ctrader-foreign-book");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and serve the scripted handshake to the first client that connects, with a EURUSD whose
    /// trading state the returned control changes while the session runs (and which pushes the
    /// `ProtoOASymbolChangedEvent` for each change): `tests/offline/symbol_state.rs`.
    pub fn start_symbol_state() -> (Self, SymbolStateControl) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let control = spawn_symbol_state(listener, seen.clone());
        let fake = FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        };
        (fake, control)
    }

    /// Bind an ephemeral port and serve the scripted handshake to the first client, holding back the answer to every
    /// request of payload type `held` after the session's first (`pt::SYMBOL_BY_ID_REQ`: a grid read after the
    /// handshake's; `pt::RECONCILE_REQ`: a positions read after the connect's seed) until the returned hand releases it
    /// ([`AnswerHold`]). The tests of the exec actor's non-blocking reads.
    pub fn start_holding_answers(held: u32) -> (Self, AnswerHold) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let hold = spawn_answer_hold(listener, seen.clone(), held);
        let fake = FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        };
        (fake, hold)
    }

    /// Bind an ephemeral port and serve connection after connection, the first dying right after its live trendbar
    /// snapshots: a live series an outage cuts, with the bars the venue stored meanwhile ([`TrendbarOutage`]).
    /// `tests/offline/trendbar_outage.rs`.
    pub fn start_trendbar_outage(script: TrendbarOutage) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        spawn_trendbar_outage(listener, seen.clone(), script);
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and serve the scripted handshake, then a STATEFUL exec loop that
    /// models a HEDGING account: every `NEW_ORDER_REQ` OPENS a fresh position (distinct
    /// `positionId`, incrementing `openTimestamp` so the bridge's FIFO order is deterministic) and
    /// replies `ORDER_ACCEPTED` + `ORDER_FILLED` carrying that `position` ref; every
    /// `CLOSE_POSITION_REQ` closes (or partially closes) the named position and replies a single
    /// `ORDER_FILLED` whose `deal` reduces it (opposite `tradeSide`, `filledVolume` = the requested
    /// close volume) plus the updated `position` ref (OPEN-reduced or CLOSED). The decoded close
    /// requests are recorded for [`FakeCtrader::close_requests`]. Used by `tests/offline/execution_close.rs`.
    pub fn start_close_scripted() -> Self {
        Self::start_close_with_policy(CloseServePolicy::Fill)
    }

    /// [`Self::start_close_scripted`] with an explicit [`CloseServePolicy`] — scripts the
    /// close-failure / concurrency edges (`Hold`, `FillThenReject`, `ErrorResThenFill`).
    pub fn start_close_with_policy(policy: CloseServePolicy) -> Self {
        Self::spawn_close(policy, Vec::new(), ReconcileFidelity::Faithful)
    }

    /// [`Self::start_close_scripted`], but its `RECONCILE_RES` also carries `unreadable`
    /// **ERROR-status** position rows the bridge cannot classify.
    ///
    /// ⚠ **This exists because the server could not previously express a FAILURE, and that made a
    /// safety property untestable.** Every position row `serve_close` emits is
    /// `PositionStatusOpen`, so a reconcile answer was always readable in full and the book was
    /// always authoritative — which meant the one state that must NOT refuse under
    /// `halt_admit = "verify"` (a book rebuilt from an answer with a hole in it) could not be
    /// reached from a test at all. A rig that cannot represent the failure it is asked to rule out
    /// proves nothing. `crates/bridges/ctrader/src/execution/positions.rs`'s `reconcile_rows` is what counts
    /// these rows, and `transport/connection/mod.rs`'s `rebuild_position_book` is what declines to call the result
    /// evidence.
    ///
    /// ERROR is used rather than an unknown numeric status because it is a real cTrader state
    /// (`ProtoOAPositionStatus.POSITION_STATUS_ERROR`) that this bridge genuinely cannot map to
    /// exposure — the honest shape of the hole, not a synthetic one.
    pub fn start_close_scripted_with_unreadable_positions(unreadable: usize) -> Self {
        Self::start_close_preseeded_with_unreadable_positions(&[], unreadable)
    }

    /// [`Self::start_close_preseeded`] whose `RECONCILE_RES` additionally carries `unreadable`
    /// ERROR-status rows. The combination is what isolates the HOLE arm: with a real position
    /// reported faithfully the book has positive COVERAGE of the symbol, so only the unreadable
    /// count can be what withholds the evidence flag.
    pub fn start_close_preseeded_with_unreadable_positions(
        seed: &[(i32, i64)],
        unreadable: usize,
    ) -> Self {
        Self::spawn_close(
            CloseServePolicy::Fill,
            Self::preseed_rows(seed),
            ReconcileFidelity::Unreadable(unreadable),
        )
    }

    /// ⚠ **THE TRAP RIG.** A venue that genuinely HOLDS `seed` (as [`Self::start_close_preseeded`])
    /// and whose `RECONCILE_RES` reports NONE of it — a well-formed, fully classifiable, EMPTY
    /// answer for the right account, from an account that is not flat.
    ///
    /// This is the shape a decode-completeness check cannot see: [`ReconcileFidelity::Unreadable`]
    /// injects rows the bridge fails to classify and is COUNTED, but a row the venue never sent is
    /// uncountable, so `unreadable == 0`, the book calls itself authoritative, and an absence in it
    /// becomes a manufactured `PositionEvidence::Flat` — i.e. a REFUSED exit from a position the
    /// venue is holding. `crates/bridges/ctrader/tests/offline/execution_halt.rs`'s
    /// `verify_admits_the_exit_from_a_position_the_reconcile_answer_omitted` is the probe.
    pub fn start_close_preseeded_omitted_from_reconcile(seed: &[(i32, i64)]) -> Self {
        Self::spawn_close(
            CloseServePolicy::Fill,
            Self::preseed_rows(seed),
            ReconcileFidelity::OmitsEveryPosition,
        )
    }

    /// A venue holding `seed` whose FIRST `RECONCILE_REQ` (the client's connect-time seed) is refused with an
    /// `ERROR_RES` and whose later ones are answered faithfully: the start where the book is EMPTY and not
    /// authoritative while the account is not flat. `tests/offline/execution_close.rs` drives the 0.1.97 positions read
    /// through it.
    pub fn start_close_preseeded_refusing_the_seed(seed: &[(i32, i64)]) -> Self {
        Self::spawn_close(
            CloseServePolicy::Fill,
            Self::preseed_rows(seed),
            ReconcileFidelity::RefusesTheSeed,
        )
    }

    /// A venue that holds NO position and reports ONE resting STOP (a STOP_LIMIT for
    /// [`ExitLookup::OutlivedStopLimit`]) naming a position it does not list as open
    /// (`close_script::GONE_POSITION_ID`); `lookup` scripts what it answers when the client asks for that
    /// position's orders. `tests/offline/connect_orphans.rs`.
    pub fn start_resting_exit(lookup: ExitLookup) -> Self {
        Self::spawn_close(
            CloseServePolicy::Fill,
            Vec::new(),
            ReconcileFidelity::RestingExit(lookup),
        )
    }

    /// A venue holding `seed` that refuses EVERY `RECONCILE_REQ` with an `ERROR_RES`: the client can never learn
    /// what the venue holds.
    pub fn start_close_preseeded_refusing_every_reconcile(seed: &[(i32, i64)]) -> Self {
        Self::spawn_close(
            CloseServePolicy::Fill,
            Self::preseed_rows(seed),
            ReconcileFidelity::RefusesEveryReconcile,
        )
    }

    /// A venue holding `seed` whose `RECONCILE_RES` is another account's ([`OTHER_CTID`]) FLAT
    /// book. Nothing in the frame is undecodable; only the account is wrong — and an answer about
    /// another account says NOTHING about ours, so folding its emptiness in and calling the result
    /// authoritative manufactures a `Flat` out of a stranger.
    pub fn start_close_preseeded_reconcile_for_another_account(seed: &[(i32, i64)]) -> Self {
        Self::spawn_close(
            CloseServePolicy::Fill,
            Self::preseed_rows(seed),
            ReconcileFidelity::ForAnotherAccount,
        )
    }

    /// Bind an ephemeral port and serve the close-scripted handshake over a book PRE-SEEDED with
    /// `seed` positions — each `(side_sign +1/-1, volume_centi)`, assigned a sequential
    /// `position_id` from [`CLOSE_POSITION_ID_BASE`] in seed order. Unlike [`Self::start_close_scripted`]
    /// (which only ever opens positions via `NEW_ORDER_REQ`), this models positions that already
    /// exist BEFORE the client connects — the "pre-existing hedged book a fresh connect never
    /// tracked" case `ExecutionClientCtrader::close_all` targets, which a reduce ORDER cannot build through the
    /// bridge (an opposite `submit` routes to CLOSE, never a coexisting hedge). Every close FILLS
    /// (`CloseServePolicy::Fill`), and [`Self::open_position_count`] tracks the book down to flat.
    /// Used by `tests/offline/execution_close.rs`'s `close_all` flatten test.
    pub fn start_close_preseeded(seed: &[(i32, i64)]) -> Self {
        Self::spawn_close(
            CloseServePolicy::Fill,
            Self::preseed_rows(seed),
            ReconcileFidelity::Faithful,
        )
    }

    /// A blackhole: the FIRST connection answers everything up to and including the first request of payload type
    /// `last` (`pt::RECONCILE_REQ`: the handshake and the seed), then reads and answers NOTHING with the socket left open.
    /// Every later connection is served like [`Self::start_scripted`].
    pub fn start_blackhole_after(last: u32) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader-blackhole".into())
            .spawn(move || {
                let Ok((stream, _peer)) = listener.accept() else { return };
                // Held for the life of the fake: a closed socket would be an EOF, which the actor always found.
                let _held = stream.try_clone().expect("clone fake stream");
                serve_drop_after(stream, seen_thread.clone(), AccountsScript::OneDemo, last);
                while let Ok((stream, _peer)) = listener.accept() {
                    serve(stream, seen_thread.clone(), AccountsScript::OneDemo);
                }
            })
            .expect("spawn fake ctrader-blackhole");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// A venue that takes the first order or close, says nothing and loses the socket, and on every later connection
    /// states through its order and deal lists what became of it ([`UnheardOrder`]). `seed` is what it holds at the start.
    pub fn start_unheard(seed: &[(i32, i64)], outcome: UnheardOrder) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        let venue = Arc::new(Mutex::new(UnheardVenue::new(Self::preseed_rows(seed))));
        thread::Builder::new()
            .name("fake-ctrader-unheard".into())
            .spawn(move || {
                while let Ok((stream, _peer)) = listener.accept() {
                    serve_unheard(stream, seen_thread.clone(), venue.clone(), outcome);
                }
            })
            .expect("spawn fake ctrader-unheard");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// **[`Self::start_unheard`] for a close that FILLED, of a position opened under `label`, with a reconcile client
    /// beside the exec**: every connection is served at once, the deal list holds the opener's deal and the close's
    /// (which carries the POSITION's label, as the venue's does), and a connection that arrives after the close was lost
    /// (the exec's reconnect) waits at the returned gate until it is opened.
    pub fn start_unheard_close(seed: &[(i32, i64)], label: &str) -> (Self, Arc<ReconnectGate>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        let venue =
            Arc::new(Mutex::new(UnheardVenue::opened_under(Self::preseed_rows(seed), label)));
        let gate = Arc::new(ReconnectGate::default());
        let gate_thread = gate.clone();
        thread::Builder::new()
            .name("fake-ctrader-unheard-close".into())
            .spawn(move || {
                while let Ok((stream, _peer)) = listener.accept() {
                    let held = venue.lock().expect("venue lock").lost_an_order();
                    let (seen, venue, gate) =
                        (seen_thread.clone(), venue.clone(), gate_thread.clone());
                    thread::Builder::new()
                        .name("fake-ctrader-unheard-conn".into())
                        .spawn(move || {
                            if held {
                                gate.waiting.store(true, Ordering::SeqCst);
                                while !gate.open.load(Ordering::SeqCst) {
                                    thread::sleep(Duration::from_millis(10));
                                }
                            }
                            serve_unheard(stream, seen, venue, UnheardOrder::Filled);
                        })
                        .expect("spawn fake ctrader-unheard connection");
                }
            })
            .expect("spawn fake ctrader-unheard-close");
        let server = FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        };
        (server, gate)
    }

    /// A book already open, whose FIRST close kills the socket unanswered, and whose every later connection lists
    /// the same book and fills a close: a close written just before an outage, that never reached the venue.
    pub fn start_close_preseeded_dropping_the_first_close(seed: &[(i32, i64)]) -> Self {
        Self::spawn_close_first(seed, CloseServePolicy::DropTheSocket)
    }

    /// [`Self::start_close_preseeded_dropping_the_first_close`], except that the first connection does not die at its
    /// first close: it goes deaf ([`CloseServePolicy::GoDeaf`]), answering nothing while its heartbeat keeps arriving.
    pub fn start_close_preseeded_going_deaf_at_the_first_close(seed: &[(i32, i64)]) -> Self {
        Self::spawn_close_first(seed, CloseServePolicy::GoDeaf)
    }

    /// The first connection serves closes as `first` says, every later one fills them; one connection at a time.
    fn spawn_close_first(seed: &[(i32, i64)], first: CloseServePolicy) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let (seen, closes) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
        let rows = Self::preseed_rows(seed);
        let open_ids: HashSet<i64> = rows.iter().map(|(id, _, _)| *id).collect();
        let open_ids = Arc::new(Mutex::new(open_ids));
        let (seen_thread, closes_thread, open_thread) =
            (seen.clone(), closes.clone(), open_ids.clone());
        thread::Builder::new()
            .name("fake-ctrader-close-first".into())
            .spawn(move || {
                let mut policy = first;
                while let Ok((stream, _peer)) = listener.accept() {
                    serve_close(
                        stream,
                        seen_thread.clone(),
                        closes_thread.clone(),
                        open_thread.clone(),
                        AccountsScript::OneDemo,
                        policy,
                        rows.clone(),
                        ReconcileFidelity::Faithful,
                    );
                    policy = CloseServePolicy::Fill;
                }
            })
            .expect("spawn fake ctrader-close-first");
        FakeCtrader { addr, seen, closes, open_ids }
    }

    /// `(side_sign, volume_centi)` pairs → the `(position_id, trade_side, volume)` rows
    /// [`Self::spawn_close`] pre-opens, ids assigned sequentially from [`CLOSE_POSITION_ID_BASE`]
    /// in seed order.
    fn preseed_rows(seed: &[(i32, i64)]) -> Vec<(i64, i32, i64)> {
        seed.iter()
            .enumerate()
            .map(|(i, &(side_sign, volume))| {
                let position_id = CLOSE_POSITION_ID_BASE + i as i64;
                let trade_side = if side_sign < 0 {
                    ProtoOaTradeSide::Sell as i32
                } else {
                    ProtoOaTradeSide::Buy as i32
                };
                (position_id, trade_side, volume)
            })
            .collect()
    }

    /// Shared close-server spawn. `preseed` positions (`(position_id, trade_side, volume_centi)`) are
    /// already OPEN before the client connects — `serve_close` folds them into its position map and
    /// drops each from `open_ids` as a close flattens it, so [`Self::open_position_count`] observes
    /// the venue reaching flat. `fidelity` decides what each `RECONCILE_RES` says about that book —
    /// see [`ReconcileFidelity`].
    fn spawn_close(
        policy: CloseServePolicy,
        preseed: Vec<(i64, i32, i64)>,
        fidelity: ReconcileFidelity,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let closes = Arc::new(Mutex::new(Vec::new()));
        let open_ids = Arc::new(Mutex::new(HashSet::new()));
        {
            let mut ids = open_ids.lock().expect("open_ids lock");
            for (position_id, _, _) in &preseed {
                ids.insert(*position_id);
            }
        }
        let seen_thread = seen.clone();
        let closes_thread = closes.clone();
        let open_ids_thread = open_ids.clone();
        thread::Builder::new()
            .name("fake-ctrader-close".into())
            .spawn(move || {
                if let Ok((stream, _peer)) = listener.accept() {
                    serve_close(
                        stream,
                        seen_thread,
                        closes_thread,
                        open_ids_thread,
                        AccountsScript::OneDemo,
                        policy,
                        preseed,
                        fidelity,
                    );
                }
            })
            .expect("spawn fake ctrader-close");
        FakeCtrader { addr, seen, closes, open_ids }
    }

    /// How many pre-seeded positions are still OPEN at the fake venue — decremented as `serve_close`
    /// fully closes each. `0` once a flatten has cleared the book. Only meaningful for a
    /// [`Self::start_close_preseeded`] server (empty, hence `0`, for every other mode).
    pub fn open_position_count(&self) -> usize {
        self.open_ids.lock().expect("open_ids lock").len()
    }

    /// Poll [`Self::open_position_count`] down to `0` (or until `timeout`), then return it — bridges
    /// the actor's command-drain + close-round-trip latency without a brittle fixed sleep.
    pub fn wait_until_flat(&self, timeout: Duration) -> usize {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let n = self.open_position_count();
            if n == 0 || std::time::Instant::now() >= deadline {
                return n;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// The `(position_id, volume)` of every `ProtoOAClosePositionReq` the server has received so
    /// far, in arrival order — for asserting the exact FIFO close legs the bridge sent.
    pub fn close_requests(&self) -> Vec<(i64, i64)> {
        self.closes.lock().expect("closes lock").clone()
    }

    /// Poll [`FakeCtrader::close_requests`] until it holds at least `n` entries or `timeout`
    /// elapses, then return them — bridges the actor thread's up-to-1s command-drain latency.
    pub fn wait_for_closes(&self, n: usize, timeout: Duration) -> Vec<(i64, i64)> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let got = self.close_requests();
            if got.len() >= n || std::time::Instant::now() >= deadline {
                return got;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// The address the client should connect to. Reading it holds the kept list
    /// ([`super::kept_list_for_tests`]): ctrader's list is what the account's own session keeps, so a test that
    /// dials this venue trades, subscribes and reconciles USER names through it (decision 0290).
    pub fn addr(&self) -> SocketAddr {
        super::kept_list_for_tests();
        self.addr
    }

    /// Assert every named payload type was received (order-independent superset check).
    pub fn assert_saw(&self, expected: &[&str]) {
        let seen = self.seen.lock().expect("seen lock");
        let names: Vec<String> = seen.iter().map(|&pt| pt_name(pt)).collect();
        for want in expected {
            assert!(
                names.iter().any(|n| n == want),
                "expected to have seen {want}, but only saw {names:?}",
            );
        }
    }

    /// Non-panicking check — every named payload type has been received so far. The actor
    /// thread's read loop finishes its read before draining a just-queued `Command`, so a caller
    /// asserting on a command that was JUST sent should poll this (e.g. via
    /// [`FakeCtrader::wait_until_saw`]) rather than sleep a fixed, possibly-too-short duration.
    pub fn saw_all(&self, expected: &[&str]) -> bool {
        let seen = self.seen.lock().expect("seen lock");
        let names: Vec<String> = seen.iter().map(|&pt| pt_name(pt)).collect();
        expected.iter().all(|want| names.iter().any(|n| n == want))
    }

    /// Poll [`FakeCtrader::saw_all`] until it's true or `timeout` elapses, then assert it held —
    /// bridges the actor thread's command-drain latency without a brittle fixed sleep.
    pub fn wait_until_saw(&self, expected: &[&str], timeout: Duration) {
        let deadline = std::time::Instant::now() + timeout;
        while !self.saw_all(expected) {
            if std::time::Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.assert_saw(expected);
    }

    /// How many times a named payload type has been received so far — used by the reconnect test
    /// (`tests/offline/connection_reconnect.rs`) to prove a SECOND full handshake happened, not just a first one.
    pub fn count_seen(&self, name: &str) -> usize {
        let seen = self.seen.lock().expect("seen lock");
        seen.iter().map(|&pt| pt_name(pt)).filter(|n| n == name).count()
    }

    /// Poll [`FakeCtrader::count_seen`] until it reaches `at_least` or `timeout` elapses, then
    /// assert it held — the reconnect analogue of [`FakeCtrader::wait_until_saw`] (a reconnect
    /// involves an actual TCP round-trip plus the actor's backoff sleep, so this needs a real
    /// wait, not a fixed one).
    pub fn wait_until_count_at_least(&self, name: &str, at_least: usize, timeout: Duration) {
        let deadline = std::time::Instant::now() + timeout;
        while self.count_seen(name) < at_least {
            if std::time::Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            self.count_seen(name) >= at_least,
            "expected to see {name} at least {at_least} times, saw {}",
            self.count_seen(name)
        );
    }

    /// Bind an ephemeral port and serve the scripted handshake, then END the FIRST connection's session at
    /// its first `GET_TRENDBARS_REQ` as `fault` says (a venue event, or the socket closing) instead of
    /// answering it. Every LATER connection is served exactly like [`FakeCtrader::start_scripted`]. Used by
    /// `tests/offline/history_wire.rs` to prove the candle-history source reads each as a dropped session and asks
    /// the window again on a new one.
    pub fn start_trendbars_fault_first(fault: TrendbarsFault) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name("fake-ctrader-trendbars-fault".into())
            .spawn(move || {
                if let Ok((stream, _peer)) = listener.accept() {
                    serve_inner(
                        stream,
                        seen_thread.clone(),
                        AccountsScript::OneDemo,
                        None,
                        RejectMode::TrendbarsFault(fault),
                        false,
                        false,
                        None,
                    );
                }
                while let Ok((stream, _peer)) = listener.accept() {
                    serve(stream, seen_thread.clone(), AccountsScript::OneDemo);
                }
            })
            .expect("spawn fake ctrader-trendbars-fault");
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port; serve the FIRST connection's scripted handshake and DROP it right
    /// after replying to `drop_after`, then serve every LATER (reconnect) connection with `later`.
    /// The thread is named `fake-{name}`.
    fn start_drop_first(
        name: &str,
        drop_after: u32,
        later: fn(TcpStream, Arc<Mutex<Vec<u32>>>, AccountsScript),
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake ctrader");
        let addr = listener.local_addr().expect("local_addr");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        thread::Builder::new()
            .name(format!("fake-{name}"))
            .spawn(move || {
                if let Ok((stream, _peer)) = listener.accept() {
                    serve_drop_after(
                        stream,
                        seen_thread.clone(),
                        AccountsScript::OneDemo,
                        drop_after,
                    );
                }
                while let Ok((stream, _peer)) = listener.accept() {
                    later(stream, seen_thread.clone(), AccountsScript::OneDemo);
                }
            })
            .unwrap_or_else(|e| panic!("spawn fake {name}: {e}"));
        FakeCtrader {
            addr,
            seen,
            closes: Arc::new(Mutex::new(Vec::new())),
            open_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Bind an ephemeral port and serve a scripted handshake that DROPS the connection right
    /// after completing it (immediately after replying to `SYMBOL_BY_ID_REQ`, the last handshake
    /// step) — simulating a disconnect right as the actor's read loop is about to start. Every
    /// LATER connection (the actor's reconnect attempts) is served exactly like
    /// [`FakeCtrader::start_scripted`]. Used by the reconnect test to prove the actor backs off,
    /// reconnects, and replays the FULL handshake (a second `APPLICATION_AUTH_REQ`).
    pub fn start_reconnect_after_handshake() -> Self {
        Self::start_drop_first("ctrader-reconnect", pt::SYMBOL_BY_ID_REQ, serve)
    }

    /// Bind an ephemeral port and serve a scripted handshake that stays open through the FIRST
    /// `SUBSCRIBE_SPOTS_REQ` (replying to it normally, like [`FakeCtrader::start_scripted`]) but
    /// DROPS the connection right after that reply — simulating a disconnect while a subscription
    /// is active. Every LATER connection (the actor's reconnect attempts) is served exactly like
    /// [`FakeCtrader::start_scripted`]. Used by the subscription-replay test
    /// (`tests/offline/connection_reconnect.rs`) to prove the actor's tracked `spot_subs` set (populated by
    /// `track_subscription` before the write attempt, so a subscribe issued right before an outage
    /// still survives it) is replayed as a SECOND `SUBSCRIBE_SPOTS_REQ` after reconnect.
    pub fn start_drop_after_subscribe() -> Self {
        Self::start_drop_first("ctrader-sub-reconnect", pt::SUBSCRIBE_SPOTS_REQ, serve)
    }

    /// Bind an ephemeral port and serve a scripted handshake that DROPS the connection right after
    /// completing it (like [`FakeCtrader::start_reconnect_after_handshake`]) — but every LATER
    /// (reconnect) connection additionally answers the `RECONCILE_REQ` the actor now issues on
    /// reconnect (F3) with a scripted `ReconcileRes` carrying ONE pending order
    /// ([`RECONCILE_PENDING_ORDER_CLIENT_ID`] → [`RECONCILE_PENDING_ORDER_ID`]). Used by the reconcile test to
    /// prove the actor rebuilds its order client id→orderId map from the reconcile response after a reconnect.
    pub fn start_reconnect_with_reconcile() -> Self {
        Self::start_drop_first("ctrader-reconcile", pt::SYMBOL_BY_ID_REQ, serve)
    }

    /// Bind an ephemeral port and serve a scripted handshake that DROPS the connection right after
    /// completing it — but every LATER (reconnect) connection answers the reconnect's
    /// `RECONCILE_REQ` with an in-flight `EXECUTION_EVENT` (a full `ORDER_FILLED` for
    /// [`INFLIGHT_FILL_ORDER_CLIENT_ID`]) sent BEFORE the `RECONCILE_RES`. Used by the F3 fix-1 test to prove
    /// the actor BUFFERS that exec frame during the reconcile window and replays it (reaching the
    /// ingest lane as an `Event::OrderFilled`) rather than dropping it.
    pub fn start_reconnect_with_inflight_fill() -> Self {
        Self::start_drop_first("ctrader-inflight-fill", pt::SYMBOL_BY_ID_REQ, serve_inflight_fill)
    }
}

/// Read frames, record their payload type, and write the scripted reply. Loops until the client
/// disconnects (EOF) or errors — the socket stays open after the handshake so the client's actor
/// loop hits read-timeouts (not EOF) during the test window.
fn serve(stream: TcpStream, seen: Arc<Mutex<Vec<u32>>>, script: AccountsScript) {
    serve_inner(stream, seen, script, None, RejectMode::None, false, false, None);
}

/// Like [`serve`], but answers `RECONCILE_REQ` with NOTHING AT ALL — see
/// [`FakeCtrader::start_mute_reconcile`].
fn serve_mute_reconcile(stream: TcpStream, seen: Arc<Mutex<Vec<u32>>>, script: AccountsScript) {
    serve_inner(stream, seen, script, None, RejectMode::None, false, true, None);
}

/// Like [`serve`], but replies to `NEW_ORDER_REQ` with an `ERROR_RES` echoing the request's
/// `clientMsgId` (a venue submit-reject) rather than the scripted accepted/filled events.
fn serve_reject(stream: TcpStream, seen: Arc<Mutex<Vec<u32>>>, script: AccountsScript) {
    serve_inner(stream, seen, script, None, RejectMode::Orders, false, false, None);
}

/// Like [`serve`], but replies to `GET_TRENDBARS_REQ` with an `ERROR_RES` echoing the request's
/// `clientMsgId` rather than the scripted `GET_TRENDBARS_RES` — see
/// [`FakeCtrader::start_reject_trendbars_scripted`].
fn serve_reject_trendbars(stream: TcpStream, seen: Arc<Mutex<Vec<u32>>>, script: AccountsScript) {
    serve_inner(stream, seen, script, None, RejectMode::Trendbars, false, false, None);
}

/// Like [`serve`], but closes the connection right after replying to the request whose
/// `payload_type` is `drop_after` — used by [`FakeCtrader::start_reconnect_after_handshake`] to
/// simulate a mid-session disconnect deterministically (right as the handshake completes, rather
/// than at some arbitrary later point).
fn serve_drop_after(
    stream: TcpStream,
    seen: Arc<Mutex<Vec<u32>>>,
    script: AccountsScript,
    drop_after: u32,
) {
    serve_inner(stream, seen, script, Some(drop_after), RejectMode::None, false, false, None);
}

/// Like [`serve`], but answers `RECONCILE_REQ` with an in-flight `ORDER_FILLED` execution event
/// (for [`INFLIGHT_FILL_ORDER_CLIENT_ID`]) sent BEFORE the `RECONCILE_RES` — see
/// [`FakeCtrader::start_reconnect_with_inflight_fill`].
fn serve_inflight_fill(stream: TcpStream, seen: Arc<Mutex<Vec<u32>>>, script: AccountsScript) {
    serve_inner(stream, seen, script, None, RejectMode::None, true, false, None);
}
