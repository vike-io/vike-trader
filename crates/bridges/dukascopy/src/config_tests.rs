use super::*;

use vike_secrets::account_credentials::CredentialFields;
use vike_secrets::venue_setting::VenueSettings;
use vike_venues::credential_schema::{KeyFieldOwner, schema_for};
use vike_venues::venue_urls::{VenueUrls, seed_url};

/// The account's credentials, as a start is handed them.
fn account(fields: &CredentialFields) -> AccountCredentials<'_> {
    AccountCredentials::new(Some(1), Some(fields), None)
}

/// The release's addresses, as a box with a fresh `venue_url` table holds them.
fn seeded() -> VenueSettings {
    VenueSettings::default().with_urls(VenueUrls::seed("dukascopy"))
}

/// One `dukascopy demo login rest jnlp` address row holding `url`.
fn demo_jnlp(url: &str) -> VenueSettings {
    VenueSettings::default().with_urls(VenueUrls::from_rows(
        "dukascopy",
        [("dukascopy", UrlType::Demo, UrlChannel::Login, UrlProtocol::Rest, "jnlp", url)],
    ))
}

/// **The fields are the key schema's**: the loader requires exactly the dukascopy row's required
/// ACCOUNT fields, so the GUI's form writes what the loader reads.
#[test]
fn the_fields_are_the_key_schemas() {
    let schema = schema_for(crate::reconcile::VENUE.word()).expect("a dukascopy row");
    assert_eq!(schema.required(KeyFieldOwner::Account), [LOGIN, PASSWORD]);
    assert!(schema.required(KeyFieldOwner::Venue).is_empty(), "no venue-held field on this venue");
}

#[test]
fn gate_and_no_password_leak() {
    let urls = seeded();
    assert!(load_dukascopy_config_from(&AccountCredentials::none(), &urls).is_none());
    let mut fields = CredentialFields::new();
    assert!(load_dukascopy_config_from(&account(&fields), &urls).is_none());
    fields.insert("LOGIN", "DEMO2cGyrc");
    assert!(load_dukascopy_config_from(&account(&fields), &urls).is_none(), "half a login");
    fields.insert("PASSWORD", "s3cr3t");
    let c = load_dukascopy_config_from(&account(&fields), &urls).unwrap().unwrap();
    assert_eq!(c.login, "DEMO2cGyrc");
    assert!(!format!("{c:?}").contains("s3cr3t"));
    // A blank value is absent.
    fields.insert("PASSWORD", "   ");
    assert!(load_dukascopy_config_from(&account(&fields), &urls).is_none());
}

/// The JNLP is the `dukascopy demo login rest jnlp` address row — the release's demo JNLP on a fresh
/// box, an operator's row when one is written — and nothing else: not a credential field, and not
/// the retired `venue.dukascopy.demo.server` setting a box may still hold.
#[test]
fn the_jnlp_is_the_demo_login_address_row() {
    let fields = CredentialFields::from_pairs([("LOGIN", "l"), ("PASSWORD", "p")]);
    let seed = seed_url("dukascopy", UrlType::Demo, UrlChannel::Login, UrlProtocol::Rest, "jnlp")
        .expect("the seed's demo JNLP row");
    let c = load_dukascopy_config_from(&account(&fields), &seeded()).unwrap().unwrap();
    assert_eq!(c.server, seed);

    let row = demo_jnlp("https://jnlp.example.invalid/demo.jnlp");
    let c = load_dukascopy_config_from(&account(&fields), &row).unwrap().unwrap();
    assert_eq!(c.server, "https://jnlp.example.invalid/demo.jnlp");

    let mut with_server = fields.clone();
    with_server.insert("SERVER", "https://jnlp.example.invalid/creds.jnlp");
    let c = load_dukascopy_config_from(&account(&with_server), &seeded()).unwrap().unwrap();
    assert_eq!(c.server, seed, "a credential-held server is read by nothing");

    // A box still holding the RETIRED setting row: it is read by nothing, the address row answers.
    let retired = VenueSettings::from_rows(
        "dukascopy",
        &[vike_secrets::VenueSettingRow {
            venue: "dukascopy".to_string(),
            tier: Some(vike_model::AccountTier::Demo),
            field: "SERVER".to_string(),
            value: "https://jnlp.example.invalid/retired.jnlp".to_string(),
        }],
    )
    .with_urls(VenueUrls::seed("dukascopy"));
    let c = load_dukascopy_config_from(&account(&fields), &retired).unwrap().unwrap();
    assert_eq!(c.server, seed, "the retired server row is read by nothing");
}

/// A whole login whose JNLP is unusable is `Some(Err)` with the reason, never a stand-in address:
/// no row names the missing row, and a row that is not a `.jnlp` (the web-platform LOGIN page, on
/// which the sidecar hangs) is refused by name.
#[test]
fn an_unusable_jnlp_is_refused_with_the_reason() {
    let fields = CredentialFields::from_pairs([("LOGIN", "l"), ("PASSWORD", "p")]);
    let why = load_dukascopy_config_from(&account(&fields), &VenueSettings::default())
        .expect("the login is whole")
        .expect_err("no address row");
    assert!(why.contains("demo login rest product=jnlp"), "{why}");
    let web = demo_jnlp("https://demo-login.dukascopy.com/web-platform");
    let why = load_dukascopy_config_from(&account(&fields), &web)
        .expect("the login is whole")
        .expect_err("not a JNLP");
    let refused = crate::refusals::RefusalDukascopyStart::JnlpNotAJnlp {
        url: "https://demo-login.dukascopy.com/web-platform".to_string(),
    };
    assert_eq!(why, refused.to_string());
}

/// A private scratch directory. This crate has no `tempfile` dev-dependency and this change
/// adds no dependency, so the filesystem tests below make (and remove) their own — the same
/// `Scratch` shape `crates/vike-paths/src/state_path.rs` uses for the walk tests these mirror.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let p = std::env::temp_dir().join(format!("vike-duka-tools-{tag}-{nanos}"));
        std::fs::create_dir_all(&p).expect("scratch dir");
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    /// A fake unpacked Java image at `<scratch>/<rel>/<version>/bin/java[.exe]`.
    fn plant_java(&self, rel: &str, version: &str) -> PathBuf {
        let bin = self.0.join(rel).join(version).join("bin");
        std::fs::create_dir_all(&bin).expect("image dir");
        let exe = bin.join(JAVA_EXE);
        std::fs::write(&exe, b"").expect("java stub");
        exe
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// **THE property this whole change exists for**: with nothing named in the environment, both
/// artifacts resolve under the PROJECT directory the caller passed — never a path baked in at
/// compile time.
///
/// Asserted as `starts_with(project_bin)` rather than against a literal, because the failure
/// being guarded is not "the sub-directory was renamed" but "the answer came from somewhere
/// else entirely" — which is what `concat!(env!("CARGO_MANIFEST_DIR"), …)` did, and what a
/// deployed binary experienced as a venue silently on paper.
#[test]
fn both_tools_resolve_under_the_project_the_caller_named() {
    let scratch = Scratch::new("project");
    let project_bin = scratch.path().join(PROJECT_BIN_DIR);
    let planted = scratch.plant_java(&format!("{PROJECT_BIN_DIR}/{JRE_TOOL_DIR}"), "jdk-17-jre");

    let tools = resolve_dukascopy_tools(&HashMap::new(), Some(&project_bin), None);

    assert_eq!(tools.bridge_jar, project_bin.join(JFOREX_TOOL_DIR).join(BRIDGE_JAR_FILE));
    assert_eq!(tools.java, planted.display().to_string());
    assert!(
        Path::new(&tools.java).starts_with(&project_bin),
        "the JVM must come from the project ({}), not {}",
        project_bin.display(),
        tools.java
    );
    // ...and NOT from this crate's own manifest directory, which is what the deleted
    // `bridge_jar`/`java_program` resolved through.
    let build_tree = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(!tools.bridge_jar.starts_with(build_tree), "{}", tools.bridge_jar.display());
    assert!(!Path::new(&tools.java).starts_with(build_tree), "{}", tools.java);
}

/// Moving the project moves BOTH artifacts with it — the tool twin of
/// `the_settings_override_moves_the_tool_dir_with_it` in `vike_paths::state_path`, asserted one
/// layer up where the paths are actually consumed. A resolver that answered from anywhere but
/// its `project_bin` argument would agree with itself across two different projects.
#[test]
fn a_different_project_gives_different_paths() {
    let scratch = Scratch::new("two-projects");
    let one = scratch.path().join("one").join(PROJECT_BIN_DIR);
    let two = scratch.path().join("two").join(PROJECT_BIN_DIR);

    let a = resolve_dukascopy_tools(&HashMap::new(), Some(&one), None);
    let b = resolve_dukascopy_tools(&HashMap::new(), Some(&two), None);

    assert_ne!(a.bridge_jar, b.bridge_jar);
    assert!(a.bridge_jar.starts_with(&one) && b.bridge_jar.starts_with(&two));
}

/// **The JForex home comes from the STATE parameter and from nothing else** — including, and
/// especially, not from `project_bin`.
///
/// The two directories are siblings on an ordinary box, so a resolver that answered
/// `project_bin.parent().join("settings/state/jforex")` would pass any test that planted them
/// side by side. This one plants them in DIFFERENT TREES, which is what `$VIKE_SETTINGS_DIR`
/// does to a real deployment: that variable moves `settings/` without moving `bin/`. A
/// `project_bin`-derived answer lands under `bin-tree/` here and the assertions below say so.
#[test]
fn the_jforex_home_follows_the_state_directory_not_the_tool_directory() {
    let scratch = Scratch::new("jforex-home");
    let project_bin = scratch.path().join("bin-tree").join(PROJECT_BIN_DIR);
    let project_state = scratch.path().join("state-tree").join("settings").join("state");

    let tools = resolve_dukascopy_tools(&HashMap::new(), Some(&project_bin), Some(&project_state));

    assert_eq!(tools.jforex_home, Some(project_state.join(JFOREX_HOME_SUBDIR)));
    let home = tools.jforex_home.expect("just asserted");
    assert!(
        !home.starts_with(&project_bin),
        "the home must not be derived from the tool directory ({}), but got {}",
        project_bin.display(),
        home.display()
    );
    // ...and nothing on this path is created: the resolver resolves, like its two siblings.
    assert!(!home.exists(), "{} must not be created by a resolver", home.display());
}

/// **No state directory, no override.** Rung 3 of the home column is a `None` rather than a
/// guess, and that is a different KIND of last rung from the jar's CWD-relative path and the
/// JVM's bare `java` — see [`resolve_dukascopy_tools`]' table. A box with no project above its
/// working directory is a developer's, where `$HOME/JForex` is not the defect this field
/// exists for.
#[test]
fn without_a_state_directory_the_jvm_keeps_its_own_home() {
    let scratch = Scratch::new("no-state");
    let project_bin = scratch.path().join(PROJECT_BIN_DIR);

    assert_eq!(
        resolve_dukascopy_tools(&HashMap::new(), Some(&project_bin), None).jforex_home,
        None
    );
    assert_eq!(resolve_dukascopy_tools(&HashMap::new(), None, None).jforex_home, None);
}

/// **A path with spaces (and, on Windows, a drive letter) survives verbatim.**
///
/// This is the resolver half of the Windows concern; the argv half is
/// `crates/bridges/dukascopy/src/execution/mod.rs`'s `the_home_flag_is_one_argv_element_whatever_the_path`
/// — together they say that `C:\Program Files\…` reaches the JVM as ONE argument with nothing
/// quoted, split or escaped by us. Nothing here may normalise, quote or reject a path: the
/// operator chose the project root, and a resolver that "repaired" it would resolve a
/// directory nobody named.
#[test]
fn a_state_path_with_spaces_reaches_the_home_unaltered() {
    let state = Path::new("C:/Program Files/vike trader/settings/state");
    let tools = resolve_dukascopy_tools(&HashMap::new(), None, Some(state));
    assert_eq!(tools.jforex_home, Some(state.join(JFOREX_HOME_SUBDIR)));
    let rendered = tools.jforex_home.expect("just asserted").display().to_string();
    assert!(rendered.contains("Program Files"), "{rendered}");
    assert!(rendered.contains("vike trader"), "{rendered}");
    assert!(!rendered.contains('"'), "the resolver must not quote: {rendered}");
}

/// Rung 1 wins over the project, and a BLANK value does not.
///
/// The blank half is the new guard: `std::env::var` returns `Ok("")` for
/// `Environment=JFOREX_BRIDGE_JAR=`, so the resolution this replaced accepted `""` as a path
/// and reported "bridge jar not found" naming nothing.
#[test]
fn the_named_jar_beats_the_project_but_a_blank_one_does_not() {
    let scratch = Scratch::new("jar-env");
    let project_bin = scratch.path().join(PROJECT_BIN_DIR);
    let project_default = project_bin.join(JFOREX_TOOL_DIR).join(BRIDGE_JAR_FILE);

    let mut env = HashMap::new();
    env.insert(JFOREX_BRIDGE_JAR_ENV.to_string(), "/opt/somewhere/else.jar".to_string());
    let named = resolve_dukascopy_tools(&env, Some(&project_bin), None);
    assert_eq!(named.bridge_jar, PathBuf::from("/opt/somewhere/else.jar"));

    for blank in ["", "   ", "\t"] {
        env.insert(JFOREX_BRIDGE_JAR_ENV.to_string(), blank.to_string());
        assert_eq!(
            resolve_dukascopy_tools(&env, Some(&project_bin), None).bridge_jar,
            project_default,
            "a blank {JFOREX_BRIDGE_JAR_ENV} must fall through to the project"
        );
    }
}

/// `JAVA_HOME` outranks the project's JRE — but only when it actually holds a JVM. A stale
/// value falls through rather than failing the spawn, which is verbatim the behaviour of the
/// resolution this replaced.
#[test]
fn java_home_wins_only_when_it_really_holds_a_jvm() {
    let scratch = Scratch::new("java-home");
    let project_bin = scratch.path().join(PROJECT_BIN_DIR);
    let project_jre =
        scratch.plant_java(&format!("{PROJECT_BIN_DIR}/{JRE_TOOL_DIR}"), "jdk-17-jre");
    let home_exe = scratch.plant_java("elsewhere", "jdk-21");
    let home = home_exe.parent().and_then(Path::parent).expect("<home>/bin/java");

    let mut env = HashMap::new();
    env.insert(JAVA_HOME_ENV.to_string(), home.display().to_string());
    assert_eq!(
        resolve_dukascopy_tools(&env, Some(&project_bin), None).java,
        home_exe.display().to_string()
    );

    env.insert(JAVA_HOME_ENV.to_string(), scratch.path().join("gone").display().to_string());
    assert_eq!(
        resolve_dukascopy_tools(&env, Some(&project_bin), None).java,
        project_jre.display().to_string(),
        "a stale JAVA_HOME must fall through to the project's own JRE"
    );
}

/// No project, nothing named: rung 3. The jar answers CWD-relative (the only honest answer
/// left) and the JVM is the bare PATH name — never a path into whichever checkout compiled the
/// binary, which is exactly what the two deleted `concat!(env!("CARGO_MANIFEST_DIR"), …)`
/// fallbacks produced.
#[test]
fn without_a_project_the_last_resort_is_relative_never_the_build_tree() {
    let tools = resolve_dukascopy_tools(&HashMap::new(), None, None);

    assert_eq!(
        tools.bridge_jar,
        Path::new(PROJECT_BIN_DIR).join(JFOREX_TOOL_DIR).join(BRIDGE_JAR_FILE)
    );
    assert!(tools.bridge_jar.is_relative(), "{}", tools.bridge_jar.display());
    assert_eq!(tools.java, "java");
    assert!(!tools.bridge_jar.starts_with(env!("CARGO_MANIFEST_DIR")));
}

/// **The project wins and the image is the fallback** (rung 2b): the jar and the JRE an image carries under its
/// install root (`<root>/jforex/`) are read in place only when the project holds none, so a box with its own tools
/// resolves what it did before; with neither, the jar's answer is still the project's path and the JVM `PATH`'s.
#[test]
fn the_project_tools_win_and_the_install_roots_are_the_fallback() {
    let scratch = Scratch::new("install-root");
    let project_bin = scratch.path().join("project").join(PROJECT_BIN_DIR);
    let root = scratch.path().join("image");
    let project_jar = project_bin.join(JFOREX_TOOL_DIR).join(BRIDGE_JAR_FILE);
    let image_jar = root.join(JFOREX_TOOL_DIR).join(BRIDGE_JAR_FILE);
    let none = HashMap::new();
    let jar = || resolve_bridge_jar(&none, Some(&project_bin), Some(&root));
    let java = || resolve_java(&none, Some(&project_bin), Some(&root));

    assert_eq!(jar(), project_jar, "neither: the project's path, named in the missing-jar line");
    assert_eq!(java(), "java", "neither: PATH");

    std::fs::create_dir_all(image_jar.parent().expect("jforex/")).expect("image jforex/");
    std::fs::write(&image_jar, b"jar").expect("image jar");
    let image_java =
        scratch.plant_java(&format!("image/{JFOREX_TOOL_DIR}/{JRE_TOOL_DIR}"), "jdk-17-jre");
    assert_eq!(jar(), image_jar, "no project jar: the image's, in place");
    assert_eq!(java(), image_java.display().to_string(), "no project JRE: the image's, in place");

    std::fs::create_dir_all(project_jar.parent().expect("jforex/")).expect("project jforex/");
    std::fs::write(&project_jar, b"jar").expect("project jar");
    let project_java =
        scratch.plant_java(&format!("project/{PROJECT_BIN_DIR}/{JRE_TOOL_DIR}"), "jdk-11-jre");
    assert_eq!(jar(), project_jar, "the project's jar wins over the image's");
    assert_eq!(
        java(),
        project_java.display().to_string(),
        "the project's JRE wins over the image's"
    );
}

/// The JRE sweep takes the highest-sorting image, so a version bump that left the old one
/// behind still resolves the new one; an absent directory falls through to `PATH`.
#[test]
fn the_jre_sweep_picks_the_highest_image_or_falls_through() {
    let scratch = Scratch::new("jre-sweep");
    let project_bin = scratch.path().join(PROJECT_BIN_DIR);

    // Nothing planted yet: the directory does not exist at all.
    assert_eq!(resolve_dukascopy_tools(&HashMap::new(), Some(&project_bin), None).java, "java");

    let rel = format!("{PROJECT_BIN_DIR}/{JRE_TOOL_DIR}");
    scratch.plant_java(&rel, "jdk-17.0.19+10-jre");
    let newer = scratch.plant_java(&rel, "jdk-21.0.2+13-jre");
    assert_eq!(
        resolve_dukascopy_tools(&HashMap::new(), Some(&project_bin), None).java,
        newer.display().to_string()
    );
}
