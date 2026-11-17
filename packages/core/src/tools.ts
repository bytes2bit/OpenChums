/**
 * Session tool surface (§4.4, §7.6 item 5).
 *
 * A session's tools are the intersection of the tools enabled for the Chum, the tools its task's pinned skill
 * needs (when it runs a skill), and the tools policy does not deny. Installing a connector does not add its tools
 * to every session.
 *
 * A session pins the surface it starts with under a capability version. The listed schemas are sorted by name and
 * stay byte-identical for the version's lifetime, so the prompt prefix built from them stays reusable. The gateway
 * re-reads the permitted set on every listing and every call:
 * - a revoked or changed tool disappears immediately, even though the cached prefix still describes it;
 * - a newly permitted tool appears only when the runtime pins a new version (`nextSurface`).
 *
 * Decided here (the spec is silent): runtime tools in the `chum.` namespace are not narrowed by a skill's
 * `neededTools` (skills list connector tools; every task needs its own task, memory and artifact tools). A skill
 * still cannot add a tool the Chum does not have enabled: `neededTools` is a request, never a grant (§9.6).
 */
import type { AccountRef, EffectClass, Sha256, ToolName } from "@openchums/protocol";
import type { ActionContent } from "./action.ts";
import { canonicalJson, hashCanonical } from "./canonical.ts";
import { classifyEffect, type DenyRule, denyRuleMatches } from "./policy.ts";

export interface ToolDescriptor {
  readonly name: ToolName;
  readonly description: string;
  /** JSON Schema of the arguments; an `object` schema as MCP requires. */
  readonly inputSchema: Readonly<Record<string, unknown>>;
  /** Declared effect class (manifest or user classification). Absent: unmanifested, so irreversible (§10.1). */
  readonly effect?: EffectClass | undefined;
  /** Manifest: argument names that carry the destination (recipients, paths, domains). Never listed to the model. */
  readonly destinationParams?: readonly string[] | undefined;
  /** Runtime-side configuration: the account this tool acts as. Never listed to the model. */
  readonly account?: AccountRef | undefined;
}

/** The tool's namespace: the connector that serves it, or `chum` for runtime tools. */
export const toolNamespace = (name: ToolName): string => name.slice(0, name.indexOf("."));

/**
 * What an approval binds to for a call (§10.4): tool, configured account, destination (the declared destination
 * arguments, comma-joined in declaration order) and the full arguments as the payload.
 */
export function actionContentOf(
  tool: ToolDescriptor,
  args: Readonly<Record<string, unknown>>,
): ActionContent {
  const parts: string[] = [];
  for (const p of tool.destinationParams ?? []) {
    const v = args[p];
    const values = Array.isArray(v) ? v : v === undefined || v === null ? [] : [v];
    for (const x of values) parts.push(typeof x === "string" ? x : canonicalJson(x));
  }
  return {
    tool: tool.name,
    ...(tool.account !== undefined ? { account: tool.account } : {}),
    ...(parts.length > 0 ? { destination: parts.join(",") } : {}),
    payload: args,
  };
}

export const RUNTIME_TOOL_NAMESPACE = "chum";
export const isRuntimeTool = (name: ToolName): boolean => name.startsWith(`${RUNTIME_TOOL_NAMESPACE}.`);

export interface PermittedToolsInput {
  /** Tools enabled for the Chum: runtime tools plus the tools of its enabled connectors. */
  readonly enabled: readonly ToolDescriptor[];
  /** Tools the task's pinned skill needs; undefined when the work runs without a skill. */
  readonly skillNeeds?: readonly ToolName[] | undefined;
  readonly denyRules: readonly DenyRule[];
}

const byName = (a: ToolDescriptor, b: ToolDescriptor): number =>
  a.name < b.name ? -1 : a.name > b.name ? 1 : 0;

/** The permitted tools, sorted by name. Two different descriptors under one name are a configuration error. */
export function permittedTools(input: PermittedToolsInput): ToolDescriptor[] {
  const seen = new Map<ToolName, ToolDescriptor>();
  for (const t of input.enabled) {
    const prev = seen.get(t.name);
    if (prev && canonicalJson(prev) !== canonicalJson(t)) {
      throw new RangeError(`two different tools are both named ${t.name}`);
    }
    seen.set(t.name, t);
  }
  const needs = input.skillNeeds ? new Set(input.skillNeeds) : undefined;
  return [...seen.values()]
    .filter((t) => !needs || isRuntimeTool(t.name) || needs.has(t.name))
    .filter((t) => {
      const effect = classifyEffect({ declared: t.effect });
      return !input.denyRules.some((r) => denyRuleMatches(r, t.name, effect));
    })
    .sort(byName);
}

/** The schema projection that is listed to the model and enters the prompt prefix. */
export const listedSchema = (t: ToolDescriptor) => ({
  name: t.name,
  description: t.description,
  inputSchema: t.inputSchema,
});

export interface ToolSurface {
  /** Capability version; starts at 1 and increases only when the runtime pins new tools. */
  readonly version: number;
  /** Sorted by name. */
  readonly tools: readonly ToolDescriptor[];
  /** Hash of the listed schemas; equals the context fingerprint's `toolSchemaHash` for the same tools. */
  readonly schemaHash: Sha256;
}

export function pinSurface(tools: readonly ToolDescriptor[], version = 1): ToolSurface {
  if (!Number.isInteger(version) || version < 1) throw new RangeError("capability versions start at 1");
  const sorted = [...tools].sort(byName);
  return { version, tools: sorted, schemaHash: hashCanonical(sorted.map(listedSchema)) };
}

const sameTool = (a: ToolDescriptor, b: ToolDescriptor): boolean => canonicalJson(a) === canonicalJson(b);

/** Pinned tools that are still permitted unchanged. Revocations apply at once; additions wait for a version. */
export function visibleTools(surface: ToolSurface, current: readonly ToolDescriptor[]): ToolDescriptor[] {
  const now = new Map(current.map((t) => [t.name, t]));
  return surface.tools.filter((t) => {
    const c = now.get(t.name);
    return c !== undefined && sameTool(c, t);
  });
}

export interface SurfaceDiff {
  /** Permitted now but not pinned (new, or changed since pinning). */
  readonly added: readonly ToolName[];
  /** Pinned but no longer permitted unchanged. */
  readonly removed: readonly ToolName[];
}

export function diffSurface(surface: ToolSurface, current: readonly ToolDescriptor[]): SurfaceDiff {
  const pinned = new Map(surface.tools.map((t) => [t.name, t]));
  const now = new Map(current.map((t) => [t.name, t]));
  const added = [...now.values()]
    .filter((t) => !pinned.has(t.name) || !sameTool(pinned.get(t.name)!, t))
    .map((t) => t.name);
  const removed = [...pinned.values()]
    .filter((t) => !now.has(t.name) || !sameTool(now.get(t.name)!, t))
    .map((t) => t.name);
  return { added: added.sort(), removed: removed.sort() };
}

/**
 * Pins the current permitted tools as the next version when they differ from the pinned ones; otherwise returns
 * the surface unchanged, so an unchanged tool set never costs a new prefix.
 */
export function nextSurface(surface: ToolSurface, current: readonly ToolDescriptor[]): ToolSurface {
  const d = diffSurface(surface, current);
  if (d.added.length === 0 && d.removed.length === 0) return surface;
  return pinSurface(current, surface.version + 1);
}
