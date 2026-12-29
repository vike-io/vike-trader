//! **The PC's door into `vike_support`** (decision 0306 item 2): [`plan`] makes the PC's [`Options`] (no journal,
//! the log folder, the agent transcript, the user's choice and note, the connection check as a [`Part`], every
//! credential-store value to mask) and
//! calls `vike_support::plan`; the library's [`Plan`] is the panel's `PlannedBundle`, packed by `vike_support::pack`.
//! Masking and the cap are the library's.

use std::path::Path;

use serde_json::{Value, json};
use vike_client::health::{ask_datahub, document, judge, read_node};
use vike_hub_protocol::access::Signer;
use vike_support::{Options, PackedBundle, Part, Plan, SupportBuild};

use super::{BundleSizes, PlannedBundle, SupportAsk, SupportDial};
use crate::backend::registry;

/// The connection check's name in the bundle.
const HEALTH_PART: &str = "health.json";

/// What the check says with no backend to ask.
pub(super) const NO_BACKEND: &str = "this desktop is connected to no backend";

/// The PC's bundle, collected and zipped in memory. Reads the log folder and the transcript, so it runs on the
/// panel's worker.
///
/// Its file is named by the instant (`support-<UTC>.zip`, one-second resolution). A name a file in the bundle folder
/// already has (one saved a moment ago and held open by Explorer, a zip tool or an antivirus, or a CLI bundle of the
/// same second) is never written over, which on Windows fails on a held file: the plan takes the next second's name.
pub(super) fn plan(ask: &SupportAsk) -> Result<Box<dyn PlannedBundle>, String> {
    let note = ask.note.trim();
    let mut options = Options {
        build: SupportBuild::of("vike-desktop", vike_buildinfo::VERSION),
        since: ask.since,
        log_dir: ask.log_dir.clone(),
        // A PC that never ran the MCP server has no transcript folder: nothing to take, nothing to report.
        transcript_dir: ask.transcript_dir.clone().filter(|dir| dir.is_dir()),
        without_journal: ask.without_journal,
        secret_values: ask.secret_values.clone(),
        env: ask.env.clone(),
        host_name: ask.host_name.clone(),
        log_file_level: ask.log_file_level.clone(),
        note: (!note.is_empty()).then(|| note.to_string()),
        parts: vec![Part {
            name: HEALTH_PART.to_string(),
            what: "the desktop's connection check from this PC (vike-trader trade health --json)"
                .to_string(),
            text: ask.health.clone(),
        }],
        ..Options::new(ask.now_ms)
    };
    loop {
        let plan = vike_support::plan(&options).map_err(|e| e.to_string())?;
        let taken = ask.out_dir.as_ref().is_some_and(|dir| dir.join(plan.file_name()).exists());
        if !taken {
            return Ok(Box::new(plan));
        }
        options.now_ms += 1000;
    }
}

impl PlannedBundle for Plan {
    /// The library's list without its over-cap advice, which names the CLI's flags (the panel words its own):
    /// the header, one line per file, and the total.
    fn listing(&self) -> String {
        Plan::listing(self).lines().take(self.files.len() + 2).collect::<Vec<_>>().join("\n")
    }

    fn sizes(&self) -> BundleSizes {
        BundleSizes { zip: self.zip_bytes(), cap: self.cap_bytes(), journal: self.journal_bytes() }
    }

    fn pack(&self, out_dir: &Path) -> Result<PackedBundle, String> {
        vike_support::pack(self, out_dir).map_err(|e| e.to_string())
    }
}

/// **The client-side connection check** (decision 0306 item 2): `vike_client::health`'s reads and judgement, the
/// ones `vike-trader trade health --json` and the MCP tool `health_node` make, asked from THIS PC with ITS device key.
/// That is what a server's bundle cannot show: the tradehub unreachable from here, this PC's key refused, the node
/// still STARTING. The `--json` document, pretty-printed; with no backend, or no device key (nothing is then sent),
/// the reason instead. The datahub is asked with the desktop's one datahub key resolution
/// (`registry::datahub_dial_keys`, over the PC's `settings_dir`). Dials, so it runs on the panel's worker.
pub(super) fn health_part(dial: &SupportDial, settings_dir: Option<&Path>) -> String {
    let Some(dialled) = &dial.node else {
        return pretty(&json!({ "node": Value::Null, "said": NO_BACKEND }));
    };
    let node = dialled.target.as_str();
    let Some(key) = registry::fresh_device_key() else {
        return pretty(&json!({ "node": node, "said": registry::no_device_key(node) }));
    };
    let mut reads = read_node(dialled, Signer::Device(&key));
    if let Some(addr) = &dial.datahub {
        // The notices say why a key is missing; the datahub's refusal says it again, in the document.
        let (keys, _notices) = registry::datahub_dial_keys(settings_dir.and_then(Path::to_str));
        reads.hubs = Some(ask_datahub(addr, keys.as_ref()));
    }
    pretty(&document(node, &judge(node, &reads)))
}

fn pretty(document: &Value) -> String {
    format!("{document:#}")
}
