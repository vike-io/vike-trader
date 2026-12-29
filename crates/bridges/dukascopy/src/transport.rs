//! The JSON-lines stdio protocol between `ExecutionClientDukascopy` and the JForex sidecar.
//!
//! One compact JSON object per line. Rust → sidecar: [`SidecarCommand`] (tag `cmd`).
//! Sidecar → Rust: [`Envelope`] (tag `kind`); the `event` payload is the canonical
//! [`Event`] tagged union, so the Rust side needs no venue mapping at all. Parse
//! failures return `None` — callers log-and-skip (forward compatibility, never a
//! crash on a bad line). Both directions derive Serialize AND Deserialize so the
//! fake test bridge can speak the protocol in reverse.

use serde::{Deserialize, Serialize};
use vike_model::events::Event;
use vike_model::{OrderRequest, OrderType, OrderVenueId};

/// Rust → sidecar command. `order` is the `OrderRequest` serde shape verbatim —
/// `crates/vike-model/src/orders/order.rs` is the single schema authority for both sides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "lowercase")]
pub enum SidecarCommand {
    Submit {
        order: Box<OrderRequest>,
    },
    Cancel {
        order_client_id: String,
    },
    /// Modify a RESTING (`OPENED`) order in place: the new TOTAL quantity in UNITS and/or the new limit price.
    /// JForex has no modify request, it has `IOrder.setRequestedAmount` / `setOpenPrice`, each answered by an
    /// `ORDER_CHANGED_OK` / `ORDER_CHANGED_REJECTED` message that the sidecar maps to `OrderModified` /
    /// `OrderModifyRejected`. An absent field leaves that term alone.
    Modify {
        order_client_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_qty: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_price: Option<f64>,
        /// The new TRIGGER of a stop-limit or an if-touched order (`ExecutionClient::modify_trigger`); `new_price` then
        /// names the limit to KEEP (the SDK states no slippage back, so the sidecar recomputes it from the two). Absent
        /// on every other modify, whose line is the bytes it always was. A jar that does not announce `trigger-entry`
        /// is never sent one (`crate::execution`'s `FEATURE_TRIGGER_ENTRY`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_trigger_price: Option<f64>,
        #[serde(default)]
        timestamp: i64,
    },
    /// Start live quotes for these instruments (the wire spelling: six letters for a currency pair or a metal,
    /// `EURUSD`, `XAUUSD`, and the SDK's slashed name for a CFD, `COPPER.CMD/USD`): the price lane
    /// (`crate::feed`). The sidecar answers with `tick` envelopes for them and for no other instrument, and
    /// only after this command, so nothing is priced at login. Additive: an old jar logs the unknown command and
    /// skips it (the client does not send it to a jar that did not announce `ticks`).
    Subscribe {
        symbols: Vec<String>,
    },
    /// Stop the `tick` envelopes of these instruments (the order path's own subscriptions are untouched).
    Unsubscribe {
        symbols: Vec<String>,
    },
    /// Ask what the VENUE holds NOW: the sidecar answers with ONE [`Envelope::Recon`] carrying the same `id`, listing
    /// every order the venue shows (with its stop-loss and take-profit) and the net position per instrument
    /// (`ReconSnapshot.java`). The node's reconcile client (`crate::reconcile`) is its one sender. Additive: an old
    /// jar logs the unknown command and skips it, so the client does not send it to a jar that did not announce
    /// `recon` (`crate::execution`'s `FEATURE_RECONCILE`).
    Recon {
        id: u64,
    },
    Shutdown,
}

/// Sidecar → Rust envelope. Exactly one of `ready` | `fatal` opens the stream
/// (the handshake); `event` lines carry the canonical [`Event`].
///
/// `position` (additive, netting-truth law A7): the sidecar's AUTHORITATIVE per-instrument net
/// position — signed size in units and the signed-amount-weighted average of its remaining
/// per-order open prices — emitted right after every fill it reports. JForex is
/// position-per-order and the sidecar realizes netted closes at EACH order's own entry, so the
/// Rust blended fold can drift in (realized, avg) while net size agrees; this line carries the
/// venue truth the exec client re-anchors against (see `execution/netting.rs`). Back-compatible both
/// directions: an old Rust reader sees an unknown `kind` and logs-and-skips; a new reader with
/// an old jar simply never receives the line (no re-anchor — pre-fix behavior).
///
/// `tick` (additive, the price lane): one live quote of an instrument a `subscribe` command asked for. Back-compatible
/// both ways like `position`: a jar emits it only after a `subscribe` an old Rust reader never sends (and an old
/// reader would log-and-skip the unknown kind anyway), and a new reader with an old jar never receives one and
/// never sends the command (the `ticks` feature word of `ready` is what it checks first).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Envelope {
    Ready {
        account: String,
        /// `IAccount.getBalance()`: the vendor's Javadoc calls it the balance of the PREVIOUS END-OF-DAY processing, so
        /// it is fresh only at start. Its one consumer is `crate::account::ready_balance` (the engine's balance, for a USD account
        /// on a USD-quoted mount); a missing key reads 0.0, which that module does not adopt.
        #[serde(default)]
        balance: f64,
        /// What this jar can do beyond the original protocol (additive): `"modify"` = it understands the
        /// `modify` command. An old jar sends none, which the client reads as "cannot modify" and answers a
        /// modify with an explicit refusal instead of writing a command nobody will answer.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        features: Vec<String>,
        /// The account's own currency as the SDK states it (`IAccount.getAccountCurrency()`, an ISO code: `USD`),
        /// the fact the multi-currency money (decision 0183) hangs on. Additive both ways: a jar from before it
        /// sends none (read as "not stated", never as USD: `crate::feed::QuoteBus::account_currency`), and a
        /// reader from before it ignores the unknown key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        currency: Option<String>,
    },
    Event {
        event: Box<Event>,
    },
    Position {
        /// The instrument's wire name in the sidecar's spelling (`OrderMap.canonicalSymbol`: `EURUSD`, `AAPL.US/USD`), as a fill line
        /// names it; the reader books it under the user name (`crate::instrument::names`).
        symbol: String,
        /// Signed net size in UNITS (not JForex millions): >0 long, <0 short, 0 flat.
        size: f64,
        /// Signed-amount-weighted average open price of the remaining orders; 0.0 when flat.
        average_price: f64,
        #[serde(default)]
        timestamp: i64,
    },
    Tick {
        /// The instrument's wire name in the sidecar's spelling (`OrderMap.canonicalSymbol`: `EURUSD`, `AAPL.US/USD`), as a fill line
        /// names it; the price stream keys the quote by the user name (`crate::instrument::names`).
        symbol: String,
        bid: f64,
        ask: f64,
        /// The tick's OWN time (epoch ms, the venue's): what makes a quote provably current. `0` (absent) is a
        /// tick with no time, which `crate::feed` never prices from.
        #[serde(default)]
        time: i64,
    },
    /// The sidecar's answer to ONE symbol of a `subscribe` command (additive; announced by the `tick-acks` feature
    /// word of `ready`, `crate::feed::FEATURE_TICK_ACKS`): `ok` = the instrument is marked and the SDK subscribe was
    /// made, `!ok` = the sidecar declined it (unknown instrument, past its cap, the SDK refused) and `reason` says
    /// why. `symbol` is the string the command carried. Back-compatible both ways: an old jar never sends it (and the
    /// client, reading no `tick-acks`, never waits for it), and an old reader logs-and-skips the unknown kind.
    Subscription {
        symbol: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        reason: String,
    },
    /// The sidecar's ADOPTION census (additive; announced by the `adopt` feature word of `ready`, `crate::execution`'s
    /// `FEATURE_ADOPT`): written ONCE per sidecar, right after its `ready` and the `position` lines of the instruments
    /// the venue lists an order on. `orders` are the venue's orders whose label names an order_client_id of ours (the new
    /// sidecar took them up: it can cancel, modify and hear them again), `foreign` counts the orders it could not name
    /// (opened in the platform, left alone). It ENDS the start's position lines, so a symbol the client holds a position
    /// in and got no line for is flat at the venue. Back-compatible both ways: an old jar never sends it, an old reader
    /// logs-and-skips the unknown kind.
    Adopted {
        #[serde(default)]
        orders: Vec<AdoptedOrder>,
        #[serde(default)]
        foreign: u32,
    },
    /// The answer to ONE [`SidecarCommand::Recon`] (additive; announced by the `recon` feature word of `ready`,
    /// `crate::execution`'s `FEATURE_RECONCILE`): what the venue lists now. `id` is the command's. ⚠ **An absent list is NOT an
    /// empty one**: a jar that cannot read the venue sends `error` (and no lists), and a line with neither is malformed;
    /// both are ERRORS to the reader (`crate::reconcile::query`), because an empty answer would read as a flat venue and the
    /// node would call every position it holds a phantom. Back-compatible both ways: an old jar never sends it, an old
    /// reader logs-and-skips the unknown kind.
    Recon {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        orders: Option<Vec<ReconcileOrder>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        positions: Option<Vec<ReconcilePosition>>,
        /// How many of `orders` carry no order_client_id of ours (opened in the platform): counted, never touched.
        #[serde(default)]
        foreign: u32,
        /// The sidecar's clock when it read the venue (epoch ms).
        #[serde(default)]
        timestamp: i64,
        /// Why the sidecar could not read the venue, in words.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// What the VENUE states about one instrument's amounts and price grid (additive; announced by the `terms` feature
    /// word of `ready`, `crate::feed::FEATURE_TERMS`): written once per instrument, at its first tick, BEFORE that tick.
    /// It is the only thing a metal or a CFD is admitted on (`crate::instrument::terms`). Back-compatible both ways: an old
    /// jar never sends it, an old reader logs-and-skips the unknown kind.
    Terms(crate::instrument::terms::VenueTerms),
    /// The ACCOUNT's instrument list as the sidecar's login received it (`IClient.getAvailableInstruments()`,
    /// `InstrumentList.java`): written ONCE per sidecar, just BEFORE its `ready` (the one line the reader takes before the
    /// handshake: it moves no order), so the start is told it succeeded with the list in hand. It is the
    /// one source of this venue's grids, classes and conversion pairs (`crate::instrument::grid`; owner 2026-11-13: no
    /// symbol fact is compiled in). It costs the venue nothing: the list rides the login's own properties.
    /// Back-compatible both ways: an old jar never sends it (and every grid is then "not now", in words), an old reader
    /// logs-and-skips the unknown kind.
    Instruments {
        instruments: Vec<crate::instrument::grid::JforexInstrument>,
    },
    /// **A cancel or a modify whose outcome JForex left OPEN** (decision 0303): the sidecar made the change, JForex
    /// neither confirmed nor refused it within the sidecar's bound (`StrategyBridge.java`'s `MODIFY_WAIT_MS`), and the
    /// sidecar's read of the order at the bound could not tell. Never a refusal: the client answers it with the shared
    /// answer of an unknown outcome and reads the venue (`crate::execution`'s `settle_unsettled`), and the sidecar sends
    /// JForex's late `ORDER_CHANGED_OK` / `ORDER_CHANGED_REJECTED` as the answer when it comes. `new_qty`, `new_price` and
    /// `new_trigger_price` are the terms the unanswered change asked for (a modify's; none for a cancel), in the
    /// [`SidecarCommand::Modify`] units. Back-compatible: an old jar never sends it, and an old reader logs-and-skips the
    /// unknown kind (the core's unanswered-command watchdog then advises).
    Unsettled {
        verb: UnsettledVerb,
        order_client_id: String,
        #[serde(default)]
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_qty: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_price: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_trigger_price: Option<f64>,
    },
    Fatal {
        reason: String,
        /// The Java class of the throwable the sidecar reports (`java.net.UnknownHostException`), which
        /// `crate::execution::fatal_kind` reads a failure to reach Dukascopy by. Additive both ways: a jar from before
        /// it sends none (the reason's words are read alone), a reader from before it ignores the key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class: Option<String>,
        /// What the start failure IS, a [`StartFailure`] word (`Proto.java`'s `FAILURE_*`): what
        /// `crate::execution::fatal_kind` decides on. Additive both ways: a jar from before it sends none (the reason's
        /// words are read instead), a reader from before it ignores the key; a word this reader does not know reads
        /// as none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<String>,
        /// The reported throwable's own message (the JDK's or the SDK's words), sent beside a login's failure word:
        /// what `crate::execution::fatal_kind` reads a failure to reach a server by beside an older jar's
        /// `login_failed`, when the class does not say it. Additive both ways, like `failure`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
}

/// Which command an [`Envelope::Unsettled`] line is about (`Proto.java`'s `VERB_CANCEL` / `VERB_MODIFY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UnsettledVerb {
    Cancel,
    Modify,
}

vike_utility::word_enum! {
    /// **What a `fatal` the sidecar sent before `ready` says the start failure IS**: the line's `failure` word
    /// (`crates/bridges/dukascopy/jforex-bridge/src/main/java/vike/jforex/Proto.java`'s `FAILURE_*`, held equal by
    /// this module's tests), the one thing `crate::execution::fatal_kind` decides on, never the reason's words.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum StartFailure {
        /// Every attempt to fetch the JForex platform descriptor (JNLP) missed: Dukascopy's own server, the login
        /// step never reached.
        DescriptorUnreachable => "descriptor_unreachable",
        /// The SDK neither connected nor refused within the sidecar's session poll.
        LoginTimedOut => "login_timed_out",
        /// The login threw: the throwable's class (`class`) and its own words (`message`) say whether it reached a
        /// server. Only a jar older than the two words below sends it; this one says which of them it is.
        LoginFailed => "login_failed",
        /// The login threw, and the throwable or a cause of it is the JDK's failure of a socket that reached no
        /// server (`Bridge.java`'s `reachedNoServer`, which walks the cause chain).
        LoginUnreachable => "login_unreachable",
        /// The login threw, and nothing in its cause chain is a failure to reach a server: a refused login above
        /// all, or a local fault such as a corrupted platform cache.
        LoginRefused => "login_refused",
    }
}

vike_utility::word_enum! {
    /// **Which refusal or guard of the jar's OWN a line it relays is**: the event's `code` word
    /// (`crates/bridges/dukascopy/jforex-bridge/src/main/java/vike/jforex/Proto.java`'s `CODE_*`, held equal by this
    /// module's tests), on an `OrderCanceled` beside the cause `refused` or `node`, and on an `OrderRejected`,
    /// `OrderCancelRejected` or `OrderModifyRejected`. The reader (`crate::execution`'s `jar_canceled` and `jar_refused`)
    /// maps each to its catalog refusal; JForex's or the SDK's own words carry none (they are the venue's).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum JarCode {
        /// Every close leg of a net-close threw at the SDK (`IOrder.close`), with nothing else pending.
        NetCloseNoLeg => "net_close_no_leg",
        /// A net-close's remainder order threw at its submit (`IEngine.submitOrder`).
        NetRemainderSubmitFailed => "net_remainder_submit_failed",
        /// A stop-loss or take-profit could not be set on one of its orders (JForex or the SDK refused it, or the
        /// order closed) after another of its legs fired.
        ProtectionNotSet => "protection_not_set",
        /// A stop-loss or take-profit whose change on one of its orders JForex answered neither way within the jar's
        /// wait, after another of its legs fired: the jar's bound ended it (cause `node`).
        ProtectionUnanswered => "protection_unanswered",
        /// An order naming an instrument the SDK does not know.
        UnknownInstrument => "unknown_instrument",
        /// An order the jar does not wire: an order type it does not know, a stop or take-profit that is not reduce-only.
        NotWired => "not_wired",
        /// A quantity outside the venue's terms of the instrument (`OrderMap.termsViolation`).
        OutsideTerms => "outside_terms",
        /// A price or trigger that is not a positive number (on the instrument's grid).
        PriceNotPositive => "price_not_positive",
        /// A stop-limit or if-touched order, or a move of one, the venue cannot hold as asked (`TriggerEntry`'s refusal).
        TriggerEntryRefused => "trigger_entry_refused",
        /// A market order the net-position plan refuses whole (`NettingPlan`'s refusal).
        NettingRefused => "netting_refused",
        /// A stop-loss or take-profit the open orders cannot carry as asked (`StopPlan`'s refusal).
        ProtectionPlanRefused => "protection_plan_refused",
        /// A cancel or a modify of an order the sidecar does not know.
        UnknownOrder => "unknown_order",
        /// A cancel or a modify of an order that no longer rests at the venue.
        NotResting => "not_resting",
        /// A modify that asks nothing the order can change.
        ModifyNotApplicable => "modify_not_applicable",
    }
}

/// The [`JarCode`] an `event` line names (its event's `code`, additive: `Proto.java`'s `orderCanceled`,
/// `orderRejected`, `orderCancelRejected`, `orderModifyRejected`), read apart from the [`Envelope`] because the
/// canonical [`Event`] has no such field. `None`: no key, or a word this reader does not know (a newer jar's).
pub fn jar_code(line: &str) -> Option<JarCode> {
    #[derive(Deserialize)]
    struct Line {
        event: Coded,
    }
    #[derive(Deserialize)]
    struct Coded {
        #[serde(default)]
        code: Option<String>,
    }
    let line: Line = serde_json::from_str(line).ok()?;
    JarCode::from_word(line.event.code.as_deref()?)
}

/// The words an `event` line's refusal or cancel carries (its event's `reason`: `Proto.java`), read apart from the
/// [`Envelope`] as [`jar_code`] is, because the canonical [`Event`] carries no words. Empty: no key, or not an
/// event line.
pub fn jar_words(line: &str) -> String {
    #[derive(Deserialize)]
    struct Line {
        event: Said,
    }
    #[derive(Deserialize)]
    struct Said {
        #[serde(default)]
        reason: String,
    }
    serde_json::from_str::<Line>(line).map(|line| line.event.reason).unwrap_or_default()
}

/// One order of the [`Envelope::Recon`] answer, as the venue lists it. Quantities are in UNITS, a price of `0.0`
/// means "none", `commission` is the venue's own sign (a charge is NEGATIVE: `OrderMap.java`'s `commissionAdvance`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconcileOrder {
    /// The JForex order id (the position id once it is filled); empty for an order the platform has not numbered yet.
    #[serde(default)]
    pub order_id: OrderVenueId,
    /// The order_client_id the order's label was made from; absent for an order opened in the platform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_client_id: Option<String>,
    /// The instrument's wire name in the sidecar's spelling (`OrderMap.canonicalSymbol`: `EURUSD`, `AAPL.US/USD`).
    pub symbol: String,
    /// +1 long, -1 short.
    pub side: i32,
    /// `CREATED`, `OPENED` (resting) or `FILLED` (an open position).
    pub state: String,
    /// The SDK's order command (`BUY`, `SELLLIMIT`, ...).
    #[serde(default)]
    pub command: String,
    /// The vike kind of one of OUR resting conditional entry orders (`stop_limit`, `take_profit`), which the sidecar
    /// reads off the command and the comment the venue keeps (`TriggerEntry.java`'s `kindOf`): the command alone reads a
    /// stop-limit as a stop and an if-touched order as a limit. Absent for every other order and from a jar that does
    /// not announce `trigger-entry`, where the command decides as before (`crate::reconcile`'s `order_type_of`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_type: Option<OrderType>,
    /// Units filled so far.
    #[serde(default)]
    pub amount: f64,
    /// Units asked for.
    #[serde(default)]
    pub requested: f64,
    /// The open price (`IOrder.getOpenPrice`): a resting plain limit's limit, a resting conditional entry's TRIGGER (a
    /// stop-limit's or an if-touched order's limit is a slippage the SDK states no getter for), a filled order's fill
    /// price.
    #[serde(default)]
    pub price: f64,
    /// The stop-loss price the order carries at the venue.
    #[serde(default)]
    pub stop_loss: f64,
    /// The take-profit price the order carries at the venue.
    #[serde(default)]
    pub take_profit: f64,
    /// The order's cumulative commission, in the account's currency, with the venue's sign.
    #[serde(default)]
    pub commission: f64,
    /// When the order was created (epoch ms).
    #[serde(default)]
    pub created: i64,
    /// When the order was filled (epoch ms; `0` = not filled).
    #[serde(default)]
    pub filled: i64,
}

/// One net position of the [`Envelope::Recon`] answer: an instrument that has a FILLED order. An instrument with none
/// has NO row (the reader states it flat for the symbols it knows).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconcilePosition {
    /// The instrument's wire name in the sidecar's spelling (`OrderMap.canonicalSymbol`: `EURUSD`, `AAPL.US/USD`).
    pub symbol: String,
    /// Signed net size in UNITS: >0 long, <0 short, 0 flat (fully hedged).
    pub size: f64,
    /// Signed-amount-weighted average open price; `0.0` when flat.
    #[serde(default)]
    pub average_price: f64,
}

/// One order of the [`Envelope::Adopted`] census, as the sidecar read it off the venue. Quantities are in UNITS, a
/// price of `0.0` means "none".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdoptedOrder {
    /// The order_client_id the order's label was made from (`OrderMap.orderClientIdOfLabel`).
    pub order_client_id: String,
    /// The JForex order id (the position id once it is filled).
    pub order_id: OrderVenueId,
    /// The instrument's wire name in the sidecar's spelling (`OrderMap.canonicalSymbol`: `EURUSD`, `AAPL.US/USD`).
    pub symbol: String,
    /// +1 long, -1 short.
    pub side: i32,
    /// `CREATED`, `OPENED` (resting) or `FILLED` (an open position).
    pub state: String,
    /// Units filled so far.
    #[serde(default)]
    pub amount: f64,
    /// Units asked for.
    #[serde(default)]
    pub requested: f64,
    /// The stop-loss price the order carries at the venue.
    #[serde(default)]
    pub stop_loss: f64,
    /// The take-profit price the order carries at the venue.
    #[serde(default)]
    pub take_profit: f64,
}

/// Compact one-line JSON (no trailing newline — writers add it).
pub fn encode_line<T: Serialize>(msg: &T) -> String {
    serde_json::to_string(msg).expect("protocol types always serialize")
}

/// Parse a sidecar stdout line; `None` = unparseable/unknown (caller logs + skips).
pub fn parse_envelope(line: &str) -> Option<Envelope> {
    serde_json::from_str(line).ok()
}

/// Parse a Rust command line (used by the fake bridge; the Java twin is `Proto.java`).
pub fn parse_command(line: &str) -> Option<SidecarCommand> {
    serde_json::from_str(line).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::order;
    use vike_model::events::OrderAccepted;
    use vike_model::orders::client_id::with_order_table;
    use vike_order_sessions::test_support::{key, table};

    // A line's order ids are read and written through a table in scope, as the client and the reader do through theirs:
    // here the test's (`key` keys in it).

    fn encode<T: Serialize>(msg: &T) -> String {
        with_order_table(&table(), || encode_line(msg))
    }

    fn envelope(line: &str) -> Option<Envelope> {
        with_order_table(&table(), || parse_envelope(line))
    }

    fn command(line: &str) -> Option<SidecarCommand> {
        with_order_table(&table(), || parse_command(line))
    }

    #[test]
    fn command_round_trips_and_uses_wire_names() {
        let cmd = SidecarCommand::Submit { order: Box::new(order("c1")) };
        let line = encode(&cmd);
        // wire contract: tag + real OrderRequest field names (order_type, not "kind")
        assert!(line.contains(r#""command":"submit""#), "{line}");
        assert!(line.contains(r#""order_type":"market""#), "{line}");
        assert!(line.contains(r#""order_client_id":"c1""#), "{line}");
        assert!(!line.contains('\n'));
        assert_eq!(command(&line), Some(cmd));

        let cancel = SidecarCommand::Cancel { order_client_id: "c1".into() };
        let line = encode(&cancel);
        assert!(line.contains(r#""command":"cancel""#), "{line}");
        assert_eq!(command(&line), Some(cancel));

        assert_eq!(command(&encode(&SidecarCommand::Shutdown)), Some(SidecarCommand::Shutdown));
    }

    /// A stop-loss is the ordinary `submit` with the stop's own fields; `StrategyBridge.java`'s `handleStop` reads
    /// exactly `order_type`, `side`, `qty`, `reduce_only` and `trigger_price`. A stop with no trigger travels as an
    /// explicit `null`, which the Java twin (`Proto.optionalDouble`) reads as "no trigger" and refuses in words.
    #[test]
    fn a_stop_submit_carries_the_fields_the_java_stop_handler_reads() {
        let mut stop = order("s1");
        stop.order_type = vike_model::OrderType::Stop;
        stop.side = -1;
        stop.trigger_price = Some(156.8);
        stop.reduce_only = true;
        let line = encode(&SidecarCommand::Submit { order: Box::new(stop.clone()) });
        for field in [
            r#""order_type":"stop""#,
            r#""side":-1"#,
            r#""qty":1000.0"#,
            r#""reduce_only":true"#,
            r#""trigger_price":156.8"#,
        ] {
            assert!(line.contains(field), "{field} missing from {line}");
        }
        assert_eq!(command(&line), Some(SidecarCommand::Submit { order: Box::new(stop.clone()) }));

        stop.trigger_price = None;
        let line = encode(&SidecarCommand::Submit { order: Box::new(stop) });
        assert!(line.contains(r#""trigger_price":null"#), "{line}");
    }

    /// The modify command: wire names, an absent term is OMITTED (the Java twin reads a missing key as "keep"), and
    /// both the sparse and the full form read back.
    #[test]
    fn modify_command_round_trips_and_omits_an_absent_term() {
        let price_only = SidecarCommand::Modify {
            order_client_id: "c1".into(),
            new_qty: None,
            new_price: Some(1.2345),
            new_trigger_price: None,
            timestamp: 7,
        };
        let line = encode(&price_only);
        assert_eq!(
            line, r#"{"command":"modify","order_client_id":"c1","new_price":1.2345,"timestamp":7}"#,
            "a modify with no trigger is the bytes it always was"
        );
        assert_eq!(command(&line), Some(price_only));

        let both = SidecarCommand::Modify {
            order_client_id: "c1".into(),
            new_qty: Some(2000.0),
            new_price: Some(1.2),
            new_trigger_price: None,
            timestamp: 0,
        };
        assert_eq!(command(&encode(&both)), Some(both));
        // a trigger modify names the new trigger beside the limit to keep (the Java twin reads it as optionalDouble)
        let trigger = SidecarCommand::Modify {
            order_client_id: "c1".into(),
            new_qty: None,
            new_price: Some(1.5002),
            new_trigger_price: Some(1.4995),
            timestamp: 3,
        };
        let line = encode(&trigger);
        assert!(line.contains(r#""new_trigger_price":1.4995"#), "{line}");
        assert_eq!(command(&line), Some(trigger));
        // a sparse line from another writer still parses
        assert!(matches!(
            command(r#"{"command":"modify","order_client_id":"c1","new_qty":1000.0}"#),
            Some(SidecarCommand::Modify { new_price: None, new_qty: Some(_), .. })
        ));
    }

    #[test]
    fn envelope_round_trips_with_canonical_event() {
        let env = Envelope::Event {
            event: Box::new(Event::OrderAccepted(OrderAccepted {
                order_client_id: key("c1"),
                venue_order_id: Some("12345".into()),
                timestamp: 9,
            })),
        };
        let line = encode(&env);
        assert!(line.contains(r#""kind":"event""#), "{line}");
        assert!(line.contains(r#""type":"OrderAccepted""#), "{line}");
        assert_eq!(envelope(&line), Some(env));

        let ready = envelope(r#"{"kind":"ready","account":"DEMO2cGyrc","balance":100000.0}"#);
        assert_eq!(
            ready,
            Some(Envelope::Ready {
                account: "DEMO2cGyrc".into(),
                balance: 100000.0,
                features: vec![],
                currency: None
            })
        );
        // balance is optional (serde default)
        assert_eq!(
            envelope(r#"{"kind":"ready","account":"A"}"#),
            Some(Envelope::Ready {
                account: "A".into(),
                balance: 0.0,
                features: vec![],
                currency: None
            })
        );
        // the jar announces what it can do; a jar that says nothing (every jar before the modify) reads as []
        assert_eq!(
            envelope(r#"{"kind":"ready","account":"A","features":["modify"]}"#),
            Some(Envelope::Ready {
                account: "A".into(),
                balance: 0.0,
                features: vec!["modify".into()],
                currency: None
            })
        );
        let fatal = envelope(r#"{"kind":"fatal","reason":"login failed"}"#);
        assert_eq!(
            fatal,
            Some(Envelope::Fatal {
                reason: "login failed".into(),
                class: None,
                failure: None,
                message: None
            })
        );
        // The class the jar names beside the reason, exactly as `Proto.java`'s two-argument `fatal` writes it.
        let named = envelope(
            r#"{"kind":"fatal","reason":"login failed: x.example","class":"java.net.UnknownHostException"}"#,
        );
        assert_eq!(
            named,
            Some(Envelope::Fatal {
                reason: "login failed: x.example".into(),
                class: Some("java.net.UnknownHostException".into()),
                failure: None,
                message: None
            })
        );
        // The failure's word and the throwable's message, exactly as `Proto.java`'s four-argument `fatal` writes them.
        let worded = envelope(
            r#"{"kind":"fatal","reason":"login failed: Connection refused","class":"java.net.ConnectException","failure":"login_failed","message":"Connection refused"}"#,
        );
        assert_eq!(
            worded,
            Some(Envelope::Fatal {
                reason: "login failed: Connection refused".into(),
                class: Some("java.net.ConnectException".into()),
                failure: Some("login_failed".into()),
                message: Some("Connection refused".into())
            })
        );
    }

    /// The failure words are the Java's own (`Proto.java`'s `FAILURE_*`), every one of them. The Java is read at run
    /// time (the public mirror ships no `jforex-bridge/` sources a test may `include_str!`), and a checkout without it
    /// says so.
    #[test]
    fn the_start_failure_words_agree_with_the_java() {
        let java = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("jforex-bridge/src/main/java/vike/jforex/Proto.java");
        let Ok(proto) = std::fs::read_to_string(&java) else {
            eprintln!("SKIPPED: {} is not in this checkout", java.display());
            return;
        };
        let words: Vec<&str> = proto
            .lines()
            .filter(|l| l.contains("static final String FAILURE_"))
            .filter_map(|l| l.split('"').nth(1))
            .collect();
        assert_eq!(
            words,
            StartFailure::WORDS,
            "Proto.java's FAILURE_* words, in this enum's order"
        );
    }

    /// The cancel's and the refusals' words are the node's (`Proto.java`'s `CANCEL_*` and `CODE_*`): each cause word is
    /// a [`vike_model::events::CancelCause`] this build reads, each code a [`JarCode`], every one of them. The Java is
    /// read at run time, as above.
    #[test]
    fn the_jars_cancel_words_are_the_nodes() {
        let java = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("jforex-bridge/src/main/java/vike/jforex/Proto.java");
        let Ok(proto) = std::fs::read_to_string(&java) else {
            eprintln!("SKIPPED: {} is not in this checkout", java.display());
            return;
        };
        let words = |prefix: &str| -> Vec<String> {
            let decl = format!("static final String {prefix}");
            proto
                .lines()
                .filter(|l| l.contains(&decl))
                .filter_map(|l| l.split('"').nth(1).map(str::to_string))
                .collect()
        };
        let causes = words("CANCEL_");
        assert_eq!(causes.len(), 6, "{causes:?}");
        for word in &causes {
            let cause = vike_model::events::CancelCause::of_word(word);
            assert!(!cause.is_unstated(), "{word} is no CancelCause word");
        }
        assert_eq!(
            words("CODE_"),
            JarCode::WORDS,
            "Proto.java's CODE_* words, in this enum's order"
        );
        // the one code whose catalog sentence is a literal, not the line's words: the jar's sentence, byte for byte
        let bridge = std::fs::read_to_string(java.with_file_name("StrategyBridge.java"))
            .expect("StrategyBridge.java beside Proto.java");
        let fixed = crate::refusals::RefusalDukascopyOrder::NetCloseNoLeg.to_string();
        assert!(
            bridge.contains(&format!("\"{fixed}\"")),
            "StrategyBridge.java no longer writes {fixed:?}"
        );
    }

    /// A cancel line exactly as `Proto.java`'s `orderCanceled` writes it (Gson property order; `ProtoTest.java`'s
    /// `orderCanceledCarriesItsCauseAndTheCodeOfAJarRefusalBesideItsWords` pins the Java side): the event reads its
    /// cause, the line its code; a line without either (a jar from before them) reads as it always did, and a code this
    /// reader does not know reads as none.
    #[test]
    fn a_cancel_line_reads_its_cause_and_its_code() {
        use vike_model::events::CancelCause;
        let canceled = |line: &str| match envelope(line) {
            Some(Envelope::Event { event }) => match *event {
                Event::OrderCanceled(c) => c,
                other => panic!("{other:?}"),
            },
            other => panic!("{line}: {other:?}"),
        };
        let coded = r#"{"kind":"event","event":{"type":"OrderCanceled","order_client_id":"c2","timestamp":2,"reason":"net-close failed: no close leg accepted","cause":"refused","code":"net_close_no_leg"}}"#;
        let c = canceled(coded);
        assert_eq!(c.cause, CancelCause::Refused);
        assert_eq!(jar_words(coded), "net-close failed: no close leg accepted", "the line's words");
        assert!(c.error.is_none(), "the jar writes no error: the reader maps its code");
        assert_eq!(jar_code(coded), Some(JarCode::NetCloseNoLeg));

        let old = r#"{"kind":"event","event":{"type":"OrderCanceled","order_client_id":"c2","timestamp":2,"reason":""}}"#;
        assert_eq!(canceled(old).cause, CancelCause::Unstated);
        assert_eq!(jar_code(old), None);
        assert_eq!(jar_words(old), "");

        let newer = r#"{"kind":"event","event":{"type":"OrderCanceled","order_client_id":"c2","timestamp":2,"reason":"x","cause":"a_newer_cause","code":"a_newer_code"}}"#;
        assert_eq!(canceled(newer).cause, CancelCause::Unstated, "a word this build does not know");
        assert_eq!(jar_code(newer), None);
        assert_eq!(jar_code(r#"{"kind":"ready","account":"a"}"#), None, "not an event line");
        assert_eq!(jar_words(r#"{"kind":"ready","account":"a"}"#), "", "not an event line");
    }

    /// The `unsettled` line exactly as `Proto.java`'s `unsettled` writes it (Gson property order; `ProtoTest.java`'s
    /// `anUnsettledChangeIsItsOwnLineNamingTheVerbAndTheAskedTerms` pins the Java side to the same bytes): a modify's
    /// names the terms it asked for, a cancel's none.
    #[test]
    fn an_unsettled_line_is_what_the_java_writes() {
        let modify = r#"{"kind":"unsettled","verb":"modify","order_client_id":"c1","reason":"no answer","new_qty":2000.0,"new_price":1.1}"#;
        let env = Envelope::Unsettled {
            verb: UnsettledVerb::Modify,
            order_client_id: "c1".into(),
            reason: "no answer".into(),
            new_qty: Some(2000.0),
            new_price: Some(1.1),
            new_trigger_price: None,
        };
        assert_eq!(envelope(modify), Some(env.clone()));
        assert_eq!(encode(&env), modify);
        let cancel =
            r#"{"kind":"unsettled","verb":"cancel","order_client_id":"s1","reason":"no answer"}"#;
        assert!(matches!(
            envelope(cancel),
            Some(Envelope::Unsettled {
                verb: UnsettledVerb::Cancel,
                new_qty: None,
                new_price: None,
                ..
            })
        ));
        // a verb this reader does not know is an unparseable line (logged and skipped), never a guess
        assert!(
            envelope(r#"{"kind":"unsettled","verb":"submit","order_client_id":"c1"}"#).is_none()
        );
    }

    /// The additive account currency of `ready` (decision 0183): exactly what the Java emitter writes (Gson
    /// property order), the round trip, and BOTH directions of skew. A jar from before the field sends none, which
    /// reads as "not stated" (`None`, never a default currency); a reader from before the field ignores the key
    /// (no `deny_unknown_fields`: the line still parses, and an unknown future key does too).
    #[test]
    fn ready_carries_the_account_currency_additively() {
        let java = r#"{"kind":"ready","account":"3757428","balance":10000.0,"features":["modify","ticks","tick-acks","adopt","take-profit"],"currency":"USD"}"#;
        let env = Envelope::Ready {
            account: "3757428".into(),
            balance: 10000.0,
            features: vec![
                "modify".into(),
                "ticks".into(),
                "tick-acks".into(),
                "adopt".into(),
                "take-profit".into(),
            ],
            currency: Some("USD".into()),
        };
        assert_eq!(envelope(java), Some(env.clone()));
        assert_eq!(encode(&env), java);

        // an absent currency is omitted on the wire, so a jar-less test double's line is what it always was
        let none =
            Envelope::Ready { account: "A".into(), balance: 1.0, features: vec![], currency: None };
        assert_eq!(encode(&none), r#"{"kind":"ready","account":"A","balance":1.0}"#);
        assert_eq!(envelope(&encode(&none)), Some(none));

        // a key this reader does not know is ignored, not a parse failure (a newer jar, an older reader)
        assert!(matches!(
            envelope(r#"{"kind":"ready","account":"A","balance":1.0,"future":{"x":1}}"#),
            Some(Envelope::Ready { currency: None, .. })
        ));
        // an explicit null is "not stated" too
        assert!(matches!(
            envelope(r#"{"kind":"ready","account":"A","currency":null}"#),
            Some(Envelope::Ready { currency: None, .. })
        ));
    }

    /// The additive `position` envelope: round-trips, uses the wire names the Java emitter
    /// writes, and its ABSENCE keeps every pre-existing envelope parsing identically — the
    /// serde back-compat pin for the netting-truth protocol extension (both directions: the
    /// old-reader side is pinned by `bad_lines_parse_to_none`'s unknown-kind → `None` law).
    #[test]
    fn position_envelope_round_trips_and_is_additive() {
        let env = Envelope::Position {
            symbol: "EURUSD".into(),
            size: -1_000_000.0,
            average_price: 1.1,
            timestamp: 42,
        };
        let line = encode(&env);
        assert!(line.contains(r#""kind":"position""#), "{line}");
        assert!(line.contains(r#""symbol":"EURUSD""#), "{line}");
        assert_eq!(envelope(&line), Some(env));

        // Exactly what the Java emitter writes (Gson property order), ts optional.
        let java = r#"{"kind":"position","symbol":"USDJPY","size":2000.0,"average_price":155.25,"timestamp":7}"#;
        assert_eq!(
            envelope(java),
            Some(Envelope::Position {
                symbol: "USDJPY".into(),
                size: 2000.0,
                average_price: 155.25,
                timestamp: 7
            })
        );
        assert_eq!(
            envelope(r#"{"kind":"position","symbol":"USDJPY","size":0.0,"average_price":0.0}"#),
            Some(Envelope::Position {
                symbol: "USDJPY".into(),
                size: 0.0,
                average_price: 0.0,
                timestamp: 0
            })
        );
    }

    /// The price lane's two commands: wire names, the symbols list, and a round trip. The Java twin
    /// (`Proto.symbols`) reads exactly this shape.
    #[test]
    fn subscribe_and_unsubscribe_commands_round_trip_and_use_wire_names() {
        let sub = SidecarCommand::Subscribe { symbols: vec!["EURUSD".into(), "XAUUSD".into()] };
        let line = encode(&sub);
        assert_eq!(line, r#"{"command":"subscribe","symbols":["EURUSD","XAUUSD"]}"#);
        assert_eq!(command(&line), Some(sub));
        let unsubscribe = SidecarCommand::Unsubscribe { symbols: vec!["EURUSD".into()] };
        let line = encode(&unsubscribe);
        assert_eq!(line, r#"{"command":"unsubscribe","symbols":["EURUSD"]}"#);
        assert_eq!(command(&line), Some(unsubscribe));
    }

    /// The additive `tick` envelope: exactly what the Java emitter writes (Gson property order), the round trip,
    /// and the two safe-direction facts: a missing `time` reads as 0 (a tick with no time, never priced from) and
    /// a tick of another shape is no tick (`None`, logged and skipped by the reader).
    #[test]
    fn tick_envelope_round_trips_and_is_additive() {
        let java =
            r#"{"kind":"tick","symbol":"EURUSD","bid":1.1,"ask":1.1002,"time":1760000000123}"#;
        let env = Envelope::Tick {
            symbol: "EURUSD".into(),
            bid: 1.1,
            ask: 1.1002,
            time: 1_760_000_000_123,
        };
        assert_eq!(envelope(java), Some(env.clone()));
        assert_eq!(encode(&env), java);
        assert_eq!(
            envelope(r#"{"kind":"tick","symbol":"EURUSD","bid":1.1,"ask":1.2}"#),
            Some(Envelope::Tick { symbol: "EURUSD".into(), bid: 1.1, ask: 1.2, time: 0 })
        );
        assert_eq!(envelope(r#"{"kind":"tick","symbol":"EURUSD","bid":"x"}"#), None);
    }

    /// The additive `adopted` census: exactly what the Java emitter writes (Gson property order), the round trip, and
    /// the safe direction of every missing key (an empty census, no foreign count).
    #[test]
    fn adopted_envelope_round_trips_and_is_additive() {
        let java = r#"{"kind":"adopted","orders":[{"order_client_id":"abc123","order_id":"1165850288","symbol":"USDJPY","side":1,"state":"FILLED","amount":1000.0,"requested":1000.0,"stop_loss":156.5,"take_profit":0.0}],"foreign":2}"#;
        let env = Envelope::Adopted {
            orders: vec![AdoptedOrder {
                order_client_id: "abc123".into(),
                order_id: "1165850288".into(),
                symbol: "USDJPY".into(),
                side: 1,
                state: "FILLED".into(),
                amount: 1000.0,
                requested: 1000.0,
                stop_loss: 156.5,
                take_profit: 0.0,
            }],
            foreign: 2,
        };
        assert_eq!(envelope(java), Some(env.clone()));
        assert_eq!(encode(&env), java);
        assert_eq!(
            envelope(r#"{"kind":"adopted"}"#),
            Some(Envelope::Adopted { orders: vec![], foreign: 0 })
        );
        // an order with no order client id is no order of the census
        assert_eq!(envelope(r#"{"kind":"adopted","orders":[{"order_id":"1"}]}"#), None);
    }

    /// The additive `subscription` answer: exactly what the Java emitter writes (Gson property order, an absent
    /// `reason` omitted on an ack), the round trip, and the safe direction of a missing `ok` (no answer, `None`).
    #[test]
    fn subscription_envelope_round_trips_and_is_additive() {
        let ack = r#"{"kind":"subscription","symbol":"EURUSD","ok":true}"#;
        let env =
            Envelope::Subscription { symbol: "EURUSD".into(), ok: true, reason: String::new() };
        assert_eq!(envelope(ack), Some(env.clone()));
        assert_eq!(encode(&env), ack);

        let nack =
            r#"{"kind":"subscription","symbol":"NOPEXX","ok":false,"reason":"unknown instrument"}"#;
        let env = Envelope::Subscription {
            symbol: "NOPEXX".into(),
            ok: false,
            reason: "unknown instrument".into(),
        };
        assert_eq!(envelope(nack), Some(env.clone()));
        assert_eq!(encode(&env), nack);

        // a line with no verdict is no answer
        assert_eq!(envelope(r#"{"kind":"subscription","symbol":"EURUSD"}"#), None);
    }

    /// The additive `recon` command and its answer: the command's exact bytes (the Java twin reads `id` through
    /// `Proto.optionalDouble`), the answer exactly as the Java emitter writes it (`ReconSnapshot.answer`: an order of
    /// ours names its order client id and one from the platform carries none), the error form, and the fact that an ABSENT list
    /// stays absent (`None`), which is what lets the reader tell an empty answer from a malformed one.
    #[test]
    fn reconcile_command_and_answer_round_trip_and_keep_an_absent_list_absent() {
        let ask = SidecarCommand::Recon { id: 41 };
        assert_eq!(encode(&ask), r#"{"command":"recon","id":41}"#);
        assert_eq!(command(&encode(&ask)), Some(ask));

        let java = r#"{"kind":"recon","id":41,"timestamp":1700000000000,"orders":[{"order_id":"22","order_client_id":"filled1","symbol":"USDJPY","side":1,"state":"FILLED","command":"BUY","amount":1000.0,"requested":1000.0,"price":156.9,"stop_loss":156.5,"take_profit":0.0,"commission":-0.03,"created":1700000000000,"filled":1700000001000},{"order_id":"23","symbol":"USDJPY","side":-1,"state":"FILLED","command":"SELL","amount":400.0,"requested":400.0,"price":157.0,"stop_loss":0.0,"take_profit":0.0,"commission":-0.03,"created":1,"filled":2}],"positions":[{"symbol":"USDJPY","size":600.0,"average_price":156.8333}],"foreign":1}"#;
        let Some(Envelope::Recon { id, orders, positions, foreign, timestamp: ts, error }) =
            envelope(java)
        else {
            panic!("the Java emitter's recon line must parse: {java}");
        };
        assert_eq!((id, foreign, ts, error), (41, 1, 1_700_000_000_000, None));
        let orders = orders.expect("a list");
        assert_eq!(orders.len(), 2);
        assert_eq!(orders[0].order_client_id.as_deref(), Some("filled1"));
        assert_eq!(orders[0].stop_loss, 156.5);
        assert_eq!(orders[0].commission, -0.03);
        assert_eq!(
            orders[1].order_client_id, None,
            "an order opened in the platform names no order client id"
        );
        assert_eq!(orders[1].side, -1);
        assert_eq!(positions.expect("a list")[0].size, 600.0);
        assert!(orders.iter().all(|o| o.order_type.is_none()), "no kind: the command decides");

        // a resting conditional entry of ours carries its kind (`ReconSnapshot.answer` writes it after `command`)
        let entries = r#"{"kind":"recon","id":42,"orders":[{"order_id":"61","order_client_id":"sl1","symbol":"EURUSD","side":1,"state":"OPENED","command":"BUYSTOP","order_type":"stop_limit"},{"order_id":"63","order_client_id":"lit1","symbol":"EURUSD","side":1,"state":"OPENED","command":"BUYLIMIT","order_type":"take_profit"}],"positions":[]}"#;
        let Some(Envelope::Recon { orders: Some(orders), .. }) = envelope(entries) else {
            panic!("a recon line with kinds must parse: {entries}");
        };
        assert_eq!(orders[0].order_type, Some(OrderType::StopLimit));
        assert_eq!(orders[1].order_type, Some(OrderType::TakeProfit));

        // the error form carries no list; a line with neither is parsed as such and judged by the reader
        assert!(matches!(
            envelope(
                r#"{"kind":"recon","id":5,"error":"the venue's orders could not be read: x"}"#
            ),
            Some(Envelope::Recon { id: 5, orders: None, positions: None, error: Some(_), .. })
        ));
        assert!(matches!(
            envelope(r#"{"kind":"recon","id":6}"#),
            Some(Envelope::Recon { id: 6, orders: None, positions: None, error: None, .. })
        ));
        // an empty list is an ANSWER (the venue holds nothing), and stays distinct from an absent one
        assert!(matches!(
            envelope(r#"{"kind":"recon","id":7,"orders":[],"positions":[]}"#),
            Some(Envelope::Recon { id: 7, orders: Some(o), positions: Some(p), .. }) if o.is_empty() && p.is_empty()
        ));
        // no id is no answer to anything
        assert_eq!(envelope(r#"{"kind":"recon","orders":[],"positions":[]}"#), None);
    }

    /// **The venue's order id of a `recon` row is these bytes, both ways** (written while the field was text, so the
    /// typed id is held to what the text read and wrote): a row the platform has not numbered yet carries no
    /// `order_id` and reads as the EMPTY id (`serde(default)`), which the fill report skips; a numbered row writes the
    /// JSON string it read.
    #[test]
    fn a_recon_row_reads_an_absent_order_id_as_empty_and_writes_the_id_it_read() {
        let unnumbered = r#"{"kind":"recon","id":1,"orders":[{"symbol":"EURUSD","side":1,"state":"CREATED"}],"positions":[]}"#;
        let Some(Envelope::Recon { orders: Some(orders), .. }) = envelope(unnumbered) else {
            panic!("a recon row with no order id must parse: {unnumbered}");
        };
        assert!(orders[0].order_id.is_empty(), "no order id reads as the empty id");
        assert!(
            encode(&orders[0]).starts_with(r#"{"order_id":"","symbol":"EURUSD""#),
            "the empty id is written as the empty string: {}",
            encode(&orders[0])
        );

        let numbered = r#"{"order_id":"1165850288","order_client_id":"abc123","symbol":"EURUSD","side":1,"state":"OPENED","command":"BUYLIMIT","amount":0.0,"requested":1000.0,"price":1.2,"stop_loss":0.0,"take_profit":0.0,"commission":0.0,"created":1,"filled":0}"#;
        let row: ReconcileOrder = serde_json::from_str(numbered).expect("a numbered recon row");
        assert_eq!(encode(&row), numbered);
    }

    /// **Every Java event line that names an order decodes to exactly this event** (N5″-4's golden of the pipe's read
    /// side): `Proto.java`'s `orderAccepted` .. `orderFilled` in Gson property order (`type`, `order_client_id`,
    /// `timestamp`, then the rest; the bare fill is `OrderMap.fill`'s fields with `type` last). The pipe stays text (spec
    /// §9 point 3): the order's key is parsed only after these lines are, so they decode the same before and after.
    #[test]
    fn every_java_event_line_naming_an_order_decodes_to_exactly_this_event() {
        use vike_model::events::{
            FillEvent, LiquiditySide, OrderCancelRejected, OrderCanceled, OrderFilled,
            OrderModified, OrderModifyRejected, OrderPartiallyFilled, OrderRejected, PositionSide,
            RejectCause,
        };
        const TS: i64 = 1_700_000_000_000;
        let fill = FillEvent {
            trade_id: "1165850288:1".into(),
            order_client_id: key("c1"),
            venue: vike_model::Venue::Dukascopy,
            symbol: "EURUSD".into(),
            side: 1,
            last_qty: 1000.0,
            last_price: 1.1,
            commission: 0.03,
            commission_asset: None,
            liquidity_side: LiquiditySide::Taker,
            timestamp: TS,
            mark_price: None,
            position_side: PositionSide::Both,
        };
        let fields = r#""trade_id":"1165850288:1","order_client_id":"c1","venue":"dukascopy","symbol":"EURUSD","side":1,"last_qty":1000.0,"last_price":1.1,"commission":0.03,"liquidity_side":"taker","timestamp":1700000000000"#;
        let head = |kind: &str| {
            format!(
                r#"{{"kind":"event","event":{{"type":"{kind}","order_client_id":"c1","timestamp":1700000000000"#
            )
        };
        let cases = [
            (
                format!(r#"{},"venue_order_id":"1165850288"}}}}"#, head("OrderAccepted")),
                Event::OrderAccepted(OrderAccepted {
                    order_client_id: key("c1"),
                    venue_order_id: Some("1165850288".into()),
                    timestamp: TS,
                }),
            ),
            (
                format!(r#"{},"reason":"not enough margin"}}}}"#, head("OrderRejected")),
                Event::OrderRejected(OrderRejected {
                    order_client_id: key("c1"),
                    timestamp: TS,
                    cause: None,
                    error: None,
                }),
            ),
            (
                format!(
                    r#"{},"reason":"nothing to reduce","cause":"nothing_to_reduce","code":"netting_refused"}}}}"#,
                    head("OrderRejected")
                ),
                Event::OrderRejected(OrderRejected {
                    order_client_id: key("c1"),
                    timestamp: TS,
                    cause: Some(RejectCause::NothingToReduce),
                    error: None,
                }),
            ),
            (
                format!(r#"{},"reason":"cancelled at the venue"}}}}"#, head("OrderCanceled")),
                Event::OrderCanceled(OrderCanceled {
                    order_client_id: key("c1"),
                    timestamp: TS,
                    error: None,
                    // the jar's line carries no cause: it reads as a record from before the field
                    cause: vike_model::events::CancelCause::Unstated,
                    filled_qty: None,
                }),
            ),
            (
                format!(
                    r#"{},"venue_order_id":"1165850288","new_qty":2000.0,"new_price":1.2,"new_trigger_price":1.19}}}}"#,
                    head("OrderModified")
                ),
                Event::OrderModified(OrderModified {
                    order_client_id: key("c1"),
                    venue_order_id: Some("1165850288".into()),
                    new_qty: Some(2000.0),
                    new_price: Some(1.2),
                    new_trigger_price: Some(1.19),
                    timestamp: TS,
                }),
            ),
            (
                format!(
                    r#"{},"reason":"refused","code":"modify_not_applicable"}}}}"#,
                    head("OrderModifyRejected")
                ),
                Event::OrderModifyRejected(OrderModifyRejected {
                    order_client_id: key("c1"),
                    timestamp: TS,
                    denial: None,
                    error: None,
                }),
            ),
            (
                format!(
                    r#"{},"reason":"refused","code":"unknown_order"}}}}"#,
                    head("OrderCancelRejected")
                ),
                Event::OrderCancelRejected(OrderCancelRejected {
                    order_client_id: key("c1"),
                    timestamp: TS,
                    error: None,
                }),
            ),
            (
                format!(r#"{{"kind":"event","event":{{{fields},"type":"FillEvent"}}}}"#),
                Event::Fill(fill.clone()),
            ),
            (
                format!(r#"{},"fill":{{{fields}}}}}}}"#, head("OrderFilled")),
                Event::OrderFilled(OrderFilled {
                    order_client_id: key("c1"),
                    fill: fill.clone(),
                    timestamp: TS,
                }),
            ),
            (
                format!(r#"{},"fill":{{{fields}}}}}}}"#, head("OrderPartiallyFilled")),
                Event::OrderPartiallyFilled(OrderPartiallyFilled {
                    order_client_id: key("c1"),
                    fill,
                    timestamp: TS,
                }),
            ),
        ];
        for (line, event) in cases {
            assert_eq!(envelope(&line), Some(Envelope::Event { event: Box::new(event) }), "{line}");
        }
        // The event carries no words: the reader takes a refusal's from its line.
        let refused = format!(r#"{},"reason":"not enough margin"}}}}"#, head("OrderRejected"));
        assert_eq!(jar_words(&refused), "not enough margin");
    }

    #[test]
    fn bad_lines_parse_to_none() {
        assert_eq!(envelope("not json"), None);
        assert_eq!(envelope(r#"{"kind":"mystery"}"#), None);
        assert_eq!(command(r#"{"command":"mystery"}"#), None);
        assert_eq!(command(""), None);
    }
}
