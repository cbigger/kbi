#!/usr/bin/env python3
"""Phase 2 live-host checks (docs/plans/phase-2-plan.md, section 6).

Run as root in a disposable VM, from the repository root, after building:

    cargo build --release -p kbi-kernel -p kbi-cli -p kbi-core-fs
    sudo KBI_LIVE_DISPOSABLE=1 python3 scripts/live/phase2.py

It installs the kernel, `kbi` and core-fs with their units, as test setup
(platform install arrives in Phase 4), creates one test agent, and checks the
lifecycle on the real systemd. Each check prints PASS or FAIL with what was
observed. It changes the system and does not undo the changes: use a
disposable VM.
"""

import json
import shutil
import subprocess
import time
from pathlib import Path

from common import (AGENT, CORE_FS, UNITS, Agent, audit_events, check, core_fs_for,
                    ensure_agent, install, main, sh, state, wait_for)

IDLE_SECS = 3


def setup(bin_dir):
    install(bin_dir, {"idle_timeout_secs": IDLE_SECS})
    home = ensure_agent(AGENT)
    hello = home / "hello.txt"
    hello.write_text("hello from the live host\n")
    shutil.chown(hello, AGENT, AGENT)
    core_fs_for(AGENT)


def check_ready():
    sh("systemctl", "start", "kbi-kernel.service")
    st = state("kbi-kernel.service")
    sub = sh("systemctl", "show", "-P", "SubState", "kbi-kernel.service")
    others = [u for u in ("kbi-policy.service", "kbi-registry.service",
                          "kbi-sampling.service", "kbi-agent-gw.service")
              if state(u) == "active"]
    check(st == "active" and sub == "running" and not others, "kernel-ready",
          f"{st}/{sub}; running system servers: {others or 'none'}")


def check_end_to_end():
    before = state(CORE_FS + ".service")
    a = Agent()
    init = a.start()
    listed = a.call("tools/list")
    names = [t["name"] for t in listed.get("result", {}).get("tools", [])]
    read = a.tool("core-fs__read_file", {"path": "hello.txt"})
    after = state(CORE_FS + ".service")
    text = read.get("result", {}).get("content", [{}])[0].get("text", "")
    check(init.get("result", {}).get("protocolVersion") == "2025-11-25"
          and "core-fs__read_file" in names
          and text == "hello from the live host\n",
          "end-to-end", f"tools: {names}; read: {text!r}")
    check(before != "active" and after == "active", "socket-activation",
          f"core-fs before: {before}, after: {after}")
    return a


def check_malformed(a):
    a.send_raw("{not json")
    err = a.recv()
    ping = a.call("ping")
    check(err.get("error", {}).get("code") == -32700 and ping.get("result") == {},
          "malformed-input",
          f"error {err.get('error', {}).get('code')}, then ping {ping.get('result')}")


def check_audit(since):
    events = [e for e, _ in audit_events(since)]
    order = ["agent-connected", "session-opened", "session-ready"]
    try:
        idx = [events.index(name) for name in order]
        ok = idx == sorted(idx)
    except ValueError:
        ok = False
    check(ok, "audit-order", f"first events: {events[:6]}")


def check_idle_release(a):
    a.close()
    stopped = wait_for(lambda: state(CORE_FS + ".service") != "active", IDLE_SECS + 15)
    check(stopped, "idle-release", f"core-fs after the client left: {state(CORE_FS + '.service')}")
    b = Agent()
    b.start()
    read = b.tool("core-fs__read_file", {"path": "hello.txt"})
    again = state(CORE_FS + ".service")
    check("result" in read and again == "active", "reactivation",
          f"core-fs on the next call: {again}")
    b.close()


def check_cache():
    cache = Path("/var/lib/kbi/kernel/listings/core-fs.json")
    if not cache.exists():
        check(False, "listing-cache", f"{cache} was not written")
        return
    wait_for(lambda: state(CORE_FS + ".service") != "active", IDLE_SECS + 15)
    sh("systemctl", "restart", "kbi-kernel.service")
    a = Agent()
    a.start()
    listed = a.call("tools/list")
    names = [t["name"] for t in listed.get("result", {}).get("tools", [])]
    st = state(CORE_FS + ".service")
    a.close()
    check("core-fs__read_file" in names and st != "active", "listing-cache",
          f"tools after a kernel restart: {len(names)}; core-fs: {st}")


def check_failure_and_reset():
    broken = UNITS / f"{CORE_FS}.service.d" / "90-broken.conf"
    broken.write_text("[Unit]\nStartLimitIntervalSec=60\nStartLimitBurst=2\n"
                      "[Service]\nExecStart=\nExecStart=/bin/false\nRestart=no\n")
    sh("systemctl", "daemon-reload")
    a = Agent()
    a.start()
    seen = ""
    end = time.time() + 40
    while time.time() < end:
        r = a.tool("core-fs__read_file", {"path": "hello.txt"})
        seen = json.dumps(r.get("error", {}).get("data", ""))
        if "start limit reached" in seen:
            break
        time.sleep(1.5)
    hint = f"kbi server reset core-fs --agent {AGENT}"
    check("start limit reached" in seen and hint in seen, "failure-reported", seen[:200])

    broken.unlink()
    sh("systemctl", "daemon-reload")
    reset = subprocess.run(["kbi", "server", "reset", "core-fs", "--agent", AGENT],
                           capture_output=True, text=True)
    ok = False
    end = time.time() + 40
    while reset.returncode == 0 and time.time() < end:
        r = a.tool("core-fs__read_file", {"path": "hello.txt"})
        if "result" in r:
            ok = True
            break
        time.sleep(1.5)
    check(ok, "server-reset",
          f"kbi server reset: exit {reset.returncode} {reset.stdout.strip()} {reset.stderr.strip()}")
    a.close()


def check_non_agent_refused():
    r = subprocess.run(["runuser", "-u", "nobody", "--", "kbi", "connect"],
                       input="", capture_output=True, text=True, timeout=10)
    check(r.returncode != 0 and "not an agent" in r.stderr, "non-agent-refused",
          f"exit {r.returncode}: {r.stderr.strip()[:120]}")


def checks(since):
    check_ready()
    a = check_end_to_end()
    check_malformed(a)
    check_audit(since)
    check_idle_release(a)
    check_cache()
    check_failure_and_reset()
    check_non_agent_refused()


if __name__ == "__main__":
    main(__doc__, setup, checks)
