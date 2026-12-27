#!/usr/bin/env bash
# The driver of `order_dispatch_cost.rs` (its module doc says what one run sends): per command of each verb, the
# instructions every thread executed (callgrind) and the heap blocks allocated (DHAT), as the difference of the
# verb's two runs (`<verb>_500`, `<verb>_2500`) over the difference of their sizes, so what a run does once cancels.
# From the repository root, on a Linux lane:
#
#   VALGRIND=<valgrind> VALGRIND_LIB=<its libexec> bash crates/vike-gatewayhub/tests/trade/order_dispatch_cost.sh
#
# `VERBS` ("submit cancel modify") picks the verbs. An A/B is this script run on each of the two revisions, the
# harness present in both. Writes only under the gitignored `tmp/`.
set -euo pipefail

VALGRIND=${VALGRIND:-valgrind}
VERBS=${VERBS:-"submit cancel modify"}
N1=500
N2=2500
out=tmp/order-dispatch-cost
mkdir -p "$out"

bin=$(cargo test -p vike-gatewayhub --release --test trade --no-run --message-format=json 2>/dev/null |
  sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -n 1)
[ -x "$bin" ] || { echo "order_dispatch_cost: no test binary was built" >&2; exit 2; }

# One run of `tool` over the test `verb`_`n`; prints its total (instructions, or blocks allocated).
measure() {
  local tool=$1 verb=$2 n=$3
  local f="$out/$tool-$verb-$n"
  local args=(--ignored --exact "order_dispatch_cost::${verb}_${n}" --test-threads=1)
  case $tool in
    callgrind)
      "$VALGRIND" --tool=callgrind --callgrind-out-file="$f.out" "$bin" "${args[@]}" >"$f.log" 2>&1 ||
        { tail -n 30 "$f.log" >&2; return 1; }
      grep -q '1 passed' "$f.log" || { tail -n 30 "$f.log" >&2; return 1; }
      awk '/^(summary|totals):/ { print $2; exit }' "$f.out"
      ;;
    dhat)
      "$VALGRIND" --tool=dhat --dhat-out-file="$f.json" "$bin" "${args[@]}" >"$f.log" 2>&1 ||
        { tail -n 30 "$f.log" >&2; return 1; }
      grep -q '1 passed' "$f.log" || { tail -n 30 "$f.log" >&2; return 1; }
      sed -n 's/.*Total: *[0-9,]* bytes in \([0-9,]*\) blocks.*/\1/p' "$f.log" | tr -d , | head -n 1
      ;;
  esac
}

echo "ORDER-COST binary $bin, sizes $N1 and $N2, at $(git rev-parse --short HEAD)"
for verb in $VERBS; do
  for tool in callgrind dhat; do
    a=$(measure "$tool" "$verb" "$N1")
    b=$(measure "$tool" "$verb" "$N2")
    per=$(awk -v a="$a" -v b="$b" -v n=$((N2 - N1)) 'BEGIN { printf "%.1f", (b - a) / n }')
    unit=$([ "$tool" = callgrind ] && echo instructions || echo allocations)
    echo "ORDER-COST $verb: $per $unit per command ($tool: $a at $N1, $b at $N2)"
  done
done
