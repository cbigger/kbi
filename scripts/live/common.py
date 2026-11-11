"""Shared setup and helpers for the live-host checks (scripts/live/README.md).

Every phase script installs the platform pieces it needs as test setup,
creates its test agents, runs its checks, and prints PASS or FAIL for each.
The scripts change the system and do not undo their changes: they are for
disposable VMs only.
"""

import argparse
import json
import os
import pwd
import re
import select
import shutil
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
AGENT = "kbi-live-agent"
CORE_FS = f"kbi-core-fs@{AGENT}"
UNITS = Path("/etc/systemd/system")
results = []


def report(status, name, detail=""):
    results.append(status)
    print(f"{status:<5} {name:<28} {detail}", flush=True)


def check(ok, name, detail=""):
    report("PASS" if ok else "FAIL", name, detail)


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
    """An MCP client speaking through `kbi connect`, as `user`.

    Output is read unbuffered, with the client's own line buffer: several
    messages often arrive together, and a buffered reader would hide all but
    the first from `select`. Notifications that arrive while waiting for a
    reply are kept in `notifications`, so a check can look for them later.
    """

    def __init__(self, user=AGENT):
        self.p = subprocess.Popen(
            ["runuser", "-u", user, "--", "kbi", "connect"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            bufsize=0,
        )
        self.fd = self.p.stdout.fileno()
        self.buf = b""
        self.eof = False
        self.next = 0
        self.notifications = []

    def send_raw(self, line):
        self.p.stdin.write((line + "\n").encode())
        self.p.stdin.flush()

    def _line(self, timeout):
        """The next line, or None at end of file. Raises TimeoutError."""
        end = time.time() + timeout
        while b"\n" not in self.buf:
            if self.eof:
                return None
            left = end - time.time()
            if left <= 0:
                raise TimeoutError("no message within %ss" % timeout)
            ready, _, _ = select.select([self.fd], [], [], left)
            if not ready:
                raise TimeoutError("no message within %ss" % timeout)
            chunk = os.read(self.fd, 65536)
            if not chunk:
                self.eof = True
                if not self.buf:
                    return None
                self.buf += b"\n"
            self.buf += chunk
        line, self.buf = self.buf.split(b"\n", 1)
        return line.decode()

    def recv(self, timeout=15):
        line = self._line(timeout)
        if line is None:
            raise EOFError("kbi connect closed: " + self.p.stderr.read().decode())
        return json.loads(line)

    def _keep(self, m):
        if "method" in m and "id" not in m:
            self.notifications.append(m["method"])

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
            self._keep(m)

    def wait_notification(self, method, timeout):
        """Whether `method` arrives within `timeout`, counting any already
        kept. Consumes the one it finds."""
        if method in self.notifications:
            self.notifications.remove(method)
            return True
        end = time.time() + timeout
        while time.time() < end:
            try:
                m = self.recv(max(0.1, end - time.time()))
            except TimeoutError:
                return False
            if m.get("method") == method:
                return True
            self._keep(m)
        return False

    def closed_by_kernel(self, timeout):
        """Whether the kernel ends the connection within `timeout`, reading
        and keeping whatever arrives before it does."""
        end = time.time() + timeout
        while True:
            try:
                line = self._line(max(0.1, end - time.time()))
            except TimeoutError:
                return False
            if line is None:
                return True
            self._keep(json.loads(line))
            if time.time() >= end:
                return False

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
        try:
            self.p.stdin.close()
        except BrokenPipeError:
            pass
        try:
            self.p.wait(10)
        except subprocess.TimeoutExpired:
            self.p.kill()


def ensure_agent(name, groups=()):
    """A test agent in kbi-agents, with a home directory. Returns the home."""
    try:
        pwd.getpwnam(name)
    except KeyError:
        sh("useradd", "-m", "-G", ",".join(("kbi-agents",) + tuple(groups)), name)
    return Path(pwd.getpwnam(name).pw_dir)


def install_file(src, dst):
    """Copy `src` to `dst` through a temporary file and a rename. Writing over
    a binary that is running fails with ETXTBSY; replacing it does not."""
    tmp = dst.with_name(f".{dst.name}.new")
    shutil.copy2(src, tmp)
    os.replace(tmp, dst)


def install(bin_dir, kernel_settings):
    """Install the binaries, platform accounts, configuration and units, and
    start the kernel's sockets. `kernel_settings` overrides integer keys of
    the shipped kernel.toml, such as `idle_timeout_secs`."""
    for name in ("kbi-kernel", "kbi", "kbi-core-fs"):
        if not (bin_dir / name).exists():
            sys.exit(f"missing {bin_dir / name}: build with "
                     "cargo build --release -p kbi-kernel -p kbi-cli -p kbi-core-fs")
    # A previous run leaves the kernel and core-fs running.
    sh("systemctl", "stop", "kbi-kernel.service", "kbi-core-fs@*.service", check=False)
    os.makedirs("/usr/lib/kbi/servers", exist_ok=True)
    install_file(bin_dir / "kbi-kernel", Path("/usr/lib/kbi/kbi-kernel"))
    install_file(bin_dir / "kbi-core-fs", Path("/usr/lib/kbi/servers/kbi-core-fs"))
    install_file(bin_dir / "kbi", Path("/usr/bin/kbi"))

    # Neither directory exists on a stock Debian install until something uses it.
    for d in ("/etc/sysusers.d", "/etc/tmpfiles.d", str(UNITS)):
        os.makedirs(d, exist_ok=True)
    shutil.copy2(REPO / "config/sysusers.d/kbi.conf", "/etc/sysusers.d/kbi.conf")
    shutil.copy2(REPO / "config/tmpfiles.d/kbi.conf", "/etc/tmpfiles.d/kbi.conf")
    sh("systemd-sysusers")
    sh("systemd-tmpfiles", "--create", "/etc/tmpfiles.d/kbi.conf")

    os.makedirs("/etc/kbi", exist_ok=True)
    toml = (REPO / "config/kernel.toml").read_text()
    for key, value in kernel_settings.items():
        toml, n = re.subn(rf"^{key} = \d+", f"{key} = {value}", toml, flags=re.M)
        if n != 1:
            sys.exit(f"kernel.toml has no single {key} line to override")
    Path("/etc/kbi/kernel.toml").write_text(toml)
    shutil.copy2(REPO / "config/tiers.yaml", "/etc/kbi/tiers.yaml")

    for unit in ("kbi-kernel.service", "kbi-kernel.socket", "kbi-kernel-control.socket"):
        shutil.copy2(REPO / "units" / unit, UNITS / unit)
    for unit in ("kbi-core-fs@.service", "kbi-core-fs@.socket"):
        shutil.copy2(REPO / "units/instances" / unit, UNITS / unit)

    sh("systemctl", "daemon-reload")
    sh("systemctl", "stop", "kbi-kernel.service", check=False)
    sh("rm", "-rf", "/var/lib/kbi/kernel/listings")
    sh("systemctl", "start", "kbi-kernel.socket", "kbi-kernel-control.socket")


def core_fs_for(user):
    """Bind the account's home into its core-fs, as the drop-in kbi-apply
    renders from Phase 4 does (ADR-0014 d10, d11), and start its socket."""
    home = Path(pwd.getpwnam(user).pw_dir)
    dropin = UNITS / f"kbi-core-fs@{user}.service.d"
    dropin.mkdir(exist_ok=True)
    (dropin / "50-home.conf").write_text(
        f"[Service]\nBindPaths={home}\nWorkingDirectory={home}\nEnvironment=HOME={home}\n"
    )
    sh("systemctl", "daemon-reload")
    sh("systemctl", "stop", f"kbi-core-fs@{user}.service", check=False)
    sh("systemctl", "start", f"kbi-core-fs@{user}.socket")


def audit_events(since):
    """The kernel's audit records since `since`, as (event, detail) pairs, in
    order. tracing-journald prefixes event fields with F_ (MESSAGE excepted)."""
    out = sh("journalctl", "-u", "kbi-kernel.service", "-o", "json", "--since", since, check=False)
    events = []
    for line in out.splitlines():
        try:
            e = json.loads(line)
        except ValueError:
            continue
        event = e.get("F_EVENT") or e.get("EVENT")
        if e.get("MESSAGE") == "audit" and event:
            detail = e.get("F_DETAIL") or e.get("DETAIL") or "{}"
            try:
                detail = json.loads(detail)
            except (TypeError, ValueError):
                pass
            events.append((event, detail))
    return events


def main(doc, setup, checks):
    """Parse arguments, refuse to run outside a disposable root session,
    print the environment, run `setup(bin_dir)` and then `checks(since)`, and
    exit non-zero on any failure."""
    ap = argparse.ArgumentParser(description=doc.splitlines()[0])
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
    setup(args.bin.resolve())
    print("\n== checks")
    checks(since)
    passed, failed = results.count("PASS"), results.count("FAIL")
    print(f"\n== {passed} passed, {failed} failed")
    if failed:
        print("kernel log: journalctl -u kbi-kernel.service; "
              f"core-fs: journalctl -u {CORE_FS}.service")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    sys.exit("common.py holds the helpers the phase scripts share; "
             "run phase2.py or phase3.py instead")
