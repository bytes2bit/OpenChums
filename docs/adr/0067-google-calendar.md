# ADR-0067: Google Calendar read connector

- Status: Accepted (default, reversible)
- Date: 2026-11-20
- Decision IDs: SPEC §11.2, §11.4, §14.2, INV-05, INV-11 · Step: S-124

## Decision

Use Google Calendar for the first read-only calendar package. A single configured calendar and a
read-scoped OAuth bearer token are sufficient. Set the token through the connector's secret field.
The package has no write methods and uses the standard MCP stdio transport.

The tool queries overlapping events from the start of the requested local date to the start of
its successor, so clock changes apply to the event window. It expands recurring occurrences,
traverses pages up to a fixed limit and returns event IDs and provider links where present.
The fixture responses follow the published API. [Google Calendar events.list](https://developers.google.com/workspace/calendar/api/v3/reference/events/list)

## Consequences

A rotating access token must be reconfigured when it expires. Calendar output remains untrusted.
The date window and calendar ID are included with the result for source attribution in a briefing.
