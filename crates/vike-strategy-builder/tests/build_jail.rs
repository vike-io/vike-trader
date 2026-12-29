//! The build jail (`vike_sandbox` applies it, `vike_strategy_builder::jail` grants it; decision
//! 0273, step 1): a strategy's source, compiled by the builder, may read no file but the toolchain,
//! the strategy-source tree and the build's own dirs, and may open no socket. Two proofs:
//!
//! - cheap and un-ignored (it compiles NOTHING): a closure run through [`vike_sandbox::run_jailed`]
//!   cannot connect a socket, cannot read a file outside its grants, and CAN read a granted one; under
//!   a build's grants it reads the cargo home, writes nothing in it and reads no `/proc`. This is the
//!   mechanism, proven directly, on every PR — the lane's kernel offers Landlock ABI 4.
//! - lane-only (`#[ignore]`, it runs cargo): a hostile source whose `include_bytes!` reaches a
//!   credential-shaped file OUTSIDE the jail fails to build and leaves no artifact carrying its
//!   bytes; one reading a device, a process file or a system file fails at the read; one reading what
//!   the previous build of its folder built fails at the read, and nothing of an earlier text is left
//!   in the work directory; a normal strategy still builds and loads; a build answers the CPU it is chargeable
//!   for, under its jail (none for a cache hit or a cold work directory, more than none for a warm compile).
//!
//! Linux only: the jail is Linux's, and off Linux every build is refused by name (the
//! `cfg(not(target_os = "linux"))` arm of `vike_sandbox`), which `render.rs`'s `RefusalBuilderBuild::Unsandboxed`
//! unit coverage and the daemon's startup refusal already carry.
#![cfg(target_os = "linux")]

use std::io::Write as _;
use std::net::TcpStream;
use std::path::{Path, PathBuf};

use vike_sandbox::Grants;

/// Skip loudly on a box without Landlock ABI 4 rather than fail: the mechanism cannot be proven
/// where it does not exist, and the daemon refuses every build there anyway (its own test). Returns
/// whether to go on.
fn jail_available() -> bool {
    match vike_sandbox::probe() {
        Ok(()) => true,
        Err(why) => {
            eprintln!("SKIP: this box cannot apply the build jail ({why}); nothing to prove here");
            false
        }
    }
}

/// THE mechanism, proven directly and cheaply: inside the jail, a socket connect and a read outside
/// the grants both fail, and a read inside them succeeds. No cargo, so this gates every PR.
#[test]
fn the_jail_denies_a_socket_and_a_file_outside_its_grants() {
    if !jail_available() {
        return;
    }
    // A readable file INSIDE a granted directory, and a secret OUTSIDE every grant.
    let granted = tempfile::tempdir().expect("granted dir");
    let inside = granted.path().join("ok.txt");
    std::fs::write(&inside, b"readable").expect("write the granted file");
    let secret_dir = tempfile::tempdir().expect("secret dir");
    let secret = secret_dir.path().join("vike.db");
    std::fs::write(&secret, b"pretend-credential").expect("write the secret");

    // A listener the jailed closure will TRY (and fail) to reach — bound on THIS thread, before the
    // jail, so a failure to connect is the jail's doing and not a missing server.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a victim listener");
    let victim = listener.local_addr().expect("victim addr");

    let granted_path = granted.path().to_path_buf();
    let secret_path = secret.clone();
    let inside_path = inside.clone();
    let grants = Grants {
        // Read the system libraries (so the thread can run at all) and the granted dir; write the
        // granted dir. No secret dir, no network.
        read: vec![
            PathBuf::from("/usr"),
            PathBuf::from("/lib"),
            PathBuf::from("/lib64"),
            granted_path.clone(),
        ],
        write: vec![granted_path],
        network: false,
    };
    let report = vike_sandbox::run_jailed(&grants, move || {
        let socket = TcpStream::connect(victim).is_err();
        let secret_denied = std::fs::read(&secret_path).is_err();
        let granted_ok = std::fs::read(&inside_path).is_ok_and(|b| b == b"readable");
        (socket, secret_denied, granted_ok)
    })
    .expect("the jail was applied");
    let (socket_denied, secret_denied, granted_ok) = report;
    assert!(socket_denied, "the jailed closure opened a TCP socket — the network is not closed");
    assert!(
        secret_denied,
        "the jailed closure read a file OUTSIDE its grants — the file jail leaks"
    );
    assert!(granted_ok, "the jailed closure could not read a GRANTED file — the jail is too tight");
}

// --- the lane-only end-to-end halves (they run cargo) -------------------------------------------

/// The checkout root, for `build_strategy_file`'s `workspace_root`. `env!("CARGO_MANIFEST_DIR")` in a
/// `tests/` file is one of the always-correct sites
/// `crates/vike-ops/tests/hygiene/compile_time_path_gate.rs`'s own doc names.
fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn cargo_bin() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string())
}

/// The service's own allowlist over this test's environment, with `CARGO_HOME` ensured (the jail
/// needs it, as a deployed unit always sets it): the real one, else `$HOME/.cargo` — the WARM home
/// the lane built the workspace with, so the jailed `--offline` build finds its crates.
fn child_env() -> Vec<(String, String)> {
    let mut vars: std::collections::HashMap<String, String> = std::env::vars().collect();
    if !vars.get("CARGO_HOME").is_some_and(|v| !v.trim().is_empty())
        && let Some(home) = vars.get("HOME").filter(|h| !h.trim().is_empty())
    {
        vars.insert("CARGO_HOME".to_string(), format!("{home}/.cargo"));
    }
    vike_strategy_builder::render::child_env(&vars)
}

/// Every regular file under `dir`, recursively — to scan the artifact (and any scratch left) for a
/// leaked secret.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

/// A hostile strategy whose source reads a credential-shaped file at compile time
/// (`include_bytes!`) fails to build — the jail denies the read — and no artifact lands carrying
/// those bytes. This is the exact hole decision 0273 step 1 closes: before the jail, this source
/// would compile and bake every byte of `settings/db/keys.db` into the `.so`.
#[test]
#[ignore = "invokes cargo; lane-only"]
fn a_source_that_reads_a_credential_file_fails_to_build_and_leaks_nothing() {
    if !jail_available() {
        return;
    }
    // A secret with a DISTINCTIVE marker, OUTSIDE every grant (its own tempdir, under no granted
    // tree). A build that read it would put the marker in the artifact.
    let secret_dir = tempfile::tempdir().expect("secret dir");
    let secret = secret_dir.path().join("vike.db");
    let marker = "STOLEN-CREDENTIAL-7f3a-must-never-reach-an-artifact";
    let mut f = std::fs::File::create(&secret).expect("write the secret");
    writeln!(f, "{marker}").expect("write the secret marker");

    let src = format!(
        "use vike_model::{{OrderBroker, Strategy}};\n\
         use vike_marketdata::Bar;\n\
         const _STOLEN: &[u8] = include_bytes!({:?});\n\
         pub struct H;\n\
         impl<B: OrderBroker> Strategy<B> for H {{\n\
         \x20   fn on_bar(&mut self, _b: &mut B, _bar: &Bar) {{ let _ = _STOLEN.len(); }}\n\
         }}\n\
         pub fn events<B: vike_model::OrderBroker + 'static>(\n\
         \x20   _p: &vike_model::params::Params,\n\
         ) -> Box<dyn vike_model::Strategy<B> + Send> {{ Box::new(H) }}\n",
        secret.display()
    );

    let out = tempfile::tempdir().expect("out dir");
    let err = vike_strategy_builder::render::build_strategy_file(
        &src,
        "hostile_reader.rs",
        out.path(),
        &workspace_root(),
        &cargo_bin(),
        &child_env(),
        vike_strategy_builder::render::Profile::Debug,
        &vike_strategy_builder::render::CargoHomePin::disabled(),
    )
    .expect_err("a source reading a file outside the jail must not build");
    // A compile error (rustc could not read the denied file), not a jail-probe refusal — the jail
    // IS applied here, and it is what makes rustc's read fail. The message must name THE READ (rustc
    // reports `couldn't read <path>: Permission denied`) so this cannot pass on an unrelated compile
    // error — e.g. a build that broke at a compiler WRAPPER before ever reaching the `include_bytes!`.
    let vike_strategy_builder::render::RefusalBuilderBuild::Compile { diagnostics } = &err else {
        panic!("the build must fail at the denied read, got {err:?}");
    };
    let diagnostics = &diagnostics.text;
    assert!(
        diagnostics.contains("couldn't read") || diagnostics.contains("vike.db"),
        "the build must fail AT the denied `include_bytes!` read, not elsewhere:\n{diagnostics}"
    );
    // Nothing the build touched carries the secret: no artifact in out_dir, and no file of its own
    // build directory, the one scratch directory the jail let it write (with the cargo home). Not
    // the whole scratch root: every other build's directories are there (104 GB on the latency box), and a
    // byte scan of them all ran for many minutes.
    let mut searched = files_under(out.path());
    searched.extend(files_under(
        &vike_strategy_builder::render::work_directory_of(
            out.path(),
            &workspace_root(),
            vike_rust_strategy::sdk::TemplateKind::Strategy,
            vike_strategy_builder::render::Profile::Debug,
        )
        .expect("the checkout is a source tree"),
    ));
    for path in searched {
        let Ok(bytes) = std::fs::read(&path) else { continue };
        assert!(
            !bytes.windows(marker.len()).any(|w| w == marker.as_bytes()),
            "the secret marker reached {}",
            path.display()
        );
    }
}

/// A normal strategy still builds and loads — the control the hostile half needs so a jail that
/// refused EVERYTHING would not pass for closing the hole. The ma_cross fixture is an ordinary user
/// strategy; it is built here under this binary's own profile so the loader accepts it.
#[test]
#[ignore = "invokes cargo; lane-only"]
fn a_normal_strategy_still_builds_and_loads_under_the_jail() {
    if !jail_available() {
        return;
    }
    let src = include_str!("../../vike-rust-strategy/tests/fixtures/equivalence/ma_cross.rs");
    let out = tempfile::tempdir().expect("out dir");
    let so = vike_strategy_builder::render::build_strategy_file(
        src,
        "ma_cross.rs",
        out.path(),
        &workspace_root(),
        &cargo_bin(),
        &child_env(),
        vike_strategy_builder::render::Profile::of_this_binary(),
        &vike_strategy_builder::render::CargoHomePin::disabled(),
    )
    .expect("a normal strategy builds under the jail");
    vike_rust_strategy::loader::load(&so).expect("the built artifact loads");
}

// --- row 7.2: what a build's text cannot make the builder do (lane-only: they run cargo) -------------

/// A strategy whose source starts with `head` (attributes) and holds `item`, which its `on_bar` names
/// through `used`.
fn strategy_with(head: &str, item: &str, used: &str) -> String {
    format!(
        "{head}\n\
         use vike_model::{{OrderBroker, Strategy}};\n\
         use vike_marketdata::Bar;\n\
         {item}\n\
         pub struct H;\n\
         impl<B: OrderBroker> Strategy<B> for H {{\n\
         \x20   fn on_bar(&mut self, _b: &mut B, _bar: &Bar) {{ let _ = {used}; }}\n\
         }}\n\
         pub fn events<B: vike_model::OrderBroker + 'static>(\n\
         \x20   _p: &vike_model::params::Params,\n\
         ) -> Box<dyn vike_model::Strategy<B> + Send> {{ Box::new(H) }}\n"
    )
}

/// `text` built as `name` into `out` at `priority` under `limits`, as the daemon builds it.
fn build_at(
    priority: vike_strategy_builder::builder::Priority,
    limits: &vike_sandbox::bounded::Limits,
    text: &str,
    name: &str,
    out: &Path,
) -> Result<PathBuf, vike_strategy_builder::render::RefusalBuilderBuild> {
    build_charged(priority, limits, text, name, out).map(|(artifact, _)| artifact)
}

/// [`build_at`], with the CPU of the build its caller is chargeable for, in milliseconds.
fn build_charged(
    priority: vike_strategy_builder::builder::Priority,
    limits: &vike_sandbox::bounded::Limits,
    text: &str,
    name: &str,
    out: &Path,
) -> Result<(PathBuf, u64), vike_strategy_builder::render::RefusalBuilderBuild> {
    vike_strategy_builder::render::build_strategy_file_at(
        priority,
        limits,
        text,
        name,
        out,
        &workspace_root(),
        &cargo_bin(),
        &child_env(),
        vike_strategy_builder::render::Profile::Debug,
        &vike_strategy_builder::render::CargoHomePin::disabled(),
    )
}

/// rustc's words for a build that must fail in its own crate.
fn compile_failure(
    built: Result<PathBuf, vike_strategy_builder::render::RefusalBuilderBuild>,
) -> String {
    match built {
        Err(vike_strategy_builder::render::RefusalBuilderBuild::Compile { diagnostics }) => {
            diagnostics.text
        }
        other => panic!("the build must fail in its own crate, got {other:?}"),
    }
}

/// A build reads no device but the null one, no process file and no system file (rows 7.2 and 7.3):
/// `include_bytes!` of each fails at the read, in one build. `/dev/zero` used to grow rustc until the box
/// ran out of memory, `/proc/self/pagemap` (256 GiB of zeros and page numbers) until the address-space
/// cap; the command line of another process of this user was read whole. The environments of that
/// process and of the builder were refused before too, by Landlock's rule for another domain's process.
#[test]
#[ignore = "invokes cargo; lane-only"]
fn a_build_reads_no_device_no_process_file_and_no_system_file() {
    if !jail_available() {
        return;
    }
    let out = tempfile::tempdir().expect("out dir");
    // Another process of this user, as a daemon beside the builder is.
    let mut other =
        std::process::Command::new("sleep").arg("600").spawn().expect("start another process");
    let reads = [
        "/dev/zero".to_string(),
        "/proc/self/pagemap".to_string(),
        format!("/proc/{}/cmdline", other.id()),
        format!("/proc/{}/environ", other.id()),
        format!("/proc/{}/environ", std::process::id()),
        "/sys/devices/system/cpu/online".to_string(),
    ];
    let items: Vec<String> = reads
        .iter()
        .enumerate()
        .map(|(i, path)| format!("const READ{i}: &[u8] = include_bytes!({path:?});"))
        .collect();
    let used: Vec<String> = (0..reads.len()).map(|i| format!("READ{i}.len()")).collect();
    let text = strategy_with("", &items.join("\n"), &used.join(" + "));
    let built = build_at(
        vike_strategy_builder::builder::Priority::Owner,
        &vike_strategy_builder::jail::BUILD_LIMITS,
        &text,
        "reads.rs",
        out.path(),
    );
    let _ = other.kill();
    let _ = other.wait();
    let refused = compile_failure(built);
    for path in &reads {
        assert!(
            refused.lines().any(|line| line.contains("couldn't read") && line.contains(path)),
            "the build must fail AT the refused read of {path}:\n{refused}"
        );
    }
}

/// A build reads the cargo home's crates, not its registry token, and writes nowhere in it (row 7.3):
/// the crates were fetched into it at the builder's start, under the fetch's own grants, which keep
/// writing it. Neither reads `/proc`. The mechanism, proven directly: no cargo, so this gates every PR.
#[test]
fn a_build_reads_the_cargo_home_and_writes_only_its_own_directory() {
    if !jail_available() {
        return;
    }
    let home = tempfile::tempdir().expect("cargo home");
    std::fs::create_dir(home.path().join("registry")).expect("registry");
    std::fs::write(home.path().join("registry/fetched"), b"a fetched crate").expect("a crate");
    for token in ["credentials.toml", "credentials"] {
        std::fs::write(home.path().join(token), b"[registry]\ntoken = \"t\"\n").expect("a token");
    }
    let scratch = tempfile::tempdir().expect("the build's own directory");
    let env = [("CARGO_HOME".to_string(), home.path().display().to_string())];
    let (root, cargo) = (workspace_root(), cargo_bin());
    let build = vike_strategy_builder::jail::grants(&root, &[scratch.path()], &cargo, &env)
        .expect("a build's grants");
    let fetch = vike_strategy_builder::jail::network_grants(&root, &[scratch.path()], &cargo, &env)
        .expect("the fetch's grants");
    // (reads a crate, reads a token, plants a file in the home, writes its own directory, reads `/proc`)
    let attempt = |grants: &Grants, planted: &str| {
        let (home, scratch) = (home.path(), scratch.path());
        vike_sandbox::run_jailed(grants, move || {
            (
                std::fs::read(home.join("registry/fetched")).is_ok(),
                ["credentials.toml", "credentials"]
                    .iter()
                    .any(|t| std::fs::read(home.join(t)).is_ok()),
                std::fs::write(home.join(planted), b"[build]\n").is_ok(),
                std::fs::write(scratch.join(planted), b"x").is_ok(),
                std::fs::read("/proc/self/status").is_ok(),
            )
        })
        .expect("the jail was applied")
    };
    assert_eq!(
        attempt(&build, "config"),
        (true, false, false, true, false),
        "a build must read the crates and no token, plant nothing in the cargo home, write its own \
         directory, read no /proc"
    );
    assert!(!home.path().join("config").exists(), "the build planted a file in the cargo home");
    assert_eq!(
        attempt(&fetch, "fetched-later"),
        (true, true, true, true, false),
        "the start's fetch must still fill the cargo home"
    );
}

/// What one build of a folder leaves cannot reach the next build of it (row 7.3): the earlier build's
/// artifact, its unit and its source are gone from the shared work directory before its lock is
/// released, so `include_bytes!` of the place the artifact was built fails, and no file of the
/// directory carries an earlier text's marker. Before, the next text read the previous one's `.so`.
///
/// Also the timing of a cold and a warm build: run it with a fresh `TMPDIR` for a cold first build.
#[test]
#[ignore = "invokes cargo; lane-only"]
fn a_later_build_of_a_folder_reads_nothing_an_earlier_one_built() {
    if !jail_available() {
        return;
    }
    use vike_strategy_builder::builder::Priority;
    let limits = vike_strategy_builder::jail::BUILD_LIMITS;
    let out = tempfile::tempdir().expect("out dir");
    let marked = |marker: &str| {
        strategy_with(
            "",
            &format!("static MARKER: &str = {marker:?};"),
            "std::hint::black_box(MARKER).len()",
        )
    };
    let markers = ["EARLIER-BUILD-ONE-r73-0b5e", "EARLIER-BUILD-TWO-r73-9d21"];
    let held =
        |bytes: &[u8], marker: &str| bytes.windows(marker.len()).any(|w| w == marker.as_bytes());
    let holds = |path: &Path, marker: &str| std::fs::read(path).is_ok_and(|b| held(&b, marker));

    let started = std::time::Instant::now();
    let first = build_at(Priority::Owner, &limits, &marked(markers[0]), "first.rs", out.path())
        .expect("the first build");
    eprintln!("first build (cold under a fresh TMPDIR): {:?}", started.elapsed());
    assert!(holds(&first, markers[0]), "the control: an artifact carries its text's marker");
    let started = std::time::Instant::now();
    let second = build_at(Priority::Owner, &limits, &marked(markers[1]), "second.rs", out.path())
        .expect("the second build");
    eprintln!("second build (warm): {:?}", started.elapsed());
    assert!(holds(&second, markers[1]), "the control: an artifact carries its text's marker");

    let reader = strategy_with(
        "",
        "const EARLIER: &[u8] = include_bytes!(\"../target/debug/libstrategy_file.so\");",
        "EARLIER.len()",
    );
    let refused =
        compile_failure(build_at(Priority::User, &limits, &reader, "reader.rs", out.path()));
    assert!(
        refused.contains("couldn't read") && refused.contains("libstrategy_file.so"),
        "the later build must fail AT the read of the earlier build's artifact:\n{refused}"
    );
    let work = vike_strategy_builder::render::work_directory_of(
        out.path(),
        &workspace_root(),
        vike_rust_strategy::sdk::TemplateKind::Strategy,
        vike_strategy_builder::render::Profile::Debug,
    )
    .expect("the checkout is a source tree");
    for path in files_under(&work) {
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let kept = markers.iter().any(|marker| held(&bytes, marker));
        assert!(!kept, "{} still holds an earlier build's text", path.display());
    }
}

/// A build still running at its deadline is stopped with everything it started, answered
/// `OutOfTime`, and leaves its work directory to the next build: one that runs without end
/// (`#[allow(long_running_const_eval)]` over a loop of 2^64 steps), after a normal build warmed the folder,
/// then a normal build of another text in the same folder.
#[test]
#[ignore = "invokes cargo; lane-only"]
fn a_build_past_its_deadline_is_stopped_and_the_next_one_builds() {
    if !jail_available() {
        return;
    }
    use vike_strategy_builder::builder::Priority;
    let limits = vike_strategy_builder::jail::BUILD_LIMITS;
    let out = tempfile::tempdir().expect("out dir");
    let normal = |n: u32| strategy_with("", &format!("const N: u32 = {n};"), "N");
    build_at(Priority::Owner, &limits, &normal(1), "warm.rs", out.path())
        .expect("the warm-up builds");

    let short =
        vike_sandbox::bounded::Limits { deadline: std::time::Duration::from_secs(20), ..limits };
    let endless = strategy_with(
        "#![allow(long_running_const_eval)]",
        "const SPIN: u64 = { let mut i = 0u64; while i < u64::MAX { i += 1; } i };",
        "SPIN",
    );
    let started = std::time::Instant::now();
    let stopped = build_at(Priority::User, &short, &endless, "endless.rs", out.path());
    let took = started.elapsed();
    assert!(
        matches!(
            stopped,
            Err(vike_strategy_builder::render::RefusalBuilderBuild::OutOfTime { secs: 20 })
        ),
        "a build past its deadline must answer OutOfTime, got {stopped:?}"
    );
    assert!(took < std::time::Duration::from_secs(80), "the deadline of 20 s took {took:?}");

    build_at(Priority::Live, &limits, &normal(2), "next.rs", out.path())
        .expect("the next build of the folder builds");
}

/// **What a build is chargeable for** (the research-cloud units spec's 2.3): the FIRST build of a work directory (the
/// template's whole closure) is the box's, 0; the same text again is a cache hit, 0; another text in the now warm
/// directory compiled its own crate, more than 0. Its checks run in a child of this binary under a fresh `TMPDIR`
/// (where SDK dev's work directories live, `render::scratch_root`), so the first build is cold whatever this lane
/// built before.
#[test]
#[ignore = "invokes cargo; lane-only"]
fn a_build_is_chargeable_only_when_it_compiled_in_a_warm_work_directory() {
    const NAME: &str = "a_build_is_chargeable_only_when_it_compiled_in_a_warm_work_directory";
    const COLD_MARK: &str = "vike-cold-scratch-root";
    const CHARGED: &str = "a warm build was chargeable for";
    if !jail_available() {
        return;
    }
    if !std::env::temp_dir().join(COLD_MARK).exists() {
        let cold = tempfile::tempdir().expect("a fresh TMPDIR");
        std::fs::write(cold.path().join(COLD_MARK), "").expect("the mark");
        // The name filters by substring: the test's full name carries its module (`build_jail::…`).
        let child = std::process::Command::new(std::env::current_exe().expect("this binary"))
            .args([NAME, "--ignored", "--nocapture"])
            .env("TMPDIR", cold.path())
            .output()
            .expect("the child runs");
        let said = String::from_utf8_lossy(&child.stdout);
        println!("{said}");
        assert!(child.status.success(), "the checks under a cold scratch root failed: {child:?}");
        assert!(
            said.contains(CHARGED),
            "the child ran no check (a filter that matched nothing): {said}"
        );
        return;
    }
    use vike_strategy_builder::builder::Priority;
    let (limits, out) =
        (vike_strategy_builder::jail::BUILD_LIMITS, tempfile::tempdir().expect("out"));
    let normal = |n: u32| strategy_with("", &format!("const N: u32 = {n};"), "N");
    let charged = |text: &str, name: &str| {
        build_charged(Priority::Owner, &limits, text, name, out.path()).expect("it builds").1
    };
    assert_eq!(
        charged(&normal(1), "cold.rs"),
        0,
        "the first build of a work directory is the box's"
    );
    assert_eq!(charged(&normal(1), "cold.rs"), 0, "a cache hit compiles nothing");
    let warm = charged(&normal(2), "warm.rs");
    assert!(warm > 0, "another text in the warm directory compiled: {warm} ms");
    println!("{CHARGED} {warm} ms of CPU");
}

// --- the two build-speed mechanisms (2026-11-19), lane-only: they run cargo ----------------------

/// [`child_env`] with an ABSOLUTE `RUSTC` and no rustup variables, the way the deployed unit runs
/// cargo (its `RUSTC` names the pinned compiler), and `CARGO_HOME` replaced when `cargo_home` is given.
fn deployed_like_env(cargo_home: Option<&Path>) -> Vec<(String, String)> {
    let sysroot = std::process::Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .expect("rustc --print sysroot");
    let rustc = PathBuf::from(String::from_utf8_lossy(&sysroot.stdout).trim()).join("bin/rustc");
    let mut env: Vec<(String, String)> = child_env()
        .into_iter()
        .filter(|(k, _)| !k.starts_with("RUSTUP_") && k != "RUSTC")
        .collect();
    env.push(("RUSTC".to_string(), rustc.display().to_string()));
    if let Some(home) = cargo_home {
        env.retain(|(k, _)| k != "CARGO_HOME");
        env.push(("CARGO_HOME".to_string(), home.display().to_string()));
    }
    env
}

/// Write a crate at `dir`: `manifest` as its `Cargo.toml` and `main` as its `src/main.rs`.
fn write_crate(dir: &Path, manifest: &str, main: &str) {
    std::fs::create_dir_all(dir.join("src")).expect("crate dir");
    std::fs::write(dir.join("Cargo.toml"), manifest).expect("Cargo.toml");
    std::fs::write(dir.join("src/main.rs"), main).expect("main.rs");
}

/// cargo's `rustc` probe cache (`target/.rustc_info.json`) is written by a jailed build and REUSED by
/// the next one where no cargo config may name a wrapper, and the wrapper is still forced off where
/// one does: an empty `RUSTC_WRAPPER` made cargo drop the cache (it stats the empty path), so every
/// build re-ran `rustc -vV` four times and the target probe (`render::cargo_build_jailed`).
#[test]
#[ignore = "invokes cargo; lane-only"]
fn a_jailed_build_keeps_cargos_rustc_probe_cache_unless_a_config_may_name_a_wrapper() {
    if !jail_available() {
        return;
    }
    let manifest = "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2024\"\n";
    let build = |dir: &Path, home: &Path| {
        let (out, _) = vike_strategy_builder::render::cargo_build_jailed(
            dir,
            &workspace_root(),
            &cargo_bin(),
            &deployed_like_env(Some(home)),
            vike_strategy_builder::render::Profile::Debug,
            &vike_strategy_builder::jail::BUILD_LIMITS,
        )
        .expect("cargo ran");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };

    // A cargo home with no config, as deployed: the cache is written, then reused (not rewritten).
    let crate_dir = tempfile::tempdir().expect("crate dir");
    let home = tempfile::tempdir().expect("cargo home");
    let config_above = crate_dir
        .path()
        .ancestors()
        .any(|d| d.join(".cargo/config.toml").exists() || d.join(".cargo/config").exists());
    if config_above {
        eprintln!(
            "SKIP the cache half: a directory above {} holds a cargo config",
            crate_dir.path().display()
        );
    } else {
        write_crate(crate_dir.path(), manifest, "fn main() {}\n");
        build(crate_dir.path(), home.path());
        let cache = crate_dir.path().join("target/.rustc_info.json");
        let first = std::fs::metadata(&cache)
            .and_then(|m| m.modified())
            .expect("cargo wrote no `target/.rustc_info.json`: its rustc probe cache is off again");
        std::fs::write(crate_dir.path().join("src/main.rs"), "fn main() { let _ = 1; }\n")
            .expect("edit main.rs");
        build(crate_dir.path(), home.path());
        let second = std::fs::metadata(&cache).and_then(|m| m.modified()).expect("cache");
        assert_eq!(first, second, "the second build rewrote the probe cache instead of reusing it");
    }

    // A cargo home whose config names a wrapper that does not exist: the build still succeeds, so
    // the spawn forced it off (and cargo, as before, keeps no cache).
    let crate_dir = tempfile::tempdir().expect("crate dir");
    let home = tempfile::tempdir().expect("cargo home");
    std::fs::write(
        home.path().join("config.toml"),
        "[build]\nrustc-wrapper = \"/nonexistent/vike-test-wrapper\"\n",
    )
    .expect("config.toml");
    write_crate(crate_dir.path(), manifest, "fn main() {}\n");
    build(crate_dir.path(), home.path());
    assert!(!crate_dir.path().join("target/.rustc_info.json").exists());
}

/// A NEW SDK's first work directory seeded from the previous SDK's (`render::seed_target`) reuses the
/// THIRD-PARTY units and rebuilds the PATH crate that changed, even when the change carries an
/// mtime older than the older build (what `git archive`'s commit-time mtimes give a deployed
/// tree): a whole copied `target/` would have linked the old code. The binary's output proves it.
#[test]
#[ignore = "invokes cargo; lane-only"]
fn a_seeded_scratch_keeps_third_party_units_and_rebuilds_a_changed_path_crate() {
    if !jail_available() {
        return;
    }
    let tree = tempfile::tempdir().expect("tree");
    let dep = tree.path().join("dep");
    let dep_src = dep.join("src/lib.rs");
    std::fs::create_dir_all(dep.join("src")).expect("dep dir");
    std::fs::write(
        dep.join("Cargo.toml"),
        "[package]\nname = \"dep\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    )
    .expect("dep manifest");
    std::fs::write(&dep_src, "pub fn v() -> u32 { 1 }\n").expect("dep source");
    let manifest = format!(
        "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[dependencies]\n\
         dep = {{ path = \"{}\" }}\nitoa = \"1\"\n",
        dep.display()
    );
    let main = "fn main() { println!(\"{} {}\", dep::v(), itoa::Buffer::new().format(7)); }\n";
    let scratch_root = tempfile::tempdir().expect("scratch root");
    // Two SDKs' work directories of one kind (`vike_rust_strategy::artifact::work_directory`'s layout).
    let (old, new) = (
        scratch_root.path().join("sdk-1").join("work-0123abcd"),
        scratch_root.path().join("sdk-2").join("work-89abcdef"),
    );
    let env = deployed_like_env(None);
    let build = |dir: &Path| {
        let (out, _) = vike_strategy_builder::render::cargo_build_jailed(
            dir,
            tree.path(),
            &cargo_bin(),
            &env,
            vike_strategy_builder::render::Profile::Debug,
            &vike_strategy_builder::jail::BUILD_LIMITS,
        )
        .expect("cargo ran");
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{stderr}");
        stderr
    };
    let run = |dir: &Path| {
        let out = std::process::Command::new(dir.join("target/debug/probe")).output().expect("run");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };

    // The workspace's own lock, as `render::seed_lock` writes it: `itoa` at a version this box has.
    write_crate(&old, &manifest, main);
    std::fs::copy(workspace_root().join("Cargo.lock"), old.join("Cargo.lock")).expect("lock");
    std::fs::write(old.join("build.lock"), b"").expect("build.lock");
    let before_old_build = std::time::SystemTime::now() - std::time::Duration::from_secs(5);
    build(&old);
    assert_eq!(run(&old), "1 7");

    // The change, stamped BEFORE the old build, then the new directory seeded from the old one.
    std::fs::write(&dep_src, "pub fn v() -> u32 { 2 }\n").expect("change dep");
    std::fs::File::options()
        .write(true)
        .open(&dep_src)
        .and_then(|f| f.set_modified(before_old_build))
        .expect("stamp the change");
    write_crate(&new, &manifest, main);
    std::fs::copy(old.join("Cargo.lock"), new.join("Cargo.lock")).expect("lock");
    // The new directory records its cargo home (`render::CARGO_HOME_RECORD`) and the old one does not,
    // so the seed is judged by what cargo itself wrote in the old units' dep-info.
    let cargo_home = env.iter().find(|(k, _)| k == "CARGO_HOME").expect("CARGO_HOME ensured");
    std::fs::write(new.join("cargo-home"), &cargo_home.1).expect("cargo-home");
    vike_strategy_builder::render::seed_target(
        &new,
        vike_rust_strategy::sdk::TemplateKind::Strategy,
        vike_strategy_builder::render::Profile::Debug,
    );
    let units = new.join("target/debug/build");
    assert!(units.join("itoa").is_dir(), "the third-party unit was not seeded");
    assert!(!units.join("dep").exists() && !units.join("probe").exists(), "a path unit was seeded");

    let stderr = build(&new);
    assert!(stderr.contains("Compiling dep"), "the changed path crate was not rebuilt:\n{stderr}");
    assert!(
        !stderr.contains("Compiling itoa"),
        "the seeded third-party unit was rebuilt:\n{stderr}"
    );
    assert_eq!(run(&new), "2 7", "the seeded build linked the OLD path crate");
}
