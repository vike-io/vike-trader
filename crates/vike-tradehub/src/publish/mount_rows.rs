//! The identity and mount rows as the LIVE core reports them: boot rows laid over its mounts and its runtime-mount record.

use super::*;
use vike_model::{MountId, Named};

/// A row's mount id as the build answers key it (`crate::config::MountBuilds`): its name, `""` for a row with none.
fn mount_name(row: &vike_tradehub_client::wire::MountViewWire) -> &'static str {
    row.mount_id.map_or("", MountId::name)
}

/// The real mounts of `snap`, in the core's order: [`PublisherHandle::live_mount_params`].
fn live_mount_params_of(snap: &CoreSnapshot) -> Vec<MountLiveParams> {
    snap.mounts
        .iter()
        .filter(|m| m.kind == vike_execution::MountViewKind::Mount)
        // The row's typed names, copied (off the fold).
        .map(|m| MountLiveParams {
            mount_id: m.mount_id,
            venue: m.venue,
            symbol: m.symbol,
            interval: m.interval,
            // `StrategyParams` is a plain serde union; a value that somehow could not be
            // serialized is reported as "no typed params" rather than failing the whole
            // status read — the same degrade the `None` default already means, and the
            // capability string is what tells a client the node CAN answer at all.
            typed_params: m.params.as_ref().and_then(|p| serde_json::to_value(p).ok()),
            latched: m.latched,
            stopped: m.stopped,
        })
        .collect()
}

/// Write what the core publishes about `live` onto `row`, and what a mount the core recorded says about itself.
pub(super) fn write_live_mount(
    row: &mut vike_tradehub_client::wire::MountViewWire,
    live: MountLiveParams,
    records: &[vike_tradehub_core::mount_topology::MountRecord],
) {
    // The record's id, read as the core's typed id once: the row and the record compare as one key.
    let recorded = |r: &&vike_tradehub_core::mount_topology::MountRecord| {
        MountId::new(&r.mount_id()) == live.mount_id
    };
    if let Some(spec) = records.iter().find(recorded).map(|r| &r.spec) {
        row.strategy =
            vike_marketdata::Symbol::new(crate::mount_factory::order_client_id_strategy_name(spec));
        row.params = format!(
            "venue={} symbol={} interval={} :: {}",
            spec.venue, spec.symbol, spec.interval, spec.params
        );
        // The record's account, copied: the key it routes by.
        row.route_key = Some(AccountNamed::Known(AccountRef {
            venue: spec.venue,
            label: spec.account.unwrap_or_default(),
        }));
        // A mount command names no product.
        row.asset_class = None;
        // The strategy code the door stamped on the mount (decision 0270), absent for `0000`.
        row.order_client_id_code = spec.order_client_id_code;
    }
    row.mount_id = Some(live.mount_id);
    row.venue = live.venue.map(Named::Known);
    // An empty symbol names none (written `""`, as the `String` was).
    row.symbol = Some(live.symbol).filter(|symbol| !symbol.is_empty());
    row.interval = live.interval.map(Named::Known);
    row.typed_params = live.typed_params;
    // The budget latch is the core's own state (decision 0239), never a boot-time fact.
    row.latched = live.latched;
    // So is a stop (decision 0305) and why: the flag for older peers, the cause beside it.
    row.stopped = live.stopped.is_some();
    row.stop_cause = live.stopped.map(Named::Known);
}

/// The core's runtime-mount record as [`PublisherHandle::mount_rows_now`] reads it (`vike_tradehub_core::mount_topology`): the
/// only place a runtime mount's account and strategy are written, because the core's published row names neither.
pub(super) struct MountTopology {
    /// `CoreConfig::state_dir`, the directory the core writes the record in.
    dir: PathBuf,
    /// The records that held a BOOT mount's id when the node started, with their stamps. The start's resurrect re-sends
    /// such a record, the core refuses it as a duplicate of the boot mount, and it stays in the file describing a
    /// mount that does not run. A re-mount of that id writes a new stamp, and then the record is the truth.
    refused: Vec<(MountId, u64)>,
}

/// The identity block as [`PublisherShared::identity_now`] answers it: the boot's, borrowed, or the one it made for
/// the `.rs` mounts' build answers, shared from its cache.
pub(super) enum IdentityNow<'a> {
    Boot(&'a HubIdentityWire),
    Made(Arc<HubIdentityWire>),
}

impl std::ops::Deref for IdentityNow<'_> {
    type Target = HubIdentityWire;

    fn deref(&self) -> &HubIdentityWire {
        match self {
            Self::Boot(identity) => identity,
            Self::Made(identity) => identity,
        }
    }
}

impl PublisherShared {
    /// **The identity block as it reads NOW.** The boot composed its `params` line from the boot rows' params (the one
    /// row's, or each row's joined by ` | `: `crate::tradehub_cli::profile::primary_mount_identity`), and a `.rs` mount
    /// the start deactivated for its build wrote `NOT RUNNING: building <file>` there. So each such row reads what its
    /// build says now ([`crate::config::MountBuilds`]), as its row does ([`PublisherHandle::mount_rows_now`]): once it
    /// runs, the line no longer says it does not. The line is made again only when an answer came
    /// ([`crate::config::MountBuilds::generation`]), never per frame. Every other node's identity is the boot's.
    pub(super) fn identity_now(&self) -> Option<IdentityNow<'_>> {
        let identity = self.identity.as_ref()?;
        let Some(builds) = self.mount_builds.get() else {
            return Some(IdentityNow::Boot(identity));
        };
        // Read BEFORE the answers: one said meanwhile moves it again, and the next read makes the line again.
        let generation = builds.generation();
        let mut made = self.identity_made.lock().unwrap_or_else(PoisonError::into_inner);
        let now = match &*made {
            Some((at, now)) if *at == generation => now.clone(),
            _ => {
                let now = identity_with_builds(identity, &self.mounts, builds).map(Arc::new);
                *made = Some((generation, now.clone()));
                now
            }
        };
        Some(now.map_or(IdentityNow::Boot(identity), IdentityNow::Made))
    }
}

/// `identity` with each boot row's params replaced by what its build says now; `None` when no row waited for one.
fn identity_with_builds(
    identity: &HubIdentityWire,
    rows: &[vike_tradehub_client::wire::MountViewWire],
    builds: &crate::config::MountBuilds,
) -> Option<HubIdentityWire> {
    let now: Vec<_> = rows.iter().map(|row| builds.get(mount_name(row))).collect();
    if now.iter().all(Option::is_none) {
        return None;
    }
    let params = rows
        .iter()
        .zip(now)
        .map(|(row, now)| match now {
            Some(Ok(said)) => said,
            // The identity line has no id slot: the refusal's bare words, as the row's `params`.
            Some(Err(said)) => said.to_string(),
            None => row.params.clone(),
        })
        .collect::<Vec<_>>()
        .join(" | ");
    Some(HubIdentityWire { params, ..identity.clone() })
}

impl PublisherHandle {
    /// The node's identity block (split-plane B3) as it reads now (`PublisherShared::identity_now`), or `None` on an
    /// identity-less node — the server's source for the `StrategyStatus` read verb (split-plane B4). Cloned per
    /// call: an OCCASIONAL request/response verb, never per-publish work.
    pub fn identity(&self) -> Option<HubIdentityWire> {
        self.shared.identity_now().as_deref().cloned()
    }

    /// The identity line `PublisherShared::identity_now` last made for the build answers, for a test to tell a
    /// reuse from a remake.
    #[cfg(test)]
    pub(crate) fn identity_made(&self) -> Option<Arc<HubIdentityWire>> {
        let made = self.shared.identity_made.lock().unwrap_or_else(PoisonError::into_inner);
        made.as_ref().and_then(|(_, now)| now.clone())
    }

    /// The node's process-static per-mount rows (split-plane I10) — one row per mount the BOOT made,
    /// in mount order; EMPTY on a publisher spawned through the mount-less [`spawn`]. Cloned per
    /// call, same as [`Self::identity`]: an occasional request/response verb, never per-publish
    /// work. What the node runs NOW is [`Self::mount_rows_now`] over these.
    pub fn mounts(&self) -> Vec<vike_tradehub_client::wire::MountViewWire> {
        self.shared.mounts.clone()
    }

    /// **The series the BOOT mounts trade**: all a paper-only node's feeds were wired for at its start, what each
    /// connection is handed as `ControlLimits::with_fed_series` (`crates/vike-tradehub/src/server/control.rs`). A boot
    /// row that names its series keeps it; the daemon's own rows leave the series to the live overlay
    /// (`crates/vike-tradehub/src/tradehub_cli/mount_rows.rs`'s `wire_mount_rows`), so theirs is read off the core's row
    /// with the same `mount_id` ([`Self::mount_rows_now`]). A runtime mount is no boot row, and a row the core has not
    /// listed yet names no series.
    #[must_use]
    pub fn boot_mount_series(&self) -> Vec<vike_model::SeriesKey> {
        let boot = self.mounts();
        let now = self.mount_rows_now(boot.clone());
        boot.into_iter()
            .filter_map(|row| {
                if row.symbol.is_none() {
                    now.iter().find(|r| r.mount_id == row.mount_id).cloned()
                } else {
                    Some(row)
                }
            })
            // the row's typed key; a boot row names a venue and an interval the core runs, so none is unknown
            .filter_map(|row| {
                Some(vike_model::SeriesKey {
                    instrument: vike_model::InstrumentKey {
                        venue: row.venue?.get()?,
                        symbol: row.symbol?,
                    },
                    interval: row.interval?.get()?,
                })
            })
            .collect()
    }

    /// **Tell the publisher where the core records its runtime mounts** (`CoreConfig::state_dir`), so a row can name a
    /// runtime mount's account and strategy. The daemon's composition root passes the directory it gave the core;
    /// `None` (no project) leaves a runtime mount with an unknown account, as the core then records nothing. Called
    /// after the boot's mounts are known; the first path wins.
    #[must_use]
    pub fn with_mount_topology_dir(self, dir: Option<PathBuf>) -> Self {
        if let Some(dir) = dir {
            let refused = vike_tradehub_core::mount_topology::read(&dir)
                .into_iter()
                .map(|record| (MountId::new(&record.mount_id()), record.mounted_at_ms))
                .filter(|(id, _)| self.shared.mounts.iter().any(|m| m.mount_id == Some(*id)))
                .collect();
            let _ = self.shared.topology.set(MountTopology { dir, refused });
        }
        self
    }

    /// The records that describe a mount this node really took: the file, minus [`MountTopology::refused`].
    fn runtime_mount_records(&self) -> Vec<vike_tradehub_core::mount_topology::MountRecord> {
        let Some(topology) = self.shared.topology.get() else { return Vec::new() };
        vike_tradehub_core::mount_topology::read(&topology.dir)
            .into_iter()
            .filter(|r| !topology.refused.contains(&(MountId::new(&r.mount_id()), r.mounted_at_ms)))
            .collect()
    }

    /// **The mount rows as they stand NOW**: the `boot` rows laid over what the core publishes, so a strategy mounted
    /// while the node runs has a row and one unmounted has none. Read off one snapshot, per call, off the fold.
    ///
    /// - A boot row is matched to the core's row by [`MountViewWire::mount_id`](vike_tradehub_client::wire::MountViewWire::mount_id),
    ///   so one mount's text is never written over another's. A row with no id (the identity fallback) takes the next core
    ///   row by position, the only thing it has.
    /// - A boot row with an id the core does not list is GONE, and leaves the answer, but only when the core has said so:
    ///   a `seq` 0 placeholder lists nothing because nothing is built, and a fault frame may list nothing because the
    ///   build panicked. Those keep the row, because an omission reads as "that mount is gone", a claim about a live book.
    /// - A core row with no boot row is a runtime mount, boot rows first and these after, in the core's order. A mount
    ///   recorded by the core ([`Self::with_mount_topology_dir`], a boot id mounted again included) takes its strategy,
    ///   its params text and its account from that record, the core's published row naming neither.
    /// - With no record (no project, or the write failed) the row names no account and its strategy is `unknown`, and
    ///   `live` says whether any account of the venue trades at one, because it must not read paper while its orders may
    ///   reach a venue. This is the one way a row stays vague.
    /// - A boot row of a `.rs` mount whose child is open carries its sandboxed process
    ///   (`vike_tradehub_client::wire::MountViewWire::sandbox`, `crate::config::MountBuilds::sandbox`), read now.
    ///
    /// ⚠ What a runtime mount's account does afterwards (`tier`, `not_running`) is the caller's overlay, by `route_key`.
    #[must_use]
    pub fn mount_rows_now(
        &self,
        boot: Vec<vike_tradehub_client::wire::MountViewWire>,
    ) -> Vec<vike_tradehub_client::wire::MountViewWire> {
        let snap = self.shared.cell.load_full();
        let mut live = live_mount_params_of(&snap);
        let records = self.runtime_mount_records();
        let core_has_said = snap.sequence > 0 && snap.fault.is_none();
        // A boot mount the core does not hold while its account is NOT RUNNING is one the start DEACTIVATED (its
        // venue not connected, owner 2026-11-14): kept on the list, so the caller's overlay shows it not running.
        let not_running = self.not_running();
        // The row's key (none: it names no account), compared as the typed key.
        let deactivated = |row: &vike_tradehub_client::wire::MountViewWire| match &row.route_key {
            Some(AccountNamed::Known(key)) => stopped_row(&not_running, *key).is_some(),
            _ => false,
        };
        let mut rows = Vec::with_capacity(boot.len() + live.len());
        for mut row in boot {
            let at = match row.mount_id {
                None => (!live.is_empty()).then_some(0),
                Some(id) => live.iter().position(|mount| mount.mount_id == id),
            };
            // A `.rs` mount the start deactivated for its BUILD (owner 2026-11-14): while it does not run its row
            // stays, not running, its params the reason; once it runs, its params are the line its file reported.
            let said = self.shared.mount_builds.get().and_then(|b| b.get(mount_name(&row)));
            // Its sandboxed process, as its supervisor reads now (decision 0281): absent for an in-process mount.
            row.sandbox = self.shared.mount_builds.get().and_then(|b| b.sandbox(mount_name(&row)));
            let building = match said {
                Some(Ok(params)) => {
                    row.params = params;
                    false
                }
                Some(Err(why)) => {
                    // shortcut: a build's refusal is held carried (its id word and words, no typed params), so its id
                    // crosses as the row's `error` with no params and its words ride in the params (the spec's U row
                    // 86), which a reader shows under that id (`MountViewWire::shown_params`); give the row the typed
                    // refusal when `MountBuilds` keeps it typed.
                    row.error = vike_utility::errors::Declared::declared_id(&why)
                        .and_then(vike_errors_table::entry_of_word)
                        .map(|entry| vike_errors::ErrorCode::of(entry.id, []).into());
                    row.params = why.to_string();
                    row.not_running = true;
                    // Refused (its build failed, or the start refused its file), not waiting for its build.
                    row.refused =
                        self.shared.mount_builds.get().is_some_and(|b| b.refused(mount_name(&row)));
                    // Else it waits for its build: building, or a builder that does not answer yet.
                    row.building = !row.refused;
                    true
                }
                None => false,
            };
            match at {
                Some(at) => {
                    write_live_mount(&mut row, live.remove(at), &records);
                    rows.push(row);
                }
                None if row.mount_id.is_none()
                    || !core_has_said
                    || deactivated(&row)
                    || building =>
                {
                    rows.push(row);
                }
                None => {}
            }
        }
        for mount in live {
            // The words of its key, empty where it names none (the line it always said).
            let venue = mount.venue.map_or("", vike_model::Venue::word);
            let interval = mount.interval.map(|i| i.to_string()).unwrap_or_default();
            let mut row = vike_tradehub_client::wire::MountViewWire {
                order_client_id_code: None,
                strategy: vike_marketdata::Symbol::new("unknown"),
                params: format!("venue={venue} symbol={} interval={interval}", mount.symbol),
                live: current_venue_blocks(&snap.portfolio.venues).any(|block| {
                    Some(block.venue) == mount.venue
                        && block.tier != Some(vike_model::AccountTier::Paper)
                }),
                venue: None,
                symbol: None,
                interval: None,
                mount_id: None,
                typed_params: None,
                asset_class: None,
                latched: false,
                stopped: false,
                stop_cause: None,
                route_key: None,
                tier: None,
                not_running: false,
                refused: false,
                building: false,
                // A runtime mount is never a `.rs` file (`crate::config::not_at_runtime`), so it has no sandbox.
                sandbox: None,
                error: None,
            };
            write_live_mount(&mut row, mount, &records);
            rows.push(row);
        }
        rows
    }

    /// The mount rows the LIVE core reports — [`MountLiveParams`] (id, series key, typed params) per
    /// mount, in the core's own mount order — read off the arc-swap snapshot cell PER CALL, exactly like
    /// [`Self::snapshot_frame_now`] (a read, never the fold).
    ///
    /// ⚠ Distinct from [`Self::mounts`], and the distinction is the whole defect being fixed: that
    /// one is the PROCESS-STATIC boot block, cloned off a value captured before the first tick, so
    /// its rendered params string is stale the moment an `UpdateParams` lands. This one is what each
    /// mount holds NOW, which is the only thing a read-modify-write may be built on.
    ///
    /// The `Option` is the mount's own answer (`vike_model::Strategy::params`' default), NOT a
    /// failure: a mount that publishes no typed params is a mount `UpdateParams` cannot address
    /// either. The RESIDUAL row is filtered out here — it describes no mount, carries an empty key,
    /// and would otherwise misalign an order-matched overlay.
    ///
    /// An OCCASIONAL request/response verb like the two above: `StrategyStatus` is not the push
    /// stream, so serializing N mounts' params per call is not the constraint.
    pub fn live_mount_params(&self) -> Vec<MountLiveParams> {
        live_mount_params_of(&self.shared.cell.load_full())
    }
}
