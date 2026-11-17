import { z } from "zod";

/**
 * Machine-readable error codes shared by the runtime, the Client API and the bridge.
 * `blocked` errors also carry a `BlockedReason` (§6.1).
 */
export const ErrorCode = z.enum([
  "invalid_argument",
  "not_found",
  "already_exists",
  "conflict",
  "failed_precondition",
  "permission_denied",
  "unauthenticated",
  "resource_exhausted",
  "unavailable",
  "cancelled",
  "deadline_exceeded",
  "blocked",
  "internal",
]);
export type ErrorCode = z.infer<typeof ErrorCode>;

/** Why a task or request is blocked (§6.1). Always paired with a plain-language message. */
export const BlockedReason = z.enum([
  "connector_unavailable",
  "device_offline",
  "lease_held",
  "budget_exhausted",
  "missing_input",
  "auth_required",
  "model_unavailable",
  "subscription_limited",
]);
export type BlockedReason = z.infer<typeof BlockedReason>;

/**
 * The error envelope. `message` is plain language for the user; `details` is structured and MUST NOT contain
 * secrets or payload content (INV-05).
 */
export const ErrorEnvelope = z
  .object({
    code: ErrorCode,
    message: z.string().min(1),
    blockedReason: BlockedReason.optional(),
    retryable: z.boolean().optional(),
    /** Provider-supplied retry guidance (§4.7), as an absolute instant in epoch ms. */
    retryAfterMs: z.number().int().nonnegative().optional(),
    details: z.record(z.string(), z.unknown()).optional(),
  })
  .refine((e) => (e.code === "blocked") === (e.blockedReason !== undefined), {
    message: "blockedReason is required exactly when code is 'blocked'",
    path: ["blockedReason"],
  });
export type ErrorEnvelope = z.infer<typeof ErrorEnvelope>;

export function errorEnvelope(
  code: Exclude<ErrorCode, "blocked">,
  message: string,
  details?: Record<string, unknown>,
): ErrorEnvelope {
  return details === undefined ? { code, message } : { code, message, details };
}

export function blockedError(reason: BlockedReason, message: string, retryAfterMs?: number): ErrorEnvelope {
  return retryAfterMs === undefined
    ? { code: "blocked", blockedReason: reason, message }
    : { code: "blocked", blockedReason: reason, message, retryAfterMs };
}
