import { copyFile, cp, mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import { createReadStream } from "node:fs";
import { createHash } from "node:crypto";
import { join } from "node:path";

const [artifacts, destination] = process.argv.slice(2);
if (!artifacts || !destination) throw new Error("Expected artifacts and package paths");

const platforms = [
  "linux-x64-gnu",
  "linux-arm64-gnu",
  "win32-x64-msvc",
  "darwin-x64",
  "darwin-arm64",
];
const native = join(destination, "native");
await mkdir(native, { recursive: true });
let exports;
const binaries = {};
for (const platform of platforms) {
  const source = join(artifacts, `npm-${platform}`);
  const files = await readdir(join(source, "native"));
  const binary = `vectora_engine.${platform}.node`;
  if (!files.includes(binary)) throw new Error(`Missing ${binary}`);
  const loader = await readFile(join(source, "native", "index.js"), "utf8");
  // N-API-RS emits either named exports or const assignments depending on
  // its version. The loader itself is generated for the build host.
  const names = [
    ...[...loader.matchAll(/^export const ([A-Za-z_$][\w$]*)\s*=/gm)].map((match) => match[1]),
    ...[...loader.matchAll(/^export\s*\{\s*([A-Za-z_$][\w$]*)\s*\}\s*;?\s*$/gm)].map((match) => match[1]),
  ].filter((name) => name !== "__napiBindingTarget").sort();
  if (!names.length || new Set(names).size !== names.length) throw new Error(`Invalid exports for ${platform}`);
  if (exports && names.join("\n") !== exports.join("\n")) throw new Error(`Native exports differ on ${platform}`);
  exports = names;
  await copyFile(join(source, "native", binary), join(native, binary));
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(join(native, binary))) hash.update(chunk);
  binaries[platform] = { file: binary, sha256: hash.digest("hex") };
  if (platform === platforms[0]) {
    await cp(join(source, "dist"), join(destination, "dist"), { recursive: true });
    await copyFile(join(source, "native", "index.d.ts"), join(native, "index.d.ts"));
  }
}

// N-API's generated loader can be specific to the build host. Resolve the
// installed platform at runtime instead of copying one platform's loader.
const loader = `import { createRequire } from "node:module";
const targets = {
  "linux:x64": "linux-x64-gnu",
  "linux:arm64": "linux-arm64-gnu",
  "win32:x64": "win32-x64-msvc",
  "darwin:x64": "darwin-x64",
  "darwin:arm64": "darwin-arm64",
};
const target = targets[process.platform + ":" + process.arch];
if (!target || (process.platform === "linux" && !process.report?.getReport().header.glibcVersionRuntime)) {
  throw new Error("Unsupported Vectora Engine platform: " + process.platform + "/" + process.arch);
}
const binding = createRequire(import.meta.url)("./vectora_engine." + target + ".node");
`;
await writeFile(join(native, "index.js"), loader + 'export const __napiBindingTarget = "native";\n' + exports.map((name) =>
  `export const ${name} = binding.${name};\n`).join(""));
const manifest = JSON.parse(await readFile(join(destination, "package.json"), "utf8"));
await writeFile(join(native, "manifest.json"), JSON.stringify({
  schema_version: 1, package_version: manifest.version, binaries,
}, null, 2) + "\n");
