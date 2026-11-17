import { describe, expect, it } from "vitest";
import { checkDependencies, importSpecifiers, type PackageInfo } from "../lib/deps.ts";

const pkgs: PackageInfo[] = [
  { dir: "packages/protocol", name: "@openchums/protocol", dependencies: ["zod"], devDependencies: [] },
  {
    dir: "packages/core",
    name: "@openchums/core",
    dependencies: ["@openchums/protocol"],
    devDependencies: [],
  },
  {
    dir: "packages/runtime",
    name: "@openchums/runtime",
    dependencies: ["@openchums/protocol", "@openchums/core"],
    devDependencies: ["@openchums/testkit"],
  },
  {
    dir: "packages/testkit",
    name: "@openchums/testkit",
    dependencies: ["@openchums/runtime"],
    devDependencies: [],
  },
  {
    dir: "connectors/files",
    name: "@openchums/connector-files",
    dependencies: ["@openchums/runtime"],
    devDependencies: [],
  },
];

const rulesFor = (path: string, content: string) =>
  checkDependencies([{ path, content }], pkgs, ["vitest"]).map((v) => v.rule);

describe("dependency rules (S-006)", () => {
  it("extracts static, re-export, side-effect and dynamic imports but ignores comments", () => {
    const src = `import a from "a";\nimport type { B } from "b";\nexport * from "./c.ts";\nimport "d";\nconst e = await import("e");\n// import x from "commented";\n/* import y from "block"; */`;
    expect(importSpecifiers(src)).toEqual(["a", "b", "./c.ts", "d", "e"]);
  });

  it("accepts the legal shapes", () => {
    expect(
      rulesFor(
        "packages/core/src/task.ts",
        `import { z } from "@openchums/protocol";\nimport { createHash } from "node:crypto";`,
      ),
    ).toEqual([]);
    expect(
      rulesFor(
        "packages/runtime/src/daemon/main.ts",
        `import "../store/db.ts";\nimport "../gateway/server.ts";`,
      ),
    ).toEqual([]);
    expect(
      rulesFor("packages/runtime/src/store/db.ts", `import "../util/log.ts";\nimport "node:sqlite";`),
    ).toEqual([]);
    expect(rulesFor("packages/runtime/src/index.ts", `export * from "./store/index.ts";`)).toEqual([]);
    expect(
      rulesFor("packages/runtime/test/x.test.ts", `import "@openchums/testkit";\nimport "vitest";`),
    ).toEqual([]);
  });

  it("rejects a deliberately illegal dependency: core importing an I/O built-in", () => {
    expect(rulesFor("packages/core/src/bad.ts", `import { readFileSync } from "node:fs";`)).toEqual([
      "core-no-io-builtins",
    ]);
    expect(rulesFor("packages/core/src/bad.ts", `import Database from "node:sqlite";`)).toEqual([
      "core-no-io-builtins",
    ]);
  });

  it("rejects core importing anything but protocol, and ambient time/randomness in core", () => {
    expect(rulesFor("packages/core/src/bad.ts", `import "@openchums/runtime";`)).toContain(
      "core-depends-only-on-protocol",
    );
    expect(rulesFor("packages/core/src/bad.ts", "const t = Date.now();")).toEqual([
      "core-no-ambient-time-or-randomness",
    ]);
    expect(rulesFor("packages/core/src/bad.ts", "const r = Math.random();")).toEqual([
      "core-no-ambient-time-or-randomness",
    ]);
  });

  it("rejects runtime subsystems importing each other outside the composition root", () => {
    expect(rulesFor("packages/runtime/src/gateway/pipeline.ts", `import "../store/db.ts";`)).toEqual([
      "runtime-subsystem-gateway-must-not-import-store",
    ]);
    expect(rulesFor("packages/runtime/src/util/log.ts", `import "../engine/fake.ts";`)).toEqual([
      "runtime-subsystem-util-must-not-import-engine",
    ]);
  });

  it("rejects testkit in src, cross-package relative imports and undeclared packages", () => {
    expect(rulesFor("packages/runtime/src/store/x.ts", `import "@openchums/testkit";`)).toContain(
      "testkit-only-in-tests",
    );
    expect(rulesFor("packages/core/src/x.ts", `import "../../runtime/src/store/db.ts";`)).toEqual([
      "relative-import-escapes-package",
    ]);
    expect(rulesFor("packages/protocol/src/x.ts", `import "left-pad";`)).toEqual([
      "src-imports-only-runtime-dependencies",
    ]);
  });

  it("INV-13: rejects connectors importing runtime or core", () => {
    expect(rulesFor("connectors/files/src/server.ts", `import "@openchums/runtime";`)).toEqual([
      "connectors-must-not-import-runtime-or-core",
    ]);
  });
});
