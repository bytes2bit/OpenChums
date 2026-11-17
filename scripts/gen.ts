/**
 * `pnpm gen` writes generated files; `pnpm gen:check` fails if any is stale (part of `pnpm check`).
 */
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { renderEntityDocs } from "./lib/schema-docs.ts";

const rootFlag = process.argv.indexOf("--root");
const root = rootFlag >= 0 ? process.argv[rootFlag + 1]! : join(import.meta.dirname, "..");
const docs = renderEntityDocs();
const outputs: Record<string, string> = {
  "docs/generated/entities.schema.json": docs.json,
  "docs/generated/entities.md": docs.markdown,
};

const checkOnly = process.argv.includes("--check");
const stale: string[] = [];
for (const [rel, content] of Object.entries(outputs)) {
  const path = join(root, rel);
  const current = existsSync(path) ? readFileSync(path, "utf8") : undefined;
  if (current === content) continue;
  if (checkOnly) stale.push(rel);
  else {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, content);
    console.log(`gen: wrote ${rel}`);
  }
}
if (stale.length > 0) {
  console.error(`gen: stale generated files (run \`pnpm gen\`):\n  ${stale.join("\n  ")}`);
  process.exit(1);
}
if (checkOnly) console.log(`gen: ${Object.keys(outputs).length} generated files are up to date.`);
