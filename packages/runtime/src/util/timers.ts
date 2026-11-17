/**
 * Timer source: the only way runtime services wait for time to pass. The system implementation uses real
 * timers; the test kit's fake clock fires timers when advanced, so schedules are tested without sleeping.
 */
import type { Clock, EpochMs } from "@openchums/protocol";

export interface TimerHandle {
  cancel(): void;
}

export interface Timers {
  /** Calls `fn` once the clock reaches `at` (immediately if already past). */
  at(at: EpochMs, fn: () => void): TimerHandle;
}

export const systemClock: Clock = { now: () => Date.now() as EpochMs };

/** Real timers. Long delays are chunked because Node caps a single timeout at ~24.8 days. */
export function systemTimers(clock: Clock = systemClock): Timers {
  const MAX = 2 ** 31 - 1;
  return {
    at(at, fn) {
      let handle: ReturnType<typeof setTimeout> | undefined;
      let cancelled = false;
      const arm = () => {
        if (cancelled) return;
        const delay = at - clock.now();
        if (delay <= 0) return void fn();
        handle = setTimeout(arm, Math.min(delay, MAX));
        handle.unref?.();
      };
      arm();
      return {
        cancel() {
          cancelled = true;
          if (handle) clearTimeout(handle);
        },
      };
    },
  };
}
