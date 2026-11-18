# ADR-0031: The `openchums` command-line client

- Status: Accepted (default, reversible)
- Date: 2026-11-18
- Decision IDs: §12.1, §15.3, D-07 · Step: S-076

## Context
PLAN S-076 names the commands (`init`, `start`, `status`, `chat`, `tasks`, `approve`, `grants`, `connectors`,
`skills`, `usage`, `doctor`). ADR-0027 pairs the first client "with local access to the home" and leaves the
mechanism to the CLI. Not settled: where the CLI keeps its token, how it finds a running runtime, how
`start` relates to `openchumsd`, and how `approve` honours the payload binding.

## Decision
- **Crate.** `crates/cli` (`openchums-cli`, binary `openchums`) depends on `openchums-protocol`,
  `openchums-client-sdk` and the daemon library only (`cargo xtask deps`). Every command except `init` and
  `start` is a Client API call through the SDK, so the CLI holds no authority a remote client lacks (INV-04).
  Arguments are parsed by hand; there is no CLI framework dependency. A library `run(args, env, out)` serves
  the binary and the tests. Exit codes: 0, 1 for a failed command, 2 for an unusable command line; `init` and
  `start` reuse the daemon's start-up codes.
- **Home and pairing.** `--home`, else `$OPENCHUMS_HOME`, else `~/.openchums`. `openchums init` prepares the
  home and store (`openchums_daemon::pair_local`), pairs a client named `CLI` (or `--name`) and writes its token
  to `<home>/cli-token`, created new with mode 0600; the runtime keeps only the hash. A second `init` is
  refused. The token is a client credential on the client's side, like any client's; it never enters the
  store, logs or model context (INV-05).
- **Finding the runtime.** `--url`, else `<home>/client-api.url`, which the running daemon writes. A missing or
  unreachable runtime is reported with "start it with `openchums start`".
- **`start`** runs the runtime in the foreground in this process (the daemon library, as `openchumsd` does)
  until SIGINT or SIGTERM, then shuts it down gracefully. `openchumsd` stays the service entry point.
- **`approve ID`** prints the approval card (tool, destination, account, task, taint flag, payload hash and the
  payload itself), asks "Approve exactly this?" unless `--yes`, and approves with the payload hash of the card
  it printed (INV-03). `approve` alone lists what waits; `--deny` declines.
- **`chat`** follows the Chum's stream from its current sequence number, sends each message (the words given,
  or each line of standard input) and prints the session's reply, a reply written from the store, or why none
  will come yet. `--task ID` answers a task's question.
- **Other commands**: `status` (headline and activities per Chum), `chums [create]`, `tasks [show|cancel]`,
  `grants [create|revoke]`, `connectors [install|configure|enable|disable|remove|update|classify]` (an update
  refused for want of a decision prints the `--hash` to accept), `skills [show|confirm|retire]`, `usage`
  (unmeasured counters shown as such, estimates flagged), `doctor` (fails when a check fails).

## Consequences
- `chums` joins the PLAN's commands: a Chum must exist before anything else is useful.
- A packaged install can ship `openchums` and `openchumsd` side by side; `start` needs neither on `PATH`.
