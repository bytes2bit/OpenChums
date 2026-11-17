# ADR-0002: Standard MCP with official SDKs; OpenChums metadata beside it

- Status: Settled (owner) for D-05; Accepted (default, reversible within D-05) for D-06
- Date: 2026-11-17
- Decision IDs: D-05, D-06 · Step: S-008

## Context
SPEC §11.4. Connectors expose capabilities to Chums; existing MCP servers must work unchanged.

## Decision
- D-05 (owner): use the published MCP standard and maintained official SDKs. No fork, no private dialect, no
  change to MCP messages, handshake or tool schemas. An ordinary MCP server works as a capability connector with
  runtime-side configuration for auth and effect classification.
- D-06 (default): capabilities are standard MCP tools/resources. Policy, event, lifecycle and packaging metadata
  live in a separate OpenChums manifest (`connector.json`) and a separate documented event/lifecycle interface.
  S-055 pins a verified published protocol revision and compatible official SDK versions in its own ADR.

## Consequences
- The gateway is itself a standard MCP server (per-session, loopback, bearer token); connectors are standard
  MCP servers reached through a standard MCP client.
- Unmanifested tools default to `external.irreversible` until the user classifies them (§10.1).
