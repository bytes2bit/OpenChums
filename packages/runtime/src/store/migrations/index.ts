import type { Migration } from "../migrate.ts";
import { m0001 } from "./0001-chums-triggers.ts";
import { m0002 } from "./0002-events-tasks-leases.ts";
import { m0003 } from "./0003-sessions-messages-stream.ts";
import { m0004 } from "./0004-memories.ts";
import { m0005 } from "./0005-skills-artifacts.ts";
import { m0006 } from "./0006-actions-grants-alerts-audit.ts";
import { m0007 } from "./0007-routing-usage.ts";

/** Every migration this runtime knows, in order. Append only. */
export const MIGRATIONS: readonly Migration[] = [m0001, m0002, m0003, m0004, m0005, m0006, m0007];
