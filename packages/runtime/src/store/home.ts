/**
 * The installation home (§4.5): one directory holds everything. Backup and migration are stop–copy–start.
 *
 *   $OPENCHUMS_HOME/
 *     config.toml  openchums.db  engine/harness/  connectors/  secrets/
 *     chums/<chum_id>/{profile.md, skills/, workspace/, artifacts/, archive/sessions/}
 */
import { chmodSync, existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { ChumId } from "@openchums/protocol";

export interface HomeLayout {
  readonly root: string;
  readonly config: string;
  readonly database: string;
  readonly engineState: string;
  readonly connectors: string;
  readonly secrets: string;
  readonly chums: string;
}

export function homeLayout(root: string): HomeLayout {
  return {
    root,
    config: join(root, "config.toml"),
    database: join(root, "openchums.db"),
    engineState: join(root, "engine", "harness"),
    connectors: join(root, "connectors"),
    secrets: join(root, "secrets"),
    chums: join(root, "chums"),
  };
}

export interface ChumLayout {
  readonly root: string;
  readonly profile: string;
  readonly skills: string;
  readonly workspace: string;
  readonly artifacts: string;
  readonly archive: string;
}

export function chumLayout(home: HomeLayout, chumId: ChumId): ChumLayout {
  const root = join(home.chums, chumId);
  return {
    root,
    profile: join(root, "profile.md"),
    skills: join(root, "skills"),
    workspace: join(root, "workspace"),
    artifacts: join(root, "artifacts"),
    archive: join(root, "archive", "sessions"),
  };
}

export const DEFAULT_CONFIG_TOML = `# OpenChums runtime configuration.
# Secrets never go here; they live in the secret store.

[runtime]
# Loopback only by default (D-07). Remote access goes through your own TLS proxy or private network.
listen = "127.0.0.1:4317"
log_level = "info"

[models]
# Base model role (D-34). Specialists escalate from it; Astra is never used.
base = "gpt-luna-6"
specialist_code = "gpt-6.1-terra"
specialist_analysis = "gpt-6.1-sol"
`;

const mkdirPrivate = (p: string) => {
  mkdirSync(p, { recursive: true, mode: 0o700 });
  chmodSync(p, 0o700);
};

/** Creates a missing home (private permissions) and a default config; never overwrites existing files. */
export function initHome(root: string): HomeLayout {
  const home = homeLayout(root);
  for (const dir of [home.root, home.engineState, home.connectors, home.secrets, home.chums])
    mkdirPrivate(dir);
  if (!existsSync(home.config)) writeFileSync(home.config, DEFAULT_CONFIG_TOML, { mode: 0o600 });
  return home;
}

export function initChumDirs(home: HomeLayout, chumId: ChumId): ChumLayout {
  const c = chumLayout(home, chumId);
  for (const dir of [c.root, c.skills, c.workspace, c.artifacts, c.archive]) mkdirPrivate(dir);
  return c;
}
