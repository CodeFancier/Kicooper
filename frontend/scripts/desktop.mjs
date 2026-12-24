import { execFileSync, execSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const frontend = resolve(import.meta.dirname, "..");

// Include relative names so renames and removals invalidate a build, even after a Git checkout.
function fingerprint(root, paths, context = []) {
  const hash = createHash("sha256").update(JSON.stringify(context));
  function visit(name) {
    const file = join(root, name);
    const stat = statSync(file, { throwIfNoEntry: false });
    if (!stat) return;
    if (stat.isDirectory()) {
      for (const entry of readdirSync(file).sort()) visit(join(name, entry));
    } else {
      hash.update(JSON.stringify([name, stat.size])).update(readFileSync(file));
    }
  }
  paths.forEach(visit);
  return hash.digest("hex");
}

function environment(pattern) {
  return Object.keys(process.env).filter(name => pattern.test(name)).sort()
    .map(name => [name, process.env[name]]);
}

// Store only digests outside dist. Never publish a cache entry for a failed command.
function step(root, name, inputs, output, run) {
  const cache = join(root, "node_modules", ".cache");
  const stamp = join(cache, "kicooper-" + name);
  const saved = existsSync(stamp) && readFileSync(stamp, "utf8");
  if (saved && saved.startsWith(inputs) && saved === inputs + output()) {
    console.log(`Reusing ${name}.`);
    return;
  }
  run();
  const result = output();
  if (!result) throw new Error(`Missing ${name} after build.`);
  mkdirSync(cache, { recursive: true });
  writeFileSync(stamp, inputs + result);
}

function frontendInputs(root) {
  const files = readdirSync(root, { withFileTypes: true }).filter(f => f.isFile()).map(f => f.name);
  return fingerprint(root, [...files, "src", "public", "scripts"], [
    process.version, environment(/^(VITE_|NODE_ENV$|TAURI_ENV_)/),
  ]);
}

function assets(root) {
  return existsSync(join(root, "dist/index.html")) && fingerprint(root, ["dist"]);
}

// Invoked by Tauri's beforeBuildCommand, including when building directly with the CLI.
export function buildFrontend(root, run) {
  step(root, "frontend", frontendInputs(root), () => assets(root), () => run("npm run build"));
}

function install(root, platform, run) {
  const deps = fingerprint(root, ["package.json", "package-lock.json", ".npmrc"],
    [process.version, platform, process.arch]);
  const { dependencies, devDependencies } = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
  const required = Object.keys({ ...dependencies, ...devDependencies }).map(name => join(name, "package.json"));
  for (const bin of ["tauri", "tsc", "vite"]) {
    required.push(join(".bin", platform === "win32" ? bin + ".cmd" : bin));
  }
  const installed = () => required.every(name => existsSync(join(root, "node_modules", name)))
    && fingerprint(root, ["node_modules/.package-lock.json"]);
  step(root, "dependencies", deps, installed, () => run("npm ci --include=dev"));
}

export function buildDesktop(root, platform, run, rustVersion) {
  const mac = platform === "darwin";
  if (!mac && platform !== "win32") throw new Error("Use Windows or macOS to build the desktop app.");
  const compiler = rustVersion();
  install(root, platform, run);

  const release = resolve(root, "src-tauri", process.env.CARGO_TARGET_DIR || "target", "release");
  const name = mac ? "bundle/macos/Kicooper.app" : "kicooper-desktop.exe";
  const app = join(release, name);
  const native = readdirSync(join(root, "src-tauri")).filter(name => name !== "target" && name !== "gen");
  const inputs = fingerprint(root, [
    "../src", "../Cargo.toml", "../Cargo.lock", "../.cargo", ".cargo",
    "../LICENSE", "../kiro-extension/package.js", "../kiro-extension/package.json",
    "../kiro-extension/README.md", "../kiro-extension/extension.js",
    "../kiro-extension/bridge.js", "../kiro-extension/transcript.js",
    ...native.map(name => join("src-tauri", name)),
  ], [frontendInputs(root), platform, compiler, environment(/^(RUST|CARGO_|TAURI_|MACOSX_|SDKROOT$)/)]);
  const output = () => {
    if (mac) {
      const bin = join(app, "Contents/MacOS");
      if (!existsSync(join(app, "Contents/Info.plist")) || !existsSync(bin) || !readdirSync(bin).length) return;
    } else if (!statSync(app, { throwIfNoEntry: false })?.isFile()) return;
    const dist = assets(root);
    return dist && dist + fingerprint(release, [name]);
  };
  step(root, "desktop app", inputs, output, () => {
    if (mac) run("npm run tauri -- build --bundles app", { APPLE_SIGNING_IDENTITY: "-" });
    else run("npm run tauri -- build --no-bundle");
  });
  console.log(`Open ${app}`);
}

if (import.meta.main ?? process.argv[1] === import.meta.filename) {
  const run = (command, env = {}) => {
    console.log(command);
    execSync(command, { cwd: frontend, stdio: "inherit", env: { ...process.env, ...env } });
  };
  try {
    if (process.argv[2] === "--frontend") buildFrontend(frontend, run);
    else buildDesktop(frontend, process.platform, run,
      () => execFileSync("rustc", ["-vV"], { cwd: join(frontend, "src-tauri"), encoding: "utf8" }));
  } catch (error) {
    console.error(error.code === "ENOENT" && error.path === "rustc"
      ? "Rust compiler not found. Install stable Rust from https://rustup.rs/ and reopen the terminal."
      : error.message);
    process.exitCode = error.status || 1;
  }
}
