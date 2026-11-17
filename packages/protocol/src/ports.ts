import type { IdKind, IdTypes } from "./ids.ts";
import type { EpochMs } from "./time.ts";

/** Injected time source. Domain code never reads the system clock directly (PLAN §1.6). */
export interface Clock {
  now(): EpochMs;
}

/** Injected identifier source. Domain code never uses ambient randomness (PLAN §1.6). */
export interface IdGen {
  next<K extends IdKind>(kind: K): IdTypes[K];
}
