# ADR-0019: Agent-gateway's role and KBI's instructions to clients

Date: 2026-11-05
Status: Proposed
Amends: ADR-0009 decision 1 (what agent-gateway keeps), ADR-0010 decision 3 (reader of `tiers.yaml`), ADR-0015 decision 4 (namespace summary), ADR-0017 decision 9 (agent-gateway fallback); architecture.md Revision 2 sections 1, 7 and 11, and the README sections on agent-gateway and tool discovery
Source: design review following the audit (kbi-audit-2026-10-20.md). The original intent was lost in later documents and is restated here.

## Context

A central purpose of KBI is to prevent tool-quantity creep and to make cross-server work practical. An agent's client should not receive thousands of tool names and schemas from every server the agent can reach. KBI presents all permitted servers as one MCP server. It gives the client a small set of directly listed tools, a map of everything else, and detail on demand.

The original design implemented this with tiered discovery:

- Tier 1 tools are listed directly.
- Tier 2 servers appear only as namespace summaries, reached through `list_namespace_tools` and `read_skill`.

The README says the agent "sees namespace summaries in its system prompt". Agent-gateway was given "tier classification" and "per-agent system prompt generation" (`system_prompt.rs`), and Phase 5 lists "per-agent system prompt generation".

None of the documents said what that system prompt is or how it reaches the agent. Later records treated it as incidental. ADR-0009 listed it among agent-gateway's remaining duties without definition. ADR-0015 and ADR-0017 referred to "system prompts" in passing. A design review then nearly moved it into the kernel as a formatting detail.

It is neither incidental nor a kernel concern.

- **Where it lives.** From the client's point of view, KBI is a single MCP server. Every MCP server may return `instructions` in its `initialize` result. The "system prompt" is KBI's own instructions to the client, assembled for each agent. It is what lets a model know that Tier 2 namespaces exist and how to reach them. Without it, tiered discovery does not work.
- **What "generation" means.** It means assembly from known data, not inference.

## Decision

### Purpose

1. KBI's design is driven by keeping the client's context small while giving access to every permitted server:
   - a short directly listed tool set;
   - a map of everything else;
   - on-demand detail.

   Changes that affect what a client sees are judged against this purpose. The README and the architecture overview state it explicitly.

### Terminology

2. "System prompt" in the README, the architecture plan and ADR-0009, ADR-0015 and ADR-0017 means KBI's per-agent instructions: the `instructions` string the kernel returns in its `initialize` result to the agent's client. The term never refers to:
   - the client's own system prompt;
   - a future operator agent's system prompt;
   - downstream servers' instructions passed through.

   New documents use the term "KBI instructions".

### Roles

3. Agent-gateway decides how each agent sees the platform. For a given agent it assembles a profile containing:
   - **tier placement:** which permitted servers and tools are Tier 1, including per-agent promotions and `hide` lists from `tiers.yaml` (ADR-0015 decision 8);
   - **KBI instructions:** the text for the kernel's `initialize` result.

   Assembly is deterministic: templates filled from known data. It involves no inference.
4. The inputs to the profile are:
   - the agent's permitted servers, which the kernel supplies from its own group lookup (ADR-0009 decision 9);
   - whether the agent has exec;
   - `tiers.yaml`;
   - each server's one-line summary, taken from its manifest description.
5. The kernel delivers and enforces. At agent connect it requests the agent's profile from agent-gateway, places the KBI instructions in its `initialize` result, and enforces tier placement and the compiled-in exec gate (ADR-0010 decision 18). When the agent's permissions or the set of installed servers change, the kernel requests a new profile. Changes to tier placement reach the client through `notifications/tools/list_changed`. The KBI instructions of an existing connection stay as they were sent, as MCP fixes them at `initialize`.

### Content of KBI instructions

6. KBI instructions contain:
   - a short explanation that KBI aggregates several servers, with tools available directly and through namespaces;
   - the agent's Tier 2 namespaces, each with its one-line summary;
   - how to reach them: `list_namespace_tools` for a namespace's tools and schemas, `read_skill` for its usage guide;
   - that calling `list_namespace_tools` without a namespace returns the agent's current namespaces.

   They do not repeat schemas of Tier 1 tools, which the client already receives in `tools/list`.
7. `list_namespace_tools` called without a namespace returns the agent's current namespaces with their summaries, assembled the same way. This is the live view for sessions whose KBI instructions predate a later install or grant.

### Downstream servers' own instructions

8. A downstream server's `instructions`, from its own `initialize` result, are not included in KBI instructions. They are returned with that server's on-demand material: appended to `read_skill` output and included in `list_namespace_tools` output for that namespace. They therefore reach the client only when the model asks about that server.

### Untrusted text

9. Server summaries and downstream instructions come from package authors and are untrusted.
   - Summaries are single-line plain text, with control characters removed, capped in length (proposal: 120 characters), and listed as quoted data in a clearly delimited section of the KBI instructions.
   - Downstream instructions are capped (proposal: 8 KiB) and delivered only on demand.
   - Summaries are shown to root in the install review (ADR-0010 decision 14).

### Fallback and ownership

10. If agent-gateway is unavailable, the kernel reads `tiers.yaml` itself and returns plain KBI instructions listing the permitted namespaces and their summaries (ADR-0017 decision 9).
11. In the ADR-0010 ownership table, the reader of `tiers.yaml` is agent-gateway, with the kernel reading it only for the fallback in decision 10.

### Documentation

12. The README's description of agent-gateway and its "Tool discovery" section describe KBI instructions as defined here. The architecture overview opens with the purpose in decision 1. The agent integration document (`docs/agent-integration.md`) explains KBI instructions and the meta-tools for client authors.

## Consequences

- Tiered discovery has a defined delivery path: the standard MCP `instructions` field, with a live complement in `list_namespace_tools`.
- The kernel stays mechanism. Presentation and tier policy stay in agent-gateway, and agent-gateway has a clear, specific job.
- A future operator agent sees KBI as one MCP server like any other client and receives the same instructions. It needs nothing additional now.
- Agent-gateway gains a template for KBI instructions and the profile request handler. The kernel gains the request at agent connect and on change, and the no-argument form of `list_namespace_tools`.

## Alternatives considered

- **Assemble KBI instructions in the kernel.** Rejected. It places presentation and policy in the kernel, contrary to the microkernel split and to ADR-0017's router, which performs no blocking work.
- **Concatenate downstream servers' instructions into KBI instructions.** Rejected. It defeats the purpose in decision 1 and gives every package author text in the client's always-loaded context.
- **A subscribable resource carrying the instructions for live updates.** Not adopted now. `list_namespace_tools` without arguments covers the live view within standard MCP behaviour. A resource can be added later if a client or the operator agent needs it.
- **LLM-generated summaries.** Rejected for now. Manifest descriptions are sufficient, and assembly stays deterministic and auditable.

## Verification needed

- Confirm how target clients (Claude Code first) present a server's `instructions` to the model, including whether they truncate it, so the template and length budgets can be set accordingly.
