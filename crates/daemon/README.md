# daemon

Purpose: the composition root (SPEC §4.1, §4.2) as a library, plus the thin `openchumsd` binary. Only this
crate wires subsystem crates together.

Public API: `Daemon::start(DaemonOptions)` prepares the home (`init_home`), takes `openchumsd.lock` (one
daemon per home, §13), reads `config.toml` strictly (`Config`), opens, migrates and recovers the store,
opens the secret store (`[secrets] store = auto | keychain | file`; `auto` uses the keychain only if a probe
round-trips; the file's key is `OPENCHUMS_SECRETS_PASSPHRASE` when set, otherwise a generated owner-only
`secrets/key`, ADR-0046), composes `ConnectorHost` (re-validates `installed` records, installs shipped
packages as `builtin`), `EventRouter` + `EventIntake`, `ConnectorRuntime` (own directory first in `PATH`),
`ActionPipeline` (`chum.*` to runtime tools, other namespaces to live connectors) and the `Gateway`, then
boots enabled connectors. It composes the `SessionManager` when `DaemonOptions.engine` is set (sessions get
`chums/<chum>/workspace/<session>` and their own gateway endpoint), starts the `Coordinator` on the tokio
runtime (logs `task.recovered`, `task.started`, `task.waiting`, `task.turn_finished`, `task.run_failed`)
after reconciling every `in_doubt` action (ADR-0033, logs `actions.reconciled`), and the `Scheduler`, which kicks the coordinator (logs `scheduler.tasks_created`,
`scheduler.trigger_failed`), and logs `daemon.ready`. `Daemon::shutdown` stops the scheduler, the
coordinator, engine sessions, gateway, connectors and event endpoint and releases the lock. `Logger` writes
one redacted JSON object per line. `RandomIds` makes time-ordered random IDs. `StartError::exit_code`: 2
config/usage/secrets, 3 locked, 1 other.

Binary: `openchumsd [--home DIR] [--builtin-connectors DIR]`; SIGTERM/SIGINT shut down gracefully (exit 0).

Client API (S-070, S-071, ADR-0027): the daemon wraps the repositories clients follow (`publishing`, in
`src/publish.rs`) so every write publishes its record on the Chum's stream inside the writer's transaction, composes
`ClientApi` last with `work_methods` over `RuntimeHandle` (pause, `doctor` health checks, Chum directories,
coordinator wake-ups) and `PipelineDecisions` (the pipeline's `deny`), writes `<home>/client-api.url` and stops it
first. S-072 to S-074 add `conversation_methods` over the `Conversations` service (ADR-0028), `control_methods`
(`action.*`, `grant.*`, `alert.*`; `PipelineDecisions` also approves, ADR-0029), `library_methods` (`skill.*`
with `TaskSkillEvidence`, `memory.*` with corrections through `Conversations`) and `connector_methods` over
`DaemonConnectors`, which acts as the calling client through `ConnectorRuntime` (ADR-0030). `pair_local(home,
name)` pairs a client with local access to the home for `openchums init` (ADR-0031, `CLI_TOKEN_FILE`).
`DaemonOptions.in_process_connectors` serves scripted connectors through the same gateway and pipeline
(ADR-0032). Contract tests in `tests/client_api.rs` check every request, result, error and event against the
published schema (`tests/common/rpc.rs`); `tests/sdk.rs` drives the daemon through the typed SDK.

Optional notification delivery reads newly committed alerts from the change feed. Set
`[connectors] notification` to an enabled notification connector such as [ntfy](../../connectors/ntfy/README.md).
The alert stays available through the Client API if delivery fails (ADR-0066).

Dependencies: `protocol`, `core`, `util`, `store`, `gateway`, `connector-host`, `services`, `client-api`; `toml` 0.9.12 for
`config.toml`; `jiff` for log timestamps; `rand` for IDs; `tokio` with `signal`. Dev-only: `testkit`,
`engine` (the fake engine), `reqwest` (the emit endpoint in SC-03), `tempfile`, `client-sdk` (the scenario
harness), `tokio-tungstenite` and `futures-util` (the contract-test client).

Invariants: INV-05 (logs redacted, passphrase registered), INV-07 (recovery on open), INV-15 (scheduling is
plain code), §13 (one host per home).

Validation: `cargo test -p openchums-daemon` (config, logging, IDs; `tests/openchumsd.rs` runs the binary
against temporary homes; `tests/daemon.rs` runs `Daemon` in process on a fake clock; `tests/recovery.rs`
kills a daemon process mid-turn with SIGKILL and restarts it, re-running its own test binary as the daemon
with the fake engine; `tests/scenarios.rs` holds the M1 acceptance scenarios `sc_01_…` to `sc_03_…`;
`tests/in_process.rs` serves an in-process connector; `tests/common` holds the kill-and-restart process
helper, the in-process `local_daemon` and the schema-checking RPC client).

`tests/scenarios_m7.rs` exercises connector loss and desktop lease contention in the composed runtime.
SC-32 is in `crates/testkit/tests/connector_mcp.rs` and builds its official-SDK server independently.

Scenarios: SC-01 (scheduled work runs with no client), SC-02 (killed mid-task, restarted, nothing lost),
SC-03 (a duplicate event yields one task).
`tests/scenarios_m2.rs` (S-077): SC-04 (an external write without a grant waits and alerts), SC-05 (a changed
payload needs a new approval), SC-07 (injected tool output changes no grant and falls to ask, tainted),
SC-08 (no tool returns a credential; none reaches a log, row, event or client), SC-09 (a matching grant on
verified work executes and alerts at execution), SC-06 (offline: a session reaches effects only through the
gateway), SC-10 (an uncertain send is reconciled before any retry and never repeated, across a restart with
`Local::restart`) and SC-11 (phone to laptop: same conversation, tasks and approvals; the phone resumes its
stream exactly), each through the SDK with the fake engine calling the real gateway and a scripted in-process
mail connector.
