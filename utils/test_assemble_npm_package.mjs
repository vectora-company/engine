import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const platforms = ["linux-x64-gnu", "linux-arm64-gnu", "win32-x64-msvc", "darwin-x64", "darwin-arm64"];
async function fixture(root) {
  const destination = join(root, "package");
  await mkdir(destination);
  await writeFile(join(destination, "package.json"), '{"name":"@vectora-ai/engine","version":"1.2.3"}');
  for (const target of platforms) {
    const dir = join(root, "artifacts", "npm-" + target);
    await mkdir(join(dir, "native"), { recursive: true });
    await writeFile(join(dir, "native", "vectora_engine." + target + ".node"), target);
    await writeFile(join(dir, "native", "index.js"), "export { chatContractVersion }\nexport const __napiBindingTarget = target\n");
    await writeFile(join(dir, "native", "index.d.ts"), "export declare function chatContractVersion(): number;\n");
    if (target === platforms[0]) {
      await mkdir(join(dir, "dist"));
      await writeFile(join(dir, "dist", "index.js"), "");
    }
  }
  return destination;
}

test("assembled loader selects each supported native target and verifies manifest", async () => {
  const root = await mkdtemp(join(tmpdir(), "engine-assembly-"));
  try {
    const destination = await fixture(root);
    const result = spawnSync(process.execPath, [resolve("utils/assemble_npm_package.mjs"), join(root, "artifacts"), destination], { encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    const loader = (await readFile(join(destination, "native/index.js"), "utf8"))
      .replace('import { createRequire } from "node:module";', "")
      .replaceAll("export const ", "const ")
      .replaceAll("import.meta.url", '"fixture"');
    const cases = [["linux", "x64"], ["linux", "arm64"], ["win32", "x64"], ["darwin", "x64"], ["darwin", "arm64"]];
    for (const [index, [platform, arch]] of cases.entries()) {
      const selected = runInNewContext(loader + "\n({target, binding})", {
        process: { platform, arch, report: { getReport: () => ({ header: { glibcVersionRuntime: "2" } }) } },
        createRequire: () => (path) => ({ path, chatContractVersion: () => 1 }),
      });
      assert.equal(selected.target, platforms[index]);
      assert.equal(selected.binding.path, "@vectora-ai/engine-" + platforms[index]);
    }
    assert.throws(() => runInNewContext(loader, {
      process: { platform: "linux", arch: "x64", report: { getReport: () => ({ header: {} }) } },
      createRequire: () => () => ({}),
    }), /Unsupported/);
    const manifest = JSON.parse(await readFile(join(destination, "native/manifest.json"), "utf8"));
    assert.equal(manifest.package_version, "1.2.3");
    for (const target of platforms) {
      const platform = JSON.parse(await readFile(join(destination, "platforms", target, "package.json"), "utf8"));
      assert.equal(platform.name, "@vectora-ai/engine-" + target);
      assert.equal(manifest.binaries[target].package, platform.name);
      assert.equal(manifest.binaries[target].sha256, createHash("sha256").update(target).digest("hex"));
    }
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("assembly rejects incompatible native exports", async () => {
  const root = await mkdtemp(join(tmpdir(), "engine-assembly-"));
  try {
    const destination = await fixture(root);
    await writeFile(join(root, "artifacts", "npm-darwin-arm64", "native", "index.js"), "export const other = binding.other;\n");
    const result = spawnSync(process.execPath, [resolve("utils/assemble_npm_package.mjs"), join(root, "artifacts"), destination], { encoding: "utf8" });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /Native exports differ/);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
