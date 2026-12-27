//! Help → Console's **Save for support** (decision 0306 step 5): the PC's door of the support bundle, which the user
//! sees, chooses and then sends or saves. Nothing here sends by itself.
//!
//! The Console's "Save for support" opens [`SupportPanel`]'s window and plans the bundle on a worker
//! (`vike_support::plan`, through `door`): the list the library prints (every file with its size, and the total), a
//! window choice ([`WINDOWS`], two hours unless the user picks another), a checkbox that leaves out the journal and
//! the agent transcript (they show the strategy, item 6) and a note in the user's own words. The note is part of the
//! plan, so an edit plans again on the worker once typing pauses ([`NOTE_PAUSE`]), never per keystroke. Then two
//! actions:
//!
//! - **Send to support** posts the bundle, on this click only, to THIS client's private Discord channel through
//!   [`SupportWebhook::send_file`] (item 9): the file "Save file" already wrote when there is one, else it packs
//!   first. It is enabled only when the PC's credential store holds [`vike_alerting::SUPPORT_WEBHOOK_KEY`], which the
//!   binary's [`SupportPc::credentials`] reads on the worker. Its words are the typed [`FileSendOutcome`]'s, which
//!   never carry the url and say what to do where they know ([`SendFailure`]); only a bare failure gets the panel's
//!   "Use Save file" after it. After one that did not land, "Save file" shows the file already packed.
//! - **Save file** packs the bundle and hands its path to the shell, which shows it selected in the OS file manager
//!   (`crate::ui::help::show_in_file_manager`), and says [`vike_support::SEND_HINT`] with the [`DISCORD_INVITE`].
//!   Always offered.
//!
//! A plan is packed at most once, into a name no file on disk has (`door::plan`), so nothing is ever written over a
//! file Explorer, a zip tool or an antivirus may hold open. Over the cap (`vike_support::BUNDLE_CAP_BYTES`, 19 MiB,
//! item 4) both actions are disabled and the panel says which of ITS choices to change.
//!
//! **One worker at a time**, never on the paint thread: a choice made (or the panel reopened) while a plan runs does
//! not start a second collection; it marks a plan as wanted, the running one is dropped when it lands, and one plan
//! with the latest choices follows it. The choices are disabled while a pack or a send runs.
//!
//! **The PC side only** (item 2): the GUI's own logs, the agent transcript and the client-side connection check
//! (`door`'s `health_part`: unreachable, a refused key, STARTING), asked once per opening, with the log file level the
//! desktop runs at. Never the server's journal: that is the server's door. Masking is the library's.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vike_alerting::{FileSendOutcome, SendFailure, SupportWebhook};
use vike_model::secret::Secret;
use vike_support::{PackedBundle, SEND_HINT};
use vike_ui_theme::brand::APP_NAME;
use vike_utility::bytes::iec_bytes;
use vike_utility::mutex::lock;

mod door;
mod panel;

/// The support Discord a saved bundle is sent to by hand (the owner's invite, 2026-11-25).
pub const DISCORD_INVITE: &str = "https://discord.gg/CYCKqRbPW";

/// The windows the panel offers, shortest first, with their words; the library's two hours is the default.
const WINDOWS: [(Duration, &str); 4] = [
    (Duration::from_secs(30 * 60), "30 min"),
    (vike_support::DEFAULT_SINCE, "2 h"),
    (Duration::from_secs(6 * 3600), "6 h"),
    (Duration::from_secs(24 * 3600), "1 day"),
];

/// How long the note must rest before the bundle is planned again with it.
const NOTE_PAUSE: Duration = Duration::from_millis(700);

/// The panel's window title.
const TITLE: &str = "Support bundle";

/// Why Send is disabled on a PC whose credential store holds no support webhook.
const NO_WEBHOOK: &str = "This PC holds no support webhook (VIKE_SUPPORT_WEBHOOK_URL), so the bundle cannot be \
                          sent from here: use Save file and send it in Discord";

/// Why both actions are disabled without a project folder to write the bundle into.
const NO_PROJECT: &str =
    "This desktop runs without a project folder, so there is nowhere to write the bundle";

/// Why both actions are disabled over the cap.
const OVER_CAP: &str = "The bundle is over the cap: the line above says what to change";

/// Why both actions wait while the note is planned in.
const NOTE_PENDING: &str = "Adding the note to the bundle…";

/// The machine's own names, which the bundle masks as whole words, case-sensitive (`vike_support`'s mask over
/// `Options::env`), `USERDOMAIN` (a Windows domain or the machine's name again) among them.
const MACHINE_NAMES: [&str; 6] =
    ["COMPUTERNAME", "HOSTNAME", "LOGNAME", "USER", "USERDOMAIN", "USERNAME"];

/// What the desktop hands the panel once: the boot walk's answers and the binary's one credential read.
pub struct SupportPc {
    /// Where a bundle is written, `<project>/settings/state/support`; `None` without a project.
    pub out_dir: Option<PathBuf>,
    /// The MCP agent transcript's folder, `<project>/settings/state/agent`; `None` without a project.
    pub transcript_dir: Option<PathBuf>,
    /// The PC's settings directory: the device key the connection check signs with.
    pub settings_dir: Option<PathBuf>,
    /// The machine's host and user names ([`MACHINE_NAMES`]) out of the environment the binary swept.
    pub env: Vec<(String, String)>,
    /// The host name the kernel reports, the binary's read (`vike_support::os_host_name`): a desktop session
    /// exports no `HOSTNAME`, so on Linux [`Self::env`] names none.
    pub host_name: Option<String>,
    /// The level the desktop's log file is written at (its `preferences.log_file_level`), for the manifest.
    pub log_file_level: Option<String>,
    /// The binary's credential read (only a binary reads the store), asked on the worker at each plan.
    pub credentials: fn() -> HashMap<String, String>,
    /// How a bundle is planned: `door`'s (`vike_support::plan`), or a test's.
    pub plan: fn(&SupportAsk) -> Result<Box<dyn PlannedBundle>, String>,
}

impl SupportPc {
    /// The desktop's: `vike_support`'s plan, writing under `state_dir`'s `support` folder
    /// (`vike_paths::state_path::SUPPORT_SUBDIR`), over this settings directory, the [`MACHINE_NAMES`] of the
    /// environment the binary swept (`process_env`; this crate reads none), the host name the binary read from the
    /// kernel, the log file level it resolved and this credential read.
    pub fn new(
        state_dir: Option<&Path>,
        settings_dir: Option<&Path>,
        process_env: Option<&HashMap<String, String>>,
        host_name: Option<String>,
        log_file_level: Option<String>,
        credentials: fn() -> HashMap<String, String>,
    ) -> Self {
        let name = |name: &str| Some((name.to_string(), process_env?.get(name)?.clone()));
        SupportPc {
            out_dir: state_dir.map(|state| state.join(vike_paths::state_path::SUPPORT_SUBDIR)),
            transcript_dir: state_dir.map(|state| state.join(vike_paths::state_path::TRACE_SUBDIR)),
            settings_dir: settings_dir.map(Path::to_path_buf),
            env: MACHINE_NAMES.iter().filter_map(|n| name(n)).collect(),
            host_name,
            log_file_level,
            credentials,
            plan: door::plan,
        }
    }
}

/// Where the connection check dials: the active backend's tradehub and the datahub the desktop resolved, each
/// paired with this PC's `config.hub_proxy` (`vike_client::resolved::hub_dial`).
#[derive(Clone, Debug, Default)]
pub struct SupportDial {
    pub node: Option<vike_hub_protocol::frame::HubDial>,
    pub datahub: Option<vike_hub_protocol::frame::HubDial>,
}

/// What one plan collects.
pub struct SupportAsk {
    /// The instant it is collected at, epoch-ms: the window ends here and the file is named by it.
    pub now_ms: i64,
    /// How far back the window reaches ([`WINDOWS`]).
    pub since: Duration,
    /// Leave out the journal and the agent transcript.
    pub without_journal: bool,
    /// The user's note, as typed; an empty one adds no `note.txt`.
    pub note: String,
    /// This process's log folder (`vike_log::recent::RecentLines::log_dir`).
    pub log_dir: Option<PathBuf>,
    pub transcript_dir: Option<PathBuf>,
    /// Where the bundle will be written: its name must be one no file there has.
    pub out_dir: Option<PathBuf>,
    pub log_file_level: Option<String>,
    /// The connection check's `health.json`, made once per opening.
    pub health: String,
    /// Every value of the PC's credential store, which the library masks wherever it appears
    /// (`vike_support::Options::secret_values`). Read on the worker; `Secret` never prints.
    pub secret_values: Vec<Secret<String>>,
    /// The machine's host and user names ([`SupportPc::env`]), masked as words.
    pub env: Vec<(String, String)>,
    /// The kernel's host name ([`SupportPc::host_name`]), masked as a word.
    pub host_name: Option<String>,
}

/// A bundle's sizes: the zip, the cap it is held against, and what leaving out the journal and the agent
/// transcript takes off the zip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BundleSizes {
    pub zip: u64,
    pub cap: u64,
    pub journal: u64,
}

/// A bundle as planned: the list the panel shows, its sizes, and the one call that packs exactly it.
pub trait PlannedBundle: Send + Sync {
    /// Every file with its size, and the total.
    fn listing(&self) -> String;
    fn sizes(&self) -> BundleSizes;
    /// Write it into `out_dir`. Blocking: the panel calls it on its worker.
    fn pack(&self, out_dir: &Path) -> Result<PackedBundle, String>;
}

/// What the worker is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Busy {
    Planning,
    Packing,
    Sending,
}

impl Busy {
    /// The progress line, and why the actions wait.
    fn words(self) -> &'static str {
        match self {
            Busy::Planning => "Collecting the bundle…",
            Busy::Packing => "Packing the bundle…",
            Busy::Sending => "Sending the bundle to support…",
        }
    }
}

/// How the line under the actions reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Fine,
    Trouble,
    /// A file was saved: the line says where to send it, and the invite follows it.
    Saved,
}

/// What the pack was for.
#[derive(Clone, Copy, Debug)]
enum After {
    Send,
    Save,
}

/// What the worker tells the panel.
enum Event {
    Planned {
        plan: Result<Box<dyn PlannedBundle>, String>,
        /// The note it was planned with.
        note: String,
        health: String,
        webhook: Option<SupportWebhook>,
    },
    Packed {
        packed: Result<PackedBundle, String>,
        after: After,
    },
    Sent(FileSendOutcome),
}

/// The plan on screen.
struct Planned {
    listing: String,
    sizes: BundleSizes,
    note: String,
    bundle: Arc<dyn PlannedBundle>,
}

/// What a click or an edit asked of the panel this frame.
#[derive(Default)]
struct Clicked {
    /// A choice changed: plan again.
    replan: bool,
    note: bool,
    send: bool,
    save: bool,
}

/// The panel. One per process, inside `crate::ui::help::HelpWindows`.
pub(crate) struct SupportPanel {
    pc: SupportPc,
    open: bool,
    since: Duration,
    without_journal: bool,
    note: String,
    /// When the note was last edited, while it may still differ from the plan's.
    note_edited: Option<Instant>,
    log_dir: Option<PathBuf>,
    dial: SupportDial,
    /// The connection check of this opening, once the first plan made it.
    health: Option<String>,
    busy: Option<Busy>,
    /// A plan is due with the choices as they are now; it starts once no worker runs.
    want_plan: bool,
    /// The note the last plan started with.
    plan_note: String,
    planned: Option<Planned>,
    webhook: Option<SupportWebhook>,
    /// The file the plan on screen was packed into: Send and Save use it, never a second pack.
    packed: Option<PackedBundle>,
    /// The last outcome and how it reads.
    said: Option<(Tone, String)>,
    events: Arc<Mutex<Vec<Event>>>,
}

impl SupportPanel {
    pub(crate) fn new(pc: SupportPc) -> Self {
        SupportPanel {
            pc,
            open: false,
            since: vike_support::DEFAULT_SINCE,
            without_journal: false,
            note: String::new(),
            note_edited: None,
            log_dir: None,
            dial: SupportDial::default(),
            health: None,
            busy: None,
            want_plan: false,
            plan_note: String::new(),
            planned: None,
            webhook: None,
            packed: None,
            said: None,
            events: Arc::default(),
        }
    }

    /// Open the panel and plan afresh, the connection check asked again — unless a pack or a send runs, whose
    /// outcome is still to come. While a plan runs, the fresh one follows it.
    pub(crate) fn open(
        &mut self,
        context: &egui::Context,
        log_dir: Option<PathBuf>,
        dial: SupportDial,
    ) {
        self.open = true;
        if matches!(self.busy, Some(Busy::Packing | Busy::Sending)) {
            return;
        }
        (self.log_dir, self.dial, self.health, self.want_plan) = (log_dir, dial, None, true);
        self.start_due_plan(context);
    }

    /// Take what the worker said, draw the window while it is open and act on its clicks. `Some(file)` when a
    /// bundle was saved: the shell shows it in the OS file manager.
    pub(crate) fn show(&mut self, context: &egui::Context) -> Option<PathBuf> {
        let saved = self.drain();
        let mut open = self.open;
        let clicked = super::help::window(context, TITLE, &mut open)
            .default_size(vike_ui_theme::value::workspace::TOOL_WINDOW_SIZE)
            .show(context, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| panel::body(ui, self)).inner
            })
            .and_then(|r| r.inner)
            .unwrap_or_default();
        self.open = open;
        self.act(context, clicked, Instant::now()).or(saved)
    }

    /// Act on what was clicked or typed. `Some(file)` when a save found its file already on disk.
    fn act(&mut self, context: &egui::Context, clicked: Clicked, now: Instant) -> Option<PathBuf> {
        if clicked.note {
            self.note_edited = Some(now);
        }
        self.want_plan |= clicked.replan;
        self.replan_the_note(context, now);
        self.start_due_plan(context);
        if clicked.send {
            self.send(context);
        }
        if clicked.save { self.save(context) } else { None }
    }

    /// Once the note has rested [`NOTE_PAUSE`], want a plan if it differs from the last plan's; until then, wake
    /// the UI when it will have.
    fn replan_the_note(&mut self, context: &egui::Context, now: Instant) {
        let Some(edited) = self.note_edited else { return };
        let rested = now.saturating_duration_since(edited);
        if rested < NOTE_PAUSE {
            context.request_repaint_after(NOTE_PAUSE - rested);
        } else {
            self.note_edited = None;
            self.want_plan |= self.plan_note != self.note;
        }
    }

    /// Start the wanted plan when no worker runs.
    fn start_due_plan(&mut self, context: &egui::Context) {
        if self.want_plan && self.busy.is_none() {
            self.plan(context);
        }
    }

    /// Everything the worker said since the last frame, in order. `Some(file)` when a save landed.
    fn drain(&mut self) -> Option<PathBuf> {
        let events = std::mem::take(&mut *lock(&self.events));
        events.into_iter().fold(None, |saved, event| self.absorb(event).or(saved))
    }

    /// Why Send cannot be clicked now, or `None`.
    fn send_block(&self) -> Option<&'static str> {
        self.save_block().or_else(|| self.webhook.is_none().then_some(NO_WEBHOOK))
    }

    /// Why Save file cannot be clicked now, or `None`.
    fn save_block(&self) -> Option<&'static str> {
        if let Some(busy) = self.busy {
            return Some(busy.words());
        }
        let Some(planned) = &self.planned else {
            return Some("Nothing is planned: the line below says why");
        };
        if planned.note != self.note {
            Some(NOTE_PENDING)
        } else if self.pc.out_dir.is_none() {
            Some(NO_PROJECT)
        } else {
            (planned.sizes.zip > planned.sizes.cap).then_some(OVER_CAP)
        }
    }

    /// What to change when the plan on screen is over the cap, in the panel's own controls; `None` under it.
    fn over_cap_advice(&self) -> Option<String> {
        let sizes = self.planned.as_ref()?.sizes;
        if sizes.zip <= sizes.cap {
            return None;
        }
        let mut change = Vec::new();
        if self.since > WINDOWS[0].0 {
            change.push("choose a shorter window above".to_string());
        }
        if !self.without_journal && sizes.journal > 0 {
            change.push(format!("tick \"{}\" ({})", panel::LEAVE_OUT, iec_bytes(sizes.journal)));
        }
        let change = if change.is_empty() {
            "even the shortest window holds more: ask support in Discord what to send".to_string()
        } else {
            change.join(", or ")
        };
        let (zip, cap) = (iec_bytes(sizes.zip), iec_bytes(sizes.cap));
        Some(format!(
            "The bundle is {zip} zipped, over the {cap} cap, so it can be neither saved nor sent: {change}."
        ))
    }

    /// Plan on the worker, the one collection running: the connection check (once per opening), the bundle and,
    /// from the same credential read, the webhook.
    fn plan(&mut self, context: &egui::Context) {
        self.want_plan = false;
        self.plan_note = self.note.clone();
        (self.planned, self.packed, self.said) = (None, None, None);
        let (since, without_journal, note) = (self.since, self.without_journal, self.note.clone());
        let (log_dir, transcript_dir) = (self.log_dir.clone(), self.pc.transcript_dir.clone());
        let (out_dir, log_file_level) = (self.pc.out_dir.clone(), self.pc.log_file_level.clone());
        let (health, dial, settings_dir) =
            (self.health.clone(), self.dial.clone(), self.pc.settings_dir.clone());
        let (plan, credentials, env) = (self.pc.plan, self.pc.credentials, self.pc.env.clone());
        let host_name = self.pc.host_name.clone();
        self.spawn(context, Busy::Planning, move |tell| {
            let health =
                health.unwrap_or_else(|| door::health_part(&dial, settings_dir.as_deref()));
            // ONE store read: the webhook, and every value the store holds for the library to mask.
            let store = credentials();
            let webhook = vike_alerting::support_webhook_from_env(&store);
            let secret_values = store.into_values().map(Secret::new).collect();
            let ask = SupportAsk {
                now_ms: vike_model::now_ms(),
                since,
                without_journal,
                note,
                log_dir,
                transcript_dir,
                out_dir,
                log_file_level,
                health,
                secret_values,
                env,
                host_name,
            };
            let plan = plan(&ask);
            let SupportAsk { note, health, .. } = ask;
            tell(Event::Planned { plan, note, health, webhook });
        });
    }

    /// Send the file the plan on screen was packed into, or pack it first.
    fn send(&mut self, context: &egui::Context) {
        if self.send_block().is_some() {
            return;
        }
        let (Some(planned), Some(webhook), Some(out_dir)) =
            (&self.planned, &self.webhook, &self.pc.out_dir)
        else {
            return;
        };
        let webhook = webhook.clone();
        self.said = None;
        if let Some(packed) = self.packed.clone() {
            self.spawn(context, Busy::Sending, move |tell| {
                tell(Event::Sent(webhook.send_file(&message(&packed), &packed.path)));
            });
            return;
        }
        let (bundle, out_dir) = (Arc::clone(&planned.bundle), out_dir.clone());
        self.spawn(context, Busy::Packing, move |tell| {
            let packed = bundle.pack(&out_dir);
            let message = packed.as_ref().ok().map(|p| (p.path.clone(), message(p)));
            tell(Event::Packed { packed, after: After::Send });
            if let Some((path, message)) = message {
                tell(Event::Sent(webhook.send_file(&message, &path)));
            }
        });
    }

    /// Show the file the plan on screen was packed into, or pack it. `Some(file)` when it is already on disk.
    fn save(&mut self, context: &egui::Context) -> Option<PathBuf> {
        if self.save_block().is_some() {
            return None;
        }
        if let Some(packed) = &self.packed {
            self.said = Some((Tone::Saved, saved_words(packed)));
            return Some(packed.path.clone());
        }
        let (Some(planned), Some(out_dir)) = (&self.planned, &self.pc.out_dir) else {
            return None;
        };
        let (bundle, out_dir) = (Arc::clone(&planned.bundle), out_dir.clone());
        self.said = None;
        self.spawn(context, Busy::Packing, move |tell| {
            tell(Event::Packed { packed: bundle.pack(&out_dir), after: After::Save });
        });
        None
    }

    /// Run `work` on the worker thread, which tells the panel through `events` and wakes the UI.
    fn spawn(
        &mut self,
        context: &egui::Context,
        busy: Busy,
        work: impl FnOnce(&dyn Fn(Event)) + Send + 'static,
    ) {
        self.busy = Some(busy);
        let (events, context) = (Arc::clone(&self.events), context.clone());
        let spawned = std::thread::Builder::new().name("ui-support".into()).spawn(move || {
            work(&|event| {
                lock(&events).push(event);
                context.request_repaint();
            });
        });
        if let Err(e) = spawned {
            self.busy = None;
            self.said = Some((Tone::Trouble, format!("Could not start the support worker: {e}")));
        }
    }

    /// One worker event into the panel's state. `Some(file)` when a save landed.
    fn absorb(&mut self, event: Event) -> Option<PathBuf> {
        match event {
            // A choice changed while it ran: the plan with the latest choices follows, this one is not shown.
            Event::Planned { .. } if self.want_plan => self.busy = None,
            Event::Planned { plan, note, health, webhook } => {
                (self.busy, self.webhook, self.health) = (None, webhook, Some(health));
                match plan {
                    Ok(bundle) => {
                        let (listing, sizes) = (bundle.listing(), bundle.sizes());
                        let bundle = Arc::from(bundle);
                        self.planned = Some(Planned { listing, sizes, note, bundle });
                    }
                    Err(why) => {
                        self.said =
                            Some((Tone::Trouble, format!("Could not collect the bundle: {why}")));
                    }
                }
            }
            Event::Packed { packed: Err(why), .. } => {
                self.busy = None;
                self.said = Some((Tone::Trouble, format!("Could not pack the bundle: {why}")));
            }
            Event::Packed { packed: Ok(packed), after: After::Send } => {
                self.busy = Some(Busy::Sending);
                self.packed = Some(packed);
            }
            Event::Packed { packed: Ok(packed), after: After::Save } => {
                self.busy = None;
                self.said = Some((Tone::Saved, saved_words(&packed)));
                let path = packed.path.clone();
                self.packed = Some(packed);
                return Some(path);
            }
            Event::Sent(outcome) => {
                self.busy = None;
                let name = self.packed.as_ref().map(|p| file_name(&p.path)).unwrap_or_default();
                // A failure that says what to do says it once: the panel's own hint follows only the bare ones.
                self.said = Some(match outcome {
                    FileSendOutcome::Sent => (Tone::Fine, format!("Sent to support: {name}.")),
                    FileSendOutcome::Failed(SendFailure::Other(_)) => (
                        Tone::Trouble,
                        format!(
                            "The bundle was {outcome}. Use Save file and send it in Discord instead."
                        ),
                    ),
                    other => (Tone::Trouble, format!("The bundle was {other}.")),
                });
            }
        }
        None
    }
}

/// What Save file says once the file is on disk (decision 0306 item 9): where it is, and the library's hint.
fn saved_words(packed: &PackedBundle) -> String {
    format!("Saved {} ({}): {SEND_HINT}.", packed.path.display(), iec_bytes(packed.bytes))
}

/// The Discord message the file goes with: which file, how big, from which build — and nothing the user typed or
/// the PC holds. The note travels INSIDE the zip as `note.txt`, where the library masks it by name, by address and
/// by every store value; the message travels beside it, where nothing would (the privacy review of 2026-11-25).
fn message(packed: &PackedBundle) -> String {
    format!(
        "Support bundle {} ({}) from {APP_NAME} {}; the note is note.txt inside",
        file_name(&packed.path),
        iec_bytes(packed.bytes),
        vike_buildinfo::VERSION,
    )
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
#[path = "support_tests.rs"]
mod support_tests;
