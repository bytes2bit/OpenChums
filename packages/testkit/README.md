# @openchums/testkit

**Purpose.** Test support shared by scenario and integration tests: `FakeClock` (a manual clock that is also the
runtime `Timers` source), `SequentialIds`, `tempDir`, and `startScenario` — an in-process runtime (fresh home,
migrated store, repositories, scripted `FakeEngine`) that grows with the daemon. No network, no credentials.

**Public API.** `src/index.ts`: `FakeClock`, `settle`, `SequentialIds`, `tempDir`, `startScenario`, `repositories`.

**Dependencies.** `protocol`, `core`, `runtime`. Only tests import this package (rule 5 in `AGENTS.md`).
Scenario tests (SC-nn) live in `packages/testkit/test/`, so `runtime` never depends on `testkit` and the workspace
has no dependency cycle; runtime unit tests keep their small helpers in `packages/runtime/test/helpers.ts`.

**Validation.** `pnpm check`.
