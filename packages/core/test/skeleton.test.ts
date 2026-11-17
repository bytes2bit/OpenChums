import { PROTOCOL_VERSION } from "@openchums/core";
import { describe, expect, it } from "vitest";

describe("core skeleton", () => {
  it("resolves the protocol package through the workspace", () => {
    expect(PROTOCOL_VERSION).toBe(1);
  });
});
