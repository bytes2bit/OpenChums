/**
 * Dependency-boundary rules for the OpenChums workspace (AGENTS.md "Dependency rules").
 * Pure: takes source files and package manifests, returns violations. The CLI wrapper reads the repo.
 */
import { builtinModules } from "node:module";
import { posix } from "node:path";

export interface SourceFile {
  /** Repo-relative POSIX path, e.g. `packages/core/src/task.ts`. */
  readonly path: string;
  readonly content: string;
}

export interface PackageInfo {
  /** Repo-relative directory, e.g. `packages/core`. */
  readonly dir: string;
  readonly name: string;
  /** Runtime dependencies: the only packages `src/` may import. */
  readonly dependencies: readonly string[];
  /** Additionally importable from tests. */
  readonly devDependencies: readonly string[];
}

export interface Violation {
  readonly file: string;
  readonly specifier: string;
  readonly rule: string;
}

const BUILTINS = new Set(builtinModules.flatMap((m) => [m, `node:${m}`]));
/** `node:sqlite` and friends are prefix-only built-ins that `builtinModules` may omit. */
const isBuiltin = (s: string): boolean => s.startsWith("node:") || BUILTINS.has(s);

const RUNTIME_SUBSYSTEMS = [
  "store",
  "engine",
  "gateway",
  "connectors",
  "services",
  "util",
  "daemon",
] as const;

/** Extracts static and dynamic module specifiers. Comments are stripped first. */
export function importSpecifiers(content: string): string[] {
  const code = content.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:"'`])\/\/.*$/gm, "$1");
  const out: string[] = [];
  const patterns = [
    /\b(?:import|export)\s+(?:type\s+)?[^"'`;]*?\bfrom\s*["']([^"']+)["']/g,
    /\bimport\s*["']([^"']+)["']/g,
    /\bimport\s*\(\s*["']([^"']+)["']\s*\)/g,
  ];
  for (const re of patterns) {
    for (const m of code.matchAll(re)) out.push(m[1]!);
  }
  return out;
}

/** Bare package name of a specifier: `@scope/pkg/sub` → `@scope/pkg`, `pkg/sub` → `pkg`. */
export function packageName(specifier: string): string {
  const parts = specifier.split("/");
  return specifier.startsWith("@") ? parts.slice(0, 2).join("/") : parts[0]!;
}

function owningPackage(path: string, packages: readonly PackageInfo[]): PackageInfo | undefined {
  return packages.find((p) => path.startsWith(`${p.dir}/`));
}

function runtimeSubsystem(path: string, runtimeDir: string): string | undefined {
  const prefix = `${runtimeDir}/src/`;
  if (!path.startsWith(prefix)) return undefined;
  const first = path.slice(prefix.length).split("/")[0]!;
  return (RUNTIME_SUBSYSTEMS as readonly string[]).includes(first) ? first : "(root)";
}

const CORE_ALLOWED_BUILTINS = new Set(["node:crypto"]);
const CORE_FORBIDDEN_CALLS: readonly [RegExp, string][] = [
  [/\bDate\.now\s*\(/, "Date.now()"],
  [/\bMath\.random\s*\(/, "Math.random()"],
  [/\bnew\s+Date\s*\(\s*\)/, "new Date()"],
  [/\bTemporal\.Now\b/, "Temporal.Now"],
];

export function checkDependencies(
  files: readonly SourceFile[],
  packages: readonly PackageInfo[],
  rootDevDependencies: readonly string[] = [],
): Violation[] {
  const violations: Violation[] = [];
  const byName = new Map(packages.map((p) => [p.name, p]));
  const runtime = byName.get("@openchums/runtime");

  for (const file of files) {
    const pkg = owningPackage(file.path, packages);
    if (!pkg) continue;
    const inSrc = file.path.startsWith(`${pkg.dir}/src/`);
    const add = (specifier: string, rule: string) => violations.push({ file: file.path, specifier, rule });

    if (inSrc && pkg.name === "@openchums/core") {
      for (const [re, label] of CORE_FORBIDDEN_CALLS) {
        if (re.test(file.content)) add(label, "core-no-ambient-time-or-randomness");
      }
    }

    for (const spec of importSpecifiers(file.content)) {
      if (spec.startsWith(".")) {
        const target = posix.normalize(posix.join(posix.dirname(file.path), spec));
        if (!target.startsWith(`${pkg.dir}/`)) {
          add(spec, "relative-import-escapes-package");
          continue;
        }
        if (runtime && pkg === runtime && inSrc) {
          const from = runtimeSubsystem(file.path, runtime.dir);
          const to = runtimeSubsystem(target, runtime.dir);
          if (from && to && from !== to && from !== "daemon" && from !== "(root)" && to !== "util") {
            add(spec, `runtime-subsystem-${from}-must-not-import-${to}`);
          }
        }
        continue;
      }

      if (isBuiltin(spec)) {
        const normalized = spec.startsWith("node:") ? spec : `node:${spec}`;
        if (inSrc && pkg.name === "@openchums/core" && !CORE_ALLOWED_BUILTINS.has(normalized)) {
          add(spec, "core-no-io-builtins");
        }
        if (inSrc && pkg.name === "@openchums/protocol") add(spec, "protocol-no-builtins");
        continue;
      }

      const name = packageName(spec);
      if (name === pkg.name) continue;
      const declared =
        pkg.dependencies.includes(name) ||
        (!inSrc && (pkg.devDependencies.includes(name) || rootDevDependencies.includes(name)));
      if (!declared) add(spec, inSrc ? "src-imports-only-runtime-dependencies" : "undeclared-dependency");

      const target = byName.get(name);
      if (!target) continue;
      if (inSrc && name === "@openchums/testkit") add(spec, "testkit-only-in-tests");
      if (pkg.name === "@openchums/protocol") add(spec, "protocol-depends-on-no-workspace-package");
      if (pkg.name === "@openchums/core" && name !== "@openchums/protocol")
        add(spec, "core-depends-only-on-protocol");
      if (
        pkg.dir.startsWith("connectors/") &&
        (name === "@openchums/runtime" || name === "@openchums/core")
      ) {
        add(spec, "connectors-must-not-import-runtime-or-core");
      }
    }
  }
  return violations;
}
