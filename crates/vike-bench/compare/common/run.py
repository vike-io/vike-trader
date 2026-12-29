"""`compare/run.sh`: run the engines a caller NAMES on the data sets it names, and nothing else (`compare/README.md`).

usage: compare/run.sh                       the engines, their variants and classes, the data sets; runs nothing
       compare/run.sh --engines numpy,vike_direct:core --datasets 250k [--parts P] [--count] [--max N] [--data DIR]

`--engines` takes `name` (every variant of it) or `name:variant`; `--datasets` names of `datasets.toml`, whose CSVs
`--data` (or $VIKE_BENCH_DATA) holds, each checked against its sha256 first. The plan, every run of it, is printed
before anything runs; more than 5 runs needs `--max N` at least that big. A run is one engine process on one data set,
pinned on the idlest whole core (its sibling CPUs) this process may use, under the engine's timeout. `--count` counts
each pass's user-space instructions (`perf stat -e instructions:u`, $VIKE_BENCH_PERF, switched by the pass itself
through `--control` fifos; perf needs `sudo -n`), one process a pass, so a run of two passes is two runs. Each line an
engine prints, joined by the engine, variant, class, data set, date, CPU, niceness, load, commit, peak RSS and counts,
goes to stdout and to `--out` (default under the checkout's `tmp/bench/compare/`); `compare/check.py` then says which
lines may be published, and a line is committed into `compare/results/` by hand.
"""

import argparse
import datetime
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import tomllib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import bench  # noqa: E402

MAX_RUNS = 5


def engines():
    root, out = os.path.join(bench.COMPARE, "engines"), {}
    for name in sorted(os.listdir(root)):
        path = os.path.join(root, name, "engine.toml")
        if os.path.isfile(path):
            with open(path, "rb") as f:
                out[name] = tomllib.load(f) | {"dir": os.path.join(root, name)}
    return out


def datasets():
    with open(os.path.join(bench.COMPARE, "datasets.toml"), "rb") as f:
        return {d["name"]: d for d in tomllib.load(f)["dataset"]}


def listing(es, ds):
    print("engines (name:variant class):")
    for name, e in es.items():
        print("  " + "   ".join(f"{name}:{v} {c}" for v, c in e["variants"].items()))
    print("data sets:")
    for d in ds.values():
        print(f"  {d['name']}: {d['bars']} bars of {d['venue']}:{d['symbol']}:{d['interval']}, {d['file']}")
    print("\n" + __doc__.split("\n\n")[1])


def selected(text, es):
    out = []
    for item in text.split(","):
        name, _, variant = item.strip().partition(":")
        if name not in es:
            raise SystemExit(f"--engines: no engine {name} (of {', '.join(es)})")
        variants = es[name]["variants"]
        if variant and variant not in variants:
            raise SystemExit(f"--engines: {name} has no variant {variant} (of {', '.join(variants)})")
        out += [(name, v) for v in ([variant] if variant else variants)]
    return out


def cpu_list(text):
    out = set()
    for part in text.strip().split(","):
        a, _, b = part.partition("-")
        out |= set(range(int(a), int(b or a) + 1))
    return out


def idle_core():
    """The CPUs of the idlest whole core (every sibling) this process may use, by 3 s of `/proc/stat`."""
    allowed = os.sched_getaffinity(0)
    cores = set()
    for cpu in allowed:
        with open(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list") as f:
            siblings = frozenset(cpu_list(f.read()))
        if siblings <= allowed:
            cores.add(siblings)
    if not cores:
        raise SystemExit("no whole core among the CPUs this process may use")

    def ticks():
        out = {}
        with open("/proc/stat") as f:
            for line in f:
                m = re.match(r"cpu(\d+) (.*)", line)
                if m:
                    v = [int(x) for x in m.group(2).split()[:8]]
                    out[int(m.group(1))] = (v[3] + v[4], sum(v))  # idle + iowait, all
        return out

    a = ticks()
    time.sleep(3)
    b = ticks()
    idle = {c: (b[c][0] - a[c][0]) / max(1, b[c][1] - a[c][1]) for c in b}
    return sorted(max(cores, key=lambda core: sum(idle[c] for c in core)))


def checked_csv(d, data_dir):
    path = os.path.join(data_dir, d["file"])
    with open(path, "rb") as f:
        got = hashlib.sha256(f.read()).hexdigest()
    if got != d["sha256"]:
        raise SystemExit(f"{path}: sha256 {got}, not the {d['sha256']} of data set {d['name']}")
    return path


def commit():
    head = subprocess.run(["git", "-C", bench.COMPARE, "rev-parse", "HEAD"], stdout=subprocess.PIPE, text=True)
    dirty = subprocess.run(["git", "-C", bench.COMPARE, "status", "--porcelain", "--", "."], stdout=subprocess.PIPE,
                           text=True)
    return head.stdout.strip() + ("+dirty" if dirty.stdout.strip() else "")


def cpu_model():
    with open("/proc/cpuinfo") as f:
        return next((line.split(":", 1)[1].strip() for line in f if line.startswith("model name")), None)


def one(run, es, ds, csvs, env, count):
    """One run: the engine's process pinned, its line joined by what the runner knows."""
    name, variant, dataset, parts = run
    e, d = es[name], ds[dataset]
    cmd = [sys.executable if w == "{python}" else w for w in e["command"]]
    cmd += ["--csv", csvs[dataset], "--variant", variant, "--series", f"{d['venue']}:{d['symbol']}:{d['interval']}",
            "--from", str(d["from"]), "--to", str(d["to"])] + (["--parts", parts] if parts else [])
    core = idle_core()
    load = open("/proc/loadavg").read().split()[:3]
    with tempfile.TemporaryDirectory() as tmp:
        cmd = ["timeout", "-k", "10", str(e["timeout_s"])] + cmd  # the engine's own, so it runs as the caller
        perf_out = os.path.join(tmp, "perf.csv")
        if count:
            ctl, ack = os.path.join(tmp, "ctl"), os.path.join(tmp, "ack")
            os.mkfifo(ctl)
            os.mkfifo(ack)
            cmd = ["sudo", "-n", "-E", os.environ.get("VIKE_BENCH_PERF", "perf"), "stat", "-e", "instructions:u",
                   "-x,", "-D", "-1", "--control", f"fifo:{ctl},{ack}", "-o", perf_out, "--",
                   "sudo", "-n", "-E", "-u", f"#{os.getuid()}", "--"] + cmd + ["--count-ctl", ctl, "--count-ack", ack]
        out_path = os.path.join(tmp, "stdout")
        t0 = time.monotonic()
        with open(out_path, "w") as out:
            p = subprocess.Popen(["taskset", "-c", ",".join(map(str, core))] + cmd, cwd=e["dir"], env=env, stdout=out)
            _, status, usage = os.wait4(p.pid, 0)
            p.returncode = os.waitstatus_to_exitcode(status)
        wall = time.monotonic() - t0
        with open(out_path) as f:
            printed = [x for x in f.read().splitlines() if x.startswith("{")]
        instr = None
        if count and os.path.exists(perf_out):
            for row in open(perf_out):
                cols = row.strip().split(",")
                if len(cols) > 2 and cols[2].startswith("instructions") and cols[0].isdigit():
                    instr = int(cols[0])
    line = {"engine": name, "variant": variant, "class": e["variants"][variant], "dataset": dataset,
            "date": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"), "cpu": cpu_model(),
            "cpus": core, "nice": os.nice(0), "load": load, "commit": COMMIT, "wall_s": round(wall, 3),
            "peak_mb": round(usage.ru_maxrss / 1024, 1)}
    if p.returncode or not printed:
        return line | {"error": f"exit {p.returncode}" + ("" if printed else ", no line printed")}
    line |= json.loads(printed[-1])
    if count:
        if len(line["passes"]) != 1 or instr is None:
            return line | {"error": f"count: {len(line['passes'])} passes, instructions {instr}"}
        line["passes"][0] |= {"instr": instr, "instr_per_bar": instr / line["bars"]}
    return line


def main():
    es, ds = engines(), datasets()
    if len(sys.argv) == 1:
        return listing(es, ds)
    p = argparse.ArgumentParser(prog="compare/run.sh")
    p.add_argument("--engines", required=True)
    p.add_argument("--datasets", required=True)
    p.add_argument("--parts")
    p.add_argument("--count", action="store_true")
    p.add_argument("--max", type=int, default=MAX_RUNS)
    p.add_argument("--data", default=os.environ.get("VIKE_BENCH_DATA"))
    p.add_argument("--out")
    args = p.parse_args()
    picked = selected(args.engines, es)
    names = [n.strip() for n in args.datasets.split(",")]
    if missing := [n for n in names if n not in ds]:
        raise SystemExit(f"--datasets: no data set {', '.join(missing)} (of {', '.join(ds)})")
    if args.parts:
        bench.parts_of(args.parts)
    # counted, every pass is its own process: perf's count is the process's sum of every switched-on stretch
    passes = [args.parts] if args.parts else list(bench.DEFAULT_PASSES) if args.count else [None]
    plan = [(n, v, d, parts) for d in names for n, v in picked for parts in passes]
    print(f"plan: {len(plan)} runs{', counted' if args.count else ''}")
    for i, (n, v, d, parts) in enumerate(plan, 1):
        print(f"  {i}. {n}:{v} on {d}, passes {parts or ' + '.join(bench.DEFAULT_PASSES)}")
    if len(plan) > args.max:
        raise SystemExit(f"{len(plan)} runs, more than {args.max}: pass --max {len(plan)} to run them all")
    if not args.data:
        raise SystemExit("--data DIR (or $VIKE_BENCH_DATA): the folder holding the data sets' CSVs")
    if os.nice(0):
        print(f"warning: niceness {os.nice(0)}, a timed run wants 0 (a lane: LANE_NICE=0 LANE_SLICE=)", file=sys.stderr)
    csvs = {d: checked_csv(ds[d], args.data) for d in names}
    env = dict(os.environ)
    for name in dict.fromkeys(n for n, _, _, _ in plan):  # each engine's `prepare` once, untimed and unpinned
        e = es[name]
        if "prepare" in e:
            done = subprocess.run(e["prepare"], cwd=e["dir"], env=env, stdout=subprocess.PIPE, text=True)
            lines = done.stdout.strip().splitlines()
            if done.returncode or not lines:
                raise SystemExit(f"{name}: prepare exited {done.returncode}")
            env[e["prepared_env"]] = lines[-1]
    out = args.out or os.path.join(bench.SCRATCH, f"results-{datetime.datetime.now():%Y%m%d-%H%M%S}.jsonl")
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    failed = 0
    for run in plan:
        line = one(run, es, ds, csvs, env, args.count)
        failed += "error" in line
        print(json.dumps(line), flush=True)
        with open(out, "a") as f:
            f.write(json.dumps(line) + "\n")
    print(f"{len(plan)} lines, {failed} failed, in {out}; next: compare/check.py {out}", file=sys.stderr)
    return 1 if failed else 0


COMMIT = commit()

if __name__ == "__main__":
    sys.exit(main())
