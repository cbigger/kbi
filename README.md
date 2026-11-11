# KBI — Kernel Bound Intelligence

An agent-first microkernel for MCP on Linux. KBI presents every MCP server an agent may use as a single MCP server, runs those servers as sandboxed systemd services, and treats agents as ordinary Linux accounts. The Linux security model (users, groups, namespaces, cgroups, seccomp) maps directly onto MCP access control.

> **Status:** under active development. This README describes the target design in [`docs/architecture.md`](docs/architecture.md) (Revision 3). Phases 0 to 3 are complete: the kernel, `kbi connect` and a read-only core-fs run under systemd, and permission changes made with ordinary Linux tools take effect while agents are connected, verified on a live Debian 13 host. See "Implementation phases" in the architecture document.

## Why KBI

An agent that can reach many MCP servers quickly drowns in tools. Listing every tool name and schema from every server in the client's context crowds out the actual work, and makes multi-server tasks harder rather than easier. KBI presents all of an agent's permitted servers as one MCP server and keeps the client's context small:

- a short set of directly listed tools;
- a map of everything else;
- detail on demand.

See "Tool discovery" below.

## How it works

**The kernel aggregates and routes.** The kernel is a JSON-RPC message router, run as a single router task. It:
- opens one MCP session per agent and server;
- maps tool names and resource URIs into one namespace;
- enforces permissions and tiers;
- attributes every sampling, elicitation and roots request to the agent and call that caused it, and refuses anything it cannot attribute;
- audits every security decision in order.

It does not manage processes, files or resource limits. systemd does.

**MCP servers become systemd services.** Each server is packaged with a `kbi-manifest.yaml` that declares what it needs. Root reviews and approves it at install, and the small root helper `kbi-apply` renders the units from typed requests checked against that approval.
- **Shared servers** run as their own service account (`kbi-mcp-<name>`), sandboxed according to their trust ring.
- **Per-agent servers** run as each agent's own account, like applications.
- **Activation:** servers are socket-activated and start on first use.

**Agents are Linux accounts.** Root makes any account an agent with `kbi agent add <user>`: a new account, an existing one, or root itself. Clients connect through `kbi connect`, a stdio bridge configured as one ordinary MCP server, and the kernel identifies the agent by the account the client runs as (`SO_PEERCRED`). Access is group membership: `kbi-server-<name>` per server, `kbi-exec` for write and execute tools. Root can manage it with `kbi agent` or with ordinary Linux tools.

**Root is root.** The security model protects against untrusted packages, servers and agents, and against compromised unprivileged components, never against root. KBI follows Linux conventions and does not get in the way of root customizing the system: drop-ins, edited units, manual group changes.

## Architecture

```
                    ┌──────────────────────────────────────────────┐
                    │        Agents (Linux accounts, or root)      │
                    │  Claude Code    Cursor    Custom Agent  ...  │
                    │  (each configured with: kbi connect)         │
                    └──────┬───────────┬────────────┬──────────────┘
                      SO_PEERCRED  SO_PEERCRED  SO_PEERCRED
                    ┌──────▼───────────▼────────────▼──────────────┐
                    │           /run/kbi/kernel.sock               │
                    │                 KBI Kernel                   │
                    │   router task · sessions per (agent, server) │
                    │   name mapping · attribution · tier gating   │
                    │   permission enforcement · ordered audit     │
                    └──┬──────────┬──────────┬──────────┬──────────┘
                       │          │          │          │
             /run/kbi/system/  /run/kbi/servers/   /run/kbi/agents/<user>/
                       │          │                     │
               ┌───────▼──────┐ ┌─▼──────────────┐ ┌────▼─────────────────┐
               │ policy       │ │ postgres       │ │ core-fs (per agent)  │
               │ registry     │ │ github (shim)  │ │ per-agent packages   │
               │ sampling     │ │ ...            │ │ (run as the agent)   │
               │ agent-gw     │ │ (kbi-mcp-<n>)  │ │                      │
               └──────────────┘ └────────────────┘ └──────────────────────┘

   kbi-apply (root): renders units, installs packages, manages accounts
   kbi-shim: adapts stdio and HTTP servers    kbi-egress: hostname allow-lists
```

## Components

One message router, the kernel, plus three single-purpose helpers that are not MCP servers:

- **kbi-apply** performs all host changes from typed requests.
- **kbi-shim** adapts stdio and Streamable HTTP servers.
- **kbi-egress** is a CONNECT-only proxy with hostname allow-lists.

System servers:

- **policy:** turns a manifest, the ring defaults and root's approval into typed requests for kbi-apply.
- **registry:** validates staged packages and serves the read-only catalog and skills.
- **sampling:** fallback LLM access for agents whose clients cannot sample, and the token ledger.
- **agent-gateway:** decides how each agent sees the platform. It classifies servers into tiers for that agent and assembles the KBI instructions the kernel sends to the agent's client (see "Tool discovery"). The kernel enforces the result.
- **core-fs:** filesystem and command tools, one instance per agent, running as that agent. `read_file`, `list_directory`, `search_files` and `grep` are available to every agent. `write_file` and `execute_command` are available only to agents with exec.

No system server is required for the kernel to start. All of them start on demand.

## Trust rings

A ring sets how tightly a server is sandboxed. Identity (shared or per-agent) is a separate choice.

- **Ring 0:** shipped system servers. A package gets Ring 0 only if root grants it.
- **Ring 1:** trusted packages. Strict system protection, own state directory, network in direct or proxied mode where approved.
- **Ring 2:** untrusted packages. No network, no capabilities, strict syscall filtering, tight limits. Sampling and elicitation are denied unless root overrides.

## Tool discovery

To avoid context-window bloat, KBI uses tiered discovery.

**Tier 1** tools are listed directly in the client's tool list: core-fs by default, plus any servers root promotes for an agent.

**Tier 2** tools, everything else, are behind namespace gating. The client sees two meta-tools:
- `list_namespace_tools`, for a namespace's tools and schemas;
- `read_skill`, for the server's usage guide (SKILL.md).

**KBI instructions** tell the model what exists. To the client, KBI is a single MCP server, and like any MCP server it returns `instructions` when the client connects. Agent-gateway assembles these for each agent:
- the namespaces the agent may use, each with a one-line summary, for example "postgres — Database queries and analysis";
- how to reach them through the meta-tools.

Calling `list_namespace_tools` with no namespace returns the agent's current namespaces, so the map stays accurate if servers are installed or access changes during a session. Without the instructions, a model would not know Tier 2 namespaces exist. Earlier documents call this the agent's "system prompt".

**Names on the wire.**
- **Tools and prompts** appear as `<server>__<name>`, for example `postgres__query`. Names that do not fit client limits are mapped to a stable form, never dropped.
- **Resources** appear as `kbi://<server>/<original URI>`.

## Sampling and elicitation

MCP lets servers ask the client to run an LLM completion (sampling) or to ask the user for input (elicitation). KBI treats both as attack surface:

- Every request is attributed to the agent and the tool call that caused it, or refused.
- Only the tools root approved at install may sample or elicit, within the approved rounds and token budgets.
- Tool use inside sampling is limited to the originating server's own tools. Cross-server tool use is never allowed.
- Ring 2 servers are denied unless root overrides.

## Requirements

- Linux with systemd 250 or later. Accounts use shadow-utils by default; systemd-userdb (nss-systemd with systemd-userdbd) is an option chosen at install.
- systemd-resolved, active, with `/etc/resolv.conf` served by its stub (`127.0.0.53`). All network access goes through egress proxies that resolve names through the stub (ADR-0024). Fedora and Ubuntu enable it by default; on Debian, install the `systemd-resolved` package.
- Rust toolchain, for building from source.

## Using KBI (target workflow)

```sh
# Connect a client: configure one stdio MCP server
#   { "mcpServers": { "kbi": { "command": "kbi", "args": ["connect"] } } }

# Agents
kbi agent add claude --servers=postgres,github   # create or adopt an account
kbi agent grant-exec claude                       # write_file and execute_command
kbi agent network claude proxied --host github.com:443

# Servers
kbi install ./postgres-mcp.tar --trust=ring1      # review, approve, install
kbi server auth github                            # OAuth consent for a remote server
kbi server list
kbi uninstall postgres [--purge]

# Platform
kbi status
kbi doctor
kbi audit --agent=claude
```

See `docs/agent-integration.md` for connecting clients, and `docs/architecture.md` section 14 for the full CLI.

## Documentation

- [`docs/architecture.md`](docs/architecture.md): the architecture plan (Revision 3), including units, configuration, flows and implementation phases.
- [`docs/adr/`](docs/adr/): the architecture decision records (ADR-0001 to ADR-0021), the decision register (the decisions in force, by topic), and the audit that led to Revision 3.
- [`docs/agent-integration.md`](docs/agent-integration.md): connecting MCP clients and agents.
- `docs/security-model.md`, `docs/packaging.md`, `docs/protocol-extensions.md`: planned.

## Project structure

```
kbi/
├── kernel/          # the MCP message router
├── crates/          # shared libraries: kbi-names, kbi-manifest, kbi-server
├── servers/         # system servers: policy, registry, sampling, agent-gateway, core-fs
├── cli/             # the kbi command, including kbi connect
├── units/           # shipped systemd units
├── config/          # default configuration, tmpfiles.d, sysusers.d
├── spec/            # JSON schemas
├── scripts/         # CI and development scripts
├── docs/            # design documents and ADRs
└── tests/
```

## License

MIT
