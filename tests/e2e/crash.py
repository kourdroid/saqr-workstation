"""Kill the real controller while it manages a worker, restart it, and read priorities from Windows.

Usage: python tests/e2e/crash.py <saqr.exe> <burn.exe>
Needs the installed SAQR closed (one instance per session). Runs in a temp folder and only its own
burn.exe is eligible, so no other process can be changed.
"""
import ctypes as c, ctypes.wintypes as w, shutil, subprocess, sys, tempfile, time
from pathlib import Path
import psutil

u, k = c.WinDLL("user32"), c.WinDLL("kernel32")
u.FindWindowW.restype = u.GetForegroundWindow.restype = w.HWND
u.GetWindowTextW.argtypes = [w.HWND, w.LPWSTR, c.c_int]
u.PostMessageW.argtypes = [w.HWND, w.UINT, w.WPARAM, w.LPARAM]
k.OpenThread.restype = w.HANDLE
k.GetThreadPriority.argtypes = [w.HANDLE]

def title():
    buf = c.create_unicode_buffer(512)
    u.GetWindowTextW(u.FindWindowW("SAQR", None), buf, 512)
    return buf.value

def wait(check, limit, what):
    end = time.monotonic() + limit
    while time.monotonic() < end:
        if (r := check()):
            return r
        time.sleep(0.02)
    sys.exit(f"FAIL: timed out waiting for {what}. Priorities {levels()}. Status: {title()}")

def levels():
    return [k.GetThreadPriority(t) for t in threads]

saqr, burn = (Path(a).resolve() for a in sys.argv[1:3])
threads = []
if u.FindWindowW("SAQR", None):
    sys.exit("Close the installed SAQR first.")
with tempfile.TemporaryDirectory(prefix="saqr-crash-", ignore_cleanup_errors=True) as tmp:
    folder = Path(tmp)
    app, worker = shutil.copy2(saqr, folder / "saqr.exe"), shutil.copy2(burn, folder / "burn.exe")
    (folder / "workers.txt").write_text(str(worker), encoding="utf-8")
    (folder / "desktop.txt").write_text("", encoding="utf-8")
    # Whatever is in front counts as the game, so the gaming rules apply.
    seen = {p.info["exe"] for p in psutil.process_iter(["exe"]) if p.info["exe"]} - {str(worker), str(app)}
    (folder / "games.txt").write_text("\n".join(sorted(seen)), encoding="utf-8")
    # Everything running counts as a game, this script included, and a game's own children are never
    # slowed. Start the worker through a cmd that exits at once so it has no living parent.
    starter = subprocess.Popen(["cmd", "/d", "/c", "start", "", "/b", str(worker)], stdout=subprocess.PIPE,
                               creationflags=subprocess.CREATE_NO_WINDOW | 0x20)
    first = second = job = None
    try:
        assert starter.stdout.readline()
        starter.wait(5)
        job = next(p for p in psutil.process_iter(["exe"]) if p.info["exe"] == str(worker))
        time.sleep(1)
        # Windows adds loader threads of its own, so ask it for the full list.
        ids = [t.id for t in psutil.Process(job.pid).threads()]
        threads = [k.OpenThread(0x40 | 0x20, False, t) for t in ids]
        assert threads and all(threads) and set(levels()) == {0}, levels()
        # One thread belongs to somebody else. SAQR must never touch it.
        assert k.SetThreadPriority(w.HANDLE(threads[0]), 1)
        want = [1] + [-1] * (len(threads) - 1)
        first = subprocess.Popen([app], cwd=folder)
        wait(lambda: levels() == want, 20, "the worker to be lowered")
        listed = sorted(int(l.split()[2]) for l in (folder / "saqr-lowered.txt").read_text().splitlines()[1:])
        assert listed == sorted(ids[1:]), (listed, ids)
        first.kill(); first.wait(5)
        time.sleep(1)
        assert levels() == want, levels()
        print(f"After the kill: {levels()}  ledger matches all {len(listed)} lowered threads")
        # Somebody else changes a second thread while SAQR is gone.
        assert k.SetThreadPriority(w.HANDLE(threads[1]), 2)
        job_cpu = psutil.Process(job.pid)
        (folder / "workers.txt").write_text("", encoding="utf-8")
        second = subprocess.Popen([app], cwd=folder)
        want = [1, 2] + [0] * (len(threads) - 2)
        wait(lambda: levels() == want, 10, "recovery")
        status = wait(lambda: "recovered=" in title() and title(), 5, "the status line")
        assert f"recovered={len(threads) - 2} " in status, status
        assert not (folder / "saqr-lowered.txt").exists() and job_cpu.is_running()
        print(f"After restart:  {levels()}\nStatus: {status}\nPASS")
    finally:
        for p in (first, second):
            if p and p.poll() is None:
                u.PostMessageW(u.FindWindowW("SAQR", None), 0x10, 0, 0)
                try: p.wait(15)
                except subprocess.TimeoutExpired: p.kill()
        if job: job.kill()
