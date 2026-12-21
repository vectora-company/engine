// Install the pinned official Maven Central protoc binary without GitHub API calls.
import { createHash } from "node:crypto";
import { chmod, mkdtemp, mkdir, writeFile, appendFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { inflateRawSync } from "node:zlib";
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

async function download(url, expected) {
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
  if (createHash("sha256").update(bytes).digest("hex") !== expected) {
    throw new Error("SHA-256 do artefato protobuf divergente");
  }
  return bytes;
}

// The official Java artifact contains the standard .proto include files.
// Read only those entries from the verified ZIP central directory.
export async function extractIncludes(zip, directory) {
  let end = -1;
  for (let i = zip.length - 22; i >= Math.max(0, zip.length - 65557); i--) {
    if (zip.readUInt32LE(i) === 0x06054b50) { end = i; break; }
  }
  if (end < 0) throw new Error("Arquivo protobuf inválido");
  const count = zip.readUInt16LE(end + 10);
  let offset = zip.readUInt32LE(end + 16);
  let extracted = 0;
  for (let i = 0; i < count; i++) {
    if (zip.readUInt32LE(offset) !== 0x02014b50) throw new Error("Diretório ZIP inválido");
    const method = zip.readUInt16LE(offset + 10);
    const size = zip.readUInt32LE(offset + 20);
    const expanded = zip.readUInt32LE(offset + 24);
    const nameLength = zip.readUInt16LE(offset + 28);
    const extraLength = zip.readUInt16LE(offset + 30);
    const commentLength = zip.readUInt16LE(offset + 32);
    const local = zip.readUInt32LE(offset + 42);
    const name = zip.subarray(offset + 46, offset + 46 + nameLength).toString("utf8");
    offset += 46 + nameLength + extraLength + commentLength;
    if (!/^google\/protobuf\/(?:[a-z_]+\/)*[a-z_]+\.proto$/.test(name)) continue;
    if (zip.readUInt32LE(local) !== 0x04034b50 || expanded > 2_000_000) throw new Error("Entrada ZIP inválida");
    const start = local + 30 + zip.readUInt16LE(local + 26) + zip.readUInt16LE(local + 28);
    const compressed = zip.subarray(start, start + size);
    const content = method === 0 ? compressed : method === 8 ? inflateRawSync(compressed, { maxOutputLength: 2_000_000 }) : null;
    if (!content || content.length !== expanded) throw new Error("Conteúdo ZIP inválido");
    const path = join(directory, name);
    await mkdir(dirname(path), { recursive: true });
    await writeFile(path, content);
    extracted++;
  }
  if (!extracted) throw new Error("Includes protobuf ausentes");
}

export async function install() {
  const name = artifact(process.platform, process.arch);
  const base = "https://repo.maven.apache.org/maven2/com/google/protobuf";
  const bytes = await download(`${base}/protoc/${version}/protoc-${version}-${name}.exe`, checksums[name]);
  const includes = await download(`${base}/protobuf-java/${version}/protobuf-java-${version}.jar`,
    "0773e72eaf375e1285df330575bfec5bda5da674d544d0e142a17f89c8f754da");
  const dir = await mkdtemp(join(process.env.RUNNER_TEMP || tmpdir(), "engine-protoc-"));
  const binary = join(dir, process.platform === "win32" ? "protoc.exe" : "protoc");
  const include = join(dir, "include");
  await writeFile(binary, bytes);
  await chmod(binary, 0o755);
  await extractIncludes(includes, include);
  if (process.env.GITHUB_PATH) await appendFile(process.env.GITHUB_PATH, dir + "\n");
  if (process.env.GITHUB_ENV) await appendFile(process.env.GITHUB_ENV, `PROTOC_INCLUDE=${include}\n`);
  process.stdout.write(dir + "\n");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await install();
