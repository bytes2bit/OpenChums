# cli

Purpose: `openchums`, the command-line client (SPEC §15.3, [ADR-0031](../../docs/adr/0031-command-line-client.md)).
`init` pairs this CLI with local access to the home and `start` runs the runtime in the foreground; every other
command is a Client API call through `openchums-client-sdk`.

Public API:

- `run(args, Env, out) -> Result<(), CliError>`: one command line. `Env` carries `$OPENCHUMS_HOME`, `$HOME`,
  standard input, the `chat` reply wait and, for `start`, a hook on the daemon's options and the stop signal
  (tests inject an engine and a clock). `CliError { message, code }` (1 failed, 2 usage). `USAGE` lists the
  commands: `init`, `start`, `status`, `chums`, `chat`, `tasks`, `approve`, `grants`, `connectors`, `skills`,
  `usage`, `doctor`.
- The binary prints errors to standard error and exits with the code.

Dependencies: `openchums-protocol`, `openchums-client-sdk`, `openchums-daemon` (local `init` and `start` only;
`cargo xtask deps`); `tokio` (`signal`), `serde`, `serde_json`, `jiff`. Dev: `openchums-engine` (fake
engine), `openchums-core`, `openchums-store`, `openchums-testkit`, `tempfile`.

Invariants/scenarios: INV-03 (`approve` binds to the hash of the card it shows), INV-04 (no authority beyond
the Client API), INV-05 (the token file is 0600 and the runtime stores only its hash).

Validation: `cargo test -p openchums-cli` (each command against an in-process runtime).

## Enabling connector tools

New connector installs start with an empty tool allowlist. `openchums connectors configure` sets connector
configuration values. To select the tools a Chum can use, call `connector.configure` through the
[Client API](../../docs/generated/client-api.md) with `enabledTools` set to fully qualified names such as
`walkthrough.read`. Then run `openchums connectors enable ID` and check the connected tool count with
`openchums connectors`. Disable a running connector before changing its configuration.
