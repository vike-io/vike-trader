#!/usr/bin/env bash
# The measurement of `crates/vike-bench/benches/core_route.rs` (its module doc), on a Linux lane with perf under
# `sudo -n`, from the repository root:
#
#   bash crates/vike-bench/benches/core_route.sh stat 250000 [CSV]    # `hash` twice, then gen, noblock, run x3 interleaved
#   bash crates/vike-bench/benches/core_route.sh prof 250000 [CSV]    # a run's instructions by function, net of `gen`
#   bash crates/vike-bench/benches/core_route.sh lines 250000 [CSV]   # a run's instructions by inlined function and source line
#   bash crates/vike-bench/benches/core_route.sh faults 250000 [CSV]  # a run's page faults by inlined function and source line
#
# Every run is one process on ONE CPU (`CPU=<n>`, else the quietest below 12 of this process's own set over 2 s), as
# `crates/vike-bench/benches/core_stepper.sh` runs its own. `stat` prints each run's user instructions, page faults, CPU
# milliseconds (user and kernel) and line, then the means net of `gen` per bar (the milliseconds: the best run's).
# `prof` samples `instructions:u` over `RUNS` runs (default 8) of `MODE` (default `run`) and of `gen`, run `r` every
# `PERIOD + 7919 r` instructions (default 1000003: a shorter period is throttled by the kernel and loses samples; one
# period for every run would take the same samples each time, the program being deterministic), and prints each
# function's instructions in the one less its instructions in the other, the `TOP` (default 80) largest. A function
# inlined into its caller counts as the caller there, so `lines` and `faults` build the bench with line tables
# (`CARGO_PROFILE_BENCH_DEBUG=line-tables-only`, a second build; `lines` prints one counted run to hold against
# `stat`'s) and name every sample by its chain of inlined functions (`addr2line -i`), address randomization off:
# `lines` the instruction samples of `RUNS` runs of `MODE` (a sample the kernel takes late, after a page fault, has
# the kernel's address and is listed apart), `faults` every page fault of one run by the innermost six frames of its
# call chain (`--call-graph dwarf`) inside the bench. Each prints the `TOP` chains of this workspace's functions, then
# the `TOP` source lines of the innermost one, and keeps every sample's whole chain in `tmp/core-route-chains.tsv`.
# Needs gawk. Writes only under the gitignored `tmp/`.
set -euo pipefail
RUNS=${RUNS:-8}
PERIOD=${PERIOD:-1000003}
MODE=${MODE:-run}
TOP=${TOP:-80}

PERF=${PERF:-$(ls /usr/lib/linux-tools/*/perf 2>/dev/null | sort -V | tail -n 1)}
[ -x "$PERF" ] || { echo "core_route: no perf under /usr/lib/linux-tools/*/perf; set PERF=" >&2; exit 2; }
ME=$(id -un)
mode=${1:?usage: core_route.sh stat|prof|lines|faults BARS [CSV]}
bars=${2:?usage: core_route.sh stat|prof|lines|faults BARS [CSV]}
csv=${3:-}
mkdir -p tmp
case "$mode" in lines | faults) export CARGO_PROFILE_BENCH_DEBUG=line-tables-only ;; esac
bin=$(cargo bench -p vike-bench --bench core_route --no-run --message-format=json \
    | jq -r 'select(.reason == "compiler-artifact" and .target.name == "core_route" and .executable != null) | .executable')
# where the bench's code sits with address randomization off: a position-independent executable loads here
base=0
if readelf -h "$bin" | grep -q 'Type:.*DYN'; then base=0x555555554000; fi

# the CPU below 12 of this process's set with the most idle time over 2 s
quiet_cpu() {
    local allowed a b
    allowed=$(awk '/^Cpus_allowed_list/ {print $2}' /proc/self/status)
    a=$(grep '^cpu[0-9]' /proc/stat)
    sleep 2
    b=$(grep '^cpu[0-9]' /proc/stat)
    paste <(echo "$a") <(echo "$b") | awk -v allowed="$allowed" '
        BEGIN { n = split(allowed, parts, ","); for (i = 1; i <= n; i++) { m = split(parts[i], r, "-");
                lo = r[1]; hi = (m == 2 ? r[2] : r[1]); for (c = lo; c <= hi; c++) ok[c] = 1 } }
        { cpu = substr($1, 4) + 0; if (cpu in ok && cpu < 12) print ($(5 + 11) + $(6 + 11)) - ($5 + $6), cpu }' \
        | sort -k1,1nr -k2,2n | awk 'NR == 1 { print $2 }'
}
cpu=${CPU:-$(quiet_cpu)}
echo "== $mode, $bars bars${csv:+ of $csv} on CPU $cpu, load: $(cut -d' ' -f1-3 /proc/loadavg)"

# One run of `$bin $1 $bars [$csv]` under perf stat: prints "<instructions:u> <page-faults> <task-clock ms> <the bench's line>".
stat_run() {
    local line
    line=$(sudo -n "$PERF" stat -x, -e instructions:u,page-faults,task-clock -o tmp/core-route-stat.csv -- runuser -u "$ME" -- taskset -c "$cpu" "$bin" "$1" "$bars" ${csv:+"$csv"})
    echo "$(awk -F, '/instructions/ {print $1}' tmp/core-route-stat.csv) $(awk -F, '/page-faults/ {print $1}' tmp/core-route-stat.csv) $(awk -F, '/task-clock/ {print $1}' tmp/core-route-stat.csv) $line"
}

# `RUNS` runs of `$bin $1` sampled on `instructions:u`, each at its own period: "<period>\t<function>" a sample (an
# unknown function with its file). v0-mangled names: perf does not demangle them, binutils' c++filt does.
sampled() {
    local r p
    for r in $(seq "$RUNS"); do
        p=$((PERIOD + 7919 * r))
        sudo -n "$PERF" record -q -e instructions:u -c "$p" -o tmp/core-route.data -- runuser -u "$ME" -- taskset -c "$cpu" "$bin" "$1" "$bars" ${csv:+"$csv"} > /dev/null
        sudo -n "$PERF" script -i tmp/core-route.data -F ip,sym,dso | sed -E "s/^ *[0-9a-f]+ +/$p\t/; /^[0-9]+\t\[unknown\]/!s/ \([^()]*\)$//"
    done | c++filt
}

# stdin: "<weight> <address> [<address> ...]" a sample: its frames inside the bench, the innermost first, each an
# address in the bench's file. Writes tmp/core-route-chains.tsv: "<weight>\t<function> @ <file:line> < <the one it is
# inlined into, or that called it> @ ..." a sample, the innermost function first. (`addr2line -i` names an inlined
# chain's innermost function by the function the linker kept; its file and line are the innermost's own.)
chains() {
    cat > tmp/core-route-samples.txt
    awk '{ for (i = 2; i <= NF; i++) print $i }' tmp/core-route-samples.txt | sort -u > tmp/core-route-addr.txt
    addr2line -e "$bin" -a -i -f < tmp/core-route-addr.txt | c++filt | awk '
        function flush() { if (addr != "") printf "%s\t%s\n", addr, chain }
        /^0x[0-9a-f]+$/ { flush(); addr = $0; sub(/^0x0*/, "", addr); chain = ""; fn = ""; next }
        fn == "" { fn = $0; next }
        { sub(/^.*\/crates\//, "crates/"); sub(/^\/rustc\/[0-9a-f]+\//, ""); sub(/ \(discriminator [0-9]+\)$/, "")
          chain = chain (chain == "" ? "" : " < ") fn " @ " $0; fn = "" }
        END { flush() }' | sed -E 's/\[[0-9a-f]{16}\]//g' > tmp/core-route-addr.tsv
    awk -F'\t' 'FNR == NR { chain[$1] = $2; next }
        { n = split($0, f, " "); out = ""; for (i = 2; i <= n; i++) out = out (out == "" ? "" : " < ") chain[f[i]]
          printf "%s\t%s\n", f[1], out }' tmp/core-route-addr.tsv tmp/core-route-samples.txt > tmp/core-route-chains.tsv
}

# tmp/core-route-chains.tsv twice: by the innermost four of this workspace's functions (a frame whose file is under
# `crates/`), then by the innermost one's source line; a sample with none, by its outermost function. `$1` divides a
# weight (the runs sampled), `$2` is `instructions` (printed in millions and per bar) or `faults` (printed as counted).
views() {
    local by
    for by in chain line; do
        echo "-- $MODE, $2 by $by"
        awk -F'\t' -v by="$by" '
            { n = split($2, frame, " < "); key = ""; line = ""; kept = 0
              for (i = 1; i <= n; i++) { split(frame[i], p, " @ "); if (p[2] !~ /^crates\//) continue
                  name = p[1]; if (name !~ /^</) sub(/<.*$/, "", name)
                  if (line == "") line = p[2] "  " name
                  if (kept++ < 4) key = key (key == "" ? "" : " < ") name }
              if (line == "") { split(frame[n], p, " @ "); key = line = "(none of ours) " p[1] }
              sum[by == "chain" ? key : line] += $1 }
            END { for (k in sum) printf "%.0f\t%s\n", sum[k], k }' tmp/core-route-chains.tsv | sort -rn \
            | awk -F'\t' -v div="$1" -v unit="$2" -v bars="$bars" -v top="$TOP" '
                { total += $1 }
                NR <= top { if (unit == "instructions") printf "%7.2f M %6.1f/bar  %s\n", $1 / div / 1e6, $1 / div / bars, substr($2, 1, 230)
                            else printf "%7d  %s\n", $1 / div, substr($2, 1, 230) }
                END { if (unit == "instructions") printf "%7.2f M %6.1f/bar  in all inside the bench\n", total / div / 1e6, total / div / bars
                      else printf "%7d  in all inside the bench\n", total / div }'
    done
}

case "$mode" in
stat)
    for r in 1 2; do taskset -c "$cpu" "$bin" hash "$bars" ${csv:+"$csv"}; done
    rows=""
    for r in 1 2 3; do
        for m in gen noblock run; do
            res=$(stat_run "$m")
            echo "run $r $m: $res"
            rows="$rows$m $res
"
        done
    done
    printf '%s' "$rows" | awk -v bars="$bars" '
        { n[$1]++; ins[$1] += $2; pf[$1] += $3; if (!($1 in ms) || $4 < ms[$1]) ms[$1] = $4
          if (match($0, /wall_ms=[0-9.]+/)) { w = substr($0, RSTART + 8, RLENGTH - 8) + 0; if (!($1 in wall) || w < wall[$1]) wall[$1] = w } }
        END {
            gen = ins["gen"] / n["gen"]
            printf "| mode | instructions (net of gen, mean) | instr./bar | page faults (net) | CPU ms (net, best) | wall best, ms |\n|---|---|---|---|---|---|\n"
            split("noblock run", modes, " ")
            for (k = 1; k <= 2; k++) { m = modes[k]
                printf "| %s | %.1f M | %.0f | %.0f | %.1f | %.1f |\n", m, (ins[m] / n[m] - gen) / 1e6, (ins[m] / n[m] - gen) / bars,
                    pf[m] / n[m] - pf["gen"] / n["gen"], ms[m] - ms["gen"], wall[m] }
            printf "the closed-trade block (run less noblock): %.1f M instructions, %.0f a bar, %.0f page faults, %.1f CPU ms\n",
                (ins["run"] / n["run"] - ins["noblock"] / n["noblock"]) / 1e6, (ins["run"] / n["run"] - ins["noblock"] / n["noblock"]) / bars,
                pf["run"] / n["run"] - pf["noblock"] / n["noblock"], ms["run"] - ms["noblock"]
        }'
    ;;
prof)
    sampled gen > tmp/core-route-gen.txt
    sampled "$MODE" > tmp/core-route-run.txt
    awk -F'\t' '{ if (FNR == NR) gen[$2] += $1; else run[$2] += $1 }
         END { for (s in run) printf "%.0f\t%s\n", run[s] - gen[s], s }' tmp/core-route-gen.txt tmp/core-route-run.txt | sort -rn \
        | awk -F'\t' -v bars="$bars" -v runs="$RUNS" -v top="$TOP" -v mode="$MODE" '
            { total += $1; row[NR] = $0 }
            END { printf "%s less gen: %.1f M instructions a run, %.0f a bar (the functions a run samples)\n", mode,
                      total / runs / 1e6, total / runs / bars
                  for (i = 1; i <= NR && i <= top; i++) { split(row[i], p, "\t")
                      printf "%7.2f M %6.1f/bar  %s\n", p[1] / runs / 1e6, p[1] / runs / bars, substr(p[2], 1, 190) } }'
    ;;
lines)
    echo "one counted run, to hold against stat: $(stat_run "$MODE")"
    for r in $(seq "$RUNS"); do
        p=$((PERIOD + 7919 * r))
        sudo -n "$PERF" record -q -e instructions:u -c "$p" -o tmp/core-route.data -- runuser -u "$ME" -- setarch "$(uname -m)" -R taskset -c "$cpu" "$bin" "$MODE" "$bars" ${csv:+"$csv"} > /dev/null
        sudo -n "$PERF" script --no-inline -i tmp/core-route.data -F ip,dso | gawk -v p="$p" -v base="$base" -v own="/$(basename "$bin"))" '
            index($0, own) { printf "%s %x\n", p, strtonum("0x" $1) - strtonum(base); next }
            { other[substr($1, 1, length($1) - 6) "...... " $2] += p }
            END { for (o in other) printf "%.0f\t%s\n", other[o], o > "/dev/stderr" }'
    done 2> tmp/core-route-other.txt | chains
    views "$RUNS" instructions
    echo "-- $MODE, instructions outside the bench by address and file"
    awk -F'\t' '{ sum[$2] += $1 } END { for (o in sum) printf "%.0f\t%s\n", sum[o], o }' tmp/core-route-other.txt | sort -rn | head -n 12 \
        | awk -F'\t' -v runs="$RUNS" -v bars="$bars" '{ printf "%7.2f M %6.1f/bar  %s\n", $1 / runs / 1e6, $1 / runs / bars, $2 }'
    ;;
faults)
    # the bench's own CPU alone and a kilobyte of stack a fault, so one 32 MB buffer holds a run's faults whole (a
    # larger buffer is refused, a smaller one loses nine faults in ten)
    sudo -n "$PERF" record -C "$cpu" -e page-faults -c 1 --call-graph dwarf,1024 -m 32M -o tmp/core-route.data -- runuser -u "$ME" -- setarch "$(uname -m)" -R taskset -c "$cpu" "$bin" "$MODE" "$bars" ${csv:+"$csv"} > /dev/null
    sudo -n "$PERF" script --no-inline -i tmp/core-route.data -F ip,sym,dso | gawk -v base="$base" -v own="/$(basename "$bin"))" '
        function flush() { if (frames > 0) { if (line != "") print 1 line; else outside++ } frames = 0; kept = 0; line = "" }
        NF == 0 { flush(); next }
        { frames++; if (index($0, own) && kept++ < 6) line = line sprintf(" %x", strtonum("0x" $1) - strtonum(base) - (frames > 1)) }
        END { flush(); printf "%d page faults with no frame inside the bench\n", outside > "/dev/stderr" }' | chains
    views 1 faults
    ;;
*)
    echo "core_route: no mode $mode (stat, prof, lines, faults)" >&2
    exit 2
    ;;
esac
rm -f tmp/core-route.data tmp/core-route-stat.csv tmp/core-route-gen.txt tmp/core-route-run.txt tmp/core-route-addr.txt tmp/core-route-addr.tsv \
    tmp/core-route-samples.txt tmp/core-route-other.txt
