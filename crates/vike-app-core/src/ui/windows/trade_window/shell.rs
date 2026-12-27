//! The Trade window's SHELL half: what the desktop's window loop does with a Trade window once the
//! widget has drawn (the Trade window plan's Task 19, pre-flight finding C2).
//!
//! # Why it is here and not in the shell
//! `vike-desktop` is outside every CI roster lane: the `app-check` job compiles and clippy-gates it
//! and runs none of its logic, and `crates/vike-ops/tests/gui/ci_excluded_gui_shell_ratchet/ratchet.rs`'s
//! `the_gui_shell_does_not_grow` refuses to let that crate grow. Everything the window loop decides
//! about a Trade window is therefore decided here, where it is tested, and
//! `crates/vike-desktop/src/app_ui/mod.rs`'s `draw_windows` keeps the calls: [`account_directory_reply`],
//! [`account_directory_unavailable`] and the control link (`crate::backend::tradehub_control::BackendControlLink::of`) read once before the
//! window loop, [`TradeWindowFrame::drain`] per window inside it, then [`forget_held_of_closed_windows`],
//! [`route_rejects`] (or [`refuse_unsent`]), [`account_directory_due`] and [`spawn_directory_fetch`] after
//! it; `App::apply_backend_action` calls [`on_backend_switch`].
//!
//! # ⚠ The address is the one the window DREW, and a text that is not a label sends nothing
//! A window's order intents are addressed with `vike_order_entry::trade_window::address::TradeWindowAddress::parse` over the venue,
//! account text and symbol the widget was drawn with, computed ONCE before the intents are drained:
//! a pick earlier in the same frame moves the window, never an order the trader placed before it.
//! The account text is the one the window ADDRESSED (`WindowView::trade_account_in_force`): a lane
//! twin's for a perpetual while the twin is up, so its orders, and the refusals that come back to its
//! strip, name the twin's book.
//! When the account text is not an account label, every order intent of the window is DROPPED and
//! its strip says why ([`UNADDRESSABLE_WHY`]). It is never read as `None`: `None` is the venue's
//! DEFAULT account, so the `.ok()` habit would place the order on a different book.
//!
//! # What reaches a window's strip, and what does not (Ruling R8(3), pre-flight I7)
//! The strip shows what the PLANNER refused ([`route_rejects`]: the window's venue, symbol AND
//! account must match, minor 31) — a TP/SL bracket on an engine whose lane cannot hold its
//! stop-loss included, which the node would refuse too — that nothing was sent from a desktop with
//! no control channel ([`refuse_unsent`]), and each order's state from the snapshot (the glue's
//! `follow_status`). Before any click the window already says why it takes no order at all, a
//! read-only desktop and a lost control link among the causes (the glue's `refusal`).
//!
//! A refusal of an ORDER by the node reaches the strip too: the shell keeps each sent order's ticket
//! (`crate::orders::node_refusals::SentOrders`) and puts the node's own words on the windows at its
//! address ([`route_node_refusals`]), because a refusal at the node's edge leaves no order row. An
//! order whose link died before the answer is said there as OUTCOME UNKNOWN or NOT SENT, in the
//! words `vike-trader` and `vike-mcp` show (`vike_tradehub_client::UnansweredCommand`).
//! Every refusal after the planner is also logged and LATCHED on the control handle by
//! `crate::backend::tradehub_control::send_to_backend`, and shows in the status bar's control
//! segment until the operator dismisses it:
//! * a command with no wire form (no ticket, so nothing on a strip);
//! * one the routing gate holds back (`vike_tradehub_client::venue_routing::may_send_to_backend`);
//! * one the client refuses before the wire: `TradehubControlHandle::try_command`'s `Busy` (the queue
//!   to the node was full) or `Gone` (the link closed), or a verb the node predates (a TP/SL
//!   bracket to a node without the `bracket` capability);
//! * one the NODE refuses (its control rate limit cutting a large Cancel all into a part sent and a
//!   part refused, a bracket rule): it comes back on the control channel to the same segment; a
//!   refused order or bracket is on its window's strip as well.
//!
//! # The node's directory
//! Venue names and the account list are the node's `Directory` reply
//! (`vike_tradehub_client::directory`), fetched on a throwaway thread ([`spawn_directory_fetch`]),
//! once per backend and then at most once every [`ACCOUNT_DIRECTORY_MAX_AGE`] while an open Trade window
//! needs it ([`should_fetch_directory`]). A failed fetch ENDS like a good one, so a node that
//! refuses the verb is asked once a minute, never every frame; it keeps the last good list; and it
//! is logged. The window stays usable without a list: it names venues by their keys and lists the
//! accounts the snapshot runs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{TradeWindowPick, UNADDRESSABLE_WHY};
use crate::orders::node_refusals::SentOrderWord;
use crate::ui::window::{WindowKind, WindowState};
use crate::ui::windows::WindowView;
use vike_hub_protocol::call::HubCallError;
use vike_model::accounts::account_keys::AccountLabel;
use vike_order_entry::dispatch::{
    OrderEntryDispatchInputs, OrderEntryDispatchReject, OrderEntryDispatchSource, plan_dispatch,
};
use vike_order_entry::trade_window::address::TradeWindowAddress;
use vike_order_entry::trade_window::{TradeWindowAction, TradeWindowStatusLineKind};
use vike_tradehub_client::command_lift::wire_from_command;
use vike_tradehub_client::order_checks::OrderLimits;
use vike_tradehub_client::wire::{AccountDirectoryWire, CommandWire};
use vike_utility::errors::CarriedRefusal;
use vike_utility::mutex::lock;

/// How many recently used instruments a window keeps (the instrument picker's "Recent" rows).
const RECENT_KEPT: usize = 5;

/// What a window shows when its order intents could not be sent because this desktop has no
/// control channel to the server: a read-only connection (not armed, or no device key), or one still
/// connecting.
pub(crate) const NOT_SENT_NO_CONTROL: &str = "Not sent: this desktop has no control connection to the \
                                       server (a read-only connection, or one still connecting).";

/// What the Trade windows asked of the shell in one frame, gathered while the window loop holds the
/// windows and applied after it.
#[derive(Debug, Default)]
pub struct TradeWindowFrame {
    /// Every order intent, each with the address of the window that emitted it, in drawing order.
    /// They go to `vike_order_entry::dispatch::OrderEntryDispatchInputs::trade_actions` unchanged.
    pub orders: Vec<(TradeWindowAddress, TradeWindowAction)>,
    /// A window's "Connect" asked for the Connections window.
    pub open_connections: bool,
    /// The instrument of the window the trader last ACTED in this frame (an order, a pick, a
    /// Connect), the one a new window copies (minor 26). `None` when nobody acted: the shell keeps
    /// the window it already had ([`Self::remember`]).
    pub acted: Option<TradeWindowPick>,
    /// The book each window shows, `(venue, venue-native symbol)`, after this frame's picks: the
    /// depth streams the shell keeps running.
    pub books: Vec<(String, String)>,
}

impl TradeWindowFrame {
    /// Drain one Trade window's intents after the widget drew (C2's `drain_trade_window`): apply
    /// its picks, notes, seed and view-size change to the window, and address its orders.
    pub fn drain(&mut self, w: &mut WindowState, tv: &mut WindowView) {
        // ONE address, from the state the widget drew (minor 30): a pick below moves the window,
        // never an order placed before it.
        // …with the account the window ADDRESSED (a lane twin's for a perpetual, `WindowView::trade_lane`).
        let drawn = TradeWindowAddress::parse(&w.venue, tv.trade_account_in_force(), &w.symbol);
        let mut acted = false;
        let mut dropped = 0usize;
        for action in tv.trade_actions.drain(..) {
            match action {
                TradeWindowAction::PickSymbol { venue, symbol } => {
                    // Another venue does not run the account this window named (carry 6).
                    if venue != w.venue {
                        tv.trade_account = None;
                    }
                    tv.trade_recent.retain(|(v, s)| *v != venue || *s != symbol);
                    tv.trade_recent.insert(0, (venue.clone(), symbol.clone()));
                    tv.trade_recent.truncate(RECENT_KEPT);
                    (w.venue, w.symbol) = (venue, symbol);
                    acted = true;
                }
                // The row's venue AND the symbol it opens there (C3), never this venue's symbol.
                TradeWindowAction::PickAccount { venue, account, symbol } => {
                    (w.venue, w.symbol, tv.trade_account) = (venue, symbol, account);
                    acted = true;
                }
                TradeWindowAction::OpenConnections => {
                    self.open_connections = true;
                    acted = true;
                }
                // A note stays only if the strip stops following an order (carry 5).
                TradeWindowAction::Note { kind, text } => {
                    tv.trade_status = Some((kind, text));
                    tv.trade_status_order_client_id = None;
                }
                // The order intents, NAMED (M-3 of the A4 review): a catch-all binding here would
                // address a new non-order intent as an order; a new variant is a compile error.
                order @ (TradeWindowAction::Place { .. }
                | TradeWindowAction::Modify { .. }
                | TradeWindowAction::Cancel(_)
                | TradeWindowAction::CancelSide(_)
                | TradeWindowAction::CancelAll
                | TradeWindowAction::ClosePosition
                | TradeWindowAction::Reverse) => match &drawn {
                    Some(address) => {
                        self.orders.push((address.clone(), order));
                        acted = true;
                    }
                    None => dropped += 1,
                },
            }
        }
        if dropped > 0 {
            tracing::warn!(
                venue = %w.venue,
                symbol = %w.symbol,
                "Trade window: {dropped} order intent(s) not sent: {UNADDRESSABLE_WHY}"
            );
            tv.trade_status =
                Some((TradeWindowStatusLineKind::Error, UNADDRESSABLE_WHY.to_string()));
            tv.trade_status_order_client_id = None;
        }
        // The glue's first-frame seed (carry 7): applied whenever it offers one.
        if let Some(p) = tv.trade_pick.take() {
            (w.venue, w.symbol, tv.trade_account) = (p.venue, p.symbol, p.account);
        }
        if let Some(size) = tv.trade_resize.take() {
            w.size = size;
            w.pending = Some(egui::Rect::from_min_size(w.screen_position, size));
        }
        if w.symbol.is_empty() {
            return;
        }
        if acted {
            self.acted = Some(TradeWindowPick {
                venue: w.venue.clone(),
                account: tv.trade_account.clone(),
                symbol: w.symbol.clone(),
            });
        }
        self.books.push((w.venue.clone(), w.symbol.clone()));
    }

    /// Keep the window the trader acted in this frame as the one a new window copies; a frame
    /// nobody acted in leaves `last` as it was.
    pub fn remember(&mut self, last: &mut Option<TradeWindowPick>) {
        if let Some(p) = self.acted.take() {
            *last = Some(p);
        }
    }
}

/// What a BACKEND SWITCH must forget (M-10/M-7 of the A4 review): every Trade window's held
/// (confirm-pending) order, what its status strip was following, and the window a new one copies.
///
/// ⚠ A held order is keyed on the window's venue, account, symbol and mode, and on NO backend: the
/// widget drops it when a DRAWN window's address changes, but a window that is not drawn during the
/// switch (minimized, or hidden behind a maximized one) keeps it, and if the new backend runs the
/// same account in the same mode, a confirm would send it to the NEW backend's book. So the shell
/// calls this on every switch, for every window, drawn or not. `last_trade` names the old backend's
/// instrument and account, which the new one may not run.
///
/// The strip is keyed on no backend either (M-1 of the final review, slice B): left alone it kept
/// the old backend's order line while the new one connected, and on the new node's first snapshot
/// it took that node's newest pre-existing order — same address, nothing seen there yet — for the
/// window's own. Forgetting what it followed and what it has seen starts it clean, exactly as a new
/// window starts.
pub fn on_backend_switch(
    views: &mut HashMap<egui::Id, WindowView>,
    last_trade: &mut Option<TradeWindowPick>,
) {
    for tv in views.values_mut() {
        tv.trade.held = None;
        // Another backend's answer: the next backend may be read-only and never ask again.
        tv.trade_preview = None;
        tv.trade_status = None;
        tv.trade_status_order_client_id = None;
        tv.trade_seen = None;
    }
    *last_trade = None;
}

/// A CLOSED Trade window forgets its held (confirm-pending) order (M-8 of the final review, slice
/// B). Closing a window (✕) keeps its `WindowView` for the rail, and reopening it showed the old
/// order with a live Place, priced at whatever was typed then. Called every frame, so a window
/// reopened later has nothing held; an OPEN window (minimized included) keeps its own.
pub fn forget_held_of_closed_windows(
    wins: &[WindowState],
    views: &mut HashMap<egui::Id, WindowView>,
) {
    for w in wins.iter().filter(|w| !w.open && w.kind == WindowKind::Trade) {
        if let Some(tv) = views.get_mut(&w.id) {
            tv.trade.held = None;
        }
    }
}

/// Whether a refusal came from a Trade window. Exhaustive, so a new submit path has to say.
fn from_trade_window(source: OrderEntryDispatchSource) -> bool {
    match source {
        OrderEntryDispatchSource::Trade
        | OrderEntryDispatchSource::TradeBracket
        | OrderEntryDispatchSource::Dom
        | OrderEntryDispatchSource::DomExit => true,
        OrderEntryDispatchSource::Cockpit | OrderEntryDispatchSource::Options => false,
    }
}

/// `account` with the default account spelled `None`, whichever way it arrived: the dispatcher
/// names the default account `DEFAULT` on a venue that runs a second one.
fn named(account: Option<&AccountLabel>) -> Option<&AccountLabel> {
    account.filter(|l| !l.is_default())
}

/// Write `text` on the strip of EVERY Trade window at `(venue, symbol, account)`, and stop the
/// strip following an order so it stays there (M-1 of the A4 review). A refusal names an address,
/// not a window, so two windows on one address both show it; that is the same book, and the
/// trader sees the refusal wherever they look at it.
fn post(
    wins: &[WindowState],
    views: &mut HashMap<egui::Id, WindowView>,
    at: (&str, &str, Option<&AccountLabel>),
    text: &str,
) {
    at_address(wins, views, at, |tv| {
        tv.trade_status = Some((TradeWindowStatusLineKind::Error, text.to_string()));
        tv.trade_status_order_client_id = None;
    });
}

/// Apply `apply` to the view of EVERY Trade window at `(venue, symbol, account)`.
fn at_address(
    wins: &[WindowState],
    views: &mut HashMap<egui::Id, WindowView>,
    at: (&str, &str, Option<&AccountLabel>),
    mut apply: impl FnMut(&mut WindowView),
) {
    let (venue, symbol, account) = at;
    for w in wins.iter().filter(|w| w.kind == WindowKind::Trade && w.venue == venue) {
        let Some(tv) = views.get_mut(&w.id) else { continue };
        let window = TradeWindowAddress::parse(&w.venue, tv.trade_account_in_force(), &w.symbol);
        if window.is_some_and(|a| a.symbol == symbol && named(a.account.as_ref()) == named(account))
        {
            apply(tv);
        }
    }
}

/// Put each of the planner's refusals of a Trade window intent on the strip of the windows at its
/// venue, symbol AND account (minor 31): a window on another account of the same symbol never
/// shows a refusal that was not its own.
pub fn route_rejects(
    wins: &[WindowState],
    views: &mut HashMap<egui::Id, WindowView>,
    rejects: &[OrderEntryDispatchReject],
) {
    for r in rejects.iter().filter(|r| from_trade_window(r.source)) {
        let text = format!("Not sent: {}", r.reason);
        post(wins, views, (&r.venue, &r.symbol, r.account.as_ref()), &text);
    }
}

/// Put the node's refusals of sent orders (`crate::orders::node_refusals::SentOrders::poll`) on the
/// strip of the windows at each order's venue, symbol AND account, in the node's own words: the
/// refusal leaves no order row, so nothing else would tell the window that sent it. A NOT NOW (a node
/// still starting, its core busy: `SentOrderWord::NotNow`) is no refusal: it is said in its one wording
/// (`vike_tradehub_client::CommandRefusal`'s `Display`) as an INFO line, never as "Not placed" in the error
/// colour, which reads final. A NOTE on an order
/// the node accepted and sent (the closed-market note) rides on the SAME strip, on the words of that
/// order (`WindowView::trade_note`, read by `follow_status`): the line the window already has, no new
/// widget, and never worded or coloured as a refusal.
pub fn route_node_refusals(
    wins: &[WindowState],
    views: &mut HashMap<egui::Id, WindowView>,
    refusals: &[(TradeWindowAddress, SentOrderWord)],
) {
    for (at, word) in refusals {
        let address = (at.venue.as_str(), at.symbol.as_str(), at.account.as_ref());
        match word {
            // Not a refusal, so not the error colour: the node takes the same order shortly.
            SentOrderWord::NotNow(refusal) => at_address(wins, views, address, |tv| {
                tv.trade_status = Some((TradeWindowStatusLineKind::Info, refusal.to_string()));
                tv.trade_status_order_client_id = None;
            }),
            SentOrderWord::Refused(refusal) => {
                post(wins, views, address, &format!("Not placed: {refusal}"))
            }
            SentOrderWord::Noted { order_client_id, text } => {
                at_address(wins, views, address, |tv| {
                    tv.trade_note = Some((order_client_id.clone(), text.clone()));
                })
            }
            SentOrderWord::Unanswered { unanswered, .. } => {
                post(wins, views, address, &unanswered.to_string())
            }
        }
    }
}

/// Say on each window that tried that its order intents were not sent, because this desktop has no
/// control channel (`NOT_SENT_NO_CONTROL`).
pub fn refuse_unsent(
    wins: &[WindowState],
    views: &mut HashMap<egui::Id, WindowView>,
    orders: &[(TradeWindowAddress, TradeWindowAction)],
) {
    for (address, _) in orders {
        post(
            wins,
            views,
            (&address.venue, &address.symbol, address.account.as_ref()),
            NOT_SENT_NO_CONTROL,
        );
    }
}

/// Where a held order's dry run lands: `vike_tradehub_client::preview_command`'s answer, once it has one.
pub(crate) type TradeWindowHeldPreviewSlot =
    Arc<Mutex<Option<(bool, Option<CarriedRefusal>, Vec<String>)>>>;

/// The node's dry run of one order held for a confirm: what was asked, and its answer when it lands.
#[derive(Clone, Debug)]
pub struct TradeWindowHeldPreview {
    asked: TradeWindowAction,
    answer: TradeWindowHeldPreviewSlot,
}

impl TradeWindowHeldPreview {
    /// The held order this dry run is about.
    pub(crate) fn asked(&self) -> &TradeWindowAction {
        &self.asked
    }

    /// What the confirm prompt says: that the node would refuse the order, in its words under its one id, or
    /// its notes on one it would send (`qty 15 goes out as 20`). Nothing before the answer, and nothing after
    /// a dry run that failed: the node judges the order at the send either way.
    pub(crate) fn says(&self) -> Option<String> {
        let answer = lock(&self.answer);
        let (accepted, reason, notes) = answer.as_ref()?;
        if !accepted {
            let why = reason
                .as_ref()
                .map_or_else(|| "it gave no reason".into(), CarriedRefusal::rendered);
            return Some(format!("The node would refuse this: {why}"));
        }
        (!notes.is_empty()).then(|| notes.join(" "))
    }
}

/// The one command a held order would send, as the wire carries it, with no order client id: a dry run
/// mints none, and the door refuses an id an earlier order carries. `None` for a held order that names
/// no size (a cancel), one the local preview refuses (the click says that) or one that is two commands.
fn held_command(
    w: &WindowState,
    tv: &WindowView,
    snapshot: &vike_execution::CoreSnapshot,
    limits: &OrderLimits,
) -> Option<CommandWire> {
    let held = tv.trade.held.clone()?;
    if !matches!(
        held,
        TradeWindowAction::Place { .. }
            | TradeWindowAction::ClosePosition
            | TradeWindowAction::Reverse
    ) {
        return None;
    }
    let address = TradeWindowAddress::parse(&w.venue, tv.trade_account_in_force(), &w.symbol)?;
    let inputs = OrderEntryDispatchInputs {
        trade_actions: vec![(address, held)],
        ..OrderEntryDispatchInputs::default()
    };
    // the dry run's own table: its id is cleared below, so no key outlives this call
    let sessions = vike_model::orders::client_id::OrderSessions::new();
    let plan = plan_dispatch(inputs, limits, snapshot, 0, 0, None, &sessions);
    let [command] = plan.commands.as_slice() else { return None };
    let mut wire = wire_from_command(command, &sessions)?;
    if let CommandWire::Submit(request) = &mut wire {
        request.order_client_id.clear();
    }
    Some(wire)
}

/// Keep each open Trade window's dry run on the order it holds for a confirm: `ask` starts one (off this
/// thread; the desktop's device key signs it) the first frame a window holds an order, and once
/// only, and it is forgotten with the order. So the prompt can say what the node would do BEFORE the
/// trader confirms, which a one-click order learns only from the answer to its send.
pub(crate) fn preview_held_orders(
    wins: &[WindowState],
    views: &mut HashMap<egui::Id, WindowView>,
    snapshot: &vike_execution::CoreSnapshot,
    limits: &OrderLimits,
    ask: impl Fn(CommandWire, TradeWindowHeldPreviewSlot),
) {
    for w in wins.iter().filter(|w| w.open && w.kind == WindowKind::Trade) {
        let Some(tv) = views.get_mut(&w.id) else { continue };
        let Some(held) = tv.trade.held.clone() else {
            tv.trade_preview = None;
            continue;
        };
        if tv.trade_preview.as_ref().is_some_and(|p| p.asked == held) {
            continue;
        }
        let answer = TradeWindowHeldPreviewSlot::default();
        if let Some(command) = held_command(w, tv, snapshot, limits) {
            ask(command, Arc::clone(&answer));
        }
        tv.trade_preview = Some(TradeWindowHeldPreview { asked: held, answer });
    }
}

/// The shell's cache of one backend's `Directory` reply.
#[derive(Debug, Clone, Default)]
pub struct TradeWindowAccountDirectory {
    /// The backend the reply is FROM. A reply for another backend is dropped.
    pub address: String,
    /// `true` while a fetch is on the wire.
    pub pending: bool,
    /// When the last fetch ENDED, reply or refusal, so an older node is not asked every frame.
    pub(crate) fetched_at: Option<Instant>,
    /// The last GOOD reply. `None` before one and for a backend that never answered (a node that
    /// predates the verb, or one whose settings database it cannot read). A failed REFRESH keeps
    /// it: a stale list beats an empty one. Only a backend switch clears it.
    pub reply: Option<Arc<AccountDirectoryWire>>,
}

/// How old a reply may get while a Trade window is open. Accounts are added and switched on
/// rarely; a minute is the longest a new one waits to appear in the list, and the shortest a node
/// that refuses the verb waits to be asked again.
pub(crate) const ACCOUNT_DIRECTORY_MAX_AGE: Duration = Duration::from_secs(60);

/// Whether the shell starts a `Directory` fetch this frame: a backend is active and the slot holds
/// nothing for it, or holds a reply older than [`ACCOUNT_DIRECTORY_MAX_AGE`] while a Trade window is open.
/// Never while one for the SAME backend is on the wire.
///
/// ⚠ The backend is compared FIRST (M-2 of the final review, slice B): a switch while the left
/// backend's fetch is still on the wire starts the new backend's at once — [`spawn_directory_fetch`]
/// resets the slot, and the left fetch's result is dropped when it lands — rather than waiting for
/// a fetch that might never end.
pub(crate) fn should_fetch_directory(
    active: Option<&str>,
    slot: &TradeWindowAccountDirectory,
    trade_open: bool,
    now: Instant,
) -> bool {
    let Some(address) = active else { return false };
    if slot.address != address {
        return true;
    }
    if slot.pending {
        return false;
    }
    match slot.fetched_at {
        None => true,
        Some(at) => trade_open && now.duration_since(at) >= ACCOUNT_DIRECTORY_MAX_AGE,
    }
}

/// Land a finished fetch in the slot. A result for a backend the slot no longer names is dropped.
/// A refusal or a failure still ENDS the fetch (so an older node, or one answering "directory
/// unavailable", is asked once a minute and never every frame) but KEEPS the last good reply: a
/// transient error must not blank a list the operator is looking at. [`spawn_directory_fetch`] is
/// what resets the slot when the backend changes.
pub(crate) fn apply_directory_result(
    slot: &mut TradeWindowAccountDirectory,
    address: &str,
    result: Result<AccountDirectoryWire, HubCallError>,
    now: Instant,
) {
    if slot.address != address {
        return;
    }
    slot.pending = false;
    slot.fetched_at = Some(now);
    if let Ok(dir) = result {
        slot.reply = Some(Arc::new(dir));
    }
}

/// `should_fetch_directory` for the shell: the slot behind its lock, and "a Trade window is open"
/// read off the shell's windows.
pub fn account_directory_due(
    slot: &Mutex<TradeWindowAccountDirectory>,
    active: Option<&str>,
    wins: &[WindowState],
    now: Instant,
) -> bool {
    let trade_open = wins.iter().any(|w| w.open && w.kind == WindowKind::Trade);
    should_fetch_directory(active, &lock(slot), trade_open, now)
}

/// Whether the ACTIVE backend's account list is unavailable: its fetch has ENDED (a node that
/// refuses the verb, one that cannot read its database, a failed or timed-out read) with no list —
/// including while the once-a-minute retry is on the wire. Not before the first fetch has ended,
/// not once a reply has landed, and not after a failed REFRESH, whose last good list stands. The
/// Trade windows say so (the owner's decision of 10-03, item 5); before this the failure was in the
/// log alone.
pub fn account_directory_unavailable(
    slot: &Mutex<TradeWindowAccountDirectory>,
    active: Option<&str>,
) -> bool {
    let s = lock(slot);
    active == Some(s.address.as_str()) && s.reply.is_none() && s.fetched_at.is_some()
}

/// The directory this frame's windows read: the slot's reply when it is the ACTIVE backend's, else
/// none — after a switch the old backend's list is never shown under the new one.
pub fn account_directory_reply(
    slot: &Mutex<TradeWindowAccountDirectory>,
    active: Option<&str>,
) -> Option<Arc<AccountDirectoryWire>> {
    let s = lock(slot);
    if active == Some(s.address.as_str()) { s.reply.clone() } else { None }
}

/// Start ONE `Directory` fetch for `address` OFF the calling thread (C2's `spawn_directory_fetch`):
/// mark the slot pending first (a new backend's slot starts from nothing), run `fetch` on a
/// throwaway thread, land its result with `apply_directory_result`, log a failure, and ask for a
/// repaint. `fetch` is the network call (`vike_tradehub_client::directory` signed with this
/// desktop's device key, bound by the shell). Returns the thread, `None` when it could not be spawned, in
/// which case the fetch has ended as a failure rather than panicking the frame.
pub fn spawn_directory_fetch<F, R>(
    slot: Arc<Mutex<TradeWindowAccountDirectory>>,
    address: String,
    fetch: F,
    repaint: R,
) -> Option<std::thread::JoinHandle<()>>
where
    F: FnOnce(&str) -> Result<AccountDirectoryWire, HubCallError> + Send + 'static,
    R: FnOnce() + Send + 'static,
{
    {
        let mut s = lock(&slot);
        if s.address != address {
            *s = TradeWindowAccountDirectory {
                address: address.clone(),
                ..TradeWindowAccountDirectory::default()
            };
        }
        s.pending = true;
    }
    let (thread_slot, thread_address) = (Arc::clone(&slot), address.clone());
    let spawned = std::thread::Builder::new().name("ui-directory".into()).spawn(move || {
        let result = fetch(&thread_address);
        if let Err(e) = &result {
            tracing::warn!(
                "the node's directory is unavailable ({thread_address}): {e}. Venue names fall back \
                 to their keys and the account list to the accounts the server runs; asked again \
                 in a minute while a Trade window is open"
            );
        }
        apply_directory_result(&mut lock(&thread_slot), &thread_address, result, Instant::now());
        repaint();
    });
    match spawned {
        Ok(handle) => Some(handle),
        Err(e) => {
            tracing::warn!("could not start the directory fetch for {address}: {e}");
            let unsent = HubCallError::NotSent(e);
            apply_directory_result(&mut lock(&slot), &address, Err(unsent), Instant::now());
            None
        }
    }
}

#[path = "shell_tests.rs"]
#[cfg(test)]
mod shell_tests;
