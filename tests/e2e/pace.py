"""Frame-pacing A/B benchmark for SAQR: does lowering background workers help a focused game?

Usage:
  python pace.py <saqr.exe> <game.exe> <load.exe> [--pairs 5] [--threads 4,8,12]
                 [--seconds 12] [--warmup 3] [--work N] [--out results.json]
  python pace.py --dry ...      A/A test: identical trials, no SAQR is started (noise floor)
  python pace.py --selftest     check metric/statistics functions only; starts nothing

Runs in a temp folder with copies of the three exes and games.txt / workers.txt / desktop.txt,
so only the temp game.exe and load.exe can ever be affected. The installed SAQR must be closed
unless --dry is used. Every trial alternates arms across pairs (off,on / on,off ...). Any trial
whose game window was foreground for < 95% of the measured seconds is discarded and repeated,
at most 2 extra times, with the reason recorded in the JSON.
"""
import argparse
import csv
import ctypes as c
import ctypes.wintypes as w
import json
import math
import random
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import psutil

u = c.WinDLL("user32")
u.FindWindowW.restype = u.GetForegroundWindow.restype = w.HWND
u.FindWindowW.argtypes = [w.LPCWSTR, w.LPCWSTR]
u.GetWindowTextW.argtypes = [w.HWND, w.LPWSTR, c.c_int]
u.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]

SAQR_CLASS = "SAQR"
GAME_CLASS = "SaqrFrameTestGame"
WM_CLOSE = 0x10
CREATE_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000)

PERIOD_MS = 1000.0 / 60.0
MISS_TOLERANCE_MS = 2.0
DEADLINE_MS = PERIOD_MS + MISS_TOLERANCE_MS
FOCUS_MIN = 0.95
MAX_EXTRA_ATTEMPTS = 2
BOOT_RESAMPLES = 10_000
BOOT_SEED = 0x5A17

# key, table label, direction (+1 higher is better, -1 lower is better, 0 diagnostic), decimals
METRICS = [
    ("avg_fps", "avg FPS", +1, 2),
    ("low1_fps", "1% low FPS", +1, 2),
    ("p99_ms", "p99 interval ms", -1, 3),
    ("worst_ms", "worst interval ms", -1, 2),
    ("mean_compute_ms", "mean compute ms", -1, 3),
    ("p99_compute_ms", "p99 compute ms", -1, 3),
    ("miss_share", "miss>18.67ms share", -1, 4),
    ("load_units_per_sec", "load units/s", +1, 1),
    ("host_cpu_pct", "host CPU %", -1, 2),
    ("lowered_max", "SAQR lowered max", 0, 0),
]
TRIAL_NUMERIC_KEYS = [m[0] for m in METRICS]


# ----------------------------------------------------------------------------- Win32 helpers

def saqr_window_exists():
    return bool(u.FindWindowW(SAQR_CLASS, None))


def saqr_title():
    hwnd = u.FindWindowW(SAQR_CLASS, None)
    if not hwnd:
        return ""
    buf = c.create_unicode_buffer(1024)
    u.GetWindowTextW(hwnd, buf, 1024)
    return buf.value


# ----------------------------------------------------------------------------- metrics

def fps_from_intervals(intervals_ms):
    """Average fps = frames / total measured time (converted from the mean interval)."""
    if not intervals_ms:
        return None
    total = sum(intervals_ms)
    if total <= 0:
        return None
    return 1000.0 * len(intervals_ms) / total


def low_fps(intervals_ms):
    """1% low fps: mean of the slowest ceil(n/100) intervals, converted to fps."""
    if not intervals_ms:
        return None
    n = len(intervals_ms)
    k = (n + 99) // 100  # ceil(n * 1%) with exact integer arithmetic
    slowest = sorted(intervals_ms, reverse=True)[:k]
    mean_ms = sum(slowest) / k
    return 1000.0 / mean_ms if mean_ms > 0 else None


def percentile_ms(values, pct):
    """Nearest-rank percentile (pct in 1..100) of raw values."""
    if not values:
        return None
    ordered = sorted(values)
    n = len(ordered)
    rank = max(1, (pct * n + 99) // 100)
    return ordered[min(rank, n) - 1]


def miss_share(intervals_ms):
    """Share of intervals that miss the 16.667 ms deadline by more than 2 ms."""
    if not intervals_ms:
        return None
    misses = sum(1 for v in intervals_ms if v > DEADLINE_MS)
    return misses / len(intervals_ms)


def metrics_from_frames(frames):
    """Compute per-trial metrics from [{t_ms, work_ms, interval_ms, fg}, ...]. Empty -> None values."""
    n = len(frames)
    if n == 0:
        return {
            "frames": 0,
            "measured_seconds": None,
            "avg_fps": None,
            "low1_fps": None,
            "p99_ms": None,
            "worst_ms": None,
            "mean_compute_ms": None,
            "p99_compute_ms": None,
            "miss_share": None,
            "focus_share": None,
            "focus_seconds": 0,
            "focus_samples": 0,
        }
    intervals = [f["interval_ms"] for f in frames]
    works = [f["work_ms"] for f in frames]
    by_second = {}
    for f in frames:
        by_second[int(f["t_ms"] // 1000.0)] = int(f["fg"])
    focus_seconds = sum(1 for v in by_second.values() if v)
    focus_samples = len(by_second)
    return {
        "frames": n,
        "measured_seconds": sum(intervals) / 1000.0,
        "avg_fps": fps_from_intervals(intervals),
        "low1_fps": low_fps(intervals),
        "p99_ms": percentile_ms(intervals, 99),
        "worst_ms": max(intervals),
        "mean_compute_ms": sum(works) / n,
        "p99_compute_ms": percentile_ms(works, 99),
        "miss_share": miss_share(intervals),
        "focus_share": (focus_seconds / focus_samples) if focus_samples else None,
        "focus_seconds": focus_seconds,
        "focus_samples": focus_samples,
    }


def bootstrap_ci(diffs, resamples=BOOT_RESAMPLES, seed=BOOT_SEED):
    """95% percentile bootstrap CI for the mean of paired differences (stdlib random)."""
    if not diffs:
        return None
    rng = random.Random(seed)
    n = len(diffs)
    means = []
    for _ in range(resamples):
        total = 0.0
        for _ in range(n):
            total += diffs[rng.randrange(n)]
        means.append(total / n)
    means.sort()

    def quantile(p):
        pos = p * (resamples - 1)
        lo, hi = int(math.floor(pos)), int(math.ceil(pos))
        return means[lo] + (means[hi] - means[lo]) * (pos - lo)

    return quantile(0.025), quantile(0.975)


def verdict(median_diff, ci, direction):
    """better / worse / no clear difference. ci is the 95% CI of the mean (on - off) paired diff."""
    if direction == 0:
        return None
    if median_diff is None or ci is None:
        return None
    lo, hi = ci
    if lo > 0.0 and hi > 0.0:
        significant = +1  # on is greater than off
    elif lo < 0.0 and hi < 0.0:
        significant = -1
    else:
        return "no clear difference"  # interval includes zero (exact tie [0, 0] lands here)
    return "better" if significant * direction > 0 else "worse"


# ----------------------------------------------------------------------------- selftest

def selftest():
    count = 0

    def check(name, cond, detail=""):
        nonlocal count
        if not cond:
            raise AssertionError(f"FAIL {name} {detail}")
        count += 1
        print(f"PASS {name}")

    # Passing example: 100 x 10 ms + 1 x 100 ms -> 101 intervals, 1% rounds up to 2 -> 55 ms -> 18.18 fps.
    intervals = [10.0] * 100 + [100.0]
    check("passing example: 101 intervals", len(intervals) == 101)
    low = low_fps(intervals)
    check("1% low rounds count up: 2 slowest -> 55 ms -> 18.18 fps", abs(low - 1000.0 / 55.0) < 1e-9, low)
    avg = fps_from_intervals(intervals)
    check("average fps converts mean interval: 101 frames / 1.1 s = 91.82 fps", abs(avg - 1000.0 * 101 / 1100.0) < 1e-9, avg)
    wrong = statistics.fmean(1000.0 / v for v in intervals)
    check("average is not the mean of per-frame fps values", abs(avg - wrong) > 1.0, (avg, wrong))
    check("1% count ceil: n=100 -> 1 slowest", abs(low_fps([10.0] * 99 + [100.0]) - 10.0) < 1e-9)
    check("1% count ceil: n=200 -> 2 slowest", abs(low_fps([10.0] * 198 + [50.0, 100.0]) - 1000.0 / 75.0) < 1e-9)
    check("1% count ceil: n=201 -> 3 slowest", abs(low_fps([10.0] * 198 + [50.0, 100.0, 20.0]) - 3000.0 / 170.0) < 1e-9)

    # Empty input.
    empty = metrics_from_frames([])
    check("empty frames: count 0", empty["frames"] == 0)
    check(
        "empty frames: every metric is None",
        all(empty[k] is None for k in ("avg_fps", "low1_fps", "p99_ms", "worst_ms", "mean_compute_ms",
                                        "p99_compute_ms", "miss_share", "focus_share")),
    )
    check(
        "empty helpers return None",
        fps_from_intervals([]) is None and low_fps([]) is None and percentile_ms([], 99) is None
        and miss_share([]) is None,
    )

    # Percentiles, misses, focus share.
    check("p99 nearest rank (n=100 -> 99th smallest)", percentile_ms([1.0] * 99 + [50.0], 99) == 1.0)
    check("p99 nearest rank (n=100, two slow)", percentile_ms([1.0] * 98 + [50.0, 60.0], 99) == 50.0)
    check("p99 nearest rank (n=101 -> 100th smallest)", percentile_ms([1.0] * 99 + [50.0, 60.0], 99) == 50.0)
    check(
        "miss share counts intervals > 18.6667 ms",
        abs(miss_share([16.0] * 90 + [18.0] * 5 + [19.0] * 5) - 0.05) < 1e-12,
    )
    check("miss share boundary: 18.666 is not a miss, 18.667 is",
          miss_share([DEADLINE_MS] * 2 + [DEADLINE_MS + 0.001] * 2) == 0.5)
    frames = (
        [{"t_ms": 16.0 * i, "work_ms": 7.0, "interval_ms": 16.7, "fg": 1} for i in range(60)]
        + [{"t_ms": 1000.0 + 16.0 * i, "work_ms": 7.0, "interval_ms": 16.7, "fg": 0} for i in range(60)]
    )
    m = metrics_from_frames(frames)
    check("focus share from per-second flags (1 of 2 s)", m["focus_share"] == 0.5 and m["focus_samples"] == 2)

    # Paired bootstrap: known constant difference.
    diffs = [1.5, 1.5, 1.5, 1.5, 1.5]
    ci = bootstrap_ci(diffs)
    check("bootstrap constant difference CI == (1.5, 1.5)", ci == (1.5, 1.5), ci)
    check("bootstrap is deterministic with fixed seed", bootstrap_ci(diffs) == ci)
    check("verdict better (+1 diff, higher is better)", verdict(1.5, ci, +1) == "better")
    check("verdict worse (+1 diff, lower is better)", verdict(1.5, ci, -1) == "worse")
    check("verdict better (-1.5 diff, lower is better)", verdict(-1.5, (-1.5, -1.5), -1) == "better")

    # Exact tie -> no clear difference.
    ci0 = bootstrap_ci([0.0] * 5)
    check("bootstrap exact tie CI == (0, 0)", ci0 == (0.0, 0.0), ci0)
    check("exact tie -> no clear difference", verdict(0.0, ci0, +1) == "no clear difference")
    check("empty diffs -> no CI and no verdict",
          bootstrap_ci([]) is None and verdict(None, None, +1) is None)

    # Zero-mean noisy pairs -> interval includes zero.
    ci_noisy = bootstrap_ci([1.0, -1.0, 1.0, -1.0])
    check("zero-mean noisy diffs: CI includes zero", ci_noisy[0] <= 0.0 <= ci_noisy[1], ci_noisy)
    check("CI including zero -> no clear difference", verdict(0.0, ci_noisy, +1) == "no clear difference")

    # Summarizer on hand-made trials: constant difference and exact tie.
    def fake_trial(pair, arm, fps):
        row = {"threads": 4, "pair": pair, "arm": arm, "attempt": 1, "valid": True}
        for key in TRIAL_NUMERIC_KEYS:
            row[key] = None
        row["avg_fps"] = fps
        return row

    better = summarize([fake_trial(1, "off", 10.0), fake_trial(1, "on", 11.5),
                        fake_trial(2, "off", 10.0), fake_trial(2, "on", 11.5)], 4, 2)
    a = better["metrics"]["avg_fps"]
    check("summarize: medians off/on", a["median_off"] == 10.0 and a["median_on"] == 11.5)
    check("summarize: median paired diff = 1.5", a["median_diff_on_minus_off"] == 1.5)
    check("summarize: constant diff CI excludes zero -> better",
          a["ci95_boot_mean_diff"] == [1.5, 1.5] and a["verdict"] == "better", a)
    tie = summarize([fake_trial(1, "off", 10.0), fake_trial(1, "on", 10.0),
                     fake_trial(2, "off", 10.0), fake_trial(2, "on", 10.0)], 4, 2)
    t = tie["metrics"]["avg_fps"]
    check("summarize: exact tie -> no clear difference",
          t["ci95_boot_mean_diff"] == [0.0, 0.0] and t["verdict"] == "no clear difference", t)
    check("summarize: diagnostic metric has no verdict", better["metrics"]["lowered_max"]["verdict"] is None)

    print(f"SELFTEST PASS ({count} checks)")
    return 0


# ----------------------------------------------------------------------------- trial execution

def parse_game_csv(path):
    try:
        with open(path, "r", encoding="utf-8", errors="replace") as fh:
            reader = csv.reader(fh)
            header = next(reader, None)
            if header != ["t_ms", "work_ms", "interval_ms", "fg"]:
                return None
            frames = []
            for row in reader:
                if len(row) != 4:
                    return None
                frames.append({
                    "t_ms": float(row[0]),
                    "work_ms": float(row[1]),
                    "interval_ms": float(row[2]),
                    "fg": int(row[3]),
                })
    except (OSError, ValueError):
        return None
    return metrics_from_frames(frames)


def fmt_sec(value):
    return f"{value:g}"


def register(procs, proc, role, tag):
    procs.append({"p": proc, "role": role, "tag": tag})


def unregister(procs, proc):
    for item in list(procs):
        if item["p"] is proc:
            procs.remove(item)


def close_saqr(proc, timeout=15.0):
    if proc is None:
        return
    try:
        if proc.poll() is None:
            hwnd = u.FindWindowW(SAQR_CLASS, None)
            if hwnd:
                u.PostMessageW(hwnd, WM_CLOSE, 0, 0)
            try:
                proc.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(5)
    except Exception:
        try:
            if proc.poll() is None:
                proc.kill()
                proc.wait(3)
        except Exception:
            pass


def cleanup_all(procs):
    """Best-effort cleanup of every child ever started (also used on Ctrl+C)."""
    for item in list(procs):
        proc, role = item["p"], item["role"]
        try:
            if proc.poll() is None and role == "saqr":
                hwnd = u.FindWindowW(SAQR_CLASS, None)
                if hwnd:
                    u.PostMessageW(hwnd, WM_CLOSE, 0, 0)
        except Exception:
            pass
    for item in list(procs):
        proc, role = item["p"], item["role"]
        try:
            if proc.poll() is None:
                proc.wait(timeout=15 if role == "saqr" else 2)
        except Exception:
            pass
    for item in list(procs):
        proc = item["p"]
        try:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=5)
        except Exception:
            pass
    procs.clear()


def run_trial(exe, folder, work, threads, arm, pair, attempt, seconds, warmup, dry, procs):
    tag = f"w{threads}-p{pair}-{arm}-a{attempt}"
    csv_path = folder / f"{tag}.csv"
    log_path = folder / f"{tag}.game.log"
    if csv_path.exists():
        csv_path.unlink()
    reasons = []
    res = {
        "threads": threads,
        "pair": pair,
        "arm": arm,
        "attempt": attempt,
        "dry": dry,
        "valid": False,
        "reasons": reasons,
        "lowered_max": 0,
        "saqr_title_final": "",
    }
    load_p = game_p = saqr_p = None
    try:
        psutil.cpu_percent(interval=None)  # prime the host CPU meter

        if arm == "on" and not dry and saqr_window_exists():
            raise RuntimeError("another SAQR window exists; close it first")

        # 1. Background load starts first.
        load_secs = int(math.ceil(warmup + seconds + 2.0))
        load_started = time.monotonic()
        load_p = subprocess.Popen(
            [str(exe["load"]), str(threads), str(load_secs)],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            creationflags=CREATE_NO_WINDOW,
        )
        register(procs, load_p, "load", tag)
        res["load_threads_arg"] = threads
        res["load_secs_arg"] = load_secs
        res["load_pids_line"] = load_p.stdout.readline().strip() if load_p.stdout else ""
        load_started = time.monotonic()  # after thread IDs arrived

        # 2. Game starts (normal visible window).
        game_log = open(log_path, "w", encoding="utf-8")
        try:
            game_p = subprocess.Popen(
                [str(exe["game"]), "--work", str(work), "--seconds", fmt_sec(seconds),
                 "--warmup", fmt_sec(warmup), "--out", str(csv_path)],
                stdout=game_log,
                stderr=subprocess.STDOUT,
                creationflags=0,
            )
        finally:
            game_log.close()
        register(procs, game_p, "game", tag)
        game_started = time.monotonic()

        # 3. SAQR starts in the temp folder for "on" trials (never in --dry mode).
        if arm == "on" and not dry:
            saqr_p = subprocess.Popen(
                [str(exe["saqr"])],
                cwd=str(folder),
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            register(procs, saqr_p, "saqr", tag)

        saw_mode_auto = arm != "on" or dry
        lowered_max = 0
        last_title = ""
        cpu_samples = []
        load_ended_at = None
        game_deadline = game_started + warmup + seconds + 30.0
        timed_out = False
        while game_p.poll() is None:
            now = time.monotonic()
            if now > game_deadline:
                timed_out = True
                break
            if saqr_p is not None and saqr_p.poll() is None:
                title = saqr_title()
                if title:
                    last_title = title
                    if "mode=Auto" in title:
                        saw_mode_auto = True
                    found = re.search(r"lowered=(\d+)", title)
                    if found:
                        lowered_max = max(lowered_max, int(found.group(1)))
            if load_ended_at is None and load_p.poll() is not None:
                load_ended_at = now
            cpu_samples.append(psutil.cpu_percent(interval=None))
            time.sleep(0.05)
        game_ended = time.monotonic()

        if timed_out:
            reasons.append(f"game did not exit within {warmup + seconds + 30.0:.0f}s")
            game_p.kill()
            game_p.wait(5)
        res["game_exit_code"] = game_p.poll()
        res["host_cpu_pct"] = statistics.fmean(cpu_samples) if cpu_samples else None

        if saqr_p is not None:
            saqr_early_exit = saqr_p.poll()
            if saqr_early_exit is None:
                title = saqr_title()
                if title:
                    last_title = title
                    if "mode=Auto" in title:
                        saw_mode_auto = True
                    found = re.search(r"lowered=(\d+)", title)
                    if found:
                        lowered_max = max(lowered_max, int(found.group(1)))
            if arm == "on" and not dry:
                if saqr_early_exit is not None:
                    reasons.append(f"SAQR exited before trial end with code {saqr_early_exit}")
                elif not saw_mode_auto:
                    reasons.append(f"SAQR title never showed mode=Auto (last title: {last_title!r})")
        res["lowered_max"] = lowered_max
        res["saqr_title_final"] = last_title

        # 4. Wait for load to reach its own deadline so SAQR stays in the same state for the whole load.
        if load_ended_at is None:
            load_deadline = load_started + load_secs + 15.0
            while load_p.poll() is None and time.monotonic() < load_deadline:
                time.sleep(0.02)
            load_ended_at = time.monotonic()
        if load_p.poll() is None:
            reasons.append("load did not exit after its deadline")
            load_p.kill()
            load_p.wait(5)
        load_elapsed = max(1e-6, load_ended_at - load_started)
        rest_out = ""
        rest_err = ""
        try:
            if load_p.stdout is not None:
                rest_out = load_p.stdout.read()
            if load_p.stderr is not None:
                rest_err = load_p.stderr.read()
        except Exception:
            pass
        try:
            load_p.wait(timeout=5)
        except Exception:
            pass
        found = re.search(r"units\s+(\d+)", rest_out)
        if found is None:
            reasons.append(
                f"load did not print 'units N' (exit code {load_p.returncode}, stderr {rest_err.strip()[:120]!r})"
            )
        else:
            units = int(found.group(1))
            res["load_units"] = units
            res["load_seconds"] = round(load_elapsed, 3)
            res["load_units_per_sec"] = units / load_elapsed
        if load_ended_at < game_ended - 0.1:
            reasons.append(
                f"load ended {game_ended - load_ended_at:.2f}s before the game finished; units/s would not cover the measured window"
            )

        # 5. Parse game CSV and validate focus.
        metrics = parse_game_csv(csv_path) if csv_path.exists() else None
        if metrics is None:
            reasons.append("game produced no readable CSV")
        else:
            res.update(metrics)
            if metrics["frames"] < 2:
                reasons.append(f"too few measured frames ({metrics['frames']})")
            share = metrics.get("focus_share")
            if share is None:
                reasons.append("no foreground samples")
            elif share < FOCUS_MIN:
                reasons.append(
                    f"game window foreground {share * 100:.1f}% < 95% "
                    f"({metrics['focus_seconds']}/{metrics['focus_samples']} s)"
                )

        log_text = log_path.read_text(encoding="utf-8", errors="replace").strip() if log_path.exists() else ""
        res["game_log"] = log_text[-400:]
        if res.get("game_exit_code") not in (0, None):
            reasons.append(f"game exited with code {res.get('game_exit_code')}: {log_text[-200:]!r}")
        if "quit_early=1" in log_text:
            reasons.append("game window was closed before the measured phase finished (quit_early=1)")
        if metrics is not None and metrics["measured_seconds"] is not None \
                and metrics["measured_seconds"] < seconds - 0.5:
            reasons.append(
                f"measured span {metrics['measured_seconds']:.2f}s is shorter than requested {seconds:g}s"
            )

        res["valid"] = not reasons
        return res
    finally:
        for proc in (game_p, load_p):
            if proc is not None:
                try:
                    if proc.poll() is None:
                        proc.kill()
                except Exception:
                    pass
                try:
                    proc.wait(timeout=5)
                except Exception:
                    pass
        if saqr_p is not None:
            close_saqr(saqr_p)
        for proc in (game_p, load_p, saqr_p):
            if proc is not None:
                unregister(procs, proc)


# ----------------------------------------------------------------------------- summary

def summarize(trials, threads, pairs):
    valid = [t for t in trials if t["threads"] == threads and t.get("valid")]
    metrics = {}
    for index, (key, label, direction, decimals) in enumerate(METRICS):
        off_vals = [t[key] for t in valid if t["arm"] == "off" and t.get(key) is not None]
        on_vals = [t[key] for t in valid if t["arm"] == "on" and t.get(key) is not None]
        diffs = []
        for pair in range(1, pairs + 1):
            off = next((t for t in valid if t["arm"] == "off" and t["pair"] == pair), None)
            on = next((t for t in valid if t["arm"] == "on" and t["pair"] == pair), None)
            if off is not None and on is not None and off.get(key) is not None and on.get(key) is not None:
                diffs.append(on[key] - off[key])
        ci = bootstrap_ci(diffs, BOOT_RESAMPLES, BOOT_SEED + index) if diffs else None
        median_diff = statistics.median(diffs) if diffs else None
        metrics[key] = {
            "label": label,
            "direction": direction,
            "median_off": statistics.median(off_vals) if off_vals else None,
            "median_on": statistics.median(on_vals) if on_vals else None,
            "median_diff_on_minus_off": median_diff,
            "mean_diff_on_minus_off": statistics.fmean(diffs) if diffs else None,
            "ci95_boot_mean_diff": list(ci) if ci else None,
            "verdict": verdict(median_diff, ci, direction),
            "n_pairs": len(diffs),
            "n_off": len(off_vals),
            "n_on": len(on_vals),
        }
    kept = [t for t in trials if t["threads"] == threads]
    return {
        "trials_total": len(kept),
        "trials_valid": len(valid),
        "pairs_planned": pairs,
        "pairs_used": metrics["avg_fps"]["n_pairs"],
        "metrics": metrics,
    }


def print_summary(threads, summary):
    print(f"\n=== threads={threads} | valid pairs {summary['pairs_used']}/{summary['pairs_planned']} | "
          f"{summary['trials_valid']}/{summary['trials_total']} trials valid ===")
    print(f"{'metric':<21}{'median off':>12}{'median on':>12}{'median diff':>13}{'95% CI (mean diff)':>27}  verdict")
    for key, label, direction, dec in METRICS:
        m = summary["metrics"][key]
        ci = m["ci95_boot_mean_diff"]

        def num(value, signed=False):
            if value is None:
                return "n/a"
            return f"{value:+.{dec}f}" if signed else f"{value:.{dec}f}"

        ci_text = f"[{ci[0]:+.4f}, {ci[1]:+.4f}]" if ci else "n/a"
        result = m["verdict"] if m["verdict"] is not None else ("diagnostic" if direction == 0 else "n/a")
        print(f"{label:<21}{num(m['median_off']):>12}{num(m['median_on']):>12}"
              f"{num(m['median_diff_on_minus_off'], True):>13}{ci_text:>27}  {result}")
    if summary["pairs_used"] < 2:
        print(f"NOTE: only {summary['pairs_used']} valid pair(s): the bootstrap CI collapses to that pair's "
              f"difference, so any 'better'/'worse' verdict here is not statistical evidence.")


# ----------------------------------------------------------------------------- benchmark

def run_benchmark(args, folder, procs, threads_list):
    exe = {}
    for key, src in (("saqr", args.saqr), ("game", args.game), ("load", args.load)):
        dst = folder / f"{key}.exe"
        shutil.copy2(src, dst)
        exe[key] = dst
    (folder / "games.txt").write_text(str(exe["game"]), encoding="utf-8")
    (folder / "workers.txt").write_text(str(exe["load"]), encoding="utf-8")
    (folder / "desktop.txt").write_text("", encoding="utf-8")

    calibration = None
    if args.work is not None:
        work = args.work
    else:
        proc = subprocess.run(
            [str(exe["game"]), "--calibrate"], capture_output=True, text=True, timeout=120
        )
        calibration = (proc.stdout or "").strip()
        found = re.search(r"iterations=(\d+)", calibration)
        if proc.returncode != 0 or not found:
            raise RuntimeError(f"calibration failed (exit {proc.returncode}): {calibration!r} {proc.stderr!r}")
        work = int(found.group(1))
    print(f"calibration: work={work} iterations/frame ({calibration or 'from --work'})")

    mode = "DRY A/A (no SAQR started; both arms identical)" if args.dry else "LIVE A/B (off vs SAQR on)"
    print(f"SAQR frame benchmark | {mode} | pairs={args.pairs} threads={threads_list} "
          f"seconds={args.seconds:g} warmup={args.warmup:g} work={work} logical_cpus={psutil.cpu_count()}")

    trials = []
    discarded = []
    for threads in threads_list:
        for pair in range(1, args.pairs + 1):
            order = ("off", "on") if pair % 2 == 1 else ("on", "off")
            for arm in order:
                attempts = []
                for attempt in range(1, MAX_EXTRA_ATTEMPTS + 2):
                    res = run_trial(
                        exe, folder, work, threads, arm, pair, attempt,
                        args.seconds, args.warmup, args.dry, procs,
                    )
                    attempts.append(res)
                    if res["valid"]:
                        break
                    print(f"  DISCARD threads={threads} pair={pair} {arm} attempt={attempt}: "
                          f"{'; '.join(res['reasons'])}", flush=True)
                    discarded.append(res)
                chosen = attempts[-1]
                if not chosen["valid"]:
                    chosen["excluded_after_retries"] = True
                trials.append(chosen)
                if chosen["valid"]:
                    print(f"  kept threads={threads} pair={pair} {arm} attempt={chosen['attempt']}: "
                          f"frames={chosen['frames']} avg_fps={chosen['avg_fps']:.2f} "
                          f"1%low={chosen['low1_fps']:.2f} focus={chosen['focus_share'] * 100:.0f}% "
                          f"lowered_max={chosen['lowered_max']} cpu={chosen['host_cpu_pct']:.1f}%", flush=True)
                else:
                    print(f"  EXCLUDED threads={threads} pair={pair} {arm} after {chosen['attempt']} "
                          f"attempt(s): {'; '.join(chosen['reasons'])}", flush=True)

    summary = {str(t): summarize(trials, t, args.pairs) for t in threads_list}
    for threads in threads_list:
        print_summary(threads, summary[str(threads)])

    return {
        "schema": "saqr-frames-pace-v1",
        "timestamp": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "dry": bool(args.dry),
        "mode": "dry (A/A, no SAQR)" if args.dry else "live (off vs on)",
        "config": {
            "saqr_src": str(Path(args.saqr).resolve()),
            "game_src": str(Path(args.game).resolve()),
            "load_src": str(Path(args.load).resolve()),
            "pairs": args.pairs,
            "threads": threads_list,
            "seconds": args.seconds,
            "warmup": args.warmup,
            "work": work,
            "calibration": calibration,
            "focus_min": FOCUS_MIN,
            "max_extra_attempts": MAX_EXTRA_ATTEMPTS,
            "deadline_ms": DEADLINE_MS,
            "bootstrap_resamples": BOOT_RESAMPLES,
            "bootstrap_seed": BOOT_SEED,
            "logical_cpus": psutil.cpu_count(),
        },
        "trials": trials,
        "discarded": discarded,
        "summary": summary,
        "notes": [
            "diff = on - off; positive means the SAQR-on arm is larger.",
            "verdict uses the 95% bootstrap CI over pairs of the mean paired difference (on - off): "
            "interval excluding zero -> better/worse by metric direction, otherwise no clear difference.",
            "miss_share = share of present intervals > 16.6667 + 2 ms (18.67 ms).",
            "load_units_per_sec = load units / load process lifetime; SAQR stays running until load exits.",
            "in --dry mode no SAQR process is started and lowered_max is 0 for both arms.",
            "with only one valid pair the bootstrap CI equals that single difference; verdicts are not evidence.",
            "trials are discarded and retried (max 2 extra) when foreground share is < 95%, the game did not "
            "finish its measured window, the game exited non-zero, load ended before the game, or the SAQR "
            "title never showed mode=Auto in an on trial; discarded attempts keep their reasons in 'discarded'.",
        ],
    }


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description="SAQR frame-pacing off/on benchmark (A/A with --dry).")
    parser.add_argument("saqr", nargs="?", help="path to saqr.exe")
    parser.add_argument("game", nargs="?", help="path to game.exe (compiled from game.rs)")
    parser.add_argument("load", nargs="?", help="path to load.exe (compiled from load.rs)")
    parser.add_argument("--pairs", type=int, default=5)
    parser.add_argument("--threads", default="4,8,12")
    parser.add_argument("--seconds", type=float, default=12.0)
    parser.add_argument("--warmup", type=float, default=3.0)
    parser.add_argument("--work", type=int, default=None, help="skip --calibrate and use this work count")
    parser.add_argument("--out", default="results.json")
    parser.add_argument("--dry", action="store_true", help="A/A test: identical arms, never start SAQR")
    parser.add_argument("--selftest", action="store_true", help="check metric functions only")
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_args(argv)
    if args.selftest:
        return selftest()
    missing = [name for name in ("saqr", "game", "load") if not getattr(args, name)]
    if missing:
        print(f"FAIL: missing arguments: {', '.join(missing)} (or use --selftest)", file=sys.stderr)
        return 2
    for name in ("saqr", "game", "load"):
        if not Path(getattr(args, name)).is_file():
            print(f"FAIL: {name} executable not found: {getattr(args, name)}", file=sys.stderr)
            return 2
    if args.pairs < 1:
        print("FAIL: --pairs must be >= 1", file=sys.stderr)
        return 2
    if not (args.seconds > 0 and args.warmup >= 0):
        print("FAIL: --seconds must be > 0 and --warmup >= 0", file=sys.stderr)
        return 2
    try:
        threads_list = [int(v) for v in args.threads.split(",") if v.strip()]
    except ValueError:
        print(f"FAIL: bad --threads value: {args.threads!r}", file=sys.stderr)
        return 2
    if not threads_list or any(v < 1 for v in threads_list) or len(set(threads_list)) != len(threads_list):
        print(f"FAIL: --threads needs distinct positive integers: {args.threads!r}", file=sys.stderr)
        return 2
    if not args.dry and saqr_window_exists():
        print("FAIL: a SAQR window already exists. Close the installed SAQR first (or use --dry).", file=sys.stderr)
        return 2

    procs = []
    result = None
    try:
        with tempfile.TemporaryDirectory(prefix="saqr-pace-", ignore_cleanup_errors=True) as tmp:
            try:
                result = run_benchmark(args, Path(tmp), procs, threads_list)
            finally:
                cleanup_all(procs)
    except KeyboardInterrupt:
        print("\nInterrupted; child processes were cleaned up.", file=sys.stderr)
        return 130
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1

    out_path = Path(args.out)
    out_path.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(f"\nJSON written to {out_path.resolve()} ({len(result['trials'])} kept trials, "
          f"{len(result['discarded'])} discarded attempts)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
