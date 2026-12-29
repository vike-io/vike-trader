//! End-to-end tests for `vike-trader backend`, driving the SHIPPED binary (`CARGO_BIN_EXE_vike-trader`).
//!
//! The unit tests beside the module cover the grammar, the pure renderers and the key mint. These
//! cover the two things that matter to an operator and that no unit test can see: **what actually
//! lands on disk**, and **what reaches the two streams**.
//!
//! ⚠ **Every invocation points `VIKE_SETTINGS_DIR` at the case's own temp directory**, on the CHILD
//! through `Command::env` — never `std::env::set_var`, which is unsafe under threads and would leak
//! across this binary's parallel cases. Without it a run on a developer box resolves the REPO's
//! settings directory and this suite would MINT KEYS INTO A REAL CREDENTIAL STORE. That is isolation
//! and a safety property, and here it is the second more than the first.
//!
//! `Stdio::null()` on stdin keeps every case that does not deliberately feed stdin from blocking.
//!
//! # What is deliberately NOT covered here
//!
//! `connect`'s tunnel and its verification round trip. Raising an ssh forward needs a reachable host
//! and an accepted key, and the round trip needs a running node — `tests/shipped_cli/trade_hub_e2e.rs` is where
//! this crate stands a real loopback daemon up, and pairing that harness with an ssh dependency
//! would make a credential-writing suite depend on the developer's own ssh configuration. What IS
//! covered is everything before and after the network: the refusals, the store writes, the settings
//! writes and the streams.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_vike-trader");

/// An address nothing answers on: port 1 on loopback refuses at once.
const DEAD_ADDRESS: &str = "127.0.0.1:1";

/// **The equality assertion `vike_venues::credential_keys::PLATFORM_KEYS` owes for the datahub's
/// STRATEGY-LANE key** (`PLATFORM_KEYS[9]`, wave 2), the one live name a server crate spells too.
///
/// `vike_hub_protocol::auth::DATAHUB_TRADE_KEY_ENV` is its reference spelling (a second copy, `concat!`-split
/// for the registry-harvest reason both tables give): adding a copy without its equality assertion re-opens
/// the gap the table exists to close, so this holds the two equal, BY INDEX. It lives HERE because `vike-trader`
/// sees both crates. The symptom of the drift it prevents is an endless `bad mac` at the daemon, with every
/// test green. `[5]`..`[8]` (the gatewayhub's keys) have no second spelling in any server crate, so no
/// assertion is owed for them: the table's own test anchors which strings they are; `[0]`..`[4]` are the
/// names decision 0288 retired, read by nothing, so no spelling of theirs can drift.
#[test]
fn the_platform_key_table_carries_the_datahub_strategy_lane_keys_spelling() {
    let table = vike_venues::credential_keys::PLATFORM_KEYS;
    assert_eq!(
        table[9],
        vike_hub_protocol::auth::DATAHUB_TRADE_KEY_ENV,
        "strategy lane, and IN ORDER"
    );
    assert_eq!(vike_venues::credential_keys::datahub_trade_key(), table[9]);
    assert!(vike_venues::credential_keys::is_platform_key(
        vike_hub_protocol::auth::DATAHUB_TRADE_KEY_ENV
    ));
    // ⚠ A different credential from every other name: a copy-paste that repeated another key here
    // would let that key open the lane.
    assert!(table[..9].iter().all(|name| *name != table[9]), "{table:?}");
}

/// A project directory laid out the way the loader expects: `<project>/settings/`, with a store in
/// it unless a case says otherwise.
///
/// ⚠ **A BOUND `tempfile::TempDir`, not `<system-temp>/vike-trader-node-<tag>-<pid>`.** A
/// fixed-tag-plus-pid directory in the shared system temp root is unique enough on one box and
/// OWNED by nobody: the `Drop` impl that stood here cleaned up on the ordinary path, but a SIGKILL,
/// an OOM or a Ctrl-C — all of which the CI box has seen — leaves it there forever, `/tmp` being 1777
/// sticky. The verdict flip is at the RECEIVING end: given a foreign-owned leftover of the same
/// name, the old `remove_dir_all` failed `EACCES` and `let _ =` swallowed it, `create_dir_all`
/// returned **Ok** because the directory already existed, and the first store write then panicked
/// `PermissionDenied` naming a `/tmp` path and no property of any test. A `TempDir` claims its name
/// `O_EXCL` and removes it on the panic path too.
struct Case {
    /// BOUND, so its `Drop` removes the tree even on the panic path.
    root: tempfile::TempDir,
}

impl Case {
    fn new(tag: &str) -> Self {
        // The tag survives as the directory's PREFIX — what makes a leftover from a kill signal
        // (which no `Drop` can answer) attributable to a case rather than anonymous.
        let root = tempfile::Builder::new()
            .prefix(&format!("vike-trader-node-{tag}-"))
            .tempdir()
            .expect("tempdir");
        std::fs::create_dir_all(root.path().join("settings")).unwrap();
        let case = Case { root };
        // ⚠ **A settings write REFUSES with no database at all** (`docs/decisions/0086`:
        // `vike_secrets::write_setting_row_in`'s `RowWriteError::NoDatabase` — the primitive never
        // CREATES the store, an open question the record itself leaves unanswered). `backend
        // mint-missing` writes `config.tradehub_addr`, so every case here needs a (possibly EMPTY)
        // settings database already present, exactly as a real box would after `vike-trader secrets
        // init` — which is a PREREQUISITE for `backend mint-missing` on a fresh box. Cases proving an EARLIER refusal (the absent
        // hub-key store, which is checked before this write is ever reached) are unaffected either
        // way.
        vike_secrets::plant_settings_rows(
            &case.settings(),
            &vike_secrets::StoredSettings { settings: vec![], ..Default::default() },
        )
        .expect("a fresh settings database plants");
        // ⚠ `plant_settings_rows` is a `test-support` fixture, not the production writer, and
        // creates the database with the PLATFORM DEFAULT mode (loose on a the build runner umask) —
        // unlike `vike_secrets::db`'s own creation path, which stamps 0600 explicitly. Left alone,
        // every case here would trip the box's own PLAINTEXT-and-readable-beyond-its-owner
        // permission warning on every run, which is a fixture defect this file must not paper over
        // by loosening the `--help` case's "no diagnostic on stdout/stderr" assertion instead.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let db = vike_secrets::db_path_in(&case.settings());
            if db.is_file() {
                std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600))
                    .expect("chmod the planted database");
            }
        }
        case
    }

    /// `<project>` — the directory `settings/` sits in, and the one the binary derives every other
    /// project-relative path from.
    fn project(&self) -> &std::path::Path {
        self.root.path()
    }

    fn settings(&self) -> PathBuf {
        self.project().join("settings")
    }

    /// Write [`SAMPLE`]'s unrelated VENUE credentials into the settings database's `credential`
    /// table, through the production writer's record-less body
    /// (`vike_secrets::save_credentials_to_store_unjournalled`, so the seed writes no ledger line
    /// the journal assertions below would have to discount) — so every preservation claim below
    /// has something to
    /// preserve, in the table the `backend` verbs must NOT write (`docs/decisions/0051`: hub keys
    /// are their own table, the venue credentials another).
    fn seed_sample(&self) {
        let rows: Vec<(String, String)> =
            SAMPLE.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        vike_secrets::save_credentials_to_store_unjournalled(
            &self.settings(),
            vike_secrets::StoreTable::Credential,
            &rows,
            vike_secrets::CredentialUpsertIntent::Add,
        )
        .expect("seed the sample venue credentials");
    }

    /// Aim `config.datahub_addr` at `addr` and `config.backtest_addr` at [`DEAD_ADDRESS`]: `status` asks
    /// every hub, and a the CI box lane has a real one on each default address.
    fn aim_datahub_at(&self, addr: &str) {
        self.aim(&[("datahub_addr", addr), ("backtest_addr", DEAD_ADDRESS)]);
    }

    /// Plant exactly these `config` rows, each `(key, address)`: the whole table is replaced.
    fn aim(&self, rows: &[(&str, &str)]) {
        let settings = rows
            .iter()
            .map(|(key, addr)| vike_secrets::SettingRow {
                section: "config".to_string(),
                key: (*key).to_string(),
                value: format!("\"{addr}\""),
            })
            .collect();
        vike_secrets::plant_settings_rows(
            &self.settings(),
            &vike_secrets::StoredSettings { settings, ..Default::default() },
        )
        .expect("plant the config rows");
    }

    /// The VENUE credential table as a map — what a `backend` verb must leave untouched.
    fn venue_credentials(&self) -> std::collections::HashMap<String, String> {
        self.store().read_all().map(|r| r.secrets.into_map()).unwrap_or_default()
    }

    /// The `hub_key` table as a map — every name it holds.
    fn hub_keys(&self) -> std::collections::HashMap<String, String> {
        self.store().hub_keys(|_| true).map(|r| r.secrets.into_map()).unwrap_or_default()
    }

    /// The scratch project's store, read under the full scope — the handle every read above takes.
    fn store(&self) -> vike_secrets::CredentialStore {
        vike_secrets::CredentialStore::open(
            Some(vike_secrets::StoreLocation::new(self.settings())),
            vike_secrets::CredentialScope::Full,
        )
    }

    /// One settings row's value, dotted-key spelled (`"config.tradehub_addr"`) — the row-native
    /// replacement for reading a settings FILE back (`docs/decisions/0086`). `None` when no such
    /// row exists, whether because nothing wrote it or because there is no database at all.
    fn read_setting(&self, key: &str) -> Option<String> {
        let (section, leaf) = key.split_once('.')?;
        let rows = vike_secrets::read_settings_in(&self.settings()).ok()?;
        rows.rows()?
            .settings
            .iter()
            .find(|r| r.section == section && r.key == leaf)
            .map(|r| r.value.clone())
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_stdin(args, None)
    }

    fn run_with_stdin(&self, args: &[&str], input: Option<&str>) -> Output {
        let mut cmd = Command::new(BIN);
        cmd.arg("backend")
            .args(args)
            .env("VIKE_SETTINGS_DIR", self.settings())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match input {
            None => {
                cmd.stdin(Stdio::null());
                cmd.output().expect("the vike-trader binary must run")
            }
            Some(text) => {
                use std::io::Write;
                cmd.stdin(Stdio::piped());
                let mut child = cmd.spawn().expect("the vike-trader binary must run");
                child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
                child.wait_with_output().expect("the child must finish")
            }
        }
    }

    /// One key's value out of the `hub_key` table, for the "the printed id IS this key's id"
    /// assertions — read back through the same resolver production code uses. ⚠ It never reaches
    /// an assertion MESSAGE — a failing test must not print a credential into CI's log any more
    /// than the command may.
    fn stored(&self, key: &str) -> Option<String> {
        self.hub_keys().get(key).cloned()
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// **The POSITIVE proof for [`Case`]**, because a green run of the cases below proves neither half:
/// they pass with the old fixture too, on every box where nobody has yet left a leftover of the
/// same name or dropped a `/tmp/vike.toml`.
///
/// Half one — the PROJECT this fixture resolves is its own root, asserted behaviourally:
/// `vike_config::load`'s layer 0 stats `<settings-dir>/../vike.toml` and refuses hard on anything
/// but `NotFound`, so planting that file inside THIS case's root must be what the shipped binary
/// refuses, naming the planted path.
///
/// Half two — OWNERSHIP: dropping the handle removes the tree, which is the property the old `Drop`
/// impl also had on the PASSING path and did not have on the killed one.
#[test]
fn the_case_fixture_is_owned_and_its_project_is_its_own_tempdir() {
    let project;
    {
        let c = Case::new("hermetic");
        project = c.project().to_path_buf();
        assert_eq!(
            c.settings().parent(),
            Some(project.as_path()),
            "the project the binary infers must be this case's own TempDir"
        );
        c.aim_datahub_at(DEAD_ADDRESS);
        // The control: with nothing planted the probe finds nothing and says nothing about it.
        assert!(
            !stderr(&c.run(&["status"])).contains("vike.toml"),
            "an unplanted case must not be refused for a file nobody wrote"
        );

        let planted = project.join("vike.toml");
        std::fs::write(&planted, "").expect("plant the refused file");
        let out = c.run(&["status"]);
        assert!(!out.status.success(), "a `vike.toml` beside the settings directory is refused");
        let err = stderr(&out);
        assert!(
            err.contains(&planted.display().to_string()),
            "the refusal must name the file this case planted — that is what proves the probe \
             resolved inside this case's own TempDir: {err}"
        );
    }
    assert!(
        !project.exists(),
        "the fixture must remove itself when it goes out of scope: {} survived",
        project.display()
    );
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Unrelated venue credentials, so every preservation claim below has something to preserve.
const SAMPLE: [(&str, &str); 2] =
    [("BINANCE_LIVE_API_KEY", "key-abcd1234"), ("BINANCE_LIVE_API_SECRET", "sup3r-s3cr3t")];

/// The sample, as the map [`Case::venue_credentials`] must still read back.
fn sample_map() -> std::collections::HashMap<String, String> {
    SAMPLE.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The verb is registered: it reaches the dispatcher, prints its own usage to STDOUT, and succeeds.
///
/// A non-zero `--help` breaks `set -e` and every packaging smoke test, and a unit test of the parser
/// cannot see either the status or the stream — which is the whole reason this crate has
/// `tests/cli_verbs/help_cli.rs`.
#[test]
fn backend_is_a_registered_verb_whose_help_is_a_success_on_stdout() {
    let c = Case::new("help");
    let out = c.run(&["--help"]);
    assert!(out.status.success(), "--help must succeed: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("mint-missing") && text.contains("connect"), "{text}");
    assert!(text.contains("DAEMON's box") && text.contains("CLIENT's box"), "{text}");
    assert!(stderr(&out).is_empty(), "help is not a diagnostic: {}", stderr(&out));

    // …and the dispatcher's own command list carries it, which is what a user reads first.
    let top = Command::new(BIN)
        .arg("--help")
        .env("VIKE_SETTINGS_DIR", c.settings())
        .stdin(Stdio::null())
        .output()
        .expect("the vike-trader binary must run");
    assert!(
        String::from_utf8_lossy(&top.stdout).contains("backend"),
        "the command list omits `backend`"
    );
}

/// The write is JOURNALLED, with key NAMES and no value — the fourth question
/// `crates/vike-ops/tests/settings_secrets/credential_writer_gate/gates.rs`'s `GROWTH_GUIDANCE` asks of every credential
/// writer, asserted against the ledger this run actually appended to.
#[test]
fn the_mint_is_journalled_with_names_and_no_value() {
    let c = Case::new("journal");
    c.seed_sample();
    assert!(c.run(&["mint-missing"]).status.success());
    let [observe_name, control_name] = vike_venues::credential_keys::gatewayhub_key_pair();

    let dir = c.settings().join("state");
    let mut found = String::new();
    let mut stack = vec![dir];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(t) = std::fs::read_to_string(&p) {
                found.push_str(&t);
            }
        }
    }
    assert!(found.contains("credential_write"), "no credential_write record: {found}");
    assert!(found.contains(observe_name) && found.contains(control_name), "{found}");
    let observe = c.stored(observe_name).unwrap();
    assert!(!found.contains(observe.as_str()), "A KEY REACHED THE CHANGE JOURNAL");
    // …and the settings edits are in the same ledger, which is what makes an after-the-fact "who
    // opened this node's socket" answerable at all.
    assert!(found.contains("set_setting"), "{found}");
}

/// **A key may not be given on the command line, on any verb here.**
#[test]
fn a_key_never_goes_on_the_command_line() {
    let c = Case::new("argv");
    c.seed_sample();

    // `mint-missing` takes no value at all: a stray argument is an unknown option, not a key.
    let out = c.run(&["mint-missing", "deadbeef"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("unknown option"), "{}", stderr(&out));

    // `connect`'s ONE positional is the HOST; a second argument is refused, and the refusal says no
    // key goes there.
    let out = c.run(&["connect", "the CI box", "deadbeef"]);
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(err.contains("ONE host"), "{err}");
    assert!(err.contains("never goes on the command line"), "{err}");
}

/// `connect` on a box that holds no device key and registers none is refused before it records
/// anything (decision 0288: nothing else signs). And the `config.node_addr` that `connect` records is the
/// middle rung of every `--node` (variant A, P4 #13): with no flag and no row `trade status` and `trade
/// health` are refused on the usage rung naming `vike-trader backend connect`, and with the row they dial it,
/// so what refuses them on this keyless box is the device key, for that address.
#[test]
fn a_stored_dial_address_is_the_node_a_trade_verb_dials_without_the_flag() {
    let c = Case::new("node-required");
    c.seed_sample();
    let out = c.run(&["connect", "127.0.0.1", "--port", "1", "--no-tunnel"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("holds no device key"), "{}", stderr(&out));
    assert_eq!(c.read_setting("config.node_addr"), None, "a refused connect recorded an address");
    let trade = |verb: &str| {
        Command::new(BIN)
            .args(["trade", verb])
            .env("VIKE_SETTINGS_DIR", c.settings())
            .stdin(Stdio::null())
            .output()
            .expect("the vike-trader binary must run")
    };
    for verb in ["status", "health"] {
        let out = trade(verb);
        assert_eq!(out.status.code(), Some(2), "`trade {verb}`: {}", stderr(&out));
        assert!(stderr(&out).contains("error [dial.node.unset]"), "{}", stderr(&out));
        assert!(stderr(&out).contains("`vike-trader backend connect`"), "{}", stderr(&out));
    }
    vike_secrets::plant_settings_rows(
        &c.settings(),
        &vike_secrets::StoredSettings {
            settings: vec![vike_secrets::SettingRow {
                section: "config".to_string(),
                key: "node_addr".to_string(),
                value: "\"127.0.0.1:1\"".to_string(),
            }],
            ..Default::default()
        },
    )
    .expect("plant the node_addr row");
    for verb in ["status", "health"] {
        let out = trade(verb);
        let err = stderr(&out);
        assert!(err.contains("error [dial.device_key.not_in_store]"), "`trade {verb}`: {err}");
        assert!(err.contains("no device key on this box"), "`trade {verb}`: {err}");
    }
}

/// **A flag typed on the wrong box is refused by name**, and says which box it belongs on: silently
/// ignored, it would leave an operator believing a thing was configured that was not.
#[test]
fn a_flag_for_the_other_box_is_refused_by_name() {
    let c = Case::new("scope");
    c.seed_sample();
    let out = c.run(&["mint-missing", "--no-tunnel"]);
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(err.contains("--no-tunnel"), "{err}");
    assert!(err.contains("CLIENT"), "{err}");
}

/// `status` on a box that has never attached reports exactly that, and says what would fix it —
/// rather than printing an empty table or dialling nothing.
#[test]
fn status_on_an_unattached_box_names_what_is_missing() {
    let c = Case::new("status");
    c.seed_sample();
    c.aim_datahub_at(DEAD_ADDRESS);
    let out = c.run(&["status"]);
    assert!(!out.status.success(), "there is no node to ask");
    let text = stdout(&out);
    assert!(text.contains("dial address: NONE"), "{text}");
    assert!(text.contains("absent"), "both key planes must be reported: {text}");
    assert!(stderr(&out).contains("backend connect"), "{}", stderr(&out));
}

/// **`status` asks the three hubs this box dials, one line each, and ONE that answers is enough**:
/// `connect`'s own proof (`crates/vike-client/src/attach/hub_answers.rs`'s `hubs_verify`) under its
/// one judge. No hub answering is the CONNECT rung; a tradehub that is not running beside a
/// backtesthub that answers is a success whose line says trading is unavailable and backtests work,
/// and no error; a hub that refuses this device's key is the FAILED rung though another answered.
#[test]
fn status_asks_the_three_hubs_and_one_that_answers_is_enough() {
    let case = |tag: &str, datahub: &str, backtesthub: &str| {
        let c = Case::new(tag);
        let (key, pkcs8) = vike_hub_protocol::access::DeviceKey::generate().expect("a device key");
        vike_secrets::access::device_key_insert(
            &c.settings(),
            &key.key_id(),
            "owner",
            "cli",
            &pkcs8,
        )
        .expect("plant this box's device key");
        let rows = [
            ("node_addr", DEAD_ADDRESS),
            ("datahub_addr", datahub),
            ("backtest_addr", backtesthub),
        ];
        c.aim(&rows);
        let out = c.run(&["status"]);
        (out.status.code(), stdout(&out), stderr(&out))
    };

    let (code, text, err) = case("status-none", DEAD_ADDRESS, DEAD_ADDRESS);
    assert_eq!(code, Some(3), "no hub answered: {text}{err}");
    let down = format!("tradehub: not running at {DEAD_ADDRESS} — trading unavailable");
    assert!(text.lines().any(|l| l == down), "{text}");
    assert!(text.contains(&format!("datahub: not running at {DEAD_ADDRESS}")), "{text}");
    assert!(text.contains(&format!("backtesthub: not running at {DEAD_ADDRESS}")), "{text}");
    assert!(err.contains("no hub answered"), "{err}");

    let backtesthub = hub_stand_in(false);
    let (code, text, err) = case("status-backtests", DEAD_ADDRESS, &backtesthub);
    assert_eq!(code, Some(0), "the backtesthub answered: {text}{err}");
    let down =
        format!("tradehub: not running at {DEAD_ADDRESS} — trading unavailable, backtests work");
    assert!(text.lines().any(|l| l == down), "{text}");
    assert!(text.contains(&format!("backtesthub: reached at {backtesthub}")), "{text}");

    let (datahub, backtesthub) = (hub_stand_in(true), hub_stand_in(false));
    let (code, text, err) = case("status-refused", &datahub, &backtesthub);
    assert_eq!(code, Some(1), "a refused key is an error: {text}{err}");
    assert!(text.contains("datahub: ⚠ refused this device's key"), "{text}");
    assert!(err.contains("refused this device's key"), "{err}");
}

/// A hub stand-in on a port of its own, answering the client's own protocol version: key-less, it
/// greets and admits whoever dials; with `deny`, it asks the device to sign and refuses its key. Its
/// address.
fn hub_stand_in(deny: bool) -> String {
    use vike_hub_protocol::frame::{read_frame, read_frame_raw, write_frame};
    use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr").to_string();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("the verb dials");
        let Ok(HandshakeFrame::Hello { proto_version }) =
            read_frame::<_, HandshakeFrame>(&mut stream)
        else {
            panic!("the client opens with Hello");
        };
        let (features, nonce) = if deny {
            let features = [
                vike_hub_protocol::auth::FEATURE_AUTH,
                vike_hub_protocol::access::FEATURE_PERSON_AUTH,
            ];
            (features.map(str::to_string).to_vec(), Some([7u8; 32]))
        } else {
            (Vec::new(), None)
        };
        let welcome = HandshakeReply::Welcome { proto_version, features, nonce, catalog: None };
        write_frame(&mut stream, &welcome).expect("the welcome");
        if deny {
            read_frame_raw(&mut stream).expect("the device's PersonAuth");
            let denied = HandshakeReply::AuthDenied { reason: "access denied".into() };
            write_frame(&mut stream, &denied).expect("the refusal");
        }
        while read_frame_raw(&mut stream).is_ok() {}
    });
    addr
}

/// `disconnect` with no recorded tunnel is a SUCCESS that says so. It is the idempotent shape: an
/// operator running it twice, or on a box where the tunnel was raised by hand, must not be handed a
/// failure for a state they asked for.
#[test]
fn disconnect_with_no_recorded_tunnel_is_a_success_that_says_so() {
    let c = Case::new("disc");
    c.seed_sample();
    let out = c.run(&["disconnect"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("no tunnel recorded"), "{}", stdout(&out));
}

/// Every hub's full key name `mint-missing` owes a project (decision 0280): the tradehub, datahub and
/// gatewayhub pairs and the two order-scope keys, never an admin key (`[4]` and `[8]`).
fn every_minted_hub_key() -> Vec<&'static str> {
    let table = vike_venues::credential_keys::PLATFORM_KEYS;
    table.iter().enumerate().filter(|(i, _)| matches!(i, 5 | 6 | 7 | 9)).map(|(_, n)| *n).collect()
}

/// **`mint-missing` mints what is missing and NEVER replaces a key** (decision 0280): a key planted
/// before the run is byte for byte the same after it, every other DAEMON key is minted, no person's pair,
/// no admin key (decision 0288 item 8) and no strategy-builder key (row 7.1), this box's five device keys
/// are, no value reaches either stream, the venue rows are untouched, the tradehub's door lands on its
/// loopback default, and a second run mints nothing.
#[test]
fn mint_missing_mints_every_absent_key_keeps_a_held_one_and_a_rerun_mints_nothing() {
    let c = Case::new("mint-missing");
    c.seed_sample();
    let held = vike_venues::credential_keys::PLATFORM_KEYS[5];
    vike_secrets::save_credentials_to_store_unjournalled(
        &c.settings(),
        vike_secrets::StoreTable::HubKey,
        &[(held.to_string(), "held-gatewayhub-observe-key".to_string())],
        vike_secrets::CredentialUpsertIntent::Add,
    )
    .expect("plant a held key");

    let out = c.run(&["mint-missing"]);
    assert!(out.status.success(), "mint-missing failed: {}", stderr(&out));
    let (text, err) = (stdout(&out), stderr(&out));

    assert!(c.stored(held).as_deref() == Some("held-gatewayhub-observe-key"), "a held key changed");
    for name in every_minted_hub_key() {
        let key = c.stored(name).unwrap_or_else(|| panic!("{name} was not minted"));
        assert!(!key.trim().is_empty(), "{name} is blank");
        // secret-absent: a minted hub key's value never reaches a stream
        assert!(!text.contains(key.as_str()) && !err.contains(key.as_str()), "A KEY WAS PRINTED");
    }
    for person_or_admin in [0, 1, 2, 3, 4, 8] {
        let name = vike_venues::credential_keys::PLATFORM_KEYS[person_or_admin];
        assert!(c.stored(name).is_none(), "a person's pair or an admin key was minted: {name}");
    }
    let devices = vike_secrets::access::list_access_keys(&c.settings()).expect("readable");
    let mut granted: Vec<_> =
        devices.iter().map(|r| format!("{}/{}:{}", r.person, r.device, r.role)).collect();
    granted.sort();
    assert_eq!(
        granted,
        [
            "owner/server:admin",
            "owner/telegram:control",
            "server/accesshub:backtester",
            "server/backtesthub:observe",
            "server/tradehub:observe"
        ],
        "this box's device keys"
    );
    assert!(c.venue_credentials() == sample_map(), "mint-missing touched a venue credential");
    assert_eq!(c.read_setting("config.tradehub_addr").as_deref(), Some("\"127.0.0.1:7879\""));

    let before = (c.hub_keys(), c.venue_credentials());
    let again = c.run(&["mint-missing"]);
    assert!(again.status.success(), "{}", stderr(&again));
    assert!(stdout(&again).contains("nothing was minted"), "{}", stdout(&again));
    assert!((c.hub_keys(), c.venue_credentials()) == before, "a rerun changed the store");
}

/// The four shared keys a CLIENT box held before decision 0288 (the tradehub pair, then the datahub
/// pair): none of them reaches a client now. Unix-only, as its one caller.
#[cfg(unix)]
fn client_names() -> [&'static str; 4] {
    let t = vike_venues::credential_keys::PLATFORM_KEYS;
    [t[0], t[1], t[2], t[3]]
}

/// **`connect --server-project` registers this box's device key over ssh, and no private byte
/// leaves** (decision 0288). A stand-in `ssh` on PATH runs the remote command here, as ssh would on
/// the host: the server project's own `bin/vike-trader access add`, the PUBLIC key on its stdin. The
/// direct dial is `[::1]`, where no hub listens (a the CI box lane's real hubs are on 127.0.0.1, and the
/// proof asks each hub's default port: `crates/vike-ops/tests/hygiene/hub_port_dial_gate.rs`'s
/// incident), so the proof fails; everything before it has landed: the client holds its own
/// pair, the server lists its public half as `owner/<device>` at the role admin, no shared key
/// reached the client, and a second run registers the same key again without a refusal.
#[cfg(unix)]
#[test]
fn connect_registers_the_device_key_over_ssh_and_sends_no_private_byte() {
    use vike_trader::test_support::{output_retrying_etxtbsy, plant_engine};

    let server = Case::new("register-server");
    assert!(server.run(&["mint-missing"]).status.success());
    std::fs::create_dir_all(server.project().join("bin")).expect("bin");
    std::os::unix::fs::symlink(BIN, server.project().join("bin").join("vike-trader"))
        .expect("link");
    // The stand-in `ssh`, planted through the crate's one plant (`plant_engine`) in a directory of
    // its own, then SETTLED: exec'd once with a no-op command, retrying only `ETXTBSY`, so the real
    // runs below cannot meet the planted file's write descriptor. It runs its last argument with its
    // stdin, as ssh does; `hostname` is found on the system's PATH beside it.
    let fake = tempfile::Builder::new().prefix("vike-trader-node-ssh-").tempdir().expect("tempdir");
    let ssh = plant_engine(
        fake.path(),
        "ssh",
        "#!/bin/sh\nfor last; do :; done\nexec /bin/sh -c \"$last\"\n",
    );
    let settled = output_retrying_etxtbsy("the stand-in ssh", || {
        let mut probe = Command::new(ssh.path());
        probe.arg("true");
        probe
    });
    assert!(settled.status.success(), "the stand-in ssh does not run: {settled:?}");
    let path = format!("{}:/usr/bin:/bin", fake.path().display());
    let project = server.project().to_str().expect("utf-8 temp path").to_string();
    let connect = |client: &Case| {
        Command::new(BIN)
            .args(["backend", "connect", "[::1]", "--port", "1", "--no-tunnel"])
            .args(["--server-project", project.as_str()])
            .env("VIKE_SETTINGS_DIR", client.settings())
            .env("PATH", &path)
            .stdin(Stdio::null())
            .output()
            .expect("the vike-trader binary must run")
    };

    let client = Case::new("register-client");
    let out = connect(&client);
    let both = format!("{}{}", stdout(&out), stderr(&out));
    let own = vike_secrets::access::device_key_load(&client.settings())
        .expect("readable")
        .expect("the client made its device key");
    let listed = vike_secrets::access::list_access_keys(&server.settings()).expect("readable");
    let row = listed
        .iter()
        .find(|r| r.key_id == own.key_id)
        .unwrap_or_else(|| panic!("the server does not list {}: {listed:?}\n{both}", own.key_id));
    assert_eq!(
        (row.person.as_str(), row.device.as_str(), row.role.as_str()),
        ("owner", own.device.as_str(), "admin")
    );
    assert!(row.revoked_ms.is_none());
    let private = format!("{:02x?}", own.private_key);
    assert!(!both.contains(&private) && both.contains(&own.key_id), "{both}");
    for name in client_names() {
        assert!(client.stored(name).is_none(), "a shared key reached the client: {name}");
    }

    let again = connect(&client);
    let again_out = format!("{}{}", stdout(&again), stderr(&again));
    assert!(again_out.contains("registered this box's device key"), "{again_out}");
    let listed = vike_secrets::access::list_access_keys(&server.settings()).expect("readable");
    assert_eq!(listed.iter().filter(|r| r.key_id == own.key_id).count(), 1, "{listed:?}");
}

/// **`vike-trader connect user@host:/folder` is the one command, and a second run is the first one again.** The line
/// `vikectl status` prints registers this box's device key with the server's own `access add` over ssh (a stand-in
/// `ssh` runs the remote command here, as ssh would there, and answers the tunnel's `-f` at once), raises the tunnel,
/// records it and writes the dial rows every client reads, each hub as the server names it, through the tunnel's one
/// port (`config.hub_proxy`); no hub answers there, so the proof says one line per hub and is the CONNECT
/// rung, and everything before it has landed. Again: the server says it already holds the key and lists it once, the
/// device key and the rows are unchanged, and the run ends on the same rung. Every `ssh` command line is logged, and
/// none carries the device key, private or public (the public half goes on the pipe).
#[cfg(unix)]
#[test]
fn connect_by_the_address_line_registers_writes_the_rows_and_a_second_run_is_the_first_again() {
    use vike_trader::test_support::{output_retrying_etxtbsy, plant_engine};

    let server = Case::new("connect-server");
    assert!(server.run(&["mint-missing"]).status.success());
    std::fs::create_dir_all(server.project().join("bin")).expect("bin");
    std::os::unix::fs::symlink(BIN, server.project().join("bin").join("vike-trader"))
        .expect("link");
    let fake =
        tempfile::Builder::new().prefix("vike-trader-connect-ssh-").tempdir().expect("tempdir");
    let argv_log = fake.path().join("ssh.argv");
    let ssh = plant_engine(
        fake.path(),
        "ssh",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nfor a; do [ \"$a\" = -f ] && exit 0; done\n\
             for last; do :; done\nexec /bin/sh -c \"$last\"\n",
            argv_log.display()
        ),
    );
    let settled = output_retrying_etxtbsy("the stand-in ssh", || {
        let mut probe = Command::new(ssh.path());
        probe.arg("true");
        probe
    });
    assert!(settled.status.success(), "the stand-in ssh does not run: {settled:?}");
    let path = format!("{}:/usr/bin:/bin", fake.path().display());
    let line = format!("127.0.0.1:{}", server.project().display());
    let client = Case::new("connect-client");
    let connect = || {
        Command::new(BIN)
            .args(["connect", line.as_str(), "--port", "1"])
            .env("VIKE_SETTINGS_DIR", client.settings())
            .env("PATH", &path)
            .stdin(Stdio::null())
            .output()
            .expect("the vike-trader binary must run")
    };

    let first = connect();
    let said = format!("{}{}", stdout(&first), stderr(&first));
    assert_eq!(first.status.code(), Some(3), "no hub answers through the port: {said}");
    assert!(
        said.contains("tradehub: not running at localhost:1 — trading unavailable\n"),
        "{said}"
    );
    assert!(said.contains("backtesthub: not running at localhost:7880"), "{said}");
    assert!(said.contains("no hub answered"), "{said}");
    let own = vike_secrets::access::device_key_load(&client.settings())
        .expect("readable")
        .expect("the client made its device key");
    let listed = |server: &Case| -> Vec<(String, String, String)> {
        let rows = vike_secrets::access::list_access_keys(&server.settings()).expect("readable");
        rows.into_iter()
            .filter(|r| r.key_id == own.key_id)
            .map(|r| (r.person, r.device, r.role))
            .collect()
    };
    let registered = vec![("owner".to_string(), own.device.clone(), "admin".to_string())];
    assert_eq!(listed(&server), registered, "{said}");
    let rows =
        || (client.read_setting("config.node_addr"), client.read_setting("config.datahub_addr"));
    let dialled = (Some("\"localhost:1\"".to_string()), Some("\"localhost:7878\"".to_string()));
    assert_eq!(rows(), dialled, "the dial rows every client reads: {said}");
    assert!(said.contains("tunnel up: -D 127.0.0.1:"), "{said}");
    let proxy = client.read_setting("config.hub_proxy").expect("the tunnel's port is filed");
    assert!(said.contains(&format!("-D {} ", proxy.trim_matches('"'))), "{proxy}: {said}");
    assert!(client.settings().join("state/node/tunnel.json").is_file(), "the tunnel is recorded");

    let again = connect();
    let said_again = format!("{}{}", stdout(&again), stderr(&again));
    assert_eq!(again.status.code(), first.status.code(), "{said_again}");
    assert!(said_again.contains("already holds key"), "the server added nothing: {said_again}");
    assert_eq!(listed(&server), registered, "listed once: {said_again}");
    let still = vike_secrets::access::device_key_load(&client.settings()).expect("readable");
    assert_eq!(still.map(|k| k.key_id), Some(own.key_id.clone()), "the same device key");
    assert_eq!(rows(), dialled);

    let argv = std::fs::read_to_string(&argv_log).expect("ssh was run");
    let tunnels = argv.lines().filter(|l| l.contains(" -f ")).count();
    let registrations = argv.lines().filter(|l| l.contains("access add owner")).count();
    assert_eq!((tunnels, registrations), (2, 2), "{argv}");
    let key = vike_hub_protocol::access::DeviceKey::from_pkcs8(&own.private_key).expect("a key");
    let public = vike_utility::hex::hex_lower(&key.public_key());
    let private = vike_utility::hex::hex_lower(&own.private_key);
    assert!(!argv.contains(&public) && !argv.contains(&private), "a key reached ssh's argv");
    assert!(!said.contains(&private), "the private half was printed");
}

/// **A web address that is no door's is refused with its typed id before anything happens** (row 11.3): plain http
/// off loopback would carry a hub connection in clear text. The usage rung, `error [connect.cloud.not_a_door]`, and no
/// device key made, no row written, no tunnel recorded.
#[test]
fn connect_to_a_web_address_that_is_no_door_is_refused_with_its_typed_id_and_does_nothing() {
    let c = Case::new("connect-http");
    let out = Command::new(BIN)
        .args(["connect", "http://example.com"])
        .env("VIKE_SETTINGS_DIR", c.settings())
        .stdin(Stdio::null())
        .output()
        .expect("the vike-trader binary must run");
    let err = stderr(&out);
    assert_eq!(out.status.code(), Some(2), "the usage rung: {err}");
    assert!(err.contains("vike-trader connect: error [connect.cloud.not_a_door]: "), "{err}");
    assert!(
        !c.settings().join("state/node/cloud_tunnel.json").exists(),
        "no cloud tunnel recorded"
    );
    assert!(
        vike_secrets::access::device_key_load(&c.settings()).expect("readable").is_none(),
        "no device key was made"
    );
    assert_eq!(c.read_setting("config.node_addr"), None);
    assert!(!c.settings().join("state/node/tunnel.json").exists());
}

/// A door an operator set is the operator's: `mint-missing` writes `config.tradehub_addr` only where
/// no row names it, and an absent store is refused with nothing created.
#[test]
fn mint_missing_keeps_an_operators_door_and_refuses_an_absent_store() {
    let c = Case::new("mint-door");
    // The operator's door, as `vike-trader config set config.tradehub_addr 127.0.0.1:9100` leaves it.
    vike_secrets::plant_settings_rows(
        &c.settings(),
        &vike_secrets::StoredSettings {
            settings: vec![vike_secrets::SettingRow {
                section: "config".to_string(),
                key: "tradehub_addr".to_string(),
                value: "\"127.0.0.1:9100\"".to_string(),
            }],
            ..Default::default()
        },
    )
    .expect("plant the operator's door");
    let out = c.run(&["mint-missing"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(c.read_setting("config.tradehub_addr").as_deref(), Some("\"127.0.0.1:9100\""));

    let none = Case::new("mint-nostore");
    // The whole store gone: a born-split store's `keys.db` too (a `keys.db` alone is a lost `settings.db`).
    std::fs::remove_file(vike_secrets::db_path_in(&none.settings()))
        .expect("remove the planted rows");
    std::fs::remove_file(vike_secrets::keys_db_path_in(&none.settings()))
        .expect("remove its keys.db");
    let out = none.run(&["mint-missing"]);
    assert!(!out.status.success(), "an absent store must not succeed");
    let err = stderr(&out);
    assert!(err.contains("no hub-key store"), "{err}");
    assert!(err.contains("secrets init"), "it must name the route — the one creator: {err}");
    assert!(
        err.contains("rows/settings.db"),
        "…and the store it is about, as `secrets init` would create it: {err}"
    );
    for file in [
        vike_secrets::split_db_path_in(&none.settings()),
        vike_secrets::keys_db_path_in(&none.settings()),
        vike_secrets::legacy_db_path_in(&none.settings()),
    ] {
        assert!(!file.exists(), "mint-missing created a store: {}", file.display());
    }
}
