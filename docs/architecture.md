# Kernel Bound Intelligence (KBI) Platform

## Architectural Plan

---

## 1. Overview

KBI is a microkernel platform for hosting, securing, and orchestrating MCP servers on Linux. The kernel is a stateful JSON-RPC 2.0 message router that integrates with systemd for process lifecycle, socket activation, and sandboxing. MCP servers run as systemd services with dedicated service accounts. Agents connect as Unix users. The Linux security model — users, groups, namespaces, cgroups, capabilities — maps directly onto MCP access control.

The kernel implements the full MCP specification (2025-11-25 revision) including tools, resources, prompts, sampling, elicitation, tasks, progress, logging, and all notification types.

---

## 2. Directory Structure

```
kbi/
├── README.md
├── LICENSE
├── Cargo.toml                          # workspace root (Rust)
├── Cargo.lock
│
├── docs/
│   ├── architecture.md                 # this document
│   ├── security-model.md               # trust rings, policy, threat model
│   ├── packaging.md                     # KBI package format spec
│   ├── agent-integration.md            # how agents connect and authenticate
│   └── protocol-extensions.md          # KBI-specific MCP extensions
│
├── spec/
│   ├── manifest-schema.json            # JSON Schema for kbi-manifest.yaml
│   ├── sampling-profile-schema.json    # JSON Schema for sampling profiles
│   ├── tier-config-schema.json         # JSON Schema for tier classification
│   └── policy-profile-schema.json      # JSON Schema for generated policy
│
│
│   ╔══════════════════════════════════════════════╗
│   ║  KERNEL — the only non-MCP-server component ║
│   ╚══════════════════════════════════════════════╝
│
├── kernel/
│   ├── Cargo.toml
│   └── src/
│       ├── main.rs                     # entry point, systemd notify, boot sequence
│       │
│       ├── config.rs                   # load /etc/kbi/kernel.toml at startup
│       │
│       ├── socket/
│       │   ├── mod.rs
│       │   ├── listener.rs             # accept agent connections on kernel.sock
│       │   ├── connector.rs            # connect to server sockets (downstream)
│       │   └── stream.rs               # async read/write, framing, EOF handling
│       │
│       ├── jsonrpc/
│       │   ├── mod.rs
│       │   ├── parser.rs               # parse JSON-RPC 2.0 messages from byte stream
│       │   ├── types.rs                # Request, Response, Notification, Error structs
│       │   └── serializer.rs           # serialize outbound messages
│       │
│       ├── mcp/
│       │   ├── mod.rs
│       │   ├── handshake.rs            # initialize / initialized sequence (both sides)
│       │   ├── capabilities.rs         # capability declaration, negotiation, merging
│       │   └── protocol.rs             # MCP method constants and classification
│       │
│       ├── router/
│       │   ├── mod.rs
│       │   ├── table.rs                # routing table: tool→server, uri→server, prompt→server
│       │   ├── dispatch.rs             # classify message, lookup route, forward
│       │   ├── id_map.rs               # request ID rewriting and correlation
│       │   ├── namespace.rs            # tool name prefixing/stripping per server
│       │   ├── aggregator.rs           # merge tools/list from all permitted servers per agent
│       │   └── meta_tools.rs           # kernel-handled tools: list_namespace_tools, read_skill
│       │
│       ├── sessions/
│       │   ├── mod.rs
│       │   ├── agent_session.rs        # per-agent state: uid, permissions, active requests
│       │   ├── server_session.rs       # per-server state: capabilities, tools, health
│       │   └── lifecycle.rs            # connect, disconnect, reconnect, cleanup
│       │
│       ├── notifications/
│       │   ├── mod.rs
│       │   ├── list_changed.rs         # intercept, re-fetch, fan-out to agents
│       │   ├── progress.rs             # progress token mapping and forwarding
│       │   ├── resources.rs            # subscription ref-counting, updated forwarding
│       │   ├── logging.rs              # route to log server, optional agent forwarding
│       │   └── cancelled.rs            # cancellation propagation
│       │
│       ├── sampling/
│       │   ├── mod.rs
│       │   ├── validator.rs            # active request check, tool allowlist, round counting
│       │   ├── policy.rs               # load sampling profile, enforce limits
│       │   ├── tool_filter.rs          # strip cross-service tools from sampling requests
│       │   ├── relay.rs                # forward to agent or fallback sampling server
│       │   └── budget.rs               # per-agent, per-server token accounting
│       │
│       ├── tasks/
│       │   ├── mod.rs
│       │   ├── state.rs                # task state machine: running, completed, failed, cancelled
│       │   ├── correlation.rs          # related-task metadata routing
│       │   └── manager.rs              # task lifecycle, timeout, cleanup
│       │
│       ├── elicitation/
│       │   ├── mod.rs
│       │   └── relay.rs                # validate and forward elicitation requests to agent
│       │
│       ├── security/
│       │   ├── mod.rs
│       │   ├── peercred.rs             # SO_PEERCRED extraction from agent sockets
│       │   ├── policy_cache.rs         # in-memory agent permission cache
│       │   ├── request_gate.rs         # per-request policy check before routing
│       │   └── cycle_detect.rs         # call chain tracking for inter-server routing
│       │
│       ├── systemd/
│       │   ├── mod.rs
│       │   ├── dbus.rs                 # D-Bus client: start/stop/enable units, daemon-reload
│       │   ├── notify.rs               # sd_notify for kernel readiness
│       │   ├── journal.rs              # structured logging to journald
│       │   └── events.rs               # subscribe to unit state changes via D-Bus signals
│       │
│       └── boot/
│           ├── mod.rs
│           └── sequence.rs             # hardcoded boot: start policy, registry, sampling, agent-gw
│
│
│   ╔══════════════════════════════════════════╗
│   ║  SYSTEM SERVERS — Ring 0 MCP servers     ║
│   ╚══════════════════════════════════════════╝
│
├── servers/
│   │
│   ├── policy/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs                 # MCP server entry, stdio transport
│   │       ├── tools.rs                # set_trust_level, grant_permission, revoke_permission,
│   │       │                           #   create_profile, audit, get_sampling_profile
│   │       ├── resources.rs            # policy state, audit logs, active profiles
│   │       ├── unit_gen.rs             # generate .service and .socket unit files
│   │       ├── sampling_profile.rs     # generate sampling profiles from manifest
│   │       ├── group_mgmt.rs           # create/manage mcp-server-* Unix groups
│   │       ├── ring_defaults.rs        # default sandbox templates per trust ring
│   │       └── skill.md               # SKILL.md resource for this server
│   │
│   ├── registry/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs
│   │       ├── tools.rs                # install, uninstall, search, get_manifest,
│   │       │                           #   list_installed, update, validate_package
│   │       ├── resources.rs            # catalog, installed list, update status
│   │       ├── package.rs              # parse kbi-manifest.yaml, validate, extract
│   │       ├── repository.rs           # fetch from remote registries
│   │       ├── skill_stub.rs           # auto-generate SKILL.md from manifest if missing
│   │       └── skill.md
│   │
│   ├── sampling/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs
│   │       ├── tools.rs                # configure_model, set_budget, set_rate_limit,
│   │       │                           #   get_usage, list_models
│   │       ├── resources.rs            # budget state, usage logs, model config
│   │       ├── provider.rs             # LLM provider abstraction (Anthropic, OpenAI, local)
│   │       ├── fallback.rs             # direct LLM calls when agent lacks sampling support
│   │       ├── budget_db.rs            # per-agent, per-server token ledger
│   │       └── skill.md
│   │
│   ├── agent-gateway/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs
│   │       ├── tools.rs                # get_agent_profile, list_agents, create_agent,
│   │       │                           #   set_agent_permissions, disconnect_agent
│   │       ├── resources.rs            # active sessions, agent roster
│   │       ├── user_mgmt.rs            # useradd/usermod/gpasswd wrappers
│   │       ├── group_resolve.rs        # read Unix group memberships → permission set
│   │       ├── tier_config.rs          # which servers are tier 1 vs tier 2 per agent
│   │       ├── system_prompt.rs        # generate per-agent system prompt with namespace list
│   │       └── skill.md
│   │
│   └── core-fs/
│       ├── Cargo.toml
│       └── src/
│           ├── main.rs
│           ├── tools.rs                # read_file, write_file, list_directory,
│           │                           #   search_files, grep, execute_command
│           ├── resources.rs            # cwd, environment, filesystem roots
│           ├── sandboxing.rs           # enforce per-agent filesystem boundaries
│           └── skill.md
│
│
│   ╔═══════════════════════════════════════════╗
│   ║  SYSTEMD UNITS — templates and defaults   ║
│   ╚═══════════════════════════════════════════╝
│
├── units/
│   │
│   ├── kbi-kernel.service              # the kernel itself
│   ├── kbi-kernel.socket               # agent listener socket
│   ├── kbi.target                      # platform target unit
│   │
│   ├── system/                         # system server units (ship with platform)
│   │   ├── kbi-policy.service
│   │   ├── kbi-policy.socket
│   │   ├── kbi-registry.service
│   │   ├── kbi-registry.socket
│   │   ├── kbi-sampling.service
│   │   ├── kbi-sampling.socket
│   │   ├── kbi-agent-gw.service
│   │   ├── kbi-agent-gw.socket
│   │   ├── kbi-core-fs.service
│   │   └── kbi-core-fs.socket
│   │
│   └── templates/                      # templates used by policy server to generate units
│       ├── ring0.service.template
│       ├── ring1.service.template
│       ├── ring2.service.template
│       └── server.socket.template
│
│
│   ╔═══════════════════════════════════════╗
│   ║  CONFIG — system configuration files  ║
│   ╚═══════════════════════════════════════╝
│
├── config/
│   ├── kernel.toml                     # kernel config: socket paths, boot servers, log level
│   ├── tiers.yaml                      # tier 1 vs tier 2 classification defaults
│   └── ring-defaults/
│       ├── ring0.yaml                  # default sandbox params for ring 0
│       ├── ring1.yaml                  # default sandbox params for ring 1
│       └── ring2.yaml                  # default sandbox params for ring 2
│
│
│   ╔═══════════════════════════════════════╗
│   ║  CLI — administrative tool            ║
│   ╚═══════════════════════════════════════╝
│
├── cli/
│   ├── Cargo.toml
│   └── src/
│       ├── main.rs                     # kbi command entry point
│       ├── install.rs                  # kbi install <package> [--trust=ring1]
│       ├── uninstall.rs                # kbi uninstall <package>
│       ├── agent.rs                    # kbi agent add/remove/grant/revoke/list
│       ├── server.rs                   # kbi server list/status/start/stop/restart/logs
│       ├── tier.rs                     # kbi tier set/get
│       ├── sampling.rs                 # kbi sampling budget/usage/configure
│       ├── status.rs                   # kbi status (full platform health)
│       └── shell.rs                    # kbi shell <agent-name> (connect as agent, interactive)
│
│
│   ╔═══════════════════════════════════╗
│   ║  TESTS                            ║
│   ╚═══════════════════════════════════╝
│
└── tests/
    ├── integration/
    │   ├── boot_test.rs                # full boot sequence, all system servers start
    │   ├── routing_test.rs             # tool call routing, ID rewriting, namespace
    │   ├── sampling_test.rs            # sampling relay, policy enforcement, rejection
    │   ├── notifications_test.rs       # list_changed, progress, resource updates
    │   ├── security_test.rs            # permission denied, cross-ring, group checks
    │   ├── lifecycle_test.rs           # server crash/restart, agent disconnect
    │   └── tasks_test.rs              # async task lifecycle
    │
    ├── unit/
    │   ├── jsonrpc_test.rs
    │   ├── id_map_test.rs
    │   ├── namespace_test.rs
    │   ├── policy_cache_test.rs
    │   ├── sampling_validator_test.rs
    │   └── cycle_detect_test.rs
    │
    └── fixtures/
        ├── manifests/                  # sample kbi-manifest.yaml files
        ├── messages/                   # sample JSON-RPC messages for replay
        └── policies/                   # sample generated policy profiles
```

---

## 3. Systemd Unit Files

### 3.1 Platform Target

```ini
# /usr/lib/systemd/system/kbi.target
[Unit]
Description=Kernel Bound Intelligence Platform
Documentation=https://github.com/kbi/kbi
After=network.target

[Install]
WantedBy=multi-user.target
```

### 3.2 Kernel

```ini
# /usr/lib/systemd/system/kbi-kernel.socket
[Unit]
Description=KBI Kernel Agent Listener
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/kernel.sock
SocketMode=0660
SocketGroup=kbi-agents
Accept=no
FileDescriptorName=agents

[Install]
WantedBy=kbi.target
```

```ini
# /usr/lib/systemd/system/kbi-kernel.service
[Unit]
Description=KBI Kernel — MCP Message Router
Documentation=https://github.com/kbi/kbi
After=kbi-policy.socket kbi-registry.socket kbi-sampling.socket kbi-agent-gw.socket
Requires=kbi-policy.socket kbi-registry.socket kbi-sampling.socket kbi-agent-gw.socket
PartOf=kbi.target

[Service]
Type=notify
ExecStart=/usr/lib/kbi/kbi-kernel
ConfigurationDirectory=kbi
RuntimeDirectory=kbi kbi/servers
StateDirectory=kbi
User=kbi-kernel
Group=kbi-system

# Kernel needs access to all server sockets
SupplementaryGroups=kbi-system

# Kernel needs D-Bus for systemd control
BusPolicy=*

# Moderate sandboxing — kernel needs socket and dbus access
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
NoNewPrivileges=yes
RestrictSUIDs=yes

Restart=on-failure
RestartSec=2
WatchdogSec=30

[Install]
WantedBy=kbi.target
```

### 3.3 System Server — Policy (Ring 0 example)

```ini
# /usr/lib/systemd/system/kbi-policy.socket
[Unit]
Description=KBI Policy Server Socket
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/servers/policy.sock
SocketMode=0660
SocketGroup=kbi-system
FileDescriptorName=mcp

[Install]
WantedBy=kbi.target
```

```ini
# /usr/lib/systemd/system/kbi-policy.service
[Unit]
Description=KBI Policy Server — Security Profile Generator
After=kbi-kernel.service
BindsTo=kbi-policy.socket

[Service]
Type=simple
ExecStart=/usr/lib/kbi/servers/kbi-policy

# Stdio transport over socket
StandardInput=socket
StandardOutput=socket
StandardError=journal

# Dynamic service user
DynamicUser=yes
StateDirectory=kbi/policy

# Ring 0 — needs elevated access for unit file and group management
ProtectSystem=no
ReadWritePaths=/etc/systemd/system /run/kbi
CapabilityBoundingSet=CAP_DAC_OVERRIDE CAP_FOWNER CAP_SETGID
AmbientCapabilities=CAP_SETGID

# Still restrict what we can
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
NoNewPrivileges=no

Environment=KBI_RING=0
Environment=KBI_SERVER_NAME=policy

Restart=on-failure
RestartSec=1
```

### 3.4 Installed Server — Ring 1 Example (generated by policy server)

```ini
# /etc/systemd/system/kbi-mcp-postgres.socket
# GENERATED BY kbi-policy — DO NOT EDIT
[Unit]
Description=KBI MCP Server Socket — postgres
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/servers/postgres.sock
SocketMode=0660
SocketGroup=kbi-server-postgres
FileDescriptorName=mcp

[Install]
WantedBy=kbi.target
```

```ini
# /etc/systemd/system/kbi-mcp-postgres.service
# GENERATED BY kbi-policy — DO NOT EDIT
# Source manifest: postgres v2.1.0 (ring 1)
[Unit]
Description=KBI MCP Server — postgres
BindsTo=kbi-mcp-postgres.socket
After=kbi-kernel.service

[Service]
Type=simple
ExecStart=/var/lib/kbi/servers/postgres/bin/mcp-postgres

StandardInput=socket
StandardOutput=socket
StandardError=journal

# --- Identity ---
DynamicUser=yes
StateDirectory=kbi/servers/postgres

# --- Filesystem ---
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
PrivateMounts=yes
ReadWritePaths=/var/lib/kbi/servers/postgres
ReadOnlyPaths=/etc/kbi/servers/postgres.conf

# --- Network ---
# postgres needs TCP to reach the database
PrivateNetwork=no
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
IPAddressAllow=10.0.0.0/8 172.16.0.0/12 192.168.0.0/16
IPAddressDeny=any

# --- Capabilities ---
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=yes

# --- Syscalls ---
SystemCallFilter=@system-service @network-io
SystemCallFilter=~@mount @reboot @swap @raw-io @clock @cpu-emulation @debug @obsolete

# --- Resources ---
MemoryMax=1G
MemoryHigh=768M
CPUQuota=50%
TasksMax=64

# --- KBI metadata ---
Environment=KBI_RING=1
Environment=KBI_SERVER_NAME=postgres

Restart=on-failure
RestartSec=3
```

### 3.5 Installed Server — Ring 2 Example (maximum lockdown)

```ini
# /etc/systemd/system/kbi-mcp-sketchybot.service
# GENERATED BY kbi-policy — DO NOT EDIT
# Source manifest: sketchybot v0.3.1 (ring 2)
[Unit]
Description=KBI MCP Server — sketchybot (SANDBOXED)
BindsTo=kbi-mcp-sketchybot.socket
After=kbi-kernel.service

[Service]
Type=simple
ExecStart=/var/lib/kbi/servers/sketchybot/bin/mcp-sketchybot

StandardInput=socket
StandardOutput=socket
StandardError=journal

DynamicUser=yes
StateDirectory=kbi/sandbox/sketchybot

# --- Maximum filesystem lockdown ---
ProtectSystem=strict
ProtectHome=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
PrivateTmp=yes
PrivateDevices=yes
PrivateMounts=yes
PrivateUsers=yes
ReadWritePaths=/var/lib/kbi/sandbox/sketchybot
TemporaryFileSystem=/var:ro /etc:ro
InaccessiblePaths=/root /boot /srv

# --- No network ---
PrivateNetwork=yes

# --- No capabilities ---
CapabilityBoundingSet=
AmbientCapabilities=
NoNewPrivileges=yes
RestrictSUIDs=yes

# --- Strict syscall filter ---
SystemCallFilter=@system-service
SystemCallFilter=~@mount @reboot @swap @raw-io @clock @cpu-emulation
SystemCallFilter=~@debug @obsolete @privileged @resources

# --- Tight resource limits ---
MemoryMax=256M
MemoryHigh=192M
CPUQuota=10%
TasksMax=16
LimitNOFILE=256

# --- KBI metadata ---
Environment=KBI_RING=2
Environment=KBI_SERVER_NAME=sketchybot

Restart=on-failure
RestartSec=5
StartLimitBurst=3
StartLimitIntervalSec=60
```

---

## 4. KBI Package Manifest

Every MCP server distributed for KBI includes a `kbi-manifest.yaml` at its package root. This is the single source of truth for installation, security profiling, and capability declaration.

### 4.1 Full Manifest Schema

```yaml
# kbi-manifest.yaml — KBI Package Manifest
# Required fields marked with [REQUIRED]

# ── Package Identity ──────────────────────────────────────

name: postgres                          # [REQUIRED] unique package identifier
version: 2.1.0                         # [REQUIRED] semver
description: >                         # [REQUIRED] one-line, shown in namespace listings
  PostgreSQL database query, schema inspection, and LLM-powered analysis.
author: KBI Community
license: MIT
homepage: https://github.com/kbi-community/mcp-postgres
repository: https://github.com/kbi-community/mcp-postgres

# ── Runtime ───────────────────────────────────────────────

runtime:
  type: binary                          # binary | node | python | container
  entry: bin/mcp-postgres               # path relative to package root
  node_version: ">=20"                  # only for type: node
  python_version: ">=3.11"              # only for type: python
  container_image: ""                   # only for type: container

# ── Trust & Security ──────────────────────────────────────

trust:
  minimum_ring: 1                       # [REQUIRED] minimum ring (0, 1, 2)
                                        # admin can promote but not demote below this

  network:
    required: true                      # does this server need network access?
    destinations:                       # if required, where? used for IPAddressAllow
      - "10.0.0.0/8"                    # private network for DB access
      - "172.16.0.0/12"
      - "192.168.0.0/16"
    ports: [5432]                       # destination ports (documentation + firewall hints)
    protocols: [tcp]

  filesystem:
    state: true                         # needs persistent state directory?
    state_size_estimate: 50M            # hint for admin
    extra_read_paths: []                # additional read-only paths needed
    extra_write_paths: []               # additional writable paths needed (requires justification)

  capabilities:                         # Linux capabilities needed (empty = none)
    - CAP_NET_BIND_SERVICE

  syscall_extras: []                    # additional syscall groups beyond @system-service
                                        # e.g. ["@network-io"] — each must be justified

# ── MCP Capabilities ──────────────────────────────────────

mcp:
  protocol_version: "2025-11-25"

  tools_list_changed: true              # will this server emit tools/list_changed?
  resources_list_changed: false
  prompts_list_changed: false
  resources_subscribe: false

# ── Tools ─────────────────────────────────────────────────

tools:
  - name: query
    description: "Execute a read-only SQL query against the connected database."
    sampling: false
    arguments:
      sql:
        type: string
        description: "SQL SELECT statement to execute."
        required: true
      limit:
        type: integer
        description: "Maximum rows to return. Default 100."
        required: false

  - name: list_tables
    description: "List all tables in the connected database with row counts."
    sampling: false

  - name: describe_table
    description: "Show column names, types, and constraints for a table."
    sampling: false
    arguments:
      table:
        type: string
        required: true

  - name: analyze
    description: "Run a query and use LLM to analyze the results for trends and insights."
    sampling: true
    arguments:
      table:
        type: string
        description: "Table to analyze."
        required: true
      question:
        type: string
        description: "What to analyze. e.g. 'identify trends over the last quarter'"
        required: false

  - name: explain
    description: "Generate a natural language explanation of a table's schema and relationships."
    sampling: true
    arguments:
      table:
        type: string
        required: true

# ── Sampling Declaration ──────────────────────────────────
# Only relevant if any tool has sampling: true

sampling:
  tools_requiring_sampling:             # [REQUIRED if any tool uses sampling]
    - analyze                           # must match tool names exactly
    - explain

  limits:
    max_tokens_per_call: 2000           # [REQUIRED] max tokens in any single sampling request
    max_rounds_per_invocation: 3        # [REQUIRED] max sampling round-trips per tool call
    max_concurrent_sampling: 1          # max simultaneous sampling requests from this server

  confirmation:
    required: true                      # [REQUIRED] must user approve sampling prompts?
    first_only: false                   # if true, confirm first round only, auto-approve rest

  tool_use_in_sampling:
    allowed: false                      # can sampling responses include tool_use?
    own_tools_only: true                # if allowed, restrict to this server's own tools
    # NOTE: cross-service tool use in sampling is NEVER permitted by the kernel
    # regardless of this setting. own_tools_only is the maximum scope.

  content_inspection:
    allow_system_prompt: true           # is the server allowed to set systemPrompt in sampling?
    max_message_length: 10000           # max chars in sampling message content
    # Ring 2 servers have additional heuristic inspection applied by kernel

  purpose: >                           # human-readable explanation shown at install time
    Sampling is used by the analyze and explain tools to interpret
    query results and generate natural language summaries. The LLM
    sees only the query results and the user's question. No database
    credentials or connection details are included in sampling prompts.

# ── Resources ─────────────────────────────────────────────

resources:
  - uri: "skill://postgres/SKILL.md"    # [REQUIRED] skill documentation
    name: "Postgres MCP Skill Guide"
    mime_type: text/markdown
    description: "Usage guide, tool reference, and common workflows."

  - uri: "postgres://schema/tables"
    name: "Database Tables"
    mime_type: application/json
    description: "Live list of database tables and their schemas."

  - uri: "postgres://logs/queries"
    name: "Recent Query Log"
    mime_type: text/plain
    description: "Last 100 queries executed through this server."

# ── Prompts ───────────────────────────────────────────────

prompts:
  - name: audit_report
    description: "Generate a security audit of database access patterns."
    arguments:
      - name: timeframe
        description: "Time period to audit. e.g. '7d', '30d'"
        required: false

# ── Configuration ─────────────────────────────────────────
# Declared config keys that the admin sets at install time
# Stored in /etc/kbi/servers/<name>.conf

config:
  - key: DATABASE_URL
    description: "PostgreSQL connection string."
    required: true
    secret: true                        # stored with restricted file permissions

  - key: DEFAULT_SCHEMA
    description: "Default schema to query. Default: public"
    required: false
    default: "public"

  - key: MAX_ROWS
    description: "Maximum rows any query can return."
    required: false
    default: "1000"
```

### 4.2 Minimal Manifest (Ring 2, no sampling)

```yaml
name: word-counter
version: 1.0.0
description: "Count words, lines, and characters in text."
author: somebody
license: MIT

runtime:
  type: node
  entry: index.js

trust:
  minimum_ring: 2
  network:
    required: false
  filesystem:
    state: false
  capabilities: []

mcp:
  protocol_version: "2025-11-25"

tools:
  - name: count
    description: "Count words, lines, and characters in provided text."
    sampling: false
    arguments:
      text:
        type: string
        required: true

sampling:
  tools_requiring_sampling: []

resources:
  - uri: "skill://word-counter/SKILL.md"
    name: "Word Counter Guide"
    mime_type: text/markdown
```

---

## 5. Generated Sampling Profile

When `policy` processes a manifest with sampling declarations, it generates a sampling profile stored on disk. The kernel loads this at server init time.

```json
// /etc/kbi/sampling/postgres.json
// GENERATED BY kbi-policy from kbi-manifest.yaml — DO NOT EDIT
{
  "server": "postgres",
  "ring": 1,
  "sampling_enabled": true,

  "tools_with_sampling": {
    "analyze": {
      "purpose": "Interpret query results using LLM reasoning",
      "max_tokens": 2000,
      "max_rounds": 3
    },
    "explain": {
      "purpose": "Generate natural language schema explanations",
      "max_tokens": 2000,
      "max_rounds": 3
    }
  },

  "tools_without_sampling": [
    "query",
    "list_tables",
    "describe_table"
  ],

  "limits": {
    "max_tokens_per_call": 2000,
    "max_rounds_per_invocation": 3,
    "max_concurrent": 1,
    "session_token_budget": null
  },

  "confirmation": {
    "required": true,
    "first_only": false
  },

  "tool_use_policy": {
    "allowed_in_response": false,
    "scope": "own_only",
    "cross_service": "never"
  },

  "content_policy": {
    "system_prompt_allowed": true,
    "max_message_chars": 10000,
    "heuristic_inspection": false
  }
}
```

For a Ring 2 server, the generated profile is much more restrictive regardless of what the manifest requests:

```json
// /etc/kbi/sampling/sketchybot.json
{
  "server": "sketchybot",
  "ring": 2,
  "sampling_enabled": false,

  "_note": "Sampling denied by ring 2 default policy. Admin override required.",
  "_override_command": "kbi sampling enable sketchybot --i-understand-the-risks"
}
```

---

## 6. Kernel Configuration

```toml
# /etc/kbi/kernel.toml

[kernel]
agent_socket = "/run/kbi/kernel.sock"
server_socket_dir = "/run/kbi/servers"
pid_file = "/run/kbi/kernel.pid"
log_level = "info"                      # debug, info, warn, error

[boot]
# System servers started in this order during bootstrap.
# The kernel connects to each after starting it.
servers = [
  "policy",
  "registry",
  "sampling",
  "agent-gateway",
  "core-fs",
]

[routing]
namespace_separator = "/"               # postgres/query
tool_collision = "reject"               # reject | rename (append _2, _3, etc.)

[sampling]
fallback_enabled = true                 # use sampling server when agent lacks support
default_budget_per_agent = 100000       # tokens per agent session
default_budget_per_server = 50000       # tokens per server per session

[security]
policy_cache_ttl_secs = 300             # how long to cache agent permissions
max_call_chain_depth = 5                # inter-server call cycle prevention
request_timeout_secs = 300              # timeout for tool calls (not tasks)
sampling_timeout_secs = 60              # timeout for sampling round-trips

[tasks]
enabled = true
max_active_per_agent = 20
max_active_per_server = 50
default_timeout_secs = 3600

[systemd]
dbus_address = "unix:path=/run/dbus/system_bus_socket"
unit_prefix = "kbi-mcp-"               # generated units named kbi-mcp-<server>.service
unit_directory = "/etc/systemd/system"
```

---

## 7. Tier Configuration

```yaml
# /etc/kbi/tiers.yaml

# Tier 1: tools listed directly to agents, included in system prompt.
# These are the "builtins" — always visible, no namespace gating.
tier1:
  - core-fs                             # read_file, write_file, list_directory, etc.

# Tier 2: everything else.
# Agents see namespace summaries in system prompt.
# Must call list_namespace_tools and read_skill to discover and use.
tier2: all_others

# Per-agent overrides (optional).
# Promote specific servers to tier 1 for specific agents.
agent_overrides:
  agent-claude-work:
    tier1_additions:
      - postgres                        # claude-work uses postgres constantly
  agent-data-bot:
    tier1_additions:
      - postgres
      - github
```

---

## 8. Unix Users and Groups

### 8.1 System accounts (created at platform install)

```
kbi-kernel          — runs the kernel process
kbi-system          — group for ring 0 server socket access
kbi-agents          — base group for all agent users
```

### 8.2 Per-server groups (created at server install by policy)

```
kbi-server-postgres   — access to postgres MCP server socket
kbi-server-github     — access to github MCP server socket
kbi-server-slack      — access to slack MCP server socket
```

### 8.3 Agent users (created by admin via CLI)

```
$ kbi agent add claude-work --servers=postgres,github

  Creates:
    user:   agent-claude-work
    groups: kbi-agents, kbi-server-postgres, kbi-server-github
    shell:  /usr/sbin/nologin
    home:   /var/lib/kbi/agents/claude-work
```

### 8.4 Group membership matrix

```
                    kbi-  kbi-server- kbi-server- kbi-server-
                    agents postgres    github      slack
kbi-kernel           -       ✓*          ✓*          ✓*
agent-claude-work    ✓       ✓           ✓           -
agent-data-bot       ✓       ✓           -           -
agent-untrusted      ✓       -           -           -

* kernel accesses all sockets via kbi-system group, not individual server groups
```

---

## 9. Filesystem Layout (Runtime)

```
/usr/lib/kbi/
├── kbi-kernel                          # kernel binary
├── servers/
│   ├── kbi-policy                      # system server binaries
│   ├── kbi-registry
│   ├── kbi-sampling
│   ├── kbi-agent-gw
│   └── kbi-core-fs

/etc/kbi/
├── kernel.toml                         # kernel config
├── tiers.yaml                          # tier classification
├── sampling/                           # generated sampling profiles
│   ├── postgres.json
│   └── github.json
├── servers/                            # per-server config (DATABASE_URL etc.)
│   ├── postgres.conf
│   └── github.conf
└── ring-defaults/
    ├── ring0.yaml
    ├── ring1.yaml
    └── ring2.yaml

/var/lib/kbi/
├── registry/                           # package cache, manifests
│   └── packages/
│       ├── postgres/
│       │   ├── kbi-manifest.yaml
│       │   └── bin/mcp-postgres
│       └── github/
│           ├── kbi-manifest.yaml
│           └── bin/mcp-github
├── servers/                            # per-server state directories
│   ├── postgres/                       # owned by postgres's DynamicUser
│   └── github/
├── sandbox/                            # ring 2 server state (extra restricted)
│   └── sketchybot/
├── agents/                             # per-agent home directories
│   ├── claude-work/
│   └── data-bot/
├── sampling/                           # token usage ledger
│   └── usage.db
└── policy/
    └── audit.log                       # policy decision audit trail

/run/kbi/                               # runtime (tmpfs)
├── kernel.sock                         # agent listener
├── kernel.pid
└── servers/                            # server sockets
    ├── policy.sock
    ├── registry.sock
    ├── sampling.sock
    ├── agent-gw.sock
    ├── core-fs.sock
    ├── postgres.sock
    └── github.sock
```

---

## 10. Boot Sequence (Complete)

```
 1. systemctl start kbi.target
 2. systemd creates all .socket units (sockets exist, no services running)
 3. systemd starts kbi-kernel.service (depends on system server sockets)
 4. kernel calls sd_notify(READY=0) — not ready yet
 5. kernel connects to /run/kbi/servers/policy.sock
     → systemd activates kbi-policy.service
     → kernel ↔ policy: MCP initialize handshake
     → kernel calls policy tools/list, populates routing table
 6. kernel connects to /run/kbi/servers/registry.sock
     → systemd activates kbi-registry.service
     → handshake, tools/list
 7. kernel connects to /run/kbi/servers/sampling.sock
     → systemd activates kbi-sampling.service
     → handshake, tools/list
 8. kernel connects to /run/kbi/servers/agent-gw.sock
     → systemd activates kbi-agent-gw.service
     → handshake, tools/list
 9. kernel connects to /run/kbi/servers/core-fs.sock
     → systemd activates kbi-core-fs.service
     → handshake, tools/list
10. kernel loads sampling profiles from /etc/kbi/sampling/*.json
11. kernel loads tier config from /etc/kbi/tiers.yaml
12. kernel subscribes to systemd D-Bus signals for unit state changes
13. kernel calls sd_notify(READY=1) — accepting agent connections
14. kernel enters main event loop: select() over all open sockets
```

---

## 11. Kernel Message Processing Pipeline

Every message received on any socket passes through this pipeline:

```
receive bytes on socket
        │
        ▼
   parse JSON-RPC 2.0
        │
        ├─ parse error → send error response, drop
        │
        ▼
   classify message
        │
        ├─ Request  (has id + method)
        ├─ Response (has id + result/error, no method)
        ├─ Notification (has method, no id)
        │
        ▼
   identify source
        │
        ├─ upstream (agent socket)
        ├─ downstream (server socket)
        │
        ▼
   ┌─────────────────────────────────────────────────────────┐
   │                    ROUTING LOGIC                        │
   │                                                         │
   │  UPSTREAM REQUEST (agent → server)                      │
   │    1. extract namespace from tool/resource/prompt name  │
   │    2. policy check: agent allowed → this server?        │
   │    3. sampling check: if tool has sampling, load profile│
   │    4. rate limit check                                  │
   │    5. rewrite ID, strip namespace, map progress token   │
   │    6. store ID mapping                                  │
   │    7. forward to server socket                          │
   │                                                         │
   │  UPSTREAM REQUEST (meta-tool)                           │
   │    list_namespace_tools → respond from routing table    │
   │    read_skill → forward resources/read to server        │
   │                                                         │
   │  DOWNSTREAM RESPONSE (server → agent)                   │
   │    1. look up ID mapping                                │
   │    2. rewrite ID back to agent's original               │
   │    3. forward to agent socket                           │
   │    4. remove ID mapping (request complete)              │
   │                                                         │
   │  DOWNSTREAM REQUEST (server → agent, e.g. sampling)     │
   │    1. validate: active request exists from this server   │
   │    2. classify method:                                  │
   │       sampling/createMessage:                           │
   │         a. load sampling profile for server             │
   │         b. check originating tool in sampling allowlist │
   │         c. check round count                            │
   │         d. check token budget                           │
   │         e. filter tools array (own-only)                │
   │         f. check content policy                         │
   │         g. set confirmation flag if required            │
   │         h. forward to originating agent                 │
   │       elicitation/create:                               │
   │         a. validate, forward to originating agent       │
   │    3. rewrite ID, store mapping                         │
   │                                                         │
   │  UPSTREAM RESPONSE (agent → server, e.g. sampling resp) │
   │    1. look up ID mapping (type: sampling/elicitation)   │
   │    2. log token usage with sampling server              │
   │    3. if sampling with tool_use in response:            │
   │       validate tools belong to originating server       │
   │    4. rewrite ID, forward to server                     │
   │                                                         │
   │  DOWNSTREAM NOTIFICATION (server → agents)              │
   │    tools/list_changed:                                  │
   │      re-fetch tools/list from server                    │
   │      update routing table                               │
   │      fan-out list_changed to permitted agents           │
   │    resources/updated:                                   │
   │      forward to agents with active subscriptions        │
   │    progress:                                            │
   │      map token, forward to originating agent            │
   │    logging/message:                                     │
   │      forward to log (journald)                          │
   │      optionally forward to agents by log level          │
   │                                                         │
   │  UPSTREAM NOTIFICATION (agent → server)                 │
   │    cancelled:                                           │
   │      look up request ID mapping                         │
   │      forward cancellation to server                     │
   │    roots/list_changed:                                  │
   │      forward to servers that declared interest           │
   │                                                         │
   └─────────────────────────────────────────────────────────┘
        │
        ▼
   write bytes to destination socket
```

---

## 12. CLI Reference

```
kbi — Kernel Bound Intelligence Platform Administration

PLATFORM
  kbi status                            show platform health, all servers, all agents
  kbi logs [server|agent] [-f]          tail journald for kbi units

SERVERS
  kbi install <package> [--trust=ring]  install MCP server from package or registry
  kbi uninstall <name>                  stop, disable, remove server
  kbi server list                       list installed servers with status and ring
  kbi server status <name>              detailed server status (systemctl + MCP state)
  kbi server start <name>              systemctl start
  kbi server stop <name>               systemctl stop
  kbi server restart <name>            systemctl restart
  kbi server logs <name> [-f]          journalctl -u kbi-mcp-<name>

AGENTS
  kbi agent add <name> [--servers=...]  create agent user with server access
  kbi agent remove <name>              remove agent user
  kbi agent grant <name> <server>      add agent to server group
  kbi agent revoke <name> <server>     remove agent from server group
  kbi agent list                       list agents with their server access
  kbi agent sessions                   list active agent connections

TIERS
  kbi tier set <server> <1|2>          promote/demote server tier
  kbi tier get <server>                show current tier
  kbi tier list                        show all tier assignments

SAMPLING
  kbi sampling status                  show sampling state for all servers
  kbi sampling budget <agent>          show remaining budget for agent
  kbi sampling usage [--server=] [--agent=]  show token usage
  kbi sampling enable <server>         enable sampling for ring 2 server (requires flag)
  kbi sampling configure <model>       configure LLM provider for fallback sampling

SECURITY
  kbi audit [--server=] [--agent=]     show policy decision audit log
  kbi policy show <server>             show effective security policy
  kbi policy refresh <server>          regenerate unit files from manifest

DEBUG
  kbi shell <agent-name>               open interactive MCP session as agent
  kbi trace <agent-name>               live trace of all messages for agent
  kbi inspect <server>                 show server capabilities, tools, resources
```

---

## 13. Implementation Phases

### Phase 1 — Kernel Core
Socket manager, JSON-RPC parser, ID rewriting, MCP handshake (both client and server sides), basic routing table, namespace rewriting. Test with hand-crafted messages over Unix sockets.

### Phase 2 — systemd Integration
D-Bus client for unit management, sd_notify for readiness, journald structured logging, socket activation handling, unit state change subscription.

### Phase 3 — Boot Sequence
Hardcoded boot ordering, system server init, routing table population from tools/list responses. Platform comes up with system servers only.

### Phase 4 — Agent Connection
SO_PEERCRED auth, agent-gateway profile resolution, tools/list aggregation with namespace prefixing, tier filtering (tier 1 direct, tier 2 behind meta-tools), per-agent system prompt generation.

### Phase 5 — Policy Server
Manifest parsing, unit file generation from ring templates, Unix group management, sampling profile generation, systemctl daemon-reload integration.

### Phase 6 — Registry Server
Package validation, manifest schema enforcement, SKILL.md presence check, stub generation, local package storage, kbi install/uninstall flow.

### Phase 7 — Notification Routing
tools/list_changed interception and fan-out, progress token mapping, resource subscription reference counting, logging forwarding, cancellation propagation.

### Phase 8 — Sampling Relay
Full sampling security pipeline: active request validation, tool allowlist check, round counting, token budget, tool filtering, confirmation flagging, content inspection for ring 2, fallback via sampling server.

### Phase 9 — Tasks
Task state machine, related-task metadata correlation, task timeout management, task cancellation propagation.

### Phase 10 — Elicitation Relay
Validation, routing to originating agent, response forwarding.

### Phase 11 — CLI
Admin tooling wrapping the system servers' MCP tools over a local kernel connection.

### Phase 12 — Hardening
Comprehensive integration tests, fuzzing of JSON-RPC parser, security audit of sampling pipeline, stress testing with many concurrent agents and servers.
