//! The status strip, a backend switch, the window price, and the body's size.

use super::*;
use vike_tradehub_client::node_words::{BackendNodeWords, BackendNodeWordsLostAccount};

// ---- the status strip ------------------------------------------------------------------------

/// Spec §3.8: the strip shows the window's last order and how it came out, read from the
/// snapshot by its order client id. An order from before the window looked is not news, an
/// order of another account never takes the strip, and a new instrument starts clean.
#[test]
fn the_status_strip_follows_the_newest_order_of_the_window_account() {
    let mut tv = WindowView::default();
    let mut snapshot = two_accounts();
    snapshot.orders = vec![std::sync::Arc::new(order("old", None, OrderStatus::Filled))];
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(tv.trade_status, None, "an order from before the window looked");

    snapshot.orders.push(std::sync::Arc::new(order("new", None, OrderStatus::Accepted)));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Info, "Buy 1 limit · ACCEPTED".into()))
    );

    std::sync::Arc::make_mut(&mut snapshot.orders[1]).status = OrderStatus::Filled;
    snapshot.orders.push(std::sync::Arc::new(order("theirs", Some("SUB"), OrderStatus::Rejected)));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Ok, "Buy 1 limit · FILLED".into())),
        "the window's own order, not SUB's"
    );

    follow_status(
        &mut tv,
        vike_errors::HubKey::LOCAL,
        &snapshot,
        "binance",
        Some("SUB"),
        "BTCUSDT",
    );
    assert_eq!(tv.trade_status, None, "a new address starts clean");
}

/// **A refused order says WHY on the strip**, from its `error` (SPEC_NO_TEXT §5): a `REJECTED` order carrying its
/// error reads `Buy 1 limit · REJECTED · error [<id>]: <its words>` instead of the bare status, the words its
/// producer set it from, byte for byte. The controls: the same error on an order that is not refused (a live order
/// also carries the error its last MODIFY was refused with) stays out of the line, and a refusal that recorded no
/// error reads as it always did.
#[test]
fn a_refused_order_says_why_on_the_strip_and_a_live_one_does_not() {
    let said = format!(
        "Buy 1 limit · REJECTED · error [order.risk.mount_stopped]: {}",
        vike_model::RefusalOrderDenialId::MountStopped.template()
    );
    let mut tv = WindowView::default();
    let mut snapshot = two_accounts();
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    let mut refused = order("new", None, OrderStatus::Rejected);
    refused.error = Some(vike_model::RefusalOrderDenial::MountStopped.error_code().into());
    snapshot.orders.push(std::sync::Arc::new(refused));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Error, said)),
        "the error's own id and words"
    );

    std::sync::Arc::make_mut(&mut snapshot.orders[0]).status = OrderStatus::Accepted;
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Info, "Buy 1 limit · ACCEPTED".into())),
        "a live order's modify refusal is not this line"
    );

    std::sync::Arc::make_mut(&mut snapshot.orders[0]).status = OrderStatus::Rejected;
    std::sync::Arc::make_mut(&mut snapshot.orders[0]).error = None;
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Error, "Buy 1 limit · REJECTED".into())),
        "a refusal with no error recorded"
    );
}

/// A RUNNING account whose key changed in the database says so on its own window's strip, calmly
/// (Info), and trades on; the other account's window says nothing, and an empty list says nothing.
/// The window's own last order outranks the note.
#[test]
fn a_running_account_whose_key_changed_says_so_on_its_strip() {
    let snapshot = two_accounts();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    use vike_model::accounts::account_keys::AccountNamed;
    let changed = vec![AccountNamed::from("binance#SUB")];
    let strip = |account,
                 key_changed: &[AccountNamed],
                 status: Option<&(TradeWindowStatusLineKind, String)>| {
        let words =
            BackendNodeWords { key_changed: key_changed.to_vec(), ..BackendNodeWords::default() };
        let src = TradeWindowSources {
            node_words: &words,
            status,
            ..sources(&snapshot, None, &cat, ("binance", account, "BTCUSDT"))
        };
        let p = trade_window_parts(&src);
        (p.tradable, p.status.map(|(k, t)| (k, t.to_string())))
    };
    let (trades, line) = strip(Some("SUB"), &changed, None);
    assert!(trades, "a changed key is a warning, never a stop");
    let warning = vike_tradehub_client::wire::KEY_CHANGED_WARNING;
    assert_eq!(line, Some((TradeWindowStatusLineKind::Info, warning.to_string())));
    assert_eq!(strip(None, &changed, None).1, None, "the default account's key did not change");
    assert_eq!(strip(Some("SUB"), &[], None).1, None, "no list, no text");
    // K-1, typed on both sides: an account this build cannot name, under the same label, is no window's.
    let unknown = [AccountNamed::from("kalshi#SUB")];
    assert_eq!(strip(Some("SUB"), &unknown, None).1, None, "never another venue's key");
    let filled = (TradeWindowStatusLineKind::Ok, "Buy 1 limit · FILLED".to_string());
    assert_eq!(strip(Some("SUB"), &changed, Some(&filled)).1, Some(filled));
}

/// ⚠ A running account cut off from its venue says so on its strip, in an error's colour and above the
/// window's own last order (`FILLED` there would hide it for good), and its picker row carries the
/// badge. It still takes the click: the node's door judges the order. An account that has not lost
/// its way says nothing new.
#[test]
fn a_lost_account_reads_as_such_on_its_strip_and_its_picker_row() {
    let snapshot = two_accounts();
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let why = "The gatewayhub has NO LIVE ADAPTER for this account (panicked): orders are refused.";
    let words = BackendNodeWords {
        lost: vec![BackendNodeWordsLostAccount {
            route_key: "binance#SUB".into(),
            word: "NO ADAPTER",
            why: why.to_string(),
        }],
        ..BackendNodeWords::default()
    };
    let filled = (TradeWindowStatusLineKind::Ok, "Buy 1 limit · FILLED".to_string());
    let on = |account| {
        let src = TradeWindowSources {
            node_words: &words,
            status: Some(&filled),
            ..sources(&snapshot, None, &cat, ("binance", account, "BTCUSDT"))
        };
        let p = trade_window_parts(&src);
        let row = p.accounts.iter().find(|r| r.account == Some("SUB")).and_then(|r| r.lost);
        (p.tradable, p.status.map(|(k, t)| (k, t.to_string())), row.map(|(w, _)| w.to_string()))
    };
    let (trades, line, row) = on(Some("SUB"));
    assert!(trades, "the door judges the order, as it always did");
    assert_eq!(line, Some((TradeWindowStatusLineKind::Error, why.to_string())));
    assert_eq!(row.as_deref(), Some("NO ADAPTER"));
    assert_eq!(on(None).1, Some(filled.clone()), "the default account has not lost its way");
}

/// The node's note on an order it sent rides on THAT order's words, in the colour of the order's own
/// progress, and does not follow a later order. A bracket's note (no id) binds to the first order the
/// strip follows.
#[test]
fn a_node_note_rides_on_its_orders_words_and_on_no_other_order() {
    let note = "closed until Sunday 22:00 UTC";
    let mut tv = WindowView::default();
    let mut snapshot = two_accounts();
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    tv.trade_note = Some(("new".into(), note.into()));
    snapshot.orders.push(std::sync::Arc::new(order("new", None, OrderStatus::Accepted)));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Info, format!("Buy 1 limit · ACCEPTED — {note}"))),
        "the order's progress and the note are one line"
    );
    std::sync::Arc::make_mut(&mut snapshot.orders[0]).status = OrderStatus::Filled;
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Ok, format!("Buy 1 limit · FILLED — {note}"))),
        "the line follows the order, the note stays with it"
    );
    snapshot.orders.push(std::sync::Arc::new(order("later", None, OrderStatus::Accepted)));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Info, "Buy 1 limit · ACCEPTED".into())),
        "a later order does not carry the earlier order's note"
    );

    // a bracket's note names no order client id: it binds to the first order followed, and stays with that one
    let mut tv = WindowView::default();
    let mut snapshot = two_accounts();
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    tv.trade_note = Some((String::new(), note.into()));
    snapshot.orders.push(std::sync::Arc::new(order("entry", None, OrderStatus::Accepted)));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(tv.trade_note, Some(("entry".into(), note.into())));
    snapshot.orders.push(std::sync::Arc::new(order("next", None, OrderStatus::Accepted)));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Info, "Buy 1 limit · ACCEPTED".into()))
    );
}

/// A note the shell put in the strip stays until a NEW order on the address replaces it.
#[test]
fn a_note_stays_until_a_new_order_arrives() {
    let mut tv = WindowView::default();
    let mut snapshot = two_accounts();
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    tv.trade_status =
        Some((TradeWindowStatusLineKind::Error, "Not sent: the account does not trade".into()));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(tv.trade_status.as_ref().map(|s| s.0), Some(TradeWindowStatusLineKind::Error));
    snapshot.orders.push(std::sync::Arc::new(order("next", None, OrderStatus::Submitted)));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Info, "Buy 1 limit · SUBMITTED".into()))
    );
}

/// Fix round 1, M-3(a): on a node that names no order's account (Ruling R9) the strip follows
/// nothing: it cannot tell the window's orders from another account's.
#[test]
fn the_status_strip_follows_nothing_on_a_node_that_does_not_attribute_orders() {
    let mut tv = WindowView::default();
    let mut snapshot = snapshot_with(vec![
        block("binance", None, "", None),
        block("binance", Some("SUB"), "", None),
    ]);
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    snapshot.orders.push(std::sync::Arc::new(order("whose", None, OrderStatus::Accepted)));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(tv.trade_status, None);
    assert_eq!(tv.trade_status_order_client_id, None);
}

/// The status strip follows an order exactly when the dispatcher's `owns_order` gives it to the
/// window — a DONE order included, which the markers' `window_orders` leaves out — checked
/// against an EXPLICIT table. (This was a parity test against the glue's own copy of the rule;
/// the copy is deleted and the strip calls `owns_order` itself, so a parity test would compare
/// the rule with itself.) Each fixture order is shown to the window ALONE, so every clause
/// that excludes it — another account's order, another venue's, another symbol's, an account
/// the server does not run, a venue whose blocks attribute nothing — is visible in the strip.
/// Every wrong answer is collected, so one run names every clause a change broke.
#[test]
fn the_strip_follows_the_dispatchers_attribution_live_or_done() {
    let elsewhere = |mut o: OrderView, venue: &str, symbol: &str| -> OrderView {
        o.venue = vike_model::Venue::from_word(venue).expect("a roster venue").into();
        o.symbol = symbol.into();
        o
    };
    let fixtures = || {
        vec![
            order("d", None, OrderStatus::Accepted),
            order("s", Some("SUB"), OrderStatus::Accepted),
            order("x", Some("OTHER"), OrderStatus::Accepted),
            elsewhere(order("v", None, OrderStatus::Accepted), "bybit", "BTCUSDT"),
            elsewhere(order("y", None, OrderStatus::Accepted), "binance", "ETHUSDT"),
            order("f", None, OrderStatus::Filled),
        ]
    };
    let node = |blocks: Vec<VenueBlock>| {
        let mut s = snapshot_with(blocks);
        s.portfolio.venues.push(block("bybit", None, "BTCUSDT", Some(AccountTier::Paper)));
        s
    };
    let modern = node(vec![
        block("binance", None, "BTCUSDT", Some(AccountTier::Live)),
        block("binance", Some("SUB"), "BTCUSDT", Some(AccountTier::Demo)),
    ]);
    let one_labelled = node(vec![block("binance", Some("SUB"), "", None)]);
    let unattributed =
        node(vec![block("binance", None, "", None), block("binance", Some("SUB"), "", None)]);
    let cases: [(&str, &CoreSnapshot, Option<&str>, &[&str]); 9] = [
        ("modern", &modern, None, &["d", "f"]),
        ("modern", &modern, Some("SUB"), &["s"]),
        ("modern", &modern, Some("OTHER"), &[]),
        ("one labelled", &one_labelled, None, &[]),
        ("one labelled", &one_labelled, Some("SUB"), &["d", "s", "x", "f"]),
        ("one labelled", &one_labelled, Some("OTHER"), &[]),
        ("R9", &unattributed, None, &[]),
        ("R9", &unattributed, Some("SUB"), &[]),
        ("R9", &unattributed, Some("OTHER"), &[]),
    ];

    let mut wrong = Vec::new();
    for (name, base, account, want) in cases {
        for o in fixtures() {
            let mut tv = WindowView::default();
            // the window looks at its address first, so what follows is an order it saw appear
            follow_status(&mut tv, vike_errors::HubKey::LOCAL, base, "binance", account, "BTCUSDT");
            let mut snapshot = base.clone();
            snapshot.orders = vec![std::sync::Arc::new(o.clone())];
            follow_status(
                &mut tv,
                vike_errors::HubKey::LOCAL,
                &snapshot,
                "binance",
                account,
                "BTCUSDT",
            );
            let follows = tv.trade_status_order_client_id == Some(o.order_client_id);
            let id = snapshot.order_sessions.render(o.order_client_id);
            if follows != want.contains(&id.as_str()) {
                wrong.push(format!("{name} {account:?} {} follows={follows}", id.as_str()));
            }
        }
    }
    assert!(wrong.is_empty(), "the strip follows the wrong orders: {wrong:?}");
}

/// M-1 of the final review (slice B): a backend SWITCH forgets what the strip was following. On
/// the new node's first snapshot a window at the same address starts clean: it shows neither
/// the old backend's order line nor the new node's newest pre-existing order as its own.
///
/// ⚠ Between the two the shell publishes the EMPTY snapshot a switch leaves
/// (`CoreSnapshot::empty("observing", "", vike_order_sessions::test_support::table())`, `backend_connection`'s `switch_backend`), and the window
/// draws it, every frame, until the new node speaks (the FW2 review). A look taken there saw
/// no order, so the new node's newest pre-existing order then read as one that APPEARED, and
/// the strip followed it as if this window had placed it. A snapshot that has said nothing is
/// no look: it takes no baseline. The same frames run at startup, for a restored window.
#[test]
fn a_backend_switch_starts_the_strip_clean_on_the_new_node() {
    let id = egui::Id::unique("trade");
    let mut tv = WindowView::default();
    let mut old = two_accounts();
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &old, "binance", None, "BTCUSDT");
    old.orders.push(std::sync::Arc::new(order("mine", None, OrderStatus::Accepted)));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &old, "binance", None, "BTCUSDT");
    assert!(tv.trade_status.is_some(), "the strip follows the window's order on the old node");

    let mut views = std::collections::HashMap::from([(id, tv)]);
    crate::ui::windows::on_backend_switch(&mut views, &mut None);
    let mut tv = views.remove(&id).expect("the window");
    let silent = CoreSnapshot::empty("observing", "", vike_order_sessions::test_support::table());
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &silent, "binance", None, "BTCUSDT");
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &silent, "binance", None, "BTCUSDT");
    let mut new = two_accounts();
    new.orders = vec![std::sync::Arc::new(order("theirs", None, OrderStatus::Accepted))];
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &new, "binance", None, "BTCUSDT");
    assert_eq!(tv.trade_status, None, "nothing from the old node, nothing that predates the look");
    assert_eq!(tv.trade_status_order_client_id, None);
}

/// The bar's price and the ladder's outlined row are the book's MID on the desktop (final
/// review A, Minor 17, and the FW2 review): a snapshot reaches the desktop through
/// `observe_decode::wire_to_core`, `CoreSnapshotWire` carries no marks, and the decode leaves
/// `marks` empty, so the window has no last trade price to read. Built here through the real
/// decode, not a snapshot with marks planted in it; the bar's hover says "Mid price".
#[test]
fn the_window_price_is_the_books_mid_on_a_snapshot_from_the_node() {
    use vike_tradehub_client::observe_decode::wire_to_core;
    use vike_tradehub_client::test_support::observe_frame::full_wire_snapshot;
    let mut book = L2Book::new(0.1);
    book.apply_snapshot(
        1,
        &[vike_marketdata::L2BookLevel::new(99.9, 1.0)],
        &[vike_marketdata::L2BookLevel::new(100.1, 1.0)],
    );
    let snapshot = wire_to_core(
        vike_errors::HubKey::LOCAL,
        &full_wire_snapshot(),
        &vike_order_sessions::test_support::table(),
    );
    assert!(snapshot.marks.is_empty(), "CONTROL: no mark crosses the wire");
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let last = |book: Option<&L2Book>| {
        let src = TradeWindowSources {
            book,
            ..sources(&snapshot, None, &cat, ("binance", None, "BTCUSDT"))
        };
        trade_window_parts(&src).last
    };
    let mid = last(Some(&book)).expect("the book's mid");
    assert!((mid - 100.0).abs() < 1e-9, "{mid}");
    assert_eq!(last(None), None, "no book: a dash");
}

/// M-10 of the final review (slice B): a block whose route key IS an account label, but whose
/// label disagrees with it (dropped on the wire, or naming another account), offers no row: the
/// row's account is a ROUTING answer and the two cannot both be it: the label-agreement arm of
/// `account_rows`, for a block that keeps a label beside the route key's other one.
#[test]
fn a_block_whose_label_disagrees_with_its_route_key_offers_no_row() {
    let mut snapshot = two_accounts();
    for (route_key, label) in [("binance#TEAM", None), ("binance#DESK", Some("OTHER"))] {
        snapshot.portfolio.venues.push(VenueBlock {
            venue: vike_model::Venue::Binance,
            account: label.map(|l| AccountLabel::parse(l).expect("a test label")),
            route_key: vike_execution::testing::account_key(route_key),
            symbol: "BTCUSDT".into(),
            tier: Some(AccountTier::Live),
            ..Default::default()
        });
    }
    let cat = synced(&btc_catalog(), &snapshot, "binance", "BTCUSDT", "");
    let dir = two_accounts_directory();
    for dir in [None, Some(&dir)] {
        let p = trade_window_parts(&sources(&snapshot, dir, &cat, ("binance", None, "BTCUSDT")));
        let binance: Vec<_> = p
            .accounts
            .iter()
            .filter(|r| r.venue == "binance")
            .map(|r| (r.account, r.name))
            .collect();
        assert_eq!(binance, [(None, "main"), (Some("SUB"), "SUB")], "directory: {}", dir.is_some());
    }
}

/// `vike_order_entry::trade_window::layout::chrome` is THIS window's: a Trade window is sized by it
/// (`layout::window_size`, FW5 B1), and a chrome counted short opens a window whose form is
/// cut again. Drawn as the desktop draws a Trade window, through the real `show_window` and
/// `tool_title_bar`: the title bar, the body margin's frame, then the body, which
/// `crates/vike-desktop/src/tool_window.rs`'s `tool_content` opens with the density's gap (modelled
/// here: that crate is not built by this gate). At every density the rect the body is handed
/// is the window's size less that chrome.
#[test]
fn the_trade_windows_body_is_its_size_less_the_chrome_its_layout_assumes() {
    use crate::ui::window::{
        TOOL_BODY_MARGIN, WindowKind, WindowState, show_window, tool_title_bar,
    };
    use vike_ui_theme::appearance::{ThemeAppearance, install};
    use vike_ui_theme::metrics::ThemeDensity;
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
    for density in ThemeDensity::ALL {
        let context = egui::Context::default();
        install(&context, &ThemeAppearance { density, ..ThemeAppearance::default() });
        let size = egui::vec2(600.0, 700.0);
        let rect = egui::Rect::from_min_size(egui::pos2(40.0, 30.0), size);
        let mut w = WindowState::tool("trade-1", WindowKind::Trade, rect);
        let mut body = egui::Rect::NOTHING;
        for _ in 0..3 {
            context.begin_pass(egui::RawInput { screen_rect: Some(screen), ..Default::default() });
            show_window(&context, &mut w, screen, |ui, bounds| {
                let _ = tool_title_bar(ui, WindowKind::Trade, false);
                egui::Frame::new().inner_margin(TOOL_BODY_MARGIN).show(ui, |ui| {
                    bounds.show(ui, |ui| {
                        ui.add_space(crate::ui::window::title_bar::body_gap(
                            WindowKind::Trade,
                            density.metrics().gap,
                        ));
                        body = ui.available_rect_before_wrap();
                    });
                });
                egui::Vec2::ZERO
            });
            context.end_pass().drop_without_applying_deltas();
        }
        let want = size - vike_order_entry::trade_window::layout::chrome();
        assert!(
            (body.size() - want).length() < 0.01,
            "{density:?}: a {size:?} window hands its body {:?}; the layout counts {want:?}",
            body.size()
        );
    }
}

/// Decision 0140: an order the node recorded as priced off delayed (or frozen) data says so on the
/// strip, beside its status; a real-time or unlabelled one reads exactly as before.
#[test]
fn the_status_strip_names_an_order_priced_off_delayed_data() {
    let mut tv = WindowView::default();
    let mut snapshot = two_accounts();
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    let mut delayed = order("d", None, OrderStatus::Accepted);
    delayed.data_delay = Some(vike_model::StreamDelay::DELAYED);
    snapshot.orders.push(std::sync::Arc::new(delayed));
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Info, "Buy 1 limit · ACCEPTED · DELAYED".into()))
    );

    std::sync::Arc::make_mut(&mut snapshot.orders[0]).data_delay =
        Some(vike_model::StreamDelay::RealTime);
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Info, "Buy 1 limit · ACCEPTED".into()))
    );

    std::sync::Arc::make_mut(&mut snapshot.orders[0]).data_delay =
        Some(vike_model::StreamDelay::Frozen);
    follow_status(&mut tv, vike_errors::HubKey::LOCAL, &snapshot, "binance", None, "BTCUSDT");
    assert_eq!(
        tv.trade_status,
        Some((TradeWindowStatusLineKind::Info, "Buy 1 limit · ACCEPTED · FROZEN".into()))
    );
}
