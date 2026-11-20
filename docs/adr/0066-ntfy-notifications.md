# ADR-0066: ntfy notifications

- Status: Accepted (default, reversible)
- Date: 2026-11-20
- Decision IDs: SPEC §11.2, §12.3, INV-01, INV-04, INV-05 · Step: S-123

## Context

OpenChums persists alerts and approval requests for paired clients. It needs an optional channel to
draw the user's attention when the client is closed.

## Decision

Use an authenticated private ntfy topic as the first channel. The owner configures the topic and
enables one notification connector in the daemon. The connector implements `notify.send` on
standard MCP and publishes through ntfy's documented HTTPS API using a stored access token.
The runtime reserves that tool on notification-role packages for its alert delivery path.
[ntfy publishing API](https://docs.ntfy.sh/publish/#publish-as-json)

An outgoing message contains a generic title for the alert kind and its ID. A paired client is
required to view or approve the underlying action. The daemon observes newly committed alert
records through the existing change feed. It attempts delivery once and records a warning on
failure. Alert state and availability to clients are independent of delivery.

## Consequences

The connector accepts HTTPS and permits HTTP on an IP loopback address for offline testing.
An alert can still be read after a delivery failure or a restart. Best-effort delivery does not
replay older alerts on startup. Quiet hours and approval via a notification channel remain open
under D-24.
