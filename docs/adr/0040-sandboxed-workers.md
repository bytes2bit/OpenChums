# ADR-0040 — Sandboxed workers and their approvals

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-27, D-38, E1, E2, E3, INV-01, INV-05, SC-06

The bridge offers the built-in `builtin.exec` (function `builtin__exec`) to run a program in the session's task workspace. On Linux it looks for bubblewrap at fixed system paths and probes the required namespaces. On Windows it probes the native PSEC worker described below. When the host cannot enforce the sandbox, the bridge reports `workersEnforced: false` and omits the built-in (E2).

A Linux worker uses the restricted-read layout of the pinned `linux-sandbox`: an empty root, read-only system folders (`/usr`, `/etc`, `/bin`, `/sbin`, `/lib`, `/lib64` and the NixOS store paths), a minimal `/dev`, a fresh `/proc`, and the task workspace as the only writable folder. It has new user, PID, IPC and network namespaces, drops every capability and dies with the bridge. Its environment holds only `PATH`, `HOME` (the workspace) and the `PWD` bubblewrap sets. It cannot reach any network, including the host's loopback where the gateway listens, read the runtime home or see other processes. It times out after 60 seconds, and at most 64 KiB of each output stream returns to the model. Upstream's seccomp filter, proxy routing and managed network are not extracted: the worker has no network at all.

Every run is an engine approval request of kind `exec` (E3). The bridge waits until the runtime answers that approval for that turn; an answer naming another turn or approval is refused. Only approve runs the worker. Deny, an interrupt or a closed session runs nothing. A gateway tool that would shadow the built-in refuses the session.

The runtime answers with policy. Until a step defines when a workspace run is warranted, the runtime denies every worker run (the turn runner's default). Gateway tools keep their own approvals, alerts and grants, which a worker cannot bypass: it cannot reach the gateway and holds no token. The bridge itself, which holds the model transport and its credentials, is never sandboxed and keeps working while workers are confined.

## Consequences

Linux worker tests require bubblewrap and unprivileged user namespaces. CI installs and enables both. Windows worker acceptance requires a host with the native PSEC capabilities below. S-100 (skill runner) decides when the runtime approves a workspace run, for example for verified skill scripts in untainted sessions.

## Windows worker (S-085i)

The Windows bridge uses the native PSEC runner from Microsoft's MXC SDK at the exact revision pinned by Codex, `b21120168d70befe12356411423266bfef168446`. At startup the bridge checks native deny-path support and runs a disposable synthetic worker. Windows must deny the worker a connection to a listening loopback socket, access to a sibling credential canary and a sibling write. The trusted bridge must observe the file written inside the workspace. A failed check leaves built-in workers disabled.

The worker receives an explicit environment with the Windows system directory and workspace scratch paths. The policy permits read access to Windows, grants writes only to the session workspace and denies ingress and egress including host loopback. The launcher refuses filesystem aliases, prohibits DACL fallback, retains the native process job across execution and bounds captured output. The existing approval and trusted model transport remain in the bridge. [Host evidence](../evidence/s-085-windows-host.json)

## Revision (S-085d, 2026-11-18)

The live run showed an approved worker report `WRITE_OK` for `/tmp`, with nothing on the host. The empty root and `/dev` were private writable tmpfs mounts, so a write outside the workspace succeeded inside the sandbox and vanished with it. Both are now remounted read-only after the layout is built, so such writes fail and the workspace is the only writable path. Device nodes such as `/dev/null` still work. There is no writable `/tmp`, so a tool that needs scratch space must use the workspace. `sc_06_a_worker_writes_only_inside_its_workspace` now requires each outside write to fail inside the sandbox, not only to be absent on the host.

## Revision (S-100a, 2026-11-19)

The runtime no longer declines every run unconditionally. A policy table in `core` decides each request, and every decision is audited with the matching row and the run hash ([ADR-0052](0052-worker-run-policy-table.md)). Today the table allows only intact steps of a task's pinned skill that may run in the session's mode. It still declines every command the model composes.
