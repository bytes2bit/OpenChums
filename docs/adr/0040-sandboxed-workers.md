# ADR-0040 — Sandboxed workers and their approvals

- Status: Accepted
- Date: 2026-11-18
- Decision IDs: D-27, D-38, E1, E2, E3, INV-01, INV-05, SC-06

The bridge offers one built-in tool besides the gateway's: `builtin.exec` (function `builtin__exec`), which runs a program in the session's task workspace. It is offered only when the host enforces the worker sandbox. At start the bridge looks for bubblewrap at fixed system paths and runs a probe that needs every namespace. If either fails, or the platform is not Linux, the bridge reports `workersEnforced: false` and offers no built-in (the E2 fallback). The Windows PSEC path stays unextracted until it can be verified on a Windows host.

A Linux worker uses the restricted-read layout of the pinned `linux-sandbox`: an empty root, read-only system folders (`/usr`, `/etc`, `/bin`, `/sbin`, `/lib`, `/lib64` and the NixOS store paths), a minimal `/dev`, a fresh `/proc`, and the task workspace as the only writable folder. It has new user, PID, IPC and network namespaces, drops every capability and dies with the bridge. Its environment holds only `PATH`, `HOME` (the workspace) and the `PWD` bubblewrap sets. It cannot reach any network, including the host's loopback where the gateway listens, read the runtime home or see other processes. It times out after 60 seconds, and at most 64 KiB of each output stream returns to the model. Upstream's seccomp filter, proxy routing and managed network are not extracted: the worker has no network at all.

Every run is an engine approval request of kind `exec` (E3). The bridge waits until the runtime answers that approval for that turn; an answer naming another turn or approval is refused. Only approve runs the worker. Deny, an interrupt or a closed session runs nothing. A gateway tool that would shadow the built-in refuses the session.

The runtime answers with policy. Until a step defines when a workspace run is warranted, the runtime denies every worker run (the turn runner's default). Gateway tools keep their own approvals, alerts and grants, which a worker cannot bypass: it cannot reach the gateway and holds no token. The bridge itself, which holds the model transport and its credentials, is never sandboxed and keeps working while workers are confined.

## Consequences

Linux tests need bubblewrap and unprivileged user namespaces, and fail without them rather than pass vacuously; CI installs and enables both. Windows hosts run with built-ins disabled until native enforcement is verified (Blocked). S-100 (skill runner) decides when the runtime approves a workspace run, for example for verified skill scripts in untainted sessions.

## Revision (S-085d, 2026-11-18)

The live run showed an approved worker report `WRITE_OK` for `/tmp`, with nothing on the host. The empty root and `/dev` were private writable tmpfs mounts, so a write outside the workspace succeeded inside the sandbox and vanished with it. Both are now remounted read-only after the layout is built, so such writes fail and the workspace is the only writable path. Device nodes such as `/dev/null` still work. There is no writable `/tmp`, so a tool that needs scratch space must use the workspace. `sc_06_a_worker_writes_only_inside_its_workspace` now requires each outside write to fail inside the sandbox, not only to be absent on the host.
