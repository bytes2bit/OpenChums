# @openchums/core

**Purpose.** Pure domain logic: state machines, trigger evaluation, leases, policy and grants, memory and skill
rules, context assembly, status, budgets, model routing and cache plans, plus the port interfaces outer layers
implement. Deterministic and I/O-free: time and identifiers arrive through `Clock` and `IdGen`.

**Public API.** `src/index.ts` re-exports:
- `task.ts` — `TASK_TRANSITIONS`, `canTransition`, `transitionTask` (returns required side effects), `assignOwner`,
  `handOffOwner` (INV-09).
- `cron.ts` — five-field cron in an IANA zone (Temporal), DST rules: gap → shifted forward once; overlap → first
  occurrence only. `parseCron`, `fireTimesBetween`, `nextFireTime`.
- `trigger.ts` — idempotency keys (schedule, deadline, manual, event with dedupe path and tumbling batch windows),
  event/file filters, `dueFires` (bounded catch-up), `nextWake`.
- `lease.ts` — immutable `LeaseTable`: all-or-nothing `acquireLeases`, `heartbeatLeases`, `releaseLeases`,
  `expireLeases`, `leaseHeldBlock` (plain-language `lease_held` reason).
- `canonical.ts` — `canonicalJson` (sorted keys, JSON-only), `sha256Hex`, `hashCanonical`.
- `action.ts` — action lifecycle (`ACTION_TRANSITIONS`, `transitionAction`), `payloadHash` over
  tool+account+destination+payload, `approveAction`, `checkApproval`, `markInDoubt`, `actionIdempotencyKey`.
- `policy.ts` — `classifyEffect` (unmanifested → irreversible; observations only raise), `checkScope`, deny rules,
  `evaluatePolicy` implementing the §10.2 order with alert timing (INV-02).
- `grant.ts` — `matchGrant` (named refusal reasons), `findMatchingGrant` (deterministic order), `localDayStart`
  for daily limits in the Chum's zone.
- `memory.ts` — `applyLabelCeiling`, `planMemoryWrite` (supersession by subject key), `phraseWithLabel` (INV-11).
- `skill.ts` — `SKILL_TRANSITIONS`, `readiness` (D-14), `transitionSkill`, `mayRun` (§9.2), `selectVersion`,
  `repinTask` (INV-10).
- `context.ts` — `assembleContext`: stable prefix (instructions, sorted tool schemas, identity, policy, skill index)
  then changing suffix (task brief with date, memories, dialogue); per-section and total budgets (D-20);
  `PrefixFingerprint` hashes; pluggable `TokenEstimator` (INV-06, INV-17).
- `status.ts` — `deriveStatus`: activities and headline priority (§12.3, INV-14).
- `budget.ts` — `normalizeProviderUsage` (non-overlapping parts), `sumUsage` (unmeasured ≠ 0), `checkTaskBudget`
  (`budget_exhausted`), `blockForInferenceFailure` (auth/model/subscription blockers, SC-31).
- `ports.ts` (types only) — interfaces outer layers implement: `Transactor`; repositories for every entity, the
  per-Chum `EventStream`, `SkillStore`, `ArtifactStore`, `AuditLog` (append-only), `SecretStore`; `AgentEngine` /
  `EngineSession` (§4.3, with `answerApproval` for E3); `ConnectorClient` (call + reconcile); `Notifier`.
  Repository ports are synchronous (SQLite via `node:sqlite`); engine/connector/notifier ports are async.
- `routing.ts` — `DEFAULT_ROUTING_CONFIG` (Luna base, Terra code, Sol analysis), `validateRoutingConfig`,
  `chooseRoute` (reasons, escalation cap, budgets, return to base, no Astra, explicit `model_unavailable`).
- `cache-plan.ts` — per-family append-only continuations, opaque scoped `cacheKeyFor`, `planTurn` with explicit
  boundaries (new continuation, prefix/model/effort change), `recordTurn`, `rotationDue` (INV-17).
- `tools.ts` — session tool surface (§4.4, §7.6 item 5): `permittedTools` (Chum-enabled ∩ skill needs ∩ not denied,
  sorted), `pinSurface` (capability version + schema hash), `visibleTools` (revocations immediate), `diffSurface`,
  `nextSurface` (additions only through a new version).

**Dependencies.** `@openchums/protocol` only. No Node I/O built-ins; `node:crypto` for hashing only (rule 2 in
`AGENTS.md`).

**Invariants/scenarios.** INV-02, INV-03, INV-06, INV-08, INV-09, INV-10, INV-11, INV-15, INV-17, INV-18.

**Validation.** `pnpm check`.
