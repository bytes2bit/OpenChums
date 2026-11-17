/**
 * Status model (§12.3, INV-14). Everything here derives from runtime state; nothing is cosmetic.
 * Connectivity (`online`/`offline`) is observed by the client and is not part of the runtime's answer.
 */
import type { BlockedInfo, Session, SessionId, Task, TaskId } from "@openchums/protocol";

export type ActivityKind = "working" | "learning" | "waiting_input" | "waiting_approval" | "blocked";
export type Headline = ActivityKind | "available";

export interface Activity {
  readonly kind: ActivityKind;
  readonly title: string;
  readonly taskId?: TaskId;
  readonly sessionId?: SessionId;
  readonly blocked?: BlockedInfo;
  /** Parked learning sessions are listed so they are not lost (§7.3) but do not drive the headline. */
  readonly parked?: boolean;
}

export interface ChumStatus {
  readonly paused: boolean;
  readonly activities: readonly Activity[];
  readonly headline: Headline;
}

export const HEADLINE_PRIORITY: readonly Headline[] = [
  "waiting_approval",
  "waiting_input",
  "blocked",
  "learning",
  "working",
  "available",
];

export function deriveStatus(
  paused: boolean,
  tasks: readonly Task[],
  sessions: readonly Session[],
  sessionTitle: (s: Session) => string = (s) => `${s.kind} session`,
): ChumStatus {
  const activities: Activity[] = [];
  for (const t of tasks) {
    const kind: ActivityKind | undefined =
      t.state === "running"
        ? "working"
        : t.state === "waiting_input" || t.state === "waiting_approval" || t.state === "blocked"
          ? t.state
          : undefined;
    if (!kind) continue;
    activities.push({
      kind,
      title: t.title,
      taskId: t.id,
      ...(t.ownerSessionId ? { sessionId: t.ownerSessionId } : {}),
      ...(t.blocked ? { blocked: t.blocked } : {}),
    });
  }
  for (const s of sessions) {
    if (s.kind !== "learning" || (s.state !== "active" && s.state !== "parked")) continue;
    activities.push({
      kind: "learning",
      title: sessionTitle(s),
      sessionId: s.id,
      ...(s.state === "parked" ? { parked: true } : {}),
    });
  }
  const live = new Set(activities.filter((a) => !a.parked).map((a) => a.kind));
  const headline = HEADLINE_PRIORITY.find((h) => h === "available" || live.has(h)) ?? "available";
  activities.sort(
    (a, b) =>
      HEADLINE_PRIORITY.indexOf(a.kind) - HEADLINE_PRIORITY.indexOf(b.kind) || (a.title < b.title ? -1 : 1),
  );
  return { paused, activities, headline };
}
