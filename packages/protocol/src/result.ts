/** A value or an error, for expected failures. Exceptions are reserved for bugs and I/O faults. */
export type Result<T, E = ErrorEnvelopeLike> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: E };

/** Minimal structural shape of `ErrorEnvelope` so `result.ts` has no import cycle. */
export interface ErrorEnvelopeLike {
  readonly code: string;
  readonly message: string;
}

export const ok = <T>(value: T): Result<T, never> => ({ ok: true, value });
export const err = <E>(error: E): Result<never, E> => ({ ok: false, error });

export function unwrap<T, E>(r: Result<T, E>): T {
  if (r.ok) return r.value;
  const e = r.error as unknown;
  const message = typeof e === "object" && e !== null && "message" in e ? String(e.message) : String(e);
  throw new Error(`unwrap on error result: ${message}`);
}
