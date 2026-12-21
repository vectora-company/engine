import assert from "node:assert/strict";
import test from "node:test";
import { artifact, checksums } from "./install_protoc.mjs";

test("selects only pinned protoc artifacts", () => {
  for (const [os, arch] of [["linux", "x64"], ["linux", "arm64"], ["darwin", "x64"], ["darwin", "arm64"], ["win32", "x64"]]) {
    assert.match(checksums[artifact(os, arch)], /^[a-f0-9]{64}$/);
  }
  assert.throws(() => artifact("win32", "arm64"));
});
