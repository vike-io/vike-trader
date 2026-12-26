//! The table reads: one shim snapshot into a JSON string (its buffer and overflow rule) and the session's reads built on it.

use std::ffi::c_char;

use super::failure::failure_text;
use super::{FxcmError, FxcmSession, OFFERS_BUFFER, TABLE_FIRST_BUFFER, rd};

/// What a table read does when the table does not fit its buffer (the shim returns the FULL length needed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Overflow {
    /// Read again at the exact size. Right for a read that is the same table the second time (the login-time
    /// properties; a reconcile table, whose second read is a second refresh of a table of a few rows).
    Regrow,
    /// The overflow is an error naming the size, and the shim is NOT called a second time. For a read whose
    /// every call is a venue refresh: a retry would double the wait, and the table returned would be the second
    /// refresh's, not the one the first call measured.
    Fail,
}

/// Run one table read, `call(buffer)` being the shim's entry point over a zeroed buffer of the length it is
/// handed, and return the JSON it wrote. A negative return is a FAILED read and never an empty array (the shim
/// writes the reason into the buffer: see [`failure_text`]); an empty table is the venue saying the table is
/// empty, which the reconcile parsers read as "flat". Pure but for `call`, so a scripted shim drives it.
pub(super) fn read_table(
    mut call: impl FnMut(&mut [c_char]) -> i32,
    first: usize,
    overflow: Overflow,
) -> Result<String, FxcmError> {
    let mut cap = first;
    loop {
        let mut buffer = vec![0 as c_char; cap];
        let rc = call(&mut buffer);
        if rc < 0 {
            return Err(FxcmError::Native {
                code: rc,
                message: failure_text(&rd(&buffer), "table snapshot failed"),
            });
        }
        let needed = rc as usize;
        if needed < cap {
            return Ok(rd(&buffer));
        }
        match overflow {
            // The table didn't fit — retry once at the exact size the shim asked for.
            Overflow::Regrow => cap = needed + 1,
            Overflow::Fail => {
                return Err(FxcmError::Native {
                    code: rc,
                    message: format!(
                        "the table is {needed} bytes and this read's buffer is {cap}; it is not read a \
                         second time (every call refreshes it from the venue)"
                    ),
                });
            }
        }
    }
}

impl FxcmSession {
    /// Read one reconcile table snapshot (`forex_connect_orders` / `forex_connect_trades`) as a JSON array string, growing
    /// the buffer once if the first read reports it was too small (the shim returns the FULL length
    /// needed). Read-only; used by the reconcile session thread ([`crate::reconcile`]).
    fn snapshot(&self, f: crate::transport::loader::FcTable) -> Result<String, FxcmError> {
        self.snapshot_in(f, TABLE_FIRST_BUFFER, Overflow::Regrow)
    }

    /// The current Orders table (resting entry/limit/stop working orders) as a JSON array string —
    /// the reconcile order-status snapshot. See [`crate::reconcile::parse_orders`].
    pub(crate) fn orders_json(&self) -> Result<String, FxcmError> {
        self.snapshot(self.shim.forex_connect_orders)
    }

    /// The current Trades table (open positions) as a JSON array string — reconcile derives both the
    /// net position report and the per-open-trade fill report from it. See
    /// [`crate::reconcile::parse_positions`] / [`crate::reconcile::parse_fills`].
    pub(crate) fn trades_json(&self) -> Result<String, FxcmError> {
        self.snapshot(self.shim.forex_connect_trades)
    }

    /// The login's SYSTEM PROPERTIES as one JSON object of strings (`forex_connect_system_properties`): where the
    /// account's currency lives (`BASE_CRNCY`, [`crate::account::quote_rate::account_currency`]). `Ok(None)` when this
    /// shim has no such export (installed before it existed): the caller says so by name and falls back, it
    /// never treats the absence as a currency. A login-time read, so it asks the venue nothing.
    pub(crate) fn system_properties_json(&self) -> Result<Option<String>, FxcmError> {
        self.shim.forex_connect_system_properties.map(|f| self.snapshot(f)).transpose()
    }

    /// The CURRENT Offers table as a JSON array (`forex_connect_offers`, a refresh-table request): the source of a
    /// conversion rate and of a symbol's grid ([`crate::account::quote_rate::facts_from_offers`]). `Ok(None)`
    /// when this shim has no such export, like [`Self::system_properties_json`].
    ///
    /// ONE refresh per call: the buffer is [`OFFERS_BUFFER`] (room for thousands of rows; FXCM lists a few
    /// hundred instruments at most), and a table that still does not fit is an error, never a second call, because
    /// the shim refreshes the table from the venue on EVERY call (a regrow-and-retry would be a second refresh and
    /// the table returned would be the second one).
    pub(crate) fn offers_json(&self) -> Result<Option<String>, FxcmError> {
        self.shim
            .forex_connect_offers
            .map(|f| self.snapshot_in(f, OFFERS_BUFFER, Overflow::Fail))
            .transpose()
    }

    /// The account's TRAITS as one JSON object (`forex_connect_account_traits`): `maintenance_type` ("0" is a netting account),
    /// `account_kind`, `hedge_margin_pct`. A login-time read of the row `firstAccount` holds, so it asks the venue
    /// nothing. `Ok(None)` when this shim has no such export (installed before it existed): the account's mode is then
    /// UNKNOWN ([`crate::execution::close::position_mode`]), never assumed.
    pub(crate) fn account_traits_json(&self) -> Result<Option<String>, FxcmError> {
        self.shim.forex_connect_account_traits.map(|f| self.snapshot(f)).transpose()
    }

    /// The account's OPEN trades as a JSON array (`forex_connect_open_trades`, a fresh bounded read): the close planner's input
    /// ([`crate::execution::close::parse_open_trades`]). A shim without the export answers [`Self::close_gap`]'s words.
    pub(crate) fn open_trades_json(&self) -> Result<String, FxcmError> {
        match self.shim.forex_connect_open_trades {
            Some(f) => self.snapshot(f),
            None => Err(FxcmError::Native {
                code: -101,
                message: self.close_gap().map(|gap| gap.to_string()).unwrap_or_default(),
            }),
        }
    }

    /// The account's resting trade-bound EXITS as a JSON array (`forex_connect_open_exits`, a fresh bounded read): the exit binder's
    /// input ([`crate::execution::exit::parse_open_exits`]). A shim without the export answers [`Self::exit_gap`]'s words.
    pub(crate) fn open_exits_json(&self) -> Result<String, FxcmError> {
        match self.shim.forex_connect_open_exits {
            Some(f) => self.snapshot(f),
            None => Err(FxcmError::Native {
                code: -101,
                message: self.exit_gap().map(|gap| gap.to_string()).unwrap_or_default(),
            }),
        }
    }
}
