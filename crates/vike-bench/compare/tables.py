"""`compare/tables.py LINES.jsonl...`: the Performance page's tables in markdown, from the lines `compare/check.py`
passes: one table a data set and class (`vector`, the whole series at once; `event`, bar by bar), a row an engine and
variant, its lean pass (`engine,metrics`) and its full one (all four parts) in ms and in ns a bar, the full pass's own
stages where a vike engine reports them (`load_ms`, the bars read from the store or the datahub; `engine_ms`, the
engine over them), its first pass (the line's `first`: the biggest pass, over every bar, timed apart before the
repeats, so its JIT, library build and first touch of the bars' memory show here and in no other column), and its
instructions a bar where a line was counted. A line's pass `ms` is already the median of its repeats (`ms_runs`); a
value here is the median of the lines given for it. A failing line is left out and named under its table.
"""

import json
import os
import statistics
import sys
from collections import defaultdict

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import check  # noqa: E402

LEAN, FULL = "engine,metrics", "engine,metrics,block,list"
STAGES = ("load_ms", "engine_ms")


def cell(values, fmt):
    return fmt(statistics.median(values)) if values else "-"


def main(paths):
    if not paths:
        raise SystemExit(__doc__)
    ms, instr, bars, left_out = defaultdict(list), defaultdict(list), {}, defaultdict(list)
    stage = defaultdict(list)  # (row, "load_ms" | "engine_ms"): a vike engine's own stages, where it reports them
    first = defaultdict(list)  # (key, name): the line's first pass, ms
    for r, why in check.verdicts(check.rows_of(paths)):
        key = (r["dataset"], r["class"])
        if why is not None:
            left_out[key].append(f"{r['engine']}:{r['variant']} ({why})")
            continue
        bars[r["dataset"]] = r["bars"]
        if (r.get("first") or {}).get("ms") is not None:
            first[(key, f"{r['engine']}:{r['variant']}")].append(r["first"]["ms"])
        for p in r["passes"]:
            row = (key, f"{r['engine']}:{r['variant']}", p["parts"])
            if p.get("ms") is not None:
                ms[row].append(p["ms"])
            if p.get("instr") is not None:
                instr[row].append(p["instr_per_bar"])
            for field in STAGES:
                if p.get(field) is not None:
                    stage[(row, field)].append(p[field])
    for key in sorted({k for k, _, _ in ms} | set(left_out)):
        dataset, cls = key
        n = bars.get(dataset)
        names = sorted({name for k, name, _ in ms if k == key})
        counted = any(k == key for k, _, _ in instr)
        staged = any(row[0] == key for row, _ in stage)
        print(f"\n### {dataset}, {cls}" + (f" ({n} bars)" if n else ""))
        head = ["engine", "first pass ms", "lean ms", "lean ns/bar", "full ms", "full ns/bar"]
        head += ["full: load ms", "full: engine ms"] if staged else []
        head += ["lean instr/bar", "full instr/bar"] if counted else []
        print("| " + " | ".join(head) + " |\n|" + "---|" * len(head))
        for name in names:
            cols = [name, cell(first[(key, name)], lambda x: f"{x:.1f}")]
            for parts in (LEAN, FULL):
                v = ms[(key, name, parts)]
                cols += [cell(v, lambda x: f"{x:.1f}"), cell(v, lambda x: f"{x * 1e6 / n:.0f}")]
            if staged:
                cols += [cell(stage[((key, name, FULL), f)], lambda x: f"{x:.1f}") for f in STAGES]
            if counted:
                cols += [cell(instr[(key, name, parts)], lambda x: f"{x:.0f}") for parts in (LEAN, FULL)]
            print("| " + " | ".join(cols) + " |")
        for what in left_out[key]:
            print(f"\nleft out: {what}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
