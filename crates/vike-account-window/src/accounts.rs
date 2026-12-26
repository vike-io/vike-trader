//! The Account window's Accounts tab: one row per ACCOUNT (venue, label, tier chip, balance mode,
//! the four numbers, the unpriced badge, its trading status and how its way to the venue stands),
//! the rows of the accounts the node lists but runs no engine for, and the conversion rates below
//! the table. The tier chip (`tier_mark`) and the trading-status words ([`trading_status_words`],
//! decision 0305: built from the TYPES, never parsed from a sentence) are read by the other tabs and
//! the Trade window too.

use crate::equity;
use crate::{number_cell, text_cell, text_w};
use vike_model::accounts::account_keys::{AccountNamed, AccountRef};
use vike_model::{
    AccountTier, NotRunningBlock, NotRunningReason, TradingState, TradingStatus,
    TradingStatusCause, TradingStatusLift,
};
use vike_tradehub_client::node_words::{BackendNodeWords, BackendNodeWordsAccountLink};
use vike_ui_theme::components::table::{ThemeTableColumn, column_widths};
use vike_ui_theme::components::venue_chip::chip_pad;
use vike_ui_theme::components::{ON_FILL, ThemeStatus, ThemeTokens, role_px};
use vike_ui_theme::icons;
use vike_ui_theme::metrics::{space, stroke};
use vike_ui_theme::side::ThemeSidePair;
use vike_ui_theme::time_zone::ThemeDisplayTimeZone;
use vike_ui_theme::type_scale::ThemeTextRole;
use vike_ui_theme::value::account;

/// The Accounts row's unpriced-badge hover text: the comma-joined symbols of the positions of the
/// engine `route_key` (`AccountWindowAccountsRow::route_key`) that carry no `mark_source`. Derived here because
/// `AccountWindowAccountsRow` carries only the COUNT (the T4 model is display-thin). Falls back to a generic label
/// when no block has the key or every position is priced.
///
/// ⚠ The key, never the venue name: a demo and a LIVE bybit are two blocks named `bybit`, and a lookup
/// by name gave the second row the first account's positions.
pub(crate) fn unpriced_tooltip(
    snapshot: &vike_execution::CoreSnapshot,
    route_key: AccountRef,
) -> String {
    snapshot
        .portfolio
        .venues
        .iter()
        .find(|v| v.route_key == route_key)
        .map(|vb| {
            vb.positions
                .iter()
                .filter(|p| p.mark_source.is_none())
                .map(|p| p.symbol.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unpriced positions".to_string())
}

/// The word an account's chip says when the node did not say its tier, and what hovering it says:
/// the Trade window's own (`crates/vike-order-entry/src/trade_window/instrument_bar.rs`'s `MODE_UNKNOWN`), so the one
/// account reads the same in both windows. Never PAPER: an unknown tier may be real money.
pub(crate) const TIER_UNKNOWN: &str = "MODE ?";
const TIER_UNKNOWN_WHY: &str = "The backend does not say whether this account is paper, demo or \
                                live. This window treats the account as live.";

/// An account's tier as the theme's own chip (LIVE filled in the accent, DEMO outlined in the info
/// blue, PAPER in the border grey), or [`TIER_UNKNOWN`] in the muted outline.
pub(crate) fn tier_mark(ui: &mut egui::Ui, tier: Option<AccountTier>) {
    match tier {
        Some(tier) => {
            vike_ui_theme::components::chip::tier(ui, tier);
        }
        None => {
            vike_ui_theme::components::chip::badge(ui, TIER_UNKNOWN, ThemeStatus::Muted)
                .on_hover_text(TIER_UNKNOWN_WHY);
        }
    }
}

/// The Trading chip's word for an `Active` status (ok).
pub(crate) const TRADING_ACTIVE: &str = "ACTIVE";
/// The Trading chip's word for a `Reducing` status (warning): the server takes only orders that
/// reduce the position.
pub(crate) const TRADING_REDUCING: &str = "REDUCING";
/// The Trading chip's word for a `Halted` status (error), held orders included.
pub(crate) const TRADING_HALTED: &str = "HALTED";
/// The Trading chip's word for an account the server does not run or stopped (error): a CAUSE of
/// `Halted` (`AccountNotRunning`, `AccountStopped`), never a step of its own (decision 0305).
pub(crate) const TRADING_NOT_RUNNING: &str = "NOT RUNNING";
/// What an `Active` status the node SAID says on hover.
const TRADING_ACTIVE_WHY: &str = "Active: the server takes this account's orders.";
/// What `Active` says from a node that publishes no status: the engine's own state alone, which
/// cannot say whether the HALT file, a link or a held order stops the account.
const TRADING_ACTIVE_ALONE_WHY: &str = "Active: the engine's own state; this server does not say \
                                        whether anything else holds its orders.";
/// What a state that is not `Active` says when the frame carries no cause: a node older than the
/// typed status. Never a guessed cause.
const TRADING_NOT_SAID: &str = "this server does not say why.";
/// The head of a not-running account's sentence.
const TRADING_NOT_RUNNING_HEAD: &str = "Not running on the server";

/// The chip's word and colour of a state and its cause, and the sentence's head: the state's word,
/// `Orders held` for held orders (never "not running": that account runs), and NOT RUNNING for
/// `AccountNotRunning` and `AccountStopped`.
fn chip_and_head(
    state: TradingState,
    cause: Option<TradingStatusCause>,
) -> (&'static str, ThemeStatus, &'static str) {
    use TradingStatusCause as C;
    let (chip, colour, head) = match state {
        TradingState::Active => (TRADING_ACTIVE, ThemeStatus::Ok, "Active"),
        TradingState::Reducing => (TRADING_REDUCING, ThemeStatus::Warning, "Reducing"),
        TradingState::Halted => (TRADING_HALTED, ThemeStatus::Error, "Halted"),
    };
    match cause {
        Some(C::AccountNotRunning(_) | C::AccountStopped) => {
            (TRADING_NOT_RUNNING, ThemeStatus::Error, TRADING_NOT_RUNNING_HEAD)
        }
        Some(C::OrdersHeld) => (chip, colour, "Orders held"),
        _ => (chip, colour, head),
    }
}

/// A state and its cause in words: the chip, and "{head}: {cause's words}[ since {when}]. {what lifts
/// it}" (`since`: epoch-ms and the zone to say it in, `vike_ui_theme::time_zone::to_naive`). No cause
/// on a state that is not `Active` breaks the type's rule: the state alone, never a guess.
fn status_words(
    state: TradingState,
    cause: Option<TradingStatusCause>,
    since: Option<(i64, ThemeDisplayTimeZone)>,
) -> (&'static str, ThemeStatus, String) {
    let (chip, colour, head) = chip_and_head(state, cause);
    let why = match cause {
        None if state == TradingState::Active => TRADING_ACTIVE_WHY.to_string(),
        None => format!("{head}: {TRADING_NOT_SAID}"),
        Some(cause) => {
            let since = since
                .and_then(|(ms, zone)| vike_ui_theme::time_zone::to_naive(ms, zone))
                .map_or_else(String::new, |at| format!(" since {}", at.format("%Y-%m-%d %H:%M")));
            format!("{head}: {}{since}. {}", cause_words(cause), cause_lift_words(cause))
        }
    };
    (chip, colour, why)
}

/// **The one place a trading status the node SAID becomes words** (decision 0305, step G): the chip's
/// word and colour (`ACTIVE` ok, `REDUCING` warning, `HALTED` error, `NOT RUNNING` error) and the
/// sentence on hover, from the TYPES alone: the head (`chip_and_head`), the cause's words, since when
/// in `zone`, and what lifts it ([`TradingStatusCause::lifts`]): "Halted: venue link down since
/// 2026-11-25 10:03. It lifts by itself."
///
/// The Accounts and Strategies tabs and the Trade window read it ([`block_words`], [`not_running_words`]
/// for an account the node does not run), so an account reads the same in every window.
#[must_use]
pub fn trading_status_words(
    status: &TradingStatus,
    zone: ThemeDisplayTimeZone,
) -> (&'static str, ThemeStatus, String) {
    // A status with no start time says none, never 1970.
    let since = (status.since_ms() > 0).then_some((status.since_ms(), zone));
    status_words(status.state(), status.cause(), since)
}

/// The words of an engine's block: the node's folded status ([`trading_status_words`] of
/// `VenueBlock::trading_status`), or, from a node that publishes none, its engine's state alone
/// (`VenueBlock::trading_state`): `ACTIVE` that does not claim the server takes the orders, or the
/// state and "this server does not say why", never a guessed cause.
#[must_use]
pub fn block_words(
    b: &vike_execution::VenueBlock,
    zone: ThemeDisplayTimeZone,
) -> (&'static str, ThemeStatus, String) {
    match &b.trading_status {
        Some(status) => trading_status_words(status, zone),
        None => {
            let (chip, colour, head) = chip_and_head(b.trading_state, None);
            let why = match b.trading_state {
                TradingState::Active => TRADING_ACTIVE_ALONE_WHY.to_string(),
                TradingState::Reducing | TradingState::Halted => {
                    format!("{head}: {TRADING_NOT_SAID}")
                }
            };
            (chip, colour, why)
        }
    }
}

/// A cause in the words a person reads after its state's word. ⚠ EXHAUSTIVE on purpose, no `_` arm
/// (a reason not running included): a new cause does not compile until it is worded. A not-running
/// account in a status says its block's badge (`ArmingBlock::as_str`); the node's own reason, which
/// carries the detail, is [`not_running_words`]'.
fn cause_words(cause: TradingStatusCause) -> &'static str {
    use TradingStatusCause as C;
    match cause {
        C::AccountNotRunning(reason) => match reason {
            NotRunningReason::Arming(block) => block.block().as_str(),
            NotRunningReason::RestartRequired => "only a restart of the server starts it",
            NotRunningReason::Restarting => "the server is starting it again",
            NotRunningReason::LaneTwinGone => "its lane twin no longer runs",
            NotRunningReason::RestoredWithoutAccount => {
                "holdings restored under a key no account runs"
            }
            NotRunningReason::Unknown => "a reason this build cannot name",
        },
        C::Operator => "the operator's word for the whole server",
        C::OperatorAccount => "the operator's word for this account",
        C::AccountHold => "closing-only hold on this account",
        C::Restored => "state restored from the journal",
        C::SilenceDeadman => "silence dead-man tripped",
        C::LinkDeadman => "link dead-man tripped for this venue",
        C::Fault => "server fault, safe state",
        C::JournalFence => "command journal unwritable",
        C::DrawdownLatch => "drawdown latch tripped",
        C::HaltFile => "HALT file present",
        C::GatewayLinkDown => "trade link to the gatewayhub down",
        C::VenueLinkDown => "venue link down",
        C::OrdersHeld => "its order path is not proven at this tier, so it sends no order",
        C::AccountStopped => "stopped, its account row is not active",
        C::MountBudgetLatch => "the strategy's loss budget is spent",
        C::AwaitingFirstBalance => "awaiting the first balance",
        C::AwaitingReconcile => "awaiting reconcile",
        C::Unknown => "a cause this build cannot name (a newer server said it)",
    }
}

/// What lifts `cause`, as a sentence: its type's ([`lift_words`]), but for the journal fence, whose type reads the
/// worst case (a failure's restart) while a STALL's halt lifts by itself (decision 0279's amendment of 2026-11-25).
fn cause_lift_words(cause: TradingStatusCause) -> &'static str {
    match cause {
        TradingStatusCause::JournalFence => {
            "It lifts by itself once the journal writer has caught up for 60 s (a write failure, or a 4th stall \
             in an hour, needs a restart)."
        }
        cause => lift_words(cause.lifts()),
    }
}

/// What lifts a cause, as a sentence. A fact about the build or its configuration (held orders, a
/// feature the gatewayhub lacks) is the operator's to lift (`TradingStatusLift::ByOperator`): restarting
/// the same binary lifts nothing, so the operator's sentence names a different build too.
fn lift_words(lift: TradingStatusLift) -> &'static str {
    match lift {
        TradingStatusLift::ByItself => "It lifts by itself.",
        TradingStatusLift::ByOperator => {
            "Only the operator lifts it: a command, a setting, or a different build or configuration."
        }
        TradingStatusLift::ByRestart => "Only a restart lifts it.",
    }
}

/// The words of an account the node says it does not run (`CoreSnapshot::not_running`, decision
/// 0156): the NOT RUNNING chip, the node's own reason as the cause's words, and what lifts the TYPED
/// block ([`NotRunningBlock::lifts`]). The reason is the block's badge with the
/// detail the node stamps on it ("venue unreachable: IBKR gateway not logged in yet", owner ruling
/// 2026-11-16), or a newer node's own badge for a block this build reads as `AdapterFailed`: it is
/// SHOWN, never decided on (decision 0301 is about decisions), so it is never cut down to
/// `ArmingBlock::as_str`. No block, or one under which an account runs (never that cause), says no lift.
#[must_use]
pub fn not_running_words(
    n: &vike_execution::ArmingNotRunningView,
) -> (&'static str, ThemeStatus, String) {
    let lift = n
        .block
        .and_then(|block| NotRunningBlock::try_from(block).ok())
        .map(|block| lift_words(block.lifts()));
    let why = match lift {
        Some(lift) => format!("{TRADING_NOT_RUNNING_HEAD}: {}. {lift}", n.reason),
        None => format!("{TRADING_NOT_RUNNING_HEAD}: {}.", n.reason),
    };
    (TRADING_NOT_RUNNING, ThemeStatus::Error, why)
}

/// One account's Trading cell and the state it stands at, by route key alone
/// (`CoreSnapshotWire::stopped_row`'s rule: a tier change lists the account under its NEW tier beside the
/// block's OLD one): the node's list of the accounts it does not run first, because a stopped engine
/// keeps its block (`Halted`, [`not_running_words`]), then the engine's block (`VenueBlock::folded_state`,
/// [`block_words`]). `None` for an account the snapshot neither runs nor lists.
pub(crate) fn account_trading(
    snapshot: &vike_execution::CoreSnapshot,
    route_key: AccountRef,
    zone: ThemeDisplayTimeZone,
) -> Option<(TradingState, (&'static str, ThemeStatus, String))> {
    if let Some(n) = snapshot.not_running.iter().find(|n| n.account_key() == Some(route_key)) {
        return Some((TradingState::Halted, not_running_words(n)));
    }
    let b = snapshot.portfolio.venues.iter().find(|b| b.route_key == route_key)?;
    Some((b.folded_state(), block_words(b, zone)))
}

/// A mount whose loss budget latched it (`MountViewWire::latched`): its own `Reducing`
/// ([`TradingStatusCause::MountBudgetLatch`]), with no start time (the node publishes none for it).
pub(crate) fn budget_latch_words() -> (&'static str, ThemeStatus, String) {
    status_words(TradingState::Reducing, Some(TradingStatusCause::MountBudgetLatch), None)
}

const LINK_UP: &str = "UP";
const LINK_UP_WHY: &str =
    "Its bridge said, on the node's last asks, that its path to the venue is up.";
const LINK_UNKNOWN: &str = "?";
const LINK_UNKNOWN_WHY: &str = "Nothing says whether this account's path to the venue is up: the \
                                bridge gave no fresh answer, or this venue's bridge reports no path. \
                                It is not reported down.";
const LINK_NONE: &str = "-";
const LINK_NONE_WHY: &str = "A paper account runs in the simulator: it has no path to a venue.";

/// One account's Link cell: the badge's word and status, and the sentence on hover, from the
/// transport's words alone ([`BackendNodeWords::link_of`]); whether the account runs is its Trading
/// cell's ([`account_trading`]). A paper account has no path to a venue, so it reads `-` and never `UP`
/// or `?`; it is still asked, because it can be LOST (its prices come from the venue: `NO PRICES`) and
/// the status bar counts it. The key is the frame's own (a block's, or a NOT RUNNING row's
/// `AccountNamed`), compared typed with the frame's link rows.
fn link_cell<'a>(
    words: &'a BackendNodeWords,
    route_key: &AccountNamed,
    tier: Option<AccountTier>,
) -> (&'a str, ThemeStatus, String) {
    match words.link_of(route_key) {
        BackendNodeWordsAccountLink::Lost(lost) => {
            (lost.word, ThemeStatus::Error, lost.why.clone())
        }
        _ if tier == Some(AccountTier::Paper) => {
            (LINK_NONE, ThemeStatus::Muted, LINK_NONE_WHY.to_string())
        }
        BackendNodeWordsAccountLink::Up => (LINK_UP, ThemeStatus::Ok, LINK_UP_WHY.to_string()),
        BackendNodeWordsAccountLink::NotKnown => {
            (LINK_UNKNOWN, ThemeStatus::Muted, LINK_UNKNOWN_WHY.to_string())
        }
    }
}

/// The accounts the node says it does not run and publishes no engine for: nothing else in the table
/// would name them, and an account it lists but no row shows reads as one that does not exist.
pub(crate) fn engineless(
    snapshot: &vike_execution::CoreSnapshot,
) -> impl Iterator<Item = &vike_execution::ArmingNotRunningView> {
    snapshot.not_running.iter().filter(move |n| {
        let key = n.account_key();
        !snapshot.portfolio.venues.iter().any(|b| Some(b.route_key) == key)
    })
}

/// The venue cell of an engineless row: the venue, or `unknown venue kalshi` for a venue this build's roster
/// does not have (a newer node's; owner ruling 2026-11-12), so the row is shown and not mistaken for one this
/// desktop can trade.
fn engineless_venue(n: &vike_execution::ArmingNotRunningView) -> String {
    let venue = n.account.venue();
    if vike_model::Venue::from_word(venue).is_some_and(vike_model::Venue::has_bridge) {
        venue.to_string()
    } else {
        format!("unknown venue {venue}")
    }
}

/// A row's unpriced badge: the warning icon and the count of positions with no price.
fn unpriced_badge(ui: &egui::Ui, n: u32) -> egui::text::LayoutJob {
    icons::WARNING.before(
        ui.style(),
        egui::RichText::new(n.to_string())
            .size(role_px(ui.ctx(), ThemeTextRole::Body))
            .color(ON_FILL)
            .background_color(ThemeStatus::Warning.color()),
    )
}

/// The four numbers of an Accounts row, in column order, each with the colour it is drawn in.
fn account_numbers(
    row: &equity::AccountWindowAccountsRow,
    t: &ThemeTokens,
) -> [(String, egui::Color32); 4] {
    [
        (format!("{:.2}", row.equity), t.theme.text),
        (format!("{:+.4}", row.unrealized), ThemeSidePair::GainLoss.text(row.unrealized >= 0.0, t)),
        (format!("{:.4}", row.commissions), t.theme.text_secondary),
        (format!("{:+.4}", row.funding), ThemeSidePair::GainLoss.text(row.funding >= 0.0, t)),
    ]
}

/// The Accounts table's column headers, left to right: the three words that say WHICH account a row is
/// (venue, its label, its tier chip), the balance-mode tag (no header), the four numbers, the
/// slot of the unpriced badge (no header), the account's trading status, and how the account's way to
/// its venue stands.
const ACCOUNT_HEADS: [&str; 11] = [
    "Venue",
    "Account",
    "Tier",
    "",
    "Equity",
    "uPnL",
    "Commission",
    "Funding",
    "",
    "Trading",
    "Link",
];

/// The Accounts section: an aligned per-account table (Venue · Account · Tier · mode · Equity · uPnL ·
/// Commission · Funding · Trading · Link) with right-aligned tabular numbers, the per-venue unpriced badge
/// (+ hover), the trading chip whose hover says why and since when in `zone` ([`account_trading`]),
/// and a per-asset balances line from `balances_by_asset`.
///
/// ⚠ A row is one ACCOUNT, not one venue: a node that runs a demo and a LIVE bybit lists two rows
/// named `bybit`, and the label and the tier chip are what tell them apart.
///
/// The columns are sized from what they hold ([`text_w`]) and never under their token width; the
/// window's spare width, up to the cap `account_window_body` sets, is shared by weight
/// (`vike_ui_theme::components::table::column_widths`). A table whose columns need more than the
/// window has is wider than it, never cut.
pub(crate) fn accounts_section(
    ui: &mut egui::Ui,
    snapshot: &vike_execution::CoreSnapshot,
    model: &equity::AccountWindowEquityModel,
    words: &BackendNodeWords,
    zone: ThemeDisplayTimeZone,
) {
    use egui::{Align, Label, Layout, RichText, vec2};

    let t = ThemeTokens::of(ui.ctx());
    let (strong, caption) =
        (role_px(ui.ctx(), ThemeTextRole::Strong), role_px(ui.ctx(), ThemeTextRole::Caption));
    let head_text = |h: &str| RichText::new(h).size(caption).color(t.theme.text_tertiary);
    // Each column's least width: its token width, or the widest thing it holds, the header too.
    let mut least = [
        account::WIDTH_VENUE,
        0.0,
        0.0,
        account::WIDTH_MODE,
        account::WIDTH_NUMBER,
        account::WIDTH_NUMBER,
        account::WIDTH_NUMBER,
        account::WIDTH_NUMBER,
        0.0,
        0.0,
        0.0,
    ];
    for (l, h) in least.iter_mut().zip(ACCOUNT_HEADS) {
        *l = l.max(text_w(ui, head_text(h)));
    }
    // The chip is drawn by the theme: its widest word in the chip's mono caption face, and its
    // padding on each side, with room to spare, so it never reaches the next column.
    least[2] = least[2].max(
        text_w(ui, RichText::new(TIER_UNKNOWN).monospace().size(caption)) + 4.0 * chip_pad(&t),
    );
    // The Trading and Link badges are drawn by the theme too, in the face measured here: exactly their
    // word and one pad each side (the chip's `pill`), so a 640-point window still holds the table.
    let badge_w = |ui: &egui::Ui, word: &str| {
        text_w(ui, RichText::new(word).monospace().size(caption)) + 2.0 * chip_pad(&t)
    };
    for n in engineless(snapshot) {
        least[0] = least[0].max(text_w(ui, RichText::new(engineless_venue(n)).size(strong)));
        least[9] = least[9].max(badge_w(ui, not_running_words(n).0));
        least[10] = least[10].max(badge_w(ui, link_cell(words, &n.account, n.tier).0));
    }
    let trading: Vec<_> = model
        .rows
        .iter()
        .map(|row| account_trading(snapshot, row.route_key, zone).map(|(_, cell)| cell))
        .collect();
    for (row, cell) in model.rows.iter().zip(&trading) {
        least[9] = least[9].max(cell.as_ref().map_or(0.0, |(word, ..)| badge_w(ui, word)));
        let (word, _, _) = link_cell(words, &row.route_key.into(), row.tier);
        least[10] = least[10].max(badge_w(ui, word));
        least[0] = least[0].max(text_w(ui, RichText::new(&row.venue).size(strong)));
        least[1] = least[1].max(text_w(ui, RichText::new(&row.account).size(strong)));
        least[3] = least[3].max(text_w(ui, RichText::new(&row.mode).size(caption)));
        for (l, (txt, _)) in least[4..8].iter_mut().zip(account_numbers(row, &t)) {
            *l = l.max(text_w(ui, RichText::new(txt).monospace().size(strong)));
        }
    }
    if let Some(n) = model.rows.iter().map(|r| r.missing_prices).filter(|n| *n > 0).max() {
        least[8] = ui.painter().layout_job(unpriced_badge(ui, n)).size().x.ceil() + 1.0;
    }
    // The words take the spare width first; a number keeps its column right-aligned within its share.
    let weights = [2.0, 2.0, 1.0, 0.0, 2.0, 2.0, 2.0, 2.0, 0.0, 0.0, 0.0];
    // A window too narrow for every column drops the LAST, Link: its words join the Trading chip's
    // hover, and the chip still says at a glance whether the account trades (a lost path is the node's
    // folded `VenueLinkDown`).
    let all_w = least.iter().sum::<f32>() + space::MD * (ACCOUNT_HEADS.len() - 1) as f32;
    let link_shown = all_w <= ui.available_width();
    let columns: Vec<ThemeTableColumn<'_>> = ACCOUNT_HEADS
        .into_iter()
        .zip(least)
        .zip(weights)
        .enumerate()
        .map(|(i, ((title, min_w), weight))| ThemeTableColumn {
            title,
            weight,
            min_w,
            numeric: (4..8).contains(&i),
        })
        .take(if link_shown { ACCOUNT_HEADS.len() } else { ACCOUNT_HEADS.len() - 1 })
        .collect();
    let gaps = space::MD * (columns.len() - 1) as f32;
    let widths = column_widths(ui.available_width() - gaps, &columns);

    // header row
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::MD;
        for (c, w) in columns.iter().zip(&widths) {
            if c.numeric {
                ui.allocate_ui_with_layout(
                    vec2(*w, account::HEADER_CELL_HEIGHT),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.set_min_width(*w);
                        ui.add(Label::new(head_text(c.title)).truncate());
                    },
                );
            } else {
                text_cell(ui, *w, head_text(c.title));
            }
        }
    });
    ui.painter().hline(
        ui.min_rect().x_range(),
        ui.cursor().top(),
        egui::Stroke::new(stroke::HAIRLINE, t.theme.border),
    );
    ui.add_space(space::XS);

    if model.rows.is_empty() && engineless(snapshot).next().is_none() {
        ui.label(RichText::new("no venues").color(t.theme.text_secondary));
    }
    // A badge cell of a row: the Trading and the Link columns, the last two.
    let badge = |ui: &mut egui::Ui, w: f32, (word, status, why): (&str, ThemeStatus, String)| {
        ui.allocate_ui_with_layout(
            vec2(w, account::CELL_HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_width(w);
                vike_ui_theme::components::chip::badge(ui, word, status).on_hover_text(why);
            },
        );
    };
    // A row's Trading and Link cells; with the Link column dropped, its words ride the Trading hover.
    let status_cells = |ui: &mut egui::Ui,
                        trading: (&'static str, ThemeStatus, String),
                        link: (&str, ThemeStatus, String)| {
        if link_shown {
            badge(ui, widths[9], trading);
            badge(ui, widths[10], link);
        } else {
            let (word, status, why) = trading;
            badge(ui, widths[9], (word, status, format!("{why}\nLink {}: {}", link.0, link.2)));
        }
    };
    for (row, cell) in model.rows.iter().zip(trading) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::MD;
            text_cell(
                ui,
                widths[0],
                RichText::new(&row.venue).size(strong).color(t.theme.text).strong(),
            );
            text_cell(
                ui,
                widths[1],
                RichText::new(&row.account).size(strong).color(t.theme.text_secondary),
            );
            ui.allocate_ui_with_layout(
                vec2(widths[2], account::CELL_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    // A cell takes the room its CONTENT used unless told a width: a chip is narrower
                    // than the column, and every cell after it would slide left with it.
                    ui.set_min_width(widths[2]);
                    tier_mark(ui, row.tier);
                },
            );
            text_cell(
                ui,
                widths[3],
                RichText::new(&row.mode).size(caption).color(t.theme.text_tertiary),
            );
            for ((txt, col), w) in account_numbers(row, &t).into_iter().zip(&widths[4..8]) {
                number_cell(ui, *w, txt, col);
            }
            // Allocated with or without a badge, so the Link column after it stays in register.
            ui.allocate_ui_with_layout(
                vec2(widths[8], account::CELL_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(widths[8]);
                    if row.missing_prices > 0 {
                        ui.label(unpriced_badge(ui, row.missing_prices))
                            .on_hover_text(unpriced_tooltip(snapshot, row.route_key));
                    }
                },
            );
            let link = link_cell(words, &row.route_key.into(), row.tier);
            // A row is a block, so its account has a status; blank only if that ever breaks.
            match cell {
                Some(cell) => status_cells(ui, cell, link),
                None => {
                    text_cell(ui, widths[9], RichText::new(""));
                    if link_shown {
                        badge(ui, widths[10], link);
                    }
                }
            }
        });
    }
    for n in engineless(snapshot) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::MD;
            let venue = engineless_venue(n);
            text_cell(
                ui,
                widths[0],
                RichText::new(venue).size(strong).color(t.theme.text_tertiary),
            );
            let account = n
                .account
                .label_text()
                .unwrap_or(vike_model::accounts::account_keys::UNLABELLED_ACCOUNT_NAME);
            text_cell(
                ui,
                widths[1],
                RichText::new(account).size(strong).color(t.theme.text_tertiary),
            );
            ui.allocate_ui_with_layout(
                vec2(widths[2], account::CELL_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(widths[2]);
                    tier_mark(ui, n.tier);
                },
            );
            // No engine, so no number: blank cells, in register with the rows above.
            for w in &widths[3..9] {
                text_cell(ui, *w, RichText::new(""));
            }
            status_cells(ui, not_running_words(n), link_cell(words, &n.account, n.tier));
        });
    }

    if !snapshot.portfolio.balances_by_asset.is_empty() {
        ui.add_space(space::MD);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = space::XL;
            for (asset, quantity) in &snapshot.portfolio.balances_by_asset {
                ui.label(
                    RichText::new(format!("{asset} {quantity:.4}"))
                        .size(role_px(ui.ctx(), ThemeTextRole::Body))
                        .color(t.theme.text_secondary)
                        .monospace(),
                );
            }
        });
    }
}

/// The conversion rates behind the Accounts table's figures (decision 0183), one line per rate in the model's
/// wording; a STALE one is drawn in the warning colour, since the account is valuing money at the last rate it
/// has. Draws nothing for a node with no account that holds a symbol quoted in another currency, so such a
/// window is what it was.
pub(crate) fn rates_section(ui: &mut egui::Ui, model: &equity::AccountWindowEquityModel) {
    use egui::RichText;

    if model.rates.is_empty() {
        return;
    }
    let t = ThemeTokens::of(ui.ctx());
    ui.add_space(space::LG);
    ui.label(
        RichText::new("Conversion rates")
            .size(role_px(ui.ctx(), ThemeTextRole::Strong))
            .color(t.theme.text)
            .strong(),
    );
    ui.add_space(space::SM);
    for line in &model.rates {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = space::LG;
            ui.label(
                RichText::new(line.account.word())
                    .size(role_px(ui.ctx(), ThemeTextRole::Body))
                    .color(t.theme.text_secondary),
            );
            let colour = if line.stale { ThemeStatus::Warning.color() } else { t.theme.text };
            ui.label(
                RichText::new(&line.phrase)
                    .size(role_px(ui.ctx(), ThemeTextRole::Body))
                    .color(colour)
                    .monospace(),
            );
        });
    }
}

#[path = "accounts_tests.rs"]
#[cfg(test)]
mod accounts_tests;
