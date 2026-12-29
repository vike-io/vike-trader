//! The Account window's Strategies tab: what the node runs, one row per mount, with the account it
//! trades, the tier that account runs at now and its trading status (the Accounts tab's own words,
//! `crate::accounts::trading_status_words`) or NOT RUNNING with the node's words where it refused the mount's strategy
//! file or the mount waits for its build (`mount_trading`), why a stopped mount is stopped (`stop_chip`), and a Rust
//! strategy file's
//! sandboxed process while it restarts or once it stopped (`sandbox_chip`). It has no type of its own.

use crate::accounts::{
    TIER_UNKNOWN, TRADING_NOT_RUNNING, account_trading, budget_latch_words, tier_mark,
};
use crate::{text_cell, text_w};
use vike_model::TradingState;
use vike_tradehub_client::node_words::BackendNodeWords;
use vike_ui_theme::components::venue_chip::chip_pad;
use vike_ui_theme::components::{ThemeStatus, ThemeTokens, role_px};
use vike_ui_theme::metrics::space;
use vike_ui_theme::time_zone::ThemeDisplayTimeZone;
use vike_ui_theme::type_scale::ThemeTextRole;
use vike_ui_theme::value::account;

/// What an empty Strategies tab says.
const NO_STRATEGIES: &str = "No strategies.";

/// The account a mount trades, as the book an operator types (an account this build cannot name by its
/// word, `kalshi/X`); the bare venue from a node that predates the field (`MountViewWire::route_key`), which
/// names no account and is not read as the default one.
fn mount_book(m: &vike_tradehub_client::wire::MountViewWire) -> String {
    match &m.route_key {
        None => m.venue.as_ref().map(ToString::to_string).unwrap_or_default(),
        Some(key) => vike_tradehub_client::wire::book_of_route_key(key.venue(), &key.word()),
    }
}

/// A mount's Trading chip: the status of the account it trades ([`account_trading`]), folded with the
/// mount's own spent budget (`MountViewWire::latched`, decision 0305's `MountBudgetLatch` at
/// `Reducing`), which shows where the account is `Active` (or unknown) and gives way to a stricter
/// account status; the node publishes no status of a mount's own. A node that predates
/// `MountViewWire::route_key` names no account, and an account this build cannot name
/// (`AccountNamed::Unknown`) has no block here, so only its NOT RUNNING flag and the latch are read there;
/// `None` says nothing. A mount whose strategy FILE the node refused (`MountViewWire::refused`) is NOT RUNNING
/// first, whatever its account says, its hover the node's reason (`MountViewWire::shown_params` under `key`); one that
/// waits for its build (`MountViewWire::building`) is NOT RUNNING too, as a warning (it starts by itself once its build
/// answers), its hover where it stands.
fn mount_trading(
    snapshot: &vike_execution::CoreSnapshot,
    m: &vike_tradehub_client::wire::MountViewWire,
    key: vike_errors::HubKey,
    zone: ThemeDisplayTimeZone,
) -> Option<(&'static str, ThemeStatus, String)> {
    if m.refused {
        return Some((TRADING_NOT_RUNNING, ThemeStatus::Error, m.shown_params(key)));
    }
    if m.building {
        return Some((TRADING_NOT_RUNNING, ThemeStatus::Warning, m.shown_params(key)));
    }
    let account = match &m.route_key {
        Some(vike_model::accounts::account_keys::AccountNamed::Known(key)) => {
            account_trading(snapshot, *key, zone)
        }
        _ => None,
    };
    match account {
        Some((TradingState::Active, _)) if m.latched => Some(budget_latch_words()),
        Some((_, words)) => Some(words),
        None if m.not_running => {
            Some((TRADING_NOT_RUNNING, ThemeStatus::Error, MOUNT_NOT_RUNNING_WHY.to_string()))
        }
        None => m.latched.then(budget_latch_words),
    }
}

/// The Strategies section: what the node runs, one row per mount: its name, the account it trades, what
/// on, the tier that account runs at NOW (`MountViewWire::tier`) and its trading status, whose hover says
/// why and since when in `zone`. ⚠ Never `MountViewWire::live`, which reads `true` for a demo account:
/// from a node that does not say the tier, the chip says `MODE ?`. With no row it says so, as the
/// Orders tab does.
pub(crate) fn strategies_section(
    ui: &mut egui::Ui,
    snapshot: &vike_execution::CoreSnapshot,
    words: &BackendNodeWords,
    zone: ThemeDisplayTimeZone,
) {
    use egui::{Align, Layout, RichText, vec2};

    let t = ThemeTokens::of(ui.ctx());
    let strong = role_px(ui.ctx(), ThemeTextRole::Strong);
    if words.mounts.is_empty() {
        ui.label(RichText::new(NO_STRATEGIES).size(strong).color(t.theme.text_tertiary));
        return;
    }
    let body = role_px(ui.ctx(), ThemeTextRole::Body);
    let caption = role_px(ui.ctx(), ThemeTextRole::Caption);
    let cells = |m: &vike_tradehub_client::wire::MountViewWire| {
        [
            RichText::new(m.strategy.as_str()).size(body).color(t.theme.text),
            RichText::new(mount_book(m)).size(body).color(t.theme.text_secondary),
            RichText::new(format!(
                "{} {}",
                m.symbol.as_ref().map_or("", |s| s.as_str()),
                m.interval.as_ref().map(ToString::to_string).unwrap_or_default()
            ))
            .size(body)
            .color(t.theme.text_secondary),
        ]
    };
    let mut w = [0.0_f32; 3];
    for m in &words.mounts {
        for (at, cell) in w.iter_mut().zip(cells(m)) {
            *at = at.max(text_w(ui, cell));
        }
    }
    // The tier chip's cell is as wide as its widest word, so the Trading chips after it are a column.
    let tier_w =
        text_w(ui, RichText::new(TIER_UNKNOWN).monospace().size(caption)) + 4.0 * chip_pad(&t);
    for m in &words.mounts {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::LG;
            for (at, cell) in w.iter().zip(cells(m)) {
                text_cell(ui, *at, cell);
            }
            ui.allocate_ui_with_layout(
                vec2(tier_w, account::CELL_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(tier_w);
                    tier_mark(ui, vike_tradehub_client::observe_decode::map_tier(m.tier.as_ref()));
                },
            );
            if let Some((word, status, why)) = mount_trading(snapshot, m, words.key, zone) {
                vike_ui_theme::components::chip::badge(ui, word, status).on_hover_text(why);
            }
            if m.latched {
                vike_ui_theme::components::chip::badge(ui, "BUDGET SPENT", ThemeStatus::Warning)
                    .on_hover_text(MOUNT_LATCHED_WHY);
            }
            if let Some((word, why)) = stop_chip(m) {
                vike_ui_theme::components::chip::badge(ui, word, ThemeStatus::Warning)
                    .on_hover_text(why);
            }
            if let Some(sandbox) = &m.sandbox
                && let Some((word, status)) = sandbox_chip(sandbox)
            {
                vike_ui_theme::components::chip::badge(ui, &word, status)
                    .on_hover_text(sandbox.say(words.key));
            }
        });
    }
}

/// A sandboxed mount's chip (`MountViewWire::sandbox`, decision 0281): `SANDBOX RESTARTING (<crashes>)` while its
/// process restarts, `SANDBOX STOPPED` once it stopped for good, none while it runs or in a state this build does not
/// know. Its hover is the node's one wording, why included (`MountSandboxWire::say`).
fn sandbox_chip(
    sandbox: &vike_tradehub_client::wire::MountSandboxWire,
) -> Option<(String, ThemeStatus)> {
    use vike_tradehub_client::wire::MountSandboxState;
    match sandbox.state_of()? {
        MountSandboxState::Running => None,
        MountSandboxState::Restarting => {
            Some((format!("SANDBOX RESTARTING ({})", sandbox.crashes), ThemeStatus::Warning))
        }
        MountSandboxState::Stopped => Some(("SANDBOX STOPPED".to_string(), ThemeStatus::Error)),
    }
}

/// A stopped mount's chip and its hover (`MountViewWire::stopped`, `MountViewWire::stop_cause`): `CLOSING` while the
/// operator's stop-and-close closes it, else `STOPPED`, the hover naming who stopped it; none while it runs.
fn stop_chip(
    m: &vike_tradehub_client::wire::MountViewWire,
) -> Option<(&'static str, &'static str)> {
    use vike_execution::MountStopCause;
    if !m.stopped {
        return None;
    }
    Some(match m.stop_cause_of() {
        Some(MountStopCause::Closing) => ("CLOSING", MOUNT_CLOSING_WHY),
        Some(MountStopCause::Policy) => ("STOPPED", MOUNT_STOPPED_WHY),
        Some(MountStopCause::Operator) => ("STOPPED", MOUNT_STOPPED_BY_OPERATOR_WHY),
        None => ("STOPPED", MOUNT_STOPPED_UNSAID_WHY),
    })
}

/// Why a mount's row says NOT RUNNING from a node that names no account for it: the Accounts table
/// above gives the account's own reason.
const MOUNT_NOT_RUNNING_WHY: &str =
    "The node does not run this strategy's account, so every order of it is refused.";
/// Why a mount's row says BUDGET SPENT (`MountViewWire::latched`).
const MOUNT_LATCHED_WHY: &str = "This strategy breached its budget: its orders were cancelled and new \
                                 ones are discarded until `vike-trader trade strategy reset-budget` clears it.";
/// Why a mount's row says STOPPED for its not-active policy (`MountStopCause::Policy`, decision 0305).
const MOUNT_STOPPED_WHY: &str = "Its account stopped trading and this strategy's not-active policy `stop` \
                                 stopped it: its opening orders were cancelled and it runs again only after \
                                 `vike-trader trade strategy resume`.";
/// Why a mount's row says STOPPED for the operator's stop (`MountStopCause::Operator`).
const MOUNT_STOPPED_BY_OPERATOR_WHY: &str = "The operator stopped this strategy: no strategy call reaches it, \
                                             and it runs again only after `vike-trader trade strategy resume`.";
/// Why a mount's row says STOPPED from a node that states no cause (or one this build does not know).
const MOUNT_STOPPED_UNSAID_WHY: &str = "This strategy is stopped: no strategy call reaches it, and it runs \
                                        again only after `vike-trader trade strategy resume`.";
/// Why a mount's row says CLOSING (`MountStopCause::Closing`).
const MOUNT_CLOSING_WHY: &str = "The operator's stop-and-close is closing this strategy's share: the core offers \
                                 its close again at every sweep and unmounts the strategy once it is flat; \
                                 `vike-trader trade strategy unmount` without `--close` ends the close and keeps \
                                 the rest.";

#[path = "strategies_tests.rs"]
#[cfg(test)]
mod strategies_tests;
