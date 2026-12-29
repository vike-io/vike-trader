#!/usr/bin/env bash
# The measurement of `crates/vike-bench/benches/core_stepper.rs` (its module doc), on a Linux lane with perf under
# `sudo -n`, from the repository root:
#
#   bash crates/vike-bench/benches/core_stepper.sh stat 100000 1000000   # per size: cmp once, gen x3, then sim/core/core-msg x3 interleaved
#   bash crates/vike-bench/benches/core_stepper.sh prof 1000000          # the step breakdown of each engine
#   bash crates/vike-bench/benches/core_stepper.sh folio 1000000:1 100000:10 10000:100   # the portfolio run, BARS:SYMBOLS
#   bash crates/vike-bench/benches/core_stepper.sh folio-prof 10000 100  # its step breakdown, in instructions per step
#   IDLE=1 bash crates/vike-bench/benches/core_stepper.sh stat 1000000     # `stat` (or `folio`) with the strategy idle
#   bash crates/vike-bench/benches/core_stepper.sh tick 10000000 0 10 100  # the tick twin (`tick_stepper.rs`): cmp, the baselines x3, then core-msg/sim x3 per EVERY
#   bash crates/vike-bench/benches/core_stepper.sh f0                    # the speed rule: main against the branch, every bar and tick row
#   bash crates/vike-bench/benches/core_stepper.sh f0-warm               # BASE's twelve benches into the base cache, no row
#
# Every run is one process on ONE CPU, the quietest of this process's own set over 2 s (`CPU=<n>` picks it; `f0` takes
# the `F0_CPUS` quietest), via `taskset` on that process alone: no lane or box mask is touched. Instructions are
# `instructions:u` minus the mean of the `gen` runs (the same bars, no engine). `prof` builds with frame pointers in
# `tmp/core-stepper-fp` (removed after, `KEEP_FP=1` keeps it) and records with `perf record -F 4999 -g`. Writes only
# under the gitignored `tmp/`.
# `IDLE=1` runs every measured process with `--idle` (the bench's "Idle": no order is placed, the engine's own
# per-bar cost); `stat` and `folio` then skip their `cmp`, which asserts real trading, and check that every run prints
# the first run's line instead.
# `f0` builds BASE (`BASE=<rev>`, default HEAD's merge base with a freshly fetched `origin/main`: the main the branch
# changes) and HEAD's twelve benches (this one, `crates/vike-bench/benches/tick_stepper.rs`, whose rows are spelled
# `tick-<mode>`, `crates/vike-bench/benches/tick_streams_stepper.rs`, the `tick-core-msg-streams` rows,
# `crates/vike-bench/benches/count_stepper.rs`, the `sim-count` rows,
# `crates/vike-bench/benches/core_count_stepper.rs`, the `core-count` rows,
# `crates/vike-bench/benches/cross_venue_stepper.rs`, the `xv-<mode>` rows,
# `crates/vike-bench/benches/detail_stepper.rs`, the `sim-detail` rows,
# `crates/vike-bench/benches/core_detail_stepper.rs`, the `core-detail` rows,
# `crates/vike-bench/benches/modify_stepper.rs`, the `sim-modify` rows,
# `crates/vike-bench/benches/core_modify_stepper.rs`, the `core-modify` rows,
# `crates/vike-bench/benches/sampled_stepper.rs`, the `sampled-core` rows, and
# `crates/vike-bench/benches/sandbox_hook.rs`, spelled `sandbox-<mode>`) in this lane one after the other (a
# detached checkout of each, HEAD restored at the end). HEAD builds only the benches `F0_ROWS`'s rows run (the default
# rows run all twelve); BASE builds all twelve, so its cache serves a later run of any rows. BASE's are kept per box
# beside the lanes (`F0_BASE_DIR`, default
# the lane's `../f0-base-cache`), one directory per key: BASE, `rustc -vV`, `cargo -V`, the build's `RUSTFLAGS`,
# `CARGO_*` and `RUSTC*` environment less its `*_DIR` and `*_HOME`, and `build`'s text. The `F0_BASE_KEEP` (default 32)
# most recently USED stay (a hit touches its key, so the prune drops the least recently used, not the oldest built), so a
# later run against the same BASE (a variant, a bisect, a re-run) takes them and builds HEAD's alone; `F0_BASE_CACHE=0`,
# or a cache directory this lane cannot write (it says so), builds BASE every time, with no lock. A lane holds an
# exclusive `flock` on `<key>.lock` from before side A's `done` check to the end of side A (never over HEAD's builds or
# the rows), so a second lane that starts the same uncached BASE waits and then copies the first one's set instead of
# building it too. It copies them to
# paths of one length (a row moves a few instructions with the launch path's length alone), then runs every row of
# `F0_ROWS` (`|`-separated, the default's 14 bar rows, 4 count rows, 4 detail rows, 4 modify rows, 8 tick rows, 4 cross-venue rows,
# 2 sandbox hook rows and 8 sampled rows) base, head,
# base, head, base, head on ONE CPU. Up to `F0_CPUS` (default 12) rows run at once, each on its own CPU of the `F0_CPUS`
# quietest (the whole set when it is smaller), and a finished row's CPU takes the next row; `CPU=<n>` or `F0_CPUS=1`
# runs the rows one after another on one CPU. `instructions:u` is the process's own user-space count, whatever CPU runs
# it and whatever runs beside it. Once every row is done it prints, in row order, each run's raw `instructions:u` (no
# `gen` netting: both binaries make the same bars and quotes) and its line without the wall time, ns and RSS, then per
# row both medians and the difference per bar, step or quote. A row the base binary does not know yet runs on the head
# alone. The tick rows place an order every 100 quotes, not every 10: with ~300 finished orders lingering a run's count
# wanders ±30 instr/quote (hash seeds), with ~30 it repeats.
# What `f0` leaves out, each because it cannot move a count:
# - the whole run, when no crate the benches are built from changed: each file of `git diff --name-only --no-renames
#   BASE HEAD` maps to the workspace member it is under, and F0 runs only when one of those is in the benches' graph
#   (`cargo metadata` at HEAD: vike-bench, its edges one hop, normal and build edges transitively, the walk of
#   `xtask/src/ci/graph.rs`'s `Graph`), or a file is the root `Cargo.toml`, `Cargo.lock`, `rust-toolchain*`, under
#   `.cargo/` or under `crates/vike-bench/benches/` (this script's own); a file under `crates/vike-bench/compare/` (the
#   Performance page's test, no F0 bench) is skipped. It prints the changed members it checked either way, and runs
#   when the graph cannot be read. `F0_FORCE=1` runs it anyway;
# - a bench's rows when its HEAD binary is BASE's byte for byte (the same program on a path of the same length): each
#   prints `same (identical binary)`, and a line under the table counts them.
# `F0_PART=1` or `F0_PART=2` runs one half of the rows, split by the bench they run (`f0_part1`), so two boxes run one
# F0 between them; the script checks that the two halves are the whole list. `f0-warm` builds BASE's twelve benches into
# the base cache and runs no row (after a merge, on each box: `just the latency box main bash crates/vike-bench/benches/core_stepper.sh f0-warm`).
set -euo pipefail

# The box's kernel moves under the lanes (a fixed linux-tools path once vanished mid-day and every run ended rc=1), so
# the default is the newest installed `perf` under linux-tools; `PERF=` still wins.
PERF=${PERF:-$(ls /usr/lib/linux-tools/*/perf 2>/dev/null | sort -V | tail -n 1)}
[ -x "$PERF" ] || { echo "core_stepper: no perf under /usr/lib/linux-tools/*/perf; set PERF=" >&2; exit 2; }
ME=$(id -un)
AWK_STEPS=crates/vike-bench/benches/core_stepper_steps.awk
mode=${1:?usage: core_stepper.sh stat SIZE... | multi SIZE SYMBOLS... | prof SIZE | folio BARS:SYMBOLS... | folio-prof BARS SYMBOLS | tick TICKS EVERY... | f0 | f0-warm}
shift
mkdir -p tmp
# the flag `stat_run` hands each measured process
IDLE_ARG=""
if [ "${IDLE:-0}" = 1 ]; then IDLE_ARG=--idle; fi

# The package whose manifest declares the bench `$1` in the tree checked out now: `vike-bench`, or on a BASE from before
# the benches moved there (2026-12-29) vike-core or vike-strategy-sandbox; nothing, and status 1, where none does.
bench_pkg() {
    local dir
    for dir in vike-bench vike-core vike-strategy-sandbox; do
        if grep -q "^name = \"$1\"" "crates/$dir/Cargo.toml" 2> /dev/null; then
            echo "$dir"
            return 0
        fi
    done
    return 1
}

# The bench binary cargo built (`--target-dir` passed through); `BENCH=tick_stepper` for the tick twin.
build() {
    local bench=${BENCH:-core_stepper}
    cargo bench -p "$(bench_pkg "$bench")" --bench "$bench" --no-run --message-format=json "$@" \
        | jq -r --arg b "$bench" 'select(.reason == "compiler-artifact" and .target.name == $b and .executable != null) | .executable'
}

# The `$1` (default 1) CPUs of this process's set with the most idle time over 2 s, one a line, quietest first (the whole
# set when it is smaller); `CPU=<n>` is the one answer.
quiet_cpu() {
    if [ -n "${CPU:-}" ]; then echo "$CPU"; return; fi
    local allowed
    allowed=$(awk '/^Cpus_allowed_list/ {print $2}' /proc/self/status)
    local a b
    a=$(grep '^cpu[0-9]' /proc/stat)
    sleep 2
    b=$(grep '^cpu[0-9]' /proc/stat)
    paste <(echo "$a") <(echo "$b") | awk -v allowed="$allowed" '
        BEGIN { n = split(allowed, parts, ","); for (i = 1; i <= n; i++) { m = split(parts[i], r, "-");
                lo = r[1]; hi = (m == 2 ? r[2] : r[1]); for (c = lo; c <= hi; c++) ok[c] = 1 } }
        { cpu = substr($1, 4) + 0; if (cpu in ok) print ($(5 + 11) + $(6 + 11)) - ($5 + $6), cpu }' \
        | sort -k1,1nr -k2,2n | awk -v n="${1:-1}" 'NR <= n { print $2 }'
}

# One run of `$bin $mode $bars` under perf stat on `$cpu`: prints "<instructions> <the bench's line>".
stat_run() {
    local out="tmp/core-stepper-stat.csv"
    local line
    line=$(sudo -n "$PERF" stat -x, -e instructions:u -o "$out" -- runuser -u "$ME" -- taskset -c "$cpu" "$bin" "$1" "$bars" ${2:+"$2"} $IDLE_ARG)
    echo "$(awk -F, '/instructions/ {print $1}' "$out") $line"
    rm -f "$out"
}

field() { sed -n "s/.* $1=\([^ ]*\).*/\1/p"; }

case "$mode" in
stat)
    bin=$(build)
    for bars in "$@"; do
        cpu=$(quiet_cpu)
        echo "== $bars bars on CPU $cpu, load: $(cut -d' ' -f1-3 /proc/loadavg)"
        sim_hash=""
        core_hash=""
        if [ -z "$IDLE_ARG" ]; then
            taskset -c "$cpu" "$bin" cmp "$bars" | tee tmp/core-stepper-cmp.txt
            sim_hash=$(grep 'mode=sim' tmp/core-stepper-cmp.txt | field hash)
            # `cmp` prints `mode=core` twice (in place, then its run), one hash it asserted equal: take the first
            core_hash=$(grep -m1 'mode=core ' tmp/core-stepper-cmp.txt | field hash)
        fi
        base=0
        for r in 1 2 3; do
            gen=$(stat_run gen)
            base=$((base + ${gen%% *}))
        done
        base=$((base / 3))
        echo "gen baseline: $base instructions, RSS $(echo "$gen" | field rss_kb) kB (the bars alone)"
        rows=""
        for r in 1 2 3; do
            for engine in sim core core-msg; do
                res=$(stat_run "$engine")
                ins=${res%% *}
                line=${res#* }
                want=$sim_hash
                [ "$engine" != sim ] && want=$core_hash
                # idle: the first run's hash is every run's (no fill, no order)
                [ -n "$want" ] || { want=$(echo "$line" | field hash); sim_hash=$want; core_hash=$want; }
                [ "$(echo "$line" | field hash)" = "$want" ] || { echo "run $r $engine: hash differs from cmp's" >&2; exit 1; }
                echo "run $r $engine: instructions=$ins $line"
                rows="$rows$engine $ins $(echo "$line" | field wall_ms) $(echo "$line" | field ns_per_bar) $(echo "$line" | field rss_kb)
"
            done
        done
        printf '%s' "$rows" | awk -v bars="$bars" -v base="$base" '
            { n[$1]++; ins[$1] += $2 - base; wall[$1, n[$1]] = $3; ns[$1] += $4; rss[$1] = $5 }
            function median(e,    a, b, c, t) { a = wall[e, 1]; b = wall[e, 2]; c = wall[e, 3]
                if (a > b) { t = a; a = b; b = t } if (b > c) { t = b; b = c; c = t } if (a > b) { t = a; a = b; b = t }
                return b }
            END {
                printf "| bars | engine | wall median, ms | instructions (net, mean) | instr./bar | ns/bar (mean) | RSS, MB |\n|---|---|---|---|---|---|---|\n"
                split("sim core core-msg", engines, " ")
                for (k = 1; k <= 3; k++) { e = engines[k]
                    printf "| %d | %s | %.1f | %.1f M | %.0f | %.0f | %.1f |\n", bars, e, median(e), ins[e] / n[e] / 1e6,
                        ins[e] / n[e] / bars, ns[e] / n[e], rss[e] / 1024 }
                printf "core/sim: instructions %.2fx, ns/bar %.2fx\n", ins["core"] / ins["sim"], ns["core"] / ns["sim"]
                printf "core-msg/sim: instructions %.2fx, ns/bar %.2fx\n", ins["core-msg"] / ins["sim"], ns["core-msg"] / ns["sim"]
            }'
    done
    ;;
multi)
    # EXPERIMENT (running equity): `core` alone holding SYMBOLS positions (the bench's `core <bars> <symbols>`), 3 runs
    # each, net of the `gen` mean; then `drift` once per count. No `sim` twin.
    bars=${1:?multi BARS SYMBOLS...}
    shift
    bin=$(build)
    cpu=$(quiet_cpu)
    echo "== multi, $bars bars on CPU $cpu, load: $(cut -d' ' -f1-3 /proc/loadavg)"
    base=0
    for r in 1 2 3; do
        gen=$(stat_run gen)
        base=$((base + ${gen%% *}))
    done
    base=$((base / 3))
    for symbols in "$@"; do
        sum=0
        for r in 1 2 3; do
            res=$(stat_run core "$symbols")
            echo "symbols=$symbols run $r: instructions=${res%% *} ${res#* }"
            sum=$((sum + ${res%% *} - base))
        done
        echo "| $symbols symbols | $bars bars | net instr./bar $((sum / 3 / bars)) |"
        taskset -c "$cpu" "$bin" drift "$bars" "$symbols" | grep 'core_stepper drift'
    done
    ;;
prof)
    bars=${1:?prof SIZE}
    fp=tmp/core-stepper-fp
    bin=$(RUSTFLAGS="${RUSTFLAGS:-} -C force-frame-pointers=yes" build --target-dir "$fp")
    cpu=$(quiet_cpu)
    echo "== profile, $bars bars on CPU $cpu, load: $(cut -d' ' -f1-3 /proc/loadavg)"
    for engine in sim core core-msg; do
        data="tmp/core-stepper-$engine.data"
        line=$(sudo -n "$PERF" record -q -F 4999 -g -o "$data" -- runuser -u "$ME" -- taskset -c "$cpu" "$bin" "$engine" "$bars")
        echo "$line"
        echo "-- $engine"
        # v0-mangled names: perf does not demangle them, binutils' c++filt does
        sudo -n "$PERF" script -i "$data" -F ip,sym | c++filt \
            | awk -v ns="$(echo "$line" | field ns_per_bar)" -f "$AWK_STEPS"
        rm -f "$data"
    done
    [ "${KEEP_FP:-0}" = 1 ] || rm -rf "$fp"
    ;;
folio)
    # EXPERIMENT (the portfolio run on both engines, the bench's `folio-*`): per BARS:SYMBOLS, folio-cmp once, folio-gen
    # x3, then folio-sim/folio-core x3 interleaved; instructions per step and per symbol-bar, net of the folio-gen mean.
    bin=$(build)
    for pair in "$@"; do
        bars=${pair%%:*}
        symbols=${pair#*:}
        cpu=$(quiet_cpu)
        echo "== folio, $symbols symbols x $bars bars on CPU $cpu, load: $(cut -d' ' -f1-3 /proc/loadavg)"
        want=""
        if [ -z "$IDLE_ARG" ]; then
            taskset -c "$cpu" "$bin" folio-cmp "$bars" "$symbols" | tee tmp/core-stepper-cmp.txt
            # folio-cmp asserted the two bit-identical, so one hash stands for both
            want=$(grep 'mode=folio-sim' tmp/core-stepper-cmp.txt | field hash)
        fi
        base=0
        for r in 1 2 3; do
            gen=$(stat_run folio-gen "$symbols")
            base=$((base + ${gen%% *}))
        done
        base=$((base / 3))
        echo "folio-gen baseline: $base instructions, RSS $(echo "$gen" | field rss_kb) kB (the bars alone)"
        rows=""
        for r in 1 2 3; do
            for engine in sim core; do
                res=$(stat_run "folio-$engine" "$symbols")
                ins=${res%% *}
                line=${res#* }
                [ -n "$want" ] || want=$(echo "$line" | field hash) # idle: the first run's hash is every run's
                [ "$(echo "$line" | field hash)" = "$want" ] || { echo "run $r folio-$engine: hash differs from folio-cmp's" >&2; exit 1; }
                echo "run $r folio-$engine: instructions=$ins $line"
                rows="$rows$engine $ins $(echo "$line" | field wall_ms) $(echo "$line" | field ns_per_bar) $(echo "$line" | field rss_kb)
"
            done
        done
        printf '%s' "$rows" | awk -v bars="$bars" -v symbols="$symbols" -v base="$base" '
            { n[$1]++; ins[$1] += $2 - base; wall[$1, n[$1]] = $3; ns[$1] += $4; rss[$1] = $5 }
            function median(e,    a, b, c, t) { a = wall[e, 1]; b = wall[e, 2]; c = wall[e, 3]
                if (a > b) { t = a; a = b; b = t } if (b > c) { t = b; b = c; c = t } if (a > b) { t = a; a = b; b = t }
                return b }
            END {
                printf "| symbols | steps | engine | wall median, ms | instructions (net, mean) | instr./step | instr./symbol-bar | ns/step (mean) | RSS, MB |\n|---|---|---|---|---|---|---|---|---|\n"
                split("sim core", engines, " ")
                for (k = 1; k <= 2; k++) { e = engines[k]
                    printf "| %d | %d | %s | %.1f | %.1f M | %.0f | %.0f | %.0f | %.1f |\n", symbols, bars, e, median(e),
                        ins[e] / n[e] / 1e6, ins[e] / n[e] / bars, ins[e] / n[e] / bars / symbols, ns[e] / n[e], rss[e] / 1024 }
                printf "core/sim: instructions %.2fx, ns/step %.2fx; core - sim: %.0f instr./step, %.0f instr./symbol-bar\n",
                    ins["core"] / ins["sim"], ns["core"] / ns["sim"], (ins["core"] - ins["sim"]) / n["sim"] / bars,
                    (ins["core"] - ins["sim"]) / n["sim"] / bars / symbols
            }'
    done
    ;;
folio-prof)
    # EXPERIMENT: the step breakdown of the portfolio run in instructions per step: each engine's record sampled every
    # PERIOD instructions (`instructions:u`; `env PERIOD=<n> bash ...` through a lane recipe) gives each step's SHARE,
    # and one `perf stat` run net of `folio-gen` the engine's total (perf throttles a fast sampler, so samples times
    # the period undercount); then the two side by side with core - sim.
    bars=${1:?folio-prof BARS SYMBOLS}
    symbols=${2:?folio-prof BARS SYMBOLS}
    period=${PERIOD:-300007}
    fp=tmp/core-stepper-fp
    bin=$(RUSTFLAGS="${RUSTFLAGS:-} -C force-frame-pointers=yes" build --target-dir "$fp")
    cpu=$(quiet_cpu)
    echo "== folio profile, $symbols symbols x $bars bars on CPU $cpu, every $period instructions, load: $(cut -d' ' -f1-3 /proc/loadavg)"
    gen=$(stat_run folio-gen "$symbols")
    for engine in sim core; do
        res=$(stat_run "folio-$engine" "$symbols")
        net=$(( (${res%% *} - ${gen%% *}) / bars ))
        data="tmp/core-stepper-folio-$engine.data"
        line=$(sudo -n "$PERF" record -q -e instructions:u -c "$period" -g -o "$data" -- runuser -u "$ME" -- taskset -c "$cpu" "$bin" "folio-$engine" "$bars" "$symbols")
        echo "$line"
        echo "-- folio-$engine"
        sudo -n "$PERF" script -i "$data" -F ip,sym | c++filt \
            | awk -v ns="$net" -v unit=instr/step -f "$AWK_STEPS" | tee "tmp/core-stepper-folio-$engine.steps"
        rm -f "$data"
    done
    echo "-- instructions per step (one close of every symbol), $symbols symbols"
    awk -F'|' '
        FNR == 1 { file++ }
        $2 ~ /^ [0-9]+[a-z]?\. / || $2 ~ /^ engine total/ { v[file, $2] = $5 + 0; if (file == 1) order[++k] = $2 }
        END {
            printf "| step | sim | core | core - sim |\n|---|---|---|---|\n"
            for (i = 1; i <= k; i++) { s = order[i]
                printf "|%s| %.0f | %.0f | %+.0f |\n", s, v[1, s], v[2, s], v[2, s] - v[1, s] }
        }' tmp/core-stepper-folio-sim.steps tmp/core-stepper-folio-core.steps
    rm -f tmp/core-stepper-folio-*.steps
    [ "${KEEP_FP:-0}" = 1 ] || rm -rf "$fp"
    ;;
tick)
    # The tick twin (`crates/vike-bench/benches/tick_stepper.rs`): cmp once (each engine's fill law, asserted), the three
    # baselines x3, then core, core-msg and sim x3 per EVERY interleaved; instructions per quote net of each engine's
    # baseline (`core` reads its quotes in place, so `gen` is its own).
    ticks=${1:?tick TICKS EVERY...}
    shift
    bin=$(BENCH=tick_stepper build)
    bars=$ticks
    cpu=$(quiet_cpu)
    echo "== tick, $ticks quotes on CPU $cpu, load: $(cut -d' ' -f1-3 /proc/loadavg)"
    taskset -c "$cpu" "$bin" cmp 100000 10
    rows=""
    for r in 1 2 3; do
        for g in gen gen-msg gen-sim; do
            res=$(stat_run "$g")
            echo "run $r tick-$g: instructions=${res%% *} ${res#* }"
            rows="$rows$g - ${res%% *} - -
"
        done
        for every in "$@"; do
            for engine in core core-msg sim; do
                res=$(stat_run "$engine" "$every")
                line=${res#* }
                echo "run $r tick-$engine every=$every: instructions=${res%% *} $line"
                rows="$rows$engine $every ${res%% *} $(echo "$line" | field ns_per_tick) $(echo "$line" | field placed)
"
            done
        done
    done
    printf '%s' "$rows" | awk -v ticks="$ticks" '
        $2 == "-" { g[$1] += $3; gn[$1]++; next }
        { k = $1 " " $2; ins[k] += $3; n[k]++; ns[k] += $4; placed[k] = $5; if (!(k in seen)) { seen[k] = 1; keys[++m] = k } }
        END {
            gen = g["gen"] / gn["gen"]; msg = g["gen-msg"] / gn["gen-msg"]; sim0 = g["gen-sim"] / gn["gen-sim"]
            printf "baselines, instr/quote: gen %.2f, gen-msg %.2f (the door message %.2f), gen-sim %.2f\n",
                gen / ticks, msg / ticks, (msg - gen) / ticks, sim0 / ticks
            printf "| engine | every | orders | instr/quote net of its baseline | net of gen-msg (the fold alone) | ns/quote |\n|---|---|---|---|---|---|\n"
            for (i = 1; i <= m; i++) { k = keys[i]; split(k, p, " "); mean = ins[k] / n[k]
                if (p[1] == "sim") printf "| tick-sim | %s | %s | %.2f | | %.1f |\n", p[2], placed[k], (mean - sim0) / ticks, ns[k] / n[k]
                else if (p[1] == "core") printf "| tick-core | %s | %s | %.2f | | %.1f |\n", p[2], placed[k], (mean - gen) / ticks, ns[k] / n[k]
                else printf "| tick-core-msg | %s | %s | %.2f | %.2f | %.1f |\n", p[2], placed[k], (mean - gen) / ticks, (mean - msg) / ticks, ns[k] / n[k] }
        }'
    ;;
f0 | f0-warm)
    # The speed rule's evidence (the header): BASE and HEAD built here, every row interleaved on one CPU, up to
    # `F0_CPUS` rows at once, raw counts; `f0-warm` stops once BASE's benches are in the cache.
    # The whole arm is one compound command, parsed before the checkouts below change this file; it ends in `exit`.
    head_sha=$(git rev-parse HEAD)
    # the main the branch stands on: a lane fetches its branch, so main is fetched here
    if [ -z "${BASE:-}" ]; then git fetch -q origin main; fi
    base_sha=$(git rev-parse "${BASE:-$(git merge-base HEAD origin/main)}")
    # The run's gate (the header): "<1|0> <dir>" per workspace member, 1 when a bench binary is built from it, then each
    # changed file's verdict; F0 runs on any `run` line.
    if [ "$mode" = f0 ] && [ "${F0_FORCE:-0}" != 1 ]; then
        if f0_members=$(cargo metadata --format-version 1 --locked 2> /dev/null | jq -r '
            (.workspace_root + "/") as $root
            | (reduce .resolve.nodes[] as $n ({}; .[$n.id] = [$n.deps[]
                | {pkg, dev: ((.dep_kinds | length) > 0 and all(.dep_kinds[]; .kind == "dev"))}])) as $deps
            | def grow: (. + [.[] as $p | ($deps[$p] // [])[] | select(.dev | not) | .pkg] | unique) as $n
                | if ($n | length) == length then . else $n | grow end;
            [.packages[] | select(.name == "vike-bench") | .id] as $benches
            | ([$benches + [$benches[] as $b | ($deps[$b] // [])[] | .pkg] | unique | grow[] | {(.): 1}] | add) as $graph
            | .workspace_members[] as $m | .packages[] | select(.id == $m)
            | "\(if $graph[.id] then 1 else 0 end) \(.manifest_path | ltrimstr($root) | rtrimstr("/Cargo.toml"))"') \
            && [ -n "$f0_members" ]; then
            f0_verdict=$(git diff --name-only --no-renames "$base_sha" "$head_sha" | awk '
                NR == FNR { graph[$2] = $1; next }
                { files++ }
                /^(Cargo\.(toml|lock)|rust-toolchain|\.cargo\/|crates\/vike-bench\/benches\/)/ {
                    print "run", $0, "(always runs F0)"; next }
                /^crates\/vike-bench\/compare\// { if (!("compare" in told)) { told["compare"] = 1
                    print "skip crates/vike-bench/compare (no F0 bench is built from it)" }; next }
                { d = $0; while (sub(/\/[^\/]*$/, "", d)) if (d in graph) break
                  if (!(d in graph)) { outside++; next }
                  if (graph[d]) print "run", d, "(a bench is built from it)"
                  else if (!(d in told)) { told[d] = 1; print "skip", d, "(no bench is built from it)" } }
                END { if (outside) print "skip", outside, "files outside every crate"; if (!files) print "skip no file changed" }' \
                <(echo "$f0_members") -)
        else
            f0_verdict="run (the bench graph could not be read: cargo metadata --locked)"
        fi
        echo "core_stepper f0: changed between base $(git rev-parse --short "$base_sha") and head $(git rev-parse --short "$head_sha"):"
        echo "$f0_verdict" | sort -u | sed 's/^/  /'
        if ! grep -q '^run' <<< "$f0_verdict"; then
            echo "== f0: SKIPPED, no crate the bench binaries are built from changed (F0_FORCE=1 runs it anyway)"
            exit 0
        fi
    fi
    rows_default="sim 1000000|core 1000000|core-msg 1000000|sim 1000000 --idle|core 1000000 --idle|core-msg 1000000 --idle"
    rows_default="$rows_default|folio-sim 100000 10|folio-core 100000 10|folio-sim 100000 10 --idle|folio-core 100000 10 --idle"
    rows_default="$rows_default|folio-sim 10000 100|folio-core 10000 100|folio-sim 10000 100 --idle|folio-core 10000 100 --idle"
    # the simulator and the stepper over a trade-count series, 1M trades at 60t (decision 0315; `count_stepper.rs` and
    # `core_count_stepper.rs`; a row per TRADE)
    rows_default="$rows_default|sim-count 1000000|sim-count 1000000 --idle"
    rows_default="$rows_default|core-count 1000000|core-count 1000000 --idle"
    # the simulator and the stepper over a 15m detail tape of 100k 1h bars, every 50th hour's left out (the owner's
    # main-series rule; `detail_stepper.rs` and `core_detail_stepper.rs`; a row per BAR)
    rows_default="$rows_default|sim-detail 100000|sim-detail 100000 --idle"
    rows_default="$rows_default|core-detail 100000|core-detail 100000 --idle"
    # the simulator and the stepper restating a resting exit leg every held bar of 100k 1h bars (a tactics rule's
    # exit legs; `modify_stepper.rs` and `core_modify_stepper.rs`; a row per BAR)
    rows_default="$rows_default|sim-modify 100000|sim-modify 100000 --idle"
    rows_default="$rows_default|core-modify 100000|core-modify 100000 --idle"
    rows_default="$rows_default|tick-sim 1000000 0|tick-core 1000000 0|tick-core-msg 1000000 0"
    rows_default="$rows_default|tick-sim 1000000 100|tick-core 1000000 100|tick-core-msg 1000000 100"
    # the message door over 4 interleaved symbols (`core-msg-streams`): each quote finds its tick row past the last one
    rows_default="$rows_default|tick-core-msg-streams 1000000 0 4|tick-core-msg-streams 1000000 100 4"
    # a spread mount with a leg on another venue, 2 venues x 1 symbol (decision 0307 as amended 2026-12-13;
    # `cross_venue_stepper.rs`; a row per STEP)
    rows_default="$rows_default|xv-sim 100000|xv-core 100000|xv-sim 100000 --idle|xv-core 100000 --idle"
    # a sandboxed mount's bar hook through the pipe into its child, undeclared and with one leg (decision 0321;
    # `crates/vike-bench/benches/sandbox_hook.rs`; a row per HOOK)
    rows_default="$rows_default|sandbox-hook 100000 own|sandbox-hook 100000 leg"
    # the backtest's own loop (`run_sampled` with a sink) and the order paths a strategy file runs in it: the cycle
    # alone, full and idle, then one row a shape (`sampled_stepper.rs`'s module doc; a row per BAR)
    rows_default="$rows_default|sampled-core 1000000 market|sampled-core 1000000 market --idle"
    rows_default="$rows_default|sampled-core 100000 close|sampled-core 100000 rules|sampled-core 100000 denied"
    rows_default="$rows_default|sampled-core 100000 exits|sampled-core 100000 group|sampled-core 100000 arms"
    IFS='|' read -r -a f0_rows <<< "${F0_ROWS:-$rows_default}"
    # The bench a row runs, as the letter of its `tmp/f0/<letter><side>` binary (a `tick-core-msg-streams` row the
    # interleaved tick bench, any other `tick-` row the tick bench, a `sim-count` row the count bench, a `core-count`
    # row the stepper's, an `xv-` row the cross-venue bench, a `sim-detail` row the detail bench, a `core-detail` row the
    # stepper's, a `sim-modify` row the modify bench, a `core-modify` row the stepper's, a `sandbox-` row the sandbox's
    # hook bench, a `sampled-` row the sampled bench, any other row the bar bench).
    f0_bin() {
        case "$1" in
            tick-core-msg-streams*) echo m ;;
            tick-*) echo t ;;
            sim-count*) echo c ;;
            core-count*) echo k ;;
            xv-*) echo x ;;
            sim-detail*) echo d ;;
            core-detail*) echo e ;;
            sim-modify*) echo o ;;
            core-modify*) echo q ;;
            sandbox-*) echo s ;;
            sampled-*) echo p ;;
            *) echo b ;;
        esac
    }
    # F0_PART's first half: the rows of these benches (`f0_bin`'s letters); the second half is every other row. The
    # builds are the run's time (the rows take a minute): each half is about half of HEAD's build, by each bench's own
    # build on the latency box (2026-12-29: the sandbox's ~5 min, the bar bench and the other core benches ~1-1.5 min each, the
    # simulator's count, detail and modify benches under 30 s, the libraries ~3.5 min once per half), and half the
    # default rows
    f0_part1=bcdeos
    if [ -n "${F0_PART:-}" ]; then
        case "$F0_PART" in 1 | 2) ;; *) echo "core_stepper f0: F0_PART is 1 or 2, not '$F0_PART'" >&2; exit 2 ;; esac
        f0_halves=([1]="" [2]="")
        for row in "${f0_rows[@]}"; do
            if [[ $f0_part1 == *"$(f0_bin "$row")"* ]]; then f0_halves[1]+="$row|"; else f0_halves[2]+="$row|"; fi
        done
        [ "$(tr '|' '\n' <<< "${f0_halves[1]}${f0_halves[2]}" | sed '/^$/d' | sort)" = "$(printf '%s\n' "${f0_rows[@]}" | sort)" ] \
            || { echo "core_stepper f0: F0_PART's two halves are not the row list" >&2; exit 2; }
        IFS='|' read -r -a f0_rows <<< "${f0_halves[F0_PART]}"
        echo "core_stepper f0: part $F0_PART of 2, ${#f0_rows[@]} rows"
    fi
    f0_need=$(for row in "${f0_rows[@]}"; do f0_bin "$row"; done | tr -d '\n')
    # side A builds every bench (its cache then serves any rows), side B only those its rows run
    f0_wants() { [ "$side" = A ] || [[ $f0_need == *"$1"* ]]; }
    mkdir -p tmp/f0
    # a line a minute through the silent link of each build, so an idle ssh link is not dropped
    (while sleep 60; do echo "core_stepper f0: building $(date +%T)"; done) &
    heartbeat=$!
    # every job of this shell: the heartbeat, and the row jobs still running when a row failed
    trap 'kill $(jobs -p) 2> /dev/null || true; git checkout -q --detach "$head_sha"' EXIT
    # each side's bar bench (bA, bB), tick bench (tA, tB), interleaved tick bench (mA, mB), the two count benches (cA,
    # cB: the simulator's; kA, kB: the stepper's), the two detail benches (dA, dB: the simulator's; eA, eB: the
    # stepper's), the two modify benches (oA, oB: the simulator's; qA, qB: the stepper's), the sandbox's hook bench (sA,
    # sB) and the sampled bench (pA, pB), each absent on a base from before it, paths of one length
    rm -f tmp/f0/bA tmp/f0/bB tmp/f0/tA tmp/f0/tB tmp/f0/cA tmp/f0/cB tmp/f0/kA tmp/f0/kB tmp/f0/dA tmp/f0/dB \
        tmp/f0/sA tmp/f0/sB
    rm -f tmp/f0/xA tmp/f0/xB tmp/f0/mA tmp/f0/mB tmp/f0/pA tmp/f0/pB tmp/f0/eA tmp/f0/eB
    rm -f tmp/f0/oA tmp/f0/oB tmp/f0/qA tmp/f0/qB
    # side A's benches by their key (the header): a pure function of BASE, the toolchain, the build's environment and
    # `build`, so a hit is the very binaries this run would build
    base_cache=""
    if [ "${F0_BASE_CACHE:-1}" != 0 ]; then
        base_key=$({
            echo "$base_sha"
            rustc -vV
            cargo -V
            { env | grep -E '^(RUSTFLAGS|CARGO_|RUSTC)' | grep -vE '^[A-Z_]*(_DIR|_HOME)=' || true; } | sort
            declare -f build
        } | sha256sum | cut -c1-16)
        base_cache="${F0_BASE_DIR:-$(dirname "$PWD")/f0-base-cache}/$base_key"
        cache_root=$(dirname "$base_cache")
    fi
    f0_sides="A B"
    [ "$mode" = f0 ] || f0_sides=A
    for side in $f0_sides; do
        # side A runs under its key's exclusive lock (fd 9, the header's), released once A is copied or staged; a cache
        # directory that cannot be made or written is no reason to stop: base_cache="" is the no-cache run
        if [ "$side" = A ] && [ -n "$base_cache" ]; then
            if mkdir -p "$cache_root" 2> /dev/null && { exec 9> "$base_cache.lock"; } 2> /dev/null; then
                flock -n 9 || { echo "core_stepper f0: another lane is building base $base_key, waiting for it"; flock 9; }
            else
                echo "core_stepper f0: base cache unwritable at $cache_root, building base without it"
                base_cache=""
            fi
        fi
        if [ "$side" = A ] && [ -n "$base_cache" ] && [ -f "$base_cache/done" ]; then
            cp "$base_cache"/?A tmp/f0/
            echo "core_stepper f0: base's benches from $base_cache"
            touch "$base_cache" 2> /dev/null || true # a use: the prune keeps the most recently used keys
            exec 9>&-
            continue
        fi
        # fd 9 is closed for the builds: a daemon one starts (a compile cache's server) would otherwise keep the lock
        {
            if [ "$side" = A ]; then git checkout -q --detach "$base_sha"; else git checkout -q --detach "$head_sha"; fi
            if f0_wants b; then
                cp "$(build)" "tmp/f0/b$side"
            fi
            if f0_wants t && bench_pkg tick_stepper > /dev/null; then
                cp "$(BENCH=tick_stepper build)" "tmp/f0/t$side"
            fi
            if f0_wants m && bench_pkg tick_streams_stepper > /dev/null; then
                cp "$(BENCH=tick_streams_stepper build)" "tmp/f0/m$side"
            fi
            if f0_wants c && bench_pkg count_stepper > /dev/null; then
                cp "$(BENCH=count_stepper build)" "tmp/f0/c$side"
            fi
            if f0_wants k && bench_pkg core_count_stepper > /dev/null; then
                cp "$(BENCH=core_count_stepper build)" "tmp/f0/k$side"
            fi
            if f0_wants x && bench_pkg cross_venue_stepper > /dev/null; then
                cp "$(BENCH=cross_venue_stepper build)" "tmp/f0/x$side"
            fi
            if f0_wants d && bench_pkg detail_stepper > /dev/null; then
                cp "$(BENCH=detail_stepper build)" "tmp/f0/d$side"
            fi
            if f0_wants e && bench_pkg core_detail_stepper > /dev/null; then
                cp "$(BENCH=core_detail_stepper build)" "tmp/f0/e$side"
            fi
            if f0_wants o && bench_pkg modify_stepper > /dev/null; then
                cp "$(BENCH=modify_stepper build)" "tmp/f0/o$side"
            fi
            if f0_wants q && bench_pkg core_modify_stepper > /dev/null; then
                cp "$(BENCH=core_modify_stepper build)" "tmp/f0/q$side"
            fi
            if f0_wants p && bench_pkg sampled_stepper > /dev/null; then
                cp "$(BENCH=sampled_stepper build)" "tmp/f0/p$side"
            fi
            if f0_wants s && bench_pkg sandbox_hook > /dev/null; then
                cp "$(BENCH=sandbox_hook build)" "tmp/f0/s$side"
            fi
        } 9>&-
        # keep BASE's: staged, then renamed whole, so a writer killed midway leaves no half set under the key; then the
        # most recently used F0_BASE_KEEP keys stay (the prune lists directories only: a `<key>.lock` file is never one)
        if [ "$side" = A ] && [ -n "$base_cache" ]; then
            stage="$base_cache.stage.$$"
            mkdir -p "$stage" && cp tmp/f0/?A "$stage"/ && touch "$stage/done" \
                && { mv -T "$stage" "$base_cache" 2> /dev/null || rm -rf "$stage"; }
            exec 9>&-
            find "$cache_root" -mindepth 1 -maxdepth 1 -type d ! -name '*.stage.*' -printf '%T@ %p\n' | sort -rn \
                | tail -n +$((${F0_BASE_KEEP:-32} + 1)) | cut -d' ' -f2- | xargs -r rm -rf
        fi
    done
    kill "$heartbeat" 2> /dev/null || true
    if [ "$mode" = f0-warm ]; then
        [ -n "$base_cache" ] || { echo "core_stepper f0-warm: built base without the cache, nothing kept" >&2; exit 1; }
        echo "== f0-warm: base $(git rev-parse --short "$base_sha")'s benches are in $base_cache"
        exit 0
    fi
    # the benches whose head binary is base's byte for byte (the header), by `f0_bin`'s letter: their rows are not run
    f0_same=""
    for f in tmp/f0/?B; do
        if cmp -s "${f%B}A" "$f" 2> /dev/null; then f0_same+=${f: -2:1}; fi
    done
    cpus=$(quiet_cpu "${F0_CPUS:-12}")
    mapfile -t f0_cpus <<< "$cpus"
    echo "== f0: A = base $(git rev-parse --short "$base_sha"), B = head $(git rev-parse --short "$head_sha"), CPU${f0_cpus[1]+s} ${f0_cpus[*]}, load: $(cut -d' ' -f1-3 /proc/loadavg)"
    # One run of side `$1`'s binary with the row's words (`f0_bin`'s bench; a `tick-` or `sandbox-` row's mode is the
    # rest): "<instructions> <line without wall, ns and RSS>", or "absent" when that side has no such binary or mode.
    f0_run() {
        local out="tmp/f0/stat-cpu$cpu.csv" line bin="tmp/f0/$(f0_bin "$2")$1" words=$2
        case "$words" in
            tick-*) words=${words#tick-} ;;
            sandbox-*) words=${words#sandbox-} ;;
        esac
        [ -x "$bin" ] || { echo absent; return; }
        # shellcheck disable=SC2086
        if ! line=$(sudo -n "$PERF" stat -x, -e instructions:u -o "$out" -- runuser -u "$ME" -- taskset -c "$cpu" "$bin" $words 2> /dev/null); then
            echo absent
            return
        fi
        echo "$(awk -F, '/instructions/ {print $1}' "$out") $(echo "$line" | sed -E 's/ (wall_ms|ns_per_bar|ns_per_tick|rss_kb)=[^ ]*//g')"
        rm -f "$out"
    }
    # One row's six runs on `$cpu`, in order: "A1 <f0_run's answer>" ... "B3 ...".
    f0_row() {
        local r b res
        for r in 1 2 3; do
            for b in A B; do
                res=$(f0_run "$b" "$1")
                echo "$b$r $res"
            done
        done
    }
    # Each row is one job writing its own file; at most one job a CPU, a finished job's CPU takes the next row. A row
    # job that fails stops the run (the trap stops the others). A line a minute keeps the ssh link up.
    slot_pid=() slot_row=()
    next=0 running=0 secs=0 f0_skipped=0
    while [ "$next" -lt "${#f0_rows[@]}" ] || [ "$running" -gt 0 ]; do
        for s in "${!f0_cpus[@]}"; do
            if [ -n "${slot_pid[s]:-}" ]; then
                if kill -0 "${slot_pid[s]}" 2> /dev/null; then continue; fi
                wait "${slot_pid[s]}" || { echo "core_stepper f0: the row '${f0_rows[slot_row[s]]}' failed" >&2; exit 1; }
                slot_pid[s]="" running=$((running - 1))
            fi
            while [ "$next" -lt "${#f0_rows[@]}" ] && [[ $f0_same == *"$(f0_bin "${f0_rows[next]}")"* ]]; do
                echo "= identical binary, not run" > "tmp/f0/row$next.txt"
                next=$((next + 1)) f0_skipped=$((f0_skipped + 1))
            done
            if [ "$next" -lt "${#f0_rows[@]}" ]; then
                cpu=${f0_cpus[s]}
                f0_row "${f0_rows[next]}" > "tmp/f0/row$next.txt" &
                slot_pid[s]=$! slot_row[s]=$next next=$((next + 1)) running=$((running + 1))
            fi
        done
        sleep 1
        secs=$((secs + 1))
        [ $((secs % 60)) != 0 ] || echo "core_stepper f0: $((next - running)) of ${#f0_rows[@]} rows done $(date +%T)"
    done
    results=""
    for i in "${!f0_rows[@]}"; do
        echo "## ${f0_rows[i]}"
        cat "tmp/f0/row$i.txt"
        while read -r tag res; do
            results="$results${f0_rows[i]}|${tag:0:1}|$res
"
        done < "tmp/f0/row$i.txt"
    done
    printf '%s' "$results" | awk -F'|' '
        function median(a, n,    i, j, t) { for (i = 1; i <= n; i++) for (j = i + 1; j <= n; j++) if (a[j] < a[i]) { t = a[i]; a[i] = a[j]; a[j] = t }
            return n % 2 ? a[(n + 1) / 2] : (a[n / 2] + a[n / 2 + 1]) / 2 }
        { row = $1; b = $2; split($3, w, " "); if (!(row in seen)) { seen[row] = 1; order[++m] = row }
          if (b == "=") { identical[row] = 1; next }
          if (w[1] == "absent") { absent[row, b] = 1; next }
          k = ++cnt[row, b]; v[row, b, k] = w[1]; line = $3; sub(/^[0-9]+ /, "", line)
          if (!((row, b) in first)) first[row, b] = line; else if (first[row, b] != line) wander[row, b] = 1 }
        END {
            printf "| row | base median | head median | head - base | per bar/step/quote | head min - base max | lines |\n|---|---|---|---|---|---|---|\n"
            for (i = 1; i <= m; i++) { row = order[i]; split(row, p, " ")
                if (identical[row]) { printf "| %s | | | | | | same (identical binary) |\n", row; continue }
                if (absent[row, "B"]) { printf "| %s | | | | | | absent on head |\n", row; continue }
                n = cnt[row, "B"]; for (k = 1; k <= n; k++) hb[k] = v[row, "B", k]; mb = median(hb, n); hmin = hb[1]
                if (absent[row, "A"]) { printf "| %s | absent on base | %.0f | | | | |\n", row, mb; continue }
                n = cnt[row, "A"]; for (k = 1; k <= n; k++) ha[k] = v[row, "A", k]; ma = median(ha, n); amax = ha[n]
                same = (first[row, "A"] == first[row, "B"] && !wander[row, "A"] && !wander[row, "B"]) ? "same" : "DIFFER"
                printf "| %s | %.0f | %.0f | %+.0f | %+.2f | %+.0f | %s |\n", row, ma, mb, mb - ma, (mb - ma) / p[2], hmin - amax, same }
        }'
    [ "$f0_skipped" = 0 ] || echo "core_stepper f0: $f0_skipped of ${#f0_rows[@]} rows not run: head's binary is base's byte for byte"
    exit 0
    ;;
*)
    echo "core_stepper.sh: unknown mode '$mode' (stat, multi, prof, folio, folio-prof, tick, f0 or f0-warm)" >&2
    exit 2
    ;;
esac
