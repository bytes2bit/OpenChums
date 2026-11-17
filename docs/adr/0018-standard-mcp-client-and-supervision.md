# ADR-0018: Standard MCP client, protocol pin and connector supervision

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: D-05, D-06, §10.1, §11.4, §11.5 · Step: S-055a, S-055

## Context

S-055 must make an ordinary MCP server, built with an official SDK and no OpenChums code, callable
through the gateway. SPEC §11.4 asks for a pinned, verified published protocol revision, compatible
official SDK versions and transports, recorded here. Two more things are needed: a way for the runtime to
launch connectors and hand them their configuration, and a runtime-side way to configure servers that
have no OpenChums manifest.

Verification, 2026-11-17:
- The MCP versioning page (modelcontextprotocol.io/specification/versioning) names **2026-07-28** as the
  current revision. 2026-07-28 replaces the `initialize` handshake with `server/discover` and per-request
  `_meta`. Revisions 2025-11-25 and earlier use the handshake, and the specification's
  backward-compatibility guidance covers talking to them.
- The official Rust SDK `rmcp` 3.5.1, already pinned for the gateway and matching the upstream Codex pin,
  implements 2024-11-05, 2025-03-26, 2025-06-18, 2025-11-25 and 2026-07-28. Its `Auto` client lifecycle
  probes with `server/discover` and falls back to `initialize` when the server is a legacy one.
- `rmcp`'s child-process transport would add the `process-wrap` crate. Its async read/write transport,
  already enabled, speaks the same standard stdio framing over any reader and writer.

## Decision

1. **Revision and SDK.** The runtime prefers MCP 2026-07-28. For a server that predates it, the runtime
   falls back to the `initialize` handshake, offering 2025-11-25. It accepts any revision `rmcp` 3.5.1
   implements (2024-11-05 to 2026-07-28) and refuses any other version a server names. The client is
   `rmcp` 3.5.1 in `Auto` lifecycle mode, with the SDK's 10-second discovery probe and a 30-second limit
   on connecting. The negotiated revision is kept in the connection's status. No MCP message, handshake
   or schema is changed.
2. **Transports.**
   - `stdio`: the runtime spawns the process itself and runs the SDK's standard newline-delimited
     transport over the child's stdin and stdout. It needs no new dependency, and it lets the
     supervisor own the process.
   - `streamable_http`: the SDK's Streamable HTTP client (reqwest). The older HTTP+SSE transport is not
     supported.
3. **Launching a stdio connector** is OpenChums' lifecycle interface, outside MCP.
   - A `./` command resolves inside the installed package. A bare program name is found through `PATH`.
   - The working directory is the connector's state directory, `$OPENCHUMS_HOME/connectors/<id>/state/`.
   - The environment is cleared, then holds only:
     - `PATH` (the daemon's);
     - `HOME`, set to the state directory, and `TMPDIR`, set to its `tmp/`;
     - `LANG=C.UTF-8`;
     - every configuration value, as an upper-cased key: strings as-is, other values as JSON text.
       Secret values are passed only here.
   - Configuration keys `path`, `home`, `tmpdir` and `lang` are therefore reserved.
   - Standard error is kept as a short, redacted tail for diagnostics.
   - Stopping closes standard input, waits two seconds, then kills the process.
4. **Connecting to a Streamable HTTP connector.** The runtime connects to the manifest's URL. When the
   connector has a stored credential (`connector:<id>:auth`), the runtime sends it as
   `Authorization: Bearer`. Configuration values have no standard channel over HTTP, and are not sent.
5. **Discovery.**
   - Tools are read with `tools/list`, all pages, when a connection starts.
   - A tool is exposed as `<id>.<name>` only when its MCP name is a valid tool name. Other names are listed
     in the status as unsupported.
   - Only enabled tools are exposed.
   - The server supplies a tool's description and input schema. The manifest supplies its effect,
     destination parameters and output trust.
   - A tool the manifest does not declare takes the user's classification from `toolEffects`. Without one,
     it has no declared effect, which the gateway treats as `external.irreversible` (§10.1), and its
     output is untrusted (ADR-0016).
6. **Calls.**
   - A call is a standard `tools/call`.
   - When the manifest declares `idempotencyKey`, the action's key is sent in request `_meta` as
     `openchums/idempotencyKey`, which MCP allows for implementation metadata.
   - A JSON-RPC error from the server becomes an error result whose text is connector content.
   - A transport failure or a call timeout (60 seconds) becomes `unavailable`. The pipeline then records
     an external action as `in_doubt` and never retries it (INV-08).
   - MCP defines no reconcile operation, so `reconcile` answers `unknown` and the user is asked, until a
     connector interface for it is defined (M7).
7. **Supervision.**
   - Enabling starts the connection. A failed start or an unexpected exit marks the connector `degraded`
     and retries with backoff: 1 second, doubling, at most 5 minutes. A successful start recovers it to
     `enabled`.
   - Disabling and removing stop the process and cancel retries. Removal also deletes the state
     directory.
   - At boot, enabled and degraded connectors are started.
   - A connector that is not connected has no client, so the gateway reports `connector_unavailable`.
8. **Servers without a manifest** are configured on the runtime side.
   - The user gives an id, a name, a launch and optional configuration fields. The runtime writes a
     manifest for it, with publisher "Added by the user", version `0.0.0`, runtime `>=0.0.0`, the
     `capability` role and no tools. It installs that manifest as a package, so the usual lifecycle and
     hash apply.
   - Every tool of such a server is undeclared. The user classifies a tool with `classify_tool`, which
     is stored in `ConnectorInstall.toolEffects` and audited as `connector.classify`.
   - When a manifest declares no tools, any tool name in its namespace can be enabled; only served tools
     appear.
   - `set_auth_token` stores or clears the HTTP credential, audited as `connector.credential` with refs
     only.

## Consequences

`ConnectorInstall` gains a required `toolEffects` map, and enabled tools and classifications must stay
in the connector's own namespace. Trust tiers, hash checks before launch, and updates remain S-057;
event ingestion remains S-056.

Without a SIGTERM step, a server that ignores end of input loses unflushed work. Its own child
processes may outlive it.

A server that answers `server/discover` but supports no revision from 2026-07-28 on is refused: the SDK
does not fall back in that case. A server from before 2026-07-28 answers `server/discover` as an unknown
method, which does trigger the fallback.

Tool list changes are picked up when a connection restarts, not from `list_changed` notifications.
Servers whose MCP tool names are not lowercase identifiers cannot be used yet.

Revisit this when the specification publishes a newer revision, when `rmcp` is upgraded, or when a
connector needs configuration over HTTP or a reconcile interface.
