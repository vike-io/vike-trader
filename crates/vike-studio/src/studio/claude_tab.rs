//! `StudioState`'s Claude pane: the transcript, what Claude PROPOSES (a change to the editor, a run) and the
//! composer. Drawn twice over the one chat state: as the Claude tab of the strategy page's right half
//! ([`StudioState::claude_tab_ui`], the composer pinned to the foot by [`StudioState::claude_foot_ui`]) and as
//! the classic shell's AI chat pane ([`StudioState::chat_pane_ui`]).
//!
//! ⚠ **Nothing here acts without a click** (decision 0335, the owner's "yes" of 2026-12-19: the site's way).
//! The chat's worker starts no run and writes no file (`crate::panes::chat::converse`); what it proposed is the
//! last reply's `code` and `run`, drawn as two cards. A change reaches the buffer only through
//! [`StudioState::apply_proposed_edit`], and a run starts only through [`StudioState::start_proposed_run`]: the
//! page's own Run, on the code in the editor and the run setup's data, at the price the Run button shows
//! ([`StudioState::run_price_suffix`]). A Build, which a tariffed server charges in units, is a third card and
//! starts only through [`StudioState::start_proposed_build`]. A walk-forward or a search opens the run setup, whose own button
//! starts it.

use super::strategy_page::{StudioRunKind, StudioRunSetup};
use super::*;
use crate::panes::chat::{NOTE, StudioChatDiffKind, StudioChatRun, diff_rows};
use crate::panes::home::{heading, quiet};
use vike_mcp::InProcessRun;
use vike_ui_theme::components::card;
use vike_ui_theme::metrics::space;
use vike_ui_theme::value::studio;

/// The composer's send button.
pub(crate) const ASK: &str = "Ask";

/// The proposed change's accept button.
pub(crate) const APPLY_TO_EDITOR: &str = "Apply to editor";

/// The proposed backtest's button, before its price.
pub(crate) const RUN_IT: &str = "Run it";

/// The button of a proposed walk-forward: it opens the run setup.
pub(crate) const SET_UP_WALKFORWARD: &str = "Set up a walk-forward";

/// The button of a proposed parameter search: it opens the run setup.
pub(crate) const SET_UP_SEARCH: &str = "Set up the search";

/// The proposed build's button.
pub(crate) const BUILD_IT: &str = "Build it";

/// Under a proposed build's button where the server gave no price.
pub(crate) const BUILD_IS_CHARGED: &str =
    "A build is charged in units on a server with a tariff. Claude never starts one.";

/// A proposed build's refusal over a buffer that is no Rust file.
const BUILD_NEEDS_RUST: &str = "The editor holds no Rust file: open the .rs file first.";

/// Under every proposed run.
pub(crate) const NEVER_STARTS_A_RUN: &str = "Claude never starts a run. It waits for your click.";

/// Beside a proposed change's buttons.
const EDIT_ONLY: &str = "Changes the editor only. Nothing runs.";

/// On a proposed run while a proposed change waits.
const APPLY_FIRST: &str = "Apply the change first: a run uses the code in the editor.";

/// The transcript before the first question.
const CHAT_EMPTY: &str = "Ask about this strategy or its runs. Claude reads the code and checks a change on the \
     backtest server. It only proposes: a change waits for your Apply, a run for your click.";

/// Over the key's sentence while no provider key is in the key store.
pub(crate) const CLAUDE_NEEDS_A_KEY: &str = "Claude answers with your own API key.";

/// Where Claude Desktop, which needs no key here, is connected.
const CLAUDE_DESKTOP: &str =
    "To use these tools from Claude Desktop, open Settings, AI, Connect Claude.";

/// The composer's label.
const ASK_LABEL: &str = "Ask about this strategy or its runs";

/// What a click on a proposal wrote into the transcript.
const EDIT_APPLIED: &str = "Applied to the editor. Nothing ran.";
const EDIT_DISCARDED: &str = "Discarded: the code was not changed.";
const RUN_STARTED: &str = "Run started.";
const RUN_DISMISSED: &str = "Dismissed: nothing ran.";
const BUILD_STARTED: &str = "Build started: its answer is on the Code tab.";
const BUILD_DISMISSED: &str = "Dismissed: nothing was built.";

/// What a click on a proposal's card asks for.
#[derive(Clone, Copy)]
enum ProposalClick {
    ApplyEdit,
    DiscardEdit,
    StartRun,
    OpenSetup(InProcessRun),
    DismissRun,
    StartBuild,
    DismissBuild,
}

/// A caption in the tertiary ink.
fn caption(ui: &mut egui::Ui, tk: &ThemeTokens, words: &str) {
    let text = egui::RichText::new(words)
        .font(tk.font(ThemeTextRole::Caption))
        .color(tk.theme.text_tertiary);
    ui.add(egui::Label::new(text).wrap());
}

/// A proposed run's title.
fn run_title(kind: InProcessRun) -> &'static str {
    match kind {
        InProcessRun::Backtest => "Backtest",
        InProcessRun::Sweep => "Find better settings",
        InProcessRun::WalkForward => "Walk-forward",
    }
}

impl StudioState {
    /// **Apply the proposed change**: the Rhai the last reply handed a tool, written into the buffer as an
    /// edit. `false`, and nothing written, with no proposal or while
    /// [`Self::rhai_writer_blocked_reason`] refuses.
    pub(crate) fn apply_proposed_edit(&mut self) -> bool {
        let Some(last) = self.chat.last.clone().filter(|reply| !reply.code.is_empty()) else {
            return false;
        };
        if !self.apply_copilot_result(&last) {
            return false;
        }
        self.close_proposed_edit(EDIT_APPLIED);
        true
    }

    /// Discard the proposed change: the buffer is left as it is.
    pub(crate) fn discard_proposed_edit(&mut self) {
        self.close_proposed_edit(EDIT_DISCARDED);
    }

    fn close_proposed_edit(&mut self, note: &str) {
        if let Some(last) = &mut self.chat.last {
            last.code.clear();
        }
        self.chat.history.push((NOTE.to_string(), note.to_string()));
    }

    /// **Start the proposed backtest**: the page's own Run, of the code in the editor on the run setup's data.
    /// No-op with no proposed run, and while Run itself is refused ([`Self::run_disabled_reason`]).
    pub(crate) fn start_proposed_run(&mut self) {
        let proposed = self.chat.last.as_ref().is_some_and(|reply| reply.run.is_some());
        if !proposed || self.run_disabled_reason().is_some() {
            return;
        }
        self.page_start_run(false);
        self.close_proposed_run(RUN_STARTED);
    }

    /// Dismiss the proposed run: nothing was started and nothing is.
    pub(crate) fn dismiss_proposed_run(&mut self) {
        self.close_proposed_run(RUN_DISMISSED);
    }

    fn close_proposed_run(&mut self, note: &str) {
        if let Some(last) = &mut self.chat.last {
            last.run = None;
        }
        self.chat.history.push((NOTE.to_string(), note.to_string()));
    }

    /// Why the proposed build cannot start, or `None`: the buffer is no Rust file, or the Code tab's Build is
    /// refused ([`Self::build_blocked_reason`]).
    pub(crate) fn proposed_build_blocked_reason(&self) -> Option<&'static str> {
        if self.buffer_is_rust { self.build_blocked_reason() } else { Some(BUILD_NEEDS_RUST) }
    }

    /// **Start the proposed build**: the Code tab's own Build, of the Rust file in the editor. No-op with no
    /// proposed build, and while [`Self::proposed_build_blocked_reason`] refuses.
    pub(crate) fn start_proposed_build(&mut self) {
        let proposed = self.chat.last.as_ref().is_some_and(|reply| reply.build);
        if !proposed || self.proposed_build_blocked_reason().is_some() {
            return;
        }
        self.start_rust_build();
        self.close_proposed_build(BUILD_STARTED);
    }

    /// Dismiss the proposed build: nothing was built and nothing is.
    pub(crate) fn dismiss_proposed_build(&mut self) {
        self.close_proposed_build(BUILD_DISMISSED);
    }

    fn close_proposed_build(&mut self, note: &str) {
        if let Some(last) = &mut self.chat.last {
            last.build = false;
        }
        self.chat.history.push((NOTE.to_string(), note.to_string()));
    }

    /// What a proposed build costs, in words: the build's share of the Run button's price where the server
    /// gave one, else that a build is charged in units.
    pub(crate) fn proposed_build_price_words(&self) -> String {
        match self.run_quote.shown() {
            StudioRunQuoteShown::Priced(price) if price.build_units > 0 => {
                let unit = if price.build_units == 1 { "unit" } else { "units" };
                format!("About {} {unit}. Claude never starts a build.", price.build_units)
            }
            _ => BUILD_IS_CHARGED.to_string(),
        }
    }

    /// Open the run setup a proposed walk-forward or search starts from: the strategy page's, or the classic
    /// shell's Sweep & Validate pane. It starts nothing.
    fn open_proposed_setup(&mut self, kind: InProcessRun) {
        match self.shell {
            StudioShell::Classic => self.right_tab = StudioTab::Sweep,
            StudioShell::Pages => {
                let page = &mut self.strategy_page;
                (page.setup, page.kind) = match kind {
                    InProcessRun::Sweep => (Some(StudioRunSetup::Find), StudioRunKind::Backtest),
                    _ => (Some(StudioRunSetup::Again), StudioRunKind::Walkforward),
                };
            }
        }
    }

    /// The proposed backtest's button: [`RUN_IT`] with the Run button's price where the server gave one.
    pub(crate) fn proposed_run_words(&self) -> String {
        format!("{RUN_IT}{}", self.run_price_suffix())
    }

    /// What a proposed run runs, in a sentence.
    fn proposed_run_scope(&self) -> String {
        match self.picker.selected_row() {
            Some(row) => {
                format!("The code in the editor on {}, with the run setup's settings.", row.label())
            }
            None => "The code in the editor on the data the run setup picks.".to_string(),
        }
    }

    /// The strategy page's Claude tab over a POSED conversation, with nothing asked of a model or a server:
    /// a question, an answer, what it read, a proposed change to the buffer and a proposed backtest at a posed
    /// price. A capture pose's way in.
    pub fn pose_claude_tab(&mut self) {
        use vike_backtesthub_client::price::PriceBasis;
        self.strategy_page.right = super::strategy_page::StudioStrategyRight::Claude;
        let turn = |role: &str, words: &str| (role.to_string(), words.to_string());
        self.chat.history = vec![
            turn("user", "It trades too often. Can it skip the weak crosses?"),
            turn(
                "assistant",
                "Its weak point is the small cross: when the two averages are almost equal they cross back \
                 and forth, and every turn pays commission. A slower second average skips most of them. \
                 Apply the change, then run it on the same data to compare.",
            ),
        ];
        self.chat.last = Some(crate::panes::chat::StudioChatReply {
            code: self.editor.source().replace("const SLOW = 20;", "const SLOW = 30;"),
            steps: vec!["Check a strategy".to_string(), "Show indicators".to_string()],
            run: Some(StudioChatRun {
                kind: InProcessRun::Backtest,
                profile: "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\ninterval = \"1h\""
                    .to_string(),
            }),
            ..Default::default()
        });
        let price = RunPrice {
            units: 4,
            basis: PriceBasis::History { runs: 3 },
            passes: 0,
            build_units: 0,
            per_instrument: Vec::new(),
        };
        self.run_quote = StudioRunQuote::priced(self.quoted_run(), price);
    }

    /// The Claude tab of the strategy page's right half, under [`Self::claude_foot_ui`]'s composer: the
    /// transcript and the proposals fill the height and scroll, newest in view.
    pub(super) fn claude_tab_ui(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("studio-claude-history")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                self.chat_transcript_ui(ui);
                self.chat_proposals_ui(ui);
            });
    }

    /// The composer as the foot of the strategy page's right half. A panel carves its room before what fills
    /// the rest, so it is shown before the tab row.
    pub(super) fn claude_foot_ui(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("studio-claude-foot").show(ui, |ui| {
            ui.add_space(space::SM);
            self.chat_composer_ui(ui);
            ui.add_space(space::SM);
        });
    }

    /// The classic shell's AI chat pane: the same transcript, composer and proposals, stacked in the rail's
    /// one scroll.
    pub(super) fn chat_pane_ui(&mut self, ui: &mut egui::Ui) {
        pane_header(ui, icons::CHAT, "AI Copilot");
        egui::ScrollArea::vertical()
            .id_salt("studio-chat-history")
            .max_height(studio::CHAT_HISTORY_MAX_HEIGHT)
            .auto_shrink([false, true])
            .stick_to_bottom(true)
            .show(ui, |ui| self.chat_transcript_ui(ui));
        ui.add_space(space::SM);
        self.chat_composer_ui(ui);
        self.chat_proposals_ui(ui);
    }

    /// The transcript: the user's turns as cards, Claude's as plain text, a click's note as a caption, then
    /// what the last reply read on its way.
    fn chat_transcript_ui(&self, ui: &mut egui::Ui) {
        let tk = ThemeTokens::of(ui.ctx());
        if self.chat.history.is_empty() {
            quiet(ui, CHAT_EMPTY);
        }
        for (role, text) in &self.chat.history {
            match role.as_str() {
                "user" => {
                    card::card(ui, |ui| ui.add(egui::Label::new(text.as_str()).wrap()));
                }
                NOTE => caption(ui, &tk, text),
                _ => {
                    let words = egui::RichText::new(text).color(tk.theme.text_secondary);
                    ui.add(egui::Label::new(words).wrap());
                }
            }
            ui.add_space(space::SM);
        }
        let steps = self.chat.last.as_ref().map(|reply| reply.steps.as_slice()).unwrap_or_default();
        if !steps.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for step in steps {
                    ui.label(
                        icons::CHECK
                            .rich()
                            .size(tk.text.px(ThemeTextRole::Caption))
                            .color(ThemeStatus::Ok.color()),
                    );
                    caption(ui, &tk, step);
                    ui.add_space(space::SM);
                }
            });
            ui.add_space(space::SM);
        }
    }

    /// The last reply's proposals, each a card: the change to the editor, then the run.
    fn chat_proposals_ui(&mut self, ui: &mut egui::Ui) {
        let Some(last) = self.chat.last.clone() else { return };
        let mut click = None;
        let edit = !last.code.is_empty();
        if edit {
            click = click.or(self.proposed_edit_card(ui, &last.code));
            ui.add_space(space::SM);
        }
        if let Some(run) = &last.run {
            click = click.or(self.proposed_run_card(ui, run, edit));
            ui.add_space(space::SM);
        }
        if last.build {
            click = click.or(self.proposed_build_card(ui));
            ui.add_space(space::SM);
        }
        match click {
            Some(ProposalClick::ApplyEdit) => {
                self.apply_proposed_edit();
            }
            Some(ProposalClick::DiscardEdit) => self.discard_proposed_edit(),
            Some(ProposalClick::StartRun) => self.start_proposed_run(),
            Some(ProposalClick::OpenSetup(kind)) => self.open_proposed_setup(kind),
            Some(ProposalClick::DismissRun) => self.dismiss_proposed_run(),
            Some(ProposalClick::StartBuild) => self.start_proposed_build(),
            Some(ProposalClick::DismissBuild) => self.dismiss_proposed_build(),
            None => {}
        }
    }

    /// The proposed change: the file it is for, how many lines it adds and removes, the line diff of the
    /// buffer against it, and Apply or Discard.
    fn proposed_edit_card(&self, ui: &mut egui::Ui, code: &str) -> Option<ProposalClick> {
        let tk = ThemeTokens::of(ui.ctx());
        let rows = diff_rows(self.editor.source(), code);
        let count = |kind| rows.iter().filter(|row| row.kind == kind).count();
        let (added, removed) =
            (count(StudioChatDiffKind::Insert), count(StudioChatDiffKind::Delete));
        let file = self.save_target().trim();
        let mut click = None;
        card::card(ui, |ui| {
            caption(ui, &tk, "Proposed change");
            ui.horizontal(|ui| {
                let name = if file.is_empty() { "The code" } else { file };
                ui.label(egui::RichText::new(name).font(tk.mono(ThemeTextRole::Body)));
                let mono = tk.mono(ThemeTextRole::Caption);
                ui.label(
                    egui::RichText::new(format!("+{added}"))
                        .font(mono.clone())
                        .color(ThemeStatus::Ok.color()),
                );
                ui.label(
                    egui::RichText::new(format!("-{removed}"))
                        .font(mono)
                        .color(ThemeStatus::Error.color()),
                );
            });
            egui::ScrollArea::both()
                .id_salt("studio-chat-diff")
                .max_height(studio::CHAT_DIFF_MAX_HEIGHT)
                .show(ui, |ui| {
                    // The changed rows and two beside each: the editor holds the rest.
                    let changed = |at: usize| {
                        rows.get(at).is_some_and(|row| row.kind != StudioChatDiffKind::Equal)
                    };
                    for (at, row) in rows.iter().enumerate() {
                        if !(at.saturating_sub(2)..=at + 2).any(changed) {
                            continue;
                        }
                        let (mark, color) = match row.kind {
                            StudioChatDiffKind::Insert => ("+", ThemeStatus::Ok.color()),
                            StudioChatDiffKind::Delete => ("-", ThemeStatus::Error.color()),
                            StudioChatDiffKind::Equal => (" ", ui.visuals().weak_text_color()),
                        };
                        ui.label(
                            egui::RichText::new(format!("{mark} {}", row.text))
                                .font(tk.mono(ThemeTextRole::Caption))
                                .color(color),
                        );
                    }
                });
            ui.add_space(space::SM);
            ui.horizontal_wrapped(|ui| {
                // Claude writes RHAI: refused over a Rust buffer, with the reason on hover
                // (`rhai_writer_blocked_reason`). Discard stays available: it touches no buffer.
                let mut apply = ThemeButtonAction::primary(APPLY_TO_EDITOR);
                if let Some(why) = self.rhai_writer_blocked_reason() {
                    apply = apply.disabled_because(why);
                }
                if ui.add(apply).clicked() {
                    click = Some(ProposalClick::ApplyEdit);
                }
                if ui.button("Discard").clicked() {
                    click = Some(ProposalClick::DiscardEdit);
                }
                caption(ui, &tk, EDIT_ONLY);
            });
        });
        click
    }

    /// The proposed build: what it builds, its button, and what it costs.
    fn proposed_build_card(&self, ui: &mut egui::Ui) -> Option<ProposalClick> {
        let tk = ThemeTokens::of(ui.ctx());
        let mut click = None;
        card::card(ui, |ui| {
            caption(ui, &tk, "Proposed build");
            heading(ui, "Build");
            quiet(ui, "The Rust file in the editor, built on the backtest server.");
            ui.add_space(space::SM);
            ui.horizontal_wrapped(|ui| {
                let mut go = ThemeButtonAction::primary(BUILD_IT);
                if let Some(why) = self.proposed_build_blocked_reason() {
                    go = go.disabled_because(why);
                }
                if ui.add(go).clicked() {
                    click = Some(ProposalClick::StartBuild);
                }
                if ui.button("Dismiss the build").clicked() {
                    click = Some(ProposalClick::DismissBuild);
                }
            });
            caption(ui, &tk, &self.proposed_build_price_words());
        });
        click
    }

    /// The proposed run: what it runs, its button with its price, what Claude asked for, and that only a
    /// click starts it.
    fn proposed_run_card(
        &self,
        ui: &mut egui::Ui,
        run: &StudioChatRun,
        edit_waits: bool,
    ) -> Option<ProposalClick> {
        let tk = ThemeTokens::of(ui.ctx());
        let mut click = None;
        card::card(ui, |ui| {
            caption(ui, &tk, "Proposed run");
            heading(ui, run_title(run.kind));
            quiet(ui, &self.proposed_run_scope());
            if edit_waits {
                quiet(ui, APPLY_FIRST);
            }
            ui.add_space(space::SM);
            ui.horizontal_wrapped(|ui| {
                match run.kind {
                    InProcessRun::Backtest => {
                        let words = self.proposed_run_words();
                        let mut go = ThemeButtonAction::primary((icons::RUN, words.as_str()));
                        if let Some(why) = self.run_disabled_reason() {
                            go = go.disabled_because(why);
                        }
                        if ui.add(go).clicked() {
                            click = Some(ProposalClick::StartRun);
                        }
                    }
                    InProcessRun::WalkForward | InProcessRun::Sweep => {
                        let words = match run.kind {
                            InProcessRun::Sweep => SET_UP_SEARCH,
                            _ => SET_UP_WALKFORWARD,
                        };
                        if ui.add(ThemeButtonAction::primary(words)).clicked() {
                            click = Some(ProposalClick::OpenSetup(run.kind));
                        }
                    }
                }
                if ui.button("Dismiss").clicked() {
                    click = Some(ProposalClick::DismissRun);
                }
            });
            match run.kind {
                InProcessRun::Backtest => {
                    if let Some(words) = self.run_price_words() {
                        caption(ui, &tk, &words);
                    }
                }
                _ => caption(ui, &tk, "The run setup shows its size before it starts."),
            }
            if !run.profile.trim().is_empty() {
                egui::CollapsingHeader::new("What Claude asked for")
                    .id_salt("studio-chat-run-profile")
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(run.profile.trim())
                                .font(tk.mono(ThemeTextRole::Caption))
                                .color(tk.theme.text_secondary),
                        );
                    });
            }
            caption(ui, &tk, NEVER_STARTS_A_RUN);
        });
        click
    }

    /// The composer: the key's sentence while there is none, the question box (Enter sends, Shift+Enter
    /// starts a new line), the provider's pick, and Ask with its reason while it waits.
    fn chat_composer_ui(&mut self, ui: &mut egui::Ui) {
        let tk = ThemeTokens::of(ui.ctx());
        if self.chat.available_providers().is_empty() {
            ui.label(egui::RichText::new(CLAUDE_NEEDS_A_KEY).color(tk.theme.text));
            ui.add(egui::Label::new(egui::RichText::new(NO_PROVIDER_KEY).weak()).wrap());
            ui.add_space(space::SM);
        }
        let label = ui
            .horizontal(|ui| {
                let label = ui.label(egui::RichText::new(ASK_LABEL).color(tk.theme.text_secondary));
                if !self.chat.available_providers().is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // No visible label sits beside the picker, so it is named in the tree alone.
                        egui::ComboBox::from_id_salt("studio-chat-provider")
                            .selected_text(format!("{:?}", self.chat.provider))
                            .show_ui(ui, |ui| {
                                for p in self.chat.available_providers().to_vec() {
                                    ui.selectable_value(
                                        &mut self.chat.provider,
                                        p,
                                        format!("{p:?}"),
                                    );
                                }
                            })
                            .response
                            .accessible_name("Provider");
                    });
                }
                label.id
            })
            .inner;
        // Shift+Enter is the box's newline, so a plain Enter is left for the send below.
        let newline = egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter);
        let asked = ui
            .add(
                egui::TextEdit::multiline(&mut self.chat.input)
                    .desired_width(f32::INFINITY)
                    .desired_rows(2)
                    .return_key(newline)
                    .hint_text("Enter sends, Shift+Enter starts a new line"),
            )
            .labelled_by(label);
        let entered = asked.has_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.is_none());
        ui.horizontal(|ui| {
            let mut ask = ThemeButtonAction::primary(ASK);
            if let Some(why) = self.send_disabled_reason() {
                ask = ask.disabled_because(why);
            }
            if ui.add(ask).clicked() || entered {
                self.start_chat_send();
            }
            if self.chat.running {
                ui.spinner();
                ui.label(egui::RichText::new("Claude is working…").weak());
            }
        });
        // Claude Desktop is connected in ONE place, Settings > AI (the desktop's
        // `vike_app_core::ui::claude_connect`); this pane only says where.
        caption(ui, &tk, CLAUDE_DESKTOP);
    }
}
