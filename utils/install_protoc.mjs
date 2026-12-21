// Install the pinned official Maven Central protoc binary without GitHub API calls.
import { createHash } from "node:crypto";
import { chmod, mkdtemp, writeFile, appendFile } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { pathToFileURL } from "node:url";

export const version = "4.36.2";
export const checksums = {
  "linux-x86_64": "f6ee22d65361338459208da8bff801c9ca689741cba9187b34990dd45198f864",
  "linux-aarch_64": "cb89a125fd3d6c1ee86ee65a2bcbd7c3ac7c3fab1a806e0c466f162882053cb7",
  "osx-x86_64": "56ba0f583d8761975d177670a3375564fd2bf5a7d96182a9d0c3b818a893c0ff",
  "osx-aarch_64": "765ccb18be73e565bfc3e2ad94e85039ca28f928b3e62b487e51b7b8fdf1dcfb",
  "windows-x86_64": "5a1b5350308309c9729ce4484a798981f281c10909144c4bdefd6a37688e4b1f",
};

export function artifact(platform, arch) {
  const os = { linux: "linux", darwin: "osx", win32: "windows" }[platform];
  const cpu = { x64: "x86_64", arm64: "aarch_64" }[arch];
  const name = `${os}-${cpu}`;
  if (!Object.hasOwn(checksums, name)) throw new Error(`Plataforma sem protoc fixado: ${platform}/${arch}`);
  return name;
}

export async function install() {
  const name = artifact(process.platform, process.arch);
  const url = `https://repo.maven.apache.org/maven2/com/google/protobuf/protoc/${version}/protoc-${version}-${name}.exe`;
  let bytes;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const response = await fetch(url, { signal: AbortSignal.timeout(120_000) });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      bytes = Buffer.from(await response.arrayBuffer());
      break;
    } catch (error) {
      if (attempt === 2) throw error;
      await new Promise((resolve) => setTimeout(resolve, 1000 * (attempt + 1)));
    }
  }
  if (createHash("sha256").update(bytes).digest("hex") !== checksums[name]) {
    throw new Error("SHA-256 do protoc divergente");
  }
  const dir = await mkdtemp(join(process.env.RUNNER_TEMP || tmpdir(), "engine-protoc-"));
  const binary = join(dir, process.platform === "win32" ? "protoc.exe" : "protoc");
  await writeFile(binary, bytes);
  await chmod(binary, 0o755);
  if (process.env.GITHUB_PATH) await appendFile(process.env.GITHUB_PATH, dir + "\n");
  process.stdout.write(dir + "\n");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await install();
