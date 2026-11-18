# ADR-0034 — Reference platforms and harness extraction

- Status: Settled (owner) for platforms. Accepted for extraction.
- Date: 2026-11-18
- Decision IDs: D-04, D-27, D-33–D-36, D-38 · Step: S-080

## Context

The owner identifies Windows as the primary deployment target and Linux as fully supported. Both need native E2 evidence. The upstream graph has library seams for each platform, and importing all of core would retain unrelated product code. The source inventory records the pin, graph and required adaptations.

## Decision

Use the pinned Codex turn loop, subscription login, Responses transport, tool hooks and context primitives at module granularity in a separate harness workspace. Select the local worker backend by host and verified capabilities. On Windows, probe PSEC and the filesystem restrictions required by the actual policy. On Linux, probe the namespace/mount and network restrictions used for the worker. Keep trusted transport and gateway credentials in a separate process from worker code.

If a host cannot enforce E2, disable the affected built-ins and run scripts only through a runtime-controlled sandbox that enforces the same restrictions. If that sandbox is unavailable, report the limitation and refuse the script. Never retry a denied worker with wider permissions. Native tests on both platforms must cover network denial, credential isolation, workspace confinement and continued trusted transport.

## Consequences

The source spike establishes where to cut the graph. Independent builds, worker enforcement and live entitlement have separate gates in Phase 7. The existing daemon's Unix signal handlers and store's Unix private-file creation also need Windows equivalents before end-to-end Windows support can be claimed.
