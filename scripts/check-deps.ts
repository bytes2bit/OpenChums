/**
 * `pnpm deps` — enforce the dependency rules recorded in AGENTS.md over the real workspace.
 * Exits non-zero and lists every violation.
 */
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { checkDependencies, type PackageInfo, type SourceFile } from "./lib/deps.ts";

const root = join(import.meta.dirname, "..");

function walk(dir: string, out: string[] = []): string[] {
  if (!existsSync(dir)) return out;
  for (const entry of readdirSync(dir)) {
    if (entry === "node_modules" || entry.startsWith(".")) continue;
    const full = join(dir, entry);
    if (statSync(full).isDirectory()) walk(full, out);
    else if (/\.(ts|mts|tsx)$/.test(entry)) out.push(full);
  }
  return out;
}

interface Manifest {
  name: string;
  dependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
}
const readManifest = (dir: string): Manifest => JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));

const packages: PackageInfo[] = [];
for (const group of ["packages", "connectors"]) {
  const groupDir = join(root, group);
  if (!existsSync(groupDir)) continue;
  for (const entry of readdirSync(groupDir)) {
    const dir = join(groupDir, entry);
    if (!existsSync(join(dir, "package.json"))) continue;
    const m = readManifest(dir);
    packages.push({
      dir: relative(root, dir).split(sep).join("/"),
      name: m.name,
      dependencies: Object.keys(m.dependencies ?? {}),
      devDependencies: Object.keys(m.devDependencies ?? {}),
    });
  }
}

const files: SourceFile[] = packages.flatMap((p) =>
  walk(join(root, p.dir)).map((full) => ({
    path: relative(root, full).split(sep).join("/"),
    content: readFileSync(full, "utf8"),
  })),
);

const rootManifest = readManifest(root);
const violations = checkDependencies(files, packages, Object.keys(rootManifest.devDependencies ?? {}));
if (violations.length > 0) {
  for (const v of violations) console.error(`${v.file}: "${v.specifier}" violates ${v.rule}`);
  console.error(`\n${violations.length} dependency violation(s). See AGENTS.md "Dependency rules".`);
  process.exit(1);
}
console.log(`deps: ${files.length} files in ${packages.length} packages respect the dependency rules.`);
