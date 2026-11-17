/**
 * `pnpm check:commits [<git-range>]` — validate commit messages (default: every commit on HEAD).
 * `node scripts/check-commits.ts --file <path>` validates one message (used by the commit-msg hook).
 */
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { checkCommitMessage } from "./lib/commit-msg.ts";

const args = process.argv.slice(2);
let failures = 0;

if (args[0] === "--file") {
  const result = checkCommitMessage(readFileSync(args[1]!, "utf8"));
  if (!result.ok) {
    console.error(`commit message rejected: ${result.reason}`);
    process.exit(1);
  }
  process.exit(0);
}

const range = args[0] ?? "HEAD";
const raw = execFileSync("git", ["log", "--format=%H%x00%B%x1e", range], { encoding: "utf8" });
const commits = raw
  .split("\x1e")
  .map((c) => c.trim())
  .filter(Boolean);
for (const entry of commits) {
  const [hash, message] = entry.split("\x00") as [string, string];
  const result = checkCommitMessage(message);
  if (!result.ok) {
    failures++;
    console.error(`${hash.slice(0, 10)}: ${result.reason}\n  ${message.split("\n", 1)[0]}`);
  }
}
if (failures > 0) process.exit(1);
console.log(`commits: ${commits.length} commit message(s) follow the step convention.`);
