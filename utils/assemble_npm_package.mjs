import { copyFile, cp, mkdir, readdir } from "node:fs/promises";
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
for (const platform of platforms) {
  const source = join(artifacts, `npm-${platform}`);
  const files = await readdir(join(source, "native"));
  const binary = `vectora_engine.${platform}.node`;
  if (!files.includes(binary)) throw new Error(`Missing ${binary}`);
  await copyFile(join(source, "native", binary), join(native, binary));
  if (platform === platforms[0]) {
    await cp(join(source, "dist"), join(destination, "dist"), { recursive: true });
    for (const name of ["index.js", "index.d.ts"]) {
      await copyFile(join(source, "native", name), join(native, name));
    }
  }
}
