#!/usr/bin/env python3
"""Phase 3 live-host checks (docs/plans/phase-3-plan.md, section 4).

Run as root in a disposable VM, from the repository root, after building:

    cargo build --release -p kbi-kernel -p kbi-cli -p kbi-core-fs
    sudo KBI_LIVE_DISPOSABLE=1 python3 scripts/live/phase3.py

It sets up the platform as phase2.py does, with `policy_cache_ttl_secs = 3`,
and changes test agents' accounts with ordinary Linux tools while they are
connected: `gpasswd` for server and exec grants, `userdel -f` for removal.
The kernel must follow within a few seconds. It changes the system and does
not undo the changes: use a disposable VM.
"""

from common import (AGENT, Agent, audit_events, check, core_fs_for, ensure_agent,
                    install, main, sh)

TTL = 3
WAIT = TTL + 10
AGENT2 = "kbi-live-agent2"
SERVER_GROUP = "kbi-server-registry"
LIST_CHANGED = "notifications/tools/list_changed"


def setup(bin_dir):
    install(bin_dir, {"idle_timeout_secs": 3, "policy_cache_ttl_secs": TTL})
    ensure_agent(AGENT)
    ensure_agent(AGENT2)
    # The group kbi-apply creates when a server is installed (Phase 4).
    sh("groupadd", "-f", SERVER_GROUP)
    # A clean start on a re-run.
    for group in (SERVER_GROUP, "kbi-exec"):
        sh("gpasswd", "-d", AGENT, group, check=False)
    core_fs_for(AGENT)
    sh("systemctl", "start", "kbi-kernel.service")


def namespaces(a):
    r = a.tool("list_namespace_tools", {})
    return [n["namespace"] for n in r["result"]["structuredContent"]["namespaces"]]


def check_server_grant_and_revoke(a):
    before = namespaces(a)
    sh("gpasswd", "-a", AGENT, SERVER_GROUP)
    told = a.wait_notification(LIST_CHANGED, WAIT)
    granted = namespaces(a)
    check(told and "registry" in granted and "registry" not in before, "server-granted",
          f"list_changed: {told}; namespaces {before} -> {granted}")

    sh("gpasswd", "-d", AGENT, SERVER_GROUP)
    told = a.wait_notification(LIST_CHANGED, WAIT)
    revoked = namespaces(a)
    check(told and "registry" not in revoked, "server-revoked",
          f"list_changed: {told}; namespaces now {revoked}")


def check_exec(a):
    sh("gpasswd", "-a", AGENT, "kbi-exec")
    granted = a.wait_notification(LIST_CHANGED, WAIT)
    sh("gpasswd", "-d", AGENT, "kbi-exec")
    revoked = a.wait_notification(LIST_CHANGED, WAIT)
    check(granted and revoked, "exec-granted-and-revoked",
          f"list_changed on grant: {granted}, on revoke: {revoked}")


def check_removal():
    b = Agent(AGENT2)
    b.start()
    sh("userdel", "-f", AGENT2)
    closed = b.closed_by_kernel(WAIT)
    check(closed, "removed-account-disconnected",
          f"kbi connect as {AGENT2} ended by the kernel: {closed}")
    b.close()


def check_audit(since):
    events = [e for e, _ in audit_events(since)]
    changed = events.count("permissions-changed")
    removed = events.count("agent-removed")
    check(changed >= 4 and removed == 1, "audit-records",
          f"permissions-changed: {changed}, agent-removed: {removed}")


def checks(since):
    a = Agent()
    a.start()
    check_server_grant_and_revoke(a)
    check_exec(a)
    a.close()
    check_removal()
    check_audit(since)


if __name__ == "__main__":
    main(__doc__, setup, checks)
