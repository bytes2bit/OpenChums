# OpenChums

OpenChums is a self-hosted runtime for persistent personal AI assistants called **Chums**.
The contract is [SPEC.md](SPEC.md); the build order is [PLAN.md](PLAN.md); agents start at [AGENTS.md](AGENTS.md).

Status: early implementation. Nothing here is ready for use.

## Extraction scope

OpenChums is a **harness-only source fork** of [OpenAI Codex](https://github.com/openai/codex) (SPEC §4.3, D-04).
It retains only the Codex agent loop, request/stream handling, ChatGPT subscription authentication and refresh,
model capability discovery, context/compaction primitives, tool dispatch, sandbox and approval hooks, and the
dependencies those paths need. It does **not** include the upstream CLI/TUI, GUI, App Server or unrelated
product features, and it never requires an installed `codex` executable. The OpenChums daemon, store,
gateway, connectors and clients are OpenChums code.

Upstream source is imported at a pinned commit in plan step S-081, with its provenance inventory, `LICENSE`
and `NOTICE` preserved alongside it.

## Licensing

- Code imported from OpenAI Codex stays under its upstream licence (Apache-2.0) with its notices preserved.
- The licence for OpenChums-authored code is **not yet chosen** (owner decision D-28). Until it is, no licence
  is granted for OpenChums-authored code, and this repository must not be published.
