"""`compare/`'s `vike_mcp` engine: vike as an agent runs it, OUR MCP server (`vike-mcp`, stdio JSON-RPC) answering
`run_backtest` with the profile's text, run by a backtest daemon. The daemon is this engine's OWN
(`vike-backend backtesthub` on a free local port, started from the installed project `$VIKE_PROJECT` before the
first pass, on the CPUs the runner pinned), so no other user's run shares it. Each pass is one tool call, timed from
outside, the MCP server's reply read; the daemon's own clock at the run's stages rides along: `load_ms` (the
datahub read), `engine_ms` and `report_ms` (whole ms: the service's clock). The service always builds the report, so every pass holds `metrics`; the whole answer (every
trade, the whole curve) is asked for only by a pass holding `list`.

usage: compare/run.sh --engines vike_mcp:core,vike_mcp:vector (the contract's arguments: `compare/README.md`)
"""

import atexit
import json
import os
import socket
import subprocess
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))), "common"))
import bench  # noqa: E402

PROJECT = bench.vike_project()
BIN = os.path.join(PROJECT, "bin")
SESSION = {}


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def stop(*procs):
    for p in procs:
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=30)
            except subprocess.TimeoutExpired:
                p.kill()


def session():
    """The daemon and the MCP server, started once (before the first pass, so outside every timer)."""
    if SESSION:
        return SESSION
    port = free_port()
    addr = f"127.0.0.1:{port}"
    hub = subprocess.Popen([os.path.join(BIN, "vike-backend"), "backtesthub", "--addr", addr], cwd=PROJECT,
                           stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    atexit.register(stop, hub)
    for _ in range(600):
        if hub.poll() is not None:
            raise SystemExit(f"the backtesthub exited {hub.returncode} before it listened on {addr}")
        try:
            socket.create_connection(("127.0.0.1", port), timeout=1).close()
            break
        except OSError:
            time.sleep(0.1)
    else:
        raise SystemExit(f"the backtesthub never listened on {addr}")
    mcp = subprocess.Popen([os.path.join(BIN, "vike-mcp"), "--backtest-addr", addr], cwd=PROJECT,
                           stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    atexit.register(stop, mcp)
    SESSION.update(mcp=mcp, id=1)
    call("initialize", {"protocolVersion": "2024-11-05", "capabilities": {},
                        "clientInfo": {"name": "vike-bench", "version": "1"}})
    send({"jsonrpc": "2.0", "method": "notifications/initialized"})
    return SESSION


def send(obj):
    SESSION["mcp"].stdin.write(json.dumps(obj) + "\n")
    SESSION["mcp"].stdin.flush()


def call(method, params):
    SESSION["id"] += 1
    want = SESSION["id"]
    send({"jsonrpc": "2.0", "id": want, "method": method, "params": params})
    for line in SESSION["mcp"].stdout:
        if line.startswith("{"):
            msg = json.loads(line)
            if msg.get("id") == want:
                if "error" in msg:
                    raise SystemExit(f"{method}: {msg['error']}")
                return msg["result"]
    raise SystemExit("vike-mcp closed its stdout")


def run(df, ctx, parts):
    venue, symbol, _ = ctx.args.series.split(":")
    ms = bench.ms_of(df)
    text = bench.profile(f"vike_mcp {ctx.variant} {len(df)}", ctx.variant, parts, venue, symbol, int(ms[0]), int(ms[-1]))
    session()
    result = call("tools/call", {"name": "run_backtest",
                                 "arguments": {"profile": text, "fresh": True, "whole": "list" in parts}})
    answer = result["content"][0]["text"]
    doc = {}

    def report():
        if not doc:
            try:
                doc.update(json.loads(answer))
            except json.JSONDecodeError:
                raise SystemExit(f"run_backtest answered no report: {answer[:800]}")
        return doc.get("report") or doc.get("summary") or doc  # `whole: true` answers `report`, else `summary`

    def phases():
        report()
        p = doc.get("phases") or {}  # the service's own clock: ms, whole
        return {k: p.get(k) for k in ("load_ms", "engine_ms", "report_ms")}

    return lambda: bench.vike_fills(report(), df), lambda: float(report()["final_equity"]), phases


def versions():
    out = subprocess.run([os.path.join(BIN, "vike-mcp"), "--version"], stdout=subprocess.PIPE, text=True)
    return {"vike-mcp": out.stdout.strip()}


if __name__ == "__main__":
    bench.main(run, can=lambda parts: "metrics" in parts, versions_of=versions)
