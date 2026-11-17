/**
 * Skill store (§9.1) and artifact store. Both are content-addressed and immutable.
 *
 * Skills: files live at `chums/<id>/skills/<name>/<version>/`, written once into a fresh directory and then made
 * read-only. The content hash covers every file and the immutable metadata (description, inputs, outputs, checks,
 * needed tools). Status and status history are mutable lifecycle state and live in the database row only.
 *
 * Artifacts: bytes live at `chums/<id>/artifacts/<sha256>`; storing identical bytes again is a no-op.
 * Every read verifies the hash.
 */
import { existsSync, mkdirSync, readdirSync, renameSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { type ArtifactStore, hashCanonical, type SkillStore } from "@openchums/core";
import { Artifact, type ChumId, type Sha256, type SkillMeta, SkillVersion } from "@openchums/protocol";
import type { Database } from "./db.ts";
import { freeze, readVerified, safeRelativePath, sha256, writeAtomic } from "./files.ts";
import { chumLayout, type HomeLayout } from "./home.ts";
import { decode, encode } from "./json.ts";

export function skillContentHash(meta: SkillMeta, files: ReadonlyMap<string, Uint8Array>): Sha256 {
  const manifest = [...files.entries()]
    .map(([p, b]) => ({ path: safeRelativePath(p), sha256: sha256(b) }))
    .sort((a, b) => (a.path < b.path ? -1 : 1));
  const { description, inputs, outputs, checks, neededTools } = meta;
  return hashCanonical({
    v: 1,
    files: manifest,
    meta: { description, inputs, outputs, checks, neededTools },
  });
}

type SkillRow = { data: string; files: string };

export function skillStore(db: Database, home: HomeLayout): SkillStore {
  const ins = db.raw.prepare(
    "INSERT INTO skill_versions (chum_id, name, version, content_hash, status, files, data) VALUES (?, ?, ?, ?, ?, ?, ?)",
  );
  const one = db.raw.prepare(
    "SELECT data, files FROM skill_versions WHERE chum_id = ? AND name = ? AND version = ?",
  );
  const listAll = db.raw.prepare(
    "SELECT data, files FROM skill_versions WHERE chum_id = ? ORDER BY name, version",
  );
  const listName = db.raw.prepare(
    "SELECT data, files FROM skill_versions WHERE chum_id = ? AND name = ? ORDER BY version",
  );
  const setStatus = db.raw.prepare(
    "UPDATE skill_versions SET status = ?, data = ? WHERE chum_id = ? AND name = ? AND version = ? AND content_hash = ?",
  );
  const dirOf = (chumId: ChumId, name: string, version: number) =>
    join(chumLayout(home, chumId).skills, name, String(version));

  return {
    put: (skill, files) => {
      const v = SkillVersion.parse(skill);
      if (!files.has("SKILL.md")) throw new RangeError("a skill version needs SKILL.md");
      const hash = skillContentHash(v.meta, files);
      if (hash !== v.contentHash)
        throw new RangeError(`content hash mismatch: declared ${v.contentHash}, computed ${hash}`);
      const dir = dirOf(v.chumId, v.name, v.version);
      if (existsSync(dir))
        throw new Error(`skill ${v.name}@${v.version} already exists; versions are immutable`);
      const manifest = [...files.entries()]
        .map(([p, b]) => ({ path: safeRelativePath(p), sha256: sha256(b) }))
        .sort((a, b) => (a.path < b.path ? -1 : 1));
      const staging = `${dir}.staging`;
      rmSync(staging, { recursive: true, force: true });
      const written: string[] = [];
      const dirs = new Set<string>([staging]);
      for (const [p, bytes] of files) {
        const target = join(staging, safeRelativePath(p));
        writeAtomic(target, bytes, { exclusive: true });
        written.push(target);
        for (let d = dirname(target); d.startsWith(staging); d = dirname(d)) dirs.add(d);
      }
      writeAtomic(
        join(staging, "skill.meta.json"),
        Buffer.from(`${JSON.stringify({ ...v.meta, statusHistory: undefined }, null, 2)}\n`),
        { exclusive: true },
      );
      db.transaction(() => {
        ins.run(v.chumId, v.name, v.version, v.contentHash, v.status, JSON.stringify(manifest), encode(v));
        mkdirSync(dirname(dir), { recursive: true, mode: 0o700 });
        renameSync(staging, dir);
      });
      freeze(
        [...written.map((w) => w.replace(staging, dir)), join(dir, "skill.meta.json")],
        [...dirs].map((d) => d.replace(staging, dir)),
      );
    },
    get: (chumId, name, version) => {
      const r = one.get(chumId, name, version) as SkillRow | undefined;
      return r && decode(SkillVersion, r.data, `skill ${name}@${version}`);
    },
    list: (chumId, name) =>
      ((name ? listName.all(chumId, name) : listAll.all(chumId)) as SkillRow[]).map((r) =>
        decode(SkillVersion, r.data, "skill"),
      ),
    updateStatus: (skill) => {
      const v = SkillVersion.parse(skill);
      if (setStatus.run(v.status, encode(v), v.chumId, v.name, v.version, v.contentHash).changes !== 1) {
        throw new Error(
          `skill ${v.name}@${v.version} not found or its content differs; only status may change`,
        );
      }
    },
    readFile: (chumId, name, version, path) => {
      const r = one.get(chumId, name, version) as SkillRow | undefined;
      if (!r) throw new Error(`skill ${name}@${version} not found`);
      const rel = safeRelativePath(path);
      const entry = (JSON.parse(r.files) as { path: string; sha256: string }[]).find((f) => f.path === rel);
      if (!entry) throw new Error(`skill ${name}@${version} has no file ${rel}`);
      return readVerified(
        join(dirOf(chumId, name, version), rel),
        entry.sha256,
        `skill ${name}@${version}/${rel}`,
      );
    },
  };
}

export function artifactStore(db: Database, home: HomeLayout): ArtifactStore {
  const ins = db.raw.prepare(
    "INSERT INTO artifacts (chum_id, sha256, media_type, size, created_at, data) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (chum_id, sha256) DO NOTHING",
  );
  const one = db.raw.prepare("SELECT data FROM artifacts WHERE chum_id = ? AND sha256 = ?");
  const pathOf = (chumId: ChumId, hash: string) => join(chumLayout(home, chumId).artifacts, hash);
  return {
    put: (chumId, bytes, meta) => {
      const hash = sha256(bytes) as Sha256;
      const existing = one.get(chumId, hash) as { data: string } | undefined;
      if (existing) return decode(Artifact, existing.data, `artifact ${hash}`);
      const artifact = Artifact.parse({ ...meta, sha256: hash, chumId, size: bytes.byteLength });
      writeAtomic(pathOf(chumId, hash), bytes, { exclusive: true, mode: 0o400 });
      ins.run(chumId, hash, artifact.mediaType, artifact.size, artifact.createdAt, encode(artifact));
      return artifact;
    },
    get: (chumId, hash) => {
      const r = one.get(chumId, hash) as { data: string } | undefined;
      if (!r) return undefined;
      const artifact = decode(Artifact, r.data, `artifact ${hash}`);
      return { artifact, bytes: readVerified(pathOf(chumId, hash), hash, `artifact ${hash}`) };
    },
  };
}

/** For tests and `doctor`: every file under a skill version directory. */
export function listSkillFiles(home: HomeLayout, chumId: ChumId, name: string, version: number): string[] {
  const root = join(chumLayout(home, chumId).skills, name, String(version));
  const out: string[] = [];
  const walk = (d: string, rel: string) => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      if (e.isDirectory()) walk(join(d, e.name), `${rel}${e.name}/`);
      else out.push(`${rel}${e.name}`);
    }
  };
  walk(root, "");
  return out.sort();
}
