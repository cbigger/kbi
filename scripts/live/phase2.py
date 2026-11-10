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

import argparse
import json
import os
import pwd
import select
import shutil
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
AGENT = "kbi-live-agent"
CORE_FS = f"kbi-core-fs@{AGENT}"
IDLE_SECS = 3
results = []


def report(status, name, detail=""):
    results.append(status)
    print(f"{status:<5} {name:<28} {detail}", flush=True)


def sh(*args, check=True, capture=True):
    r = subprocess.run(args, capture_output=capture, text=True)
    if check and r.returncode != 0:
        raise RuntimeError(f"{' '.join(args)} failed: {r.stderr.strip()}")
    return r.stdout.strip() if capture else ""


def state(unit):
    return sh("systemctl", "show", "-P", "ActiveState", unit, check=False)


def wait_for(predicate, timeout, step=0.5):
    end = time.time() + timeout
    while time.time() < end:
        if predicate():
            return True
        time.sleep(step)
    return predicate()


class Agent:
    """An MCP client speaking through `kbi connect`, as `user`."""

    def __init__(self, user=AGENT):
        self.p = subprocess.Popen(
            ["runuser", "-u", user, "--", "kbi", "connect"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self.next = 0

    def send_raw(self, line):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()

    def recv(self, timeout=15):
        ready, _, _ = select.select([self.p.stdout], [], [], timeout)
        if not ready:
            raise TimeoutError("no reply within %ss" % timeout)
        line = self.p.stdout.readline()
        if not line:
            raise EOFError("kbi connect closed: " + self.p.stderr.read())
        return json.loads(line)

    def call(self, method, params=None, timeout=15):
        self.next += 1
        msg = {"jsonrpc": "2.0", "id": self.next, "method": method}
        if params is not None:
            msg["params"] = params
        self.send_raw(json.dumps(msg))
        while True:
            m = self.recv(timeout)
            if m.get("id") == self.next:
                return m

    def notify(self, method):
        self.send_raw(json.dumps({"jsonrpc": "2.0", "method": method}))

    def start(self):
        init = self.call(
            "initialize",
            {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "live"}},
        )
        self.notify("notifications/initialized")
        return init

    def tool(self, name, args):
        return self.call("tools/call", {"name": name, "arguments": args})

    def close(self):
        self.p.stdin.close()
        try:
            self.p.wait(10)
        except subprocess.TimeoutExpired:
            self.p.kill()


# ── setup ──────────────────────────────────────────────────────────────────


def install(bin_dir):
    for name in ("kbi-kernel", "kbi", "kbi-core-fs"):
        if not (bin_dir / name).exists():
            sys.exit(f"missing {bin_dir / name}: build with "
                     "cargo build --release -p kbi-kernel -p kbi-cli -p kbi-core-fs")
    os.makedirs("/usr/lib/kbi/servers", exist_ok=True)
    shutil.copy2(bin_dir / "kbi-kernel", "/usr/lib/kbi/kbi-kernel")
    shutil.copy2(bin_dir / "kbi-core-fs", "/usr/lib/kbi/servers/kbi-core-fs")
    shutil.copy2(bin_dir / "kbi", "/usr/bin/kbi")

    # Neither directory exists on a stock Debian install until something uses it.
    for d in ("/etc/sysusers.d", "/etc/tmpfiles.d", "/etc/systemd/system"):
        os.makedirs(d, exist_ok=True)
    shutil.copy2(REPO / "config/sysusers.d/kbi.conf", "/etc/sysusers.d/kbi.conf")
    shutil.copy2(REPO / "config/tmpfiles.d/kbi.conf", "/etc/tmpfiles.d/kbi.conf")
    sh("systemd-sysusers")
    sh("systemd-tmpfiles", "--create", "/etc/tmpfiles.d/kbi.conf")

    os.makedirs("/etc/kbi", exist_ok=True)
    toml = (REPO / "config/kernel.toml").read_text()
    toml = toml.replace("idle_timeout_secs = 300", f"idle_timeout_secs = {IDLE_SECS}")
    Path("/etc/kbi/kernel.toml").write_text(toml)
    shutil.copy2(REPO / "config/tiers.yaml", "/etc/kbi/tiers.yaml")

    units = Path("/etc/systemd/system")
    for unit in ("kbi-kernel.service", "kbi-kernel.socket", "kbi-kernel-control.socket"):
        shutil.copy2(REPO / "units" / unit, units / unit)
    for unit in ("kbi-core-fs@.service", "kbi-core-fs@.socket"):
        shutil.copy2(REPO / "units/instances" / unit, units / unit)

    try:
        pwd.getpwnam(AGENT)
    except KeyError:
        sh("useradd", "-m", "-G", "kbi-agents", AGENT)
    home = Path(pwd.getpwnam(AGENT).pw_dir)
    hello = home / "hello.txt"
    hello.write_text("hello from the live host\n")
    shutil.chown(hello, AGENT, AGENT)

    # The home binding kbi-apply renders from Phase 4 (ADR-0014 d10, d11).
    dropin = units / f"{CORE_FS}.service.d"
    dropin.mkdir(exist_ok=True)
    (dropin / "50-home.conf").write_text(
        f"[Service]\nBindPaths={home}\nWorkingDirectory={home}\nEnvironment=HOME={home}\n"
    )

    sh("systemctl", "daemon-reload")
    sh("systemctl", "stop", "kbi-kernel.service", CORE_FS + ".service", check=False)
    sh("rm", "-rf", "/var/lib/kbi/kernel/listings")
    sh("systemctl", "start", "kbi-kernel.socket", "kbi-kernel-control.socket")
    sh("systemctl", "start", CORE_FS + ".socket")


# ── checks ─────────────────────────────────────────────────────────────────


def check_ready(since):
    sh("systemctl", "start", "kbi-kernel.service")
    st = state("kbi-kernel.service")
    sub = sh("systemctl", "show", "-P", "SubState", "kbi-kernel.service")
    others = [u for u in ("kbi-policy.service", "kbi-registry.service",
                          "kbi-sampling.service", "kbi-agent-gw.service")
              if state(u) == "active"]
    if st == "active" and sub == "running" and not others:
        report("PASS", "kernel-ready", "active (running) with no system server running")
    else:
        report("FAIL", "kernel-ready", f"{st}/{sub}; running system servers: {others}")


def check_end_to_end():
    before = state(CORE_FS + ".service")
    a = Agent()
    init = a.start()
    listed = a.call("tools/list")
    names = [t["name"] for t in listed.get("result", {}).get("tools", [])]
    read = a.tool("core-fs__read_file", {"path": "hello.txt"})
    after = state(CORE_FS + ".service")
    text = read.get("result", {}).get("content", [{}])[0].get("text", "")
    ok = (init.get("result", {}).get("protocolVersion") == "2025-11-25"
          and "core-fs__read_file" in names
          and text == "hello from the live host\n")
    report("PASS" if ok else "FAIL", "end-to-end",
           f"tools: {names}; read: {text!r}")
    report("PASS" if before != "active" and after == "active" else "FAIL",
           "socket-activation", f"core-fs before: {before}, after: {after}")
    return a


def check_malformed(a):
    a.send_raw("{not json")
    err = a.recv()
    ping = a.call("ping")
    ok = err.get("error", {}).get("code") == -32700 and ping.get("result") == {}
    report("PASS" if ok else "FAIL", "malformed-input",
           f"error {err.get('error', {}).get('code')}, then ping {ping.get('result')}")


def check_audit(since):
    out = sh("journalctl", "-u", "kbi-kernel.service", "-o", "json", "--since", since, check=False)
    events = []
    for line in out.splitlines():
        try:
            e = json.loads(line)
        except ValueError:
            continue
        # tracing-journald prefixes event fields with F_ (MESSAGE excepted).
        event = e.get("F_EVENT") or e.get("EVENT")
        if e.get("MESSAGE") == "audit" and event:
            events.append(event)
    order = ["agent-connected", "session-opened", "session-ready"]
    try:
        idx = [events.index(name) for name in order]
        ok = idx == sorted(idx)
    except ValueError:
        ok = False
    report("PASS" if ok else "FAIL", "audit-order", f"first events: {events[:6]}")


def check_idle_release(a):
    a.close()
    stopped = wait_for(lambda: state(CORE_FS + ".service") != "active", IDLE_SECS + 15)
    report("PASS" if stopped else "FAIL", "idle-release",
           f"core-fs after the client left: {state(CORE_FS + '.service')}")
    b = Agent()
    b.start()
    read = b.tool("core-fs__read_file", {"path": "hello.txt"})
    again = state(CORE_FS + ".service")
    ok = "result" in read and again == "active"
    report("PASS" if ok else "FAIL", "reactivation", f"core-fs on the next call: {again}")
    b.close()


def check_cache():
    cache = Path("/var/lib/kbi/kernel/listings/core-fs.json")
    if not cache.exists():
        report("FAIL", "listing-cache", f"{cache} was not written")
        return
    wait_for(lambda: state(CORE_FS + ".service") != "active", IDLE_SECS + 15)
    sh("systemctl", "restart", "kbi-kernel.service")
    a = Agent()
    a.start()
    listed = a.call("tools/list")
    names = [t["name"] for t in listed.get("result", {}).get("tools", [])]
    st = state(CORE_FS + ".service")
    a.close()
    ok = "core-fs__read_file" in names and st != "active"
    report("PASS" if ok else "FAIL", "listing-cache",
           f"tools after a kernel restart: {len(names)}; core-fs: {st}")


def check_failure_and_reset():
    units = Path("/etc/systemd/system")
    broken = units / f"{CORE_FS}.service.d" / "90-broken.conf"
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
    report("PASS" if "start limit reached" in seen and hint in seen else "FAIL",
           "failure-reported", seen[:200])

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
    report("PASS" if ok else "FAIL", "server-reset",
           f"kbi server reset: exit {reset.returncode} {reset.stdout.strip()} {reset.stderr.strip()}")
    a.close()


def check_non_agent_refused():
    r = subprocess.run(["runuser", "-u", "nobody", "--", "kbi", "connect"],
                       input="", capture_output=True, text=True, timeout=10)
    ok = r.returncode != 0 and "not an agent" in r.stderr
    report("PASS" if ok else "FAIL", "non-agent-refused",
           f"exit {r.returncode}: {r.stderr.strip()[:120]}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--bin", type=Path, default=REPO / "target/release",
                    help="directory with kbi-kernel, kbi and kbi-core-fs")
    args = ap.parse_args()
    if os.geteuid() != 0:
        sys.exit("run as root")
    if os.environ.get("KBI_LIVE_DISPOSABLE") != "1":
        sys.exit("this changes the system: set KBI_LIVE_DISPOSABLE=1 in a disposable VM")

    print("== environment")
    print("systemd:", sh("systemctl", "--version").splitlines()[0])
    print("os:", sh("sh", "-c", ". /etc/os-release; echo $PRETTY_NAME"))
    since = sh("date", "+%Y-%m-%d %H:%M:%S")
    install(args.bin.resolve())
    print("\n== checks")
    check_ready(since)
    a = check_end_to_end()
    check_malformed(a)
    check_audit(since)
    check_idle_release(a)
    check_cache()
    check_failure_and_reset()
    check_non_agent_refused()
    passed, failed = results.count("PASS"), results.count("FAIL")
    print(f"\n== {passed} passed, {failed} failed")
    if failed:
        print("kernel log: journalctl -u kbi-kernel.service; "
              f"core-fs: journalctl -u {CORE_FS}.service")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
