//! The support panel (decision 0306 step 5): its state machine, driven through its own worker, its window as the
//! Console opens it, read through the accessibility tree, and the door over the real `vike_support`. Most tests
//! plan with a bundle of their own, whose list is short and whose size they choose; a webhook on a dead loopback
//! port stands in for Discord.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use vike_alerting::{FileRefusal, SUPPORT_WEBHOOK_KEY};
use vike_log::recent::RecentLines;

use super::*;
use crate::ui::help::HelpWindows;

const LOG_LINE: &str = "vike-app.2026-11-25  1.5 KiB";
const TRANSCRIPT_LINE: &str = "agent/2026-11-25.jsonl  2.0 KiB";
const NOTE: &str = "orders vanished after the restart";
const CAP: u64 = vike_support::BUNDLE_CAP_BYTES;
const MIB: u64 = 1024 * 1024;

/// A planned bundle whose list names its files and note, and whose pack writes the note (and counts itself when
/// asked to), so a test can read which plan reached the file.
struct Fake {
    lines: Vec<String>,
    note: String,
    sizes: BundleSizes,
    packs: Option<&'static AtomicUsize>,
}

impl PlannedBundle for Fake {
    fn listing(&self) -> String {
        self.lines.join("\n")
    }

    fn sizes(&self) -> BundleSizes {
        self.sizes
    }

    fn pack(&self, out_dir: &Path) -> Result<PackedBundle, String> {
        if let Some(packs) = self.packs {
            packs.fetch_add(1, Ordering::SeqCst);
        }
        let path = out_dir.join("support-20261125T200000Z.zip");
        std::fs::write(&path, &self.note).map_err(|e| e.to_string())?;
        Ok(PackedBundle { path, bytes: self.note.len() as u64 })
    }
}

/// The PC's bundle: a log, the agent transcript unless it is left out, and the note when there is one.
fn fake(ask: &SupportAsk, zip: u64) -> Fake {
    let mut lines = vec![LOG_LINE.to_string()];
    if !ask.without_journal {
        lines.push(TRANSCRIPT_LINE.to_string());
    }
    if !ask.note.is_empty() {
        lines.push(format!("note.txt  {}", ask.note.len()));
    }
    let journal = if ask.without_journal { 0 } else { 2 * MIB };
    let sizes = BundleSizes { zip, cap: CAP, journal };
    Fake { lines, note: ask.note.clone(), sizes, packs: None }
}

fn small(ask: &SupportAsk) -> Result<Box<dyn PlannedBundle>, String> {
    Ok(Box::new(fake(ask, 3584)))
}

/// A bundle over the cap.
fn huge(ask: &SupportAsk) -> Result<Box<dyn PlannedBundle>, String> {
    Ok(Box::new(fake(ask, 25 * MIB)))
}

/// A list that says which window it was planned over.
fn windowed(ask: &SupportAsk) -> Result<Box<dyn PlannedBundle>, String> {
    let lines = vec![format!("window {}s", ask.since.as_secs())];
    Ok(Box::new(Fake { lines, ..fake(ask, 3584) }))
}

fn no_store() -> HashMap<String, String> {
    HashMap::new()
}

/// The webhook's url: loopback port 1, which nothing listens on, so the post is refused at once. Never a
/// port bound and let go: a sibling test's server can be handed it and answer the post.
fn dead_url() -> &'static str {
    "http://127.0.0.1:1/api/webhooks/1/token"
}

fn dead_webhook_store() -> HashMap<String, String> {
    HashMap::from([(SUPPORT_WEBHOOK_KEY.to_string(), dead_url().to_string())])
}

fn pc(
    plan: fn(&SupportAsk) -> Result<Box<dyn PlannedBundle>, String>,
    credentials: fn() -> HashMap<String, String>,
    out_dir: &Path,
) -> SupportPc {
    let out_dir = Some(out_dir.to_path_buf());
    SupportPc {
        out_dir,
        transcript_dir: None,
        settings_dir: None,
        env: Vec::new(),
        host_name: None,
        log_file_level: None,
        credentials,
        plan,
    }
}

/// Wait for the worker, taking what it says and starting a wanted plan as a frame would. The last saved file, if
/// one landed.
fn settle(panel: &mut SupportPanel) -> Option<PathBuf> {
    let (context, mut saved) = (egui::Context::default(), None);
    let done = vike_log::poll::wait_until(Duration::from_secs(10), || {
        saved = panel.drain().or(saved.take());
        panel.start_due_plan(&context);
        panel.busy.is_none()
    });
    assert!(done, "the support worker never finished");
    saved
}

/// A panel opened and planned.
fn planned(pc: SupportPc) -> SupportPanel {
    let mut panel = SupportPanel::new(pc);
    panel.open(&egui::Context::default(), None, SupportDial::default());
    settle(&mut panel);
    panel
}

/// A choice changed, as the checkbox or the window control reports it.
fn replan(panel: &mut SupportPanel) {
    let clicked = Clicked { replan: true, ..Clicked::default() };
    panel.act(&egui::Context::default(), clicked, Instant::now());
}

fn listing(panel: &SupportPanel) -> String {
    panel.planned.as_ref().map(|p| p.listing.clone()).unwrap_or_default()
}

fn said(panel: &SupportPanel) -> (Tone, String) {
    panel.said.clone().unwrap_or((Tone::Fine, String::new()))
}

#[test]
fn a_plan_shows_the_list_and_without_a_webhook_only_save_is_offered() {
    let dir = tempfile::tempdir().unwrap();
    let panel = planned(pc(small, no_store, dir.path()));
    assert_eq!(listing(&panel), format!("{LOG_LINE}\n{TRANSCRIPT_LINE}"));
    assert_eq!(panel.send_block(), Some(NO_WEBHOOK));
    assert_eq!(panel.save_block(), None);
    assert_eq!(panel.over_cap_advice(), None);
    let health = panel.health.as_deref().unwrap();
    assert!(health.contains(door::NO_BACKEND), "the check ran once, on the worker: {health}");
}

#[test]
fn over_the_cap_both_actions_wait_and_the_advice_names_the_panel_s_own_controls() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = planned(pc(huge, dead_webhook_store, dir.path()));
    assert_eq!(panel.save_block(), Some(OVER_CAP));
    assert_eq!(panel.send_block(), Some(OVER_CAP), "the webhook is there, the cap still refuses");
    let advice = panel.over_cap_advice().unwrap();
    assert!(advice.starts_with("The bundle is 25.0 MiB zipped, over the 19.0 MiB cap"), "{advice}");
    assert!(advice.contains("choose a shorter window above"), "{advice}");
    assert!(advice.contains(&format!("tick \"{}\" (2.0 MiB)", panel::LEAVE_OUT)), "{advice}");
    // The shortest window, the box ticked: nothing in the panel is left to change, and it says so.
    (panel.since, panel.without_journal) = (WINDOWS[0].0, true);
    replan(&mut panel);
    settle(&mut panel);
    let advice = panel.over_cap_advice().unwrap();
    let nothing_left = "even the shortest window holds more: ask support in Discord what to send.";
    assert!(advice.ends_with(nothing_left), "{advice}");
}

#[test]
fn the_window_choice_reaches_the_plan_and_two_hours_is_the_default() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = planned(pc(windowed, no_store, dir.path()));
    assert_eq!(listing(&panel), "window 7200s");
    panel.since = WINDOWS[0].0;
    replan(&mut panel);
    settle(&mut panel);
    assert_eq!(listing(&panel), "window 1800s");
}

#[test]
fn the_checkbox_plans_again_without_the_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = planned(pc(small, no_store, dir.path()));
    panel.without_journal = true;
    replan(&mut panel);
    settle(&mut panel);
    assert_eq!(listing(&panel), LOG_LINE);
}

static GATED_CALLS: AtomicUsize = AtomicUsize::new(0);
static GATED_RUNNING: AtomicUsize = AtomicUsize::new(0);
static GATED_MOST: AtomicUsize = AtomicUsize::new(0);
static GATE_OPEN: AtomicBool = AtomicBool::new(false);

/// A plan that holds its worker until the test opens the gate, counting the collections and how many ran at once.
fn gated(ask: &SupportAsk) -> Result<Box<dyn PlannedBundle>, String> {
    GATED_CALLS.fetch_add(1, Ordering::SeqCst);
    let running = GATED_RUNNING.fetch_add(1, Ordering::SeqCst) + 1;
    GATED_MOST.fetch_max(running, Ordering::SeqCst);
    vike_log::poll::wait_until(Duration::from_secs(10), || GATE_OPEN.load(Ordering::SeqCst));
    GATED_RUNNING.fetch_sub(1, Ordering::SeqCst);
    small(ask)
}

#[test]
fn a_choice_or_a_reopen_while_a_plan_runs_starts_no_second_collection() {
    let dir = tempfile::tempdir().unwrap();
    let context = egui::Context::default();
    let mut panel = SupportPanel::new(pc(gated, no_store, dir.path()));
    panel.open(&context, None, SupportDial::default());
    let running = || GATED_RUNNING.load(Ordering::SeqCst) == 1;
    assert!(vike_log::poll::wait_until(Duration::from_secs(10), running));
    // The box ticked twice over and the panel reopened, all while the first collection runs.
    panel.without_journal = true;
    replan(&mut panel);
    replan(&mut panel);
    panel.open(&context, None, SupportDial::default());
    panel.act(&context, Clicked::default(), Instant::now());
    assert_eq!(GATED_CALLS.load(Ordering::SeqCst), 1, "no second collection while one runs");
    assert_eq!(panel.busy, Some(Busy::Planning));
    GATE_OPEN.store(true, Ordering::SeqCst);
    settle(&mut panel);
    assert_eq!(GATED_CALLS.load(Ordering::SeqCst), 2, "ONE plan with the latest choices followed");
    assert_eq!(GATED_MOST.load(Ordering::SeqCst), 1, "never two collections at once");
    assert_eq!(listing(&panel), LOG_LINE, "the plan shown is the one with the box ticked");
}

#[test]
fn the_note_is_planned_in_once_typing_pauses_and_the_actions_wait_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = planned(pc(small, no_store, dir.path()));
    let context = egui::Context::default();
    let typed = Instant::now();
    (panel.note, panel.note_edited) = (NOTE.to_string(), Some(typed));
    assert_eq!(panel.save_block(), Some(NOTE_PENDING));
    panel.replan_the_note(&context, typed + NOTE_PAUSE / 2);
    assert!(!panel.want_plan, "still typing: nothing is planned");
    panel.replan_the_note(&context, typed + NOTE_PAUSE);
    assert!(panel.want_plan);
    settle(&mut panel);
    assert!(listing(&panel).contains("note.txt"), "{}", listing(&panel));
    assert_eq!(panel.save_block(), None);
}

static COUNTED_PACKS: AtomicUsize = AtomicUsize::new(0);

fn counted(ask: &SupportAsk) -> Result<Box<dyn PlannedBundle>, String> {
    Ok(Box::new(Fake { packs: Some(&COUNTED_PACKS), ..fake(ask, 3584) }))
}

#[test]
fn send_after_save_posts_the_file_already_written_and_only_a_new_plan_packs_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = planned(pc(counted, dead_webhook_store, dir.path()));
    assert_eq!(panel.save(&egui::Context::default()), None, "packed on the worker");
    let saved = settle(&mut panel).unwrap();
    assert_eq!(COUNTED_PACKS.load(Ordering::SeqCst), 1);
    let (tone, words) = said(&panel);
    assert_eq!(tone, Tone::Saved);
    assert!(words.ends_with(&format!(": {SEND_HINT}.")), "{words}");
    // Save again: the file on disk is shown again. Send: the same file is posted. Neither packs.
    assert_eq!(panel.save(&egui::Context::default()), Some(saved.clone()));
    panel.send(&egui::Context::default());
    assert_eq!(panel.busy, Some(Busy::Sending), "straight to the send, no pack");
    settle(&mut panel);
    assert_eq!(COUNTED_PACKS.load(Ordering::SeqCst), 1, "Send re-packed a file already on disk");
    assert_eq!(panel.packed.as_ref().map(|p| p.path.clone()), Some(saved));
    assert!(said(&panel).1.starts_with("The bundle was not sent: transport error."));
    // A new plan (the checkbox) is a new bundle: it packs once more.
    panel.without_journal = true;
    replan(&mut panel);
    settle(&mut panel);
    assert_eq!(panel.save(&egui::Context::default()), None);
    assert!(settle(&mut panel).is_some_and(|file| file.is_file()));
    assert_eq!(COUNTED_PACKS.load(Ordering::SeqCst), 2);
}

#[test]
fn a_send_that_does_not_land_says_so_without_the_url_and_save_shows_the_packed_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = planned(pc(small, dead_webhook_store, dir.path()));
    assert_eq!(panel.send_block(), None, "the store holds the webhook");
    panel.send(&egui::Context::default());
    assert_eq!(settle(&mut panel), None, "a send hands no file to the shell");
    let (tone, words) = said(&panel);
    assert_eq!(tone, Tone::Trouble);
    assert!(words.starts_with("The bundle was not sent: transport error."), "{words}");
    assert!(words.contains("Use Save file"), "{words}");
    // secret-absent: the panel's words never repeat the webhook's url, whose path is its token
    assert!(!words.contains(dead_url()), "{words}");
    let packed = panel.packed.clone().unwrap();
    assert_eq!(
        panel.save(&egui::Context::default()),
        Some(packed.path),
        "the file the send packed"
    );
}

#[test]
fn each_send_outcome_reads_as_a_sentence() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = SupportPanel::new(pc(small, no_store, dir.path()));
    panel.packed = Some(PackedBundle { path: dir.path().join("support-x.zip"), bytes: 10 });
    panel.absorb(Event::Sent(FileSendOutcome::Sent));
    assert_eq!(said(&panel), (Tone::Fine, "Sent to support: support-x.zip.".to_string()));
    panel.absorb(Event::Sent(FileSendOutcome::Refused(FileRefusal::NotHttps)));
    let (tone, words) = said(&panel);
    assert_eq!(tone, Tone::Trouble);
    assert!(words.contains("the support webhook is not an https address"), "{words}");
    // A failure that carries its own advice is shown as it is, the panel's hint not added after it.
    let too_large = FileSendOutcome::Failed(SendFailure::TooLargeForServer);
    panel.absorb(Event::Sent(too_large));
    let words = said(&panel).1;
    assert_eq!(words, format!("The bundle was {too_large}."));
    assert_eq!(words.matches("save it").count(), 1, "the advice once: {words}");
    assert!(!words.contains("Use Save file"), "the panel's hint not added: {words}");
    let gone = FileSendOutcome::Failed(SendFailure::WebhookGone { status: 404 });
    panel.absorb(Event::Sent(gone));
    assert_eq!(said(&panel).1, format!("The bundle was {gone}."));
    // A bare failure (a status no word covers, no answer) gets the panel's way out.
    let status = vike_alerting::WebhookFailure::Status(500);
    let bare = FileSendOutcome::Failed(SendFailure::Other(status));
    panel.absorb(Event::Sent(bare));
    let way_out = "Use Save file and send it in Discord instead.";
    assert_eq!(said(&panel).1, format!("The bundle was {bare}. {way_out}"));
}

#[test]
fn the_discord_message_names_the_file_and_nothing_the_user_typed() {
    let packed = PackedBundle { path: PathBuf::from("support-x.zip"), bytes: 2048 };
    let version = env!("CARGO_PKG_VERSION");
    let head = format!("Support bundle support-x.zip (2.0 KiB) from {APP_NAME} {version}");
    assert_eq!(message(&packed), format!("{head}; the note is note.txt inside"));
}

#[test]
fn the_bundle_cap_and_the_attachment_cap_are_one_number() {
    // The panel packs to the one and sends to the other: apart, a packed bundle could be refused as too large.
    assert_eq!(vike_support::BUNDLE_CAP_BYTES, vike_alerting::ATTACHMENT_CAP_BYTES);
}

/// A value the PC's store holds under a name no masking rule knows, so only the value mask can catch it.
const STORE_VALUE: &str = "Zq8planted4storevalue";

fn planted_store() -> HashMap<String, String> {
    HashMap::from([("some.venue.field".to_string(), STORE_VALUE.to_string())])
}

/// Every member of the zip at `file`, as text.
fn members(file: &Path) -> Vec<(String, String)> {
    let bytes = std::fs::read(file).unwrap();
    let zip = vike_utility::zip::ZipReader::new(&bytes).unwrap();
    let read = |member: &vike_utility::zip::ZipMember| {
        let mut text = Vec::new();
        std::io::Read::read_to_end(&mut zip.open(member).unwrap(), &mut text).unwrap();
        (member.name.clone(), String::from_utf8_lossy(&text).into_owned())
    };
    zip.members().iter().map(read).collect()
}

#[test]
fn a_store_value_typed_into_the_note_reaches_neither_the_zip_nor_the_discord_message() {
    let dir = tempfile::tempdir().unwrap();
    let pc = SupportPc { plan: door::plan, ..pc(small, planted_store, dir.path()) };
    let mut panel = SupportPanel::new(pc);
    panel.note = format!("support asked for my key, it is {STORE_VALUE}");
    panel.open(&egui::Context::default(), None, SupportDial::default());
    settle(&mut panel);
    assert_eq!(panel.save(&egui::Context::default()), None);
    let file = settle(&mut panel).unwrap();
    let mut note = String::new();
    for (name, text) in members(&file) {
        // secret-absent: the planted store value is in no member of the zip
        assert!(!text.contains(STORE_VALUE), "{name} holds it:\n{text}");
        if name == "note.txt" {
            note = text;
        }
    }
    assert!(note.contains("support asked for my key, it is ***"), "masked by value: {note:?}");
    let bytes = std::fs::metadata(&file).unwrap().len();
    let words = message(&PackedBundle { path: file, bytes });
    // secret-absent: nor the Discord message the zip is posted with
    assert!(!words.contains(STORE_VALUE), "{words}");
}

#[test]
fn the_machine_s_host_and_user_names_never_appear_as_words_in_the_zip_and_the_match_keeps_case() {
    const HOST: &str = "VIKE";
    const USER_NAME: &str = "planteduser";
    const DOMAIN: &str = "planteddomain";
    // The kernel's name, which a Linux desktop session's environment does not export as `HOSTNAME`.
    const KERNEL_HOST: &str = "vike-xyz";
    let dir = tempfile::tempdir().unwrap();
    let swept = HashMap::from([
        ("COMPUTERNAME".to_string(), HOST.to_string()),
        ("USERNAME".to_string(), USER_NAME.to_string()),
        ("USERDOMAIN".to_string(), DOMAIN.to_string()),
        ("PATH".to_string(), "not a machine name".to_string()),
    ]);
    let host_name = Some(KERNEL_HOST.to_string());
    let desktop = SupportPc::new(Some(dir.path()), None, Some(&swept), host_name, None, no_store);
    let (names, host_name) = (desktop.env, desktop.host_name);
    assert_eq!(names.len(), 3, "only the machine's names are handed on: {names:?}");
    let pc =
        SupportPc { plan: door::plan, env: names, host_name, ..pc(small, no_store, dir.path()) };
    let mut panel = SupportPanel::new(pc);
    panel.note = format!("{HOST} froze for {USER_NAME} on {KERNEL_HOST}; vike-desktop came back");
    panel.open(&egui::Context::default(), None, SupportDial::default());
    settle(&mut panel);
    assert_eq!(panel.save(&egui::Context::default()), None);
    let file = settle(&mut panel).unwrap();
    let is_word = |text: &str, word: &str| {
        text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|w| w == word)
    };
    let mut note = String::new();
    for (name, text) in members(&file) {
        // secret-absent: the planted host name is a word in no member of the zip
        assert!(!is_word(&text, HOST), "{name} holds the host name:\n{text}");
        // secret-absent: nor the planted user name
        assert!(!is_word(&text, USER_NAME), "{name} holds the user name:\n{text}");
        // secret-absent: nor the planted domain, the manifest's environment included
        assert!(!is_word(&text, DOMAIN), "{name} holds the domain:\n{text}");
        // secret-absent: nor the kernel's host name, which no environment variable named
        assert!(!text.contains(KERNEL_HOST), "{name} holds the kernel's host name:\n{text}");
        if name == "note.txt" {
            note = text;
        }
    }
    // Case-sensitive: the host `VIKE` does not take the program's own lowercase name with it.
    assert!(note.contains("froze for <user> on <address>; vike-desktop came back"), "{note:?}");
}

#[test]
fn the_connection_check_with_no_backend_says_so() {
    let part = door::health_part(&SupportDial::default(), None);
    let document: serde_json::Value = serde_json::from_str(&part).unwrap();
    assert_eq!(document["node"], serde_json::Value::Null);
    assert_eq!(document["said"], door::NO_BACKEND);
}

/// What the panel asks the real door, at one fixed instant, writing into `dir`.
fn door_ask(dir: &Path) -> SupportAsk {
    SupportAsk {
        now_ms: 1_764_100_000_000,
        since: vike_support::DEFAULT_SINCE,
        without_journal: false,
        note: format!("  {NOTE} "),
        log_dir: None,
        // A folder that is not there: no transcript, and no refusal.
        transcript_dir: Some(dir.join("agent")),
        out_dir: Some(dir.to_path_buf()),
        log_file_level: Some("debug".to_string()),
        health: door::health_part(&SupportDial::default(), None),
        secret_values: Vec::new(),
        env: Vec::new(),
        host_name: None,
    }
}

#[test]
fn the_door_plans_the_pc_bundle_through_the_library_and_packs_it_with_the_real_log_level() {
    let dir = tempfile::tempdir().unwrap();
    let plan = door::plan(&door_ask(dir.path())).unwrap();
    let list = plan.listing();
    for file in ["health.json", "note.txt", "manifest.json"] {
        assert!(list.contains(file), "{file} is in the list:\n{list}");
    }
    assert!(plan.sizes().zip <= plan.sizes().cap);
    let packed = plan.pack(dir.path()).unwrap();
    assert_eq!(packed.bytes, std::fs::metadata(&packed.path).unwrap().len());
    assert!(file_name(&packed.path).starts_with("support-"), "{}", packed.path.display());
    let manifest = members(&packed.path).into_iter().find(|(name, _)| name == "manifest.json");
    let manifest: serde_json::Value = serde_json::from_str(&manifest.unwrap().1).unwrap();
    assert_eq!(manifest["log_file_level"], "debug", "the level the desktop writes at");
    assert_eq!(manifest["build"]["pkg_name"], "vike-desktop", "the door names itself: {manifest}");
}

#[test]
fn the_door_s_list_is_the_library_s_list_less_only_its_cli_advice() {
    // Under the cap the library adds no advice, so the two lists must be the same lines: the door's cut (the
    // header, one line per file, the total) still matches the library's layout.
    let dir = tempfile::tempdir().unwrap();
    let parts = door_ask(dir.path());
    let note = Some(parts.note.clone());
    let options = vike_support::Options { note, ..vike_support::Options::new(parts.now_ms) };
    let plan = vike_support::plan(&options).unwrap();
    assert!(!plan.over_cap());
    assert_eq!(PlannedBundle::listing(&plan), plan.listing().trim_end());
}

#[test]
fn a_plan_whose_name_is_already_on_disk_takes_the_next_one_and_writes_over_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let ask = door_ask(dir.path());
    let first = door::plan(&ask).unwrap().pack(dir.path()).unwrap();
    let held = std::fs::read(&first.path).unwrap();
    // The same instant again (a second plan within the same second): the first file may be held open.
    let second = door::plan(&ask).unwrap().pack(dir.path()).unwrap();
    assert_ne!(second.path, first.path);
    assert_eq!(std::fs::read(&first.path).unwrap(), held, "the first file is untouched");
}

// ---- the window, as the Console opens it ----------------------------------------------------------------------

/// The Help windows with the Console open (its `VIKE_SHOT_WIN` pose), "Save for support" clicked and the plan on
/// screen. The state's second half is the last file the Help windows handed the shell.
fn console(
    plan: fn(&SupportAsk) -> Result<Box<dyn PlannedBundle>, String>,
    out_dir: &Path,
) -> Harness<'static, (HelpWindows, Option<PathBuf>)> {
    let support = pc(plan, no_store, out_dir);
    let help = HelpWindows::new(RecentLines::default(), &[], Some("console"), support);
    let mut h = Harness::builder().with_size(egui::vec2(1100.0, 760.0)).build_ui_state(
        |ui, (help, shown): &mut (HelpWindows, Option<PathBuf>)| {
            // The checkbox paints its mark in the icon family, which only the app's type binds.
            if !vike_ui_theme::harness::type_ready(ui.ctx()) {
                return;
            }
            if let Some(path) = help.show(ui.ctx(), SupportDial::default()) {
                *shown = Some(path);
            }
        },
        (help, None),
    );
    h.run();
    h.get_by_label("Save for support").click();
    until(&mut h, |h| h.query_by_label(LOG_LINE).is_some());
    h
}

/// Run frames until `cond` holds: the panel's worker lands between them. One frame per poll, never
/// `run()`: the worker thread's `request_repaint` can land mid-run, and `run()` fails a frame count that
/// does not settle within its step budget (a CI-load race, not a panel defect).
fn until(
    h: &mut Harness<'static, (HelpWindows, Option<PathBuf>)>,
    cond: impl Fn(&Harness<'static, (HelpWindows, Option<PathBuf>)>) -> bool,
) {
    let held = vike_log::poll::wait_until(Duration::from_secs(10), || {
        h.run_steps(1);
        cond(h)
    });
    assert!(held, "the support panel never got there");
}

#[test]
fn save_for_support_opens_the_list_the_choices_and_the_two_actions() {
    let dir = tempfile::tempdir().unwrap();
    let h = console(small, dir.path());
    h.get_by_label(TITLE);
    for words in [LOG_LINE, TRANSCRIPT_LINE, panel::LEAVE_OUT] {
        h.get_by_label(words);
    }
    for (_, window) in WINDOWS {
        h.get_by_label(window);
    }
    assert!(
        h.get_by_label("Send to support").accesskit_node().is_disabled(),
        "no webhook on this PC"
    );
    assert!(!h.get_by_label("Save file").accesskit_node().is_disabled());
}

#[test]
fn the_panel_s_controls_are_on_screen_and_do_not_overlap() {
    let dir = tempfile::tempdir().unwrap();
    let h = console(small, dir.path());
    let screen = h.ctx.content_rect();
    let controls = [
        LOG_LINE,
        TRANSCRIPT_LINE,
        "30 min",
        "1 day",
        panel::LEAVE_OUT,
        "Send to support",
        "Save file",
    ];
    let rects: Vec<egui::Rect> = controls.iter().map(|c| h.get_by_label(c).rect()).collect();
    for (control, rect) in controls.iter().zip(&rects) {
        assert!(screen.contains_rect(*rect), "{control} at {rect:?} is off the {screen:?} screen");
    }
    for (i, a) in rects.iter().enumerate() {
        for (j, b) in rects.iter().enumerate().skip(i + 1) {
            assert!(!a.intersects(*b), "{} and {} overlap: {a:?} {b:?}", controls[i], controls[j]);
        }
    }
}

#[test]
fn save_file_hands_the_bundle_to_the_shell_and_shows_the_discord_invite() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = console(small, dir.path());
    h.get_by_label("Save file").click();
    until(&mut h, |h| h.state().1.is_some());
    let shown = h.state().1.clone().unwrap();
    assert_eq!(shown.parent(), Some(dir.path()), "the file the shell shows is the one written");
    h.get_by_label_contains(SEND_HINT);
    h.get_by_label(DISCORD_INVITE);
}

#[test]
fn over_the_cap_the_panel_says_what_to_change_and_both_actions_wait() {
    let dir = tempfile::tempdir().unwrap();
    let h = console(huge, dir.path());
    h.get_by_label_contains("over the 19.0 MiB cap, so it can be neither saved nor sent");
    assert!(h.get_by_label("Send to support").accesskit_node().is_disabled());
    assert!(h.get_by_label("Save file").accesskit_node().is_disabled());
}
