import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const require = createRequire(resolve(process.cwd(), "package.json"));
const entry = require.resolve("@vectora-ai/engine");
const root = resolve(dirname(entry), "..");
const manifest = JSON.parse(await readFile(join(root, "native", "manifest.json"), "utf8"));
const targets = {
  "linux:x64": "linux-x64-gnu", "linux:arm64": "linux-arm64-gnu",
  "win32:x64": "win32-x64-msvc", "darwin:x64": "darwin-x64", "darwin:arm64": "darwin-arm64",
};
const target = targets[process.platform + ":" + process.arch];
if (manifest.schema_version !== 1 || !target || !manifest.binaries[target]) {
  throw new Error("Unsupported target or invalid native manifest");
}
const binary = manifest.binaries[target];
if (binary.file !== "vectora_engine." + target + ".node") throw new Error("Invalid native manifest path");
const hash = createHash("sha256");
if (binary.package !== "@vectora-ai/engine-" + target) throw new Error("Invalid native package");
const binaryPath = createRequire(entry).resolve(binary.package);
for await (const chunk of createReadStream(binaryPath)) hash.update(chunk);
if (hash.digest("hex") !== binary.sha256) throw new Error("Native addon checksum mismatch");
const engine = await import(pathToFileURL(entry).href);
const native = await import(pathToFileURL(join(root, "native", "index.js")).href);
for (const [name, value] of Object.entries(native)) {
  if (name !== "__napiBindingTarget" && typeof value !== "function") {
    throw new Error("Missing native export: " + name);
  }
}
if (engine.chatContractVersion() !== 1 || engine.validateInstalledSkills({}).length !== 0) {
  throw new Error("Native contract verification failed");
}
