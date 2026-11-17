# ADR-0027: Client API endpoint, client pairing and the resumable event stream

- Status: Accepted (default, reversible)
- Date: 2026-11-17
- Decision IDs: D-07 · Step: S-070a, S-070

## Context
§12.1 fixes JSON-RPC 2.0 over WebSocket on loopback, with a revocable token per client. §12.2 says every state
change is published on a per-Chum stream with increasing sequence numbers, and that a reconnecting client catches
up from its last number. Not settled: how a client authenticates, how the first client gets a token, where
tokens are kept, how a client asks for the stream, and what "catches up" guarantees. The store already keeps a
gap-free per-Chum event log (`stream_events`, S-033).

## Decision
- **Endpoint.** One WebSocket endpoint, `ws://<runtime.listen>/rpc` (default `127.0.0.1:4317`). A
  non-loopback listen address (the user's private network, §12.1) is accepted only when configured and is
  logged as a warning at start. Remote access otherwise goes through the user's own TLS proxy, whose host
  names are allowed in the `Host` check by `[runtime] allowed_hosts`; loopback names and the listen address are
  always allowed. While the daemon runs, `<home>/client-api.url` holds the actual URL for local clients. A
  Unix-domain socket is **deferred**: loopback TCP alone serves the CLI and local clients in M2. Messages are
  text frames of at most 1 MiB; binary frames close the connection. JSON is strict: unknown members are rejected and malformed Unicode is refused (D-37).
- **Authentication.** The upgrade request carries `Authorization: Bearer <token>`; anything else gets 401 before
  the upgrade. A header (not a query parameter) keeps tokens out of URLs and logs, and a web page cannot set it,
  so a malicious site cannot drive the API from a browser. Each request on an open connection rechecks that the
  client is not revoked; a revoked client's connections close.
- **Pairing.** A token is 32 random bytes (base64url) shown once. The store keeps only its SHA-256 in the
  `clients` table (`ClientRecord`), never the token (INV-05). The first client is paired with local filesystem
  access to the home (`openchums init`, which runs as the owner); further clients are paired by an existing one
  with `client.pair`, listed with `client.list` and revoked with `client.revoke`. Every pairing and revocation is
  audited. All paired clients have equal authority: they all act for the one user (§13, single-user v1).
- **Methods.** `client.*` and `events.*` join the §12.2 namespaces. Method names, parameter and result types
  are declared once in `openchums-protocol` (`ClientMethod`), and `cargo xtask gen` publishes them as
  `docs/generated/client-api.*`. Failures use JSON-RPC code -32000 with an `ErrorEnvelope` as `data`.
- **Stream.** `events.subscribe {chumId, afterSeq}` answers `{chumId, latestSeq}` and then sends every event with
  `seq > afterSeq` as an `event` notification (`ChumEvent`), in order, followed by new ones as they are published.
  The store is the only source: a subscription reads `since(lastSent)` whenever the change feed signals a
  publication, so a client receives each missed event exactly once and never a gap, whether it reconnects after
  seconds or days. Events carry identifiers and the changed record; payload content and secrets never appear.
- **Publishing.** A `ChangeFeed` appends to the store's stream and then wakes the subscriptions. Publication
  follows the change it describes; a crash between the two loses the notification, never the change, and clients
  that reconnect read current state through the methods.

## Consequences
- The Client API is a subsystem crate (`openchums-client-api`); it reaches other subsystems only through ports
  the composition root implements.
- `SPEC.md` §12.1 records the deferred local socket and §12.2 the added namespaces.
- A browser-based client would need a different credential carrier (for example the WebSocket subprotocol); not
  needed until rich clients (M8).
