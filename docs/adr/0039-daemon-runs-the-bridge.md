# ADR-0039 — The daemon runs the bridge

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-04, E4, E5, INV-05, INV-07, SC-27

`openchums-engine::BridgeEngine` implements the engine port over the bridge process. The daemon starts `openchums-bridge --stdio` on first use. The child gets private pipes, discards its standard error, runs in the home's `engine/harness` folder and has a cleared environment. Only the variables the platform TLS stack needs to find certificates pass through (`SystemRoot`, `windir`, `SSL_CERT_FILE`, `SSL_CERT_DIR`). No API key, `PATH` or personal Codex setting reaches it. `[engine] bridge` in `config.toml` names the executable by absolute path; without it the daemon has no engine, as before. An engine passed in `DaemonOptions` takes precedence for tests and embedders.

Replies are matched to callers by request ID. A request other than a turn waits at most 60 seconds. A send goes out on the first read of its event stream and receives events until its turn end. When the child exits, closes its output or breaks the protocol, every waiting caller fails as unavailable and the next call starts a new child. Sessions on the old child are gone: closing one is a no-op, and the runtime starts them again from its own records (E5). `kill_bridge` has the same effect as a crash.

A turn may send several model requests and so report usage several times. Usage stays one record per turn (§5): the runtime sums the turn's reports, and a counter that any request left out is unavailable rather than a partial sum. This fixes usage that was lost when a second report for the same turn was refused by the store.

Offline tests run the real bridge process. Its `synthetic` cargo feature, enabled only for test builds, adds `--synthetic-responses <loopback address>`. That flag signs the bridge in with synthetic credentials against a scripted loopback Responses server. Testkit builds this variant into `harness/target/synthetic` on demand. A default build refuses the flag.

## Consequences

The engine contract checks E2, E4, E5 and E6 pass against the real process; E1 passes for gateway tools; E3 awaits engine-side approvals at S-083. The bridge's standard error is not logged; its diagnostics are content-free and the engine reports failures by class. Sign-in, which makes the production bridge usable, arrives at S-084.
