#!/usr/bin/env python3
"""Benchmark saqr-find against PowerShell Get-ChildItem and Windows Search.

All three tools run on the same root and query list. The script stores only
counts and timings, never file names.
"""

import argparse
import ctypes
import json
import os
import re
import statistics
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

SCRIPT_DIR = Path(__file__).resolve().parent
DEFAULT_EXE_CANDIDATES = tuple(
    path
    for path in (
        Path(os.environ["CARGO_TARGET_DIR"]) / "release" / "saqr-find.exe"
        if os.environ.get("CARGO_TARGET_DIR")
        else None,
        SCRIPT_DIR / "target" / "release" / "saqr-find.exe",
    )
    if path is not None
)

PS_GCI_SCRIPT = r'''
param(
    [Parameter(Mandatory=$true)][string]$Root,
    [Parameter(Mandatory=$true)][string]$Filter,
    [string]$Rest = ""
)
$ErrorActionPreference = "SilentlyContinue"
$ProgressPreference = "SilentlyContinue"
$restTerms = @()
if ($Rest.Length -gt 0) {
    $restTerms = $Rest.Split([char]1)
}
$watch = [System.Diagnostics.Stopwatch]::StartNew()
if ($restTerms.Count -eq 0) {
    $items = @(Get-ChildItem -Path $Root -Recurse -Filter $Filter -ErrorAction SilentlyContinue -Force)
} else {
    $items = @(Get-ChildItem -Path $Root -Recurse -Filter $Filter -ErrorAction SilentlyContinue -Force | Where-Object {
        $name = $_.Name
        $ok = $true
        foreach ($term in $restTerms) {
            if ($name -notlike ("*" + $term + "*")) { $ok = $false; break }
        }
        $ok
    })
}
$watch.Stop()
$seconds = $watch.Elapsed.TotalSeconds.ToString([System.Globalization.CultureInfo]::InvariantCulture)
Write-Output ("SAQRPS" + [char]9 + $seconds + [char]9 + $items.Count)
'''

PS_WS_SCRIPT = r'''
param([Parameter(Mandatory=$true)][string]$Sql)
$ErrorActionPreference = "Stop"
try {
    $connection = New-Object -ComObject ADODB.Connection
    $connection.Open('Provider=Search.CollatorDSO;Extended Properties="Application=Windows";')
    $watch = [System.Diagnostics.Stopwatch]::StartNew()
    $rows = $connection.Execute($Sql)
    $count = 0
    while (-not $rows.EOF) {
        $count++
        $rows.MoveNext()
    }
    $watch.Stop()
    $seconds = $watch.Elapsed.TotalSeconds.ToString([System.Globalization.CultureInfo]::InvariantCulture)
    Write-Output ("SAQRWS" + [char]9 + $seconds + [char]9 + $count)
    $rows.Close()
    $connection.Close()
} catch {
    $message = ($_.Exception.Message -replace "`r", " " -replace "`n", " ")
    Write-Output ("SAQRWSERR" + [char]9 + $message)
}
'''


def resolve_exe(explicit):
    if explicit:
        path = Path(explicit)
        if not path.is_file():
            raise SystemExit(f"saqr-find executable not found: {path}")
        return path
    env_value = os.environ.get("SAQR_FIND_EXE")
    if env_value and Path(env_value).is_file():
        return Path(env_value)
    for candidate in DEFAULT_EXE_CANDIDATES:
        if candidate.is_file():
            return candidate
    raise SystemExit("saqr-find executable not found; pass --exe or set SAQR_FIND_EXE")


class MEMORYSTATUSEX(ctypes.Structure):
    _fields_ = [
        ("dwLength", ctypes.c_ulong),
        ("dwMemoryLoad", ctypes.c_ulong),
        ("ullTotalPhys", ctypes.c_ulonglong),
        ("ullAvailPhys", ctypes.c_ulonglong),
        ("ullTotalPageFile", ctypes.c_ulonglong),
        ("ullAvailPageFile", ctypes.c_ulonglong),
        ("ullTotalVirtual", ctypes.c_ulonglong),
        ("ullAvailVirtual", ctypes.c_ulonglong),
        ("ullAvailExtendedVirtual", ctypes.c_ulonglong),
    ]


def memory_snapshot():
    status = MEMORYSTATUSEX()
    status.dwLength = ctypes.sizeof(MEMORYSTATUSEX)
    if not ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status)):
        return None
    mb = 1024 * 1024
    return {
        "memory_load_percent": int(status.dwMemoryLoad),
        "avail_phys_mb": int(status.ullAvailPhys // mb),
        "total_phys_mb": int(status.ullTotalPhys // mb),
        "avail_commit_mb": int(status.ullAvailPageFile // mb),
        "commit_limit_mb": int(status.ullTotalPageFile // mb),
    }


def load_queries(path):
    text = Path(path).read_text(encoding="utf-8")
    queries = [line.strip() for line in text.splitlines() if line.strip() and not line.strip().startswith("#")]
    if not queries:
        raise SystemExit(f"no queries in {path}")
    return queries


def run_checked(cmd, timeout, what):
    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, encoding="utf-8", errors="replace")
    if proc.returncode != 0:
        raise RuntimeError(f"{what} failed with exit code {proc.returncode}: {proc.stderr.strip()[:500]}")
    return proc


def run_build(exe, root, index):
    proc = run_checked([str(exe), "build", root, "--out", str(index)], 1800, "saqr-find build")
    stats = {}
    for line in proc.stdout.splitlines():
        if ":" not in line:
            continue
        key, value = line.split(":", 1)
        key = key.strip()
        value = value.strip()
        try:
            stats[key] = int(value)
        except ValueError:
            try:
                stats[key] = float(value)
            except ValueError:
                stats[key] = value
    print("build:", proc.stdout.strip().replace("\n", "; "), flush=True)
    return stats


def run_saqr_bench(exe, index, queries_file, runs, scan, expected_queries):
    cmd = [
        str(exe),
        "bench",
        str(index),
        "--queries",
        str(queries_file),
        "--runs",
        str(runs),
        "--scan",
        scan,
        "--n",
        "20",
    ]
    proc = run_checked(cmd, 900, f"saqr-find bench --scan {scan}")
    data = json.loads(proc.stdout)
    queries = [entry["query"] for entry in data["queries"]]
    if queries != expected_queries:
        raise RuntimeError(f"bench query list mismatch for scan {scan}")
    return data


def run_cold_start(exe, index, queries, cold_runs):
    per_query = []
    all_samples = []
    for query in queries:
        samples = []
        last_error = None
        attempts = 0
        while len(samples) < cold_runs and attempts < cold_runs * 4:
            attempts += 1
            started = time.perf_counter()
            try:
                proc = subprocess.run(
                    [str(exe), "query", str(index), query, "--n", "20"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.PIPE,
                    timeout=120,
                )
            except subprocess.TimeoutExpired:
                last_error = "cold start query timed out"
                time.sleep(2.0)
                continue
            elapsed_ms = (time.perf_counter() - started) * 1000.0
            if proc.returncode == 0:
                samples.append(elapsed_ms)
                last_error = None
            else:
                last_error = proc.stderr.decode(errors="replace")[:300]
                time.sleep(2.0)
        all_samples.extend(samples)
        entry = {
            "query": query,
            "runs": len(samples),
            "p50_ms": round(statistics.median(samples), 2) if samples else None,
            "min_ms": round(min(samples), 2) if samples else None,
            "max_ms": round(max(samples), 2) if samples else None,
            "attempts": attempts,
            "error": last_error,
        }
        per_query.append(entry)
    return {
        "method": "fresh process wall clock for saqr-find query (load index + first query); OS file cache warm",
        "runs_per_query": cold_runs,
        "p50_ms_overall": round(statistics.median(all_samples), 2) if all_samples else None,
        "per_query": per_query,
    }


def powershell_terms(query):
    return [term for term in query.split() if term]


def run_powershell_query(ps1_path, root, query, timeout):
    terms = powershell_terms(query)
    filter_index = max(range(len(terms)), key=lambda i: len(terms[i]))
    filter_term = terms[filter_index]
    rest = terms[:filter_index] + terms[filter_index + 1 :]
    cmd = [
        "powershell.exe",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        str(ps1_path),
        "-Root",
        root,
        "-Filter",
        f"*{filter_term}*",
        "-Rest",
        "\x01".join(rest),
    ]
    result = {
        "query": query,
        "count": None,
        "seconds": None,
        "display": None,
        "timed_out": False,
        "filter": f"*{filter_term}*",
        "extra_name_terms": rest,
        "error": None,
    }
    try:
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=timeout,
            encoding="utf-8",
            errors="replace",
        )
    except subprocess.TimeoutExpired:
        result["timed_out"] = True
        result["display"] = f">{timeout:g} s"
        return result
    if proc.returncode != 0:
        result["error"] = proc.stderr.strip()[:300] or f"exit code {proc.returncode}"
        return result
    for line in proc.stdout.splitlines():
        parts = line.split("\t")
        if len(parts) >= 3 and parts[0] == "SAQRPS":
            seconds = float(parts[1])
            count = int(parts[2])
            result["seconds"] = seconds
            result["count"] = count
            result["display"] = f"{seconds:.3f} s"
            return result
    result["error"] = proc.stderr.strip()[:300] or "no result line from PowerShell"
    return result


def build_windows_search_sql(query):
    terms = [term for term in query.split() if term]
    conditions = []
    for term in terms:
        escaped = term.replace("'", "''")
        conditions.append(f"System.FileName LIKE '%{escaped}%'")
    return "SELECT System.ItemPathDisplay FROM SystemIndex WHERE " + " AND ".join(conditions)


def run_windows_search_query(ps1_path, query, timeout):
    sql = build_windows_search_sql(query)
    result = {
        "query": query,
        "sql": sql,
        "count": None,
        "seconds": None,
        "display": None,
        "timed_out": False,
        "error": None,
    }
    cmd = [
        "powershell.exe",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        str(ps1_path),
        "-Sql",
        sql,
    ]
    try:
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            timeout=timeout,
            encoding="utf-8",
            errors="replace",
        )
    except subprocess.TimeoutExpired:
        result["timed_out"] = True
        result["display"] = f">{timeout:g} s"
        return result
    if proc.returncode != 0:
        result["error"] = proc.stderr.strip()[:300] or f"exit code {proc.returncode}"
        return result
    for line in proc.stdout.splitlines():
        parts = line.split("\t")
        if len(parts) >= 3 and parts[0] == "SAQRWS":
            seconds = float(parts[1])
            count = int(parts[2])
            result["seconds"] = seconds
            result["count"] = count
            result["display"] = f"{seconds:.3f} s"
            return result
        if len(parts) >= 2 and parts[0] == "SAQRWSERR":
            result["error"] = parts[1][:300]
            return result
    result["error"] = proc.stderr.strip()[:300] or "no result line from Windows Search"
    return result


def fmt_count(value):
    return "n/a" if value is None else str(value)


def fmt_seconds(entry):
    if entry is None:
        return "n/a"
    if entry.get("timed_out"):
        return entry["display"]
    if entry.get("error"):
        return "error"
    return entry["display"] if entry.get("display") else "n/a"


def render_markdown(results):
    lines = []
    root = results["root"]
    lines.append(f"# saqr-find benchmark: `{root}`")
    lines.append("")
    lines.append(f"Generated: {results['generated_at']}")
    lines.append("")
    environment = results.get("environment") or {}
    snapshots = environment.get("snapshots") or {}
    if snapshots.get("start") and snapshots.get("end"):
        start_snapshot = snapshots["start"]
        end_snapshot = snapshots["end"]
        lines.append(
            f"Environment: {environment.get('cpu_count')} logical CPUs; "
            f"available physical memory {start_snapshot['avail_phys_mb']} MB at start and {end_snapshot['avail_phys_mb']} MB at end; "
            f"available commit {start_snapshot['avail_commit_mb']} MB at start and {end_snapshot['avail_commit_mb']} MB at end."
        )
        lines.append("")
    if results.get("build"):
        build = results["build"]
        lines.append(
            "Build: "
            + f"{build.get('entries', 'n/a')} entries, "
            + f"{build.get('dirs', 'n/a')} dirs, "
            + f"{build.get('denied', 'n/a')} denied, "
            + f"{build.get('seconds', 'n/a')} s total, "
            + f"{build.get('ram_mb', 'n/a')} MB RAM, "
            + f"{build.get('bytes_per_entry', 'n/a')} bytes/entry"
        )
        lines.append("")
    lines.append(
        f"Warm saqr-find timings use {results['runs_per_query']} in-RAM runs per query. "
        f"Cold start is the median of {results['saqr_find']['cold_start']['runs_per_query']} fresh processes per query."
    )
    lines.append("")
    lines.append(
        "| Query | saqr hits | saqr p50 us | saqr p95 us | saqr cold ms | PowerShell hits | PowerShell time | Windows Search hits | Windows Search time |"
    )
    lines.append("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for row in results["comparison"]:
        cold_value = row["timings"]["saqr_find_cold_ms"]
        cold_text = "n/a" if cold_value is None else f"{cold_value:.2f}"
        lines.append(
            "| `{query}` | {saqr_count} | {p50:.2f} | {p95:.2f} | {cold} | {ps_count} | {ps_time} | {ws_count} | {ws_time} |".format(
                query=row["query"],
                saqr_count=fmt_count(row["counts"]["saqr_find"]),
                p50=row["timings"]["saqr_find_p50_us"],
                p95=row["timings"]["saqr_find_p95_us"],
                cold=cold_text,
                ps_count=fmt_count(row["counts"]["powershell"]),
                ps_time=row["timings"]["powershell_display"] or "n/a",
                ws_count=fmt_count(row["counts"]["windows_search"]),
                ws_time=row["timings"]["windows_search_display"] or "n/a",
            )
        )
    lines.append("")
    lines.append("## Threading measurement")
    lines.append("")
    lines.append("Warm in-RAM p50 latency in microseconds by scan mode, same index and runs.")
    lines.append("")
    lines.append("| Query | sequential p50 us | parallel p50 us | auto p50 us |")
    lines.append("| --- | ---: | ---: | ---: |")
    for row in results["saqr_find"]["threading"]["rows"]:
        lines.append(
            f"| `{row['query']}` | {row['sequential_p50_us']:.2f} | {row['parallel_p50_us']:.2f} | {row['auto_p50_us']:.2f} |"
        )
    lines.append("")
    lines.append("## Notes")
    lines.append("")
    for note in results["notes"]:
        lines.append(f"- {note}")
    lines.append("")
    return "\n".join(lines)


def parse_args(argv):
    parser = argparse.ArgumentParser(description="Compare saqr-find with PowerShell and Windows Search.")
    parser.add_argument("--root", required=True, help="Root to index and search, for example D:\\")
    parser.add_argument(
        "--index",
        default=str(Path(tempfile.gettempdir()) / "saqr-find-bench.idx"),
        help="Index file produced by saqr-find build, default in the temp folder",
    )
    parser.add_argument("--exe", default=None, help="Path to saqr-find.exe")
    parser.add_argument("--queries", default=str(SCRIPT_DIR / "queries.txt"), help="Query list, one per line")
    parser.add_argument("--runs", type=int, default=50, help="Warm in-RAM runs per query")
    parser.add_argument("--cold-runs", type=int, default=3, help="Fresh processes per query for cold start")
    parser.add_argument("--ps-timeout", type=float, default=120.0, help="PowerShell timeout in seconds per query")
    parser.add_argument("--ws-timeout", type=float, default=120.0, help="Windows Search timeout in seconds per query")
    parser.add_argument("--out-json", default=str(SCRIPT_DIR / "bench-results.json"))
    parser.add_argument("--out-md", default=str(SCRIPT_DIR / "bench-results.md"))
    parser.add_argument("--resume", action="store_true", help="Reuse completed phase results from the state file")
    parser.add_argument("--state", default=None, help="State file path, default derived from --out-json")
    parser.add_argument("--rebuild", action="store_true", help="Rebuild the index before benchmarking")
    parser.add_argument("--skip-powershell", action="store_true", help="Skip the PowerShell baseline")
    parser.add_argument("--skip-windows-search", action="store_true", help="Skip the Windows Search baseline")
    parser.add_argument("--skip-threading", action="store_true", help="Skip sequential and parallel extra bench runs")
    return parser.parse_args(argv)


def load_state(path, signature, resume):
    if resume and path.is_file():
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            data = None
        if isinstance(data, dict) and data.get("signature") == signature:
            print(f"resuming from {path}", flush=True)
            return data
    return {"signature": signature}


def save_state(path, state):
    temp = path.with_name(path.name + ".tmp")
    temp.write_text(json.dumps(state, indent=2, ensure_ascii=True), encoding="utf-8")
    os.replace(temp, path)


def skipped_powershell(query):
    return {
        "query": query,
        "count": None,
        "seconds": None,
        "display": None,
        "timed_out": False,
        "filter": None,
        "extra_name_terms": [],
        "error": "skipped",
    }


def skipped_windows_search(query):
    return {
        "query": query,
        "sql": build_windows_search_sql(query),
        "count": None,
        "seconds": None,
        "display": None,
        "timed_out": False,
        "error": "skipped",
    }


def reusable_entry(entry, query):
    if not isinstance(entry, dict) or entry.get("query") != query:
        return False
    if entry.get("timed_out"):
        return True
    return entry.get("error") is None and entry.get("count") is not None


def main(argv=None):
    args = parse_args(argv)
    exe = resolve_exe(args.exe)
    index = Path(args.index)
    queries_file = Path(args.queries)
    queries = load_queries(queries_file)
    root = args.root.replace("/", "\\")
    if re.fullmatch(r"[A-Za-z]:", root):
        root += "\\"
    print(f"root={root} queries={len(queries)} runs={args.runs} exe={exe}", flush=True)

    state_path = Path(args.state) if args.state else Path(args.out_json).with_suffix(".state.json")
    snapshots = {"start": memory_snapshot()}
    build_stats = None
    if args.rebuild or not index.is_file():
        build_stats = run_build(exe, root, index)
        snapshots["after_build"] = memory_snapshot()
    else:
        print(f"using existing index {index} ({index.stat().st_size / (1024 * 1024):.2f} MiB)", flush=True)

    index_stat = index.stat()
    signature = {
        "format": 1,
        "root": root,
        "index_path": str(index.resolve()),
        "index_size": index_stat.st_size,
        "index_mtime_ns": index_stat.st_mtime_ns,
        "queries": queries,
        "runs": args.runs,
        "cold_runs": args.cold_runs,
        "ps_timeout": args.ps_timeout,
        "ws_timeout": args.ws_timeout,
        "exe": str(exe.resolve()),
        "skip_powershell": args.skip_powershell,
        "skip_windows_search": args.skip_windows_search,
        "skip_threading": args.skip_threading,
    }
    state = load_state(state_path, signature, args.resume)
    saved_snapshots = state.get("snapshots")
    if isinstance(saved_snapshots, dict) and isinstance(saved_snapshots.get("start"), dict):
        snapshots = saved_snapshots
    state["snapshots"] = snapshots
    if build_stats is not None:
        state["build"] = build_stats
    build_stats = state.get("build") if isinstance(state.get("build"), dict) else build_stats
    save_state(state_path, state)

    warm_state = state.get("warm") if isinstance(state.get("warm"), dict) else {}
    warm_ready = isinstance(warm_state.get("auto"), dict) and (
        args.skip_threading or (isinstance(warm_state.get("seq"), dict) and isinstance(warm_state.get("par"), dict))
    )
    if warm_ready:
        print("saqr-find warm bench (cached)", flush=True)
        auto = warm_state["auto"]
        seq = warm_state.get("seq")
        par = warm_state.get("par")
    else:
        print("saqr-find bench (auto)", flush=True)
        auto = run_saqr_bench(exe, index, queries_file, args.runs, "auto", queries)
        seq = None
        par = None
        if not args.skip_threading:
            print("saqr-find bench (sequential)", flush=True)
            seq = run_saqr_bench(exe, index, queries_file, args.runs, "seq", queries)
            print("saqr-find bench (parallel)", flush=True)
            par = run_saqr_bench(exe, index, queries_file, args.runs, "par", queries)
        state["warm"] = {"auto": auto, "seq": seq, "par": par}
        save_state(state_path, state)
    for entry in auto["queries"]:
        if seq is not None:
            seq_count = next(item["count"] for item in seq["queries"] if item["query"] == entry["query"])
            par_count = next(item["count"] for item in par["queries"] if item["query"] == entry["query"])
            if seq_count != entry["count"] or par_count != entry["count"]:
                raise RuntimeError(f"scan mode count mismatch for query {entry['query']}")
        print(
            f"  {entry['query']!r}: hits={entry['count']} p50={entry['p50_us']:.2f} us p95={entry['p95_us']:.2f} us",
            flush=True,
        )
    auto_by_query = {entry["query"]: entry for entry in auto["queries"]}
    snapshots["after_warm_bench"] = memory_snapshot()
    save_state(state_path, state)

    cold_cached = state.get("cold") if isinstance(state.get("cold"), dict) else None
    cold_ready = False
    if cold_cached is not None:
        per_query = cold_cached.get("per_query")
        if isinstance(per_query, list) and len(per_query) == len(queries):
            cold_ready = all(
                isinstance(entry, dict)
                and entry.get("query") == query
                and entry.get("p50_ms") is not None
                and entry.get("runs") == args.cold_runs
                for entry, query in zip(per_query, queries)
            )
    if cold_ready:
        print("saqr-find cold start (cached)", flush=True)
        cold = cold_cached
    else:
        print(f"saqr-find cold start ({args.cold_runs} fresh processes per query)", flush=True)
        cold = run_cold_start(exe, index, queries, args.cold_runs)
        state["cold"] = cold
        save_state(state_path, state)
    cold_by_query = {entry["query"]: entry for entry in cold["per_query"]}
    for entry in cold["per_query"]:
        p50_text = "n/a" if entry["p50_ms"] is None else f"{entry['p50_ms']:.2f} ms"
        print(f"  {entry['query']!r}: cold p50={p50_text}", flush=True)
    snapshots["after_cold_start"] = memory_snapshot()
    save_state(state_path, state)

    with tempfile.TemporaryDirectory(prefix="saqr-find-bench-") as temp_dir:
        temp_path = Path(temp_dir)
        ps_gci_path = temp_path / "gci_query.ps1"
        ps_ws_path = temp_path / "ws_query.ps1"
        ps_gci_path.write_text(PS_GCI_SCRIPT, encoding="utf-8")
        ps_ws_path.write_text(PS_WS_SCRIPT, encoding="utf-8")

        ws_state = state.get("windows_search") if isinstance(state.get("windows_search"), dict) else {}
        state["windows_search"] = ws_state
        windows_search_results = []
        for position, query in enumerate(queries, start=1):
            cached = ws_state.get(query)
            if args.skip_windows_search:
                print(f"Windows Search {position}/{len(queries)}: {query!r} (skipped)", flush=True)
                entry = skipped_windows_search(query)
                ws_state[query] = entry
            elif reusable_entry(cached, query):
                print(f"Windows Search {position}/{len(queries)}: {query!r} (cached)", flush=True)
                entry = cached
            else:
                print(f"Windows Search {position}/{len(queries)}: {query!r}", flush=True)
                entry = None
                for attempt in range(3):
                    entry = run_windows_search_query(ps_ws_path, query, args.ws_timeout)
                    if entry["timed_out"] or entry["error"] is None:
                        break
                    time.sleep(3.0)
                ws_state[query] = entry
                save_state(state_path, state)
            windows_search_results.append(entry)
            print(f"  hits={entry['count']} time={fmt_seconds(entry)}", flush=True)
        snapshots["after_windows_search"] = memory_snapshot()
        save_state(state_path, state)

        ps_state = state.get("powershell") if isinstance(state.get("powershell"), dict) else {}
        state["powershell"] = ps_state
        powershell_results = []
        for position, query in enumerate(queries, start=1):
            cached = ps_state.get(query)
            if args.skip_powershell:
                print(f"PowerShell {position}/{len(queries)}: {query!r} (skipped)", flush=True)
                entry = skipped_powershell(query)
                ps_state[query] = entry
            elif reusable_entry(cached, query):
                print(f"PowerShell {position}/{len(queries)}: {query!r} (cached)", flush=True)
                entry = cached
            else:
                print(f"PowerShell {position}/{len(queries)}: {query!r}", flush=True)
                entry = None
                for attempt in range(3):
                    entry = run_powershell_query(ps_gci_path, root, query, args.ps_timeout)
                    if entry["timed_out"] or entry["error"] is None:
                        break
                    time.sleep(3.0)
                ps_state[query] = entry
                save_state(state_path, state)
            powershell_results.append(entry)
            print(f"  hits={entry['count']} time={fmt_seconds(entry)}", flush=True)
        snapshots["after_powershell"] = memory_snapshot()
        snapshots["end"] = snapshots["after_powershell"] or snapshots.get("start")
        save_state(state_path, state)

    ps_by_query = {entry["query"]: entry for entry in powershell_results}
    ws_by_query = {entry["query"]: entry for entry in windows_search_results}

    comparison = []
    for query in queries:
        warm = auto_by_query[query]
        ps_entry = ps_by_query[query]
        ws_entry = ws_by_query[query]
        comparison.append(
            {
                "query": query,
                "counts": {
                    "saqr_find": warm["count"],
                    "powershell": ps_entry["count"],
                    "windows_search": ws_entry["count"],
                },
                "timings": {
                    "saqr_find_p50_us": warm["p50_us"],
                    "saqr_find_p95_us": warm["p95_us"],
                    "saqr_find_min_us": warm["min_us"],
                    "saqr_find_max_us": warm["max_us"],
                    "saqr_find_cold_ms": cold_by_query[query]["p50_ms"],
                    "powershell_seconds": ps_entry["seconds"],
                    "powershell_display": fmt_seconds(ps_entry),
                    "windows_search_seconds": ws_entry["seconds"],
                    "windows_search_display": fmt_seconds(ws_entry),
                },
            }
        )

    threading_rows = []
    if seq is not None and par is not None:
        seq_by_query = {entry["query"]: entry for entry in seq["queries"]}
        par_by_query = {entry["query"]: entry for entry in par["queries"]}
        for query in queries:
            threading_rows.append(
                {
                    "query": query,
                    "sequential_p50_us": seq_by_query[query]["p50_us"],
                    "parallel_p50_us": par_by_query[query]["p50_us"],
                    "auto_p50_us": auto_by_query[query]["p50_us"],
                    "sequential_p95_us": seq_by_query[query]["p95_us"],
                    "parallel_p95_us": par_by_query[query]["p95_us"],
                    "auto_p95_us": auto_by_query[query]["p95_us"],
                }
            )

    notes = [
        "saqr-find counts are exact total matches in the index; warm p50 and p95 are in-RAM query latency over the configured runs, excluding index load.",
        "saqr-find cold start is fresh-process wall clock for the query command (index load plus first query), median of the configured fresh launches per query. The OS file cache is warm; this is not a disk-cold measurement.",
        "PowerShell single-term queries run Get-ChildItem -Path <root> -Recurse -Filter *term* -ErrorAction SilentlyContinue -Force. Multi-term queries pass the longest term to -Filter and require the remaining terms in Name via Where-Object, matching saqr-find all-terms-in-name semantics. Each query is capped at the configured timeout; timeouts are recorded as >timeout.",
        "PowerShell -Filter uses provider wildcard semantics and can match 8.3 short-name aliases, so its counts can differ slightly from literal substring counts.",
        "Windows Search runs SELECT System.ItemPathDisplay FROM SystemIndex WHERE System.FileName LIKE '%term%' (with AND for multiple terms) through ADODB. Windows Search only covers locations configured in Windows Search indexing options, so its counts and timings reflect indexed coverage on the tested root, not a full-drive scan.",
        "No file names are stored in this markdown file or in bench-results.json; only counts and timings are recorded.",
        "saqr-find warm and cold phases run first, then Windows Search and PowerShell in separate processes; system load can change between phases and is partially visible in the memory snapshots.",
        "Environment snapshots record available physical memory and commit at phase boundaries; query timings are wall-clock measurements and include any load from other processes on the machine.",
    ]

    results = {
        "generated_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "root": root,
        "index_file_mb": round(index.stat().st_size / (1024 * 1024), 2),
        "queries": queries,
        "runs_per_query": args.runs,
        "build": build_stats,
        "environment": {
            "cpu_count": os.cpu_count(),
            "snapshots": snapshots,
        },
        "saqr_find": {
            "warm": auto["queries"],
            "load_ms_in_bench_process": auto["load_ms"],
            "cold_start": cold,
            "threading": {
                "sequential": seq["queries"] if seq is not None else None,
                "parallel": par["queries"] if par is not None else None,
                "rows": threading_rows,
            },
        },
        "powershell": powershell_results,
        "windows_search": windows_search_results,
        "comparison": comparison,
        "notes": notes,
    }

    json_text = json.dumps(results, indent=2, ensure_ascii=True) + "\n"
    markdown_text = render_markdown(results)
    Path(args.out_json).write_text(json_text, encoding="utf-8")
    Path(args.out_md).write_text(markdown_text, encoding="utf-8")
    try:
        state_path.unlink()
    except OSError:
        pass
    print("", flush=True)
    print(markdown_text, flush=True)
    print(f"wrote {args.out_json} and {args.out_md}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
