import { epochMs, type Task } from "@openchums/protocol";

export const T0 = epochMs(1_763_337_600_000);

export function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: "task_000001",
    chumId: "chum_000001",
    idempotencyKey: "k1",
    title: "Daily report",
    state: "queued",
    leases: [],
    budget: {},
    routePolicy: { allowedRoles: ["base"], maxEscalations: 0 },
    createdAt: T0,
    updatedAt: T0,
    ...overrides,
  } as Task;
}
