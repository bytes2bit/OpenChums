# ADR-0035 — Headless bridge framing

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-04, D-10, E3–E6 · Step: S-081a

## Decision

The daemon launches a child with private stdin and stdout pipes. Each direction sends a four-byte unsigned big-endian byte length followed by one UTF-8 JSON object. Both ends reject zero lengths and bodies above 8 MiB before reading the body. A partial frame, invalid object or unknown version closes the connection. Diagnostics must omit frame data.

Every frame carries the integer protocol version and a positive safe-integer request ID. The daemon assigns distinct IDs for the lifetime of a child. Capabilities returns the capability record. Start, close, interrupt and answer return an acknowledgement or a sanitized error. Send returns events with its request ID and turn ID through the terminal turn-end event, or a terminal error. While a send is pending, interrupt and approval answers use independent request IDs and address that session and turn. An answer also names the pending approval. A caller discards all in-flight IDs when the child exits.

## Consequences

Bounded frames support multiline content and partial pipe reads on both platforms. Both workspaces compile the same strict envelopes and engine payload types. The generated schema is checked with the other protocol documents. Child lifecycle, turn ownership and concurrent dispatch remain responsibilities of the endpoints.
