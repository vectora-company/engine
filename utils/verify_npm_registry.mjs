import { createServer } from "node:http";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawn } from "node:child_process";

// Exercise publishing and installing the host package using a disposable registry.
const packageDir = resolve(process.argv[2] ?? "bindings/typescript");
const manifest = JSON.parse(await readFile(join(packageDir, "package.json"), "utf8"));
const targets = {
  "linux:x64": "linux-x64-gnu", "linux:arm64": "linux-arm64-gnu",
  "win32:x64": "win32-x64-msvc", "darwin:x64": "darwin-x64", "darwin:arm64": "darwin-arm64",
};
const target = targets[process.platform + ":" + process.arch];
if (!target) throw new Error("Unsupported verification host");
const platformDir = join(packageDir, "platforms", target);
const platformManifest = JSON.parse(await readFile(join(platformDir, "package.json"), "utf8"));
const temp = await mkdtemp(join(tmpdir(), "engine-npm-registry-"));
const published = new Map();
const archives = new Map();
let registry;
const server = createServer(async (req, res) => {
  try {
    const path = decodeURIComponent(new URL(req.url, registry).pathname);
    const name = path.slice(1);
    if (req.method === "PUT" && [manifest.name, platformManifest.name].includes(name)) {
      if (req.headers.authorization !== "Bearer local-test" || published.has(name)) {
        res.writeHead(401).end();
        return;
      }
      const chunks = [];
      let size = 0;
      for await (const chunk of req) {
        size += chunk.length;
        if (size > 512 * 1024 * 1024) throw new Error("package too large");
        chunks.push(chunk);
      }
      const body = JSON.parse(Buffer.concat(chunks).toString());
      const attachment = Object.values(body._attachments ?? {})[0];
      if (!attachment || !body.versions?.[manifest.version]) {
        res.writeHead(400).end();
        return;
      }
      const tarPath = "/tarballs/" + name.split("/").pop() + ".tgz";
      archives.set(tarPath, Buffer.from(attachment.data, "base64"));
      delete body._attachments;
      body.versions[manifest.version].dist.tarball = registry + tarPath;
      published.set(name, body);
      res.writeHead(201, { "content-type": "application/json" }).end('{"ok":true}');
    } else if (req.method === "GET" && archives.has(path)) {
      res.writeHead(200, { "content-type": "application/octet-stream" }).end(archives.get(path));
    } else if (req.method === "GET" && published.has(name)) {
      res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(published.get(name)));
    } else res.writeHead(404).end();
  } catch {
    if (!res.headersSent) res.writeHead(400);
    res.end();
  }
});

function run(command, args, cwd, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd, env, stdio: "inherit" });
    child.on("error", reject);
    child.on("exit", (code) => code === 0 ? resolve() : reject(new Error(command + " exited " + code)));
  });
}

try {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  registry = "http://127.0.0.1:" + server.address().port;
  const config = join(temp, "npmrc");
  await writeFile(config, "registry=" + registry + "/\n@vectora:registry=" + registry +
    "/\n//127.0.0.1:" + server.address().port + "/:_authToken=local-test\n");
  const env = { ...process.env, npm_config_userconfig: config, npm_config_registry: registry, npm_config_cache: join(temp, "cache") };
  const npm = process.platform === "win32" ? "npm.cmd" : "npm";
  for (const dir of [platformDir, packageDir]) {
    await run(npm, ["publish", dir, "--registry", registry, "--ignore-scripts", "--access", "public"], temp, env);
  }
  if (published.size !== 2) throw new Error("registry did not receive both packages");
  await run(npm, ["install", "--omit=optional", "--ignore-scripts", "--no-audit", "--no-fund",
    manifest.name + "@" + manifest.version, platformManifest.name + "@" + manifest.version], temp, env);
  await run(process.execPath, ["--input-type=module", "-e",
    'const engine = await import("@vectora-ai/engine"); if (engine.chatContractVersion() !== 1 || !Array.isArray(engine.validateInstalledSkills({}))) throw Error("invalid native contract")'
  ], temp, env);
} finally {
  server.close();
  await rm(temp, { recursive: true, force: true });
}
