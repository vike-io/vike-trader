//! **okx's ACCOUNT MODES, read at every start and healed when the account can be healed** (owner rule
//! 2026-10-26: a user trades ANY ticker with no hand step; when the account's own mode blocks a valid
//! ticker the bridge fixes it through the API when the API allows it, else says WHY in words).
//!
//! This adapter orders NET positions (`posSide: net`, `crate::execution::rest::VenueRestOkx::build_order_params`),
//! and an account in `long_short_mode` refuses every such order. Before this module the bridge only
//! REPORTED the mode (`crate::account::leverage::check_account_config`, and only for an account that states
//! a leverage), so a long/short account failed each order with the venue's own parameter error.
//!
//! | what | read | written |
//! |---|---|---|
//! | position mode | `GET /api/v5/account/config` `posMode` | `POST /api/v5/account/set-position-mode` `net_mode`, ONLY when the account is flat |
//! | account level | the same row's `acctLv` | NOTHING: named in words ([`level_note`]) |
//!
//! # The rule ([`settle_modes`])
//!
//! 1. `net_mode` already: nothing is written (idempotent; the probe costs one signed GET per start).
//! 2. `long_short_mode`: the account must be FLAT first, read three ways: no position with a non-zero
//!    `pos` (every instrument type), no resting order (`orders-pending`), no resting stop
//!    (`orders-algo-pending`, `ordType=conditional`), and, while okx's row lists `trailing`, no resting
//!    trailing order (`ordType=move_order_stop`): the two algo kinds this adapter places. A read that
//!    fails reads as NOT flat (no write, the reason says which read). Anything else the venue counts
//!    (an algo order of a kind we never place) is the venue's own refusal to word.
//! 3. Flat: ONE `set-position-mode`, then the account is READ BACK ("never assume it worked", decision
//!    0182's rule): [`ModeHealOutcome::Switched`] only when the venue now says `net_mode`. The read-back
//!    follows a refused or timed-out write too, because a lost answer may hide a switch that landed.
//! 4. Not flat, refused by the venue, or not read back: [`ModeHealOutcome::Refused`] with what blocks, in
//!    words, and the account is left exactly as it was. The bridge never closes a position or cancels an
//!    order to make room for the switch.
//!
//! # Tiers
//!
//! **The rule runs on the SIMULATED (demo) network only; a live (real-money) account is never read and
//! never written for a mode** (owner ruling 2026-10-26: no exchange write on a live account).
//! okx has ONE host for both networks and the tier is the `x-simulated-trading: 1` header, so the gate is
//! the very transport that would send the request: [`RestTransportJson::network`] is the test network
//! only for a transport that sends the header (`crate::transport::client::rest_transport`), defaults to the MAIN
//! network (a transport that does not say is the real network), and [`settle_modes`] answers
//! [`ModeHealOutcome::LeftAlone`] with no request otherwise, whatever tier label the account row states. A
//! live account therefore starts exactly as it did before this module (its start still posts the
//! leverage, which is older and is not a mode), and a net order that a long/short live account has
//! refused is worded at the order ([`explain_refusal`]): the bridge changes no live account's mode, and
//! the hand fix is named. No setting was added.
//!
//! # What this does NOT do
//!
//! * The probe that WRITES is a START probe. A mode flipped on the venue while the engine runs is healed at
//!   the next start (`account.active` off and on); in between it is only WATCHED: the reconcile client
//!   reads `posMode` once per pass on the simulated network ([`read_position_mode`]) and says so, once
//!   per flip ([`watch_verdict`]), at `error!`. The watch writes nothing.
//! * It never touches the account LEVEL. A Simple-mode account (`acctLv` 1) is named in words and left as
//!   it is. `set-account-level` is reachable with a trade key (the demo account, at level 3, was answered
//!   success for a write to level 3, 2026-10-26, `okx_modes_probes_smoke`), but a switch UP from level 1
//!   cannot be drilled on a level-3 account, OKX's page (read from memory, not verified here) says the
//!   first switch is taken on its web or app, and the write changes how the account's margin works. It
//!   is the one open item of the owner's rule for this venue.
//! * The gatewayhub lane's stated-leverage probe (decision 0182) still refuses a long/short account
//!   BEFORE this runs, so a figure stated for such an account is applied from the start AFTER the heal.
//!
//! The answers' shapes: `account/config`'s `posMode` and `acctLv` are measured on the demo host (the
//! 2026-10-26 read of `tests/okx_leverage_smoke.rs`); `tests/okx_modes_smoke.rs` is the live drill of
//! the write, the refusal and the read-back, and its `MEASURED` lines are the record.

use crate::signer::OkxV5Signer;
use serde_json::{Value, json};
use vike_bridge_core::json::json_number;
use vike_bridge_core::transport::VenueApiError;
use vike_bridge_core::transport::json::RestTransportJson;
use vike_bridge_core::venue_adapter::ModeHealOutcome;
use vike_model::{PositionMode, VenueNetwork};

use crate::account::identity::PATH_ACCOUNT_CONFIG;
use crate::execution::rest::{PATH_ORDERS_ALGO_PENDING, PATH_ORDERS_PENDING, PATH_POSITIONS};
use crate::refusals::{RefusalOkxMode, RefusalOkxModeSwitch, RefusalOkxOrder};
use crate::transport::client::unwrap_okx;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;

/// `POST /api/v5/account/set-position-mode`.
pub const PATH_SET_POSITION_MODE: &str = "/api/v5/account/set-position-mode";

/// The one position mode this adapter orders in (`posSide: net`).
const NET: &str = "net_mode";
/// The other word the venue documents; a mode outside the two is not guessed at.
const LONG_SHORT: &str = "long_short_mode";

/// The account's position mode from okx's `posMode` word: `net_mode` is [`PositionMode::OneWay`] (the
/// mode this adapter orders in), `long_short_mode` [`PositionMode::Hedge`], and any other word
/// [`PositionMode::Unknown`] (a mode outside the two is not guessed at). PURE.
#[must_use]
pub fn position_mode(word: &str) -> PositionMode {
    match word {
        NET => PositionMode::OneWay,
        LONG_SHORT => PositionMode::Hedge,
        _ => PositionMode::Unknown,
    }
}

/// The start probe's whole answer: what it found and did about the position mode
/// ([`ModeHealOutcome::Right`] is `net_mode` already, [`ModeHealOutcome::Switched`] a flat
/// `long_short_mode` account switched and read back as `net_mode`), and a note about the account level
/// when the level is one the venue may refuse swap orders on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModesReport {
    pub position: ModeHealOutcome,
    pub level: Option<String>,
}

/// The account level in words when it is `1` (Simple mode, the level of a fresh account). `None` for any
/// other level: no claim is made about 2, 3 or 4. PURE, over `data[0]` of `account/config`.
#[must_use]
pub fn level_note(row: &Value) -> Option<String> {
    (row.get("acctLv").and_then(json_number) == Some(1.0))
        .then(|| RefusalOkxMode::SimpleModeLevel.to_string())
}

/// The venue's words for a refused order, with the account's position mode named when the venue's answer
/// points at it. OKX answers a net order on a long/short account `51000`, `Parameter posSide error` (measured
/// on the demo host, `tests/okx_modes_smoke.rs`), which names a parameter and not the account setting
/// behind it, so the operator who reads only the order's refusal would be left to guess. Any other
/// answer passes through UNCHANGED. The sentence says "usually" because the venue's answer is all that
/// is known here; the start's own sentence ([`ModeHealOutcome::Refused`], in the daemon's log) says what
/// blocked the switch.
///
/// The decision is the FAILED CALL's (`is_pos_side_refusal` of `refused`), never this bridge's rendering of
/// it: a cash retry's sentence carries the first answer's words too, and they decide nothing.
///
/// `network` is the sending transport's own answer ([`RestTransportJson::network`]): on the main network the
/// bridge changes no account mode, so the sentence names the hand fix instead of promising a switch.
///
/// `first` is the first answer's words when the refusal is a spot order's second try as cash
/// (`crate::execution::rest::class`'s `post_order_params`): the words are then [`RefusalOkxOrder::CashRetryRefused`]'s,
/// never the venue's alone. The answer is the record's refusal: its `checked_error()` the error.
///
/// `refused` is the failed call: its words are the refusal's, and its code says whether the call reached the venue
/// (`0`: it never left this host, so the refusal is NOT SENT in the same words, `RefusalBridgeCoreOrder::words_of`).
#[must_use]
pub fn explain_refusal(
    refused: &VenueApiError,
    first: Option<&str>,
    network: VenueNetwork,
) -> Box<dyn vike_errors::ErrorEnum> {
    let words: Box<dyn vike_errors::ErrorEnum> = match first {
        Some(first) => {
            let (again, first) = (refused.msg.trim().to_string(), first.to_string());
            if refused.code == 0 {
                Box::new(RefusalOkxOrder::CashRetryRefusedNotSent { again, first })
            } else {
                Box::new(RefusalOkxOrder::CashRetryRefused { again, first })
            }
        }
        None => Box::new(RefusalBridgeCoreOrder::words_of(refused)),
    };
    if !is_pos_side_refusal(refused) {
        return words;
    }
    let msg = words.to_string().trim_end().to_string();
    if network != VenueNetwork::Testnet {
        return Box::new(RefusalOkxOrder::PosSideLive { msg });
    }
    Box::new(RefusalOkxOrder::PosSideTestnet { msg })
}

/// Whether `refused` is the venue's parameter error naming `posSide`: its code `51000` ("Parameter {param0}
/// error") first, then the parameter, which that generic code does not carry, from the VENUE's own words
/// (`crate::instrument::is_td_mode_refusal` reads the same code's `tdMode` so). A call that never reached the
/// venue (code `0`) and every other code are not it, whatever their words say.
fn is_pos_side_refusal(refused: &VenueApiError) -> bool {
    refused.code == 51000 && refused.msg.contains("posSide")
}

/// A signed GET on the short-timeout, rate-gate-exempt path (a start-time read, never an order).
fn read<T: RestTransportJson>(
    transport: &T,
    signer: &OkxV5Signer,
    base_url: &str,
    path: &'static str,
    params: &[(&str, Value)],
) -> Result<Value, RefusalOkxMode> {
    transport
        .signed_requery(base_url, path, "GET", params, signer)
        .and_then(unwrap_okx)
        .map_err(|e| RefusalOkxMode::Unread { path, why: e.to_string() })
}

/// `data[0]` of `account/config`.
fn config<T: RestTransportJson>(
    transport: &T,
    signer: &OkxV5Signer,
    base_url: &str,
) -> Result<Value, RefusalOkxMode> {
    let data = read(transport, signer, base_url, PATH_ACCOUNT_CONFIG, &[])?;
    data.get(0).cloned().ok_or(RefusalOkxMode::ConfigNoRow { path: PATH_ACCOUNT_CONFIG })
}

/// The instruments with a non-zero position in the unwrapped `positions` answer (every instrument
/// type). PURE. An unreadable `pos` is NOT flat: the row is listed, because an unreadable size must
/// not read as no position.
#[must_use]
pub fn open_positions(data: &Value) -> Vec<String> {
    data.as_array()
        .into_iter()
        .flatten()
        .filter(|row| row.get("pos").and_then(json_number).is_none_or(|pos| pos != 0.0))
        .map(|row| row.get("instId").and_then(Value::as_str).unwrap_or("?").to_string())
        .collect()
}

/// What keeps the account from being flat, in words (empty = flat), or the read that failed. Three
/// reads, each over every instrument type: positions, resting orders, resting conditional stops; with
/// `trailing`, a fourth: the resting trailing orders (`ordType=move_order_stop`, which cannot share the
/// stops' request), failing as the others do (a failed read is not flat).
fn blockers<T: RestTransportJson>(
    transport: &T,
    signer: &OkxV5Signer,
    base_url: &str,
    trailing: bool,
) -> Result<Vec<String>, RefusalOkxMode> {
    let mut out = Vec::new();
    let positions = open_positions(&read(transport, signer, base_url, PATH_POSITIONS, &[])?);
    if !positions.is_empty() {
        out.push(format!("{} open position(s) ({})", positions.len(), positions.join(", ")));
    }
    let count = |data: &Value| data.as_array().map_or(0, Vec::len);
    let orders = count(&read(transport, signer, base_url, PATH_ORDERS_PENDING, &[])?);
    if orders > 0 {
        out.push(format!("{orders} resting order(s)"));
    }
    let stops = count(&read(
        transport,
        signer,
        base_url,
        PATH_ORDERS_ALGO_PENDING,
        &[("ordType", json!("conditional"))],
    )?);
    if stops > 0 {
        out.push(format!("{stops} resting stop(s)"));
    }
    if trailing {
        let trailing_orders = count(&read(
            transport,
            signer,
            base_url,
            PATH_ORDERS_ALGO_PENDING,
            &[("ordType", json!("move_order_stop"))],
        )?);
        if trailing_orders > 0 {
            out.push(format!("{trailing_orders} resting trailing order(s)"));
        }
    }
    Ok(out)
}

/// The refusal sentence: the account is long/short, the bridge orders net, and `blocker` is what stopped the
/// switch. Names the way out ([`RefusalOkxMode::LongShortBlocked`]).
fn blocked(blocker: RefusalOkxModeSwitch) -> ModeHealOutcome {
    ModeHealOutcome::Refused(RefusalOkxMode::LongShortBlocked { blocker }.to_string())
}

/// **The start probe** (module doc): read the account's modes, and switch a flat long/short account to
/// net. Never panics, never fails a start: every outcome is a [`ModesReport`] the caller announces. The
/// flat check reads the resting TRAILING orders too while okx's row lists `trailing`
/// ([`crate::execution::rest::trailing_listed`]; [`settle_modes_with`] states it by hand).
pub fn settle_modes<T: RestTransportJson>(
    transport: &T,
    signer: &OkxV5Signer,
    base_url: &str,
) -> ModesReport {
    settle_modes_with(transport, signer, base_url, crate::execution::rest::trailing_listed())
}

/// [`settle_modes`] with its flat check's trailing read on (`trailing`) or off, whatever okx's row lists:
/// the offline suite pins both sides of the gate with it.
pub fn settle_modes_with<T: RestTransportJson>(
    transport: &T,
    signer: &OkxV5Signer,
    base_url: &str,
    trailing: bool,
) -> ModesReport {
    // The gate (owner ruling 2026-10-26: no exchange write on a live account): only a transport that sends
    // the simulated-trading header is probed; the real network is left alone with no request.
    if transport.network() != VenueNetwork::Testnet {
        return ModesReport { position: ModeHealOutcome::LeftAlone, level: None };
    }
    let row = match config(transport, signer, base_url) {
        Ok(row) => row,
        Err(why) => {
            return ModesReport { position: ModeHealOutcome::Unread(why.to_string()), level: None };
        }
    };
    let level = level_note(&row);
    let position = match row.get("posMode").and_then(Value::as_str) {
        Some(word) => match position_mode(word) {
            PositionMode::OneWay => ModeHealOutcome::Right,
            PositionMode::Hedge => switch_to_net(transport, signer, base_url, trailing),
            PositionMode::Unknown => ModeHealOutcome::Unread(
                RefusalOkxMode::PositionModeUnknown { word: word.to_string() }.to_string(),
            ),
        },
        None => ModeHealOutcome::Unread(RefusalOkxMode::PositionModeAbsent.to_string()),
    };
    ModesReport { position, level }
}

/// What the mode watch ([`watch_verdict`]) says about one pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchVerdict {
    /// Nothing changed (or the word is neither of the two known ones: nothing is guessed).
    Fine,
    /// The account is in long/short mode and the previous pass did not say so (or there was none).
    LongShort,
    /// The account was long/short at the previous pass and reads `net_mode` now.
    BackToNet,
}

/// **The mode watch's read**: the account's `posMode` word, on the SIMULATED network only (the start
/// probe's gate: a live account is never read for a mode, so `Ok(None)` and no request there). A read
/// that fails is an `Err` the caller logs and goes on from; it writes nothing.
pub fn read_position_mode<T: RestTransportJson>(
    transport: &T,
    signer: &OkxV5Signer,
    base_url: &str,
) -> Result<Option<String>, RefusalOkxMode> {
    if transport.network() != VenueNetwork::Testnet {
        return Ok(None);
    }
    let row = config(transport, signer, base_url)?;
    Ok(row.get("posMode").and_then(Value::as_str).map(str::to_string))
}

/// PURE. The watch's verdict for the word read now, given whether the previous pass found long/short
/// (`None`: no earlier pass), and what to remember for the next one. Only a CHANGE speaks, so a long/short
/// account is reported once, not once a pass; a word outside the two known ones changes nothing.
#[must_use]
pub fn watch_verdict(was_long_short: Option<bool>, pos_mode: &str) -> (WatchVerdict, Option<bool>) {
    let now = match position_mode(pos_mode) {
        PositionMode::Hedge => true,
        PositionMode::OneWay => false,
        PositionMode::Unknown => return (WatchVerdict::Fine, was_long_short),
    };
    let verdict = match (was_long_short, now) {
        (Some(true), true) | (None | Some(false), false) => WatchVerdict::Fine,
        (_, true) => WatchVerdict::LongShort,
        (Some(true), false) => WatchVerdict::BackToNet,
    };
    (verdict, Some(now))
}

/// The write half of [`settle_modes`]: flat check, one `set-position-mode`, read back.
fn switch_to_net<T: RestTransportJson>(
    transport: &T,
    signer: &OkxV5Signer,
    base_url: &str,
    trailing: bool,
) -> ModeHealOutcome {
    match blockers(transport, signer, base_url, trailing) {
        Err(why) => return blocked(RefusalOkxModeSwitch::FlatUnread { why: Box::new(why) }),
        Ok(found) if !found.is_empty() => {
            return blocked(RefusalOkxModeSwitch::NotFlat { found: found.join("; ") });
        }
        Ok(_) => {}
    }
    let written = transport
        .signed(base_url, PATH_SET_POSITION_MODE, "POST", &[("posMode", json!(NET))], signer)
        .and_then(unwrap_okx);
    // Read back whatever the write answered: a timed-out POST may have landed, and only the venue's
    // own word for the mode says so.
    match (written, config(transport, signer, base_url)) {
        (_, Ok(row)) if row.get("posMode").and_then(Value::as_str) == Some(NET) => {
            ModeHealOutcome::Switched
        }
        (Err(e), _) => blocked(RefusalOkxModeSwitch::WriteRefused { code: e.code, msg: e.msg }),
        (Ok(_), Ok(row)) => blocked(RefusalOkxModeSwitch::NotSwitched {
            mode: row.get("posMode").and_then(Value::as_str).unwrap_or("?").to_string(),
        }),
        (Ok(_), Err(why)) => blocked(RefusalOkxModeSwitch::ReadBackFailed { why: Box::new(why) }),
    }
}

/// Say what [`settle_modes`] found, at the level it deserves: a switch is a WARN (an account setting
/// moved), a refusal an ERROR (every order of this account will be refused by the venue), an unreadable
/// mode a WARN. The account id is never logged and no credential is in any sentence.
pub fn announce(report: &ModesReport, symbol: &str) {
    match &report.position {
        ModeHealOutcome::Right => {
            tracing::debug!(target: "vike_okx", %symbol, "account position mode is net_mode");
        }
        ModeHealOutcome::Switched => {
            tracing::warn!(target: "vike_okx", %symbol, "the account was in long_short_mode and flat: switched it to net_mode (set-position-mode), read back as net_mode");
        }
        ModeHealOutcome::Unread(why) => {
            tracing::warn!(target: "vike_okx", %symbol, %why, "the account's position mode could not be settled (continuing: the venue judges each order)");
        }
        ModeHealOutcome::Refused(why) => {
            tracing::error!(target: "vike_okx", %symbol, %why, "OKX will refuse this account's orders");
        }
        ModeHealOutcome::LeftAlone => {
            tracing::debug!(target: "vike_okx", %symbol, "not the simulated network: the bridge reads and writes no account mode here");
        }
    }
    if let Some(note) = &report.level {
        tracing::error!(target: "vike_okx", %symbol, %note, "account level");
    }
}

#[cfg(test)]
#[path = "modes_tests.rs"]
mod modes_tests;
