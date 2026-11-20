# Architecture decision records

Template: [0000-template.md](0000-template.md). Number sequentially; never renumber. Owner decisions are
"Settled (owner)" and change only with the owner; defaults are "Accepted (default)" and change by a new ADR
(plus a spec edit in the same commit when the spec was wrong).

| ADR | Decision IDs | Status |
| --- | --- | --- |
| [0001](0001-harness-only-codex-fork.md) Harness-only Codex fork | D-04 | Settled (owner) |
| [0002](0002-standard-mcp.md) Standard MCP, metadata beside it | D-05, D-06 | Settled / default |
| [0003](0003-client-api-json-rpc-websocket.md) Client API transport | D-07 | Default |
| [0004](0004-sqlite-and-filesystem-store.md) SQLite + filesystem store | D-09 | Default |
| [0005](0005-typescript-daemon-rust-harness.md) TS daemon, Rust harness | D-10 | Superseded by 0012 |
| [0006](0006-chatgpt-subscription-openai.md) ChatGPT-subscription OpenAI | D-33 | Settled (owner) |
| [0007](0007-model-routing-luna-terra-sol.md) Luna/Terra/Sol routing, no Astra | D-34 | Settled (owner) |
| [0008](0008-openai-tuned-caching.md) OpenAI-tuned caching | D-35 | Settled (owner) |
| [0009](0009-agent-chosen-repository-structure.md) Agent-chosen structure | D-36 | Settled / default |
| [0010](0010-sqlite-driver-node-sqlite.md) SQLite driver: `node:sqlite` | D-09 | Superseded by 0013 |
| [0011](0011-gateway-action-pipeline.md) Gateway action pipeline | D-11, D-12 | Default |
| [0012](0012-rust-daemon.md) Rust daemon | D-10 | Settled (owner) |
| [0013](0013-sqlite-driver-rusqlite.md) SQLite driver: `rusqlite` (bundled) | D-09 | Default |
| [0014](0014-reject-malformed-unicode-json.md) Reject malformed Unicode at JSON boundaries | D-37 | Settled (owner) |
| [0015](0015-standard-url-validation.md) Standard URL parser at the engine boundary | D-36 / S-023 | Default |
| [0016](0016-session-taint-tracking.md) Session taint tracking | §10.5 / S-053 | Default |
| [0017](0017-connector-manifest-and-lifecycle.md) Connector manifest and lifecycle | §11.3, §11.6 / S-054 | Default |
| [0018](0018-standard-mcp-client-and-supervision.md) Standard MCP client and supervision | D-05, D-06, §11.4 / S-055 | Default |
| [0019](0019-connector-event-ingestion.md) Connector event ingestion | §6.2, §11.2 / S-056 | Default |
| [0020](0020-connector-trust-and-updates.md) Connector trust tiers and update decisions | D-17, §11.5 / S-057 | Default |
| [0021](0021-files-connector-and-staging.md) Files connector and staging | D-12, §7.4, §10.1 / S-059 | Default |
| [0022](0022-scheduler-cursor-and-catch-up.md) Scheduler cursor, catch-up and wake-ups | §6.2, INV-08 / S-061 | Default |
| [0023](0023-session-lifecycle-and-rotation.md) Session lifecycle, rotation and the handoff note | §7.1, §7.2, INV-07 / S-062 | Default |
| [0024](0024-coordinator-execution-loop.md) Coordinator execution loop, leases and turn outcomes | §6.3, §15.2, INV-09 / S-063 | Default |
| [0025](0025-restart-recovery-of-running-work.md) Restart recovery of running work | §15.1, INV-07 / S-064 | Default |
| [0026](0026-gpt-6-2-sol-and-no-speed-modes.md) GPT-6.2 Sol as the analysis specialist; no speed modes | D-34, D-38 / S-024 | Settled (owner) |
| [0027](0027-client-api-pairing-and-event-stream.md) Client API endpoint, client pairing and the resumable event stream | D-07, §12 / S-070 | Default |
| [0028](0028-conversation-routing.md) Conversation routing, parked lessons and answers to waiting tasks | §7.3, INV-15 / S-072 | Default |
| [0029](0029-approvals-grants-and-alerts-api.md) Approvals, grants and alerts in the Client API | §10.3, §10.4, §12.2, INV-04 / S-073 | Default |
| [0030](0030-skills-memory-and-connectors-api.md) Skills, memory and connectors in the Client API | §9.2, §11.5, §12.2 / S-074 | Default |
| [0031](0031-command-line-client.md) The `openchums` command-line client | §12.1, §15.3 / S-076 | Default |
| [0032](0032-in-process-connectors.md) In-process connectors for scenarios and embedders | INV-01, §16 / S-077a | Default |
| [0033](0033-reconciling-in-doubt-actions.md) Reconciling in-doubt actions before any retry | §10.6, INV-08 / S-078 | Default |
| [0034](0034-reference-platforms-and-harness-extraction.md) Reference platforms and module-level extraction | D-04, D-27 / S-080 | Owner platforms, default extraction |
| [0035](0035-headless-bridge-framing.md) Bounded length-prefixed bridge frames and turn correlation | D-04, D-10 / S-081a | Default |
| [0036](0036-subscription-model-catalog.md) Subscription model discovery | D-33, INV-05, E6 / S-081g | Default |
| [0037](0037-medium-and-high-reasoning-effort.md) Medium by default and high for escalation | D-34, SC-28, SC-31 / S-081i | Settled (owner) |
| [0038](0038-headless-turn-loop.md) The bridge's headless turn loop | D-04, E1, E4, E5 / S-081 | Default |
| [0039](0039-daemon-runs-the-bridge.md) The daemon runs the bridge | D-04, E4, E5, INV-05 / S-082 | Default |
| [0040](0040-sandboxed-workers.md) Sandboxed workers and their approvals | E2, E3, INV-01, SC-06 / S-083 | Default |
| [0041](0041-chatgpt-sign-in-and-credentials.md) ChatGPT sign-in and where its credentials live | D-33, E6, INV-05 / S-084c | Default |
| [0042](0042-resuming-at-the-subscription-reset.md) Resuming at the subscription reset | §15.2, SC-31 / S-084e | Default |
| [0043](0043-routing-sessions-at-start.md) Routing each session at start | D-34, INV-18, SC-28 / S-084f | Default |
| [0044](0044-model-discovery-outcome.md) Reporting how model discovery ended | D-33, E6, SC-31 / S-085b | Default |
| [0045](0045-catalog-client-version-and-luna-id.md) Catalog client version and the Luna model ID | D-33, D-34, SC-28 / S-085c | Default |
| [0046](0046-secret-store-without-a-passphrase.md) A secret store that needs no passphrase | D-09, INV-05, §4.5 / S-085f | Default |
| [0047](0047-session-start-up-context.md) What a session starts from | D-20, D-35, INV-06, INV-07, INV-17 / S-090 | Default |
| [0048](0048-memory-retrieval-at-session-start.md) Memory retrieval at session start | §8.2, INV-06, INV-11, INV-16 / S-091 | Default |
| [0049](0049-usage-metering.md) Metering usage without double counting | §15.2, E4, D-35 / S-092 | Default |
| [0050](0050-maintenance-and-retention.md) Maintenance work and transcript retention | D-18, §8.2, §15.4, INV-15 / S-093 | Default |
| [0051](0051-cache-keys-and-continuations.md) Cache keys, continuation records and boundaries | D-35, §7.6, INV-17, SC-29, SC-30 / S-096 | Default |
| [0052](0052-worker-run-policy-table.md) Worker-run policy table | E3, §10.1, §15.2, INV-02, INV-03, INV-04 / S-100a | Shape (owner); rows default |
| [0053](0053-skill-runner.md) The skill runner | §9.1, §14.1, INV-10, INV-12 / S-100 | Default |
| [0054](0054-fixture-runs.md) Fixture runs as readiness evidence | §9.1, §9.2, D-14, INV-12 / S-101a | Default |
| [0055](0055-attended-skill-tasks.md) Attended skill tasks from a conversation | §14.1, §9.2, §10.5, INV-04, INV-12 / S-102 | Default |
| [0056](0056-first-contact-briefing.md) Morning briefing on first contact | §14.2, INV-11, INV-15 / S-103 | Default |
| [0057](0057-synthetic-m5-acceptance.md) M5 acceptance with synthetic fixtures and both live report cases | D-21, D-22, §9.4, §14, §16, §17 / S-105, S-105a | Default |
| [0058](0058-action-results-after-approval.md) Action results reach the task that resumes | §10.4–§10.6, §14.1, INV-03, INV-05, INV-08 / S-102c | Default |
| [0059](0059-task-sessions-load-their-pinned-skill.md) Task sessions load their pinned skill | §7.4, §9.1, §14.1, INV-10, INV-12, INV-17 / S-102f | Default |
| [0060](0060-artifact-references-in-action-arguments.md) Artifact references in action arguments | §10.4, §10.5, §14.1, INV-03, INV-12 / S-102j | Default |
| [0061](0061-learning-session-entry.md) Learning session entry and consent | D-15, §7.3, §9.3, INV-07, INV-15, INV-18 / S-110 | Default |
| [0062](0062-lesson-owned-drafts.md) Lesson-owned drafts | §7.1, §9.4, INV-10 / S-111 | Default |
| [0063](0063-targeted-corrections.md) Targeted corrections | D-16, §9.5, INV-10, INV-11 / S-112 | Default |
| [0064](0064-skill-publication-and-fixture-evidence.md) Skill publication and real-run evidence | D-14, §9.2, §9.4 / S-113 | Default |
| [0065](0065-triggered-skill-admission.md) Triggered skill admission and task continuation | §6.2, §9.2, INV-09, INV-10 / S-114 | Default |
| [0066](0066-ntfy-notifications.md) ntfy notifications | §11.2, §12.3, INV-01, INV-04, INV-05 / S-123 | Default |
| [0067](0067-google-calendar.md) Google Calendar read connector | §11.2, §11.4, §14.2, INV-05, INV-11 / S-124 | Default |
| [0068](0068-gmail-reconciliation.md) Gmail fallback and send reconciliation | §10.6, §11.4, INV-03, INV-05, INV-08, D-26 / S-125 | Fallback |
