"""`compare/`'s `vike_cli` engine: vike as a user runs it on their own server, `vike-trader backtest run --local
--profile FILE --json` from the installed project `$VIKE_PROJECT`, the profile `compare/profiles/sma.toml` over the
datahub's bars of the data set's series (the bars its CSV holds; `compare/check.py` proves they trade the same). Each
pass is one call, timed from outside: the CLI's start, its datahub read, the run in its sandboxed child, the report and
its printing. The CLI always builds the report, so every pass holds `metrics`. The first call (the line's `first`,
`common/bench.py`'s `main`) has the strategy builder build the file's library where none is built yet, as a user's
first run does.

usage: compare/run.sh --engines vike_cli:core,vike_cli:vector (the contract's arguments: `compare/README.md`)
"""

import json
import os
import subprocess
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))), "common"))
import bench  # noqa: E402

PROJECT = bench.vike_project()
CLI = os.path.join(PROJECT, "bin", "vike-trader")


def run(df, ctx, parts):
    venue, symbol, _ = ctx.args.series.split(":")
    ms = bench.ms_of(df)
    name = f"{ctx.variant}_{len(df)}_{bench.name_of(parts).replace(',', '-')}"
    os.makedirs(bench.SCRATCH, exist_ok=True)
    path = os.path.join(bench.SCRATCH, f"vike_cli_{name}.toml")
    with open(path, "w", encoding="utf-8") as f:
        f.write(bench.profile(f"vike_cli {name}", ctx.variant, parts, venue, symbol, int(ms[0]), int(ms[-1])))
    out = subprocess.run([CLI, "backtest", "run", "--local", "--profile", path, "--json"], cwd=PROJECT,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if out.returncode:
        raise SystemExit(f"vike-trader exited {out.returncode}: {out.stderr[-2000:]}")

    def report():
        try:
            doc = json.loads(out.stdout)
        except json.JSONDecodeError:
            raise SystemExit(f"vike-trader printed no report: {out.stdout[:800]}")
        return doc.get("report", doc)

    return lambda: bench.vike_fills(report(), df), lambda: float(report()["final_equity"])


def versions():
    return {"vike-trader": subprocess.run([CLI, "--version"], stdout=subprocess.PIPE, text=True).stdout.strip()}


if __name__ == "__main__":
    bench.main(run, can=lambda parts: "metrics" in parts, versions_of=versions)
