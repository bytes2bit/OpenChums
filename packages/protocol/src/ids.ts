import { z } from "zod";

/**
 * Typed identifiers. Every ID is `<prefix>_<body>` with a lowercase alphanumeric body, branded per kind so a
 * `TaskId` can never be passed where a `ChumId` is expected. IDs are opaque: never parse meaning from the body.
 */
export const ID_PREFIXES = {
  chum: "chum",
  responsibility: "resp",
  trigger: "trg",
  event: "evt",
  task: "task",
  session: "ses",
  turn: "turn",
  message: "msg",
  memory: "mem",
  action: "act",
  grant: "grant",
  alert: "alert",
  connector: "conn",
  client: "client",
  audit: "audit",
  prefix: "pfx",
  route: "route",
  lease: "lease",
} as const;

export type IdKind = keyof typeof ID_PREFIXES;

const ID_BODY = "[0-9a-z]{6,48}";

function idSchema<K extends IdKind>(kind: K) {
  const prefix = ID_PREFIXES[kind];
  return z
    .string()
    .regex(new RegExp(`^${prefix}_${ID_BODY}$`), `expected a ${kind} id (${prefix}_…)`)
    .brand<`${K}Id`>();
}

export const ChumId = idSchema("chum");
export type ChumId = z.infer<typeof ChumId>;
export const ResponsibilityId = idSchema("responsibility");
export type ResponsibilityId = z.infer<typeof ResponsibilityId>;
export const TriggerId = idSchema("trigger");
export type TriggerId = z.infer<typeof TriggerId>;
export const EventId = idSchema("event");
export type EventId = z.infer<typeof EventId>;
export const TaskId = idSchema("task");
export type TaskId = z.infer<typeof TaskId>;
export const SessionId = idSchema("session");
export type SessionId = z.infer<typeof SessionId>;
export const TurnId = idSchema("turn");
export type TurnId = z.infer<typeof TurnId>;
export const MessageId = idSchema("message");
export type MessageId = z.infer<typeof MessageId>;
export const MemoryId = idSchema("memory");
export type MemoryId = z.infer<typeof MemoryId>;
export const ActionId = idSchema("action");
export type ActionId = z.infer<typeof ActionId>;
export const GrantId = idSchema("grant");
export type GrantId = z.infer<typeof GrantId>;
export const AlertId = idSchema("alert");
export type AlertId = z.infer<typeof AlertId>;
export const ConnectorInstallId = idSchema("connector");
export type ConnectorInstallId = z.infer<typeof ConnectorInstallId>;
export const ClientId = idSchema("client");
export type ClientId = z.infer<typeof ClientId>;
export const AuditId = idSchema("audit");
export type AuditId = z.infer<typeof AuditId>;
export const PrefixVersionId = idSchema("prefix");
export type PrefixVersionId = z.infer<typeof PrefixVersionId>;
export const RouteId = idSchema("route");
export type RouteId = z.infer<typeof RouteId>;
export const LeaseId = idSchema("lease");
export type LeaseId = z.infer<typeof LeaseId>;

/** Maps an ID kind to its branded type. */
export interface IdTypes {
  chum: ChumId;
  responsibility: ResponsibilityId;
  trigger: TriggerId;
  event: EventId;
  task: TaskId;
  session: SessionId;
  turn: TurnId;
  message: MessageId;
  memory: MemoryId;
  action: ActionId;
  grant: GrantId;
  alert: AlertId;
  connector: ConnectorInstallId;
  client: ClientId;
  audit: AuditId;
  prefix: PrefixVersionId;
  route: RouteId;
  lease: LeaseId;
}

/** Builds an ID from a kind and a raw body. Callers (IdGen implementations) guarantee the body format. */
export function makeId<K extends IdKind>(kind: K, body: string): IdTypes[K] {
  const id = `${ID_PREFIXES[kind]}_${body}`;
  if (!new RegExp(`^${ID_PREFIXES[kind]}_${ID_BODY}$`).test(id)) {
    throw new RangeError(`invalid ${kind} id body: ${JSON.stringify(body)}`);
  }
  return id as IdTypes[K];
}

/** Lowercase hex SHA-256 digest: payload hashes, content addresses, prefix hashes. */
export const Sha256 = z
  .string()
  .regex(/^[0-9a-f]{64}$/, "expected a lowercase hex sha256")
  .brand<"Sha256">();
export type Sha256 = z.infer<typeof Sha256>;
