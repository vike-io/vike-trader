#!/usr/bin/env bash
# The measurement of `crates/vike-bench/benches/backtestscore.rs` (its module doc): our three engines on the SMA 10/50
# test of https://www.backtestscore.com/benchmarks, printed as ONE markdown table with the site's published rows under
# ours. On a Linux lane, from the repository root:
#
#   bash crates/vike-bench/benches/backtestscore.sh
#   LANE=<lane> just the CI box <branch> bash crates/vike-bench/benches/backtestscore.sh   # from the dev box
#
# It builds the bench once (`cargo bench --no-run`), runs `all` once (every engine 2 warm-up runs and 7 timed ones in
# one process, for its parity line), then `alone <engine>` for each engine, the same runs in a process of its own: the
# table's times are those, each beside `/proc/loadavg` as its process started. Every run is on ONE CPU via `taskset` on that process alone, the quietest of this process's
# set over 2 s, picked as `crates/vike-bench/benches/core_stepper.sh` picks it (`CPU=<n>` names it). Where `perf` (`PERF=`, default the newest
# under linux-tools) and `sudo -n` are there, it counts `instructions:u` of ONE run of each engine in its own process,
# net of `gen` (the bars alone), per bar; without them that column says `n/a`. Writes only under the gitignored `tmp/`.
# The bench exits 1 when the simulator and the core do not agree bit for bit (its `parity` line) or a run's hash moved;
# this script then prints the table all the same and exits 1 after it.
set -euo pipefail

PERF=${PERF:-$(ls /usr/lib/linux-tools/*/perf 2>/dev/null | sort -V | tail -n 1)}
ME=$(id -un)
mkdir -p tmp
OUT=tmp/backtestscore.txt
ALONE=tmp/backtestscore-alone.txt

# The bench binary cargo built.
build() {
    cargo bench -p vike-bench --bench backtestscore --no-run --message-format=json \
        | jq -r 'select(.reason == "compiler-artifact" and .target.name == "backtestscore" and .executable != null) | .executable'
}

# The CPU of this process's set with the most idle time over 2 s; `CPU=<n>` is the answer. `core_stepper.sh`'s
# `quiet_cpu`, for one CPU.
quiet_cpu() {
    if [ -n "${CPU:-}" ]; then echo "$CPU"; return; fi
    local allowed a b
    allowed=$(awk '/^Cpus_allowed_list/ {print $2}' /proc/self/status)
    a=$(grep '^cpu[0-9]' /proc/stat)
    sleep 2
    b=$(grep '^cpu[0-9]' /proc/stat)
    paste <(echo "$a") <(echo "$b") | awk -v allowed="$allowed" '
        BEGIN { n = split(allowed, parts, ","); for (i = 1; i <= n; i++) { m = split(parts[i], r, "-");
                lo = r[1]; hi = (m == 2 ? r[2] : r[1]); for (c = lo; c <= hi; c++) ok[c] = 1 } }
        { cpu = substr($1, 4) + 0; if (cpu in ok) print ($(5 + 11) + $(6 + 11)) - ($5 + $6), cpu }' \
        | sort -k1,1nr -k2,2n | awk 'NR == 1 { print $2 }'
}

# `instructions:u` of one `$bin $1` on `$cpu`.
count() {
    local csv=tmp/backtestscore-stat.csv
    sudo -n "$PERF" stat -x, -e instructions:u -o "$csv" -- runuser -u "$ME" -- taskset -c "$cpu" "$bin" "$1" >/dev/null
    awk -F, '/instructions/ {print $1}' "$csv"
    rm -f "$csv"
}

bin=$(build)
[ -x "$bin" ] || { echo "backtestscore: no bench binary built" >&2; exit 2; }
cpu=$(quiet_cpu)
commit=$(git rev-parse --short=10 HEAD)
model=$(awk -F': ' '/^model name/ {print $2; exit}' /proc/cpuinfo)
echo "backtestscore: $commit on $(hostname -s), CPU $cpu ($model), load $(cut -d' ' -f1-3 /proc/loadavg)"

status=0
taskset -c "$cpu" "$bin" all > "$OUT" || status=$?
cat "$OUT"
: > "$ALONE"
for e in sim core vector; do
    echo "backtestscore loadavg next=$e $(cut -d' ' -f1-3 /proc/loadavg)" >> "$ALONE"
    taskset -c "$cpu" "$bin" alone "$e" >> "$ALONE" || status=$?
done
sed 's/^backtestscore /backtestscore alone /' "$ALONE"

ins_gen="" ins_sim="" ins_core="" ins_vector=""
if [ -x "$PERF" ] && sudo -n true 2>/dev/null; then
    ins_gen=$(count gen)
    ins_sim=$(count sim)
    ins_core=$(count core)
    ins_vector=$(count vector)
else
    echo "backtestscore: no perf under sudo -n, so no instruction counts"
fi

echo
awk -v gen="$ins_gen" -v i_sim="$ins_sim" -v i_core="$ins_core" -v i_vector="$ins_vector" '
    function field(line, key,    rest) {
        if (!match(line, " " key "=[^ ]*")) return ""
        rest = substr(line, RSTART + length(key) + 2, RLENGTH - length(key) - 2)
        return rest
    }
    function ratio(ms) { r = ms / core_ms; return r >= 10 ? sprintf("%.0f×", r) : sprintf("%.2f×", r) }
    / loadavg next=/ { load[field($0, "next")] = $4 " " $5 " " $6 }
    / engine=(sim|core|vector) / {
        e = field($0, "engine"); med[e] = field($0, "median_ms"); cold[e] = field($0, "cold_ms")
        trades[e] = field($0, "trades"); ret[e] = field($0, "return_pct"); dd[e] = field($0, "max_dd_pct")
        bars = field($0, "bars")
        if (e == "vector") { signal = field($0, "signal_ms"); kernel = field($0, "kernel_ms") }
    }
    END {
        ins["sim"] = i_sim; ins["core"] = i_core; ins["vector"] = i_vector
        name["core"] = "vike core (`CoreStepper`, the strategy file)"
        name["sim"] = "vike simulator (`StrategyEngine`, the strategy file)"
        name["vector"] = "vike vectorized kernel (`VectorBacktestEngine`, target weights)"
        core_ms = med["core"]
        print "| engine | wall, ms (median) | first run, ms | × our core | instructions / bar | trades | return | max drawdown | load at its start (1, 5, 15 min) |"
        print "|---|---:|---:|---:|---:|---:|---:|---:|---|"
        split("core sim vector", ours, " ")
        for (k = 1; k <= 3; k++) {
            e = ours[k]
            per_bar = (gen != "" && ins[e] != "") ? sprintf("%.0f", (ins[e] - gen) / bars) : "n/a"
            printf "| %s | %.3f | %.3f | %s | %s | %d | %.2f%% | %.2f%% | %s |\n", name[e], med[e], cold[e], ratio(med[e]),
                per_bar, trades[e], ret[e], dd[e], load[e]
        }
        # backtestscore.com/benchmarks as published (run date 2026-10-01): wall time of the full backtest, median of 3
        # runs, 250 000 bars of its own synthetic-250k-seed42; name, ms, return (trades and drawdown: all four alike)
        n = split("NumPy/pandas (pandas 3.0.6, numpy 2.5.3):30:3.28|VectorBT 1.1.1 (its first run includes the numba JIT):1093:3.28|Backtesting.py 0.6.6:1666:3.27|Backtrader 1.9.78.123:44061:3.28", site, "|")
        for (k = 1; k <= n; k++) {
            split(site[k], row, ":")
            printf "| %s (backtestscore.com) | %.3f | n/a | %s | n/a | 3439 | %.2f%% | -18.07%% | n/a |\n", row[1], row[2], ratio(row[2]), row[3]
        }
        printf "\nvectorized kernel, medians of its two parts: signal %.3f ms + kernel %.3f ms\n", signal, kernel
    }' "$ALONE"

if [ "$status" != 0 ]; then
    echo "backtestscore: the bench exited $status: a parity check failed (its PARITY BROKEN lines above)" >&2
    exit "$status"
fi
