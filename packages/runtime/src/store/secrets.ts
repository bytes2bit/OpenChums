/**
 * Secret store (§4.5, INV-05). Secrets never go to SQLite rows, logs, model context or workspaces.
 *
 * - `keychainSecretStore`: the OS keychain. On Linux, the Secret Service through `secret-tool`; on macOS, the
 *   `security` tool. Secret values travel over stdin, never argv.
 * - `encryptedFileSecretStore`: fallback where no keychain exists. One vault file, AES-256-GCM, key derived with
 *   scrypt from a passphrase supplied at start. The whole vault (names included) is encrypted.
 */

import { execFileSync } from "node:child_process";
import { createCipheriv, createDecipheriv, randomBytes, scryptSync } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import type { SecretStore } from "@openchums/core";
import { registerSecret } from "../util/redact.ts";
import { writeAtomic } from "./files.ts";

const REF = /^[a-z0-9][a-z0-9._:-]{0,200}$/;
const checkRef = (ref: string) => {
  if (!REF.test(ref)) throw new RangeError(`invalid secret ref ${JSON.stringify(ref)}`);
};

// ── Encrypted file ────────────────────────────────────────────────────────────────────────────────

interface VaultFile {
  v: 1;
  kdf: { alg: "scrypt"; salt: string; N: number; r: number; p: number };
  iv: string;
  tag: string;
  ct: string;
}

const KDF = { N: 2 ** 15, r: 8, p: 1 };

export function encryptedFileSecretStore(dir: string, passphrase: string): SecretStore {
  if (passphrase.length < 12)
    throw new RangeError("the secret-store passphrase must be at least 12 characters");
  const path = join(dir, "vault.json");
  let salt: Buffer;
  let entries: Record<string, string>;
  if (existsSync(path)) {
    const file = JSON.parse(readFileSync(path, "utf8")) as VaultFile;
    salt = Buffer.from(file.kdf.salt, "base64");
    const key = scryptSync(passphrase, salt, 32, {
      N: file.kdf.N,
      r: file.kdf.r,
      p: file.kdf.p,
      maxmem: 64 * 1024 * 1024,
    });
    const d = createDecipheriv("aes-256-gcm", key, Buffer.from(file.iv, "base64"));
    d.setAuthTag(Buffer.from(file.tag, "base64"));
    try {
      entries = JSON.parse(
        Buffer.concat([d.update(Buffer.from(file.ct, "base64")), d.final()]).toString("utf8"),
      );
    } catch {
      throw new Error("cannot open the secret vault: wrong passphrase or corrupted file");
    }
  } else {
    salt = randomBytes(16);
    entries = {};
  }
  const key = scryptSync(passphrase, salt, 32, { ...KDF, maxmem: 64 * 1024 * 1024 });
  for (const v of Object.values(entries)) registerSecret(Buffer.from(v, "base64"));

  const save = () => {
    const iv = randomBytes(12);
    const c = createCipheriv("aes-256-gcm", key, iv);
    const ct = Buffer.concat([c.update(JSON.stringify(entries), "utf8"), c.final()]);
    const file: VaultFile = {
      v: 1,
      kdf: { alg: "scrypt", salt: salt.toString("base64"), ...KDF },
      iv: iv.toString("base64"),
      tag: c.getAuthTag().toString("base64"),
      ct: ct.toString("base64"),
    };
    writeAtomic(path, Buffer.from(JSON.stringify(file)), { mode: 0o600 });
  };

  return {
    set: (ref, value) => {
      checkRef(ref);
      registerSecret(value);
      entries[ref] = Buffer.from(value).toString("base64");
      save();
    },
    get: (ref) => {
      checkRef(ref);
      const v = entries[ref];
      return v === undefined ? undefined : new Uint8Array(Buffer.from(v, "base64"));
    },
    delete: (ref) => {
      checkRef(ref);
      if (ref in entries) {
        delete entries[ref];
        save();
      }
    },
    has: (ref) => ref in entries,
  };
}

// ── OS keychain ───────────────────────────────────────────────────────────────────────────────────

export type CommandRunner = (
  cmd: string,
  args: readonly string[],
  input?: string,
) => { status: number; stdout: string };

export const runCommand: CommandRunner = (cmd, args, input) => {
  try {
    const stdout = execFileSync(cmd, args, {
      input,
      encoding: "utf8",
      stdio: ["pipe", "pipe", "pipe"],
      timeout: 10_000,
    });
    return { status: 0, stdout };
  } catch (e) {
    const err = e as { status?: number; stdout?: string };
    return { status: err.status ?? 1, stdout: err.stdout ?? "" };
  }
};

/** Secret values are base64-encoded so arbitrary bytes survive the text-only keychain interfaces. */
export function keychainSecretStore(
  installationId: string,
  run: CommandRunner = runCommand,
  platform = process.platform,
): SecretStore {
  const service = `openchums:${installationId}`;
  const linux = {
    set: (ref: string, b64: string) =>
      run("secret-tool", ["store", "--label", `OpenChums ${ref}`, "service", service, "ref", ref], b64),
    get: (ref: string) => run("secret-tool", ["lookup", "service", service, "ref", ref]),
    del: (ref: string) => run("secret-tool", ["clear", "service", service, "ref", ref]),
  };
  const mac = {
    // `security -w` reads the password from stdin only when it is the last argument and no value follows.
    set: (ref: string, b64: string) =>
      run("security", ["add-generic-password", "-U", "-s", service, "-a", ref, "-w"], `${b64}\n${b64}\n`),
    get: (ref: string) => run("security", ["find-generic-password", "-s", service, "-a", ref, "-w"]),
    del: (ref: string) => run("security", ["delete-generic-password", "-s", service, "-a", ref]),
  };
  const os = platform === "darwin" ? mac : linux;
  const get = (ref: string): Uint8Array | undefined => {
    checkRef(ref);
    const r = os.get(ref);
    if (r.status !== 0 || r.stdout.trim() === "") return undefined;
    const bytes = new Uint8Array(Buffer.from(r.stdout.trim(), "base64"));
    registerSecret(bytes);
    return bytes;
  };
  return {
    set: (ref, value) => {
      checkRef(ref);
      registerSecret(value);
      const r = os.set(ref, Buffer.from(value).toString("base64"));
      if (r.status !== 0) throw new Error(`the OS keychain refused to store ${ref}`);
    },
    get,
    delete: (ref) => {
      checkRef(ref);
      os.del(ref);
    },
    has: (ref) => get(ref) !== undefined,
  };
}

/** Whether a usable keychain tool exists on this machine (it may still be locked). */
export function keychainAvailable(run: CommandRunner = runCommand, platform = process.platform): boolean {
  const probe = platform === "darwin" ? run("security", ["help"]) : run("secret-tool", ["--version"]);
  return probe.status === 0 || probe.stdout.length > 0;
}
