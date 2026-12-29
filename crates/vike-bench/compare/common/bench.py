"""The contract every engine of `compare/` keeps (`compare/README.md`), for the engines written in Python: the
arguments `compare/run.sh` hands an engine, the bars of a data set's CSV, the passes and their parts, the switch of a
run under `perf stat --control`, the fills hash, and the ONE JSON line out. The size of an order and the starting cash
are the profile's (`compare/profiles/sma.toml`), the one every engine of the test runs.

An engine's `run.py` calls `main(run, can)`: `run(df, ctx, parts)` runs the engine over the bars `df` doing the parts
`parts` names (a frozenset of `PARTS`) and returns `(fills_of, equity)` or `(fills_of, equity, extra)`: `equity` the
curve, one point a bar, or the final equity; `fills_of()` lists the fills as `(bar, side +1/-1, size, price)` (None
when the pass made no list) and is called AFTER the timer, a check and not the engine's work; `extra`, a dict, joins
the pass's line (an engine's own clocks). `equity` and `extra` may be functions, called after the timer too (an
answer the engine parses). `can(parts)` says whether the engine can do a pass of exactly those parts.
"""

import argparse
import hashlib
import importlib.metadata
import json
import os
import platform
import re
import statistics
import struct
import time

import pandas as pd

PARTS = ("engine", "metrics", "block", "list")
# The passes of a run that names none: the lean one (the equity curve and its metrics) and the full one.
DEFAULT_PASSES = ("engine,metrics", "engine,metrics,block,list")
# How many times each pass is timed, in turn with the others after the first pass; a pass's `ms` is their median.
REPEATS = 5
COMPARE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TEMPLATE = open(os.path.join(COMPARE, "profiles", "sma.toml"), encoding="utf-8").read()
STRATEGY = os.path.join(COMPARE, "strategies", "trend", "sma_10_50_long_short.rs")
# the checkout's gitignored scratch root (the repo's `/tmp/`): profiles the vike engines write, the runner's lines
SCRATCH = os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(COMPARE))), "tmp", "bench", "compare")
SIZE = float(re.search(r"order_units\s*=\s*([0-9.]+)", TEMPLATE).group(1))
CASH = float(re.search(r"initial_capital\s*=\s*([0-9.]+)", TEMPLATE).group(1))
FAST, SLOW = 10, 50  # the file's (`STRATEGY`)


class Ctx:
    """What a pass knows besides its bars: the arguments, the bars' interval and how many of them a year."""

    def __init__(self, args, df):
        self.args = args
        self.variant = args.variant
        self.freq = df.index[1] - df.index[0]
        self.per_year = pd.Timedelta(days=365) / self.freq


class Counter:
    """The switch of a run under `perf stat -D -1 --control fifo:CTL,ACK`: counting is off until `on()`, `off()`
    stops it, each answered by perf's `ack`. With no fifos both are nothing."""

    def __init__(self, ctl, ack):
        if (ctl is None) != (ack is None):
            raise SystemExit("--count-ctl and --count-ack come together")
        self.ctl = open(ctl, "w", buffering=1) if ctl else None
        self.ack = open(ack, "r") if ack else None

    def _say(self, command):
        if self.ctl:
            self.ctl.write(command + "\n")
            answer = self.ack.readline().strip()
            if answer != "ack":
                raise SystemExit(f"perf answered {answer!r} to {command!r}")

    def on(self):
        self._say("enable")

    def off(self):
        self._say("disable")


def parts_of(text):
    """`text`'s parts, checked: known words, `engine` among them, `list` only beside `block`."""
    parts = frozenset(p.strip() for p in text.split(","))
    if not parts <= set(PARTS) or "engine" not in parts or ("list" in parts and "block" not in parts):
        raise SystemExit(f"--parts {text}: of {', '.join(PARTS)}; `engine` always, `list` only with `block`")
    return parts


def name_of(parts):
    return ",".join(p for p in PARTS if p in parts)


def csv_bars(path):
    """The bars of a data set's CSV (`vike-trader data history export --format csv`: epoch-ms opens), as a DataFrame
    of Open/High/Low/Close/Volume on a datetime index."""
    raw = pd.read_csv(path, usecols=["timestamp", "open", "high", "low", "close", "volume"])
    df = pd.DataFrame(
        {"Open": raw["open"].to_numpy(float), "High": raw["high"].to_numpy(float), "Low": raw["low"].to_numpy(float),
         "Close": raw["close"].to_numpy(float), "Volume": raw["volume"].to_numpy(float)},
        index=pd.to_datetime(raw["timestamp"].to_numpy(), unit="ms"),
    )
    if not (df.index.is_monotonic_increasing and df.index.is_unique):
        raise SystemExit(f"{path}: bars out of order or repeated")
    return df


def ms_of(df):
    """Each bar's open, epoch ms."""
    return df.index.to_numpy().astype("datetime64[ms]").astype("int64")


def merge_reversals(fills):
    """`fills` sorted, a reversal as ONE fill: a close and an open on the same bar, side and price merged into one
    of their summed size (`vike_bench::merge_reversals`, the same rule)."""
    merged = []
    for f in sorted(fills):
        if merged and merged[-1][0] == f[0] and merged[-1][1] == f[1] and merged[-1][3] == f[3]:
            merged[-1] = (f[0], f[1], merged[-1][2] + f[2], f[3])
        else:
            merged.append(f)
    return merged


def fills_hash(fills):
    """The first 8 hex digits of the sha256 over every fill's `struct.pack("<qbdd", bar, side, size, price)`
    (`vike_bench::fills_hash`, the same bytes)."""
    h = hashlib.sha256()
    for bar, side, size, price in fills:
        h.update(struct.pack("<qbdd", bar, side, float(size), float(price)))
    return h.hexdigest()[:8]


def closed_trades(fills):
    """Trades closed: fills that meet a position on the other side (a reversal closes one and opens the next)."""
    pos, n = 0.0, 0
    for _, side, size, _ in fills:
        if pos != 0.0 and (pos > 0) != (side > 0):
            n += 1
        pos += side * size
    return n


def profile(name, variant, parts, venue, symbol, from_ms, to_ms):
    """`compare/profiles/sma.toml` filled in as `vike_direct` fills it: the series, the bars `from_ms..=to_ms`, the
    variant's `[run]` and the `[report]` of `parts`."""
    run = {"core": 'events = "core"', "vector": 'engine = "vector"'}.get(variant)
    if run is None:
        raise SystemExit(f"--variant {variant}: core or vector")
    block, listed = ("true" if p in parts else "false" for p in ("block", "list"))
    text = TEMPLATE
    for key, value in {"name": name, "venue": venue, "symbol": symbol, "from": from_ms, "to": to_ms, "run": run,
                       "report": f"closed_trades_statistics = {block}\nclosed_trades_list = {listed}"}.items():
        text = text.replace("{" + key + "}", str(value))
    return text


def vike_project():
    """The installed project `$VIKE_PROJECT` whose `bin/` the vike_cli and vike_mcp engines run, with the test's
    strategy file in its strategy folder, where the profile's `file` names it."""
    project = os.environ.get("VIKE_PROJECT")
    if not project:
        raise SystemExit("$VIKE_PROJECT: the installed project whose bin/ runs the test")
    dest = os.path.join(project, "users", "local", "strategies", "trend", os.path.basename(STRATEGY))
    text = open(STRATEGY, "rb").read()
    if not os.path.exists(dest) or open(dest, "rb").read() != text:
        os.makedirs(os.path.dirname(dest), exist_ok=True)
        with open(dest, "wb") as f:
            f.write(text)
    return project


def vike_fills(report, df):
    """A vike report's fills from its trade list (`closed_trades_list`), each at its bar of `df`, a reversal as one
    (`vike_direct`'s rule); None without a list."""
    ct = report.get("closed_trades") or {}
    if not ct.get("trades"):
        return None
    bar_of = {int(ts): i for i, ts in enumerate(ms_of(df))}
    side = lambda s: 1 if s > 0 else -1  # noqa: E731
    fills = []
    for t in ct["trades"]:
        fills.append((bar_of[t["entry_timestamp"]], side(t["side"]), float(t["qty"]), float(t["entry_price"])))
        fills.append((bar_of[t["exit_timestamp"]], -side(t["side"]), float(t["qty"]), float(t["exit_price"])))
    for t in ct.get("open_trades", []):
        fills.append((bar_of[t["entry_timestamp"]], side(t["side"]), float(t["qty"]), float(t["entry_price"])))
    return merge_reversals(fills)


def arguments():
    """The contract's arguments (`compare/README.md`)."""
    p = argparse.ArgumentParser()
    p.add_argument("--csv", required=True)
    p.add_argument("--variant", required=True)
    p.add_argument("--parts")
    p.add_argument("--repeats", type=int, default=REPEATS)
    p.add_argument("--series", required=True)  # venue:symbol:interval, for an engine that reads the datahub itself
    p.add_argument("--from", dest="from_ms", type=int, required=True)
    p.add_argument("--to", dest="to_ms", type=int, required=True)
    p.add_argument("--count-ctl")
    p.add_argument("--count-ack")
    return p.parse_args()


def main(run, can=lambda parts: True, libs=(), versions_of=dict):
    """Run the contract for the engine `run` (the module doc) and print its line. The FIRST pass, the biggest one the
    engine can do, over every bar, is timed apart as the line's `first` (a JIT, a library build, the first touch of
    the bars' memory) and is no pass's sample; then every pass runs `--repeats` times, the passes in turn, and a
    pass's `ms` is the median of its `ms_runs` (`run`'s wall time each, in order), its own clocks the median of each.
    Only a pass's first repeat is counted. `libs` the distributions whose versions the line names, `versions_of()`
    any other version (a binary's)."""
    args = arguments()
    if args.repeats < 1:
        raise SystemExit(f"--repeats {args.repeats}: at least 1")
    passes = [parts_of(args.parts)] if args.parts else [parts_of(p) for p in DEFAULT_PASSES]
    counter = Counter(args.count_ctl, args.count_ack)
    df = csv_bars(args.csv)  # outside every timer, as each engine's import
    ctx = Ctx(args, df)
    seen = {"fills": None, "final": None}

    def timed(parts, count):
        """One pass of `parts` over every bar: its ms and its own clocks; it must trade as every pass before it."""
        if count:
            counter.on()
        t0 = time.perf_counter()
        out = run(df, ctx, parts)
        t1 = time.perf_counter()
        if count:
            counter.off()
        fills_of, equity, extra = out if len(out) == 3 else (*out, {})
        # an answer read after the timer (vike_cli, vike_mcp)
        equity, extra = (x() if callable(x) else x for x in (equity, extra))
        curve = not pd.api.types.is_scalar(equity)
        if curve and len(equity) != len(df):
            raise SystemExit(f"{len(equity)} equity points for {len(df)} bars")
        last, f, fills = float(equity[-1] if curve else equity), fills_of(), seen["fills"]
        if (seen["final"] is not None and last != seen["final"]) or (f is not None and fills is not None and fills_hash(f) != fills_hash(fills)):
            raise SystemExit(f"pass {name_of(parts)} traded otherwise than the one before")
        seen.update(fills=fills if f is None else f, final=last)
        return (t1 - t0) * 1e3, extra

    biggest = max((p for p in passes if can(p)), key=len, default=None)
    first = None if biggest is None else {"parts": name_of(biggest), "ms": timed(biggest, False)[0]}
    runs = {name_of(p): [] for p in passes if can(p)}
    for i in range(args.repeats):
        for parts in passes:
            if can(parts):
                runs[name_of(parts)].append(timed(parts, i == 0))
    done = []
    for parts in passes:
        name = name_of(parts)
        if name not in runs:
            done.append({"parts": name, "ms": None, "unsupported": True})
            continue
        extras = [e for _, e in runs[name]]
        clocks = {k: statistics.median(v) for k in extras[-1]
                  if (v := [e[k] for e in extras if isinstance(e.get(k), (int, float))])}
        ms = [m for m, _ in runs[name]]
        done.append({"parts": name, "ms": statistics.median(ms), "ms_runs": ms} | extras[-1] | clocks)
    versions = {"python": platform.python_version()}
    versions |= {m: importlib.metadata.version(m) for m in ("numpy", "pandas") + tuple(libs)} | versions_of()
    fills, final = seen["fills"], seen["final"]
    print(json.dumps({
        "bars": len(df),
        "repeats": args.repeats,
        "first": first,
        "passes": done,
        "trades": None if fills is None else closed_trades(fills),
        "fills": None if fills is None else len(fills),
        "fills_hash": None if fills is None else fills_hash(fills),
        "final_equity": final,
        "versions": versions,
    }), flush=True)
