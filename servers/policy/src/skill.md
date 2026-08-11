# KBI Policy Server

The policy server manages security profiles for MCP servers installed on the KBI platform. It generates systemd unit files, sampling profiles, and Unix groups that enforce the platform's trust ring model.

## Tools

### create_profile
Create a complete security profile for a new MCP server.

**Arguments:**
- `manifest_yaml` (string, required): Contents of the server's `kbi-manifest.yaml`.
- `ring` (integer, required): Trust ring to assign (0, 1, or 2). Must be >= the manifest's `minimum_ring`.

**What it does:**
1. Parses and validates the manifest.
2. Creates the Unix group `kbi-server-{name}`.
3. Generates systemd `.service` and `.socket` unit files based on the ring's sandbox template.
4. Generates a sampling profile at `/etc/kbi/sampling/{name}.json`.
5. Triggers `systemctl daemon-reload`.

### set_trust_level
Change an existing server's trust ring. Regenerates unit files and sampling profile with the new ring's security parameters.

**Arguments:**
- `server_name` (string, required): Name of the server to modify.
- `ring` (integer, required): New ring level.
- `manifest_yaml` (string, required): The server's manifest.

### grant_permission
Grant an agent user access to an MCP server by adding them to the server's Unix group.

**Arguments:**
- `username` (string, required): Agent Unix username (e.g., `agent-claude-work`).
- `server_name` (string, required): Server to grant access to.

### revoke_permission
Revoke an agent's access by removing them from the server's Unix group.

**Arguments:**
- `username` (string, required): Agent Unix username.
- `server_name` (string, required): Server to revoke access from.

### audit
Return recent entries from the policy decision audit log.

**Arguments:**
- `limit` (integer, optional): Maximum entries to return. Default 50.

### get_sampling_profile
Read and return the sampling profile JSON for a server.

**Arguments:**
- `server_name` (string, required): Server to query.

## Trust Rings

- **Ring 0**: System servers. Elevated privileges, no resource limits.
- **Ring 1**: Trusted installed servers. Sandboxed with configurable network, capabilities, and resource limits per manifest.
- **Ring 2**: Untrusted servers. Maximum lockdown — no network, no capabilities, tight resource limits, no sampling.
