# @openchums/protocol

**Purpose.** The shared, versioned schema set: primitives, every persisted entity (SPEC §5), Client API messages
and harness bridge messages. Schemas are the single definition; TypeScript types are inferred from them and the
Rust bridge contract is generated from them (S-081). No business logic.

**Public API.** `src/index.ts`: `PROTOCOL_VERSION`; primitives and schemas are added from S-010.

**Dependencies.** Its schema library only. Never another workspace package.

**Invariants/scenarios.** Schema-first rule (PLAN §1.6). INV-05: no schema has a field for credential values.

**Validation.** `pnpm check` (typecheck, lint, tests in `test/`).
