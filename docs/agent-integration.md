# Agent Integration

This document is for people who connect MCP clients to KBI: users configuring Claude Code, Cursor or another client, and authors of agents and agent harnesses. It describes what a client sees and how to use it. For the platform's internals, see `architecture.md` (sections 7, 9 and 13).

## 1. What KBI looks like to a client

To your client, KBI is **one MCP server**. Behind it, the KBI kernel connects to every MCP server your account is permitted to use. Your client does not receive every tool from every server, which would crowd its context. Instead it receives:

- **KBI instructions:** the `instructions` field of KBI's `initialize` result. They list the namespaces (servers) available to you, each with a one-line summary, and explain how to open them.
- **A short tool list:** the Tier 1 tools listed directly (filesystem tools from your own core-fs instance, and any servers root promoted for you), plus two meta-tools.
- **Resources, resource templates and prompts** from your permitted servers.

Everything else is fetched on demand through the meta-tools.

## 2. Requirements

- Your client runs under a Linux account that root has made an agent (`kbi agent add <user>`), or as root. The account must be a member of `kbi-agents` to open the kernel socket.
- The `kbi` command is installed. It provides `kbi connect`.

Which servers you can use is decided by your account's groups (`kbi-server-<name>`). Whether you can write files and run commands is decided by `kbi-exec`. Root manages both with the `kbi agent` commands, or with ordinary Linux tools.

## 3. Connecting

Configure KBI as an ordinary stdio MCP server whose command is `kbi connect`:

```json
{
  "mcpServers": {
    "kbi": { "command": "kbi", "args": ["connect"] }
  }
}
```

In Claude Code, the equivalent command-line form is `claude mcp add kbi -- kbi connect`.

`kbi connect` copies messages between your client and the kernel socket, `/run/kbi/kernel.sock`, without interpreting them. The kernel identifies you by the account the bridge runs as, so **your agent identity is the account that launched your client**. There are no tokens or passwords.

### 3.1 Running a client as a dedicated agent account

To give an agent its own account, with its own permissions and home directory, start the client under that account by any normal Linux means:

```sh
run0 -u claude claude              # systemd run0
sudo -u claude -i claude           # sudo
machinectl shell claude@           # a full login session for claude
```

Long-running agents can run as a systemd user service with lingering enabled (`loginctl enable-linger claude`), or as a system service with `User=`. An example of the latter, which is not part of the KBI platform:

```ini
# /etc/systemd/system/my-agent.service   (example only)
[Unit]
Description=Headless agent running as claude
Wants=kbi.target
After=kbi.target

[Service]
User=claude
ExecStart=/usr/local/bin/my-agent --mcp-config /home/claude/.config/my-agent/mcp.json
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

### 3.2 Several connections from one account

An agent and its sub-agents usually run as the same account and open several connections. They are all **the same agent**: they share its permissions, its sessions to servers, its core-fs instance and its sampling budgets. If you want separate permissions for a sub-agent, run it under a separate account.

## 4. KBI instructions and the meta-tools

### 4.1 KBI instructions

KBI instructions are assembled for your account when your client connects. A typical example:

```
KBI connects you to several MCP servers through this one connection.
Some tools are listed directly. Others are grouped into namespaces that you open on demand.

Namespaces available to you. Descriptions are supplied by each server's package:
- postgres: "PostgreSQL query, schema inspection, and LLM-assisted analysis."
- github: "GitHub issues, pull requests, and repository search."

To use a namespace:
- call list_namespace_tools with {"namespace": "<name>"} for its tools and their schemas;
- call read_skill with {"namespace": "<name>"} for its usage guide.
Call list_namespace_tools with no arguments to see your current namespaces.
This list can change during a session.
```

Clients should pass `instructions` to the model, for example by adding them to the system prompt. Without them, the model does not know the namespaces exist. Namespace descriptions are written by package authors, so KBI presents them as quoted data, one line each, at most 120 characters.

The instructions are fixed when the connection starts, as MCP specifies. If root installs a server or changes your access during the session, the instructions are not resent. Calling `list_namespace_tools` with no arguments always returns the current namespaces.

### 4.2 `list_namespace_tools`

| Call | Result |
|---|---|
| `{"namespace": "postgres"}` | The namespace's tools with full input schemas, each tool's original name, and the postgres server's own `instructions`, if it has any. |
| `{}` | Your current namespaces, each with its summary. |

Tools returned here can be called with `tools/call` using their wire names (5.1), exactly like listed tools.

### 4.3 `read_skill`

`{"namespace": "postgres"}` returns the server's SKILL.md usage guide, followed by the server's own `instructions`, if any. A skill guide usually describes workflows and pitfalls that schemas cannot.

### 4.4 Gated tools

Core-fs `write_file` and `execute_command` appear, both in `tools/list` and in `list_namespace_tools`, only if your account has exec. Calls to them are refused otherwise.

## 5. Names on the wire

### 5.1 Tools and prompts

Tools and prompts are named `<server>__<name>`, for example `postgres__query`. A name that is not made of letters, digits, `_` and `-`, or that would be too long, is mapped to a stable form: invalid characters become `_` and a short hash is appended. For example, `admin.tools.list` on server `myserver` becomes `myserver__admin_tools_list_<hash>`, where `<hash>` is the first six hex characters of the SHA-256 of the original name.

Mapped names are stable across restarts. The original name is available:
- in the tool's `_meta` as `dev.kbi/originalName`;
- in `list_namespace_tools` output.

A SKILL.md that refers to `admin.tools.list` can therefore be matched to the wire name.

### 5.2 Resource URIs

Resource URIs are prefixed with the server they belong to: `kbi://<server>/<original URI>`. For example, `file:///home/u/notes.md` from the `notes` server becomes `kbi://notes/file:///home/u/notes.md`.

- **Templates** keep working. `kbi://notes/file:///{path}` expands normally.
- **Opaque strings.** Treat these URIs as opaque. Send them back to KBI exactly as received for `resources/read`, `resources/subscribe` and completion. Do not normalize slashes, and do not strip `?` or `#`.
- **Links in results.** URIs inside tool results, prompt results and sampling requests (`resource_link` and embedded resources) are rewritten the same way, so you can read them back through KBI.
- **Passing a resource to a tool.** Tools expect the server's own URI, not the `kbi://` form. Every rewritten link carries the original in its `_meta` as `dev.kbi/originalUri`; pass that value. KBI never rewrites strings inside tool arguments.

## 6. Capabilities your client may offer

During a call, servers may send requests back to your client: sampling (asking your LLM for a completion), elicitation (asking you for input) and roots (asking which directories you work in). KBI forwards these only if your client declared the capability when it connected. They are always relayed to the same connection that made the originating call.

- **Sampling.** Declare `sampling` if your client can perform completions for servers. Every request is checked against what root approved for that server and tool: allowed tools, rounds, token budget and tool-use policy. If your client does not support sampling, KBI may use its own fallback provider, where root configured one.
- **Elicitation.** Declare `elicitation` if your client can ask its user for input. As with sampling, only tools root approved can elicit.
- **Roots.** Declare `roots` if your client can report its working directories. KBI forwards roots requests only to servers root allowed to see them. Otherwise servers receive an empty list.

Requests from untrusted (Ring 2) servers are denied unless root explicitly enabled them.

**Server logs.** KBI advertises `logging`. Send `logging/setLevel` to receive servers' log messages (`notifications/message`) at that level or more severe. A connection that never sets a level receives none. All of an account's connections share their sessions to a server, so the server is sent the most verbose level any of them asked for, and KBI filters per connection. Every server log message is also written to the journal.

## 7. Changes during a session

- **Tools added or removed:** when root grants or revokes a server, installs or removes one, or a server changes its own tool list, KBI sends `notifications/tools/list_changed`, and the resources and prompts equivalents. Clients should re-fetch the lists.
- **Exec revoked:** gated tools disappear, running commands are terminated, and pending writes fail.
- **Access to a server revoked:** in-flight calls to that server fail with an error, and the server's tools disappear.

## 8. Errors you may see

KBI returns ordinary JSON-RPC errors with a readable message. Common cases:

| Situation | What you see |
|---|---|
| Your account may not use the server or tool | Permission error naming the server or tool |
| The server failed to start or crashed repeatedly | `server postgres failed: start limit reached; run "kbi server reset postgres"` (root runs the command) |
| The server speaks an MCP revision KBI does not support | An error naming both revisions |
| The server is busy and its concurrency limit was reached | The request waits briefly, then fails with a timeout error |
| A message larger than KBI's limit (16 MiB by default) | An error. The connection stays open. |
| A malformed message | A JSON-RPC parse error. The connection stays open. |

## 9. Protocol revision

KBI speaks MCP revision `2025-11-25`. A client that cannot use it should disconnect when it receives KBI's `initialize` result, as MCP specifies.

## 10. Troubleshooting

- `kbi agent sessions`: live connections and the sessions each agent holds.
- `kbi status`: server and platform health, including system servers running in degraded mode.
- `kbi trace <user>`: a live trace of an agent's messages (root).
- `kbi audit --agent=<user>`: the kernel's security decisions for an agent: allowed and denied calls, relays and permission changes.
