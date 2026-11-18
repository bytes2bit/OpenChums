# engine

Purpose: the runtime's validated engine boundary (SPEC §4.3), an offline scripted engine, shared E1–E6
conformance checks, and the standard MCP gateway client (INV-01, INV-07, INV-18).

Public API: `run_turn` and `run_turn_with_handlers` (defined in `openchums-core` since S-062a and re-exported
here) validate raw event JSON and collect text, tool activity, approval answers, usage, status and optional
failures/continuations. Complete messages take precedence over deltas; an absent `turn_end` is a contract
violation. Approval requests default to deny and an injected handler may answer according to runtime policy. Optional event observers receive validated events only.

`FakeEngine` implements `AgentEngine`. `FakeEngineOptions` accepts a `FakeScript`, optional `ToolInvoker`,
capabilities and reported-counter settings. `FakeStep` provides `Say`, `Call`, `Approve` with gated steps,
`Fail`, `Usage` and `Wait`. A session buffers answers by request ID before it waits, records turn model/effort,
reports auth/model/effort failures explicitly, supports interruption and records closed sessions. Usage counters
are omitted unless configured or supplied through an explicit usage override. `constant_script` reuses steps.

`run_engine_contract(ContractHarness)` returns seven checks across E1–E6 as plain library results, shared by the
fake engine and the bridge engine. It checks capabilities, usage attribution, gateway-only tools, explicit
sandbox reporting, runtime approval denial, interrupt/rebuild and refusal of unsupported effort. It does not
claim to verify live OS isolation, entitlement or cache behavior.

`BridgeEngine::new(BridgeConfig { program, extra_args, state_dir })` implements `AgentEngine` over the `openchums-bridge` child process (ADR-0039): private pipes, cleared environment, working directory in the harness state folder, replies matched by request ID, a new child after the old one dies. `kill_bridge` stops the child as a crash would. Its tests run the real bridge in `crates/testkit/tests/bridge_engine.rs` and `crates/daemon/tests/bridge.rs`.

`connect_gateway` exposes a caller-owned official MCP client. `mcp_tool_invoker` opens one official `rmcp` streamable-HTTP client per call with the session's bearer token,
returns structured content before ordinary MCP content, and closes the client. Transport failures produce an
ordinary failed invocation with content-free diagnostics. No gateway/store dependency exists in this crate.

Dependencies: protocol and core for shared types/ports; serde_json for raw boundary
validation; tokio for scripted waits and notification; rmcp 3.5.1 for the standard MCP client; reqwest 0.13.2
for its HTTP transport. The client uses the SDK's bearer `auth_header`, not a private protocol.

Validation: `cargo test -p openchums-engine --offline` (13 tests). Four independently defective adapters prove
that E4 rejects malformed events, E3 catches self-approval, E6 catches effort substitution and E1 catches
foreign tools. Tests cover the contract and fake engine and add buffered-answer, missing-end,
reported-counter, override and tool-argument regressions. End-to-end MCP tests live in testkit.

Interrupted or closed fake sessions unblock an outstanding engine approval wait without running gated steps.
A regression test verifies an interrupted turn end for both operations.
