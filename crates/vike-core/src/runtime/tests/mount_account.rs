//! **A strategy mount names its ACCOUNT, and its orders and reads go there** — the gate over the
//! last unaddressable half of multi-account support.
//!
//! # What was wrong
//!
//! Everything below the mount could already address a second account: labelled credentials, the
//! per-account ceilings, `vike_tradehub_core::make_engine_accounts`' fan-out, inbound routing by route key,
//! per-account reconcile, the GUI. A STRATEGY could not — `Mount` carried
//! `(venue, symbol, interval)` and nothing else — so the extra engines were mounted, were reachable
//! INBOUND, and were unaddressable OUTBOUND. Every strategy lane resolved its engine with
//! `engine_index_for_sole_account_of(<a venue>)`, which by construction
//! can only ever answer with a venue's DEFAULT account.
//!
//! # The two halves, and why the second is the dangerous one
//!
//! * **WRITES.** [`CoreThread::apply_strategy_intent`] is the ONE choke point every strategy-minted
//!   intent lowers through, and it now passes `EngineRoute::Mount(index)` rather than letting the
//!   payload's venue string decide. The account never becomes a string, so a misroute has no
//!   spelling.
//! * **READS.** `OrderBroker::position`/`equity`/`multiplier`/`lot_size` resolve through the same
//!   `CoreHot::mount_engine` index. A mount that traded account `ALT` while SIZING against the
//!   default account's position would be a worse defect than the one the field fixes, and no
//!   order-routing test would catch it — so the read half is asserted here beside the write half,
//!   on the same core, in the same test.
//!
//! # ⚠ THE HEADLINE CONFIGURATION: two accounts, ONE symbol
//!
//! That is the spread the deleted symbol-collision rule refused (`vike_config::venue_accounts`), so
//! every test here mounts both accounts on [`SYMBOL`] — which also makes the assertions strictly
//! harder, since a first-match-by-`(venue, symbol)` lookup would find the WRONG engine rather than
//! none at all.
//!
//! White-box, in-crate: `mount_engine`, `route_of`, `apply_strategy_intent` and `engine` are private
//! to the runtime module and are exactly what is under test. `use super::*` re-exports it, the
//! sibling-test-module idiom of `crates/vike-core/src/runtime/tests/safe_state.rs` /
//! `crates/vike-core/src/runtime/tests/route_key.rs`.

use super::*;
use std::sync::Mutex as TestMutex;
use vike_execution::Account;
use vike_execution::testing::RecordingClient;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::accounts::account_keys::AccountLabel;
use vike_order_sessions::OrderSessions;
use vike_risk::RiskGate;

// The runtime's shared white-box assembly, `core_of(primary, extras, config)`.
use crate::runtime::test_support::core_of;

#[path = "mount_account/routing.rs"]
#[cfg(test)]
mod routing;

#[path = "mount_account/core_minted_orders.rs"]
#[cfg(test)]
mod core_minted_orders;

#[path = "mount_account/ambiguity_refusal.rs"]
#[cfg(test)]
mod ambiguity_refusal;

#[path = "mount_account/account_field.rs"]
#[cfg(test)]
mod account_field;

#[path = "mount_account/reducing_verbs.rs"]
#[cfg(test)]
mod reducing_verbs;

#[path = "mount_account/engine_zero.rs"]
#[cfg(test)]
mod engine_zero;

#[path = "mount_account/leg_accounts.rs"]
#[cfg(test)]
mod leg_accounts;

#[path = "mount_account/one_id_two_accounts.rs"]
#[cfg(test)]
mod one_id_two_accounts;

#[path = "mount_account/ended_order_rows.rs"]
#[cfg(test)]
mod ended_order_rows;

use account_field::open_order_for;
use ambiguity_refusal::{
    ambiguous, not_running_on, open_order, refusal_note, single_account_core, submitted_anywhere,
    ticket_core, unheld,
};
use core_minted_orders::{closes, crashing_bar, set_position};
use vike_model::SymbolId;

/// The canonical exchange both accounts belong to. A roster id, so every capability table resolves
/// a real row for either engine.
const CANON: Venue = Venue::Binance;
/// ⚠ ONE symbol for BOTH accounts — the spread configuration. See the module doc.
const SYMBOL: &str = "BTCUSDT";
const INTERVAL: &str = "1m";

fn alt() -> AccountLabel {
    AccountLabel::parse("ALT").expect("a legal label")
}

/// The UNLABELLED account, NAMED. ⚠ Not the same thing as `None`, and the difference is the whole
/// of this file's two-engine fixtures: an ABSENT account is the mount naming none, which a
/// two-engine venue refuses as ambiguous; this is the mount naming the account the venue already
/// had, which routes to it at any engine count. `AccountLabel::parse` cannot produce it — `DEFAULT`
/// is reserved there precisely so an operator cannot spell it as a label — so it is the variant.
fn default_account() -> AccountLabel {
    AccountLabel::Default
}

/// One engine on [`CANON`]/[`SYMBOL`] whose ROUTING key is `route_key` — the shape
/// `vike_tradehub_core::make_engine_for_account` produces (canonical venue everywhere, `route_key`
/// decorated).
fn engine(route_key: &str, seed: f64) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = Engine::new(
        Account::new(seed, CANON, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        CANON,
        SYMBOL,
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.route_key = vike_execution::testing::account_key(route_key);
    e.collect_applied_fills = true;
    e
}

/// What each mount reported about ITS OWN book from inside one dispatch: `(label, position,
/// equity)`. A named alias because the shared cell is three types deep and the raw spelling says
/// nothing at the three sites that pass it.
type Seen = Arc<TestMutex<Vec<(&'static str, f64, f64)>>>;

/// A strategy that places one limit on `on_feed_status` and records what its broker told it
/// about its own book at that moment — the two halves (write, read) captured from inside ONE
/// dispatch, which is the only place they can be observed together.
struct Prober {
    label: &'static str,
    seen: Seen,
}

impl Strategy<LiveBroker<'_>> for Prober {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        self.seen.lock().unwrap().push((self.label, broker.position_now().0, broker.equity));
        let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
        vike_model::OrderBroker::place(broker, SymbolId::OWN, "bid", 1, 1.0, limit, false);
    }
}

fn mount(
    label: &'static str,
    account: Option<AccountLabel>,
    controller_id: &str,
    seen: &Seen,
) -> Mount {
    Mount {
        order_client_id_code: None,
        account,
        symbols: Vec::new(),
        controller_id: Some(controller_id.to_string()),
        underlying_symbol: None,
        venue: CANON,
        symbol: SYMBOL.into(),
        interval: INTERVAL.into(),
        strategy: Box::new(Prober { label, seen: Arc::clone(seen) }).into(),
    }
}

/// The headline core: the DEFAULT account's engine plus `binance#ALT`, and two mounts on ONE
/// symbol — one on each account.
fn spread_core(seen: &Seen) -> CoreThread<RecordingClient<OrderSessions>> {
    let config = CoreConfig {
        seed_cash: 1_000.0,
        strategy: Some(mount("default", Some(default_account()), "m-default", seen)),
        extra_mounts: vec![mount("alt", Some(alt()), "m-alt", seen)],
        ..CoreConfig::default()
    };
    core_of(engine(CANON.word(), 1_000.0), vec![(2_000.0, engine("binance#ALT", 2_000.0))], config)
}
