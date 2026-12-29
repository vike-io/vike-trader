//! FXCM ForexConnect FFI — the Rust side of the C ABI shim (`shim/fcshim.cpp`).
//!
//! Pure Rust over a C ABI shim — NO Python anywhere. Rescued from the proven browserless
//! login+place+cancel POC (ran a live demo order on acct D251112911, 2026-07-03). This module is the
//! raw FFI + a thin safe wrapper; the vike-model mapping (→ `ExecutionClient`) lives in the sibling
//! `exec` module.
//!
//! ⚠ **THE SDK IS A RUNTIME FACT NOW, NOT A COMPILE-TIME ONE, AND THIS FILE IS WHERE THAT SHOWS.**
//! Until 2026-09-09 every method here existed twice — a `#[cfg(fcsdk)]` arm calling a linked symbol
//! and a `#[cfg(not(fcsdk))]` stub returning [`FxcmError::Unavailable`] — because `build.rs` decided
//! at COMPILE time whether the ForexConnect SDK existed and emitted
//! `cargo:rustc-link-lib=ForexConnect` when it did. The consequence was a hard `DT_NEEDED` on the
//! binary: it did not reach `main` on a box without the libraries, so FXCM could never be part of a
//! universal build and the tree carried a second daemon asset for it.
//!
//! The C++ boundary is now its own shared object, opened at runtime by [`crate::transport::loader`]. Every
//! method below compiles on every box, and the "no SDK" answer comes from
//! `Shim::get()` returning `None` — the SAME [`FxcmError::Unavailable`] the stub used to return, so
//! the start's refusal (`VenueAdapterFxcm` in `crates/bridges/fxcm/src/adapter.rs`) and every caller's
//! handling are unchanged. What changed is
//! that CI now COMPILES this code rather than a stub of it: the FFI signatures are type-checked on
//! every PR instead of only on the one box with the SDK staged.
//!
//! ⚠ The safety property that did NOT change: nothing checks these signatures against the real
//! symbols. They are declared as function-pointer types in [`crate::transport::loader`], and a change to
//! `shim/fcshim.cpp` must land in the same commit as the matching change there. What the move DID
//! buy is that a MISSING symbol is now a diagnostic at load — the loader resolves every REQUIRED
//! one before it returns — rather than a crash on the first call that needed the one a stale shim
//! lacked. (The two OPTIONAL names are the exception that proves the rule: a shim predating them
//! opens, and [`FxcmSession::login`] says so by name instead of failing.)

use crate::transport::loader::Shim;
use std::ffi::{CString, c_char, c_int, c_void};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use vike_bridge_core::rest::OrderCancelAck;

mod failure;
mod gaps;
mod tables;
mod wire;

pub(crate) use failure::FxcmError;
use failure::{cancel_answer, closing_reply, failure_text, redact_login_text, write_failure};
use tables::{Overflow, read_table};
pub(crate) use wire::{OrderSideWire, PendingLookup, PlacedOrder, VenueRate};

#[cfg(test)]
use failure::{REDACTED_QUERY, cancel_failure};
#[cfg(test)]
use vike_bridge_core::transport::ErrorKind;

/// What the shim OBSERVED about a failed `forex_connect_login_ex` — never a reading of what the venue MEANT.
///
/// ⚠ **The split that matters is between a class and a MESSAGE, and it is deliberate.** Every
/// credential-shaped failure measured on 2026-09-22 arrives through ONE callback and is told apart
/// only by its TEXT — a dead or renamed account (`User or connection doesn't exist.`, which FXCM ALSO
/// answered, 2026-10-24 09:11 UTC, to a valid account whose previous session was still being closed),
/// a LIVE
/// account with a wrong password (`Login failed. Incorrect user name or password`, measured against
/// the real host through this very path), and a bad connection name or unreachable host (an
/// `ORA-499` carrying the host-discovery request and an HTTP code). So [`Self::Reported`] carries
/// that text verbatim and this enum classifies nothing about it: a structured split would be a
/// regex over an undocumented, unversioned message set, which is the shape of claim this tree has
/// already watched rot — and note that the first two of those three were not even known to be
/// different until the measurement. What IS structural is everything the shim can see for itself,
/// which is every other variant here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoginFailureClass {
    /// The SDK named a reason; the accompanying message is its own words.
    Reported,
    /// The session reached `Disconnected` with no `onLoginFailed` before it — it came up and went
    /// down. No text exists, and the class is the whole answer.
    Disconnected,
    /// No session-status callback arrived inside the shim's wait window at all. **This is the one
    /// class where a timeout is genuinely the answer** — and before this existed, it is what every
    /// failure looked like from outside.
    NoResponse,
    /// `CO2GTransport::createSession()` returned null: the libraries are there (the shim loaded)
    /// and the SDK did not initialise. ⚠ This used to be a SIGSEGV inside the start rather than a
    /// report — `forex_connect_login` dereferenced the null session on the next line.
    SdkInitFailed,
    /// The login offers several trading sessions and the shim selects none, so it can never
    /// complete. ⚠ Also previously mute: the status matched no arm, so the login hung out its full
    /// wait and returned null saying nothing.
    TradingSessionRequired,
    /// The shim installed on THIS box predates `forex_connect_login_ex`, so the SDK's words were discarded
    /// before Rust could see them. The old behaviour, ADMITTED — and the message names the remedy.
    ShimPredatesErrorReporting,
}

impl LoginFailureClass {
    /// Map the shim's integer class. An UNKNOWN code is [`Self::NoResponse`] rather than a panic: a
    /// NEWER shim under an older binary may name a class this build has never heard of, and the
    /// honest answer to "what happened" is then the same as for a silent one.
    fn from_code(code: c_int) -> Self {
        match code {
            1 => Self::Reported,
            2 => Self::Disconnected,
            4 => Self::SdkInitFailed,
            5 => Self::TradingSessionRequired,
            _ => Self::NoResponse,
        }
    }

    /// The short name an operator sees in a log line or a reject reason.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Reported => "the venue named a reason",
            Self::Disconnected => "disconnected with no reason given",
            Self::NoResponse => "no answer from ForexConnect",
            Self::SdkInitFailed => "the ForexConnect SDK did not initialise",
            Self::TradingSessionRequired => "a trading session must be selected",
            Self::ShimPredatesErrorReporting => "this box's shim predates login error reporting",
        }
    }
}

impl std::fmt::Display for FxcmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FxcmError::Unavailable => {
                write!(
                    f,
                    "FXCM ForexConnect shim not loaded (see `vike_fxcm::sdk_unavailable_reason`)"
                )
            }
            // The venue's own words lead, because they are the thing two sessions went looking for.
            FxcmError::LoginFailed { class: LoginFailureClass::Reported, message }
            | FxcmError::CredentialsRefused { message } => {
                write!(f, "FXCM login failed — the venue said: {message}")
            }
            FxcmError::LoginFailed { class, message } => {
                write!(f, "FXCM login failed ({}): {message}", class.label())
            }
            FxcmError::Native { code, message } | FxcmError::SentUnknown { code, message, .. } => {
                write!(f, "FXCM native error {code}: {message}")
            }
        }
    }
}

impl std::error::Error for FxcmError {}

/// The terms a placement SENT, for [`placement_failure`].
struct Sent {
    side: OrderSideWire,
    amount: i32,
    limit: bool,
    rate: f64,
}

/// The error a failed placement call returns: [`FxcmError::SentUnknown`] when its outcome is left open
/// ([`crate::execution::event_mapper::write_left_open`]: a post-send code, or the venue's failure in words that say the
/// order may stand; the shim then wrote the RequestID into the order-id buffer, a shim older than that only for the
/// post-send codes, and filled the offer and account ids before the send), else the plain [`FxcmError::Native`].
fn placement_failure(rc: i32, message: String, ids: [&[c_char]; 3], sent: &Sent) -> FxcmError {
    if !crate::execution::event_mapper::write_left_open(rc, &message) {
        return FxcmError::Native { code: rc, message };
    }
    let [oid, ofid, aid] = ids;
    let request_id = rd(oid);
    let lookup = (!request_id.is_empty()).then(|| {
        Box::new(PendingLookup {
            request_id,
            account_id: rd(aid),
            offer_id: rd(ofid),
            side: sent.side,
            amount: sent.amount,
            limit: sent.limit,
            rate: sent.rate,
        })
    });
    FxcmError::SentUnknown { code: rc, message, lookup }
}

/// Guard against interior NULs before crossing the FFI boundary.
fn cstr(s: &str) -> Result<CString, FxcmError> {
    CString::new(s).map_err(|_| FxcmError::Native {
        code: -100,
        message: "interior NUL byte in argument".into(),
    })
}

/// Read a shim-filled C string buffer back into an owned `String`.
fn rd(b: &[c_char]) -> String {
    // SAFETY: every call site passes a buffer the shim just filled through `cpy`/`emit_json`, both
    // of which NUL-terminate within the length they were given, and the buffer is zero-initialised
    // before the call so an untouched one reads as empty rather than running off the end.
    unsafe { std::ffi::CStr::from_ptr(b.as_ptr()).to_string_lossy().into_owned() }
}

/// The first buffer of a reconcile table read (`forex_connect_orders` / `forex_connect_trades` / `forex_connect_system_properties`).
const TABLE_FIRST_BUFFER: usize = 8192;

/// The buffer of the Offers read (`forex_connect_offers`): 1 MiB, room for thousands of ~240-byte rows. It must hold the
/// WHOLE table the first time, because every `forex_connect_offers` call refreshes the table from the venue
/// ([`Overflow::Fail`]).
const OFFERS_BUFFER: usize = 1 << 20;

const BUFFER: usize = 128;
const ERRBUF: usize = 256;

/// `forex_connect_login_ex`'s error buffer — deliberately larger than [`ERRBUF`].
///
/// The most useful login diagnostic the SDK produces is the `ORA-499` for a bad connection name: it
/// carries the entire host-discovery request URL plus an HTTP code, and 256 bytes truncate it
/// mid-query-string, where the cut is invisible. Truncation is safe either way — the shim copies
/// within the length it is handed — so the only thing at stake is whether the message still reads.
const LOGIN_ERRBUF: usize = 1024;

/// A live ForexConnect session. Dropping it logs out.
pub(crate) struct FxcmSession {
    h: *mut c_void,
    /// The shim this session's handle belongs to. Held so `Drop` cannot race the `OnceLock` — and
    /// so a session can never be served by a different shim from the one that created its handle.
    shim: &'static Shim,
    /// The connection name this session logged in on (`"Demo"` or `"Real"`, the venue's setting, unvalidated):
    /// the subscription write is made on `"Demo"` only ([`crate::instrument::subscription::subscribe_gap`]).
    connection: String,
}

impl FxcmSession {
    /// Log in to FXCM.
    ///
    /// - `url`: host discovery URL, e.g. `https://www.fxcorporate.com/Hosts.jsp`
    /// - `conn`: connection name — `"Demo"` or `"Real"`
    ///
    /// Returns [`FxcmError::Unavailable`] when the shim is not installed on this box, which is the
    /// ordinary unconfigured state and the reason FXCM is NOT RUNNING there.
    pub(crate) fn login(user: &str, pw: &str, url: &str, conn: &str) -> Result<Self, FxcmError> {
        let shim = Shim::get().ok_or(FxcmError::Unavailable)?;
        let (u, p, ur, c) = (cstr(user)?, cstr(pw)?, cstr(url)?, cstr(conn)?);
        settle_after_logout();
        let Some(login_ex) = shim.forex_connect_login_ex else {
            // ⚠ THE OLD-SHIM PATH, and it is the MODAL case for the first release after this
            // change rather than an edge: `.github/workflows/release.yml` attaches `libfcshim.so`
            // as an asset and `deploy/` is forbidden from ever naming it, so a new binary meets
            // whatever shim an operator last installed by hand. This call is byte-identical to the
            // one this function has always made — same four-argument symbol, same arguments — and
            // the failure is the old message plus the remedy, rather than a crash or a drop to
            // paper.
            //
            // SAFETY: four valid NUL-terminated strings, alive across the call. The shim copies
            // what it needs; nothing it returns borrows them.
            let h = unsafe {
                (shim.forex_connect_login)(u.as_ptr(), p.as_ptr(), ur.as_ptr(), c.as_ptr())
            };
            return if h.is_null() {
                Err(FxcmError::LoginFailed {
                    class: LoginFailureClass::ShimPredatesErrorReporting,
                    // ⚠ `describe_shim_path`, never `shim.path` — the path field is the ladder
                    // RUNG that answered, and rung 3 is the bare file name, so on a box whose shim
                    // came off `LD_LIBRARY_PATH` this message used to name no file at all. Saying
                    // which file to replace is the whole job it has.
                    message: format!(
                        "the shim this process opened — {} — exports no `forex_connect_login_ex`, so the \
                         SDK's own account of this failure was discarded before it could be read. \
                         Reinstall it with `just fxcm-package <root> <shim>`.",
                        crate::transport::loader::describe_shim_path(&shim.path)
                    ),
                })
            } else {
                Ok(Self { h, shim, connection: conn.to_string() })
            };
        };
        let mut err = vec![0 as c_char; LOGIN_ERRBUF];
        let mut class: c_int = 0;
        // SAFETY: as the four-argument call above, plus an error buffer passed with its own length
        // (the shim NUL-terminates within it through `cpy`, like every other error buffer here) and
        // a live `c_int` for the class.
        let h = unsafe {
            login_ex(
                u.as_ptr(),
                p.as_ptr(),
                ur.as_ptr(),
                c.as_ptr(),
                err.as_mut_ptr(),
                err.len() as c_int,
                &mut class,
            )
        };
        if h.is_null() {
            return Err(FxcmError::login_failure(
                LoginFailureClass::from_code(class),
                redact_login_text(&rd(&err)),
            ));
        }
        Ok(Self { h, shim, connection: conn.to_string() })
    }

    /// `(account_id, balance)` of the first tradable (non-margin-call) account.
    pub(crate) fn account(&self) -> Result<(String, f64), FxcmError> {
        self.account_read(true)
    }

    /// The id of the account order flow targets (`firstAccount`, the login-time row every placement uses), with no
    /// balance: `forex_connect_account` then refreshes nothing, so this asks the venue nothing.
    pub(crate) fn account_id(&self) -> Result<String, FxcmError> {
        self.account_read(false).map(|(id, _)| id)
    }

    /// `forex_connect_account`, with the balance (an Accounts refresh) or without it (a NULL balance pointer: the shim skips the
    /// refresh and answers the login-time row's id).
    fn account_read(&self, with_balance: bool) -> Result<(String, f64), FxcmError> {
        let mut account = vec![0 as c_char; BUFFER];
        let mut balance = 0f64;
        let bal_out: *mut f64 = if with_balance { &mut balance } else { std::ptr::null_mut() };
        // SAFETY: `self.h` came from this shim's `forex_connect_login`; the buffer and its length agree; `bal_out` is either a live
        // f64 on this frame or NULL, which `forex_connect_account` checks before it refreshes or writes the balance.
        let rc = unsafe {
            (self.shim.forex_connect_account)(
                self.h,
                account.as_mut_ptr(),
                account.len() as i32,
                bal_out,
            )
        };
        if rc != 0 {
            // On a failure the shim writes the reason into `account` (see `forex_connect_account`'s doc).
            return Err(FxcmError::Native {
                code: rc,
                message: failure_text(&rd(&account), "forex_connect_account failed"),
            });
        }
        Ok((rd(&account), balance))
    }

    /// `instrument`'s base unit size on this session's tradable account — the number the shim
    /// multiplies a lot count by before placing (`fcshim.cpp`'s `forex_connect_place`).
    ///
    /// ⚠ **This is the figure that makes `qty` mean the same thing on the way out and on the way
    /// back.** `OrderRequest::qty` is base units everywhere in this workspace and a fill's
    /// `last_qty` is base units too, but the shim's `Amount` is `baseUnit * lots` — so a caller
    /// sending the units it holds elsewhere placed that many LOTS.
    /// [`crate::execution::event_mapper::lots_for`] divides by this and refuses a size that is not an exact
    /// multiple.
    ///
    /// Per-instrument AND per-ACCOUNT, which is why it cannot come from a static table and why
    /// only a live session can answer (the instrument list's lot is one account's word too). [`crate::execution`] caches it per instrument for the life of the session, which is the
    /// scope over which the account cannot change.
    pub(crate) fn base_unit_size(&self, instrument: &str) -> Result<i32, FxcmError> {
        let instr = cstr(instrument)?;
        let mut out = 0i32;
        let mut err = vec![0 as c_char; ERRBUF];
        // SAFETY: as `account` above, plus `instr` alive across the call and `out` a live i32.
        let rc = unsafe {
            (self.shim.forex_connect_base_unit_size)(
                self.h,
                instr.as_ptr(),
                &mut out,
                err.as_mut_ptr(),
                err.len() as i32,
            )
        };
        if rc != 0 {
            return Err(FxcmError::Native { code: rc, message: rd(&err) });
        }
        Ok(out)
    }

    /// Place a resting LIMIT entry `pips_away` from market (buy below ask / sell above bid) so it
    /// does not immediately fill. Returns the ids required to cancel it.
    pub(crate) fn place_limit_entry(
        &self,
        instrument: &str,
        side: OrderSideWire,
        pips_away: i32,
        lots: i32,
        amount: i32,
    ) -> Result<PlacedOrder, FxcmError> {
        let instr = cstr(instrument)?;
        let bs = cstr(side.code())?;
        let mut oid = vec![0 as c_char; BUFFER];
        let mut ofid = vec![0 as c_char; BUFFER];
        let mut aid = vec![0 as c_char; BUFFER];
        let mut err = vec![0 as c_char; ERRBUF];
        let mut rate = 0f64;
        // SAFETY: every buffer is passed with its own length and outlives the call.
        let rc = unsafe {
            (self.shim.forex_connect_place_entry)(
                self.h,
                instr.as_ptr(),
                bs.as_ptr(),
                pips_away,
                lots,
                oid.as_mut_ptr(),
                oid.len() as i32,
                ofid.as_mut_ptr(),
                ofid.len() as i32,
                aid.as_mut_ptr(),
                aid.len() as i32,
                &mut rate,
                err.as_mut_ptr(),
                err.len() as i32,
            )
        };
        if rc != 0 {
            let sent = Sent { side, amount, limit: true, rate };
            return Err(placement_failure(rc, rd(&err), [&oid, &ofid, &aid], &sent));
        }
        Ok(PlacedOrder {
            order_id: rd(&oid).into(),
            offer_id: rd(&ofid),
            account_id: rd(&aid),
            rate,
        })
    }

    /// Place a resting LIMIT entry AT `rate` — the price the caller chose (`forex_connect_place_entry_at`, ABI 2).
    ///
    /// The shim refuses a rate that is off the instrument's price grid (code -10) rather than
    /// rounding it, and the VENUE refuses one on the wrong side of the market (-6, its own words).
    /// A shim that predates ABI 2 has no such entry point: the answer is then an error naming the
    /// remedy, never the fixed-distance entry, which would rest at a price nobody asked for.
    pub(crate) fn place_limit_at(
        &self,
        instrument: &str,
        side: OrderSideWire,
        rate: f64,
        lots: i32,
        amount: i32,
    ) -> Result<PlacedOrder, FxcmError> {
        let Some(place_at) = self.shim.forex_connect_place_entry_at else {
            return Err(self.shim_predates(
                "forex_connect_place_entry_at",
                "place a limit at a requested price",
            ));
        };
        let instr = cstr(instrument)?;
        let bs = cstr(side.code())?;
        let mut oid = vec![0 as c_char; BUFFER];
        let mut ofid = vec![0 as c_char; BUFFER];
        let mut aid = vec![0 as c_char; BUFFER];
        let mut err = vec![0 as c_char; ERRBUF];
        let mut sent = 0f64;
        // SAFETY: as `place_limit_entry` above, with the requested rate passed by value.
        let rc = unsafe {
            place_at(
                self.h,
                instr.as_ptr(),
                bs.as_ptr(),
                rate,
                lots,
                oid.as_mut_ptr(),
                oid.len() as i32,
                ofid.as_mut_ptr(),
                ofid.len() as i32,
                aid.as_mut_ptr(),
                aid.len() as i32,
                &mut sent,
                err.as_mut_ptr(),
                err.len() as i32,
            )
        };
        if rc != 0 {
            let sent = Sent { side, amount, limit: true, rate: sent };
            let message = failure_text(&rd(&err), "forex_connect_place_entry_at failed");
            return Err(placement_failure(rc, message, [&oid, &ofid, &aid], &sent));
        }
        Ok(PlacedOrder {
            order_id: rd(&oid).into(),
            offer_id: rd(&ofid),
            account_id: rd(&aid),
            rate: sent,
        })
    }

    /// Modify the RATE of a resting entry order in place (`forex_connect_edit_order`, ABI 2). Price only; the
    /// order keeps its venue id. Same grid rule and same old-shim answer as [`Self::place_limit_at`].
    pub(crate) fn edit_order_rate(
        &self,
        order_id: &str,
        account_id: &str,
        instrument: &str,
        rate: f64,
    ) -> Result<(), FxcmError> {
        let Some(edit) = self.shim.forex_connect_edit_order else {
            return Err(self.shim_predates("forex_connect_edit_order", "modify a resting order"));
        };
        let (o, a, i) = (cstr(order_id)?, cstr(account_id)?, cstr(instrument)?);
        let mut err = vec![0 as c_char; ERRBUF];
        // SAFETY: three valid strings alive across the call, the rate by value, and the error buffer
        // with its length.
        let rc = unsafe {
            edit(
                self.h,
                o.as_ptr(),
                a.as_ptr(),
                i.as_ptr(),
                rate,
                err.as_mut_ptr(),
                err.len() as i32,
            )
        };
        if rc != 0 {
            return Err(write_failure(
                rc,
                failure_text(&rd(&err), "forex_connect_edit_order failed"),
            ));
        }
        Ok(())
    }

    /// The Rate the VENUE's Orders table holds for `order_id` right now (`forex_connect_order_rate`, a fresh
    /// refresh-table read), plus the instrument's price tick (`0.0` when the shim could not read it).
    ///
    /// `Ok(None)` when this shim has no such export (installed before it existed): the echo is a
    /// diagnostic, so its absence is never a refusal. `Err` is a failed read (the order missing from
    /// the table, a refresh timeout), and callers log it - they never fail the order over it.
    pub(crate) fn order_rate(
        &self,
        order_id: &str,
        account_id: &str,
    ) -> Result<Option<VenueRate>, FxcmError> {
        let Some(read) = self.shim.forex_connect_order_rate else {
            return Ok(None);
        };
        let (o, a) = (cstr(order_id)?, cstr(account_id)?);
        let (mut rate, mut tick) = (0f64, 0f64);
        let mut err = vec![0 as c_char; ERRBUF];
        // SAFETY: two valid strings alive across the call, two out-doubles on this stack frame, and
        // the error buffer with its length.
        let rc = unsafe {
            read(
                self.h,
                o.as_ptr(),
                a.as_ptr(),
                &mut rate,
                &mut tick,
                err.as_mut_ptr(),
                err.len() as i32,
            )
        };
        if rc != 0 {
            return Err(FxcmError::Native {
                code: rc,
                message: failure_text(&rd(&err), "forex_connect_order_rate failed"),
            });
        }
        Ok(Some(VenueRate { rate, tick }))
    }

    /// Look an order up in a FRESH Orders table by the RequestID of a placement whose reply was lost
    /// (`forex_connect_find_order`), checked against everything that placement sent. `Ok(Some(order_id))` found
    /// exactly one; `Ok(None)` the venue does not hold it (it never rested, or a market order filled
    /// and left the table); `Err` could not tell: a refresh failure, more than one row fitting
    /// (`-13`, none claimed), or a shim without the export. The active `confirm` is its caller. Never
    /// from an SDK callback thread; bounded in the shim (`LOOKUP_REFRESH_MS`).
    pub(crate) fn find_order(
        &self,
        p: &PendingLookup,
    ) -> Result<Option<vike_model::OrderVenueId>, FxcmError> {
        let Some(find) = self.shim.forex_connect_find_order else {
            return Err(FxcmError::Native {
                code: -101,
                message: format!(
                    "the shim this process opened — {} — exports no `forex_connect_find_order`, so a placement \
                     whose reply was lost cannot be looked up again. Reinstall the shim built from \
                     this release with `just fxcm-package <root> <shim>`",
                    crate::transport::loader::describe_shim_path(&self.shim.path),
                ),
            });
        };
        let (rq, ac, of, bs) =
            (cstr(&p.request_id)?, cstr(&p.account_id)?, cstr(&p.offer_id)?, cstr(p.side.code())?);
        let mut oid = vec![0 as c_char; BUFFER];
        let mut err = vec![0 as c_char; ERRBUF];
        // SAFETY: four valid strings alive across the call, the amount, flag and rate by value, and
        // two buffers each passed with its own length.
        let rc = unsafe {
            find(
                self.h,
                rq.as_ptr(),
                ac.as_ptr(),
                of.as_ptr(),
                bs.as_ptr(),
                p.amount,
                c_int::from(p.limit),
                p.rate,
                oid.as_mut_ptr(),
                oid.len() as i32,
                err.as_mut_ptr(),
                err.len() as i32,
            )
        };
        match rc {
            0 => Ok(Some(rd(&oid).into())),
            -3 => Ok(None),
            code => Err(FxcmError::Native {
                code,
                message: failure_text(&rd(&err), "forex_connect_find_order failed"),
            }),
        }
    }

    /// Place an immediately-executing TRUE MARKET order (ForexConnect `O2G2::Orders::TrueMarketOpen`).
    /// Unlike [`Self::place_limit_entry`] this is expected to FILL; the returned [`PlacedOrder`]
    /// still carries the ids (a market order can still be canceled while unfilled, and the venue
    /// order id routes the async fill back to its order client id), but its `rate` is `0.0` — the
    /// execution price arrives with the fill on the async event lane, not from the placement call.
    pub(crate) fn place_market(
        &self,
        instrument: &str,
        side: OrderSideWire,
        lots: i32,
        amount: i32,
    ) -> Result<PlacedOrder, FxcmError> {
        let instr = cstr(instrument)?;
        let bs = cstr(side.code())?;
        let mut oid = vec![0 as c_char; BUFFER];
        let mut ofid = vec![0 as c_char; BUFFER];
        let mut aid = vec![0 as c_char; BUFFER];
        let mut err = vec![0 as c_char; ERRBUF];
        // SAFETY: as `place_limit_entry` above.
        let rc = unsafe {
            (self.shim.forex_connect_place_market)(
                self.h,
                instr.as_ptr(),
                bs.as_ptr(),
                lots,
                oid.as_mut_ptr(),
                oid.len() as i32,
                ofid.as_mut_ptr(),
                ofid.len() as i32,
                aid.as_mut_ptr(),
                aid.len() as i32,
                err.as_mut_ptr(),
                err.len() as i32,
            )
        };
        if rc != 0 {
            let sent = Sent { side, amount, limit: false, rate: 0.0 };
            return Err(placement_failure(rc, rd(&err), [&oid, &ofid, &aid], &sent));
        }
        Ok(PlacedOrder {
            order_id: rd(&oid).into(),
            offer_id: rd(&ofid),
            account_id: rd(&aid),
            rate: 0.0,
        })
    }

    /// Cancel a resting order (ids come from [`PlacedOrder`]): [`cancel_answer`]'s reading of what the shim returned.
    pub(crate) fn delete_order(
        &self,
        order_id: &str,
        account_id: &str,
        offer_id: &str,
    ) -> Result<OrderCancelAck, FxcmError> {
        let (o, a, f) = (cstr(order_id)?, cstr(account_id)?, cstr(offer_id)?);
        let mut err = vec![0 as c_char; ERRBUF];
        // SAFETY: three valid strings alive across the call, plus the error buffer and its length.
        let rc = unsafe {
            (self.shim.forex_connect_delete_order)(
                self.h,
                o.as_ptr(),
                a.as_ptr(),
                f.as_ptr(),
                err.as_mut_ptr(),
                err.len() as i32,
            )
        };
        cancel_answer(rc, rd(&err))
    }

    /// Drain the next pending async order event (fill/cancel/reject) as a JSON string, or `None`
    /// when the shim's queue is empty. The exec thread polls this between commands and maps each
    /// event via [`crate::execution::event_mapper::map_fxcm_event`]. Safe to call repeatedly until it returns `None`.
    pub(crate) fn poll_event(&self) -> Result<Option<String>, FxcmError> {
        let mut buffer = vec![0 as c_char; 1024];
        // SAFETY: the buffer is passed with its own length and outlives the call.
        let rc = unsafe {
            (self.shim.forex_connect_poll_event)(self.h, buffer.as_mut_ptr(), buffer.len() as i32)
        };
        match rc {
            0 => Ok(None),
            1 => Ok(Some(rd(&buffer))),
            code => {
                Err(FxcmError::Native { code, message: "forex_connect_poll_event failed".into() })
            }
        }
    }

    /// The session's status as the SDK last stated it (`forex_connect_session_status`, the `O2GSessionStatus` number), or `None`
    /// when the installed shim predates the export. A local read, no round trip.
    pub(crate) fn session_status(&self) -> Option<i32> {
        let read = self.shim.forex_connect_session_status?;
        // SAFETY: `h` is this session's live handle (freed only in `Drop`), and the export reads one atomic through it.
        Some(unsafe { read(self.h) })
    }

    /// [`Self::snapshot`] with the first buffer's size and what an overflow does ([`read_table`]).
    fn snapshot_in(
        &self,
        f: crate::transport::loader::FcTable,
        first: usize,
        overflow: Overflow,
    ) -> Result<String, FxcmError> {
        read_table(
            |buffer| {
                // SAFETY: `f` is one of this shim's own table entry points, and the buffer is passed
                // with the length it was allocated at.
                unsafe { f(self.h, buffer.as_mut_ptr(), buffer.len() as i32) }
            },
            first,
            overflow,
        )
    }

    /// `instrument`'s current `(bid, ask)` (`forex_connect_quote`: one refresh bounded by the shim's pre-send bound, only that
    /// row read). `Ok(None)` when this shim has no such export.
    pub(crate) fn quote(&self, instrument: &str) -> Result<Option<(f64, f64)>, FxcmError> {
        let Some(quote) = self.shim.forex_connect_quote else {
            return Ok(None);
        };
        let name = cstr(instrument)?;
        let (mut bid, mut ask) = (0f64, 0f64);
        let mut err = vec![0 as c_char; ERRBUF];
        // SAFETY: a valid instrument string alive across the call, two live out-doubles, and one buffer passed with its
        // own length that outlives the call.
        let rc = unsafe {
            quote(self.h, name.as_ptr(), &mut bid, &mut ask, err.as_mut_ptr(), err.len() as i32)
        };
        if rc != 0 {
            return Err(FxcmError::Native {
                code: rc,
                message: failure_text(&rd(&err), "forex_connect_quote failed"),
            });
        }
        Ok(Some((bid, ask)))
    }

    /// Close `amount` base units of the open trade `trade_id` (`forex_connect_close_trade`: `TrueMarketClose` + `TradeID`). The
    /// returned [`PlacedOrder`] carries the CLOSING order's ids; the close itself arrives on the event lane as a
    /// ClosedTrades fill. A reply that never came is [`FxcmError::SentUnknown`] with NO lookup (a market close fills at
    /// once and leaves the Orders table, so nothing can find it later): the close may have happened.
    pub(crate) fn close_trade(
        &self,
        trade_id: &str,
        amount: i32,
    ) -> Result<PlacedOrder, FxcmError> {
        let Some(close) = self.shim.forex_connect_close_trade else {
            return Err(FxcmError::Native {
                code: -101,
                message: self.close_gap().map(|gap| gap.to_string()).unwrap_or_default(),
            });
        };
        let id = cstr(trade_id)?;
        let mut oid = vec![0 as c_char; BUFFER];
        let mut ofid = vec![0 as c_char; BUFFER];
        let mut aid = vec![0 as c_char; BUFFER];
        let mut err = vec![0 as c_char; ERRBUF];
        // SAFETY: a valid trade id string alive across the call, the amount by value, and four buffers each passed with
        // its own length that outlive the call.
        let rc = unsafe {
            close(
                self.h,
                id.as_ptr(),
                amount,
                oid.as_mut_ptr(),
                oid.len() as i32,
                ofid.as_mut_ptr(),
                ofid.len() as i32,
                aid.as_mut_ptr(),
                aid.len() as i32,
                err.as_mut_ptr(),
                err.len() as i32,
            )
        };
        closing_reply(rc, &oid, &ofid, &aid, &err, "forex_connect_close_trade failed")
    }

    /// [`Self::close_trade`] never worse than `rate` (`forex_connect_close_trade_limit`: the SDK's Close Limit order, `CL`): it
    /// executes at `rate` or better or is rejected. A shim without the export answers [`Self::close_limit_gap`]'s words.
    pub(crate) fn close_trade_limit(
        &self,
        trade_id: &str,
        amount: i32,
        rate: f64,
    ) -> Result<PlacedOrder, FxcmError> {
        let Some(close) = self.shim.forex_connect_close_trade_limit else {
            return Err(FxcmError::Native {
                code: -101,
                message: self.close_limit_gap().map(|gap| gap.to_string()).unwrap_or_default(),
            });
        };
        let id = cstr(trade_id)?;
        let mut oid = vec![0 as c_char; BUFFER];
        let mut ofid = vec![0 as c_char; BUFFER];
        let mut aid = vec![0 as c_char; BUFFER];
        let mut err = vec![0 as c_char; ERRBUF];
        // SAFETY: a valid trade id string alive across the call, the amount and rate by value, and four buffers each
        // passed with its own length that outlive the call.
        let rc = unsafe {
            close(
                self.h,
                id.as_ptr(),
                amount,
                rate,
                oid.as_mut_ptr(),
                oid.len() as i32,
                ofid.as_mut_ptr(),
                ofid.len() as i32,
                aid.as_mut_ptr(),
                aid.len() as i32,
                err.as_mut_ptr(),
                err.len() as i32,
            )
        };
        closing_reply(rc, &oid, &ofid, &aid, &err, "forex_connect_close_trade_limit failed")
    }

    /// Place ONE exit on the open trade `trade_id` (`forex_connect_place_exit`): `kind` is `"S"` (a stop-loss) or `"L"` (a
    /// take-profit limit), `rate` its price (the shim refuses one off the instrument's grid, code -10), `amount` the
    /// trade's WHOLE amount in base units (the venue refuses a part, `ORA-20134`). The returned [`PlacedOrder`] carries
    /// the exit's ids (a cancel and a modify need them) and the rate the shim sent. A reply that never came is
    /// [`FxcmError::SentUnknown`] WITH the terms a later `confirm` looks the order up by (an exit RESTS, unlike a close).
    pub(crate) fn place_exit(
        &self,
        trade_id: &str,
        side: OrderSideWire,
        kind: &str,
        rate: f64,
        amount: i32,
    ) -> Result<PlacedOrder, FxcmError> {
        let Some(place) = self.shim.forex_connect_place_exit else {
            return Err(FxcmError::Native {
                code: -101,
                message: self.exit_gap().map(|gap| gap.to_string()).unwrap_or_default(),
            });
        };
        let (id, k) = (cstr(trade_id)?, cstr(kind)?);
        let mut oid = vec![0 as c_char; BUFFER];
        let mut ofid = vec![0 as c_char; BUFFER];
        let mut aid = vec![0 as c_char; BUFFER];
        let mut err = vec![0 as c_char; ERRBUF];
        let mut sent_rate = 0f64;
        // SAFETY: two valid strings alive across the call, the rate and amount by value, a live out-double, and four
        // buffers each passed with its own length that outlive the call.
        let rc = unsafe {
            place(
                self.h,
                id.as_ptr(),
                k.as_ptr(),
                rate,
                amount,
                oid.as_mut_ptr(),
                oid.len() as i32,
                ofid.as_mut_ptr(),
                ofid.len() as i32,
                aid.as_mut_ptr(),
                aid.len() as i32,
                &mut sent_rate,
                err.as_mut_ptr(),
                err.len() as i32,
            )
        };
        if rc != 0 {
            // `side` is the EXIT's own side (against the trade): the lookup checks a candidate row against it.
            let sent = Sent { side, amount, limit: kind == "L", rate: sent_rate };
            let message = failure_text(&rd(&err), "forex_connect_place_exit failed");
            return Err(placement_failure(rc, message, [&oid, &ofid, &aid], &sent));
        }
        Ok(PlacedOrder {
            order_id: rd(&oid).into(),
            offer_id: rd(&ofid),
            account_id: rd(&aid),
            rate: sent_rate,
        })
    }

    /// **Make `instrument` (`EUR/USD`) tradable on this login** (`forex_connect_set_subscription`, FXCM's own
    /// `SetSubscriptionStatus`), inside `budget_ms` in total. Returns at once when the row already reads `T`.
    ///
    /// # Errors
    /// [`Self::cannot_subscribe`] (nothing is sent: a `transient` failure, no verdict on the symbol), or
    /// [`crate::instrument::subscription::answer_from_shim`]'s reading of what the shim returned.
    pub(crate) fn subscribe_tradable(
        &self,
        instrument: &str,
        budget_ms: i32,
    ) -> Result<(), crate::instrument::subscription::Failure> {
        use crate::refusals::RefusalFxcmSubscribe;
        let failed = |why: RefusalFxcmSubscribe| crate::instrument::subscription::Failure {
            why,
            transient: false,
        };
        if let Some(gap) = self.cannot_subscribe() {
            // NOTHING was sent, so this is no verdict on the symbol (`transient`): an order is still placed and the
            // shim's own offer lookup judges the row (a row that is `T` trades exactly as it did before this export
            // existed), and the facts lane is not remembered by the node as a refusal of the symbol.
            return Err(crate::instrument::subscription::Failure {
                why: RefusalFxcmSubscribe::CannotItself { instrument: instrument.to_string(), gap },
                transient: true,
            });
        }
        let Some(set) = self.shim.forex_connect_set_subscription else {
            return Err(failed(RefusalFxcmSubscribe::NoExport));
        };
        let (i, s) = match (cstr(instrument), cstr(crate::instrument::subscription::TRADABLE)) {
            (Ok(i), Ok(s)) => (i, s),
            (Err(e), _) | (_, Err(e)) => {
                return Err(failed(RefusalFxcmSubscribe::BadName { error: e.to_string() }));
            }
        };
        let mut out = vec![0 as c_char; ERRBUF];
        // SAFETY: two valid strings alive across the call, the budget by value, and the buffer with its length.
        let rc = unsafe {
            set(self.h, i.as_ptr(), s.as_ptr(), budget_ms, out.as_mut_ptr(), out.len() as i32)
        };
        crate::instrument::subscription::answer_from_shim(
            instrument,
            rc,
            &failure_text(&rd(&out), ""),
        )
    }
}

impl Drop for FxcmSession {
    fn drop(&mut self) {
        // SAFETY: `self.h` is this shim's own live handle and is dropped exactly once — `FxcmSession`
        // is neither `Copy` nor `Clone`, so no second owner can log the same handle out.
        unsafe { (self.shim.forex_connect_logout)(self.h) };
        *LAST_LOGOUT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    }
}

/// When the last session of this process finished its `forex_connect_logout`.
static LAST_LOGOUT: Mutex<Option<Instant>> = Mutex::new(None);

/// How long a login waits after a logout. FXCM still counts an account's previous session as open for a
/// moment after the client-side logout returns: 2026-10-24 09:11 UTC the replacement start's login, made
/// right after the old adapter was torn down, was answered `User or connection doesn't exist.` for a VALID
/// account. Five seconds is a guess at "a moment" (UNMEASURED); a login that still meets the conflict is
/// retried on the normal schedule, so this only makes the first failure rarer. It costs nothing when no
/// session was logged out within the last five seconds, which includes every login of a fresh process.
const LOGOUT_SETTLE: Duration = Duration::from_secs(5);

/// How much of [`LOGOUT_SETTLE`] is left at `now`, given when the last logout finished. Pure.
fn settle_wait(last_logout: Option<Instant>, now: Instant) -> Duration {
    last_logout.map_or(Duration::ZERO, |at| {
        LOGOUT_SETTLE.saturating_sub(now.saturating_duration_since(at))
    })
}

/// Sleep out what is left of [`LOGOUT_SETTLE`] since the last logout, before a login.
fn settle_after_logout() {
    let last = *LAST_LOGOUT.lock().unwrap_or_else(PoisonError::into_inner);
    let wait = settle_wait(last, Instant::now());
    if !wait.is_zero() {
        tracing::info!(
            venue = "fxcm",
            wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
            "fxcm: a session was logged out moments ago; the next login waits for the venue to close it"
        );
        std::thread::sleep(wait);
    }
}

// The ForexConnect session is a single-owner native handle; it is not safe to share across
// threads. `FxcmSession` is deliberately neither `Send` nor `Sync` (raw pointer field).

#[path = "sys_tests.rs"]
#[cfg(test)]
mod sys_tests;

#[path = "sys_property_tests.rs"]
#[cfg(test)]
mod sys_property_tests;
