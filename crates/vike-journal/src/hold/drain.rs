//! The boot's drain: each stage the holder keeps is copied into its working segment, then released.

use std::fs::File;
use std::io::{self, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::link::{DRAIN_TIMEOUT, Link, STAGE_SOCK, SUN_PATH_MAX};
use crate::durable::{RepairSource, Repaired, repair_one};
use crate::segment::{segment_indices, segment_path};
use crate::stage::{CTRL, StageCtrl};

pub(super) fn drain(dir: &Path) -> io::Result<Vec<String>> {
    // A holder on its way out (it holds nothing: an earlier drain released it all) resets a connect that landed in
    // its backlog as it closed: asked again, the socket is gone, and nothing is held.
    let mut tries = 0;
    loop {
        match drain_once(dir) {
            Err(e)
                if tries < 3
                    && matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset
                            | io::ErrorKind::BrokenPipe
                            | io::ErrorKind::UnexpectedEof
                    ) =>
            {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

fn drain_once(dir: &Path) -> io::Result<Vec<String>> {
    let sock = dir.join(STAGE_SOCK);
    let link = match Link::connect(&sock, DRAIN_TIMEOUT) {
        Ok(link) => link,
        // no holder: nothing is held
        Err(e)
            if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) =>
        {
            return Ok(Vec::new());
        }
        Err(e) if sock.as_os_str().len() > SUN_PATH_MAX => {
            tracing::debug!(error = %e, "journal stage drain: a socket path no holder can bind");
            return Ok(Vec::new());
        }
        Err(e) => return Err(e),
    };
    let mut stages = Vec::new();
    for (id, file) in link.list()? {
        let mut bytes = vec![0u8; usize::try_from(file.metadata()?.len()).unwrap_or(0)];
        file.read_exact_at(&mut bytes, 0)?;
        stages.push((StageCtrl::parse(&bytes), id, bytes));
    }
    stages.sort_by_key(|(ctrl, id, _)| (ctrl.map(|c| c.index), *id));
    let highest = segment_indices(dir)?.last().copied();
    let mut notes = Vec::new();
    for (ctrl, id, bytes) in stages {
        let outcome = match ctrl {
            Some(c) if bytes.len() >= CTRL => {
                if !segment_path(dir, c.index).exists() && highest.is_some_and(|h| c.index < h) {
                    notes.push(format!(
                        "journal segment {}: its held stage is released untouched: its working file is \
                         gone and a later segment exists (the prune moved it to the archive)",
                        c.index
                    ));
                    Repaired::Unchanged
                } else {
                    repair_one(
                        dir,
                        c.index,
                        RepairSource::Stage {
                            image: &bytes[CTRL..],
                            first_sequence: c.first_sequence,
                            version: c.version,
                        },
                    )?
                }
            }
            _ => Repaired::Refused(
                "its control page is not one this build writes (magic or layout)".to_string(),
            ),
        };
        match outcome {
            Repaired::Unchanged => {}
            Repaired::Changed(note) => notes.push(note),
            Repaired::Refused(why) => {
                let kept = keep_torn_stage(dir, ctrl.map(|c| c.index), &bytes)?;
                tracing::error!(dir = %dir.display(), segment = ?ctrl.map(|c| c.index), kept = %kept.display(),
                    "journal stage drain: a held stage fails its checks ({why}): its bytes are kept, its working \
                     file is untouched, and the boot goes on (reconcile finds at the venue what it held)");
                notes.push(format!("journal stage refused ({why}), kept at {}", kept.display()));
            }
        }
        link.release(id)?;
    }
    Ok(notes)
}

/// Keep a refused stage's raw bytes (control page and image) at `<dir>/torn/stage-<index>-<unix ms>.bin`, synced.
fn keep_torn_stage(dir: &Path, index: Option<u64>, bytes: &[u8]) -> io::Result<PathBuf> {
    let torn = dir.join(crate::TORN_DIR);
    std::fs::create_dir_all(&torn)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let index = index.map_or_else(|| "unknown".to_string(), |i| format!("{i:08}"));
    let path = torn.join(format!("stage-{index}-{stamp}.bin"));
    let mut f = File::create(&path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    vike_utility::atomic_file::sync_dir(&torn)?;
    Ok(path)
}
