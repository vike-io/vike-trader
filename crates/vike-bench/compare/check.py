"""`compare/check.py LINES.jsonl...`: which lines of `compare/run.sh` may be published. A line with fills passes when it
ran (no `error`) and traded exactly as vike_direct's core on the same data set: the same closed trades and the same
fills hash (every fill's bar, side, size and price, a reversal as one). A line without fills (a pass with no trade
list, as a counted lean pass) passes when it ran to the same trades and the same final equity as a passing line of the
same engine, variant and data set. One verdict a line; exit 1 when any line fails.
"""

import json
import sys


def rows_of(paths):
    out = []
    for path in paths:
        with open(path) as f:
            out += [json.loads(x) for x in f if x.strip()]
    return out


def verdicts(rows):
    """Each row with None (it passes) or why it does not."""
    ref = {}
    for r in rows:
        if (r["engine"], r["variant"]) == ("vike_direct", "core") and "error" not in r and r.get("fills_hash"):
            ref.setdefault(r["dataset"], r)
    judged = []
    for r in rows:
        base = ref.get(r["dataset"])
        if "error" in r:
            why = r["error"]
        elif base is None:
            why = "no vike_direct:core line with fills on this data set"
        elif r.get("fills_hash") is None:
            why = "no fills, and no passing line of its engine with them"  # judged below
        elif (r["trades"], r["fills_hash"]) != (base["trades"], base["fills_hash"]):
            why = f"traded otherwise: {r['trades']} trades, fills {r['fills_hash']}; vike_direct:core " \
                  f"{base['trades']}, {base['fills_hash']}"
        else:
            why = None
        judged.append([r, why])
    passed = {(r["engine"], r["variant"], r["dataset"]): r for r, why in judged if why is None}
    for j in judged:
        r, why = j
        same = passed.get((r["engine"], r["variant"], r["dataset"]))
        if r.get("fills_hash") is None and "error" not in r and same is not None:
            j[1] = None if (r["trades"], r["final_equity"]) == (same["trades"], same["final_equity"]) else \
                f"traded otherwise than its own line with fills: {r['trades']} trades to {r['final_equity']}"
    return judged


def main(paths):
    if not paths:
        raise SystemExit(__doc__)
    failed = 0
    for r, why in verdicts(rows_of(paths)):
        parts = " + ".join(p["parts"] for p in r.get("passes", []))
        print(f"{'ok  ' if why is None else 'FAIL'} {r['dataset']} {r['engine']}:{r['variant']} [{parts}]"
              + ("" if why is None else f": {why}"))
        failed += why is not None
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
