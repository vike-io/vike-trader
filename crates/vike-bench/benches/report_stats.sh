#!/usr/bin/env bash
# The measurement of `crates/vike-bench/benches/report_stats.rs` (its module doc), on a Linux lane with perf under
# `sudo -n`, from the repository root:
#
#   bash crates/vike-bench/benches/report_stats.sh                 # every mode on 250 000 points, 3 000 trades
#   bash crates/vike-bench/benches/report_stats.sh 1000000 12000   # its sizes
#   MODES="report k_ratio" bash crates/vike-bench/benches/report_stats.sh
#
# Every run is one process on ONE CPU (`CPU=<n>`, default the first of this process's own set), via `taskset` on that
# process alone, as `crates/vike-bench/benches/core_stepper.sh` runs its rows. Per mode: three runs of one call each
# under `perf stat -e instructions:u,page-faults:u`, their median less the median of three `gen` runs (the record
# alone), then one run of `REPS` (default 9) more calls for the warm time. Prints one table row a mode: the net
# instructions, instructions per point, the net page faults, the first call's ms (the median of the three), the
# fastest warm call's ms and the answer's hash. Writes only under the gitignored `tmp/`.
set -euo pipefail

PERF=${PERF:-$(ls /usr/lib/linux-tools/*/perf 2>/dev/null | sort -V | tail -n 1)}
[ -x "$PERF" ] || { echo "report_stats: no perf under /usr/lib/linux-tools/*/perf; set PERF=" >&2; exit 2; }
ME=$(id -un)
points=${1:-250000}
trades=${2:-3000}
cpu=${CPU:-$(awk '/^Cpus_allowed_list/ {print $2}' /proc/self/status | sed 's/[-,].*//')}
mkdir -p tmp
bin=$(cargo bench -p vike-bench --bench report_stats --no-run --message-format=json \
    | jq -r 'select(.reason == "compiler-artifact" and .target.name == "report_stats" and .executable != null) | .executable')
modes=${MODES:-$("$bin" modes)}

field() { sed -n "s/.* $1=\([^ ]*\).*/\1/p"; }
median() { sort -n | sed -n 2p; }

# One call of mode `$1` under perf stat on `$cpu`: prints "<instructions> <page faults> <the bench's line>".
stat_run() {
    local out="tmp/report-stats-stat.csv" line
    line=$(sudo -n "$PERF" stat -x, -e instructions:u,page-faults:u -o "$out" -- \
        runuser -u "$ME" -- taskset -c "$cpu" "$bin" "$1" "$points" "$trades")
    echo "$(awk -F, '/instructions/ {print $1}' "$out") $(awk -F, '/page-faults/ {print $1}' "$out") $line"
    rm -f "$out"
}

echo "== $points points, $trades trades on CPU $cpu, load: $(cut -d' ' -f1-3 /proc/loadavg)"
echo "| mode | instructions (net) | instr./point | page faults (net) | first call, ms | warm call, ms | hash |"
echo "|---|---|---|---|---|---|---|"
gen_ins=0
gen_faults=0
for mode in $modes; do
    runs=$(for _ in 1 2 3; do stat_run "$mode"; done)
    ins=$(echo "$runs" | cut -d' ' -f1 | median)
    faults=$(echo "$runs" | cut -d' ' -f2 | median)
    if [ "$mode" = gen ]; then
        gen_ins=$ins
        gen_faults=$faults
        echo "| gen | $ins (gross) | | $faults (gross) | | | |"
        continue
    fi
    first=$(echo "$runs" | field ns | median)
    line=$(taskset -c "$cpu" "$bin" "$mode" "$points" "$trades" "${REPS:-9}")
    awk -v mode="$mode" -v ins="$((ins - gen_ins))" -v faults="$((faults - gen_faults))" -v points="$points" \
        -v first="$first" -v warm="$(echo "$line" | field ns_warm)" -v hash="$(echo "$line" | field hash)" \
        'BEGIN { printf "| %s | %d | %.1f | %d | %.3f | %.3f | %s |\n", mode, ins, ins / points, faults, first / 1e6, warm / 1e6, hash }'
done
