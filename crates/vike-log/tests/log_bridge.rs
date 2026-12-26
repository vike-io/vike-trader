//! Proves the `log` -> `tracing` bridge: a `log::info!` record must reach a tracing subscriber,
//! which is how third-party crates (wgpu/eframe/ureq/tungstenite) get captured in production.
use std::io::Write;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct SharedBuffer(Arc<Mutex<Vec<u8>>>);
impl Write for SharedBuffer {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buffer);
        Ok(buffer.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl SharedBuffer {
    fn contents(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

#[test]
fn log_facade_record_bridges_into_tracing() {
    let _ = tracing_log::LogTracer::init(); // global, idempotent — installs log -> tracing
    let buffer = SharedBuffer::default();
    let make = {
        let buffer = buffer.clone();
        move || buffer.clone()
    };
    let sub = tracing_subscriber::fmt().with_writer(make).finish();
    vike_log::capture::scoped(sub, || {
        log::info!("bridged_marker_xyz");
    });
    assert!(
        buffer.contents().contains("bridged_marker_xyz"),
        "log::info! did not reach the tracing subscriber"
    );
}

/// A bridged record keeps its OWN target in the recent tail: `fmt` hands the writer metadata whose
/// target is `log` for every bridged record, so without the tail's format every egui and wgpu line
/// would be "other".
#[test]
fn a_bridged_record_is_kept_under_its_own_crates_source() {
    use tracing_subscriber::layer::SubscriberExt;
    let _ = tracing_log::LogTracer::init();
    let recent = vike_log::recent::RecentLines::default();
    let sub = tracing_subscriber::registry().with(recent.layer());
    vike_log::capture::scoped(sub, || {
        log::info!(target: "egui_wgpu", "There are 4 available wgpu adapters");
    });
    let lines = recent.lines();
    let line =
        lines.iter().find(|l| l.text.contains("wgpu adapters")).expect("the record was kept");
    assert_eq!(&*line.source, "egui", "{:?}", line.text);
    assert!(line.text.contains("egui_wgpu: There are 4"), "{:?}", line.text);
}

/// **A REPL line never reaches the FILE layer at the default `trace`**
/// ([`vike_log::INPUT_BEARING_TARGETS`]; the CLI's file goes into a support bundle). Builds the real
/// JSON file layer over the real composed directive and emits, through the `log` facade as the crate
/// does, what rustyline 19 logs while it reads typed keys (`tty/unix.rs`, `keymap.rs`) and the history
/// warning that quotes a line (`history.rs`). The `vike_trader` trace record is the control: it proves
/// the bridge and the level let a record through.
#[test]
fn a_typed_repl_line_never_reaches_the_file_layer_at_trace() {
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::SubscriberExt;
    let _ = tracing_log::LogTracer::init();
    let buffer = SharedBuffer::default();
    let make = {
        let buffer = buffer.clone();
        move || buffer.clone()
    };
    let directive = vike_log::file_level_directive(&vike_log::LogConfig::default().file_level);
    let file = tracing_subscriber::fmt::layer()
        .json()
        .with_writer(make)
        .with_filter(tracing_subscriber::EnvFilter::new(directive));
    vike_log::capture::scoped(tracing_subscriber::registry().with(file), || {
        log::debug!(target: "rustyline", "read buffer [122, 113, 120]");
        log::debug!(target: "rustyline", "c: 'z' => key: KeyEvent(Char('z'), NONE)");
        log::debug!(target: "rustyline", "Emacs command: SelfInsert(1, 'z')");
        log::warn!(target: "rustyline", "bad escaped line: zqx-typed-history-line");
        log::trace!(target: "vike_trader", "our_own_trace_survives");
    });
    let out = buffer.contents();
    assert!(out.contains("our_own_trace_survives"), "the control did not arrive: {out}");
    for typed in ["read buffer", "KeyEvent", "SelfInsert", "zqx-typed-history-line"] {
        assert!(!out.contains(typed), "⚠ a keystroke reached the file ({typed}): {out}");
    }
}

/// **A key typed into the desktop never reaches the FILE layer at the PC's default `trace`**
/// ([`vike_log::INPUT_BEARING_TARGETS`]; the GUI's `vike-app` file goes into a support bundle). Emits,
/// through the `log` facade as the crates do, what egui-winit 0.37 logs for each key press
/// (`State::on_keyboard_input`'s `logical … -> …,  physical … -> …`) and for an unmapped key, and what
/// winit 0.30's Windows keyboard path logs; the `vike_desktop` trace record is the control.
#[test]
fn a_key_typed_into_the_desktop_never_reaches_the_file_layer_at_trace() {
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::SubscriberExt;
    let _ = tracing_log::LogTracer::init();
    let buffer = SharedBuffer::default();
    let make = {
        let buffer = buffer.clone();
        move || buffer.clone()
    };
    let directive = vike_log::file_level_directive(&vike_log::LogConfig::default().file_level);
    let file = tracing_subscriber::fmt::layer()
        .json()
        .with_writer(make)
        .with_filter(tracing_subscriber::EnvFilter::new(directive));
    vike_log::capture::scoped(tracing_subscriber::registry().with(file), || {
        for c in ["q", "x", "7"] {
            log::trace!(
                target: "egui_winit",
                "logical {:?} -> {:?},  physical {:?} -> {:?}",
                format!("Character(\"{c}\")"),
                Some(c.to_uppercase()),
                format!("Code(Key{})", c.to_uppercase()),
                Some(c.to_uppercase())
            );
        }
        log::trace!(target: "egui_winit", "Unknown key: Named(F35zqx)");
        log::trace!(
            target: "winit::platform_impl::platform::keyboard",
            "Received a CHAR message but no `event_info` was available. The message is probably IME, \
             returning."
        );
        log::trace!(target: "vike_desktop", "our_own_trace_survives");
    });
    let out = buffer.contents();
    assert!(out.contains("our_own_trace_survives"), "the control did not arrive: {out}");
    for typed in ["Character(", "physical", "Unknown key", "F35zqx", "CHAR message"] {
        assert!(!out.contains(typed), "⚠ a desktop keystroke reached the file ({typed}): {out}");
    }
}
