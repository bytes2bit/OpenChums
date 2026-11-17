import type { Migration } from "../migrate.ts";
import { m0001 } from "./0001-chums-triggers.ts";

/** Every migration this runtime knows, in order. Append only. */
export const MIGRATIONS: readonly Migration[] = [m0001];
