use super::*;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use vike_model::secret::Secret;

use crate::collect::plan_capped;

// ---- window-overlap selection ----

#[test]
fn select_overlapping_keeps_at_or_after_cutoff() {
    let items = [("a", 100_i64), ("b", 200), ("c", 300)];
    // now=300, since=100 → cutoff=200 → keep b (boundary, inclusive) and c; drop a.
    assert_eq!(select_overlapping(&items, 300, 100), vec!["b", "c"]);
    // since=0 → cutoff=now=300 → only the file written exactly at now.
    assert_eq!(select_overlapping(&items, 300, 0), vec!["c"]);
    // a huge window (saturating) → everything.
    assert_eq!(select_overlapping(&items, 300, i64::MAX), vec!["a", "b", "c"]);
}

#[test]
fn select_overlapping_excludes_everything_before_the_window() {
    // every file's last write predates the cutoff → nothing overlaps (the degenerate/off case).
    let items = [("old1", 10_i64), ("old2", 50)];
    assert!(select_overlapping(&items, 1_000, 100).is_empty()); // cutoff=900 > 50
    // and an empty input is empty out.
    let empty: Vec<((), i64)> = Vec::new();
    assert!(select_overlapping(&empty, 1_000, 100).is_empty());
}

// ---- redaction ----

/// The environment dump masks through `vike_venues::secret_names::matches_secret_rule`, the STRICT
/// predicate, and through nothing else: this crate holds no list of credential names (there used to
/// be a second one here, which printed an `_USER` login verbatim). The table's own tests are
/// `vike-config`'s; this one proves the wiring, in both directions, on shapes only the other table
/// used to know (`_USER`) and only this one used to know (`_PK`, a mnemonic).
#[test]
fn the_env_dump_masks_exactly_what_the_shared_classifier_calls_secret() {
    let names = [
        "ACME_LIVE_API_KEY",
        "ACME_LIVE_API_SECRET",
        "ACME_DEMO_API_PASSPHRASE",
        "ACME_PRIVATE_KEY",
        "ACME_LIVE_PK",
        "ACME_DEMO_USER",
        "GITHUB_TOKEN",
        "some_wallet_mnemonic",
        "VIKE_RECONCILE",
        "VIKE_JOURNAL_DIR",
        "VIKE_LOG_DIR",
        "RUST_LOG",
        "VIKE_PIN_CORES",
    ];
    let raw: Vec<(String, String)> =
        names.iter().map(|k| ((*k).to_string(), "value-1234".to_string())).collect();
    for (k, v) in redact_env(&raw) {
        let secret = vike_venues::secret_names::matches_secret_rule(&k);
        assert_eq!(v == "<set>", secret, "{k}: masked iff the shared classifier says secret");
        assert!(secret || v == "value-1234", "{k}: an unmasked value passes verbatim");
    }
    // The names `vike_config::redact::is_secret` EXCUSES (flags, counts, paths that merely contain
    // a needle) are still masked in a bundle: the dump is the strict side. Assembled at run time
    // because the settings-registry literal sweep reads a whole `VIKE_*` string as a read.
    for excused in [
        ["VIKE", "NO", "LIVE", "KEYS"].join("_"),
        ["VIKE", "HOLD", "TOKENS"].join("_"),
        ["CTRADER", "TOKEN", "FILE"].join("_"),
    ] {
        assert!(!vike_config::redact::is_secret(&excused), "{excused}: premise, it is excused");
        let out = redact_env(&[(excused.clone(), "value-1234".to_string())]);
        assert_eq!(out[0].1, "<set>", "{excused}: the support bundle masks it all the same");
    }
    let masked =
        |k: &str| redact_env(&[(k.to_string(), "value-1234".to_string())])[0].1 != "value-1234";
    for k in ["ACME_LIVE_API_KEY", "ACME_LIVE_PK", "ACME_DEMO_USER", "some_wallet_mnemonic"] {
        assert!(masked(k), "{k} should be treated as secret");
    }
    for k in ["VIKE_RECONCILE", "VIKE_JOURNAL_DIR", "VIKE_LOG_DIR", "RUST_LOG", "VIKE_PIN_CORES"] {
        assert!(!masked(k), "{k} is a runtime flag, not a secret");
    }
}

#[test]
fn redact_env_sorts_and_masks_secret_values_only() {
    let raw = [
        ("VIKE_RECONCILE".to_string(), "1".to_string()),
        ("ACME_LIVE_API_SECRET".to_string(), "supersecretvalue123".to_string()),
        ("ABC".to_string(), "plain".to_string()),
    ];
    let out = redact_env(&raw);
    // sorted by key
    assert_eq!(
        out.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
        ["ABC", "ACME_LIVE_API_SECRET", "VIKE_RECONCILE"]
    );
    // the secret never appears, not even its tail; flags pass verbatim.
    let flat = format!("{out:?}");
    assert!(!flat.contains("e123"), "a secret's tail leaked: {flat}");
    assert!(flat.contains("<set>"), "the mask is missing: {flat}");
    assert!(flat.contains("\"1\""), "the plain flag value must pass through: {flat}");
}

/// A short secret is masked whole (a four-character tail would be all of it), and an empty one says so.
#[test]
fn a_short_secret_is_masked_whole_and_an_empty_one_reads_unset() {
    let out = redact_env(&[
        ("DB_PASSWD".to_string(), "abcd".to_string()),
        ("ACME_LIVE_API_SECRET".to_string(), String::new()),
    ]);
    assert_eq!(out[0], ("ACME_LIVE_API_SECRET".to_string(), "<unset>".to_string()));
    assert_eq!(out[1], ("DB_PASSWD".to_string(), "<set>".to_string()));
}

// ---- stamps + hash ----

#[test]
fn utc_stamps_match_known_instants() {
    assert_eq!(utc_stamp_compact(0), "19700101T000000Z");
    assert_eq!(vike_model::time::epoch_ms_to_utc_timestamp_ms(0), "1970-01-01T00:00:00.000Z");
    // 2021-01-01T00:00:00Z + 1h1m1s
    assert_eq!(utc_stamp_compact(1_609_459_200_000), "20210101T000000Z");
    assert_eq!(utc_stamp_compact(1_609_459_200_000 + 3_661_000), "20210101T010101Z");
    assert_eq!(
        vike_model::time::epoch_ms_to_utc_timestamp_ms(1_609_459_200_000 + 3_661_123),
        "2021-01-01T01:01:01.123Z"
    );
}

// ---- manifest assembly ----

fn build_info() -> SupportBuild {
    SupportBuild::of("vike-trader", "0.1.0")
}

/// The manifest's build is the door's binary and the build's compile-time identity, never a `git` run
/// in the working directory: a door names itself, and the identity is `vike_buildinfo`'s.
#[test]
fn the_build_is_the_doors_binary_and_its_compile_time_identity() {
    let build = build_info();
    assert_eq!((build.pkg_name.as_str(), build.pkg_version.as_str()), ("vike-trader", "0.1.0"));
    assert_eq!(build.identity, vike_buildinfo::summary());
    assert!(build.identity.starts_with("git "), "{}", build.identity);
    let unnamed = Options::new(0).build;
    assert_eq!(unnamed.identity, vike_buildinfo::summary());
    let source =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/collect.rs"))
            .expect("the collector's source");
    assert!(!source.contains("Command::new"), "the collector spawns no process");
}

#[test]
fn build_manifest_assembles_window_and_redacts_env_by_construction() {
    let env = [
        ("VIKE_RECONCILE".to_string(), "1".to_string()),
        ("ACME_LIVE_API_SECRET".to_string(), "supersecretvalue123".to_string()),
    ];
    // RAW env with a secret — build_manifest must redact it
    let m = build_manifest(1_609_459_200_000, 3_600_000, build_info(), &env);
    assert_eq!(m.kind, "vike-support-bundle");
    assert_eq!(m.schema, 2);
    assert_eq!(m.window.now_ms, 1_609_459_200_000);
    assert_eq!(m.window.cutoff_ms, 1_609_459_200_000 - 3_600_000);
    assert_eq!(m.window.cutoff_utc, "2020-12-31T23:00:00.000Z");
    assert!(!m.engine_state.reachable);
    assert!(m.files.is_empty() && m.skipped.is_empty());

    // The serialized artifact: no full secret; the mask and the flag.
    let json = serde_json::to_string(&m).expect("manifest serializes");
    assert!(!json.contains("supersecretvalue123"), "full secret reached the manifest: {json}");
    assert!(json.contains("<set>") && !json.contains("e123"), "the mask, never a tail: {json}");
    assert!(json.contains("VIKE_RECONCILE"), "plain flag missing: {json}");

    // env sorted: the credential key precedes the VIKE flag.
    let secret_index = m.env.iter().position(|(k, _)| k == "ACME_LIVE_API_SECRET").unwrap();
    let iv = m.env.iter().position(|(k, _)| k == "VIKE_RECONCILE").unwrap();
    assert!(secret_index < iv, "env must be sorted by key");

    // round-trips (the artifact is machine-readable).
    let back: SupportManifest = serde_json::from_str(&json).expect("manifest round-trips");
    assert_eq!(back.window.cutoff_ms, m.window.cutoff_ms);
}

// ---- the bundle end to end (temp dir, injected clock + env; no real secret on disk) ----

fn temp_root(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vike_support_{}_{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// One line as the file layer writes it: a JSON object opening with its UTC timestamp.
fn log_line(ms: i64, fields: &str) -> String {
    let stamp = vike_model::time::epoch_ms_to_utc_timestamp_ms(ms);
    format!(
        "{{\"timestamp\":\"{stamp}\",\"level\":\"INFO\",\"fields\":{{{fields}}},\"target\":\"vike_tradehub\"}}\n"
    )
}

/// A credential value the door read from its store, planted with no name in front of it.
const STORE_VALUE: &str = "PLANTEDSECRET/store+value=01";
/// An EVM private key (masked always) and a wallet address (masked with the addresses).
const PRIVATE_KEY: &str = "0xab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12";
const WALLET: &str = "0xcd34cd34cd34cd34cd34cd34cd34cd34cd34cd34";

/// Every planted string below; none may reach a bundle that masks addresses.
const PLANTED: [&str; 15] = [
    "PLANTEDSECRET",
    "203.0.113.7",
    "198.51.100.20",
    "<host>",
    "2001:db8::7",
    "api.example.com",
    "bob:",
    "ab12ab12",
    "cd34cd34",
    "DU7654321",
    "planted.person",
    "plantedbox",
    "planteduser",
    "otherbox",
    "planteddomain",
];

/// A server-shaped project under `root`: a journal segment, a log directory holding two programs' logs
/// (one in a second slot), a slot's lock dotfile, an old day and a stranger's file, and an agent
/// transcript, each line carrying planted secrets and addresses. Returns the options over it at `now`.
fn planted_project(root: &Path, now: i64) -> Options {
    let (journal, logs, agent) = (root.join("journal"), root.join("logs"), root.join("agent"));
    for d in [&journal, &logs, &agent] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(journal.join("journal-00000001.vjl"), b"not-a-real-journal-segment").unwrap();
    let at = now - 10 * 60_000;
    let day = vike_model::time::epoch_ms_to_utc_date(at);
    let hub = [
        log_line(at, r#""message":"order sent ACME_LIVE_API_SECRET=PLANTEDSECRETONE peer 203.0.113.7:7001""#),
        log_line(at, r#""message":"m","api_key":"PLANTEDSECRETTWO","peer":"[2001:db8::7]:443""#),
        log_line(at, r#""message":"dial api.example.com:8443 via https://bob:PLANTEDSECRETTHREE@h.example.org/x""#),
        // A store value with no name, and the token shapes no name gives away.
        log_line(at, &format!(r#""message":"connected with {STORE_VALUE} ok""#)),
        log_line(at, r#""message":"hook https://discord.com/api/webhooks/123456789012345678/PLANTEDSECRETwebhook-Token_abc""#),
        log_line(at, r#""message":"tg https://api.telegram.org/bot1234567:PLANTEDSECRETtelegramToken0123/sendMessage""#),
        log_line(at, r#""message":"Authorization: Bearer PLANTEDSECRETbearer.0123""#),
        log_line(at, r#""message":"jwt eyJPLANTEDSECRET.eyJzdWIiOiIx.c2ln rpc https://x.quiknode.pro/PLANTEDSECRET0123456789abcdef/""#),
        log_line(at, &format!(r#""message":"key {PRIVATE_KEY} wallet {WALLET} account DU7654321 mail planted.person@example.com""#)),
        // The address misses: one-label hosts, a user@host, a name:address, the user in a path.
        log_line(at, r#""message":"dial plantedbox:7001 and otherbox:7002 as alex@plantedbox from addr:198.51.100.20 in /home/planteduser/vike""#),
        // A line older than the window: the slice leaves it out.
        log_line(now - 5 * 3_600_000, r#""message":"OLDLINE""#),
    ]
    .concat();
    std::fs::write(logs.join(format!("vike-tradehub.{day}")), hub).unwrap();
    std::fs::write(
        logs.join(format!("vike-trader@2.{day}")),
        log_line(at, r#""message":"cli ran""#),
    )
    .unwrap();
    std::fs::write(logs.join(".vike-tradehub.lock"), b"").unwrap();
    std::fs::write(
        logs.join("vike-tradehub.2020-01-01"),
        log_line(1_577_836_800_000, r#""message":"x""#),
    )
    .unwrap();
    std::fs::write(logs.join("notes.bak"), b"not a log").unwrap();
    std::fs::write(
        agent.join(format!("mcp-{day}.jsonl")),
        format!(
            "{{\"ts_ms\":{at},\"tool\":\"set_setting\",\"args\":{{\"api_token\":\"PLANTEDSECRETSIX\"}}}}\n"
        ),
    )
    .unwrap();
    Options {
        journal_dir: Some(journal),
        log_dir: Some(logs),
        transcript_dir: Some(agent),
        log_file_level: Some("debug".to_string()),
        env: vec![
            ("ACME_LIVE_API_SECRET".to_string(), "PLANTEDSECRETFOUR".to_string()),
            ("SSH_CONNECTION".to_string(), "203.0.113.7 5555 <host> 22".to_string()),
            ("HOSTNAME".to_string(), "plantedbox".to_string()),
            // A Windows domain (or the machine's name again): every `env` entry lands in the manifest.
            ("USERDOMAIN".to_string(), "planteddomain".to_string()),
            ("USER".to_string(), "planteduser".to_string()),
            ("HOME".to_string(), "/home/planteduser".to_string()),
            // A store value under a name no rule sees: the value mask reaches the manifest's env too.
            ("SOME_URL".to_string(), format!("https://h.example.org/x?k={STORE_VALUE}")),
        ],
        secret_values: vec![Secret::new(STORE_VALUE.to_string())],
        note: Some(format!(
            "it stopped at 9:00, my box is 198.51.100.20, key {}",
            vike_utility::percent::percent_encode(STORE_VALUE)
        )),
        parts: vec![Part {
            name: "health.json".to_string(),
            what: "trade health --json".to_string(),
            text: r#"{"advertise_addr":"198.51.100.20:7001","token":"PLANTEDSECRETFIVE"}"#
                .to_string(),
        }],
        processes: true,
        ..Options::new(now)
    }
}

/// Every member of the zip at `path`, read with the `zip` crate: our file opens in a reference reader.
fn open_with_the_zip_crate(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut archive = ::zip::ZipArchive::new(std::fs::File::open(path).unwrap())
        .expect("the zip crate opens the bundle");
    (0..archive.len())
        .map(|i| {
            let mut member = archive.by_index(i).expect("a member");
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut member, &mut bytes).expect("the member reads");
            (member.name().expect("a UTF-8 name").to_string(), bytes)
        })
        .collect()
}

/// THE end-to-end proof: a packed bundle is ONE zip that a reference reader opens, holding every source
/// of the window (every slot, never a lock dotfile, an old day or a stranger's file) and its manifest,
/// and no planted secret and no planted address anywhere in it, the manifest included.
#[test]
fn a_packed_bundle_opens_in_the_zip_crate_and_holds_no_planted_secret_or_address() {
    let root = temp_root("packed");
    let now = vike_model::now_ms() + 1_000;
    let options = planted_project(&root, now);
    let bundle = plan(&options).expect("the bundle plans");
    assert!(!bundle.over_cap(), "{}", bundle.listing());
    let packed = pack(&bundle, &root.join("out")).expect("the bundle packs");
    assert_eq!(packed.path, root.join("out").join(bundle.file_name()));
    assert_eq!(packed.bytes, std::fs::metadata(&packed.path).unwrap().len());
    assert!(packed.bytes <= BUNDLE_CAP_BYTES);
    assert_eq!(bundle.file_name(), format!("support-{}.zip", utc_stamp_compact(now)));

    let members = open_with_the_zip_crate(&packed.path);
    let day = vike_model::time::epoch_ms_to_utc_date(now - 10 * 60_000);
    let names: Vec<&str> = members.keys().map(String::as_str).collect();
    let mut want = vec![
        "note.txt".to_string(),
        "health.json".to_string(),
        "journal/journal-00000001.vjl".to_string(),
        format!("logs/vike-trader@2.{day}"),
        format!("logs/vike-tradehub.{day}"),
        format!("agent/mcp-{day}.jsonl"),
        "processes.txt".to_string(),
        "manifest.json".to_string(),
    ];
    want.sort();
    assert_eq!(names, want, "the zip's members");
    for (name, bytes) in &members {
        let text = String::from_utf8_lossy(bytes);
        for planted in PLANTED {
            assert!(!text.contains(planted), "{name}: {planted} reached the bundle:\n{text}");
        }
        assert!(!text.contains("OLDLINE"), "{name}: a line before the window reached the bundle");
    }
    let hub = String::from_utf8_lossy(&members[&format!("logs/vike-tradehub.{day}")]).into_owned();
    assert!(
        hub.contains("ACME_LIVE_API_SECRET=<redacted>") && hub.contains("<address>:7001"),
        "{hub}"
    );

    let manifest: SupportManifest = serde_json::from_slice(&members["manifest.json"])
        .expect("the masked manifest is still JSON");
    assert_eq!(manifest.log_file_level.as_deref(), Some("debug"));
    assert!(!manifest.without_journal && !manifest.keep_addresses);
    let listed: Vec<&str> = manifest.files.iter().map(|f| f.name.as_str()).collect();
    let others: Vec<&str> =
        bundle.files.iter().map(|f| f.name.as_str()).filter(|n| *n != "manifest.json").collect();
    assert_eq!(listed, others, "the manifest lists every other file");
    for f in &manifest.files {
        assert_eq!(f.bytes, members[&f.name].len() as u64, "{}: its listed size", f.name);
        assert!(!f.what.is_empty() && !f.masked.is_empty(), "{f:?}");
    }
    let processes = manifest.files.iter().find(|f| f.name == "processes.txt").unwrap();
    assert!(processes.what.contains("moment of collection"), "{processes:?}");
    assert!(manifest.skipped.is_empty(), "{:?}", manifest.skipped);

    // The list a door prints names every file and the cap.
    let listing = bundle.listing();
    for f in &bundle.files {
        assert!(listing.contains(&f.name), "{listing}");
    }
    assert!(listing.contains("the cap is 19.0 MiB"), "{listing}");

    let _ = std::fs::remove_dir_all(&root);
}

/// `--without journal` leaves out the journal and the agent transcript; `--keep-addresses` keeps the
/// addresses; secrets stay masked either way.
#[test]
fn without_journal_leaves_out_the_journal_and_the_transcript_and_keep_addresses_keeps_addresses() {
    let root = temp_root("without");
    let now = vike_model::now_ms() + 1_000;
    let options =
        Options { without_journal: true, keep_addresses: true, ..planted_project(&root, now) };
    let bundle = plan(&options).expect("the bundle plans");
    assert_eq!(bundle.journal_bytes(), 0);
    let packed = pack(&bundle, &root.join("out")).expect("the bundle packs");
    let members = open_with_the_zip_crate(&packed.path);
    assert!(
        members.keys().all(|n| !n.starts_with("journal/") && !n.starts_with("agent/")),
        "{:?}",
        members.keys()
    );
    let all: String = members.values().map(|b| String::from_utf8_lossy(b).into_owned()).collect();
    for always in ["PLANTEDSECRET", "ab12ab12", "planted.person"] {
        assert!(
            !all.contains(always),
            "{always}: a secret or an e-mail is masked with addresses kept"
        );
    }
    for kept in ["203.0.113.7", "api.example.com:8443", "cd34cd34", "DU7654321", "plantedbox:7001"]
    {
        assert!(all.contains(kept), "{kept}: addresses are kept");
    }
    let manifest: SupportManifest = serde_json::from_slice(&members["manifest.json"]).unwrap();
    assert!(manifest.without_journal && manifest.keep_addresses);

    let _ = std::fs::remove_dir_all(&root);
}

/// Over the cap, the list says so and what to leave out, and `pack` refuses in the same words and
/// writes NOTHING: never a partial file.
#[test]
fn over_the_cap_the_bundle_is_refused_with_advice_and_nothing_is_written() {
    let root = temp_root("overcap");
    let now = vike_model::now_ms() + 1_000;
    let bundle = plan_capped(&planted_project(&root, now), LOG_BUDGET_BYTES, 100).expect("plans");
    assert!(bundle.over_cap() && bundle.zip_bytes() > 100);
    // Collection stopped compressing once the zip passed the cap: what came after is listed, raw.
    let after: Vec<&BundleFile> = bundle.files.iter().filter(|f| f.zipped_bytes == 0).collect();
    assert!(after.iter().any(|f| f.name == "manifest.json"), "{:?}", bundle.files);
    assert!(after.iter().all(|f| f.bytes > 0), "{after:?}");
    let listing = bundle.listing();
    assert!(listing.contains("not zipped"), "{listing}");
    assert!(
        listing.contains("--without journal") && listing.contains("shorter window than 2h"),
        "{listing}"
    );
    let out = root.join("out");
    let refused = pack(&bundle, &out).expect_err("over the cap");
    assert!(matches!(refused, SupportError::OverCap { cap_bytes: 100, .. }), "{refused:?}");
    let words = refused.to_string();
    assert!(words.contains("not written") && words.contains("--since"), "{words}");
    assert!(!out.join(bundle.file_name()).exists(), "no partial file");

    let _ = std::fs::remove_dir_all(&root);
}

/// THE incident case (review B1): over the budget, the bundle keeps the NEWEST lines of every program
/// together, walking back from the window's end, and each file that lost its oldest lines says which span
/// it kept and which it left out. A program whose lines are all newer than the cut loses nothing.
#[test]
fn over_the_budget_every_log_keeps_its_newest_lines_and_says_what_it_left_out() {
    let root = temp_root("newest");
    let now = vike_model::now_ms() + 1_000;
    let logs = root.join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    // Two programs, a line a minute for 100 minutes back; a third with only the last 5 minutes.
    let minute = |i: i64| now - 1_000 - i * 60_000;
    let file = |prefix: &str, minutes: i64| {
        let mut by_day: BTreeMap<String, String> = BTreeMap::new();
        for i in (0..minutes).rev() {
            let day = vike_model::time::epoch_ms_to_utc_date(minute(i));
            by_day
                .entry(day)
                .or_default()
                .push_str(&log_line(minute(i), &format!(r#""message":"{prefix} m{i:03}""#)));
        }
        for (day, text) in by_day {
            std::fs::write(logs.join(format!("{prefix}.{day}")), text).unwrap();
        }
    };
    file("vike-tradehub", 100);
    file("vike-gatewayhub", 100);
    file("vike-trader", 5);
    let one = log_line(minute(0), r#""message":"vike-tradehub m000""#).len() as u64;
    let options = Options { log_dir: Some(logs), ..Options::new(now) };

    // Room for about 40 lines of the 205: the newest ~16 minutes of each busy program, all of vike-trader's.
    let bundle = plan_capped(&options, 40 * one, BUNDLE_CAP_BYTES).expect("plans");
    let packed = pack(&bundle, &root.join("out")).expect("packs");
    let members = open_with_the_zip_crate(&packed.path);
    let logs: String = members
        .iter()
        .filter(|(n, _)| n.starts_with("logs/"))
        .map(|(_, b)| String::from_utf8_lossy(b).into_owned())
        .collect();
    for prefix in ["vike-tradehub", "vike-gatewayhub", "vike-trader"] {
        assert!(logs.contains(&format!("{prefix} m000")), "{prefix}'s newest line is kept");
    }
    for i in 0..5 {
        assert!(
            logs.contains(&format!("vike-trader m{i:03}")),
            "vike-trader keeps all of its lines"
        );
    }
    assert!(!logs.contains("m099") && !logs.contains("m050"), "the oldest lines are left out");
    assert!(logs.matches('\n').count() <= 40, "the budget holds");

    let manifest: SupportManifest = serde_json::from_slice(&members["manifest.json"]).unwrap();
    assert!(
        manifest.files.iter().filter(|f| f.name.starts_with("logs/")).all(|f| f.window.is_some())
    );
    for prefix in ["vike-tradehub", "vike-gatewayhub"] {
        // Near midnight a program has two files; the older day's is the one cut.
        let cut = manifest.files.iter().filter(|f| f.name.contains(prefix)).any(|f| {
            f.truncated
                && f.window
                    .as_ref()
                    .and_then(|w| w.left_out.as_deref())
                    .is_some_and(|w| w.contains("oldest"))
        });
        assert!(cut, "{prefix} says it left its oldest lines out: {:?}", manifest.files);
    }
    let cli =
        manifest.files.iter().find(|f| f.name.contains("vike-trader")).expect("vike-trader's log");
    assert!(!cli.truncated && cli.window.as_ref().is_some_and(|w| w.left_out.is_none()), "{cli:?}");
    assert!(bundle.listing().contains("left out:"), "{}", bundle.listing());

    let _ = std::fs::remove_dir_all(&root);
}

/// The agent transcript is cut to the window by its records' `ts_ms` (a record older than the window
/// is left out, whatever the file's mtime) and, over its budget, keeps its newest records.
#[test]
fn the_transcript_is_cut_to_the_window_and_keeps_its_newest_records() {
    let root = temp_root("transcript");
    let now = vike_model::now_ms() + 1_000;
    let agent = root.join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    // The keys in the order the transcript's JSON writer puts them: `ts_ms` after `args`.
    let record = |ts: i64, tool: &str| {
        format!("{{\"args\":{{\"ts_ms\":1}},\"seq\":1,\"tool\":\"{tool}\",\"ts_ms\":{ts}}}\n")
    };
    let text = [
        record(now - 5 * 3_600_000, "TOOLOLD"),
        record(now - 30 * 60_000, "tool_a"),
        record(now - 20 * 60_000, "tool_b"),
        record(now - 10 * 60_000, "tool_c"),
    ]
    .concat();
    let day = vike_model::time::epoch_ms_to_utc_date(now);
    std::fs::write(agent.join(format!("mcp-{day}.jsonl")), text).unwrap();
    let options = Options { transcript_dir: Some(agent), ..Options::new(now) };

    let whole = plan(&options).expect("plans");
    let packed = pack(&whole, &root.join("out")).expect("packs");
    let members = open_with_the_zip_crate(&packed.path);
    let kept = String::from_utf8_lossy(&members[&format!("agent/mcp-{day}.jsonl")]).into_owned();
    assert!(!kept.contains("TOOLOLD"), "a record before the window is left out: {kept}");
    assert!(kept.contains("tool_a") && kept.contains("tool_c"), "{kept}");

    let one = record(now, "tool_x").len() as u64;
    let tight = plan_capped(&options, one + 2, BUNDLE_CAP_BYTES).expect("plans");
    let packed = pack(&tight, &root.join("out2")).expect("packs");
    let members = open_with_the_zip_crate(&packed.path);
    let kept = String::from_utf8_lossy(&members[&format!("agent/mcp-{day}.jsonl")]).into_owned();
    assert!(
        kept.contains("tool_c") && !kept.contains("tool_a"),
        "the newest record is kept: {kept}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// A real journal holding a `Snapshot` of a real engine: the bundle carries `engine_snapshot.json`, the
/// per-engine counts, and the stored `state_hash` beside the one recomputed from the engines.
#[test]
fn a_real_snapshot_gives_the_engines_and_both_state_hashes() {
    use vike_execution::testing::RecordingClient;
    use vike_execution::{Account, BalanceMode, Engine};
    use vike_risk::RiskGate;

    let root = temp_root("snapshot");
    let journal = root.join("journal");
    std::fs::create_dir_all(&journal).unwrap();
    let engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(vike_model::RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Sim,
        "BTCUSDT",
    );
    let engines = vec![engine.snapshot_state()];
    let hash = vike_execution::state_hash(&engines);
    let config = vike_journal::JournalFileConfig { segment_bytes: 64 * 1024, flush_every: 1 };
    let mut writer = vike_journal::Journal::open(&journal, config).expect("a journal");
    let books = vike_journal::JournalSnapshotBooks::default();
    writer.append_snap(1, &engines, "sess", 7, 9, books.parts(), hash).expect("a snapshot");
    drop(writer);

    let now = vike_model::now_ms() + 60_000;
    let options = Options { journal_dir: Some(journal), ..Options::new(now) };
    let bundle = plan(&options).expect("plans");
    let packed = pack(&bundle, &root.join("out")).expect("packs");
    let members = open_with_the_zip_crate(&packed.path);
    let manifest: SupportManifest = serde_json::from_slice(&members["manifest.json"]).unwrap();
    let state = &manifest.engine_state;
    assert!(state.reachable, "{state:?}");
    assert_eq!((state.state_hash_stored, state.state_hash_recomputed), (Some(hash), Some(hash)));
    assert_eq!(state.engine_count, 1);
    assert_eq!(
        (state.engines[0].venue.as_str(), state.engines[0].symbol.as_str()),
        ("sim", "BTCUSDT")
    );
    assert_eq!(state.snapshot_archive.as_deref(), Some("engine_snapshot.json"));
    let snapshot: serde_json::Value =
        serde_json::from_slice(&members["engine_snapshot.json"]).expect("the engines, as JSON");
    assert_eq!(snapshot.as_array().map(Vec::len), Some(1), "{snapshot}");
    assert_eq!(snapshot[0]["symbol"], "BTCUSDT", "{snapshot}");
    assert!(members.keys().any(|n| n.starts_with("journal/journal-")), "{:?}", members.keys());

    let _ = std::fs::remove_dir_all(&root);
}

/// The zip opens in the standard tools, not only in the `zip` crate: Python's `zipfile` and `unzip -t`
/// test every member's CRC. A box without one says so on stderr and checks the other.
#[test]
fn a_packed_bundle_passes_pythons_zipfile_and_unzip_t() {
    let root = temp_root("tools");
    let now = vike_model::now_ms() + 1_000;
    let packed = pack(&plan(&planted_project(&root, now)).expect("plans"), &root.join("out"))
        .expect("packs");
    let path = packed.path.to_str().expect("a UTF-8 path");
    let mut checked = 0;
    for (tool, args) in
        [("python3", vec!["-I", "-m", "zipfile", "-t", path]), ("unzip", vec!["-t", path])]
    {
        match std::process::Command::new(tool).args(&args).output() {
            Ok(out) => {
                let said = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                assert!(out.status.success(), "{tool} refuses the bundle: {said}");
                checked += 1;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!(
                    "SKIPPED {tool}: not on this machine, so the bundle was not checked with it"
                );
            }
            Err(e) => panic!("{tool} could not run: {e}"),
        }
    }
    if checked == 0 {
        eprintln!("SKIPPED: neither python3 nor unzip is on this machine");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The bundle's cap is the one the GUI's send holds a file to: if one moved alone, the GUI would pack a
/// bundle its Send then refuses.
#[test]
fn the_bundle_cap_is_the_attachment_cap() {
    assert_eq!(BUNDLE_CAP_BYTES, vike_alerting::ATTACHMENT_CAP_BYTES);
}

/// The OS's host name a door hands in is masked with no `HOSTNAME` in its environment (a shell exports
/// none), and the manifest's environment gains no entry for it.
#[test]
fn the_os_host_name_is_masked_with_no_hostname_in_the_environment() {
    let root = temp_root("host_name");
    let options = Options {
        host_name: Some("vike-xyz".to_string()),
        env: vec![("USER".to_string(), "someone".to_string())],
        parts: vec![Part {
            name: "journal_slice.txt".to_string(),
            what: "journald".to_string(),
            text: "2026-11-26T10:00:00+0000 vike-xyz vike-tradehub[7]: up".to_string(),
        }],
        ..Options::new(vike_model::now_ms())
    };
    let packed = pack(&plan(&options).expect("plans"), &root.join("out")).expect("packs");
    let members = open_with_the_zip_crate(&packed.path);
    let slice = String::from_utf8_lossy(&members["journal_slice.txt"]).into_owned();
    assert_eq!(slice, "2026-11-26T10:00:00+0000 <address> vike-tradehub[7]: up");
    let manifest = String::from_utf8_lossy(&members["manifest.json"]).into_owned();
    assert!(!manifest.contains("vike-xyz") && !manifest.contains("HOSTNAME"), "{manifest}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A door's part names a plain file of the zip's root, once, and none the bundle writes itself.
#[test]
fn a_part_with_a_bad_or_taken_name_is_refused() {
    let part =
        |name: &str| Part { name: name.to_string(), what: "w".to_string(), text: "t".to_string() };
    for bad in ["", ".hidden", "../x", "a/b", "a\\b", "manifest.json", "note.txt", "processes.txt"]
    {
        let options = Options { parts: vec![part(bad)], ..Options::new(0) };
        assert!(matches!(plan(&options), Err(SupportError::PartName(n)) if n == bad), "{bad:?}");
    }
    let twice =
        Options { parts: vec![part("health.json"), part("health.json")], ..Options::new(0) };
    assert!(matches!(plan(&twice), Err(SupportError::PartName(_))));
    let fine =
        Options { parts: vec![part("config_show.txt"), part("health.json")], ..Options::new(0) };
    assert!(plan(&fine).is_ok());
}

/// An empty window takes nothing from the journal or the logs, yet the bundle still holds a valid
/// manifest.
#[test]
fn an_empty_window_takes_no_source_and_still_has_a_manifest() {
    let root = temp_root("empty");
    let now = vike_model::now_ms() + 60_000;
    let options = Options { since: Duration::from_millis(0), ..planted_project(&root, now) };
    let bundle = plan(&options).expect("plans");
    let names: Vec<&str> = bundle.files.iter().map(|f| f.name.as_str()).collect();
    assert!(
        names.iter().all(|n| !n.starts_with("journal/")
            && !n.starts_with("logs/")
            && !n.starts_with("agent/")),
        "{names:?}"
    );
    assert_eq!(names.last(), Some(&"manifest.json"));

    let _ = std::fs::remove_dir_all(&root);
}

// ---- the run profile: the ACTIVE `run` row, never a file ----

/// The bundle pins the row the daemon loads: its name, the hash of the rendered body (before masking),
/// a masked copy, and whether it validates. The journal it takes is the `config.journal_dir` row's (the
/// door resolves it into `journal_dir`), never the run profile's: a profile names no directory
/// (decision 0111, amended 2026-10-11).
#[test]
fn the_active_run_row_is_pinned_and_masked() {
    let toml = "[risk]\norder_value_max = 5000.0\nposition_value_max = 25000.0\n\n\
                [sinks.journal]\nsnapshot_every = 64\n# api_secret = \"PLANTEDSECRETSEVEN\"\n"
        .to_string();
    let options = Options {
        run_profile: Some(Ok(SupportProfileRunRow {
            name: "run-live".to_string(),
            toml: toml.clone(),
        })),
        ..Options::new(vike_model::now_ms())
    };
    let root = temp_root("row");
    let packed = pack(&plan(&options).expect("plans"), &root).expect("packs");
    let members = open_with_the_zip_crate(&packed.path);
    let manifest: SupportManifest = serde_json::from_slice(&members["manifest.json"]).unwrap();

    let p = manifest.profile.expect("an active row is captured");
    assert_eq!(p.row, "run-live");
    assert!(p.loaded && p.valid, "{p:?}");
    assert_eq!(p.archive_name.as_deref(), Some("profile.toml"));
    // The hash is of the MASKED copy beside it, so it is no oracle for a masked value.
    assert_eq!(
        p.sha_fnv1a64.as_deref(),
        Some(vike_utility::fnv::fnv1a64_hex(&members["profile.toml"]).as_str())
    );
    assert_ne!(p.sha_fnv1a64, Some(vike_utility::fnv::fnv1a64_hex(toml.as_bytes())));
    let copy = String::from_utf8_lossy(&members["profile.toml"]).into_owned();
    assert!(copy.contains("order_value_max = 5000.0") && !copy.contains("PLANTEDSECRET"), "{copy}");
    assert!(!manifest.engine_state.reachable, "no journal directory was handed in");

    let _ = std::fs::remove_dir_all(&root);
}

/// A settings store that EXISTS and cannot be read is recorded as such in the manifest — never
/// left out as if no run profile were in force.
#[test]
fn an_unreadable_store_is_recorded_not_skipped() {
    let options = Options {
        run_profile: Some(Err("the settings database could not be read".to_string())),
        ..Options::new(vike_model::now_ms())
    };
    let root = temp_root("unreadable");
    let packed = pack(&plan(&options).expect("plans"), &root).expect("packs");
    let members = open_with_the_zip_crate(&packed.path);
    let manifest: SupportManifest = serde_json::from_slice(&members["manifest.json"]).unwrap();
    let p = manifest.profile.expect("the failure is part of the evidence");
    assert!(!p.loaded && !p.valid);
    assert!(p.error.as_deref().is_some_and(|e| e.contains("could not be read")), "{p:?}");
    assert!(!members.contains_key("profile.toml"));

    let _ = std::fs::remove_dir_all(&root);
}

// ---- the program never sends anything (decision 0306, verdict 9) ----

/// No source file of this crate names a socket or an HTTP client, and its manifest names no network
/// dependency: the bundle is a file the user sends, never a send. (Test files are not read: one of them
/// binds a loopback port to prove `processes.txt` sees it.)
#[test]
fn the_crate_holds_no_network_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut dirs = vec![root.join("src")];
    let mut sources = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs")
                && !path.file_stem().is_some_and(|s| s.to_string_lossy().ends_with("_tests"))
            {
                sources.push(path);
            }
        }
    }
    assert!(sources.len() >= 7, "{sources:?}");
    for path in sources {
        let text = std::fs::read_to_string(&path).unwrap();
        for needle in [
            "TcpStream",
            "TcpListener",
            "UdpSocket",
            "ureq",
            "tungstenite",
            "vike_transport",
            "vike_alerting",
        ] {
            assert!(!text.contains(needle), "{}: names {needle}", path.display());
        }
    }
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    // The NORMAL edges only: a dev-dependency (`vike-alerting`, for the cap's pin) never ships.
    let normal = manifest
        .split("\n[dependencies]\n")
        .nth(1)
        .and_then(|rest| rest.split("\n[").next())
        .expect("a [dependencies] table");
    for line in normal.lines().filter(|l| !l.trim_start().starts_with('#')) {
        for dep in
            ["ureq", "tungstenite", "rustls", "vike-transport", "vike-alerting", "reqwest", "hyper"]
        {
            assert!(!line.starts_with(&format!("{dep} ")), "Cargo.toml depends on {dep}: {line}");
        }
    }
}
