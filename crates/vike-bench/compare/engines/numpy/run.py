"""`compare/`'s `numpy` engine: NumPy and pandas, vectorized, as a user of them writes the test (backtestscore.com's
reference form). `engine` is the averages, the crosses, the held position (a fill at the next bar's open) and the
equity curve; `metrics` the curve's own (return, largest drawdown, volatility, Sharpe, Sortino, Calmar); `block` the
closed trades' PnL and their metrics (count, win rate, profit factor, average, best, worst, average win and loss, bars
held); `list` the closed-trade table. A cross is vike's `Cross`: above now, at or below on the bar before.

usage: compare/run.sh --engines numpy (the contract's arguments: `compare/README.md`)
"""

import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))), "common"))
import bench  # noqa: E402
import numpy as np  # noqa: E402
import pandas as pd  # noqa: E402


def curve_metrics(equity, per_year):
    r = np.diff(equity) / equity[:-1]
    sd, down, k = r.std(), np.sqrt(np.mean(np.minimum(r, 0.0) ** 2)), np.sqrt(per_year)
    peak = np.maximum.accumulate(np.concatenate(([bench.CASH], equity)))[1:]
    dd = min(0.0, (equity / peak - 1.0).min())
    cagr = (equity[-1] / bench.CASH) ** (per_year / len(equity)) - 1.0
    return {"total_return": equity[-1] / bench.CASH - 1.0, "max_drawdown": dd, "volatility": sd * k,
            "sharpe": r.mean() / sd * k, "sortino": r.mean() / down * k, "calmar": cagr / -dd if dd else np.nan}


def trade_metrics(pnl, bars_held):
    win, loss = pnl[pnl > 0], pnl[pnl < 0]
    return {"trades": len(pnl), "win_rate": len(win) / len(pnl), "profit_factor": win.sum() / -loss.sum(),
            "avg_trade": pnl.mean(), "best": pnl.max(), "worst": pnl.min(), "avg_win": win.mean(),
            "avg_loss": loss.mean(), "avg_bars_held": bars_held.mean()}


def run(df, ctx, parts):
    c = df["Close"]
    o, cv = df["Open"].to_numpy(), c.to_numpy()
    f, s = c.rolling(bench.FAST).mean().to_numpy(), c.rolling(bench.SLOW).mean().to_numpy()
    fp, sp = np.roll(f, 1), np.roll(s, 1)
    fp[0] = sp[0] = np.nan
    sig = np.where((f > s) & (fp <= sp), 1.0, np.where((f < s) & (fp >= sp), -1.0, np.nan))
    held = pd.Series(sig).ffill().fillna(0.0).to_numpy()  # an entry while long and a short while short do nothing
    pos = np.concatenate(([0.0], held[:-1]))  # filled at the next bar's open
    d = np.diff(pos, prepend=0.0)
    equity = bench.CASH - np.cumsum(d * bench.SIZE * o) + pos * bench.SIZE * cv
    if "metrics" in parts:
        curve_metrics(equity, ctx.per_year)
    if "block" in parts:
        idx = np.flatnonzero(d)
        after = pos[idx]  # the position each fill leaves
        k = np.flatnonzero(after[:-1] != 0.0)  # a fill that left a position, closed by the next fill
        pnl = np.sign(after[k]) * (o[idx[k + 1]] - o[idx[k]]) * np.abs(after[k]) * bench.SIZE
        trade_metrics(pnl, idx[k + 1] - idx[k])
        if "list" in parts:
            np.column_stack((idx[k], idx[k + 1], np.sign(after[k]), o[idx[k]], o[idx[k + 1]], pnl))
    return lambda: [(int(i), int(np.sign(d[i])), abs(d[i]) * bench.SIZE, float(o[i])) for i in np.flatnonzero(d)], equity


if __name__ == "__main__":
    bench.main(run)
