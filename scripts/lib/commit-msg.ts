/**
 * Commit message convention (PLAN §1.3): `<type>(<scope>): <summary> [S-nnn]`, exactly one step ID.
 */
export const COMMIT_TYPES = ["feat", "fix", "test", "docs", "chore", "refactor"] as const;

const SUBJECT = new RegExp(
  `^(${COMMIT_TYPES.join("|")})\\(([a-z0-9][a-z0-9,/-]*)\\): (\\S.*) \\[(S-\\d{3}[a-z]?)\\]$`,
);
const STEP_ID = /\bS-\d{3}[a-z]?\b/g;

export type CommitCheck = { ok: true; step: string } | { ok: false; reason: string };

export function checkCommitMessage(message: string): CommitCheck {
  const subject = message.split("\n", 1)[0]!.trimEnd();
  if (/^Merge /.test(subject)) return { ok: true, step: "(merge)" };
  const m = SUBJECT.exec(subject);
  if (!m) {
    return {
      ok: false,
      reason: `subject must match "<type>(<scope>): <summary> [S-nnn]" with type in ${COMMIT_TYPES.join("|")}`,
    };
  }
  const ids = new Set(subject.match(STEP_ID));
  if (ids.size !== 1) return { ok: false, reason: "subject must cite exactly one step ID" };
  return { ok: true, step: m[4]! };
}
