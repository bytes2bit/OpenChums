import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { type ChumId, epochMs } from "@openchums/protocol";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  type CommandRunner,
  chumRepository,
  clearRegisteredSecrets,
  connectorRepository,
  encryptedFileSecretStore,
  initHome,
  keychainSecretStore,
  MIGRATIONS,
  migrate,
  openDatabase,
  redact,
} from "../src/index.ts";
import { fixedClock, tempDir } from "./helpers.ts";

const SECRET = "oauth-refresh-7f3c9b1e-SECRET-VALUE";
let dir: string;
let cleanup: () => void;
beforeEach(() => {
  const t = tempDir();
  dir = t.path;
  cleanup = t.cleanup;
  clearRegisteredSecrets();
});
afterEach(() => cleanup());

function allBytesUnder(root: string): Buffer {
  const parts: Buffer[] = [];
  const walk = (d: string) => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      const p = join(d, e.name);
      if (e.isDirectory()) walk(p);
      else parts.push(readFileSync(p));
    }
  };
  walk(root);
  return Buffer.concat(parts);
}

describe("encrypted-file secret store", () => {
  it("round-trips secrets across reopen and refuses a wrong passphrase", () => {
    const s = encryptedFileSecretStore(dir, "correct horse battery staple");
    s.set("acct:mail:work", Buffer.from(SECRET));
    const again = encryptedFileSecretStore(dir, "correct horse battery staple");
    expect(Buffer.from(again.get("acct:mail:work")!).toString()).toBe(SECRET);
    expect(again.has("acct:mail:work")).toBe(true);
    again.delete("acct:mail:work");
    expect(
      encryptedFileSecretStore(dir, "correct horse battery staple").get("acct:mail:work"),
    ).toBeUndefined();
    expect(() => encryptedFileSecretStore(dir, "wrong passphrase!!")).toThrow(/wrong passphrase/);
    expect(() => encryptedFileSecretStore(dir, "short")).toThrow(/at least 12/);
  });
});

describe("OS keychain secret store", () => {
  it("passes values over stdin, never argv, and decodes what the keychain returns", () => {
    const calls: { cmd: string; args: readonly string[]; input?: string }[] = [];
    let stored = "";
    const run: CommandRunner = (cmd, args, input) => {
      calls.push({ cmd, args, ...(input !== undefined ? { input } : {}) });
      if (args[0] === "store") stored = input ?? "";
      return { status: 0, stdout: args[0] === "lookup" ? `${stored}\n` : "" };
    };
    const s = keychainSecretStore("inst1", run, "linux");
    s.set("acct:mail:work", Buffer.from(SECRET));
    expect(Buffer.from(s.get("acct:mail:work")!).toString()).toBe(SECRET);
    for (const c of calls) expect(c.args.join(" ")).not.toContain(SECRET);
    expect(calls[0]!.args).toEqual([
      "store",
      "--label",
      "OpenChums acct:mail:work",
      "service",
      "openchums:inst1",
      "ref",
      "acct:mail:work",
    ]);
  });
});

describe("INV-05: credentials stay in the runtime", () => {
  it("secrets never appear in the database file, its WAL, the vault file or redacted logs", () => {
    const home = initHome(join(dir, "home"));
    const db = openDatabase(home.database);
    migrate(db, MIGRATIONS, fixedClock());
    const secrets = encryptedFileSecretStore(home.secrets, "correct horse battery staple");
    secrets.set("acct:mail:work", Buffer.from(SECRET));
    chumRepository(db).insert({
      id: "chum_000001" as ChumId,
      name: "A",
      timezone: "UTC" as never,
      locale: "en",
      paused: false,
      createdAt: epochMs(0),
    });
    connectorRepository(db).insert({
      id: "conn_000001",
      connector: "mail",
      version: "1.0.0",
      packageHash: "a".repeat(64),
      trustTier: "builtin",
      state: "configured",
      enabledTools: ["mail.send"],
      accountRefs: ["acct:mail:work"],
      installedAt: epochMs(0),
    } as never);
    db.raw.exec("PRAGMA wal_checkpoint(PASSIVE)");
    const everything = allBytesUnder(home.root);
    expect(everything.includes(Buffer.from(SECRET))).toBe(false);
    expect(everything.includes(Buffer.from(Buffer.from(SECRET).toString("base64")))).toBe(false);
    db.close();

    const line = `connector mail failed: auth header was Bearer ${SECRET} for ${SECRET}`;
    expect(redact(line)).not.toContain(SECRET);
    expect(redact("token sk-abcdefghijklmnopqrstuvwx leaked")).toBe("token [REDACTED] leaked");
  });
});
