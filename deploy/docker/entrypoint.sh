#!/usr/bin/env bash
# entrypoint.sh — PID 1 for the backend image, and the server install's supervisor on a host: prove the mounted
# project folder can start the daemons, lay the image's release payload into it, then run the daemons under ONE
# loop, [`serve`], each under its own unit's rules. The image's plain start and the server install run the SAME
# loop (decision 0260 as amended 2026-12-11); they differ in the set of daemons and in what runs before it.
#
#     entrypoint.sh                                            # the image's CMD; args go to `tradehub`
#     entrypoint.sh --server                                   # the server install: EVERY daemon (0260)
#     entrypoint.sh --server --host                            # the same, from <project>/bin on the host
#     entrypoint.sh --selftest                                 # run the sibling selftest, no daemon
#
# Which daemons run is the `config.supervised_daemons` row (comma-separated verbs of [`SERVER_RULES`]). With no
# row, `--server` runs every one and the plain start every one but [`IMAGE_OMITS`] (no gateway and no telegram
# channel), so a daemon added to the roster arrives in a user's container and on a server alike. A daemon that
# fails is restarted alone after its unit's `RestartSec=`, and the container stays up. (Until 2026-12-11 the plain
# start had a loop of its own: three fixed children, no datahub, and any child's death took the container down.)
#
# ## ⚠ THE MOUNT SHADOWS THE IMAGE — this file installs a payload for that one sentence
#
# The project folder is a BIND MOUNT (`docker run -v /srv/vike-<unit>:/project`), not a baked layer,
# because settings, credentials, state and data must outlive the image
# (`docs/decisions/0026-containerisation-additive-backend-image.md`). The consequence is easy to
# state and easy to forget: **every path that resolves against `<project>` resolves against the
# HOST's directory, so anything this image baked at `<project>/bin/...` is invisible at runtime.**
#
# That is not a cosmetic loss, because the tool ladders do not FAIL when their project rung is
# empty — they fall through. `crates/bridges/dukascopy/src/config.rs`'s `resolve_dukascopy_tools`
# documents both ladders, and the JVM one ends at rung 3: the bare name `java`, looked up on `PATH`.
# A slim image has no `java` on `PATH`, so the venue degrades to paper reporting a program that
# names nothing — a SILENT failure, which is the class this whole repository is organised against.
#
# So the image carries the release's runtime-tool ASSETS at `/opt/vike/tools`, where the mount cannot shadow
# them, and [`install_payload`] lays them into the mounted project at every plain start through the deploy's own
# install (`deploy/docker/vikectl`'s `install-tools`): the one install a server deploy and
# `scripts/fetch_release_tools.sh` run too (decision 0026 as amended 2026-12-11).
#
# ## ⚠ THE DAEMON PROFILE IS A ROW, and this image's CMD names no file
#
# The image runs `tradehub` (the multicall verb — the `vike-tradehub` CRATE keeps its name) with NO
# `--config`: decision 0086 ("settings live only in the database") retires reading a daemon profile from a
# file, and the active daemon-profile ROW in `<project>/settings/db/vike.db` decides venue, symbol and
# strategy. On the FIRST start of a fresh folder this script creates the default settings database
# (`vike-trader secrets init`, the EMPTY store), as the server install does; the daemon then starts EMPTY (no
# strategy, no account, its door open) and restarts itself into the first profile stored (decision 0260 as
# amended 2026-11-16). Build that row against the mounted project with `docker run --rm --user "$(id -u):$(id
# -g)" -v <project>:/project --entrypoint /opt/vike/bin/vike-trader <image> config profile create daemon <name>
# --venue <v> --asset-class <c> --symbol <sym> --strategy <path>`. ⚠ `--entrypoint` is not optional: every
# argument after the image name is handed to `tradehub`, so without it the whole container starts and the
# daemon refuses `unknown argument: vike-trader`.
#
# ## ⚠ SIGTERM — and why there is no `exec`
#
# This script once ended in `exec "$BIN_DIR/trade" "$@"`: with ONE process the daemon replaced this shell,
# became PID 1, and `docker stop`'s SIGTERM landed on its own handler. A shell as PID 1 does NOT forward
# SIGTERM to its children, and with several daemons `exec` is structurally unavailable. So [`serve`] installs
# `trap 'STOPPING=1' TERM INT` BEFORE its first daemon starts and, on `docker stop`, stops the daemons ONE AT
# A TIME in reverse start order, each given its unit's stop window: the tradehub first, so its teardown (the
# resting-order cancel sweep, the strategy-state save, the terminal journal snapshot) runs before anything it
# leans on goes. Without the trap `docker stop` waits out `--stop-timeout`, SIGKILL wins and the resting book
# is ABANDONED at the venue — the defect `crates/vike-ops/tests/container_deploy/graceful_stop_pin.rs` exists
# to keep fixed, reached through the container. `deploy/docker/entrypoint_selftest.sh` proves the stop
# against a real process tree, with a mutation that removes the trap. The residual: PID 1 ignores signals
# whose disposition is still the default, so there is a window of a few shell statements before the trap,
# earlier than any daemon.
#
# ## Reaping — measured rather than assumed
#
# A `tini`-style reaper earns its place when PID 1 collects orphaned children. ⚠ **`strategy-builder` spawns
# `cargo`, which spawns `rustc`**, so orphans ARE reachable here — kill the builder mid-build and its compiler
# children are re-parented to PID 1. An init process is still NOT added, and the reason is that bash IS one
# for this purpose: bash's SIGCHLD handling calls `waitpid(-1, …)`, which reaps ANY terminated child
# including re-parented strangers, discarding the ones it has no job for. What bash does not do is FORWARD a
# signal to a grandchild it never started — which costs nothing here, because a stop tears down the whole PID
# namespace moments later and `cargo` holds no venue state. Adding `tini` would buy process-group signalling
# and a package this image refuses to install; the trade is stated so the next reader weighs it rather than
# rediscovers it.
set -uo pipefail

# The house style for this directory is `set -uo pipefail` WITHOUT `-e` (unanimous across
# `deploy/**/*.sh`), so every step below reports its own failure through `die` rather than trusting
# an exit status to propagate. That is the right shape here anyway: a daemon that signs real orders
# must not start on a half-checked box, and "which step failed" is the first thing an operator asks.

# The image's private paths. Overridable ONLY so `entrypoint_selftest.sh` can drive this script's REAL `main`
# against a scratch tree — a selftest that re-implemented the start sequence would be testing its own copy, which
# is the failure mode that makes a gate decorative. Nothing in the image sets any of them, and
# `crates/vike-ops/tests/container_deploy/container_image_gate.rs` pins the defaults so a Dockerfile that put
# them somewhere else could not silently disagree with them.
#   * STAGE_DIR: the release's runtime-tool assets with their `SHA256SUMS` lines, as the release attaches them
#     (`scripts/release_container_image.sh`'s `stage`), which [`install_payload`] lays into the project;
#   * BIN_DIR: the multicall binary and its links;
#   * VIKECTL: the server install's `vikectl`, whose `install-tools` verb is the one install.
readonly STAGE_DIR="${VIKE_IMAGE_STAGE_DIR:-/opt/vike/tools}"
readonly BIN_DIR="${VIKE_IMAGE_BIN_DIR:-/opt/vike/bin}"
readonly VIKECTL="${VIKE_IMAGE_VIKECTL:-/opt/vike/vikectl}"
# The supervisor's poll cadence in seconds: how often [`serve`] asks whether a daemon has died, and how often
# a stop asks whether the daemon it stops is gone. Overridable for the SAME single reader as the paths above
# and for nothing else — and the image never sets it, so a container polls once a second.
#
# ⚠ The selftest needs it because every start it drives ends in a stop, and a stop waits out one
# whole nap after the daemon has already exited: a second per case, ~25 cases, MEASURED
# 2026-10-03 as 19 of the selftest's 28.5 s on a the latency box lane (28.5 s against 9.6 s with the naps at
# 0.05 s and nothing else changed). The cadence decides only how SOON a decision is noticed, never
# which decision is taken, so a selftest run at 0.05 s still drives every arm of the real loop;
# one of its stop cases is still driven at this default.
#
# A value that is not a positive number falls back to 1 rather than reaching `sleep`: `sleep 0`, or
# a `sleep` that refuses its argument, would turn PID 1's wait into a busy loop.
readonly SUPERVISE_NAP_ASKED="${VIKE_IMAGE_SUPERVISE_NAP:-1}"
if [[ "$SUPERVISE_NAP_ASKED" =~ ^([1-9][0-9]*(\.[0-9]+)?|0?\.[0-9]*[1-9][0-9]*)$ ]]; then
  readonly SUPERVISE_NAP="$SUPERVISE_NAP_ASKED"
else
  readonly SUPERVISE_NAP=1
fi
# ⚠ `TEMPLATE_FILE` and `PROFILE_NAME` are GONE (decision 0086): there is no daemon-profile FILE any
# more to stage into the image, print via `--template`, or name in a refusal — the active row in
# `<project>/settings/db/vike.db` decides the mount, and `vike-trader config profile create daemon` is the
# writer that builds one.

# The lead-in on every line this script prints. Distinct from the daemon's own output, which is
# JSON — an operator reading `docker logs` must be able to tell the wrapper from the process.
log() { printf 'vike-entrypoint: %s\n' "$*"; }
die() {
  printf 'vike-entrypoint: FATAL: %s\n' "$*" >&2
  exit 1
}

# =================================================================================================
# THE IMAGE'S PAYLOAD — laid down by the deploy's own install
# =================================================================================================

# Lay the release payload this image carries (`STAGE_DIR`: the release's runtime-tool assets, the strategy
# library and the strategy SDK snapshot, each with its `SHA256SUMS` line) into the mounted project, through
# `deploy/docker/vikectl`'s `install-tools`: the same install a server deploy runs (its step 5) and
# `scripts/fetch_release_tools.sh` runs by hand, so the three cannot lay a row down three ways. Every asset's
# bytes are held to its line first; a row whose installed copy is already the release's is not touched; a
# tree row is swapped in by a rename; and nothing in `<project>/bin` that no row names is touched at all, but a
# stale `bin/vike-relay` or `bin/vike-cloud-tunnel` (the tunnel client's names until v0.1.109), which is removed.
# (Until 2026-12-11 this image swapped `<project>/bin` WHOLESALE for a stamped copy of its own, and refused a
# `bin/` it had not stamped.)
install_payload() {
  local project="$1"
  if [ ! -f "$STAGE_DIR/SHA256SUMS" ]; then
    log "this image carries no release payload; '$project/bin' left as it is"
    return 0
  fi
  log "installing the image's release payload into '$project' (vikectl install-tools, the deploy's own install)"
  bash "$VIKECTL" --project "$project" install-tools "$STAGE_DIR" image ||
    die "the image's release payload did not install into '$project' (vikectl's reason is above). Nothing \
was started."
}

# =================================================================================================
# START
# =================================================================================================

# `<project>` is DERIVED from `VIKE_SETTINGS_DIR` rather than read from a second variable, because
# "which project am I in" must have ONE answer — the rule `vike_paths::state_path`'s
# `project_bin_dir_from` implements on the Rust side, where `bin/` hangs off the OVERRIDE's root
# exactly like this. A second variable here could disagree with the daemon about where its own
# tools are.
resolve_project() {
  local settings="${VIKE_SETTINGS_DIR:-}"
  [ -n "$settings" ] ||
    die "VIKE_SETTINGS_DIR is unset. The image sets it; something has unset it. Without it the \
project walk starts at the working directory and a container's is not a project — every venue \
would silently stay on paper."
  printf '%s\n' "$(dirname "$settings")"
}

# ⚠ `profile_arg` is GONE (decision 0086): `--config` is now RETIRED on the daemon's own parser
# (accepted for one release, its value ignored, never a file this wrapper needs to find and check) —
# see `check_project`'s doc for what replaced the file-existence tier it used to feed.

# ⚠ THE most likely operator mistake, and the one with the worst failure mode: forgetting `-v`.
#
# Docker's default working directory is `/` and an unmounted `/project` is an empty directory in the
# image, so the settings walk finds nothing, the credential store is absent, and every venue stays
# on PAPER — with no error, because "no settings" and "settings that say nothing" are
# indistinguishable downstream (`crates/vike-paths/src/state_path.rs`'s `project_settings_dir`
# carries that history, and `deploy/vike-tradehub.service`'s pre-flight block is the native cure).
# So this refuses, naming the flag.
#
# ## ⚠ TWO TIERS, and the split is what keeps the message useful
#
# Tier 1 is the MOUNT. If `/project` or `/project/settings` is not there, everything below is noise:
# an unmounted project has no `settings/state` and no profile BECAUSE it has nothing, and listing
# those as separate problems buries the one that matters.
#
# Tier 2 is what must be INSIDE a real project folder, and those are collected and reported
# TOGETHER, because fixing a box one restart at a time is a worse experience than being handed the
# list. A
# first run on a fresh folder is missing BOTH of these, and reporting one, being fixed, then
# reporting the other is two round trips through a container start.
#
# ## ⚠ IT REFUSES; IT DOES NOT CREATE
#
# `mkdir -p` was the alternative for `settings/state` and it is wrong three times over. The native
# reference REFUSES the same case — systemd will not start a unit whose `ReadWritePaths=` names a
# missing path (status=226), which `deploy/vike-tradehub.service` documents in its own
# `ReadWritePaths=` block — and `docs/decisions/0026-containerisation-additive-backend-image.md`
# forbids the image being the weaker shape, not the stranger one. It would also be a fix that stops
# working exactly when an operator takes the better advice: the TIGHTER run recipe in
# `docs/ops/tradehub-container.md` mounts the project `:ro` with `settings/state` as its own bind,
# so the `mkdir` would fail there while succeeding on the loose one. And a missing `settings/state`
# under that recipe means the BIND is wrong — creating the directory would paper over a
# misconfigured mount and hand the operator a HALT file inside the container that vanishes on the
# next `docker run`.
#
# Creating a DIRECTORY would not have breached the credential-store rules (those forbid this
# Creating a DIRECTORY would not have breached the credential-store rules (those forbid this
# workspace writing a credential FILE, and say nothing about a `mkdir`), so the refusal is not
# obedience to them. What a FIRST start of a fresh folder does create is the default settings
# database, through the product's own verb (`vike-trader secrets init`, [`start_daemons`]), which writes
# no account and no key.
# ── The append-atomicity probe ──────────────────────────────────────────────────────────────────
#
# ⚠ THIS EXISTS BECAUSE A HOST BIND MOUNT CAN LOSE WRITES, SILENTLY. Measured 2026-08-24 on Docker
# Desktop 29.7.2 / Windows 11 / WSL2: four processes appending 25 lines each into one file opened
# `>>` left **36 of 100** lines, and this repository's own
# `crates/vike-change-journal/tests/change_journal_concurrent.rs` run with TMPDIR on that mount reported
# `got 60 of 200`. Not torn lines: LOST writes. The same binary on the container's own overlayfs
# passed, so it is the mount, not the test. `O_APPEND` atomicity is not preserved across the
# host-passthrough layer (gRPC-FUSE / virtiofs), so unserialised concurrent appends overwrite one
# another. And it fails with NOTHING TO SEE — no error, no short write, just a ledger that is
# quietly incomplete.
#
# ⚠ **THE PROBE TESTS THE FLOCK-SERIALISED PATTERN, BECAUSE THAT IS NOW WHAT THE JOURNAL DOES.**
# `crates/vike-change-journal/src/lib.rs`'s `append_record` takes an exclusive advisory lock on
# `<dir>/changes.lock` (`CHANGES_LOCK_FILE`) around its open/write/`sync_data`, precisely because
# `flock` IS honoured across that mount (measured the same day: a second process was refused while
# the first held, and acquired after release) and the identical four-process probe with each append
# serialised behind `flock` left **100 of 100**. A probe that still measured plain `>>` would refuse
# a filesystem this daemon now handles correctly, and would have stopped testing the real write
# pattern — wrong twice over.
#
# What it therefore still catches is the case that is genuinely not survivable: a filesystem where
# `flock` itself is a no-op (or errors), so serialising does not serialise and the loss happens
# anyway. That is the only remaining shape, and there is no code change that rescues it.
#
# WHY IT TESTS THE PROPERTY RATHER THAN SNIFFING THE FILESYSTEM. `stat -f` reports `UNKNOWN` for
# the Docker Desktop mount and a real name elsewhere, so a type check would "work" — and would be a
# proxy. It would miss NFS, miss a future passthrough with a recognised name, and refuse a healthy
# filesystem whose name we failed to list. Serialised concurrent appends are the thing the journal
# actually needs, so that is what is measured.
#
# The probe is the smallest honest version of the real test: N processes each taking the lock, doing
# ONE `>>` append and releasing, M times over — the journal's own per-record shape — then a line
# count plus a count of acquisitions that FAILED. It writes into a temporary directory under the
# path being judged and removes it, so it proves the property of THAT filesystem and leaves nothing
# behind.
append_atomicity_ok() {
  local dir="$1" procs=4 lines=25 want probe rc=0
  want=$((procs * lines))
  # No `flock(1)` = no measurement. 2 is "could not run", never a verdict: refusing a mount because
  # this image lost a coreutil would be the same mistake as trusting a filesystem name.
  command -v flock > /dev/null 2>&1 || return 2
  probe="$dir/.vike-append-probe.$$"
  mkdir -p "$probe" 2> /dev/null || return 2   # 2 = could not run; NOT a verdict
  # The sentinel, opened `>>` rather than `>` for the same reason the Rust guard passes
  # `truncate(false)`: never rewrite a file another process may be holding.
  : >> "$probe/lock" 2> /dev/null || { rm -rf "$probe" 2> /dev/null; return 2; }
  local i
  for i in $(seq 1 "$procs"); do
    (
      # One fd per process — a distinct open file description, which is what `flock` keys on, so
      # these really contend with one another exactly as separate `append_record` calls do.
      exec 9>> "$probe/lock"
      local j
      for j in $(seq 1 "$lines"); do
        # A FAILED acquire is recorded rather than swallowed: "the lock does not work here" is the
        # one diagnosis this probe now exists to make, and a silent fallthrough to a bare append
        # would let it read as a healthy filesystem.
        flock 9 || printf 'x\n' >> "$probe/lockfail"
        printf 'p%s-l%s\n' "$i" "$j" >> "$probe/log"
        flock -u 9
      done
    ) &
  done
  wait
  # ⚠ Both counts are read through a `-f` test rather than `wc -l < file 2>/dev/null`: a FAILED
  # input redirection is reported by the shell BEFORE the `2>` takes effect, so the tidy-looking
  # spelling prints "No such file or directory" every healthy run — and `lockfail` is absent on
  # every healthy run by construction.
  local got=0 fails=0
  [ -f "$probe/log" ] && got=$(wc -l < "$probe/log")
  [ -f "$probe/lockfail" ] && fails=$(wc -l < "$probe/lockfail")
  rm -rf "$probe" 2> /dev/null
  APPEND_PROBE_GOT="$got"
  APPEND_PROBE_WANT="$want"
  APPEND_PROBE_LOCKFAIL="$fails"
  { [ "$got" -eq "$want" ] && [ "$fails" -eq 0 ]; } || rc=1
  return $rc
}

check_project() {
  local project="$1" settings="$2"

  # ── Tier 1: the mount ─────────────────────────────────────────────────────────────────────────
  [ -d "$project" ] ||
    die "the project folder '$project' is not a directory. Mount it: \
docker run -v /srv/vike-<unit>:$project ..."
  [ -d "$settings" ] ||
    die "'$settings' is not a directory, so this container has NO settings and NO credentials — \
every venue would stay on paper with nothing in the log to say why.
  Mount a real project folder: docker run -v /srv/vike-<unit>:$project ...
  and make sure it carries settings/ and settings/state/ (docs/ops/tradehub-container.md)."

  # ── Tier 2: what a real project folder must carry ─────────────────────────────────────────────
  local problems=0 report=""

  if [ ! -d "$settings/state" ]; then
    problems=$((problems + 1))
    report="$report
  [$problems] '$settings/state' is missing — the daemon's state directory (with settings/db, one of the
      two paths the daemon is allowed to write).
      The HALT kill switch lives there (settings/state/HALT) and NOTHING creates it lazily:
      crates/vike-boot/src/halt.rs's halt_path_arming_error probes the parent, finds no
      directory, and the daemon logs 'HALT KILL SWITCH IS NOT ARMABLE' — reached even on a paper
      mount. The switch is then dead until somebody reaches for it mid-incident and 'touch' fails
      with ENOENT. The rolling log file lands in the same directory.
      Fix, on the HOST, inside the folder you pass to -v:
          mkdir -p <your-project>/settings/state"
  fi

  # ⚠ A missing settings DATABASE is no finding here any more (2026-12-11): the first start creates the
  # default one ([`start_daemons`], `vike-trader secrets init`), as the server install always did, and the
  # tradehub then starts EMPTY and restarts itself into the first profile stored (decision 0260).


  # ── Tier 3: can this filesystem actually HOLD the change journal? ─────────────────────────────
  # Only worth asking once the state directory exists, so it runs after the Tier-2 arm above.
  if [ -d "$settings/state" ] && [ "${VIKE_SKIP_APPEND_PROBE:-}" != "1" ]; then
    append_atomicity_ok "$settings/state"
    case $? in
      1)
        problems=$((problems + 1))
        report="$report
  [$problems] '$settings/state' LOSES APPENDS EVEN UNDER A LOCK — $APPEND_PROBE_GOT of
      $APPEND_PROBE_WANT lines survived a $((APPEND_PROBE_WANT / 25))-process probe in which every
      append was serialised behind flock ($APPEND_PROBE_LOCKFAIL acquisitions failed outright).
      That means this filesystem's LOCKING IS A NO-OP: serialising does not serialise. This is not
      survivable and no setting fixes it.
      The change journal is appended by more than one process (the daemon on a control-socket
      settings write, the GUI on a credential rotation) and every append takes an exclusive lock on
      <state>/changes/changes.lock precisely so that a filesystem which does not preserve O_APPEND
      atomicity — a Docker Desktop host bind mount is one — stays correct anyway. A filesystem where
      the lock itself does nothing has no such fallback.
      ⚠ It fails with NOTHING TO SEE: no error is logged, no write reports short. The ledger just
      stops being complete.
      Fix: put the WRITABLE paths somewhere with working locks. Docker volumes live on ext4 inside
      the VM and never cross a passthrough layer:
          docker volume create vike-state
          docker volume create vike-data
          docker run -v /srv/vike-<unit>:$project:ro \
                     -v vike-state:$settings/state \
                     -v vike-data:$project/data ...
      Drop --user with a named volume: it is owned by whoever first writes it.
      Full recipe and the measurements behind this: docs/ops/tradehub-container.md.
      To proceed anyway (you accept an incomplete ledger): VIKE_SKIP_APPEND_PROBE=1"
        ;;
      2)
        # Could not run the probe at all — report it, refuse nothing. A probe that cannot execute
        # is not evidence, and turning "I could not measure" into "your mount is broken" would be
        # the same mistake as trusting a filesystem name.
        log "WARNING: could not run the append probe in '$settings/state' — proceeding unmeasured"
        ;;
    esac
  fi
  [ "$problems" -eq 0 ] ||
    die "this project folder cannot start the daemon — $problems problem(s):
$report

  All of it lives in the directory you mounted; see docs/ops/tradehub-container.md's first run."
}

# =================================================================================================
# THE DAEMONS — one loop for the image and the server install (decision 0260 as amended 2026-12-11)
# =================================================================================================

# ⚠ **THE LINK NAMES ARE THE MULTICALL'S VERBS.** `crates/vike-backend/src/lib.rs`'s `program_name` routes on
# a link's BASENAME and `resolve` matches it against `crates/vike-backend/src/main.rs`'s `TOOLS` by EXACT string
# with no aliases; [`serve`] spawns `vike-backend <verb>`, routed the same way. A verb that table does not carry
# prints the dispatcher's tool list and exits 2, which the loop restarts every `RestartSec=` — loud, but only in
# the log. `scripts/release_container_image.sh`'s `BINARIES` stages a link for every verb of [`SERVER_RULES`],
# and `crates/vike-ops/tests/container_deploy/container_image_gate.rs` holds the roster against it.
readonly CHILD_TRADEHUB="tradehub"
readonly CHILD_BUILDER="strategy-builder"

# ⚠ **THE PLAIN START RUNS NO GATEWAY AND NO TELEGRAM CHANNEL unless the `config.supervised_daemons` row names
# them** (decision 0164, D11; decision 0026: the plain image is the paper and backtest image, carrying its
# datahub since decision 0260's amendment of 2026-12-11). The `tradehub` verb reaches every demo/live venue
# session through the `gatewayhub` daemon, and the gateway refuses to start without hub keys a fresh paper
# folder does not hold, so INSIDE A PLAIN IMAGE:
#   * a paper account runs WITH THE LIVE GATE OFF (`flags.tradehub_live` unset or false) as before: a box with
#     only paper accounts never asks for the gateway; with the gate ON its feeds are dials to the datahub's
#     strategy lane, which the image now runs;
#   * a demo or live account in the project's store is NOT RUNNING with `GatewayUnavailable` ("gatewayhub
#     unavailable") after the bounded connect wait (`config.gatewayhub_connect_wait_ms`, 60 s by default),
#     never a paper client in its place (decision 0156);
#   * LIVE TRADING IS A SERVER INSTALL (`--server`, below, which `deploy/docker/vikectl` starts), or a plain
#     image whose row names `gatewayhub`: the row is the one switch, and the image takes no other.
# `entrypoint_selftest.sh`'s plain-start section runs the default set and checks that neither starts.
readonly IMAGE_OMITS="gatewayhub telegram"

# Raised by `serve`'s trap: a stop somebody asked for. The loop reads it between passes; nothing here is
# concurrent, a trap runs BETWEEN commands.
STOPPING=0
# Sleep, INTERRUPTIBLY.
#
# ⚠ `sleep N &` + `wait $!`, never a bare `sleep`, and that IS the SIGTERM path rather than a style
# choice: bash runs a trap only BETWEEN commands, so a foreground `sleep 1` would hold
# the trap off for its whole duration on every `docker stop`. `wait` is a builtin and IS
# interruptible. `$!` names ONE pid, so this cannot answer for some other job either — which is the
# defect [`serve`]'s wait documents.
#
# ⚠ The cost, stated rather than hidden: one `fork`+`exec` per second in PID 1 for the container's
# whole life. That is noise against anything else in this image, and it buys a stop path that does
# not depend on bash's job table. The zero-fork spellings (`read -t` against a held-open FIFO) trade
# it for a file this script would have to create, hold and clean up — more moving parts on the start
# path than a fork per second is worth.
nap() {
  sleep "$1" &
  wait $! 2> /dev/null
  return 0
}

# ⚠ **WHY THE STRATEGY BUILDER IS CONDITIONAL.**
#
# `crates/vike-strategy-builder/src/builder.rs`'s `run` REFUSES TO START unless BOTH a daemon device it
# admits (a row of the project's access list, below) and its source are there, and it is right to:
# that service compiles and RUNS whatever source an authenticated caller sends it, and it admits only the
# two daemons' own device keys, `server/tradehub` and `server/backtesthub` (decision 0288's amendment of
# 2026-12-10), whose PUBLIC halves it reads before its jail; it holds no key of its own. With neither
# row it would serve nobody, and with no strategy SDK it would point `cargo` at a tree that does not
# exist. The rows are `vike-trader backend mint-missing`'s, which every start runs before the first daemon
# ([`start_daemons`]); the source belongs to the release the operator runs, and the image's payload carries it
# ([`install_payload`]) when its release did. It is the strategy SDK
# snapshots under `<project>/vendor/vike-strategy-source`
# ([`STRATEGY_SOURCE_REL`], `crates/vike-rust-strategy/src/sdk.rs`'s `SDK_SOURCE_DIR`), one `sdk-N/` each
# holding its marker `sdk-N/SDK` (decision 0296), which a deploy adds and `scripts/fetch_release_tools.sh
# strategy-source --project <root>` adds by hand — so it arrives through the project MOUNT, and the supervisor
# passes the folder as the service's `--sdk-root` ARGUMENT (decision 0111: no setting is a variable).
#
# So a start can meet a service that will not start, and the alternatives were:
#
#   (a) start it anyway and let it exit FAILURE: restarted every `RestartSec=` for ever, a loop that says
#       nothing an operator can act on.
#   (b) refuse the whole start up front: every other daemon lost for one optional one.
#   (c) mark it `off`, and log why it is not running. This.
#
# (c) is `docs/decisions/0013-degrade-vs-refuse.md`'s shape: an unconfigured CAPABILITY degrades
# loudly, it does not refuse a start. It is also NOT a new opt-in flag — which the author's ruling
# forbids — because it introduces no name of its own: it reads the service's OWN two preconditions,
# from the SAME place the service reads them: the devices are live rows of the project's access list,
# asked through the product — `vike-trader access ls` prints a person, device, role and key id per row and
# never a key — and the tree is the very path this supervisor passes it.
#
# ⚠ The retired builder key (the `VIKE_STRATEGY_BUILDER_KEY` row, and before it a variable or a mounted
# file) is read by NOTHING and is no precondition: a `docker run` that still files or passes one gets the
# same loud skip as one that passes nothing, never a crash.
#
# Prints why the builder cannot start — each reason a clause, joined by "; " — or nothing at all
# when it can. `$1` is the SDK root it would be given.
#
# ⚠ "No device" is said only when `access ls` ANSWERED (exit 0). A store that exists and cannot be
# read makes it exit non-zero, and with stderr dropped that used to read as "no row" too — a
# builder whose devices are listed, skipped under the wrong reason. A failed read is asked again
# ([`STORE_READ_TRIES`]) and, still failing, is its own reason, carrying stderr's last line
# (stdout is empty on a failed read, so the merged capture's last line is stderr's).
builder_blockers() {
  local tree="$1" why="" out rc try
  for ((try = 1; try <= STORE_READ_TRIES; try++)); do
    out="$("$SERVER_BIN/vike-trader" access ls 2>&1)"
    rc=$?
    [ "$rc" -ne 0 ] || break
    [ "$try" -eq "$STORE_READ_TRIES" ] || sleep 1
  done
  if [ "$rc" -ne 0 ]; then
    why="$why; cannot read the access list to look for the daemons' devices server/tradehub and \
server/backtesthub ('vike-trader access ls' failed $STORE_READ_TRIES times, 1 s apart; last exit $rc: \
${out##*$'\n'})"
  elif ! grep -Eq '^server/(tradehub|backtesthub)  .*  live$' <<< "$out"; then
    why="$why; the access list holds no live server/tradehub or server/backtesthub device, the only keys \
the builder admits"
  fi
  compgen -G "$tree/sdk-*/SDK" > /dev/null ||
    why="$why; there is no strategy SDK snapshot (sdk-N/ holding its marker sdk-N/SDK) under $tree"
  printf '%s' "${why#; }"
}

# The parent of the builder's SDK snapshots, relative to the project — see [`builder_blockers`]'s doc.
readonly STRATEGY_SOURCE_REL="vendor/vike-strategy-source"

# How many times [`builder_blockers`] and [`choose_daemons`] ask the store, 1 s apart, before they call it
# unreadable. One
# ask was not enough: on the CI box 2026-11-11 a `vikectl up` asked while the other daemons were opening
# `vike.db`, the read failed, and a builder whose row exists was skipped until the next `up`.
readonly STORE_READ_TRIES=5

# =================================================================================================
# THE LOOP — every daemon of the set, each under its own unit's rules (decision 0260)
# =================================================================================================
#
# `entrypoint.sh --server` is what `deploy/docker/vikectl` starts, in one of two launch modes that share
# every line below: as the ONE container of this image, or (`--server --host`) directly on the host as the
# app user, from `<project>/bin`, under a user unit kept in the app folder. The image's plain start (no
# argument) runs the same loop over its own set ([`IMAGE_OMITS`]); in every launch the `config.supervised_daemons`
# row, when there is one, is the set ([`choose_daemons`]). The roster is `deploy/docker/vikectl`'s
# `DEPLOY_UNITS`, in that order, run through `vike-backend <verb>` (the host has no per-verb links), and each
# daemon carries what its systemd unit carried, row by row in [`SERVER_RULES`]:
#
#   * a daemon that exits NON-ZERO is restarted alone after its `RestartSec=` (`Restart=on-failure`);
#     the others are not touched, and the container does not exit;
#   * one that exits 0 is not restarted (the telegram channel with its rows off exits 0 at its start, and so does
#     the door, `accesshub`, with no `config.accesshub_addr` row);
#   * the `force` status (`RestartForceExitStatus=`, also `SuccessExitStatus=`: the tradehub's late arm,
#     75) is a PLANNED restart, not a failure;
#   * the `prevent` status (`RestartPreventExitStatus=`: 78, a refusal only an operator mends, said in ONE line
#     naming the cure; a fresh install meets none since 2026-11-16: its tradehub and datahub start EMPTY, and each
#     exits 75 to be restarted into its first profile, decision 0260 as amended) PARKS that daemon: no restart loop, the rest keep running,
#     and a `page` row runs the `notify` verb once, as the unit's `OnFailure=` did. `vikectl status` shows
#     each parked daemon's line, and `vikectl restart <daemon>` starts it again once mended;
#   * the `memory` cap (`MemoryMax=`) is the daemon's own when this process may write its cgroup (a host
#     mode user unit delegates it); where it may not (a container), the one cap `vikectl` gives is all;
#   * the `preflight` rows run `vike-trader config check` before every start, as `ExecStartPre=` did. A check
#     that REFUSES (exit 1: a settings row, the daemon profile, a store that will not open) PARKS that
#     daemon exactly as its own 78 does, with the check's FAIL lines as its reason, ONE attempt and no retry
#     (owner 2026-11-15); the tradehub's reason is also its refusal note for `vike-trader trade health`. Any
#     other failed exit is a check that could not judge NOW (3: the settings store is held by another
#     process), retried after `RestartSec=`, as a failed `ExecStartPre=` was;
#   * the `after` column is the unit's `After=` on the roster's own units: a daemon is started only once
#     each of those that is running or about to start LISTENS (its own process holds a listening TCP
#     socket: the datahub's port, the gateway's), held at most `SERVER_AFTER_WAIT` seconds and then started
#     anyway, as the units would have. A dependency parked, done or off holds nothing. (Measured on the CI box's
#     first host-mode start: the tradehub started before the datahub listened, refused on "price feeds
#     unavailable" and came back 5 s later.)
#   * on SIGTERM (a `docker stop`) the daemons are stopped ONE AT A TIME in REVERSE start order — the
#     tradehub before the datahub and the gatewayhub, as the units' `After=` ordered a shutdown, so its
#     teardown still has the gateway behind it — each given its own `stop` seconds (`TimeoutStopSec=`,
#     systemd's 90 where the unit set none) and SIGKILLed after them, as systemd did. The supervisor
#     sends SIGTERM and nothing else: whether resting orders are cancelled stays the daemon's own
#     `flags.cancel_orders_on_shutdown` row.
#
# The numbers are copies, so they are COMPARED: `crates/vike-ops/tests/container_deploy/deploy_layout_gate/server_container.rs`
# holds every row against the tracked unit it came from, and the roster's order against `DEPLOY_UNITS`.
# What a launch mode cannot keep (a container's write grant per daemon, a host's namespace sandbox) is
# decision 0260's cost list, not a rule here. `docker run --restart unless-stopped`, or the host mode's
# user unit, brings the WHOLE supervisor back after a reboot; restarting a single daemon is this loop's job.
#
# verb               restart  stop  force  prevent  page  preflight  memory  after
readonly SERVER_RULES='
strategy-builder     5        90    -      -        no    no         -       -
gatewayhub           5        35    -      78       no    yes        10G     -
datahub              5        45    -      78       no    yes        8G      gatewayhub
backtesthub          5        90    -      78       no    yes        24G     -
accesshub            5        45    -      78       no    yes        1G      datahub,backtesthub
tradehub            5        60    75     78       yes   yes        2G      gatewayhub,datahub
telegram             5        45    -      78       no    yes        256M    tradehub
'
# The longest a start is held for its `after` daemons to listen, in seconds; then it starts anyway.
readonly SERVER_AFTER_WAIT=60
# What the supervisor last knew of each daemon, one `<verb> <state> <pid>` line each, for `vikectl
# status`; and the file `vikectl restart <daemon>` writes to ask for one start. Both in the state
# directory, the one writable place both the container and the app user share.
readonly SERVER_STATE_NAME="supervisor.state"
readonly SERVER_RESTART_NAME="supervisor.restart"
# The tradehub's refusal note (`vike_paths::state_path::TRADEHUB_REFUSED_START_FILE`, the spelling held by
# `crates/vike-ops/tests/container_deploy/deploy_layout_gate/server_container.rs`): what `vike-trader trade health` and the
# `notify` page read while the tradehub is parked. The tradehub writes it on its own 78 and removes it at its next start.
readonly SERVER_REFUSAL_NOTE_NAME="tradehub-refused-start"

# Each daemon's command line, as its unit's `ExecStart=` spelled it, with two departures held by the
# gate above: the builder's source is the release's SDK snapshots (`--sdk-root STRATEGY_SOURCE_REL`, what the deploy
# adds), not a checkout's `--workspace-root`, and the datahub names no `--store`: the `config.store_root` row decides
# its store, and `vikectl` grants that row's directory.
server_args() {
  local verb="$1" project="$2"
  case "$verb" in
    strategy-builder)
      printf '%s\n' --port 7881 --out-dir "$project/user_data/strategy-builds" --retain 2000 \
        --sdk-root "$project/$STRATEGY_SOURCE_REL"
      ;;
    datahub) printf '%s\n' --recorder-profile default ;;
    backtesthub) printf '%s\n' --addr ;;
  esac
}

S_VERB=()
S_RESTART=()
S_STOP=()
S_FORCE=()
S_PREVENT=()
S_PAGE=()
S_PREFLIGHT=()
S_MEMORY=()
S_AFTER=()
S_PID=()
S_STATE=()
S_DUE=()
S_HELD=()
SERVER_PROJECT=""
SERVER_STATE_DIR=""
SERVER_STATE=""
# The `tradehub`'s extra arguments: the image's CMD in the plain start ([`main`]), none under `--server`.
TRADEHUB_ARGS=()
# Where the server's two programs are: the image's `$BIN_DIR`, or under `--host` the directory this
# script was installed in (`<project>/bin`, beside `vike-backend` and `vike-trader`).
SERVER_BIN="$BIN_DIR"
# This supervisor's own cgroup directory when it may write it (a delegated user unit), else empty.
SERVER_CGROUP=""

# The daemons this start runs, into `SERVER_CHOSEN` (` verb verb `): the `config.supervised_daemons` row's verbs,
# else the launch's own set — every verb of SERVER_RULES under `--server` (`$1` = server), every one but
# [`IMAGE_OMITS`] in the plain start (`$1` = image). Asked through the product (`vike-trader config show`, which never
# needs `sqlite3`) like [`builder_blockers`] asks the access list: a read that fails is asked again, and a store
# that stays unreadable STOPS the start, never read as "no row". A word naming no daemon of the roster stops it too.
SERVER_CHOSEN=" "
choose_daemons() {
  local launch="$1" out="" rc=1 try row verb roster
  roster=" $(awk 'NF { printf "%s ", $1 }' <<< "$SERVER_RULES")"
  for ((try = 1; try <= STORE_READ_TRIES; try++)); do
    out="$("$SERVER_BIN/vike-trader" config show --section all --changed-only --filter config.supervised_daemons 2>&1)"
    rc=$?
    [[ "$out" != *"SOURCE UNREADABLE"* ]] || rc=1
    [ "$rc" -ne 0 ] || break
    [ "$try" -eq "$STORE_READ_TRIES" ] || sleep 1
  done
  [ "$rc" -eq 0 ] ||
    die "cannot read the config.supervised_daemons row ('vike-trader config show' failed $STORE_READ_TRIES times, 1 s \
apart; last: ${out##*$'\n'}). Nothing was started"
  # `<key>  <value>  <origin>`: the value is what lies between the key and the next two-space gap, so a list
  # written with a space after its commas is read whole.
  row="$(awk '$1 == "config.supervised_daemons" { sub(/^[^ ]+ +/, ""); sub(/  .*$/, ""); print; exit }' <<< "$out")"
  row="${row#\"}"
  row="${row%\"}"
  if [ -n "$row" ]; then
    for verb in ${row//,/ }; do
      [[ "$roster" == *" $verb "* ]] ||
        die "the config.supervised_daemons row names '$verb', which is no daemon of this supervisor (the roster:\
${roster% }). Nothing was started"
      SERVER_CHOSEN+="$verb "
    done
    log "the daemons: ${row//,/ } (the config.supervised_daemons row)"
    return 0
  fi
  for verb in $roster; do
    [ "$launch" = server ] || [[ " $IMAGE_OMITS " != *" $verb "* ]] || continue
    SERVER_CHOSEN+="$verb "
  done
}

load_server_rules() {
  local verb restart stop force prevent page preflight memory after
  while read -r verb restart stop force prevent page preflight memory after; do
    [ -n "$verb" ] || continue
    [[ "$SERVER_CHOSEN" == *" $verb "* ]] || continue
    S_VERB+=("$verb")
    S_RESTART+=("$restart")
    S_STOP+=("$stop")
    S_FORCE+=("$force")
    S_PREVENT+=("$prevent")
    S_PAGE+=("$page")
    S_PREFLIGHT+=("$preflight")
    S_MEMORY+=("$memory")
    S_AFTER+=("$after")
    S_PID+=(0)
    S_STATE+=(new)
    S_DUE+=(0)
    S_HELD+=(0)
  done <<< "$SERVER_RULES"
}

# Process `$1` holds a listening TCP socket (IPv4 or IPv6): one of its own descriptors is a socket whose
# inode its network namespace lists in state 0A (LISTEN).
server_listening() {
  local pid="$1" inodes
  inodes=" $(ls -l "/proc/$pid/fd" 2> /dev/null | sed -n 's/.*socket:\[\([0-9]*\)\].*/\1/p' | tr '\n' ' ')"
  [ "$inodes" != " " ] || return 1
  awk -v want="$inodes" 'FNR > 1 && $4 == "0A" && index(want, " " $10 " ") { found = 1 } END { exit !found }' \
    "/proc/$pid/net/tcp" "/proc/$pid/net/tcp6" 2> /dev/null
}

# The `after` daemons of daemon `i` that hold its start now: running and not yet listening, or about to
# start. Printed space-separated; nothing when none does.
server_after_pending() {
  local i="$1" dep j out=""
  [ "${S_AFTER[$i]}" != - ] || return 0
  for dep in ${S_AFTER[$i]//,/ }; do
    for j in "${!S_VERB[@]}"; do
      [ "${S_VERB[$j]}" = "$dep" ] || continue
      case "${S_STATE[$j]}" in
        running) server_listening "${S_PID[$j]}" || out+=" $dep" ;;
        new | waiting) out+=" $dep" ;;
      esac
    done
  done
  printf '%s' "${out# }"
}

# Per-daemon memory caps, where this process may write its own cgroup (cgroup v2, a delegated subtree):
# the supervisor moves itself into a `supervisor` leaf, turns the memory controller on for its children,
# and each daemon gets a leaf of its own with its rule's `memory.max`. Where it may not, it says so once.
# It also hands `pids` and `cpu` on, so a daemon may make cgroups of its own below its leaf (the backtesthub, one per
# research job: `crates/vike-sandbox/src/cgroup.rs`'s module doc); no daemon's leaf is capped by either (`pids.max`
# stays max, `cpu.weight` 100 each, so under a full box each daemon is given an equal share however many threads the
# others run). A controller it cannot hand on is said, and the memory caps hold without it.
server_cgroups_init() {
  local rel dir controller
  rel="$(sed -n 's/^0:://p' /proc/self/cgroup 2> /dev/null)"
  dir="/sys/fs/cgroup$rel"
  if [ -n "$rel" ] && [ -w "$dir/cgroup.subtree_control" ] && mkdir -p "$dir/supervisor" 2> /dev/null &&
    echo "$$" > "$dir/supervisor/cgroup.procs" 2> /dev/null &&
    echo "+memory" > "$dir/cgroup.subtree_control" 2> /dev/null; then
    SERVER_CGROUP="$dir"
    log "per-daemon memory caps: on (cgroup $rel)"
    for controller in pids cpu; do
      echo "+$controller" > "$dir/cgroup.subtree_control" 2> /dev/null ||
        log "the $controller controller is not handed on to the daemons here; the backtesthub's jobs keep their per-child caps"
    done
  else
    log "per-daemon memory caps: off (this cgroup is not delegated here); the launcher's cap is the one that holds"
  fi
}

# Run by the subshell that is about to BECOME daemon `i` (`start_server_daemon`): put itself into the daemon's own
# leaf, with its cap, so the daemon's first instruction already runs there. A daemon that split its leaf for cgroups of
# its own (the backtesthub's jobs) holds itself in that leaf's `daemon` child, since a cgroup v2 that hands controllers
# on holds no process: its restart enters that child (`vike_sandbox::cgroup::DAEMON_LEAF`, the same word).
server_cgroup_enter() {
  local i="$1" leaf
  [ -n "$SERVER_CGROUP" ] || return 0
  leaf="$SERVER_CGROUP/${S_VERB[$i]}"
  mkdir -p "$leaf" 2> /dev/null || return 0
  if [ "${S_MEMORY[$i]}" != - ]; then echo "${S_MEMORY[$i]}" > "$leaf/memory.max" 2> /dev/null; fi
  [ ! -d "$leaf/daemon" ] || leaf="$leaf/daemon"
  echo "$BASHPID" > "$leaf/cgroup.procs" 2> /dev/null ||
    log "could not move ${S_VERB[$i]} (pid $BASHPID) into its cgroup; it runs under the supervisor's"
}

write_server_state() {
  local i out=""
  for i in "${!S_VERB[@]}"; do
    out+="${S_VERB[$i]} ${S_STATE[$i]} ${S_PID[$i]}"$'\n'
  done
  { printf '%s' "$out" > "$SERVER_STATE.tmp" && mv -f "$SERVER_STATE.tmp" "$SERVER_STATE"; } 2> /dev/null || true
}

# PARK daemon `i`, saying `$2`: no restart loop, the rest keep running, and a `page` row runs the `notify` verb once,
# as the unit's `OnFailure=` did. `vikectl restart <daemon>` starts it again once mended.
park_server_daemon() {
  local i="$1" verb="${S_VERB[$1]}"
  log "$2"
  S_STATE[$i]=parked
  if [ "${S_PAGE[$i]}" = yes ]; then
    "$SERVER_BIN/vike-backend" notify "vike-$verb.service" > /dev/null 2>&1 &
    log "paged for vike-$verb.service (the notify verb, as the unit's OnFailure= ran it)"
  fi
}

# A pre-flight that REFUSED (`vike-trader config check` exit 1, its output `$2`) parks daemon `i` as its own 78 does. The
# reason is the check's FAIL rows (`FAIL  <subject>  <detail>`, one line each), else its last line (a refusal before the
# report: the dispatcher's own). The tradehub's is its refusal note too, written BEFORE the page, which reads it.
park_on_refused_check() {
  local i="$1" verb="${S_VERB[$1]}" reason
  reason="$(sed -nE 's/^FAIL  ([^ ]+( [^ ]+)*) {2,}(.*)$/\1: \3/p' <<< "$2")"
  [ -n "$reason" ] || reason="$(grep -av '^[[:space:]]*$' <<< "$2" | tail -n 1)"
  if [ "$verb" = "$CHILD_TRADEHUB" ]; then
    printf 'refused at %s\nits pre-flight, vike-trader config check, refused the start:\n%s\n' \
      "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$reason" > "$SERVER_STATE_DIR/$SERVER_REFUSAL_NOTE_NAME" 2> /dev/null ||
      log "the refusal note for vike-trader trade health was not written"
  fi
  park_server_daemon "$i" "$verb: pre-flight REFUSED (vike-trader config check exit 1): $(head -n 1 <<< "$reason"). \
PARKED, not retried; the other daemons keep running. Mend the cause, then 'vikectl restart $verb'"
}

# Start daemon `i` now; hold it while its `after` daemons do not listen yet (re-asked each pass of the loop,
# at most SERVER_AFTER_WAIT s); park it when its pre-flight refuses, or schedule its retry when the pre-flight
# could not judge.
start_server_daemon() {
  local i="$1" verb="${S_VERB[$1]}" args=() pid pending now check rc
  pending="$(server_after_pending "$i")"
  now=$(date +%s)
  if [ -n "$pending" ]; then
    if [ "${S_HELD[$i]}" = 0 ]; then
      S_HELD[$i]=$now
      log "holding $verb until $pending listen (its unit's After=), at most $SERVER_AFTER_WAIT s"
    fi
    if [ $((now - S_HELD[$i])) -lt "$SERVER_AFTER_WAIT" ]; then
      S_STATE[$i]=waiting
      S_DUE[$i]=$now
      return 0
    fi
    log "$verb: $pending did not listen within $SERVER_AFTER_WAIT s; starting it anyway, as the units would"
  elif [ "${S_HELD[$i]}" != 0 ]; then
    log "$verb: ${S_AFTER[$i]//,/ and } listen after $((now - S_HELD[$i])) s; starting it"
  fi
  S_HELD[$i]=0
  if [ "${S_PREFLIGHT[$i]}" = yes ]; then
    check="$("$SERVER_BIN/vike-trader" config check 2>&1)" && rc=0 || rc=$?
    [ -z "$check" ] || printf '%s\n' "$check"
    if [ "$rc" = 1 ]; then
      park_on_refused_check "$i" "$check"
      return 0
    elif [ "$rc" != 0 ]; then
      log "pre-flight could not judge before $verb (vike-trader config check exit $rc, not a refusal); retried in \
${S_RESTART[$i]} s, as a failed ExecStartPre= was"
      S_STATE[$i]=waiting
      S_DUE[$i]=$(($(date +%s) + S_RESTART[$i]))
      return 0
    fi
  fi
  mapfile -t args < <(server_args "$verb" "$SERVER_PROJECT")
  [ "$verb" != "$CHILD_TRADEHUB" ] || args+=("${TRADEHUB_ARGS[@]}")
  # The subshell puts itself into the daemon's cgroup, then BECOMES the daemon (`exec`): `kill -TERM "$pid"` must reach
  # the daemon itself, and nothing stays between this shell and it, so `$!` is the daemon's own pid. Placed before it
  # runs, never after: a daemon that claims its cgroup at its start (the backtesthub) must find itself there.
  (
    server_cgroup_enter "$i"
    exec "$SERVER_BIN/vike-backend" "$verb" "${args[@]}"
  ) &
  pid=$!
  log "started $verb (pid $pid)${args[*]:+ ${args[*]}}"
  S_PID[$i]="$pid"
  S_STATE[$i]=running
}

# Judge daemon `i`'s exit status `rc` by its rule row, as systemd judged the unit's.
settle_server_daemon() {
  local i="$1" rc="$2" verb="${S_VERB[$1]}" now
  now=$(date +%s)
  S_PID[$i]=0
  if [ "$rc" = "${S_FORCE[$i]}" ]; then
    log "$verb exited $rc: a PLANNED restart (RestartForceExitStatus=$rc), in ${S_RESTART[$i]} s, not a failure"
    S_STATE[$i]=waiting
    S_DUE[$i]=$((now + S_RESTART[$i]))
  elif [ "$rc" = 0 ]; then
    log "$verb exited 0: not restarted (Restart=on-failure restarts a failure only)"
    S_STATE[$i]=done
  elif [ "$rc" = "${S_PREVENT[$i]}" ]; then
    park_server_daemon "$i" "$verb exited $rc: PARKED, not restarted (RestartPreventExitStatus=$rc); the other \
daemons keep running. Mend the cause, then 'vikectl restart $verb'"
  else
    log "$verb exited $rc: restarted alone in ${S_RESTART[$i]} s (Restart=on-failure); the others are untouched"
    S_STATE[$i]=waiting
    S_DUE[$i]=$((now + S_RESTART[$i]))
  fi
}

# Stop daemon `i`: SIGTERM, then its own `stop` seconds, then SIGKILL — the unit's `TimeoutStopSec=`.
stop_server_daemon() {
  local i="$1" pid="${S_PID[$1]}" deadline
  [ "$pid" != 0 ] || return 0
  if kill -0 "$pid" 2> /dev/null; then
    log "stopping ${S_VERB[$i]} (pid $pid; it has ${S_STOP[$i]} s)"
    kill -TERM "$pid" 2> /dev/null
    deadline=$(($(date +%s) + S_STOP[$i]))
    while kill -0 "$pid" 2> /dev/null && [ "$(date +%s)" -lt "$deadline" ]; do nap "$SUPERVISE_NAP"; done
    if kill -0 "$pid" 2> /dev/null; then
      log "${S_VERB[$i]} outlived its ${S_STOP[$i]} s: SIGKILL, as TimeoutStopSec= did"
      kill -KILL "$pid" 2> /dev/null
    fi
  fi
  wait "$pid" 2> /dev/null
  S_PID[$i]=0
  S_STATE[$i]=stopped
}

# The starts an operator asked for (`vikectl restart <daemon>`, one line each): a running daemon is stopped first.
# The file is TAKEN by a rename, so a line `vikectl` appends meanwhile waits for the next pass instead of being lost
# (a refused pre-flight parks every daemon that runs one, and each is restarted by name).
serve_restart_request() {
  local file="$SERVER_STATE_DIR/$SERVER_RESTART_NAME" verb i found verbs=()
  [ -f "$file" ] && mv -f "$file" "$file.taking" 2> /dev/null || return 1
  mapfile -t verbs < "$file.taking"
  rm -f "$file.taking"
  for verb in "${verbs[@]}"; do
    [ -n "$verb" ] || continue
    found=0
    for i in "${!S_VERB[@]}"; do
      [ "${S_VERB[$i]}" = "$verb" ] || continue
      found=1
      log "restart of $verb asked for by an operator"
      stop_server_daemon "$i"
      start_server_daemon "$i"
    done
    [ "$found" = 1 ] || log "a restart was asked for '$verb', which is not a daemon of this container"
  done
  return 0
}

# Start launch `$2`'s set of the roster ([`choose_daemons`]) and stay with it. `$1` is the project. Returns 0 for
# a stop somebody asked for.
serve() {
  local project="$1" launch="$2" i rc now changed blockers
  SERVER_PROJECT="$project"
  SERVER_STATE_DIR="$VIKE_SETTINGS_DIR/state"
  SERVER_STATE="$SERVER_STATE_DIR/$SERVER_STATE_NAME"
  # FIRST, before any daemon exists: a trap installed after the first start leaves a window in which the
  # tradehub runs and `docker stop` cannot reach it (see the header). The handler only RAISES the flag: the
  # stop itself is ordered, so it runs in the loop below, never inside a trap.
  trap 'STOPPING=1' TERM INT
  choose_daemons "$launch"
  load_server_rules
  server_cgroups_init
  for i in "${!S_VERB[@]}"; do
    if [ "${S_VERB[$i]}" = "$CHILD_BUILDER" ]; then
      blockers="$(builder_blockers "$project/$STRATEGY_SOURCE_REL")"
      if [ -n "$blockers" ]; then
        log "NOT starting $CHILD_BUILDER: $blockers. It compiles and RUNS source an authenticated caller \
sends it, so it refuses to start unconfigured; the other daemons are unaffected."
        S_STATE[$i]=off
        continue
      fi
    fi
    start_server_daemon "$i"
  done
  write_server_state
  log "serving the roster (${S_VERB[*]}); a daemon that fails is restarted alone, a stop is SIGTERM to this process"

  while [ "$STOPPING" != 1 ]; do
    changed=0
    now=$(date +%s)
    for i in "${!S_VERB[@]}"; do
      if [ "${S_STATE[$i]}" = running ] && ! kill -0 "${S_PID[$i]}" 2> /dev/null; then
        # ⚠ `wait` on THIS pid, never `wait -n`. MEASURED on the CI box 2026-09-23 inside the real image: `wait -n`
        # returned at once for a STALE job entry (one of `append_atomicity_ok`'s probe subshells, finished long
        # before), inventing a death 70 s after a healthy start. Asking about the pids this loop started depends
        # on nothing bash's job table remembers about anything else.
        rc=0
        wait "${S_PID[$i]}" 2> /dev/null || rc=$?
        settle_server_daemon "$i" "$rc"
        changed=1
      elif [ "${S_STATE[$i]}" = waiting ] && [ "$now" -ge "${S_DUE[$i]}" ]; then
        start_server_daemon "$i"
        changed=1
      fi
    done
    serve_restart_request && changed=1
    [ "$changed" = 0 ] || write_server_state
    [ "$STOPPING" = 1 ] || nap "$SUPERVISE_NAP"
  done

  log "SIGTERM received — stopping the daemons in reverse start order"
  for ((i = ${#S_VERB[@]} - 1; i >= 0; i--)); do
    stop_server_daemon "$i"
  done
  write_server_state
  log "all daemons stopped"
  return 0
}

# `--server [--host]`: the server install's start. The units ran no project check and installed no toolset,
# and neither does this: its container mounts bin/ and vendor/ read-only, so a deploy is that install, and a
# container's first start gets the image's payload from `deploy/docker/vikectl`'s `cmd_up` before it (host mode:
# a deploy, or `scripts/fetch_release_tools.sh` by hand). It needs the state directory (the HALT sentinel's home and
# this loop's state file). `--host` runs the programs beside this script (`<project>/bin`) instead of the image's.
start_server() {
  local project settings
  umask 0077
  if [ "${1:-}" = --host ]; then
    SERVER_BIN="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
    [ -x "$SERVER_BIN/vike-backend" ] && [ -x "$SERVER_BIN/vike-trader" ] ||
      die "--host: no vike-backend and vike-trader beside this script in '$SERVER_BIN' (vikectl deploy installs them)"
  fi
  settings="${VIKE_SETTINGS_DIR:-}"
  project="$(resolve_project)" || exit 1
  [ -d "$settings/state" ] ||
    die "'$settings/state' is missing: the daemons' state directory (the HALT sentinel lives there). \
Create it in the folder you mount: mkdir -p <project>/settings/state (vikectl install does)"
  if [ "$(id -u 2> /dev/null || echo 0)" = "0" ]; then
    log "running as uid 0: under a ROOTLESS runtime that is the app user, as vikectl arranges; under a \
rootful one new files in '$project' would be root-owned, so vikectl passes the app user's uid there"
  fi
  start_daemons "$project" server
}

# What every launch runs before the first daemon, then [`serve`] over launch `$2`'s set. On the FIRST run of a
# fresh folder it creates the default settings database with `secrets init`, the one verb that creates a store,
# which writes no account and no key; then, at every start, it checks the split store and mints the hub keys
# the project lacks (decision 0280). A first run has NO file of the store: a keys.db without its settings.db is a
# split store that lost settings.db, which `secrets split` below refuses (and `secrets init` refuses too).
start_daemons() {
  local project="$1" launch="$2" settings="$VIKE_SETTINGS_DIR"
  if [ ! -f "$settings/rows/settings.db" ] && [ ! -f "$settings/db/vike.db" ] && [ ! -f "$settings/db/keys.db" ]; then
    log "first run: no settings database under '$settings'; creating the default one (secrets init)"
    "$SERVER_BIN/vike-trader" secrets init || die "could not create the default settings database"
    # The server ships tunnel-only, and the desktop's "Connect over ssh" forwards the datahub's port to the same
    # port on its own loopback (`crates/vike-client/src/attach.rs`'s `forward_ports`, the port
    # `crates/vike-config/src/config.rs`'s `DEFAULT_DATAHUB_PORT`). The tradehub tells a client to dial its datahub
    # there; with no address the desktop connects and sees no data.
    "$SERVER_BIN/vike-trader" config set config.datahub_advertise_addr 127.0.0.1:7878 > /dev/null ||
      die "could not write config.datahub_advertise_addr into the new settings database"
  fi
  # Every start, before the first daemon: split the settings store (vike.db COPIED into rows/settings.db and
  # db/keys.db, then never written again) or, once split, copy the secret tables into keys.db (rows 1.2, 1.3). A
  # refusal STOPS the start, which is what a deploy's health check sees: a difference is never repaired here.
  "$SERVER_BIN/vike-trader" secrets split ||
    die "'vike-trader secrets split' REFUSED: a copy the split made differs from what it copied, a file of the \
store would not open, or the split store's settings.db is missing. Nothing was started and nothing was repaired. \
Its error is above"
  # Every start, before the first daemon: mint this box's device keys and the daemons' keys this project
  # lacks, and the tradehub's loopback door when no row names one (decisions 0280 and 0288). A held key
  # is never replaced and no value is printed. A failure STOPS the start (decision 0288 item 8): every hub
  # authenticates, so a box whose devices were not registered serves nobody and every `vike-trader trade` on it
  # fails for want of a device key, while the daemons would look healthy. Exiting here is what a deploy's
  # health check sees.
  "$SERVER_BIN/vike-trader" backend mint-missing ||
    die "'vike-trader backend mint-missing' FAILED: this box's devices and hub keys may be missing, and every hub \
authenticates, so a hub whose access list is EMPTY admits NOBODY ('no device registered') and every 'vike-trader \
trade' here would fail for want of a device key. Nothing was started. Its error is above; fix it (a busy or \
unreadable settings database) and start again"
  # ⚠ No venue's step runs here (the owner, 2026-11-16): IBKR's cash-settled futures roots are created by IBKR's own
  # wiring at its first future admission (`crates/vike-gatewayhub/src/trade/adapters/ibkr_roots.rs`), never at a start.
  # No strategy file is copied at a start: the release's library (`<project>/vendor/vike-strategies`) is read in
  # place, and a mount trades only the user's own copy in `<project>/users/local/strategies` (decision 0281's
  # amendment of 2026-12-10).
  # ⚠ No wait for the IBKR gateways that run BESIDE this supervisor (`deploy/docker/vike-sidecars`; the owner,
  # 2026-11-16): every hub and every other venue start at once, and an IBKR start that finds its gateway not
  # logged in yet is PARKED by the gatewayhub and comes up on its own 2-second port check, with no restart
  # (`crates/vike-gatewayhub/src/trade/session/link.rs`, "Parked").
  serve "$project" "$launch"
}

main() {
  case "${1:-}" in
    --server)
      shift
      [ $# -eq 0 ] || [ "$*" = --host ] ||
        die "--server takes only --host: each daemon's arguments are its rule's (server_args)"
      start_server "$@"
      return $?
      ;;
    --selftest)
      exec bash "$(dirname "${BASH_SOURCE[0]}")/entrypoint_selftest.sh" "${BASH_SOURCE[0]}"
      ;;
  esac

  # ⚠ The container equivalent of the unit's `UMask=` directive, and one of only two hardening
  # directives with an equivalent in shell rather than in a `docker run` flag (no such flag exists,
  # so there is nowhere else to put it). New files become owner-only, which is the intended trade
  # for a tree holding venue keys: a future reader under a DIFFERENT account breaks on it loudly,
  # with a permission error rather than with silence.
  umask 0077

  local project settings
  settings="${VIKE_SETTINGS_DIR:-}"
  project="$(resolve_project)" || exit 1
  check_project "$project" "$settings"

  # ⚠ WARN, never refuse. The image cannot choose a uid: the project folder is a bind mount that
  # keeps HOST ownership, so the correct one is the host's and only the operator knows it — which is
  # also why `deploy/docker/Dockerfile` bakes no `USER` line, exactly like
  # `deploy/vike-tradehub.service`, which carries no `User=` either. Running as root writes
  # root-owned files into somebody's project folder and quietly drops the container's half of the
  # unit's `NoNewPrivileges=`/`User=` posture. Refusing would strand a legitimate root operator, so
  # this says it once and continues.
  if [ "$(id -u 2> /dev/null || echo 0)" = "0" ]; then
    log "WARNING: running as uid 0. New files in '$project' will be root-owned, and this drops the \
container's equivalent of the unit's User=/NoNewPrivileges= posture. Prefer: \
docker run --user \"\$(id -u):\$(id -g)\" ..."
  fi

  install_payload "$project"

  # `"$@"` is the image's CMD — empty by default since 0086 retired the daemon-profile FILE argument
  # `--config` used to name — and it belongs to the TRADING DAEMON alone ([`start_server_daemon`]); every
  # other daemon takes its rule's arguments (`server_args`). `deploy/docker/Dockerfile`'s CMD block says
  # so too, because an operator appending a flag to `docker run` needs to know which process receives it.
  #
  # ⚠ The image adds NO `--allow-public-bind` (decision 0280, the owner's ruling of 2026-11-12): the
  # consent to a wildcard or public node-server bind is the OPERATOR's, as on a host install. Baked here,
  # one `config.tradehub_addr = 0.0.0.0:7879` row on a `--network host` box would open order sending on
  # every host interface. A bridge-network `docker run -p 127.0.0.1:7879:7879` passes
  # `--allow-public-bind` itself, after the image name, and it arrives here in `"$@"`.
  TRADEHUB_ARGS=("$@")
  start_daemons "$project" image
}

main "$@"
