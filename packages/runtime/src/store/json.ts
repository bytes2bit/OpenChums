/**
 * Rows keep the columns needed for constraints and queries, plus the full entity as JSON in `data`.
 * Every read validates `data` against the protocol schema, so a corrupted or hand-edited row fails loudly.
 */
import type { z } from "zod";

export function encode(entity: unknown): string {
  return JSON.stringify(entity);
}

export function decode<S extends z.ZodType>(schema: S, data: unknown, what: string): z.infer<S> {
  if (typeof data !== "string") throw new Error(`${what}: missing data column`);
  const parsed = schema.safeParse(JSON.parse(data));
  if (!parsed.success) throw new Error(`${what}: stored row fails validation: ${parsed.error.message}`);
  return parsed.data;
}

export const bool = (b: boolean): number => (b ? 1 : 0);
