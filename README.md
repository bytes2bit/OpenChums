# OpenChums

OpenChums is a self-hosted runtime for persistent personal AI assistants called **Chums**.
The contract is [SPEC.md](SPEC.md); the build order is [PLAN.md](PLAN.md); agents start at [AGENTS.md](AGENTS.md).

M3 and M4 passed on native Windows and Linux. Both platforms exercised ChatGPT subscription sign-in and refresh, approved sandboxed workers, and the live cache replay. The Windows gate passed on Windows 11 25H2 x64. [Milestone results and reproduction commands](docs/progress.md)

## Extraction scope

OpenChums is a **harness-only source fork** of [OpenAI Codex](https://github.com/openai/codex) (SPEC §4.3, D-04).
The extraction targets the Codex agent loop, request/stream handling, ChatGPT subscription authentication and refresh,
model capability discovery, context/compaction primitives, tool dispatch, sandbox and approval hooks, and the
dependencies those paths need. It does **not** include the upstream CLI/TUI, GUI, App Server or unrelated
product features, and it never requires an installed `codex` executable. The OpenChums daemon, store,
gateway, connectors and clients are OpenChums code.

The harness uses selected Codex modules from `d32c2ba6`. The [source inventory](docs/upstream/README.md) tracks each import and local adaptation. The upstream licence and notice are in `harness/`.

## Licensing

- Code imported from OpenAI Codex stays under its upstream licence (Apache-2.0) with its notices preserved.
- The licence for OpenChums-authored code is **not yet chosen** (owner decision D-28). Until it is, no licence
  is granted for OpenChums-authored code, and this repository must not be published.
