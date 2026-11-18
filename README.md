# OpenChums

OpenChums is a self-hosted runtime for persistent personal AI assistants called **Chums**.
The contract is [SPEC.md](SPEC.md); the build order is [PLAN.md](PLAN.md); agents start at [AGENTS.md](AGENTS.md).

M2 is complete. The daemon, gateway, Client API and CLI pass the M2 scenarios with the fake engine. On the local `m3` branch the headless bridge negotiates capabilities while signed out, and the harness can parse Responses events and query a subscription model catalog. Production inference and live verification are pending. Windows is the primary target and Linux is fully supported by the project. See [current progress](docs/progress.md) for build evidence and remaining platform work.

## Extraction scope

OpenChums is a **harness-only source fork** of [OpenAI Codex](https://github.com/openai/codex) (SPEC §4.3, D-04).
The extraction targets the Codex agent loop, request/stream handling, ChatGPT subscription authentication and refresh,
model capability discovery, context/compaction primitives, tool dispatch, sandbox and approval hooks, and the
dependencies those paths need. It does **not** include the upstream CLI/TUI, GUI, App Server or unrelated
product features, and it never requires an installed `codex` executable. The OpenChums daemon, store,
gateway, connectors and clients are OpenChums code.

S-081 is importing Codex modules from `d32c2ba6`. The [source inventory](docs/upstream/README.md) tracks each import and local adaptation. The upstream licence and notice are in `harness/`.

## Licensing

- Code imported from OpenAI Codex stays under its upstream licence (Apache-2.0) with its notices preserved.
- The licence for OpenChums-authored code is **not yet chosen** (owner decision D-28). Until it is, no licence
  is granted for OpenChums-authored code, and this repository must not be published.
