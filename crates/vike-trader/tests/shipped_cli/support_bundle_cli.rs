//! `vike-trader support bundle` over the shipped binary (decision 0306, step 4). The server's journald slice comes
//! from a fake planted first on the binary's `PATH`, and its supervisor status from planted state files; both
//! say why when there is nothing to take. A SERVER-shaped project (a
//! `config.journal_dir` row) bundles its journal, every program's logs, `processes.txt` and the three parts made
//! in-process (`config_show.json`, `config_check.json`, `health.json`, the last one a FAIL document when the node
//! does not answer); a PC-shaped one bundles no journal and no processes; neither lets a planted secret, a planted
//! credential-store VALUE (bare, with no name in front of it) or a planted address through; over the cap nothing is
//! written and the list says what to leave out.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Output};

use crate::common;

/// Every planted string; none may reach a bundle that masks addresses.
const PLANTED: [&str; 7] = [
    "PLANTEDSECRET",
    "plantedstorevalue",
    "203.0.113.7",
    "198.51.100.20",
    "<host>",
    "api.example.com",
    ACCOUNT_ID,
];

/// The venue account a parked handshake answer names: no shape catches it, only the door's account read.
const ACCOUNT_ID: &str = "DEMO9plantedAcct";

/// The two values [`Project::new`] stores: a deployment credential and a hub key. No name rule and no shape
/// catches either bare, so only the store's own values can mask them.
const STORE_VALUES: [&str; 2] = ["plantedstorevalueone", "plantedstorevaluetwo"];

/// A throwaway `<project>` with its settings database.
struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    /// A project whose box holds a device key (so `health.json` really dials), a deployment credential
    /// and a hub key, each holding one of [`STORE_VALUES`].
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("settings")).unwrap();
        let project = Project { dir };
        common::seed_device(&project.settings(), "support-bundle-fixture");
        let [hub_key, _] = vike_venues::credential_keys::gatewayhub_key_pair();
        for (table, name, value) in [
            (vike_secrets::StoreTable::Credential, "ACME_PAGER_TOKEN", STORE_VALUES[0]),
            (vike_secrets::StoreTable::HubKey, hub_key, STORE_VALUES[1]),
        ] {
            vike_secrets::save_credentials_to_store_unjournalled(
                &project.settings(),
                table,
                &[(name.to_string(), value.to_string())],
                vike_secrets::CredentialUpsertIntent::Add,
            )
            .expect("plant a store value");
        }
        vike_secrets::account_confirmation::park(
            Some(&project.settings().join("state")),
            vike_secrets::account_confirmation::AccountRowConfirmation {
                venue: "dukascopy".to_string(),
                key_prefix: "DUKASCOPY_DEMO1_".to_string(),
                label: None,
                tier: None,
                handshake_account_id: ACCOUNT_ID.to_string(),
                observed_row: None,
                observed_book: None,
                at_ms: vike_model::now_ms(),
            },
        )
        .expect("park a handshake answer");
        project
    }

    fn settings(&self) -> PathBuf {
        self.dir.path().join("settings")
    }

    fn logs(&self) -> PathBuf {
        self.settings().join("state").join("logs")
    }

    fn out(&self) -> PathBuf {
        self.dir.path().join("out")
    }

    /// Where the fake tools a server's bundle runs are planted; first on the binary's `PATH`, so no case
    /// reads this box's own journal.
    fn tools(&self) -> PathBuf {
        self.dir.path().join("fake-tools")
    }

    /// The shipped binary in this project, with a planted secret and planted addresses in its environment
    /// and [`Self::tools`] first on its `PATH`.
    fn cli(&self, args: &[&str]) -> Output {
        // A fixed tail where `timeout` and `sh` live, not the inherited PATH: reading that would be a
        // process-environment read the settings registry counts.
        let path =
            std::env::join_paths([self.tools(), "/usr/bin".into(), "/bin".into()]).expect("a PATH");
        Command::new(env!("CARGO_BIN_EXE_vike-trader"))
            .args(args)
            .env("PATH", path)
            .env("VIKE_SETTINGS_DIR", self.settings())
            .env("VIKE_USER_DATA_DIR", self.dir.path().join("user_data"))
            .env("ACME_LIVE_API_SECRET", "PLANTEDSECRETENV")
            .env("SSH_CONNECTION", "203.0.113.7 5555 <host> 22")
            // As an ssh, systemd or cron run: bash's `HOSTNAME` is a shell variable, never exported.
            .env_remove("HOSTNAME")
            .env_remove("VIKE_MAX_ORDER_NOTIONAL")
            .env_remove("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL")
            .env_remove("VIKE_TRADEHUB_OBSERVE_KEY")
            .env_remove("VIKE_TRADEHUB_CONTROL_KEY")
            .output()
            .unwrap_or_else(|e| panic!("run vike-trader {args:?}: {e}"))
    }

    /// `config set KEY VALUE`, which must succeed.
    fn set(&self, key: &str, value: &str) {
        let out = self.cli(&["config", "set", key, value]);
        assert!(out.status.success(), "config set {key}: {}", text(&out.stderr));
    }

    /// A server: a journal directory named by its row, holding one segment, a node and a datahub that do
    /// not answer (a closed port on this box, never a real hub), a fake `journalctl` on the `PATH` and, when
    /// `supervised`, the supervisor's files `vikectl status` prints ([`SUPERVISOR_STATE`], one sidecar's
    /// state, `bin/.built-from`).
    ///
    /// The fake is planted FIRST: the three `config set` runs below pass before the bundle execs it, so
    /// no other thread's forked child can still hold its write descriptor (`ETXTBSY`,
    /// `vike_trader::test_support::plant_engine`'s doc).
    fn server(&self, segment: &[u8], journalctl: &str, supervised: bool) -> PathBuf {
        #[cfg(unix)]
        {
            std::fs::create_dir_all(self.tools()).unwrap();
            vike_trader::test_support::plant_engine(&self.tools(), "journalctl", journalctl);
        }
        #[cfg(not(unix))]
        let _ = journalctl;
        if supervised {
            let state = self.settings().join("state");
            std::fs::create_dir_all(state.join("sidecars")).unwrap();
            std::fs::write(state.join("supervisor.state"), SUPERVISOR_STATE).unwrap();
            std::fs::write(
                state.join("sidecars").join("jforex.state"),
                "b00t parked 41 1764150000\n",
            )
            .unwrap();
            let bin = self.dir.path().join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join(".built-from"), "built from 1a2b3c4d5e\n").unwrap();
        }
        let journal = self.dir.path().join("journal");
        std::fs::create_dir_all(&journal).unwrap();
        std::fs::write(journal.join("journal-00000001.vjl"), segment).unwrap();
        self.set("config.journal_dir", journal.to_str().unwrap());
        self.set("config.node_addr", "127.0.0.1:1");
        self.set("config.datahub_addr", "127.0.0.1:1");
        journal
    }

    /// A program's log file for today, one line inside the window carrying planted secrets, the store's values
    /// bare and planted addresses.
    fn plant_log(&self, prefix: &str) -> String {
        std::fs::create_dir_all(self.logs()).unwrap();
        let at = vike_model::now_ms() - 10 * 60_000;
        let name = format!("{prefix}.{}", vike_model::time::epoch_ms_to_utc_date(at));
        let line = format!(
            "{{\"timestamp\":\"{}\",\"level\":\"INFO\",\"fields\":{{\"message\":\"order sent \
             ACME_LIVE_API_SECRET=PLANTEDSECRETLOG peer 203.0.113.7:7001 via api.example.com:8443 \
             signed with {} and {} for {ACCOUNT_ID}\"}},\"target\":\"vike_tradehub\"}}\n",
            vike_model::time::epoch_ms_to_utc_timestamp_ms(at),
            STORE_VALUES[0],
            STORE_VALUES[1],
        );
        std::fs::write(self.logs().join(&name), line).unwrap();
        name
    }
}

/// A `journalctl` that answers like the real one, this box's own host name in each line's host column:
/// the user unit's line, and the system units' lines with an IBKR gateway unit's (and its continuation)
/// among them.
const JOURNALCTL: &str = "#!/bin/sh\n\
echo \"fake journalctl $*\"\n\
h=$(cat /proc/sys/kernel/hostname)\n\
case \" $* \" in\n\
  *' --user '*) echo \"2026-11-26T10:00:00+0000 $h vike-tradehub[7]: Out of memory: killed, peer 203.0.113.7:7001\" ;;\n\
  *) echo \"Thu 2026-11-26 10:00:01 UTC $h vike-datahub.service[8]: restarted\"\n\
     echo 'Thu 2026-11-26 10:00:02 UTC box vike-ibkr-gateway.service[9]: IBKRLOGINPLANTED'\n\
     echo '    IBKRCONTINUATIONPLANTED' ;;\n\
esac\n";

/// A `journalctl` on a box whose journal this user cannot read.
const JOURNALCTL_REFUSES: &str = "#!/bin/sh\necho 'No journal files were found.' >&2\nexit 1\n";

/// The supervisor's state file, naming a daemon parked, with a planted address.
const SUPERVISOR_STATE: &str =
    "tradehub running 14\ndatahub parked 78: refused its start, peer 198.51.100.20\n";

/// This box's host name as the kernel reports it: the one the fake [`JOURNALCTL`] prints and no environment
/// of [`Project::cli`] names. `None` where there is no `/proc`, or for a name the mask leaves (shorter than
/// four characters, or `vike`), said loudly.
fn kernel_host_name() -> Option<String> {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?.trim().to_string();
    if host.len() < 4 || host == "vike" {
        eprintln!("SKIP the host-name check: the host {host:?} is not a name the bundle masks");
        return None;
    }
    Some(host)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `support bundle --json` in `project`, which must succeed: its one stdout object and the zip's members.
fn bundle(project: &Project) -> (serde_json::Value, BTreeMap<String, String>) {
    let out = project.cli(&[
        "support",
        "bundle",
        "--json",
        "--out",
        project.out().to_str().unwrap(),
        "--note",
        "it stopped at 9:00, my box is 198.51.100.20, my key plantedstorevalueone",
    ]);
    assert!(out.status.success(), "support bundle: {}", text(&out.stderr));
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("stdout is one JSON object ({e}): {}", text(&out.stdout)));
    let stderr = text(&out.stderr);
    assert!(stderr.contains("manifest.json"), "the list goes to stderr first: {stderr}");
    assert!(stderr.contains("https://discord.gg/CYCKqRbPW"), "the hint names the invite: {stderr}");
    let path = PathBuf::from(doc["path"].as_str().expect("a path"));
    assert!(path.starts_with(project.out()), "{path:?}");
    let zip = std::fs::read(&path).expect("the zip is written");
    assert_eq!(doc["bytes"].as_u64(), Some(zip.len() as u64), "its size is the file's");
    let reader = vike_utility::zip::ZipReader::new(&zip).expect("the zip opens");
    let members: BTreeMap<String, String> = reader
        .members()
        .iter()
        .map(|m| {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut reader.open(m).expect("a member opens"), &mut bytes)
                .expect("a member reads");
            (m.name.clone(), text(&bytes))
        })
        .collect();
    let mut listed: Vec<&str> =
        doc["files"].as_array().expect("files").iter().filter_map(|f| f["name"].as_str()).collect();
    listed.sort_unstable();
    assert_eq!(
        listed,
        members.keys().map(String::as_str).collect::<Vec<_>>(),
        "files lists the zip"
    );
    let host = kernel_host_name();
    for (name, body) in &members {
        for planted in PLANTED.into_iter().chain(host.as_deref()) {
            assert!(!body.contains(planted), "{name}: {planted} reached the bundle:\n{body}");
        }
    }
    (doc, members)
}

/// THE SERVER: the journal, the hub's log (masked), this CLI's own log, `processes.txt`, the note, and the
/// three in-process parts, `health.json` being the FAIL document of a node that does not answer, never a failed
/// bundle.
#[test]
fn a_server_bundles_its_journal_logs_processes_and_parts_with_nothing_planted_in_it() {
    let project = Project::new();
    project.server(b"not-a-real-journal-segment", JOURNALCTL, true);
    let hub_log = project.plant_log("vike-tradehub");
    let (_, members) = bundle(&project);

    for want in [
        "journal/journal-00000001.vjl".to_string(),
        format!("logs/{hub_log}"),
        "processes.txt".to_string(),
        "note.txt".to_string(),
        "config_show.json".to_string(),
        "config_check.json".to_string(),
        "health.json".to_string(),
        "journal_slice.txt".to_string(),
        "vikectl_status.txt".to_string(),
        "manifest.json".to_string(),
    ] {
        assert!(members.contains_key(&want), "{want} is missing: {:?}", members.keys());
    }
    // `#[cfg(unix)]`: the fakes are planted on unix alone (a `#!` script).
    #[cfg(unix)]
    {
        let journal = &members["journal_slice.txt"];
        for want in [
            "fake journalctl --user -u vike.service -o short-iso --since @",
            "Out of memory: killed",
            "fake journalctl -u vike-* -o with-unit --since @",
            "vike-datahub.service[8]: restarted",
            "2 line(s) of the IBKR gateway units left out",
        ] {
            assert!(journal.contains(want), "{want:?} is not in the journal slice:\n{journal}");
        }
        for gone in ["IBKRLOGINPLANTED", "IBKRCONTINUATIONPLANTED"] {
            assert!(!journal.contains(gone), "an IBKR gateway unit's line is in it:\n{journal}");
        }
        // The host column the fake printed, masked from the kernel's name with no `HOSTNAME` exported.
        if kernel_host_name().is_some() {
            let masked = "+0000 <address> vike-tradehub[7]: Out of memory";
            assert!(journal.contains(masked), "{journal}");
        }
    }
    // The supervisor's files, read rather than by spawning `vikectl` (a vike tool).
    let status = &members["vikectl_status.txt"];
    for want in [
        "== settings/state/supervisor.state\ntradehub running 14\n",
        "== settings/state/sidecars/jforex.state\nb00t parked 41 1764150000\n",
        "== bin/.built-from\nbuilt from 1a2b3c4d5e\n",
    ] {
        assert!(status.contains(want), "{want:?} is not in the status:\n{status}");
    }
    assert!(
        members.keys().any(|n| n.starts_with("logs/vike-trader")),
        "this CLI's own log is taken: {:?}",
        members.keys()
    );
    let hub = &members[&format!("logs/{hub_log}")];
    assert!(hub.contains("ACME_LIVE_API_SECRET=<redacted>"), "{hub}");
    assert!(hub.contains("signed with *** and ***"), "the store's values, masked by value: {hub}");
    let raw = std::fs::read_to_string(project.logs().join(&hub_log)).unwrap();
    assert!(STORE_VALUES.iter().all(|v| raw.contains(v)), "the planted log holds them bare: {raw}");
    let health: serde_json::Value = serde_json::from_str(&members["health.json"]).expect("JSON");
    assert_eq!(health["verdict"], "FAIL", "a node that does not answer is a FAIL row: {health}");
    let check: serde_json::Value = serde_json::from_str(&members["config_check.json"]).unwrap();
    assert!(check["findings"].is_array(), "{check}");
    let show: serde_json::Value = serde_json::from_str(&members["config_show.json"]).unwrap();
    assert!(show.is_object() && show.get("not_collected").is_none(), "{show}");
    let manifest: serde_json::Value = serde_json::from_str(&members["manifest.json"]).unwrap();
    assert_eq!(manifest["build"]["pkg_name"], "vike-trader", "the door names itself: {manifest}");
}

/// THE PC: no journal row, so no journal and no processes; its own logs (the GUI's) and the parts, and
/// `health.json` says why it holds no verdict (this box names no node).
#[test]
fn a_pc_bundles_its_logs_and_parts_and_no_journal() {
    let project = Project::new();
    let gui_log = project.plant_log("vike-app");
    let (_, members) = bundle(&project);

    assert!(members.contains_key(&format!("logs/{gui_log}")), "{:?}", members.keys());
    for part in ["config_show.json", "config_check.json", "health.json", "manifest.json"] {
        assert!(members.contains_key(part), "{part}: {:?}", members.keys());
    }
    assert!(
        members.keys().all(|n| {
            !n.starts_with("journal/")
                && !["processes.txt", "journal_slice.txt", "vikectl_status.txt"]
                    .contains(&n.as_str())
        }),
        "a PC has no journal, no processes list, no journald slice and no vikectl: {:?}",
        members.keys()
    );
    let health: serde_json::Value = serde_json::from_str(&members["health.json"]).expect("JSON");
    assert!(health["not_collected"].is_string(), "{health}");
}

/// A SERVER WITH NOTHING TO TAKE: a journal this user may not read and no supervisor's files still bundle,
/// each part saying why in its own words.
#[cfg(unix)]
#[test]
fn a_server_whose_journal_and_supervisor_are_unavailable_says_why_and_still_bundles() {
    let project = Project::new();
    project.server(b"not-a-real-journal-segment", JOURNALCTL_REFUSES, false);
    let (_, members) = bundle(&project);

    let journal = &members["journal_slice.txt"];
    assert!(
        journal.contains("No journal files were found.") && journal.contains("(it exited 1)"),
        "{journal}"
    );
    let status = &members["vikectl_status.txt"];
    for file in ["settings/state/supervisor.state", "bin/.built-from"] {
        assert!(status.contains(&format!("== {file}\nabsent (")), "{file}: {status}");
    }
    assert!(!status.contains("sidecars/"), "no sidecar state, no section: {status}");
}

/// OVER THE CAP: the list is printed, says what to leave out, and NOTHING is written; the exit is the refused
/// rung.
#[test]
fn over_the_cap_the_bundle_is_refused_with_advice_and_nothing_is_written() {
    let project = Project::new();
    // 20 MiB that deflate cannot shrink (xorshift), past the 19 MiB cap.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let segment: Vec<u8> = (0..20 * 1024 * 1024 / 8)
        .flat_map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()
        })
        .collect();
    project.server(&segment, JOURNALCTL, false);
    let out = project.cli(&["support", "bundle", "--out", project.out().to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(4), "the refused rung: {}", text(&out.stderr));
    let listing = text(&out.stdout);
    assert!(
        listing.contains("journal/journal-00000001.vjl") && listing.contains("--without journal"),
        "the list, and what to leave out: {listing}"
    );
    assert!(text(&out.stderr).contains("not written"), "{}", text(&out.stderr));
    let written = std::fs::read_dir(project.out())
        .map(|d| d.filter_map(Result::ok).map(|e| e.file_name()).collect::<Vec<_>>())
        .unwrap_or_default();
    assert!(written.is_empty(), "nothing is written: {written:?}");
}
