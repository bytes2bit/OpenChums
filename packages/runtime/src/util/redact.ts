/**
 * Secret redaction (INV-05). Every secret value that passes through the secret store is registered here, and
 * every log line and error message is passed through `redact` before it is written anywhere.
 */
const known = new Set<string>();
const MIN_LENGTH = 6;

export function registerSecret(value: string | Uint8Array): void {
  const s = typeof value === "string" ? value : Buffer.from(value).toString("utf8");
  if (s.length >= MIN_LENGTH) known.add(s);
}

/** Patterns that look like credentials even when the runtime did not issue them. */
const PATTERNS: readonly RegExp[] = [
  /\b(sk|rk|pk)-[A-Za-z0-9_-]{16,}\b/g,
  /\bBearer\s+[A-Za-z0-9._~+/=-]{16,}/gi,
  /\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/g,
];

export function redact(text: string): string {
  let out = text;
  for (const s of [...known].sort((a, b) => b.length - a.length)) out = out.split(s).join("[REDACTED]");
  for (const p of PATTERNS) out = out.replace(p, "[REDACTED]");
  return out;
}

/** Test support only. */
export function clearRegisteredSecrets(): void {
  known.clear();
}
