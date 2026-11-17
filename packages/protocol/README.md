# @openchums/protocol

**Purpose.** The shared, versioned schema set: primitives, every persisted entity (SPEC §5), Client API messages
and harness bridge messages. Schemas are the single definition; TypeScript types are inferred from them and the
Rust bridge contract is generated from them (S-081). No business logic.

**Public API.** `src/index.ts` re-exports:
- `ids.ts` — branded ID schemas/types per kind (`ChumId`, `TaskId`, …), `makeId`, `Sha256`.
- `time.ts` — `EpochMs` (integer ms, UTC), `DurationMs`, `TimeZone` (IANA), `Locale` (BCP 47).
- `errors.ts` — `ErrorCode`, `BlockedReason` (§6.1), `ErrorEnvelope`, `blockedError`.
- `result.ts` — `Result`, `ok`, `err`, `unwrap`.
- `ports.ts` — `Clock`, `IdGen` (PLAN §1.6).
- `entities.ts` — one schema per SPEC §5 entity (`ENTITY_SCHEMAS`), plus shared value types (`ToolName`,
  `EffectClass`, `SkillPin`, `LeaseName`, `ModelRole`, `ModelFamily`, `Effort`, `Metric`, …). Fixtures in
  `test/fixtures/entities.ts` hold one valid and one invalid example per entity. `SUPPORTING_SCHEMAS` holds persisted
  records that are not §5 rows (`Lease`, `ContinuationState`).
- `engine.ts` — engine boundary messages (`EngineCapabilities`, `SessionSpec`, `TurnInput`, `EngineEvent`,
  `RawUsage`, inference failures, `ApprovalDecision`); the Rust bridge contract is generated from them (S-081).

**Schema library.** zod 4 (also used by the official MCP TypeScript SDK; has built-in JSON Schema export for docs and Rust bindings).

**Dependencies.** Its schema library only. Never another workspace package.

**Invariants/scenarios.** Schema-first rule (PLAN §1.6). INV-05: no schema has a field for credential values.

**Validation.** `pnpm check` (typecheck, lint, tests in `test/`).
