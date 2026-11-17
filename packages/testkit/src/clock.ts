import type { Clock, EpochMs } from "@openchums/protocol";
import type { TimerHandle, Timers } from "@openchums/runtime";

interface Pending {
  readonly at: number;
  readonly seq: number;
  readonly fn: () => void;
  cancelled: boolean;
}

/**
 * A manual clock that is also the timer source. `advance` moves time forward, firing due timers in time order
 * and letting promise continuations run between them, so async services behave as they would in real time.
 */
export class FakeClock implements Clock, Timers {
  private current: number;
  private seq = 0;
  private pending: Pending[] = [];

  constructor(start: number | string = "2026-11-17T06:00:00Z") {
    this.current = typeof start === "number" ? start : Date.parse(start);
  }

  now(): EpochMs {
    return this.current as EpochMs;
  }

  at(at: EpochMs, fn: () => void): TimerHandle {
    const p: Pending = { at, seq: this.seq++, fn, cancelled: false };
    this.pending.push(p);
    return {
      cancel: () => {
        p.cancelled = true;
      },
    };
  }

  /** Timers still waiting to fire. */
  get pendingTimers(): number {
    return this.pending.filter((p) => !p.cancelled).length;
  }

  async advance(ms: number): Promise<void> {
    await this.advanceTo(this.current + ms);
  }

  async advanceTo(target: number | string): Promise<void> {
    const end = typeof target === "number" ? target : Date.parse(target);
    for (;;) {
      await settle();
      this.pending = this.pending.filter((p) => !p.cancelled);
      const due = this.pending.filter((p) => p.at <= end).sort((a, b) => a.at - b.at || a.seq - b.seq)[0];
      if (!due) break;
      this.pending = this.pending.filter((p) => p !== due);
      this.current = Math.max(this.current, due.at);
      due.fn();
    }
    this.current = Math.max(this.current, end);
    await settle();
  }
}

/** Lets queued promise continuations and immediate callbacks run. */
export async function settle(rounds = 10): Promise<void> {
  for (let i = 0; i < rounds; i++) await new Promise<void>((r) => setImmediate(r));
}
