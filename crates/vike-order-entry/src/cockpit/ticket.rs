//! The one-click ticket — the fast market-entry pad for a Polymarket up/down scalp.
//! RUST-NATIVE (no Python twin — the oracle app has no cockpit).
//!
//! A scalper enters at market on a hair-trigger, so the ticket trades a form for two BUY UP / BUY
//! DOWN buttons — the kit's buy and sell buttons in the market colours, the live price on the face
//! — quick-size chips that nudge the stake, and a fee-inclusive payout preview. The safety switch
//! is the kit's switch, labelled Armed. Disarmed, the buy buttons are grey outlines, DISABLED, and
//! say why on hover; armed, they are filled. The mode is unmistakable before a click sends
//! anything.
//!
//! Same seam as the ladder and the chain rail: a stateless-render [`draw_cockpit_ticket`] over
//! caller-owned [`CockpitTicketState`] + borrowed [`CockpitTicketInputs`], emitting neutral
//! [`CockpitTicketAction`]s the app maps to a `vike_execution::Command`. The payout arithmetic
//! (`payout_preview`) is a pure, unit-tested core.

use egui::{Color32, Response, RichText};
use vike_ui_theme::components::ThemeTokens;
use vike_ui_theme::components::button::{ThemeButtonAction, ThemeButtonKind};
use vike_ui_theme::components::toggle;
use vike_ui_theme::maps;
use vike_ui_theme::type_scale::ThemeTextRole;

/// Quick-size chips (dollars) — each adds to the current stake.
const SIZE_CHIPS: [f64; 4] = [1.0, 5.0, 25.0, 100.0];
/// Why a disarmed buy button does nothing: the hover text of the DISABLED button (spec §4.2 — a
/// control with nothing behind it is disabled and says why).
const DISARMED_WHY: &str = "Arm the ticket to buy";
/// The arm switch's label, which is also its accessible name.
const ARMED_LABEL: &str = "Armed";
/// Taker commission on net winnings, in basis points. Polymarket charges none today, but the preview is
/// fee-aware so a future non-zero schedule flows through this ONE site.
const COMMISSION_BPS: f64 = 0.0;

/// Cross-frame view state for one ticket (owned by the app). Holds an f64, so no `PartialEq`.
#[derive(Clone, Debug)]
pub struct CockpitTicketState {
    /// the safety switch: while `false` the buy buttons are disabled and send nothing
    pub armed: bool,
    /// the stake in dollars the buy buttons will send
    pub size: f64,
}

impl Default for CockpitTicketState {
    fn default() -> Self {
        CockpitTicketState { armed: false, size: 1.0 }
    }
}

/// Everything the ticket needs to render one frame. Borrowed / by-value — the app owns the storage.
#[derive(Clone, Copy, Debug)]
pub struct CockpitTicketInputs {
    /// current Up/YES price (0..1) — the BUY UP face + payout math
    pub up_price: Option<f64>,
    /// current Down/NO price (0..1) — the BUY DOWN face + payout math
    pub down_price: Option<f64>,
}

/// A trader intent leaving the ticket. The app mints an order-client-id and maps this to a
/// `vike_execution::Command` (`BuyUp`/`BuyDown` → a market taker for `state.size`).
#[derive(Clone, PartialEq, Debug)]
pub enum CockpitTicketAction {
    /// Buy the Up/YES outcome at market for the current stake.
    BuyUp,
    /// Buy the Down/NO outcome at market for the current stake.
    BuyDown,
    /// The stake changed (a chip or clear) — new dollar size.
    SetSize(f64),
    /// The arm safety switch was toggled.
    ToggleArm,
}

// ---------------------------------------------------------------------------
// Pure logic (unit-tested)
// ---------------------------------------------------------------------------

/// Fee-inclusive payout preview for staking `size` dollars on an outcome priced at `price` (0..1).
///
/// Returns `(total, to_win)`: `total` is the dollars returned on a WIN (stake + net winnings) and
/// `to_win` the net profit — the `size/price` shares each redeem at $1, minus the stake and the
/// commission on winnings. A degenerate price (≤0 or ≥1) or non-positive stake yields `(size, 0.0)`
/// (nothing to win). The commission ([`COMMISSION_BPS`]) applies to the gross winnings only, never the stake.
pub(crate) fn payout_preview(size: f64, price: f64) -> (f64, f64) {
    if !(price > 0.0 && price < 1.0) || size <= 0.0 {
        return (size.max(0.0), 0.0);
    }
    let shares = size / price;
    let gross_win = shares - size; // payout (shares × $1) minus the stake
    let commission = gross_win.max(0.0) * (COMMISSION_BPS / 10_000.0);
    let to_win = gross_win - commission;
    let total = size + to_win;
    (total, to_win)
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// Draw one frame of the ticket and return the actions produced this frame.
///
/// `state` carries the arm switch + stake across frames; `inputs` is the borrowed live prices.
/// The buy buttons emit [`CockpitTicketAction::BuyUp`]/[`CockpitTicketAction::BuyDown`] ONLY while
/// armed; the chips/clear emit [`CockpitTicketAction::SetSize`]; the Armed switch emits
/// [`CockpitTicketAction::ToggleArm`].
pub fn draw_cockpit_ticket(
    ui: &mut egui::Ui,
    state: &mut CockpitTicketState,
    inputs: &CockpitTicketInputs,
) -> Vec<CockpitTicketAction> {
    let t = ThemeTokens::of(ui.ctx());
    let mut actions: Vec<CockpitTicketAction> = Vec::new();

    // --- size row: current stake + quick chips + clear, spaced by the density's gap ---
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("size ${:.0}", state.size))
                .font(t.mono(ThemeTextRole::Strong))
                .color(t.theme.text),
        );
        for chip in SIZE_CHIPS {
            let txt = RichText::new(format!("+${chip:.0}")).font(t.mono(ThemeTextRole::Body));
            if ui.add(ThemeButtonAction::secondary(txt)).clicked() {
                let ns = (state.size + chip).max(0.0);
                state.size = ns;
                actions.push(CockpitTicketAction::SetSize(ns));
            }
        }
        if ui
            .add(ThemeButtonAction::secondary(RichText::new("C").font(t.mono(ThemeTextRole::Body))))
            .on_hover_text("Clear stake")
            .clicked()
        {
            state.size = 0.0;
            actions.push(CockpitTicketAction::SetSize(0.0));
        }
    });

    // --- the Armed switch: the safety-vs-speed switch ---
    ui.horizontal(|ui| {
        let r = toggle::switch(ui, &mut state.armed, ARMED_LABEL)
            .on_hover_text("Arm the one-click buy buttons");
        // The kit's switch flips `state.armed` itself; the ticket reports that it did.
        if r.changed() {
            actions.push(CockpitTicketAction::ToggleArm);
        }
    });

    // --- buy buttons (the market colours, price on the face; they fire only when armed). A
    // disarmed button is disabled, so it cannot report a click; `&& state.armed` stays as the
    // second guard. ---
    ui.horizontal(|ui| {
        if buy_button(ui, &t, "BUY UP", inputs.up_price, ThemeButtonKind::Buy, state.armed)
            .clicked()
            && state.armed
        {
            actions.push(CockpitTicketAction::BuyUp);
        }
        if buy_button(ui, &t, "BUY DOWN", inputs.down_price, ThemeButtonKind::Sell, state.armed)
            .clicked()
            && state.armed
        {
            actions.push(CockpitTicketAction::BuyDown);
        }
    });

    // --- fee-inclusive payout preview ("To win" / "Total") per available side ---
    if let Some(p) = inputs.up_price {
        preview_line(ui, &t, "Up", state.size, p, maps::side::OUTCOME_UP.text.resolve(&t));
    }
    if let Some(p) = inputs.down_price {
        preview_line(ui, &t, "Dn", state.size, p, maps::side::OUTCOME_DOWN.text.resolve(&t));
    }

    actions
}

/// One BUY button, with `label price` on its face. Armed, it is the kit's buy or sell button (the
/// market colour, filled). Disarmed, it is an outline, DISABLED, and says why on hover — the
/// trading mode reads from the button before anything is clicked.
fn buy_button(
    ui: &mut egui::Ui,
    t: &ThemeTokens,
    label: &str,
    price: Option<f64>,
    kind: ThemeButtonKind,
    armed: bool,
) -> Response {
    let face = match price {
        Some(p) => format!("{label}  {p:.2}"),
        None => format!("{label}  —"),
    };
    let face = RichText::new(face).font(t.mono(ThemeTextRole::Strong));
    if armed {
        ui.add(ThemeButtonAction::new(kind, face))
    } else {
        ui.add(ThemeButtonAction::secondary(face).disabled_because(DISARMED_WHY))
    }
}

/// One payout-preview line, in `col` (a market TEXT colour), derived from the price via
/// `payout_preview`.
fn preview_line(
    ui: &mut egui::Ui,
    t: &ThemeTokens,
    lbl: &str,
    size: f64,
    price: f64,
    col: Color32,
) {
    let (total, to_win) = payout_preview(size, price);
    ui.label(
        RichText::new(format!("{lbl}  to win ${to_win:.2} · total ${total:.2}"))
            .font(t.mono(ThemeTextRole::Body))
            .color(col),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payout_preview_no_commission_clean_numbers() {
        // $10 at 0.50 → 20 shares, payout $20, net win $10, total $20
        let (total, to_win) = payout_preview(10.0, 0.50);
        assert!((to_win - 10.0).abs() < 1e-9, "to_win {to_win}");
        assert!((total - 20.0).abs() < 1e-9, "total {total}");
        // total is always stake + net win
        assert!((total - (10.0 + to_win)).abs() < 1e-12);
    }

    #[test]
    fn payout_preview_cheap_outcome_pays_more() {
        // $10 at 0.20 → 50 shares, payout $50, net win $40
        let (total, to_win) = payout_preview(10.0, 0.20);
        assert!((to_win - 40.0).abs() < 1e-9, "to_win {to_win}");
        assert!((total - 50.0).abs() < 1e-9, "total {total}");
    }

    #[test]
    fn payout_preview_degenerate_inputs_win_nothing() {
        for bad in [0.0, 1.0, -0.1, 1.5] {
            let (total, to_win) = payout_preview(10.0, bad);
            assert!((total - 10.0).abs() < 1e-12, "price {bad}");
            assert!(to_win.abs() < 1e-12, "price {bad}");
        }
        // non-positive stake
        let (total, to_win) = payout_preview(0.0, 0.5);
        assert!(total.abs() < 1e-12 && to_win.abs() < 1e-12);
        let (total, to_win) = payout_preview(-5.0, 0.5);
        assert!(total.abs() < 1e-12 && to_win.abs() < 1e-12);
    }

    #[test]
    fn state_defaults_disarmed_with_unit_stake() {
        let s = CockpitTicketState::default();
        assert!(!s.armed);
        assert!((s.size - 1.0).abs() < 1e-12);
    }
}
