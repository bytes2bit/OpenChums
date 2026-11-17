/**
 * In-process scenario harness (§16): a fresh home, migrated store, repositories, a scripted fake engine, a fake
 * clock and deterministic ids. No network, no credentials. Later steps extend `Scenario` with the running daemon.
 */
import { join } from "node:path";
import { Chum, type ChumId } from "@openchums/protocol";
import {
  actionRepository,
  alertRepository,
  artifactStore,
  auditLog,
  chumRepository,
  connectorRepository,
  type Database,
  eventRepository,
  eventStream,
  FakeEngine,
  type FakeEngineOptions,
  grantRepository,
  type HomeLayout,
  initChumDirs,
  initHome,
  leaseRepository,
  MIGRATIONS,
  memoryRepository,
  messageRepository,
  migrate,
  openDatabase,
  responsibilityRepository,
  routingRepository,
  sessionRepository,
  skillStore,
  taskRepository,
  triggerRepository,
  usageRepository,
} from "@openchums/runtime";
import { FakeClock } from "./clock.ts";
import { tempDir } from "./home.ts";
import { SequentialIds } from "./ids.ts";

export interface ScenarioOptions {
  readonly script?: FakeEngineOptions["script"];
  readonly engine?: Omit<FakeEngineOptions, "script">;
  readonly start?: string | number;
}

export function repositories(db: Database, home: HomeLayout, ids: SequentialIds) {
  return {
    chums: chumRepository(db),
    responsibilities: responsibilityRepository(db),
    triggers: triggerRepository(db),
    events: eventRepository(db),
    tasks: taskRepository(db),
    leases: leaseRepository(db, ids),
    sessions: sessionRepository(db),
    messages: messageRepository(db),
    stream: eventStream(db),
    memories: memoryRepository(db),
    skills: skillStore(db, home),
    artifacts: artifactStore(db, home),
    actions: actionRepository(db),
    grants: grantRepository(db),
    alerts: alertRepository(db),
    connectors: connectorRepository(db),
    audit: auditLog(db),
    routing: routingRepository(db),
    usage: usageRepository(db),
  };
}

export type Repositories = ReturnType<typeof repositories>;

export interface Scenario {
  readonly root: string;
  readonly home: HomeLayout;
  readonly db: Database;
  readonly clock: FakeClock;
  readonly ids: SequentialIds;
  readonly engine: FakeEngine;
  readonly repos: Repositories;
  addChum(over?: Partial<Chum>): Chum;
  close(): void;
}

export function startScenario(opts: ScenarioOptions = {}): Scenario {
  const dir = tempDir();
  const home = initHome(join(dir.path, "home"));
  const clock = new FakeClock(opts.start);
  const ids = new SequentialIds();
  const db = openDatabase(home.database);
  migrate(db, MIGRATIONS, clock);
  const repos = repositories(db, home, ids);
  const engine = new FakeEngine({ script: opts.script ?? (() => [{ say: "ok" }]), ...opts.engine });
  return {
    root: dir.path,
    home,
    db,
    clock,
    ids,
    engine,
    repos,
    addChum(over = {}) {
      const chum = Chum.parse({
        id: ids.next("chum"),
        name: "Ledger",
        timezone: "Europe/Paris",
        locale: "fr-FR",
        paused: false,
        createdAt: clock.now(),
        ...over,
      });
      repos.chums.insert(chum);
      initChumDirs(home, chum.id as ChumId);
      return chum;
    },
    close() {
      db.close();
      dir.cleanup();
    },
  };
}
