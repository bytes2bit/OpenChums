import { type EpochMs, Task } from "@openchums/protocol";
import { runTurn } from "@openchums/runtime";
import { describe, expect, it } from "vitest";
import { FakeClock, SequentialIds, startScenario } from "../src/index.ts";

describe("test kit (S-042)", () => {
  it("the fake clock fires timers in time order only when advanced", async () => {
    const clock = new FakeClock("2026-11-17T06:00:00Z");
    const fired: string[] = [];
    clock.at((clock.now() + 2000) as EpochMs, () => fired.push("b"));
    clock.at((clock.now() + 1000) as EpochMs, () => fired.push("a"));
    const c = clock.at((clock.now() + 1500) as EpochMs, () => fired.push("cancelled"));
    c.cancel();
    await clock.advance(999);
    expect(fired).toEqual([]);
    await clock.advance(1);
    expect(fired).toEqual(["a"]);
    await clock.advance(5000);
    expect(fired).toEqual(["a", "b"]);
    expect(new Date(clock.now()).toISOString()).toBe("2026-11-17T06:00:06.000Z");
  });

  it("timers scheduled by timers fire within the same advance", async () => {
    const clock = new FakeClock(0);
    const fired: number[] = [];
    const tick = () => {
      fired.push(clock.now());
      if (fired.length < 3) clock.at((clock.now() + 10) as EpochMs, tick);
    };
    clock.at(10 as EpochMs, tick);
    await clock.advance(100);
    expect(fired).toEqual([10, 20, 30]);
  });

  it("ids are deterministic per kind", () => {
    const ids = new SequentialIds();
    expect([ids.next("task"), ids.next("task"), ids.next("chum")]).toEqual([
      "task_000001",
      "task_000002",
      "chum_000001",
    ]);
  });

  it("a trivial scenario boots a migrated runtime store with a fake engine in under a second", async () => {
    const started = performance.now();
    const s = startScenario({ script: () => [{ say: "Twelve reports have arrived." }] });
    try {
      const chum = s.addChum();
      const task = s.repos.tasks.insertIfNew(
        Task.parse({
          id: s.ids.next("task"),
          chumId: chum.id,
          idempotencyKey: "manual:1",
          title: "t",
          state: "queued",
          leases: [],
          budget: {},
          routePolicy: {},
          createdAt: s.clock.now(),
          updatedAt: s.clock.now(),
        }),
      );
      expect(task.created).toBe(true);
      const session = await s.engine.startSession({
        sessionId: s.ids.next("session"),
        chumId: chum.id,
        kind: "task",
        model: { family: "luna", modelId: "gpt-luna-6", effort: "medium" },
        prefix: { text: "p", hash: "a".repeat(64) as never },
        gateway: { url: "http://127.0.0.1:1/mcp", token: "t".repeat(32) },
        workspaceDir: s.home.root,
      });
      expect((await runTurn(session, { turnId: s.ids.next("turn"), text: "go" })).text).toBe(
        "Twelve reports have arrived.",
      );
    } finally {
      s.close();
    }
    expect(performance.now() - started).toBeLessThan(1000);
  });
});
