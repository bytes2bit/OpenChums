# ADR-0003: Client API is JSON-RPC 2.0 over WebSocket with a resumable event stream

- Status: Accepted (default, reversible until M2)
- Date: 2026-11-17
- Decision IDs: D-07 · Step: S-008

## Context
SPEC §12. Clients (CLI, mobile, desktop, web) are not MCP servers and need phone-to-laptop continuity.

## Decision
JSON-RPC 2.0 over WebSocket, loopback/local socket by default, per-client revocable pairing tokens. Every state
change is published on a per-Chum event stream with monotonically increasing sequence numbers; clients resume
from their last sequence number. Remote access goes through the user's own TLS proxy or private network.

## Consequences
The store keeps a gap-free per-Chum event log (S-033). Approvals and grants originate only here (INV-04).
