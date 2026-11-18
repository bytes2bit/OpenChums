# ADR-0032: In-process connectors for scenarios and embedders

- Status: Accepted (default, reversible)
- Date: 2026-11-18
- Decision IDs: INV-01, INV-13, §16 · Step: S-077a

## Context
The M2 scenarios (SC-04 to SC-11) need a connector whose calls, effects and reconciliation a test can script and
observe, behind the real gateway, policy pipeline and outbox. The connector runtime launches MCP servers as
processes from installed packages; a scripted `FakeConnector` (testkit) implements the `ConnectorClient` port
directly. Building a scriptable MCP server package for every scenario would test the MCP transport again
(S-055 already does) at the cost of slow, process-bound scenarios.

## Decision
`DaemonOptions.in_process_connectors` takes connectors served in the daemon's process: a namespace, its tool
descriptors (`<namespace>.<tool>`, with effect, destination parameters and output trust as a manifest would
give them) and a `ConnectorClient`. Their tools join every session's tool list and their client is the
pipeline's executor for that namespace, so their calls pass the same choke point: classification, policy,
taint, approval, outbox and alerts (INV-01). The namespace may not be `chum` or repeated, and every tool must
lie in it; otherwise the daemon does not start (`Config`). An in-process namespace takes precedence over an
installed connector of the same name. Production configuration has no way to set it; `openchumsd` passes none.

## Consequences
- Scenarios drive the composed daemon with a scripted connector and the fake engine calling tools through
  the real gateway MCP endpoint (`mcp_tool_invoker`).
- An embedding application (a later Tauri client) can serve a native capability the same way.
- Installed-package connectors stay the only path in production; no core runtime file changes for either
  (INV-13).
