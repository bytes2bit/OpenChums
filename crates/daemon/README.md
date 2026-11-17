# daemon

Purpose: the composition root (SPEC §4.1, §4.2) as a library, plus the thin `openchumsd` binary. Only this
crate wires subsystem crates together.

Public API: `Daemon::start(DaemonOptions)` prepares the home (`init_home`), takes `openchumsd.lock` (one
daemon per home, §13), reads `config.toml` strictly (`Config`), opens, migrates and recovers the store,
opens the secret store (`[secrets] store = auto | keychain | file`; the file passphrase comes from
`OPENCHUMS_SECRETS_PASSPHRASE`), composes `ConnectorHost` (re-validates `installed` records, installs shipped
packages as `builtin`), `EventRouter` + `EventIntake`, `ConnectorRuntime` (own directory first in `PATH`),
`ActionPipeline` (`chum.*` to runtime tools, other namespaces to live connectors) and the `Gateway`, then
boots enabled connectors. It composes the `SessionManager` when `DaemonOptions.engine` is set (sessions get
`chums/<chum>/workspace/<session>` and their own gateway endpoint), starts the `Coordinator` on the tokio
runtime (logs `task.recovered`, `task.started`, `task.waiting`, `task.turn_finished`, `task.run_failed`)
and the `Scheduler`, which kicks the coordinator (logs `scheduler.tasks_created`,
`scheduler.trigger_failed`), and logs `daemon.ready`. `Daemon::shutdown` stops the scheduler, the
coordinator, engine sessions, gateway, connectors and event endpoint and releases the lock. `Logger` writes
one redacted JSON object per line. `RandomIds` makes time-ordered random IDs. `StartError::exit_code`: 2
config/usage/secrets, 3 locked, 1 other.

Binary: `openchumsd [--home DIR] [--builtin-connectors DIR]`; SIGTERM/SIGINT shut down gracefully (exit 0).

Client API (S-070, S-071, ADR-0027): the daemon wraps the repositories clients follow (`publishing`, in
`src/publish.rs`) so every write publishes its record on the Chum's stream inside the writer's transaction, composes
`ClientApi` last with `work_methods` over `RuntimeHandle` (pause, `doctor` health checks, Chum directories,
coordinator wake-ups) and `PipelineDecisions` (the pipeline's `deny`), writes `<home>/client-api.url` and stops it
first. Contract tests in `tests/client_api.rs` check every request, result, error and event against the
published schema (`tests/common/rpc.rs`).

Dependencies: `protocol`, `core`, `util`, `store`, `gateway`, `connector-host`, `services`, `client-api`; `toml` 0.9.12 for
`config.toml`; `jiff` for log timestamps; `rand` for IDs; `tokio` with `signal`. Dev-only: `testkit`,
`engine` (the fake engine), `reqwest` (the emit endpoint in SC-03), `tempfile`.

Invariants: INV-05 (logs redacted, passphrase registered), INV-07 (recovery on open), INV-15 (scheduling is
plain code), §13 (one host per home).

Validation: `cargo test -p openchums-daemon` (config, logging, IDs; `tests/openchumsd.rs` runs the binary
against temporary homes; `tests/daemon.rs` runs `Daemon` in process on a fake clock; `tests/recovery.rs`
kills a daemon process mid-turn with SIGKILL and restarts it, re-running its own test binary as the daemon
with the fake engine; `tests/scenarios.rs` holds the M1 acceptance scenarios `sc_01_…` to `sc_03_…`;
`tests/common` is the shared kill-and-restart process helper).

Scenarios: SC-01 (scheduled work runs with no client), SC-02 (killed mid-task, restarted, nothing lost),
SC-03 (a duplicate event yields one task).
