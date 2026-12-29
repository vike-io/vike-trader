//! White-box tests of [`live_held_releases`]: which of the latest `Snapshot`'s held orders a
//! SNAP-ONLY restore holds again, read off the crash tail alone. A venue-scoped mass-cancel or market exit
//! reaches the held orders of the ONE account it was lowered onto (an order names one account, never fans
//! out); a release is the journaled `OrderOn` of the order client id, and a plain submit reusing it is not one.

use super::*;
use vike_execution::{Command, Ingest, RoutedOrder};
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{OrderIntent, OrderRelease, OrderRequest, OrderType};
use vike_order_sessions::test_support::key;

fn held(order_client_id: &str, route_key: &str) -> OrderHeldRelease {
    OrderHeldRelease {
        route_key: vike_execution::testing::account_key(route_key),
        request: OrderRequest {
            order_client_id: key(order_client_id),
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: OrderType::Limit,
            price: Some(100.0),
            release: Some(OrderRelease { at: 5_000, price: None }),
            ..Default::default()
        },
    }
}

fn cmd(intent: OrderIntent) -> JournalRecord {
    JournalRecord::Command {
        sequence: 1,
        now_ms: 1,
        message: Ingest::Command(Command::Order(intent)),
    }
}

fn mass_cancel(account: Option<&str>) -> OrderIntent {
    OrderIntent::MassCancel {
        venue: Some(vike_model::Venue::Binance),
        symbol: None,
        account: account.map(|a| AccountLabel::parse(a).expect("a label")),
    }
}

/// Mount `m` minted `a`; `d`, `o` (the operator's, on ALT too) and the rest are no mount's.
fn kept(tail: &[JournalRecord]) -> Vec<String> {
    let book = [held("d", "binance"), held("a", "binance#ALT"), held("o", "binance#ALT")];
    let owners = std::collections::BTreeMap::from([(
        vike_order_sessions::test_support::key("a"),
        vike_model::MountId::new("m"),
    )]);
    live_held_releases(&book, tail, &owners)
        .into_iter()
        .map(|h| vike_order_sessions::test_support::name(h.request.order_client_id).to_string())
        .collect()
}

/// A mass-cancel that NAMES an account ends that account's held orders only; one that names none is the
/// venue's default account's; a MOUNT's (a strategy's, carrying its own engine's route key) ends only the held
/// orders that mount minted, never the operator's on its account; a market exit as the operator's.
#[test]
fn a_tail_mass_cancel_ends_the_held_orders_of_its_own_account_only() {
    assert_eq!(kept(&[cmd(mass_cancel(Some("ALT")))]), vec!["d"]);
    assert_eq!(
        kept(&[cmd(mass_cancel(None))]),
        vec!["a", "o"],
        "account-less: the default account's"
    );
    let strategy = JournalRecord::StrategySubmit {
        sequence: 1,
        now_ms: 1,
        mount_id: "m".into(),
        intent: mass_cancel(None),
        route_key: Some(vike_execution::testing::account_key("binance#ALT")),
    };
    assert_eq!(kept(&[strategy]), vec!["d", "o"], "a mount's: its own orders only");
    let exit = OrderIntent::MarketExit { venue: Some(vike_model::Venue::Binance), account: None };
    assert_eq!(kept(&[cmd(exit)]), vec!["a", "o"]);
    let all = OrderIntent::MassCancel { venue: None, symbol: None, account: None };
    assert!(kept(&[cmd(all)]).is_empty(), "a cancel naming no venue reaches every account");
}

/// The journaled `OrderOn` of an order client id is its release; a plain `Submit` reusing the order client id was refused live,
/// so the order is still held; a cancel by order client id ends it.
#[test]
fn only_the_journaled_release_or_a_cancel_ends_a_held_order() {
    let mut released = held("d", "binance").request;
    released.release = None;
    let release = JournalRecord::Command {
        sequence: 1,
        now_ms: 1,
        message: Ingest::Command(Command::OrderOn(Box::new(RoutedOrder {
            route_key: vike_execution::RoutedOrderRoute::Account(
                vike_model::accounts::account_keys::AccountRef::sole_account_of(
                    vike_model::Venue::Binance,
                ),
            ),
            intent: OrderIntent::Submit(Box::new(released.clone())),
        }))),
    };
    assert_eq!(kept(&[release]), vec!["a", "o"]);
    assert_eq!(kept(&[cmd(OrderIntent::Submit(Box::new(released)))]), vec!["d", "a", "o"]);
    assert_eq!(kept(&[cmd(OrderIntent::Cancel(key("a")))]), vec!["d", "o"]);
}

/// The same fold over the `Snapshot`'s cancel-first modifies (`live_modifies`), mount `m`'s on ALT and
/// the operator's on the default account: a tail cancel naming the old order or the order the operator first named,
/// a mass cancel or a market exit of its account, a mount's own of its own modify, and the replacement's mint each
/// leave it out of a SNAP-ONLY restore, so an order the operator cancelled is never placed again. The old order's own
/// end in the tail keeps it: that is what it waits for.
#[test]
fn a_tail_cancel_of_its_order_or_account_ends_a_snapped_modify() {
    let row = |old: &str, root: &str, route_key: &str, mount: Option<&str>| {
        crate::JournalSnapshotOrderModify {
            route_key: vike_execution::testing::account_key(route_key),
            mount_id: mount.map(vike_model::MountId::new),
            root: key(root),
            old: key(old),
            request: held("x", route_key).request,
            since_ms: 1,
            filled_at_plan: 0.0,
        }
    };
    let kept = |tail: &[JournalRecord]| -> Vec<String> {
        let snap = [row("aR1", "a", "binance#ALT", Some("m")), row("d", "d", "binance", None)];
        live_modifies(&snap, tail)
            .into_iter()
            .map(|m| vike_order_sessions::test_support::name(m.old).to_string())
            .collect()
    };
    assert_eq!(kept(&[]), vec!["aR1", "d"]);
    assert_eq!(kept(&[cmd(OrderIntent::Cancel(key("aR1")))]), vec!["d"], "its old order");
    assert_eq!(kept(&[cmd(OrderIntent::Cancel(key("a")))]), vec!["d"], "its root");
    assert_eq!(kept(&[cmd(mass_cancel(Some("ALT")))]), vec!["d"], "its account's mass cancel");
    assert_eq!(kept(&[cmd(mass_cancel(None))]), vec!["aR1"], "the default account's");
    let exit = OrderIntent::MarketExit { venue: Some(vike_model::Venue::Binance), account: None };
    assert_eq!(kept(&[cmd(exit)]), vec!["aR1"], "a market exit of its account");
    let own = |mount: &str| JournalRecord::StrategySubmit {
        sequence: 1,
        now_ms: 1,
        mount_id: mount.into(),
        intent: mass_cancel(None),
        route_key: Some(vike_execution::testing::account_key("binance#ALT")),
    };
    assert_eq!(kept(&[own("m")]), vec!["d"], "its own mount's mass cancel");
    assert_eq!(kept(&[own("other")]), vec!["aR1", "d"], "another mount's reaches none of it");
    let minted = JournalRecord::MintedSubmit {
        sequence: 1,
        now_ms: 1,
        request: held("dR1", "binance").request,
        route_key: None,
        replaces: Some(key("d")),
    };
    assert_eq!(kept(&[minted]), vec!["aR1"], "the replacement placed");
    let ended = JournalRecord::Command {
        sequence: 1,
        now_ms: 1,
        message: Ingest::Event(vike_model::events::Event::OrderCanceled(
            vike_model::events::OrderCanceled {
                order_client_id: key("d"),
                timestamp: 1,
                error: None,
                cause: vike_model::events::CancelCause::Venue,
                filled_qty: None,
            },
        )),
    };
    assert_eq!(kept(&[ended]), vec!["aR1", "d"], "its old order's end is what it waits for");
}
