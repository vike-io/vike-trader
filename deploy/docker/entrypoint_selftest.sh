#!/usr/bin/env bash
# entrypoint_selftest.sh — exercise `deploy/docker/entrypoint.sh` on a scratch tree, with no Docker
# daemon and no image.
#
#     ./deploy/docker/entrypoint.sh --selftest        # the normal way in
#     ./deploy/docker/entrypoint_selftest.sh <path>   # what that execs
#
# ## Why this file exists
#
# **Nothing a PR runs can `docker build` this image, let alone run it** — and the reason is the
# runner ACCOUNT, not the box.
#
# ⚠ What stood here: *"**No runner in this repository has a container runtime.** MEASURED on the CI box
# 2026-08-24 … `which docker podman buildah nerdctl` finds none of them and `/var/run/docker.sock`
# does not exist, while the same probe for `bash sha256sum install` answers with all three."* True
# when measured, **false now.** MEASURED 2026-09-23 and re-measured 2026-09-25: `/usr/bin/docker`
# exists on the CI box and on the latency box, both daemons answer, the socket is there `root:docker`, and the CI box's
# image store holds every released image (`vike-tradehub` and `vike-thin`, 0.1.16 through 0.1.34,
# GHCR and Docker Hub names alike). Treat the versions as dated evidence; the durable fact is that a
# runtime is present and the shipped images were built there.
#
# What survives is the part this file actually needs: `the CI user` is in no `docker` group on either
# box, so a job reaches the daemon only through `sudo -n /usr/local/sbin/vike-image-build` — fixed
# verbs, granted on the CI box only, held by `.github/workflows/release-image.yml` and by nothing else.
# No PR job, and no `cargo test` anywhere, can build or run this image.
#
# ⚠ The superseded version was load-bearing in the wrong direction: "no box has a runtime" makes a
# hole in the image build's own smokes look theoretical. It was not — an unsmoked image reached both
# registries as `:latest` (fixed in #2142).
#
# That would leave the entrypoint in the worst category this repo knows: an uncompiled artifact
# nothing checks. But almost everything the entrypoint DOES is pure shell over a directory — the
# project check, the payload install through the deploy's own `vikectl install-tools`, the one
# supervision loop both launches run (decision 0260) — and none of that needs a container. So the
# logic is driven HERE, against the REAL script, through its real `main`; only `FROM`/`COPY`/`ENV`
# remain unexecutable, and `crates/vike-ops/tests/container_deploy/container_image_gate.rs` holds
# those as text.
#
# ⚠ It drives the shipped script rather than a copy of its logic. `VIKE_IMAGE_STAGE_DIR`,
# `VIKE_IMAGE_BIN_DIR` and `VIKE_IMAGE_VIKECTL` exist for exactly this and for nothing else — a
# selftest that reimplemented the start sequence would prove its own reimplementation correct and
# say nothing about the file that ships. (The loop's cases run a copy whose rule rows say 1 s and
# 2 s instead of the units' numbers, `fast_copy` below; one case runs the shipped rows.)
set -uo pipefail

ENTRYPOINT="${1:-}"
[ -n "$ENTRYPOINT" ] && [ -f "$ENTRYPOINT" ] || {
  echo "usage: entrypoint_selftest.sh <path-to-entrypoint.sh>" >&2
  exit 2
}
ENTRYPOINT="$(cd "$(dirname "$ENTRYPOINT")" && pwd)/$(basename "$ENTRYPOINT")"

FAILURES=0
CASES=0
SECTION=""

section() {
  SECTION="$1"
  printf '\n== %s\n' "$1"
}
ok() {
  CASES=$((CASES + 1))
  printf '   ok   %s\n' "$1"
}
bad() {
  CASES=$((CASES + 1))
  FAILURES=$((FAILURES + 1))
  printf '   FAIL %s\n      %s\n' "$1" "${2:-}" >&2
}
check() {
  if [ "$2" = "$3" ]; then ok "$1"; else bad "$1" "expected [$3], got [$2]"; fi
}

WORK="$(mktemp -d)" || exit 2
trap 'rm -rf "$WORK"' EXIT

# ── Fixtures ─────────────────────────────────────────────────────────────────────────────────────

# A project folder: `settings/`, the one writable directory, with `settings/state` (its absence is the
# start's one refusal: the HALT switch's home). No settings database: the first start creates it.
make_project() {
  local dir="$1"
  rm -rf "$dir"
  mkdir -p "$dir/settings/state"
}

# ⚠ **A SUCCESSFUL START DOES NOT EXIT.** The entrypoint supervises its daemons and stays with them, so
# a foreground call would hang the suite. Every start runs in the BACKGROUND and is driven to a
# DECISION: either it dies on its own (a refusal) or it announces that it is serving, at which point it
# is stopped the way `docker stop` stops it. The status returned is "what this start was worth":
# non-zero for a refusal, the supervisor's requested-stop status for a start.
#
# ⚠ `env` rather than a `VAR=… bash` prefix, because `env` EXECs: `$!` is then the entrypoint's own
# bash, so `kill -TERM "$ENTRY_PID"` reaches the supervisor rather than a wrapper that would swallow it.
ENTRY_ENV=()
ENTRY_PID=""

# The supervisor's poll cadence for every start this file drives (`VIKE_IMAGE_SUPERVISE_NAP`, read by the
# entrypoint's `SUPERVISE_NAP`). Empty means "pass nothing", i.e. the IMAGE'S own default. Every stop waits
# out one nap per daemon after it is gone, so the default everywhere cost most of this file's wall time; the
# cadence decides how SOON a decision is noticed, never which, and one stop case runs at the default.
SELFTEST_NAP=0.05

# Whether a start runs `check_project`'s append-atomicity probe: off (`VIKE_SKIP_APPEND_PROBE=1`, the knob
# the entrypoint documents) for every start but the one about `main` having run it — the probe is ~3,000
# process spawns, and it is driven directly in its own section.
SELFTEST_PROBE=0

# `AWAIT_STOP=1` (the default) drives a start to the point where it is serving and then STOPS it;
# `AWAIT_STOP=0` waits for the entrypoint to exit ON ITS OWN, which is what a refusal case needs.
AWAIT_STOP=1

# Wait for the backgrounded entrypoint to reach a decision, then stop it if `AWAIT_STOP` says to.
# Returns what it settled on; 99 means it did neither within 60 s (a FAILED case, never a hung suite:
# the budget is generous because CI boxes run loaded).
await_decision() {
  local waited=0
  while kill -0 "$ENTRY_PID" 2> /dev/null; do
    if [ "$AWAIT_STOP" = 1 ]; then
      grep -q 'serving the roster' "$WORK/out.log" 2> /dev/null && break
    fi
    waited=$((waited + 1))
    if [ "$waited" -gt 600 ]; then
      kill -KILL "$ENTRY_PID" 2> /dev/null
      wait "$ENTRY_PID" 2> /dev/null
      return 99
    fi
    sleep 0.1
  done
  if [ "$AWAIT_STOP" = 1 ] && kill -0 "$ENTRY_PID" 2> /dev/null; then
    # …but not before every daemon the supervisor SAYS it started is able to notice a SIGTERM: a stub
    # writes its `srv.ready` line after its `trap`, so counting those against the supervisor's own
    # "started" lines closes the race of a SIGTERM that lands before a stub's handler.
    local started ready spins=0
    started="$(grep -c '^vike-entrypoint: started ' "$WORK/out.log" 2> /dev/null)" || started=0
    while [ "$spins" -lt 200 ]; do
      ready="$(wc -l < "$WORK/srv.ready" 2> /dev/null)" || ready=0
      [ "$ready" -ge "$started" ] && break
      spins=$((spins + 1))
      sleep 0.05
    done
    kill -TERM "$ENTRY_PID" 2> /dev/null
  fi
  wait "$ENTRY_PID" 2> /dev/null
  return $?
}

# The deploy's own install, beside the entrypoint as it is in the image (`/opt/vike/vikectl`).
VIKECTL_SRC="$(dirname "$ENTRYPOINT")/vikectl"

# Start a SCRIPT (the real entrypoint, or a copy) against scratch directories, in the background:
# `$1` the script, `$2` the project, `$3` the image's payload directory, `$4` the image's bin, then
# the script's own arguments. `out.log` is truncated HERE, in the parent: the `>` below truncates it
# in the child after the fork, and a poll of the previous run's output could win that race.
launch() {
  local script="$1" project="$2" stage="$3" imagebin="$4"
  shift 4
  rm -f "$WORK"/srv.* "$WORK/paged"
  : > "$WORK/out.log"
  : > "$WORK/srv.ready"
  local nap_env=() probe_env=()
  [ -n "$SELFTEST_NAP" ] && nap_env=(VIKE_IMAGE_SUPERVISE_NAP="$SELFTEST_NAP")
  [ "$SELFTEST_PROBE" = 1 ] || probe_env=(VIKE_SKIP_APPEND_PROBE=1)
  env "${ENTRY_ENV[@]}" "${nap_env[@]}" "${probe_env[@]}" \
    VIKE_SETTINGS_DIR="$project/settings" \
    VIKE_IMAGE_STAGE_DIR="$stage" \
    VIKE_IMAGE_BIN_DIR="$imagebin" \
    VIKE_IMAGE_VIKECTL="$VIKECTL_SRC" \
    bash "$script" "$@" > "$WORK/out.log" 2>&1 &
  ENTRY_PID=$!
}

# …and drive it to its decision.
run_script() {
  launch "$@"
  await_decision
}

# Run the entrypoint's real `main` against scratch directories.
run_entrypoint() {
  run_script "$ENTRYPOINT" "$@"
}

# ⚠ The two RETIRED variables the strategy builder used to take its key from are unset for the WHOLE
# suite: nothing reads them any more (the builder admits the daemons' device keys), and a case below
# plants them on purpose to prove it — inheriting a value from whoever ran this script would turn that
# into an assertion about that person's shell.
unset VIKE_STRATEGY_BUILDER_KEY VIKE_STRATEGY_BUILDER_KEY_FILE
# The access list "holds" a daemon device the builder admits exactly while this marker exists — the stub
# `vike-trader access ls` answers from it. Absent for the whole suite until a case mints it.
store_holds_builder_device() { : > "$WORK/builder-device-row"; }
store_lacks_builder_device() { rm -f "$WORK/builder-device-row"; }
store_lacks_builder_device
# …and the cadence override, for the same reason: the one case that runs at the image's default
# must not inherit a value from whoever ran this script.
unset VIKE_IMAGE_SUPERVISE_NAP

# =================================================================================================
section "the supervisor's cadence is the image's one second unless this file asks"
# =================================================================================================
#
# Every start below but one runs at `SELFTEST_NAP`, so the override is what most of this file
# exercises — which makes its two edges worth pinning by execution: that NOT asking yields the
# image's one-second poll, and that a value `sleep` would mishandle cannot reach PID 1's wait.
# `sleep 0`, or a `sleep` refusing a garbled argument, returns at once, and the supervision loop
# would then spin a core for the container's whole life with nothing in the log to say so.
#
# Lifted out textually, the way the probe section below lifts `append_atomicity_ok` — never by
# sourcing the script, which ends in `main "$@"`.
sed -n '/^readonly SUPERVISE_NAP_ASKED=/,/^fi$/p' "$ENTRYPOINT" > "$WORK/nap.fn"
nap_for() {
  (
    if [ -n "$1" ]; then export VIKE_IMAGE_SUPERVISE_NAP="$1"; else unset VIKE_IMAGE_SUPERVISE_NAP; fi
    . "$WORK/nap.fn"
    printf '%s' "${SUPERVISE_NAP:-<unset>}"
  )
}
check "with no override the supervisor polls once a second, as the image always has" "$(nap_for '')" "1"
check "the override is honoured when it is a positive number" "$(nap_for 0.05)" "0.05"
for bad in 0 0.0 00 -1 abc 1e3 ' ' '1;2'; do
  check "an unusable cadence [$bad] falls back to one second, never to a busy loop" \
    "$(nap_for "$bad")" "1"
done

section "the append-atomicity probe"

# ⚠ WHAT THIS PROBE NOW MEASURES. `crates/vike-change-journal/src/lib.rs`'s `append_record` takes
# an exclusive flock around its open/write/sync, so a plain-`>>` probe would refuse a filesystem the
# daemon handles correctly AND would have stopped testing the real write pattern. The probe is
# therefore the flock-SERIALISED shape, and what it still catches is the one case no code change
# rescues: a filesystem whose locking is a no-op, so serialising does not serialise.
#
# ⚠ WHAT THIS FILE CAN AND CANNOT TEST. Reproducing the LOSS needs a filesystem that loses
# concurrent appends, and the only one to hand is a Docker Desktop host bind mount on Windows/macOS
# — which no CI box has, because no CI box is Windows or macOS. (⚠ This parenthetical read "there is
# no container runtime on any of them, measured", which is false: both self-hosted boxes run Docker
# — see this file's header. The claim that holds is about the HOST OS, and a Linux runner's runtime
# cannot produce the host-passthrough filesystem this needs.) So the loss
# measurements are BY HAND on real Docker Desktop 29.7.2 and are recorded in the commit and in
# docs/ops/tradehub-container.md: plain `>>` lost 64 of 100 lines there while the flock-serialised
# form kept 100 of 100, and the container's own overlayfs kept 100 of 100 either way. What IS
# testable here is everything else — the no-false-refusal case (the one that would bite every Linux
# operator if it broke), the unrunnable-probe verdict, and the broken-lock refusal, which is reached
# by shadowing `flock` with a failing shim rather than by needing an exotic filesystem.

# ⚠ NEVER `. "$ENTRYPOINT"` here. That file ends in `main "$@"`, and `main` reaches `die`, which
# calls `exit` — in a SOURCED script that exits THIS shell, so a `|| true` guard never runs. Doing
# it printed the section header and killed the suite with no further output. Lift the function out
# textually instead, which is also what an operator debugging it would do.
sed -n '/^append_atomicity_ok()/,/^}/p' "$ENTRYPOINT" > "$WORK/probe.fn"
. "$WORK/probe.fn"

# The probe is only a measurement where flock(1) exists. Asserted as its own case so that a missing
# tool reads as a missing tool rather than as a mysterious refusal three cases below.
if command -v flock > /dev/null 2>&1; then
  ok "flock(1) is available to the probe"
else
  bad "flock(1) is available to the probe" \
      "no flock on PATH — the probe can only return 2 (unmeasured) from here on"
fi

mkdir -p "$WORK/goodfs"
if append_atomicity_ok "$WORK/goodfs"; then
  ok "an ordinary filesystem is NOT refused"
else
  bad "an ordinary filesystem is NOT refused" \
      "got ${APPEND_PROBE_GOT:-?} of ${APPEND_PROBE_WANT:-?}, ${APPEND_PROBE_LOCKFAIL:-?} failed acquires (an unset triple means the probe returned 2, unmeasured) — a false refusal would strand every Linux operator"
fi

# …and it really did go through the lock, rather than passing because the serialisation was skipped.
check "the healthy probe took the lock every time" "${APPEND_PROBE_LOCKFAIL:-unset}" "0"

# It must leave nothing behind: the probe judges a directory the daemon is about to use.
leftovers="$(find "$WORK/goodfs" -name '.vike-append-probe*' 2> /dev/null | wc -l)"
check "the probe removes its own scratch" "$leftovers" "0"

# An unrunnable probe is NOT a verdict. 2 means "could not measure"; turning that into a refusal
# would be the same mistake as trusting a filesystem name.
# ⚠ The path must be one `mkdir -p` genuinely CANNOT create. A merely-absent path is not it — the
# first fixture here was `$WORK/definitely/not/a/directory`, and `mkdir -p` cheerfully built the
# whole chain, so the probe ran and returned 0. A regular FILE with a child path under it fails
# with ENOTDIR and cannot be talked out of it.
printf 'not a directory\n' > "$WORK/a-file"
append_atomicity_ok "$WORK/a-file/state"
check "an unrunnable probe returns 2, not a refusal" "$?" "2"

# ⚠ MUTATION GUARD. A probe that always passes would satisfy every case above, so this asserts the
# arithmetic can actually fail: with the expected count deliberately raised, the same healthy
# directory must be reported as short. Without this, deleting the comparison leaves the file green.
probe_with_want() {
  local dir="$1" want="$2" got
  mkdir -p "$dir/.m" && printf 'x\n' > "$dir/.m/log"
  got=$(wc -l < "$dir/.m/log"); rm -rf "$dir/.m"
  [ "$got" -eq "$want" ]
}
if probe_with_want "$WORK/goodfs" 999; then
  bad "the count comparison can fail" "a 1-line file compared equal to 999 — the check is inert"
else
  ok "the count comparison can fail"
fi

# ⚠ THE CASE THE PROBE NOW EXISTS FOR: a filesystem whose LOCKING does not work. It cannot be
# reached with a filesystem on any box here, so it is reached through the tool: a shell function
# named `flock` shadows the binary for the probe's subshells (and satisfies `command -v`, so the
# unmeasurable arm is not what fires), and every acquire fails. The directory underneath is the same
# healthy one that passed two cases above, which is what makes this about the LOCK and nothing else.
flock() { return 1; }
mkdir -p "$WORK/nolock"
append_atomicity_ok "$WORK/nolock"
broken_rc=$?
unset -f flock
check "a filesystem whose flock always fails is REFUSED" "$broken_rc" "1"
if [ "${APPEND_PROBE_LOCKFAIL:-0}" -gt 0 ]; then
  ok "…and the refusal counts the failed acquires"
else
  bad "…and the refusal counts the failed acquires" \
      "APPEND_PROBE_LOCKFAIL=${APPEND_PROBE_LOCKFAIL:-unset} — the probe is not noticing a dead lock"
fi

# The anti-vacuity twin of the two cases above: the shim is really gone, so a later reader cannot
# mistake a permanently-shadowed `flock` for a passing suite.
mkdir -p "$WORK/afterlock"
if append_atomicity_ok "$WORK/afterlock"; then
  ok "the healthy verdict returns once the shim is removed"
else
  bad "the healthy verdict returns once the shim is removed" \
      "got ${APPEND_PROBE_GOT:-?} of ${APPEND_PROBE_WANT:-?}, ${APPEND_PROBE_LOCKFAIL:-?} failed acquires"
fi

# A probe that cannot find flock(1) is UNMEASURED (2), never a refusal — the same rule as a probe
# that cannot create its scratch directory. Reached by emptying PATH, which is restored immediately.
probe_path="$PATH"
PATH=""
append_atomicity_ok "$WORK/goodfs"
noflock_rc=$?
PATH="$probe_path"
check "a missing flock(1) returns 2, not a refusal" "$noflock_rc" "2"

# =================================================================================================
section "the server install's --server (decision 0260): every daemon, each under its unit's rules"
# =================================================================================================
#
# The six daemons are PLAN-driven stubs: each start takes the next line of `plan.<name>` — `exit N`
# (die with N), `hang` (ignore SIGTERM) or nothing (run until SIGTERM, recording it in srv.termed). The
# logic is driven on a copy of the real script whose rule rows say 1 s and 2 s instead of 5 s and the
# units' stop windows, so a case takes seconds; the SHIPPED numbers are held against the units by
# crates/vike-ops/tests/container_deploy/deploy_layout_gate/server_container.rs, and one case below runs
# the real script to see its 5 s.
make_server_bin() {
  local dir="$1" cli_exit="$2" name
  rm -rf "$dir"
  mkdir -p "$dir"
  cat > "$dir/vike-trader" <<EOF
#!/usr/bin/env bash
echo "stub-vike-trader \$*" >> "$WORK/cli.log"
# While \`store-fails\` exists \`access ls\` FAILS the way an unreadable store does (exit 1, a reason on stderr, nothing
# on stdout), the number of times it holds, or every time for \`always\`.
if [ "\$1 \$2" = "access ls" ] && [ -f "$WORK/store-fails" ]; then
  left="\$(cat "$WORK/store-fails")"
  if [ "\$left" = always ] || [ "\$left" -gt 0 ]; then
    [ "\$left" = always ] || echo \$((left - 1)) > "$WORK/store-fails"
    echo "error: the settings database could not be opened: database is locked" >&2
    exit 1
  fi
fi
if [ "\$1 \$2" = "access ls" ] && [ -f "$WORK/builder-device-row" ]; then
  printf '%s\n' 'server/tradehub  reader  nk-0123456789abcdef  granted 2026-12-10 00:00  live'
fi
# The \`config.supervised_daemons\` row, as \`config show --changed-only\` prints a stored one (\`<key>  <value>  <origin>\`),
# while \`daemons-row\` holds a value; \`SOURCE UNREADABLE\` while \`rows-unreadable\` exists.
if [ "\$1 \$2" = "config show" ]; then
  [ ! -f "$WORK/rows-unreadable" ] || { echo 'db  SOURCE UNREADABLE: database is locked'; exit 0; }
  [ ! -f "$WORK/daemons-row" ] || printf 'config.supervised_daemons  "%s"  db\n' "\$(cat "$WORK/daemons-row")"
  exit 0
fi
if [ "\$1 \$2" = "secrets init" ]; then mkdir -p "\$VIKE_SETTINGS_DIR/db" && : > "\$VIKE_SETTINGS_DIR/db/vike.db"; fi
if [ "\$1 \$2" = "backend mint-missing" ] && [ -f "$WORK/mint-fails" ]; then echo 'error: database is locked' >&2; exit 1; fi
# The pre-flight: \`srv.check-exit\` (a case "fixing the row") overrides the exit; a refusal prints the report's shape.
if [ "\$1 \$2" = "config check" ]; then
  rc="\$(cat "$WORK/srv.check-exit" 2> /dev/null || echo $cli_exit)"
  if [ "\$rc" = 1 ]; then
    printf '%s\n' 'settings directory: /p/settings (named outright by VIKE_SETTINGS_DIR)' '' \
      'OK    removed environment  no removed variable is set' \
      'FAIL  settings rows        the row risk.max is refused by the loader' \
      '                           a continuation line of that detail' \
      'FAIL  daemon profile       the ACTIVE daemon profile tradehub is REFUSED' '' '2 error(s), 0 warning(s).'
    echo 'vike-trader config check: FAILED - 2 error(s), 0 warning(s)' >&2
  fi
  exit "\$rc"
fi
exit 0
EOF
  # The multicall: the supervisor spawns `vike-backend <verb>` (the host has no per-verb links), and the
  # pager is its `notify` verb.
  cat > "$dir/vike-backend" <<EOF
#!/usr/bin/env bash
name="\$1"
if [ "\$name" = notify ]; then
  shift
  printf '%s\n' "\$*" >> "$WORK/paged"
  exit 0
fi
plan="$WORK/plan.\$name"
step=""
if [ -s "\$plan" ]; then
  step="\$(head -n 1 "\$plan")"
  tail -n +2 "\$plan" > "\$plan.next" && mv -f "\$plan.next" "\$plan"
fi
# Which daemons already listened when this one started. Written whole BEFORE the start is counted: a check that
# waits on \`srv.started\` then reads this file read it empty under load (CI run 42593857914, "telegram started
# once the tradehub listened ... got []").
ls "$WORK"/srv.listening.* 2> /dev/null | sed 's#.*/srv.listening.##' | tr '\n' ' ' > "$WORK/srv.saw.\$name.part"
mv -f "$WORK/srv.saw.\$name.part" "$WORK/srv.saw.\$name"
printf '%s\n' "\$name" >> "$WORK/srv.started"
printf '%s\n' "\$*" >> "$WORK/srv.args"
case "\$step" in
  exit\ *) sleep 0.2; exit "\${step#exit }" ;;
  hang) trap '' TERM; printf '%s\n' "\$name" >> "$WORK/srv.ready"; while :; do sleep 1; done ;;
  # This very process (the pid the supervisor holds) listens on a TCP port after N seconds, then marks it.
  # \`listen go\`: only once the test writes \`srv.go.<name>\`, so a case decides WHEN, never a race of sleeps.
  listen\ go) exec python3 "$dir/listen.py" "$WORK/srv.go.\$name" "$WORK/srv.listening.\$name" ;;
  listen\ *) exec python3 "$dir/listen.py" "\${step#listen }" "$WORK/srv.listening.\$name" ;;
esac
trap 'printf "%s\n" "\$name" >> "$WORK/srv.termed"; exit 143' TERM
printf '%s\n' "\$name" >> "$WORK/srv.ready"
while :; do
  sleep 5 &
  wait \$!
done
EOF
  cat > "$dir/listen.py" << 'EOF'
import os, socket, sys, time
# A number of seconds, or a file to wait for (`listen go`).
try:
    time.sleep(float(sys.argv[1]))
except ValueError:
    while not os.path.exists(sys.argv[1]):
        time.sleep(0.05)
s = socket.socket()
s.bind(("127.0.0.1", 0))
# The marker BEFORE listen(): the entrypoint starts the next daemon once it sees LISTEN, and that stub reads the markers (CI run 43552280727).
open(sys.argv[2], "w").close()
s.listen(1)
while True:
    time.sleep(1)
EOF
  chmod 755 "$dir"/*
}
FAST_RULES='strategy-builder 1 2 - - no no - -\ngatewayhub 1 2 - 78 no yes 10G -\ndatahub 1 2 - 78 no yes 8G gatewayhub\nbacktesthub 1 2 - 78 no yes 24G -\ntradehub 1 2 75 78 yes yes 2G gatewayhub,datahub\ntelegram 1 2 - 78 no yes 256M tradehub'
# `$2` is the copy's SERVER_AFTER_WAIT: 0 keeps every case below in the roster's own start order (a held start
# times out at once), the start-order case holds for real.
fast_copy() {
  awk -v rules="$FAST_RULES" -v wait="$2" '
    /^readonly SERVER_RULES=/ { print; print rules; skip = 1; next }
    skip && /^'\''$/ { skip = 0; print; next }
    skip { next }
    /^readonly SERVER_AFTER_WAIT=/ { print "readonly SERVER_AFTER_WAIT=" wait; next }
    { print }
  ' "$ENTRYPOINT" > "$1"
}
fast_copy "$WORK/fast_entrypoint.sh" 0
# `$4`, when given, is `--host`: the host launch mode, which runs the programs beside the script.
srv_run() {
  rm -f "$WORK/cli.log"
  launch "$1" "$2" "$WORK/srv-stage" "$3" --server ${4:+"$4"}
}
srv_until() {
  local n=0
  until eval "$1"; do
    n=$((n + 1))
    [ "$n" -gt "${2:-300}" ] && return 1
    sleep 0.1
  done
  return 0
}
srv_stop() {
  local n=0
  kill -TERM "$ENTRY_PID" 2> /dev/null
  while kill -0 "$ENTRY_PID" 2> /dev/null; do
    n=$((n + 1))
    if [ "$n" -gt 600 ]; then
      kill -KILL "$ENTRY_PID" 2> /dev/null
      break
    fi
    sleep 0.1
  done
  wait "$ENTRY_PID" 2> /dev/null
}
started_count() {
  [ -f "$WORK/srv.started" ] || { echo 0; return; }
  grep -cx "$1" "$WORK/srv.started" || true
}
in_order() { tr '\n' ' ' 2> /dev/null < "$1"; }
srv_state() { grep -E "^$1 " "$WORK/srv-proj/settings/state/supervisor.state" 2> /dev/null | cut -d' ' -f2; }

if grep -q '^tradehub 1 2 75 78 yes yes 2G gatewayhub,datahub$' "$WORK/fast_entrypoint.sh" &&
  grep -q '^readonly SERVER_AFTER_WAIT=0$' "$WORK/fast_entrypoint.sh"; then
  ok "the fast copy carries the test rule rows"
else
  bad "the fast copy carries the test rule rows" "the awk splice of SERVER_RULES found nothing to replace"
fi

# ── 1. a crash restarts that daemon alone; 75 restarts; 78 parks and pages; 0 is not restarted ──
make_project "$WORK/srv-proj"
mkdir -p "$WORK/srv-proj/vendor/vike-strategy-source/sdk-1"
printf 'number = 1\n' > "$WORK/srv-proj/vendor/vike-strategy-source/sdk-1/SDK"
store_holds_builder_device
make_server_bin "$WORK/srv-bin" 0
printf 'exit 1\n' > "$WORK/plan.gatewayhub"
printf 'exit 78\n' > "$WORK/plan.datahub"
printf 'exit 75\nexit 78\n' > "$WORK/plan.tradehub"
printf 'exit 0\n' > "$WORK/plan.telegram"
srv_run "$WORK/fast_entrypoint.sh" "$WORK/srv-proj" "$WORK/srv-bin"
if srv_until '[ "$(started_count gatewayhub)" -ge 2 ] && grep -q "vike-tradehub.service" "$WORK/paged" 2> /dev/null' 200; then
  ok "the run reached a restarted gateway and a parked tradehub"
else
  bad "the run reached a restarted gateway and a parked tradehub" "$(tail -20 "$WORK/out.log")"
fi
sleep 2.5
check "the first run created the default settings database (secrets init)" \
  "$([ -f "$WORK/srv-proj/settings/db/vike.db" ] && grep -c 'stub-vike-trader secrets init' "$WORK/cli.log")" "1"
check "...and wrote the datahub's address for a desktop's tunnel into it" \
  "$(grep -c 'stub-vike-trader config set config.datahub_advertise_addr 127.0.0.1:7878' "$WORK/cli.log")" "1"
check "...and turned the journal on in its state directory, so a restart keeps the exits the node holds" \
  "$(grep -cF "stub-vike-trader config set config.journal_dir $WORK/srv-proj/settings/state/journal" "$WORK/cli.log")" "1"
# Decision 0280: every start mints the hub keys the project lacks, after the store exists and before
# any daemon's pre-flight (`config check`, the first thing a daemon's start runs).
check "...and minted the missing hub keys once" \
  "$(grep -c 'stub-vike-trader backend mint-missing' "$WORK/cli.log")" "1"
check "...after the store was created and before the first daemon's pre-flight" \
  "$(awk '/stub-vike-trader secrets init/ && !s {s=NR} /stub-vike-trader backend mint-missing/ && !m {m=NR}
          /stub-vike-trader config check/ && !c {c=NR}
          END {print (s && m > s && c > m) ? "ordered" : "init=" s " mint=" m " check=" c}' "$WORK/cli.log")" \
  "ordered"
# Row 1.2: every start splits the settings store (or checks a split one), after the store exists and before the
# keys are minted, so nothing writes the store before the split.
check "...and split or checked the settings store once, after the store and before the keys" \
  "$(awk '/stub-vike-trader secrets init/ && !s {s=NR} /stub-vike-trader secrets split/ && !p {p=NR}
          /stub-vike-trader backend mint-missing/ && !m {m=NR}
          END {print (s && p > s && m > p) ? "ordered" : "init=" s " split=" p " mint=" m}' "$WORK/cli.log")" \
  "ordered"
# No strategy file is copied at a start any more: the library is read in place (decision 0281's amendment of
# 2026-12-10), so no `init` runs.
check "...and copies no strategy file: no init runs at a start" \
  "$(grep -c 'stub-vike-trader init' "$WORK/cli.log")" "0"
# The owner, 2026-11-16: no venue's step runs in the shared start. IBKR's cash-settled roots table is created by IBKR's
# own wiring at its first future admission, so a start (this box configures no IBKR) runs no IBKR step at all.
check "...and runs no venue's step: no IBKR cash-settled roots seed" \
  "$(grep -c 'ibkr-cash-settled-roots' "$WORK/cli.log")" "0"
# The supervisor's own `started` lines, not the stubs' records: six processes write those concurrently.
check "the roster starts in DEPLOY_UNITS order" \
  "$(grep -o '^vike-entrypoint: started [a-z-]*' "$WORK/out.log" | head -n 6 | cut -d' ' -f3 | tr '\n' ' ')" \
  "strategy-builder gatewayhub datahub backtesthub tradehub telegram "
check "a gateway that exits 1 is restarted, once, after its RestartSec" "$(started_count gatewayhub)" "2"
check "...and alone: the datahub (parked on its 78, a setup refusal) started once" "$(started_count datahub)" "1"
check "...the datahub's state says parked" "$(srv_state datahub)" "parked"
check "...the backtesthub once" "$(started_count backtesthub)" "1"
check "...the strategy builder once" "$(started_count strategy-builder)" "1"
check "the tradehub's 75 restarts it and its 78 parks it: two starts, no third" "$(started_count tradehub)" "2"
check "...the park paged once, for its unit (the datahub's row pages nobody)" "$(cat "$WORK/paged" 2> /dev/null)" "vike-tradehub.service"
check "...and the state says parked" "$(srv_state tradehub)" "parked"
check "a telegram channel that exits 0 is not restarted" "$(started_count telegram)" "1"
check "...and the state says done" "$(srv_state telegram)" "done"
check "the rest keep running" "$(srv_state gatewayhub) $(srv_state backtesthub)" "running running"
if kill -0 "$ENTRY_PID" 2> /dev/null; then
  ok "...and the container did not exit over any of it"
else
  bad "...and the container did not exit over any of it" "$(tail -20 "$WORK/out.log")"
fi
check "the builder runs its unit's arguments, on the release's SDK snapshots (--sdk-root)" \
  "$(grep -c -x "strategy-builder --port 7881 --out-dir $WORK/srv-proj/user_data/strategy-builds --retain 2000 --sdk-root $WORK/srv-proj/vendor/vike-strategy-source" "$WORK/srv.args")" "1"
check "the datahub runs its unit's arguments, the row deciding its store" \
  "$(grep -c -x 'datahub --recorder-profile default' "$WORK/srv.args")" "1"
check "the backtesthub runs --addr, the row deciding the address" "$(grep -c -x 'backtesthub --addr' "$WORK/srv.args")" "1"
# Decision 0280: the server install binds the loopback door `backend mint-missing` writes, which needs no
# consent, so the tradehub gets no `--allow-public-bind` (a public row is refused at its start).
check "the tradehub runs with no arguments, so no public-bind consent, at both its starts" \
  "$(grep -c -x 'tradehub' "$WORK/srv.args")" "2"
srv_stop
check "a docker stop is a clean exit" "$?" "0"
check "...stopping the running daemons in reverse start order" "$(in_order "$WORK/srv.termed")" \
  "backtesthub gatewayhub strategy-builder "

# ── 2. the stop order with every daemon up, and SIGKILL after a daemon's stop window ──
make_server_bin "$WORK/srv-bin" 0
printf 'hang\n' > "$WORK/plan.gatewayhub"
srv_run "$WORK/fast_entrypoint.sh" "$WORK/srv-proj" "$WORK/srv-bin"
if srv_until '[ "$(wc -l < "$WORK/srv.ready" 2> /dev/null || echo 0)" -ge 6 ]' 200; then
  ok "all six daemons up"
else
  bad "all six daemons up" "$(tail -20 "$WORK/out.log")"
fi
srv_stop
check "...stopped one at a time, tradehub before datahub and gateway" "$(in_order "$WORK/srv.termed")" \
  "telegram tradehub backtesthub datahub strategy-builder "
if grep -q 'gatewayhub outlived its 2 s: SIGKILL' "$WORK/out.log"; then
  ok "...and a gateway that ignored SIGTERM was SIGKILLed after its stop window"
else
  bad "...and a gateway that ignored SIGTERM was SIGKILLed after its stop window" "$(tail -20 "$WORK/out.log")"
fi
th="$(grep -n 'stopping tradehub' "$WORK/out.log" | head -n 1 | cut -d: -f1)"
gw="$(grep -n 'stopping gatewayhub' "$WORK/out.log" | head -n 1 | cut -d: -f1)"
if [ -n "$th" ] && [ -n "$gw" ] && [ "$th" -lt "$gw" ]; then
  ok "...the tradehub's stop began before the gateway's"
else
  bad "...the tradehub's stop began before the gateway's" "tradehub line $th, gateway line $gw"
fi

# ── 3. a pre-flight that REFUSES (exit 1) parks after ONE attempt and pages once, in both launch modes ──
# (owner 2026-11-15: a refused pre-flight is the daemon's own 78.) The container's `--server` and the host's
# `--server --host` run the same `serve`; each is driven here. A fixed row plus a start runs the daemon.
make_server_bin "$WORK/srv-bin" 1
mkdir -p "$WORK/hostbin-pre"
cp "$WORK/fast_entrypoint.sh" "$WORK/hostbin-pre/vike-entrypoint.sh"
cp "$WORK/srv-bin/vike-backend" "$WORK/srv-bin/vike-trader" "$WORK/hostbin-pre/"
note="$WORK/srv-proj/settings/state/tradehub-refused-start"
for mode in container host; do
  rm -f "$note" "$WORK/srv-proj/settings/state/supervisor.state"
  if [ "$mode" = host ]; then
    srv_run "$WORK/hostbin-pre/vike-entrypoint.sh" "$WORK/srv-proj" "$WORK/srv-bin" --host
  else
    srv_run "$WORK/fast_entrypoint.sh" "$WORK/srv-proj" "$WORK/srv-bin"
  fi
  if srv_until '[ "$(srv_state tradehub)" = parked ] && [ -s "$WORK/paged" ]' 200; then
    ok "$mode: a refused pre-flight parks the tradehub"
  else
    bad "$mode: a refused pre-flight parks the tradehub" "$(tail -20 "$WORK/out.log")"
  fi
  # Each RestartSec here is 1 s: a retry would have come twice over.
  sleep 2.5
  check "$mode: ...after ONE attempt for each daemon that carries a pre-flight, and no retry" \
    "$(grep -c 'stub-vike-trader config check' "$WORK/cli.log") $(grep -c 'retried in' "$WORK/out.log")" "5 0"
  check "$mode: ...each of them PARKED" \
    "$(for d in gatewayhub datahub backtesthub tradehub telegram; do printf '%s ' "$(srv_state "$d")"; done)" \
    "parked parked parked parked parked "
  check "$mode: ...none of them started, the builder (no pre-flight) did" \
    "$(started_count gatewayhub)$(started_count datahub)$(started_count backtesthub)$(started_count tradehub)$(started_count telegram) $(started_count strategy-builder)" \
    "00000 1"
  check "$mode: ...ONE page, the tradehub's (the only row that pages)" "$(cat "$WORK/paged" 2> /dev/null)" "vike-tradehub.service"
  check "$mode: ...the log names the check's reason" \
    "$(grep -c "^vike-entrypoint: tradehub: pre-flight REFUSED (vike-trader config check exit 1): settings rows: the row risk.max is refused by the loader. PARKED, not retried" "$WORK/out.log")" "1"
  check "$mode: ...and still carries the check's own report" "$(grep -c '^FAIL  settings rows' "$WORK/out.log")" "5"
  check "$mode: ...the tradehub's refusal note (vike-trader trade health, the page) holds every FAIL row" \
    "$(tail -n +2 "$note" 2> /dev/null)" \
    "its pre-flight, vike-trader config check, refused the start:
settings rows: the row risk.max is refused by the loader
daemon profile: the ACTIVE daemon profile tradehub is REFUSED"
  check "$mode: ...stamped with when" "$(head -n 1 "$note" 2> /dev/null | grep -cE '^refused at [0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:]{8}Z$')" "1"
  # The operator mends the row, then restarts two daemons back to back (as `vikectl restart` appends them).
  printf '0\n' > "$WORK/srv.check-exit"
  printf 'gatewayhub\n' >> "$WORK/srv-proj/settings/state/supervisor.restart"
  printf 'tradehub\n' >> "$WORK/srv-proj/settings/state/supervisor.restart"
  if srv_until '[ "$(started_count tradehub)" -ge 1 ] && [ "$(started_count gatewayhub)" -ge 1 ] &&
    [ "$(srv_state tradehub) $(srv_state gatewayhub)" = "running running" ]' 100; then
    ok "$mode: a fixed row plus a start runs the daemon, both restarts asked back to back"
  else
    bad "$mode: a fixed row plus a start runs the daemon" "$(tail -20 "$WORK/out.log")"
  fi
  check "$mode: ...and no second page" "$(wc -l < "$WORK/paged")" "1"
  check "$mode: ...the others stay parked until asked" "$(srv_state datahub) $(srv_state telegram)" "parked parked"
  srv_stop
done

# A pre-flight that could not judge (any other exit; 3: the settings store held by another process) is no refusal:
# retried after RestartSec, as a failed ExecStartPre= was, and it pages nobody.
make_server_bin "$WORK/srv-bin" 3
srv_run "$WORK/fast_entrypoint.sh" "$WORK/srv-proj" "$WORK/srv-bin"
if srv_until '[ "$(grep -c "pre-flight could not judge before gatewayhub (vike-trader config check exit 3" "$WORK/out.log")" -ge 2 ]' 200; then
  ok "a pre-flight that could not judge is retried after RestartSec"
else
  bad "a pre-flight that could not judge is retried after RestartSec" "$(tail -20 "$WORK/out.log")"
fi
check "...not parked, and no page" "$(srv_state gatewayhub) $([ -e "$WORK/paged" ] && echo paged)" "waiting "
check "...the daemons that carry one never started" \
  "$(started_count gatewayhub)$(started_count datahub)$(started_count tradehub)" "000"
check "...and the builder, whose unit carries none, did" "$(started_count strategy-builder)" "1"
srv_stop

# ── 4. an operator's restart of a parked daemon ──
make_server_bin "$WORK/srv-bin" 0
printf 'exit 78\n' > "$WORK/plan.tradehub"
srv_run "$WORK/fast_entrypoint.sh" "$WORK/srv-proj" "$WORK/srv-bin"
srv_until '[ "$(srv_state tradehub)" = parked ]' 200
printf 'tradehub\n' > "$WORK/srv-proj/settings/state/supervisor.restart"
if srv_until '[ "$(started_count tradehub)" -ge 2 ]' 100; then
  ok "vikectl restart starts a parked tradehub again"
else
  bad "vikectl restart starts a parked tradehub again" "$(tail -20 "$WORK/out.log")"
fi
check "...and consumes the request" "$([ -e "$WORK/srv-proj/settings/state/supervisor.restart" ] && echo left)" ""
srv_stop

# ── 4b. host mode: the programs beside the script, no image directory, the same rules ──
make_server_bin "$WORK/host-stubs" 0
mkdir -p "$WORK/hostbin"
cp "$WORK/fast_entrypoint.sh" "$WORK/hostbin/vike-entrypoint.sh"
cp "$WORK/host-stubs/vike-backend" "$WORK/host-stubs/vike-trader" "$WORK/hostbin/"
rm -f "$WORK"/srv.* "$WORK/paged" "$WORK/cli.log"
: > "$WORK/out.log"
: > "$WORK/srv.ready"
env VIKE_IMAGE_SUPERVISE_NAP=0.05 VIKE_SETTINGS_DIR="$WORK/srv-proj/settings" \
  bash "$WORK/hostbin/vike-entrypoint.sh" --server --host > "$WORK/out.log" 2>&1 &
ENTRY_PID=$!
if srv_until '[ "$(wc -l < "$WORK/srv.ready" 2> /dev/null || echo 0)" -ge 6 ]' 200; then
  ok "--server --host runs the roster from the script's own directory"
else
  bad "--server --host runs the roster from the script's own directory" "$(tail -20 "$WORK/out.log")"
fi
if grep -q 'per-daemon memory caps: off' "$WORK/out.log"; then
  ok "...and says so when its cgroup is not delegated (no per-daemon caps here)"
else
  bad "...and says so when its cgroup is not delegated" "$(tail -20 "$WORK/out.log")"
fi
srv_stop
check "...and stops on SIGTERM like the container" "$?" "0"
mkdir -p "$WORK/hostbin-empty"
cp "$WORK/fast_entrypoint.sh" "$WORK/hostbin-empty/vike-entrypoint.sh"
AWAIT_STOP=0
env VIKE_SETTINGS_DIR="$WORK/srv-proj/settings" bash "$WORK/hostbin-empty/vike-entrypoint.sh" --server --host > "$WORK/out.log" 2>&1
check "--host with no vike-backend beside it refuses" "$?" "1"
AWAIT_STOP=1

# ── 4c. the start order is the units' After= chain, by readiness: a daemon starts once those it is After= listen ──
# (the CI box's first host-mode start, 2026-11-08: the tradehub started before the datahub listened, refused on "price
# feeds unavailable" and came back 5 s later.) Each stub that listens is that very process, as the daemon is.
if command -v python3 > /dev/null 2>&1; then
  # The hold here cannot run out on a loaded box (CI run 44017596505: a 3 s hold lost to a datahub that listened
  # "1 s" after its start): the datahub listens only when this case says so, once the tradehub is seen held.
  fast_copy "$WORK/order_entrypoint.sh" 600
  make_server_bin "$WORK/srv-bin" 0
  printf 'listen 0\n' > "$WORK/plan.gatewayhub"
  printf 'listen go\n' > "$WORK/plan.datahub"
  printf 'listen 0\n' > "$WORK/plan.tradehub"
  srv_run "$WORK/order_entrypoint.sh" "$WORK/srv-proj" "$WORK/srv-bin"
  if srv_until '[ "$(started_count datahub)" -ge 1 ] && grep -q "^vike-entrypoint: holding tradehub until" "$WORK/out.log"' 600; then
    ok "the tradehub was held while the datahub did not listen"
  else
    bad "the tradehub was held while the datahub did not listen" "$(tail -20 "$WORK/out.log")"
  fi
  check "...and had not started" "$(started_count tradehub)" "0"
  : > "$WORK/srv.go.datahub"
  if srv_until '[ "$(started_count telegram)" -ge 1 ]' 600; then
    ok "the chain came up"
  else
    bad "the chain came up" "$(tail -20 "$WORK/out.log")"
  fi
  check "the datahub started once the gateway listened" "$(cat "$WORK/srv.saw.datahub" 2> /dev/null)" "gatewayhub "
  check "the tradehub started once the gateway AND the datahub listened (the datahub after the gateway)" \
    "$(cat "$WORK/srv.saw.tradehub" 2> /dev/null)" "datahub gatewayhub "
  check "telegram started once the tradehub listened" "$(cat "$WORK/srv.saw.telegram" 2> /dev/null)" \
    "datahub gatewayhub tradehub "
  check "...the hold was said, and the tradehub started once" \
    "$(grep -c '^vike-entrypoint: holding tradehub until' "$WORK/out.log") $(started_count tradehub)" "1 1"
  srv_stop
  # The bound: a datahub that never listens holds the tradehub its 3 s, then the tradehub starts anyway.
  fast_copy "$WORK/bound_entrypoint.sh" 3
  make_server_bin "$WORK/srv-bin" 0
  printf 'listen 0\n' > "$WORK/plan.gatewayhub"
  srv_run "$WORK/bound_entrypoint.sh" "$WORK/srv-proj" "$WORK/srv-bin"
  if srv_until '[ "$(started_count tradehub)" -ge 1 ]' 600; then
    ok "a dependency that never listens holds the start only for the bound"
  else
    bad "a dependency that never listens holds the start only for the bound" "$(tail -20 "$WORK/out.log")"
  fi
  check "...and says so" \
    "$(grep -c '^vike-entrypoint: tradehub: datahub did not listen within 3 s; starting it anyway' "$WORK/out.log")" "1"
  check "...the tradehub started without the datahub listening" "$(cat "$WORK/srv.saw.tradehub" 2> /dev/null)" "gatewayhub "
  srv_stop
else
  bad "the start-order cases run" "they need python3 to stand in a listener, and this box has none"
fi

# ── 5. the SHIPPED rules: a failed daemon waits its unit's 5 s ──
make_server_bin "$WORK/srv-bin" 0
# The gateway listens at once, so the shipped 60 s hold does not delay the datahub's start here.
printf 'listen 0\n' > "$WORK/plan.gatewayhub"
printf 'exit 1\n' > "$WORK/plan.datahub"
srv_run "$ENTRYPOINT" "$WORK/srv-proj" "$WORK/srv-bin"
srv_until '[ "$(started_count datahub)" -ge 1 ]' 100
sleep 3
check "the shipped script does not restart a failed daemon within 3 s" "$(started_count datahub)" "1"
if srv_until '[ "$(started_count datahub)" -ge 2 ]' 120; then
  ok "...and restarts it once its 5 s are up"
else
  bad "...and restarts it once its 5 s are up" "$(tail -20 "$WORK/out.log")"
fi
srv_stop
store_lacks_builder_device

# ── 6. the refusals ──
AWAIT_STOP=0
run_entrypoint "$WORK/srv-proj" "$WORK/srv-stage" "$WORK/srv-bin" --server extra
check "--server refuses arguments" "$?" "1"
# Decision 0288 item 8: a failed `backend mint-missing` STOPS the start, before any daemon, so a deploy's health
# check sees it (every hub authenticates: unregistered devices would leave healthy-looking daemons serving nobody).
: > "$WORK/mint-fails"
rm -f "$WORK/srv.started"
run_entrypoint "$WORK/srv-proj" "$WORK/srv-stage" "$WORK/srv-bin" --server
check "--server stops when backend mint-missing fails" "$?" "1"
rm -f "$WORK/mint-fails"
check "...having started no daemon" "$(started_count gatewayhub)$(started_count tradehub)" "00"
if grep -q "FATAL: 'vike-trader backend mint-missing' FAILED: .*admits NOBODY" "$WORK/out.log"; then
  ok "...and its refusal names the mint and the empty-list refusal"
else
  bad "...and its refusal names the mint and the empty-list refusal" "$(tail -5 "$WORK/out.log")"
fi
rm -rf "$WORK/srv-proj/settings/state"
run_entrypoint "$WORK/srv-proj" "$WORK/srv-stage" "$WORK/srv-bin" --server
check "--server refuses a folder with no settings/state" "$?" "1"
AWAIT_STOP=1

# =================================================================================================
section "the image's plain start: the server install's loop over the same set, its payload through the deploy's install"
# =================================================================================================
#
# Decision 0260 as amended 2026-12-11 and 2026-12-28: the plain start (no argument) runs the SAME `serve` loop as
# `--server`, over the SAME set, the whole roster (the gatewayhub and the telegram channel included: the owner,
# 2026-12-28, "all have to be started") unless the `config.supervised_daemons` row names the set, and lays the
# image's payload into the project with `deploy/docker/vikectl`'s `install-tools`
# (decision 0026 as amended): the real vikectl, beside the entrypoint, is what runs here. Driven on the
# same fast copy and the same plan-driven stubs as the section above.

img_state() { grep -E "^$1 " "$2/settings/state/supervisor.state" 2> /dev/null | cut -d' ' -f2; }
img_started() { grep -o '^vike-entrypoint: started [a-z-]*' "$WORK/out.log" | cut -d' ' -f3 | tr '\n' ' '; }
# Stop what a case deliberately orphaned, by the pids the supervisor's state file recorded.
reap_state() {
  local p
  for p in $(awk '$3 > 0 { print $3 }' "$1/settings/state/supervisor.state" 2> /dev/null); do
    kill -TERM "$p" 2> /dev/null
  done
  return 0
}
IMG="$WORK/img_entrypoint.sh"
fast_copy "$IMG" 0
make_server_bin "$WORK/img-bin" 0
store_lacks_builder_device
[ -f "$VIKECTL_SRC" ] && ok "vikectl is beside the entrypoint, as in the image" ||
  bad "vikectl is beside the entrypoint, as in the image" "no $VIKECTL_SRC: the payload cases below cannot run"
# The payload: one release asset and its SHA256SUMS line, as `scripts/release_container_image.sh` stages it.
mkdir -p "$WORK/img-stage"
printf 'jar-1\n' > "$WORK/img-stage/jforex-bridge.jar"
(cd "$WORK/img-stage" && sha256sum jforex-bridge.jar > SHA256SUMS)

# ── a. settings/state is the one refusal, and it comes before ANY write ──
# Without it `crates/vike-boot/src/halt.rs`'s `halt_path_arming_error` finds no parent and the HALT switch is
# dead; systemd refuses the same case (a missing `ReadWritePaths=`). And `vike-trader` printing a clean bill, or a
# store or a payload laid down, before the refusal would read as a box that is fine.
make_project "$WORK/img-p0"
rmdir "$WORK/img-p0/settings/state"
: > "$WORK/cli.log"
AWAIT_STOP=0
run_script "$IMG" "$WORK/img-p0" "$WORK/img-stage" "$WORK/img-bin"
state_rc=$?
AWAIT_STOP=1
if [ "$state_rc" -ne 0 ]; then ok "a missing settings/state REFUSES to start"; else
  bad "a missing settings/state REFUSES to start" "exit 0 — the HALT switch would be unarmable"
fi
if grep -q "HALT" "$WORK/out.log"; then ok "...naming what is lost"; else bad "...naming what is lost" "$(cat "$WORK/out.log")"; fi
check "...and REFUSES rather than creating it" "$([ -d "$WORK/img-p0/settings/state" ] && echo created)" ""
check "...before any vike-trader ran or any payload was laid down" \
  "$([ -s "$WORK/cli.log" ] && echo cli)$([ -e "$WORK/img-p0/bin" ] && echo bin)" ""
# The mutation: without the arm the same folder starts, so the case above tests the arm and nothing else.
sed 's|^  if \[ ! -d "$settings/state" \]; then|  if false; then|' "$IMG" > "$WORK/smutant.sh"
run_script "$WORK/smutant.sh" "$WORK/img-p0" "$WORK/img-nostage" "$WORK/img-bin"
check "...and removing the settings/state arm makes that folder start (the check is load-bearing)" "$?" "0"

# ── b. the first start: the store, the payload, the default set, the CMD to the tradehub alone ──
# With the append probe ON: the one start about `main` having run it, and about a stale job entry of the
# probe's never reading as a daemon's death (`serve` waits on its own pids, never `wait -n`).
make_project "$WORK/img-p1"
: > "$WORK/cli.log"
SELFTEST_PROBE=1
run_script "$IMG" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin" --allow-public-bind
first_rc=$?
SELFTEST_PROBE=0
check "a plain start serves and stops cleanly on SIGTERM" "$first_rc" "0"
check "...its first start created the default settings database (secrets init)" \
  "$([ -f "$WORK/img-p1/settings/db/vike.db" ] && grep -c 'stub-vike-trader secrets init' "$WORK/cli.log")" "1"
check "...then split the store and minted the hub keys, before the first daemon's pre-flight" \
  "$(awk '/stub-vike-trader secrets init/ && !s {s=NR} /stub-vike-trader secrets split/ && !p {p=NR}
          /stub-vike-trader backend mint-missing/ && !m {m=NR} /stub-vike-trader config check/ && !c {c=NR}
          END {print (s && p > s && m > p && c > m) ? "ordered" : "init=" s " split=" p " mint=" m " check=" c}' "$WORK/cli.log")" \
  "ordered"
check "the payload is laid into the project by vikectl install-tools" \
  "$(cat "$WORK/img-p1/bin/jforex/jforex-bridge.jar" 2> /dev/null)" "jar-1"
check "...which says what it installed" "$(grep -c 'jforex-bridge.jar: installed (bin/jforex/jforex-bridge.jar)' "$WORK/out.log")" "1"
check "the default set is the whole roster, in roster order (the builder skipped: no device, no SDK)" \
  "$(img_started)" "gatewayhub datahub backtesthub tradehub telegram "
check "the container's CMD reaches the tradehub alone, with nothing of the image's (decision 0280)" \
  "$(grep -c -x 'tradehub --allow-public-bind' "$WORK/srv.args") $(grep -c -- '--allow-public-bind' "$WORK/srv.args")" "1 1"
check "...the backtesthub runs its unit's --addr" "$(grep -c -x 'backtesthub --addr' "$WORK/srv.args")" "1"
check "every daemon got SIGTERM, in reverse start order" "$(in_order "$WORK/srv.termed")" \
  "telegram tradehub backtesthub datahub gatewayhub "
check "...and a healthy run reports no exit at all (no phantom death from the probe's stale job entries)" \
  "$(grep -c ' exited ' "$WORK/out.log")" "0"
if grep -q "NOT starting strategy-builder: the access list holds no live server/tradehub or server/backtesthub device" "$WORK/out.log" &&
  grep -qF "no strategy SDK snapshot (sdk-N/ holding its marker sdk-N/SDK) under $WORK/img-p1/vendor/vike-strategy-source" "$WORK/out.log"; then
  ok "the unconfigured builder is skipped, loudly, naming both preconditions"
else
  bad "the unconfigured builder is skipped, loudly, naming both preconditions" "$(cat "$WORK/out.log")"
fi

# ── c. a second start, at the IMAGE'S OWN cadence: an installed row is left as it is, no second store ──
: > "$WORK/cli.log"
SELFTEST_NAP=""
run_script "$IMG" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
second_rc=$?
SELFTEST_NAP=0.05
check "a second start at the image's one-second cadence stops cleanly" "$second_rc" "0"
check "...leaving the installed payload row as it is" "$(grep -c 'jforex-bridge.jar: unchanged' "$WORK/out.log")" "1"
check "...and creating no second store" "$(grep -c 'stub-vike-trader secrets init' "$WORK/cli.log")" "0"
check "...nor writing the datahub's address again" \
  "$(grep -c 'stub-vike-trader config set config.datahub_advertise_addr' "$WORK/cli.log")" "0"
check "...nor the journal's row" "$(grep -c 'stub-vike-trader config set config.journal_dir' "$WORK/cli.log")" "0"
check "...its daemons stopped" "$(in_order "$WORK/srv.termed")" "telegram tradehub backtesthub datahub gatewayhub "

# ── d. a payload whose bytes disagree with its line STOPS the start; no payload at all is said ──
cp -r "$WORK/img-stage" "$WORK/img-stage-bad"
printf 'jar-tampered\n' > "$WORK/img-stage-bad/jforex-bridge.jar"
make_project "$WORK/img-p2"
AWAIT_STOP=0
run_script "$IMG" "$WORK/img-p2" "$WORK/img-stage-bad" "$WORK/img-bin"
bad_rc=$?
AWAIT_STOP=1
check "a tampered payload STOPS the start" "$bad_rc" "1"
check "...naming the payload, installing nothing and starting no daemon" \
  "$(grep -c "FATAL: the image's release payload did not install" "$WORK/out.log") $([ -e "$WORK/img-p2/bin/jforex" ] && echo installed)$(started_count datahub)" "1 0"
run_script "$IMG" "$WORK/img-p2" "$WORK/img-nostage" "$WORK/img-bin"
check "an image with no payload starts, saying so" \
  "$? $(grep -c 'this image carries no release payload' "$WORK/out.log")" "0 1"

# ── e. the config.supervised_daemons row REPLACES the whole set ──
printf 'gatewayhub, tradehub' > "$WORK/daemons-row"
run_script "$IMG" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
check "a row naming gatewayhub and tradehub starts exactly those, in roster order" "$?:$(img_started)" "0:gatewayhub tradehub "
check "...and says the row chose them" "$(grep -c '(the config.supervised_daemons row)$' "$WORK/out.log")" "1"
printf 'tradehub,trader' > "$WORK/daemons-row"
AWAIT_STOP=0
run_script "$IMG" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
check "a row naming no daemon of the roster STOPS the start, before any daemon" \
  "$?:$(grep -c "names 'trader', which is no daemon of this supervisor" "$WORK/out.log"):$(started_count tradehub)" "1:1:0"
rm -f "$WORK/daemons-row"
: > "$WORK/rows-unreadable"
run_script "$IMG" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
check "a store that stays unreadable STOPS the start, never read as 'no row'" \
  "$?:$(grep -c 'cannot read the config.supervised_daemons row' "$WORK/out.log"):$(started_count tradehub)" "1:1:0"
rm -f "$WORK/rows-unreadable"
AWAIT_STOP=1
# The mutation: a default set that leaves the gateway out again (the omission retired 2026-12-28) starts the rest
# and no gateway, so case b's whole-roster set is what catches an omission.
sed 's|^  SERVER_CHOSEN="$roster"$|  SERVER_CHOSEN="${roster/ gatewayhub / }"|' "$IMG" > "$WORK/omutant.sh"
if grep -qF 'SERVER_CHOSEN="${roster/ gatewayhub / }"' "$WORK/omutant.sh"; then
  ok "the omission mutation applied (the default set is still spelled the way this sed matches)"
else
  bad "the omission mutation applied" "the default set's line is no longer spelled the way this sed matches — re-anchor it"
fi
run_script "$WORK/omutant.sh" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
check "...and a default set that omits the gateway starts every daemon but it (case b's whole-roster check is load-bearing)" \
  "$?:$(img_started)" "0:datahub backtesthub tradehub telegram "

# ── f. a crashed daemon is restarted ALONE and the container stays up ──
# (Until 2026-12-11 any child's death took the container down, and the survivors with it.)
printf 'exit 1\n' > "$WORK/plan.backtesthub"
launch "$IMG" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
if srv_until '[ "$(started_count backtesthub)" -ge 2 ]' 200; then
  ok "a backtesthub that exits 1 is restarted after its RestartSec"
else
  bad "a backtesthub that exits 1 is restarted after its RestartSec" "$(tail -20 "$WORK/out.log")"
fi
check "...alone: the datahub and the tradehub started once" "$(started_count datahub)$(started_count tradehub)" "11"
if kill -0 "$ENTRY_PID" 2> /dev/null; then ok "...and the container did not exit"; else
  bad "...and the container did not exit" "$(tail -20 "$WORK/out.log")"
fi
srv_stop
check "...and still stops cleanly" "$?" "0"

# ── g. the trap is what stops the daemons: without it a SIGTERM reaches NOBODY ──
# ⚠ THE most dangerous thing this file checks: `docker stop` signals PID 1, a shell, and a shell does not
# forward it. Without `serve`'s trap the container hangs until `--stop-timeout`, SIGKILL wins and
# `cancel_orders_on_shutdown` never runs (`crates/vike-ops/tests/container_deploy/graceful_stop_pin.rs`).
sed "s|^  trap 'STOPPING=1' TERM INT\$|  : no trap installed|" "$IMG" > "$WORK/tmutant.sh"
if grep -q "no trap installed" "$WORK/tmutant.sh"; then
  ok "the trap mutation applied (the line is still spelled the way this sed matches)"
else
  bad "the trap mutation applied" "the trap line is no longer spelled the way this sed matches — re-anchor it"
fi
run_script "$WORK/tmutant.sh" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
check "...and a trap-less supervisor stops NOBODY on SIGTERM" "$(in_order "$WORK/srv.termed")" ""
reap_state "$WORK/img-p1"
sleep 0.5 # the reaped stubs' own SIGTERM lines land before the next case clears srv.*

# ── h. the strategy builder: skipped, loudly, unless both its preconditions hold ──
# `crates/vike-strategy-builder/src/builder.rs`'s `run` refuses to start without a daemon device it admits (a live
# `server/tradehub` or `server/backtesthub` row of the access list) and a strategy SDK snapshot under the
# `--sdk-root` the supervisor names; started anyway it would only fail and restart. See `builder_blockers`.
store_holds_builder_device
run_script "$IMG" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
check "a device and no SDK: the others start, the builder is skipped" "$?:$(started_count strategy-builder)" "0:0"
check "...naming the one still missing" "$(grep -c 'NOT starting strategy-builder: there is no strategy SDK snapshot' "$WORK/out.log")" "1"
mkdir -p "$WORK/img-p1/vendor/vike-strategy-source/sdk-1"
printf 'number = 1\n' > "$WORK/img-p1/vendor/vike-strategy-source/sdk-1/SDK"
run_script "$IMG" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
check "both: the builder runs first, on the project's SDK snapshots (--sdk-root)" \
  "$?:$(grep -c -x "strategy-builder --port 7881 --out-dir $WORK/img-p1/user_data/strategy-builds --retain 2000 --sdk-root $WORK/img-p1/vendor/vike-strategy-source" "$WORK/srv.args")" "0:1"
store_lacks_builder_device
# The retired key variables are read by nothing and are no device: the same loud skip, no planted value printed.
ENTRY_ENV=(VIKE_STRATEGY_BUILDER_KEY=selftest-key VIKE_STRATEGY_BUILDER_KEY_FILE=/run/secrets/selftest-builder-key)
: > "$WORK/cli.log"
run_script "$IMG" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
ENTRY_ENV=()
check "the retired key variables and no device: skipped under the 'no device' reason, the store asked once" \
  "$(started_count strategy-builder):$(grep -c 'NOT starting strategy-builder: the access list holds no live server/tradehub or server/backtesthub device, the only keys the builder admits\. ' "$WORK/out.log"):$(grep -c '^stub-vike-trader access ls' "$WORK/cli.log")" "0:1:1"
check "...never printing a planted value" "$(grep -c 'selftest-key\|selftest-builder-key' "$WORK/out.log")" "0"
# ⚠ A store that cannot be READ is not a store with no row (the CI box 2026-11-11: a read while the daemons opened
# `vike.db` failed with stderr dropped, and a builder whose row exists was skipped as "no row").
store_holds_builder_device
printf '1\n' > "$WORK/store-fails"
: > "$WORK/cli.log"
run_script "$IMG" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
check "a store unreadable ONCE: the second read finds the device, the builder starts" \
  "$?:$(started_count strategy-builder):$(grep -c '^stub-vike-trader access ls' "$WORK/cli.log")" "0:1:2"
printf 'always\n' > "$WORK/store-fails"
: > "$WORK/cli.log"
run_script "$IMG" "$WORK/img-p1" "$WORK/img-stage" "$WORK/img-bin"
check "a store that STAYS unreadable: the builder skipped, after STORE_READ_TRIES asks" \
  "$?:$(started_count strategy-builder):$(grep -c '^stub-vike-trader access ls' "$WORK/cli.log")" \
  "0:0:$(sed -n 's/^readonly STORE_READ_TRIES=\([0-9]*\)$/\1/p' "$ENTRYPOINT")"
check "...naming the READ failure and stderr's last line, never a missing row" \
  "$(grep -c "cannot read the access list to look for the daemons' devices" "$WORK/out.log"):$(grep -c 'last exit 1: error: the settings database could not be opened: database is locked' "$WORK/out.log"):$(grep -c 'holds no live server/tradehub' "$WORK/out.log")" \
  "1:1:0"
rm -f "$WORK/store-fails"
store_lacks_builder_device

# =================================================================================================
section "no script of the server install runs the sqlite3 tool (the owner, 2026-11-16)"
# =================================================================================================
#
# A user's box may not have it (the latency box does not), and an end user installs nothing: `vikectl` reads a settings row
# through the shipped `vike-trader config show` and makes a deploy's probe copy with `vike-trader backend probe-copy`. A text
# rule over the scripts beside this one: no line that is not a comment runs `sqlite3`. A script the image does not
# carry beside it is skipped; the repository's run reads all three.
for script in entrypoint.sh vikectl vike-sidecars; do
  file="$(dirname "$ENTRYPOINT")/$script"
  [ -f "$file" ] || continue
  calls="$(grep -nE '(^|[^[:alnum:]_.`-])sqlite3([[:space:]]|$)' "$file" | grep -vE '^[0-9]+:[[:space:]]*#')"
  check "$script runs no sqlite3" "$calls" ""
done

# =================================================================================================
printf '\n'
if [ "$FAILURES" -eq 0 ]; then
  printf 'entrypoint selftest: PASS (%d cases)\n' "$CASES"
  exit 0
fi

printf 'entrypoint selftest: FAIL (%d of %d cases)\n' "$FAILURES" "$CASES" >&2
exit 1
