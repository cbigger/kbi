# KBI — Kernel Bound Intelligence

A microkernel platform for hosting MCP servers on Linux. MCP servers run as systemd services with sandboxed service accounts. Agents connect as Unix users. The Linux security model — users, groups, namespaces, cgroups, seccomp — maps directly onto MCP access control.

KBI implements the full MCP specification (2025-11-25 revision) including tools, resources, prompts, sampling, elicitation, tasks, progress, logging, and all notification types.

## Why KBI

An agent that can reach many MCP servers quickly drowns in tools. Listing every tool name and schema from every server in the client's context crowds out the actual work and makes multi-server tasks harder, not easier. KBI presents all of an agent's permitted servers as one MCP server and keeps the client's context small: a short set of directly listed tools, a map of everything else, and detail on demand. See "Tool discovery" below.

## How it works

KBI has one custom component: a message router (the kernel) that multiplexes MCP traffic between agents and servers over Unix sockets. Everything else is delegated to systemd and the Linux kernel.

**MCP servers become systemd services.** Each server is packaged with a `kbi-manifest.yaml` that declares its tools, sampling requirements, trust level, network needs, and resource limits. At install time, KBI generates a `.service` unit, a `.socket` unit, and a security profile. The server runs under a `DynamicUser` with namespace isolation, seccomp filtering, and cgroup limits — all enforced by systemd, not KBI.

**Agents become Unix users.** When Claude Code, Cursor, or a custom agent connects to the platform socket, KBI authenticates it via `SO_PEERCRED` — the Unix kernel reports the connecting process's UID. The agent user's group memberships determine which MCP servers it can reach. Adding access is `usermod -aG`. Revoking access is `gpasswd -d`. Standard Linux administration.

**Socket activation provides on-demand startup.** Server sockets are created by systemd at boot. The server process doesn't start until the first message arrives. If it crashes, the socket stays open and systemd restarts it transparently.

**The kernel aggregates and routes.** Agents see a single MCP session with a unified tool list drawn from all servers they're permitted to access. Tool names are namespaced (`postgres/query`, `github/create_issue`). The kernel rewrites request IDs, enforces policy, relays sampling requests, manages subscriptions, and fans out notifications. It does not manage processes, sockets, filesystems, or resource limits — systemd handles all of that.

## Architecture

```
                    ┌──────────────────────────────────────────────┐
                    │              Agents (Unix users)             │
                    │  Claude Code    Cursor    Custom Agent  ...  │
                    └──────┬───────────┬────────────┬──────────────┘
                           │           │            │
                      SO_PEERCRED  SO_PEERCRED  SO_PEERCRED
                           │           │            │
                    ┌──────▼───────────▼────────────▼──────────────┐
                    │           /run/kbi/kernel.sock                │
                    │                                              │
                    │              KBI Kernel                      │
                    │         (MCP message router)                 │
                    │                                              │
                    │   routing · namespacing · ID rewriting       │
                    │   sampling policy · notification fan-out     │
                    │   tier gating · permission enforcement       │
                    │                                              │
                    └──┬────┬────┬────┬────┬────┬────┬─────────────┘
                       │    │    │    │    │    │    │
                  .sock│.sock│.sock│.sock│.sock│.sock│.sock
                       │    │    │    │    │    │    │
               ┌───────▼┐┌──▼──┐┌▼───┐┌──▼──┐┌▼───┐┌▼──────┐┌────▼───┐
               │ policy ││ reg ││samp││ag-gw││c-fs ││ post- ││ github │
               │        ││ istry││ling││     ││     ││ gres  ││        │
               │ Ring 0 ││ R 0 ││ R0 ││ R 0 ││ R 0 ││ Ring 1││ Ring 1 │
               └────────┘└─────┘└────┘└─────┘└─────┘└───────┘└────────┘
                   ▲                                     ▲
                   │                                     │
              systemd DynamicUser                   systemd DynamicUser
              seccomp, namespaces                   seccomp, namespaces
              cgroups, AppArmor                     cgroups, PrivateNetwork
```

## System services

KBI ships with five system servers (Ring 0) that provide platform infrastructure. They run as MCP servers themselves.

**policy** — Generates systemd unit files and security profiles from package manifests. Creates Unix groups for server socket access. Produces sampling profiles that the kernel enforces at runtime. This is the server that translates security intent into systemd configuration.

**registry** — Package management. Validates `kbi-manifest.yaml`, enforces that a `skill://` resource exists, stores packages, and coordinates with policy for installation. The platform's package manager.

**sampling** — LLM access broker. Configures fallback LLM providers for sampling requests when agents don't support sampling natively. Tracks per-agent and per-server token budgets. The admin's API keys live here.

**agent-gateway** — Decides how each agent sees the platform. When an agent connects, the kernel gives agent-gateway the agent's permitted servers, and agent-gateway returns the agent's profile: which servers and tools are listed directly (tier classification), and the KBI instructions the kernel sends to the agent's client (see "Tool discovery"). The kernel enforces the result. Agent accounts themselves are managed by root with the `kbi` CLI.

**core-fs** — Filesystem tools: `read_file`, `write_file`, `list_directory`, `search_files`, `grep`, `execute_command`. These are Tier 1 tools listed directly in every agent's tool list.

## Trust rings

Each MCP server is assigned a trust ring that determines its systemd sandboxing profile.

**Ring 0** — System servers that ship with KBI. Elevated privileges for unit file generation, group management, and D-Bus access. Not installable from external packages.

**Ring 1** — Verified servers. Audited packages or trusted registry sources. Reasonable sandbox: filesystem scoped to a state directory, network access if declared in the manifest, moderate resource limits.

**Ring 2** — Unverified servers. Maximum lockdown: read-only filesystem with a small scratch space, no network, no capabilities, tight CPU/memory/task limits, strict syscall filtering. Sampling denied by default.

## Tool discovery

To avoid context window bloat from hundreds of tool definitions, KBI uses tiered discovery.

**Tier 1** tools (core-fs by default) are listed directly in the agent's tool list — always visible, no extra steps.

**Tier 2** tools (everything else) are behind namespace gating. The agent sees two meta-tools: `list_namespace_tools` to get full tool schemas for a namespace, and `read_skill` to fetch the server's usage documentation. Agents load tool definitions on demand rather than carrying all of them in context.

**KBI instructions** tell the model what exists. To the agent's client, KBI is a single MCP server, and like any MCP server it returns `instructions` when the client connects. Agent-gateway assembles these for each agent: the namespaces the agent may use, each with a one-line summary ("postgres — Database queries and analysis"), and how to reach them through the meta-tools. Calling `list_namespace_tools` with no namespace returns the agent's current namespaces, so the map stays accurate if servers are installed or access changes during a session. Without the instructions, a model would not know Tier 2 namespaces exist. (Earlier documents call this the agent's "system prompt".)

Every MCP server exposes a `skill://` resource with a standard SKILL.md documenting its tools, common workflows, and limitations.

## Sampling security

MCP sampling lets servers request LLM completions through the client. This is a significant attack surface. KBI enforces sampling policy at the kernel level.

Every tool in a package manifest explicitly declares `sampling: true` or `sampling: false`. At install time, the admin reviews which tools require sampling and approves the scope. The kernel generates a sampling profile that is checked on every sampling request:

- Is this specific tool in the sampling allowlist?
- Are we within the declared round and token limits?
- Does the request include tool_use? If so, are all tools owned by this server? (Cross-service tool use in sampling is never permitted.)
- Is user confirmation required?

Ring 2 servers have sampling denied by default. An explicit admin override is required to enable it.

## Requirements

- Linux with systemd (>= 250)
- Rust toolchain (for building from source)
- D-Bus system bus access

## Installation

```sh
# Build
cargo build --release

# Install binaries
sudo install -Dm755 target/release/kbi-kernel /usr/lib/kbi/kbi-kernel
sudo install -Dm755 target/release/kbi-policy /usr/lib/kbi/servers/kbi-policy
sudo install -Dm755 target/release/kbi-registry /usr/lib/kbi/servers/kbi-registry
sudo install -Dm755 target/release/kbi-sampling /usr/lib/kbi/servers/kbi-sampling
sudo install -Dm755 target/release/kbi-agent-gw /usr/lib/kbi/servers/kbi-agent-gw
sudo install -Dm755 target/release/kbi-core-fs /usr/lib/kbi/servers/kbi-core-fs
sudo install -Dm755 target/release/kbi /usr/bin/kbi

# Install systemd units
sudo install -Dm644 units/kbi.target /usr/lib/systemd/system/
sudo install -Dm644 units/kbi-kernel.service /usr/lib/systemd/system/
sudo install -Dm644 units/kbi-kernel.socket /usr/lib/systemd/system/
sudo install -Dm644 units/system/*.service /usr/lib/systemd/system/
sudo install -Dm644 units/system/*.socket /usr/lib/systemd/system/

# Install config
sudo install -Dm644 config/kernel.toml /etc/kbi/kernel.toml
sudo install -Dm644 config/tiers.yaml /etc/kbi/tiers.yaml
sudo install -Dm644 config/ring-defaults/*.yaml /etc/kbi/ring-defaults/

# Create system user and groups
sudo groupadd -r kbi-system
sudo groupadd -r kbi-agents
sudo useradd -r -s /usr/sbin/nologin -g kbi-system kbi-kernel

# Create runtime directories
sudo install -dm755 /var/lib/kbi
sudo install -dm755 /etc/kbi/sampling
sudo install -dm755 /etc/kbi/servers

# Enable and start
sudo systemctl daemon-reload
sudo systemctl enable --now kbi.target
```

## Usage

### Platform management

```sh
kbi status                        # platform health overview
kbi logs -f                       # follow all KBI logs (journald)
```

### Installing MCP servers

```sh
kbi install ./postgres-mcp/ --trust=ring1
kbi install ./word-counter/ --trust=ring2
kbi server list                   # list installed servers with ring and status
kbi server logs postgres -f       # journalctl -u kbi-mcp-postgres -f
```

### Managing agents

```sh
kbi agent add claude-work --servers=postgres,github
kbi agent add data-bot --servers=postgres
kbi agent grant claude-work slack
kbi agent revoke data-bot postgres
kbi agent list
```

### Tier management

```sh
kbi tier list                     # show tier assignments
kbi tier set postgres 1           # promote postgres to tier 1 (direct listing)
```

### Sampling configuration

```sh
kbi sampling configure anthropic --api-key=sk-...
kbi sampling budget claude-work   # show remaining token budget
kbi sampling usage --server=postgres  # token usage by server
```

### Debugging

```sh
kbi shell claude-work             # open interactive MCP session as agent
kbi trace claude-work             # live message trace for agent
kbi inspect postgres              # show server capabilities and tools
kbi policy show postgres          # show effective security profile
```

## Package manifest

MCP servers are packaged with a `kbi-manifest.yaml` that declares everything KBI needs to install, sandbox, and manage the server. See `docs/packaging.md` for the full specification.

```yaml
name: postgres
version: 2.1.0
description: "PostgreSQL database query, schema inspection, and LLM-powered analysis."

runtime:
  type: binary
  entry: bin/mcp-postgres

trust:
  minimum_ring: 1
  network:
    required: true
    destinations: ["10.0.0.0/8", "192.168.0.0/16"]

tools:
  - name: query
    description: "Execute a read-only SQL query."
    sampling: false
  - name: analyze
    description: "Analyze query results using LLM reasoning."
    sampling: true

sampling:
  tools_requiring_sampling: [analyze]
  limits:
    max_tokens_per_call: 2000
    max_rounds_per_invocation: 3
  confirmation:
    required: true
  purpose: "Interpret query results and generate natural language summaries."
```

## Documentation

- `docs/architecture.md` — Full system design, message flows, data structures
- `docs/security-model.md` — Trust rings, sampling policy, threat model
- `docs/packaging.md` — Package manifest specification and examples
- `docs/agent-integration.md` — Connecting agents to the platform
- `docs/protocol-extensions.md` — KBI-specific MCP extensions

## Project structure

```
kbi/
├── kernel/          # MCP message router (the only non-MCP-server component)
├── servers/         # system servers: policy, registry, sampling, agent-gateway, core-fs
├── cli/             # kbi administrative tool
├── units/           # systemd service, socket, and target units
├── config/          # default configuration files
├── spec/            # JSON schemas for manifests and profiles
├── docs/            # design documents
└── tests/           # integration and unit tests
```

## License

MIT
