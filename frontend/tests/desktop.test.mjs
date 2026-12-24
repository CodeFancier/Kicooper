import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { buildDesktop, buildFrontend } from "../scripts/desktop.mjs";

const install = "npm ci --include=dev";
const windows = "npm run tauri -- build --no-bundle";
const mac = "npm run tauri -- build --bundles app";
const bundle = "npm run build";

function project(t, platform = "win32") {
  t.mock.method(console, "log", () => {});
  const dir = mkdtempSync(join(import.meta.dirname, "desktop test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const root = join(dir, "frontend");
  const target = process.env.CARGO_TARGET_DIR;
  delete process.env.CARGO_TARGET_DIR;
  t.after(() => { if (target !== undefined) process.env.CARGO_TARGET_DIR = target; });
  const app = "src-tauri/target/release/" + (platform === "win32" ? "kicooper-desktop.exe"
    : "bundle/macos/Kicooper.app/Contents/MacOS/kicooper-desktop");
  function write(name, data = "data") {
    const path = join(root, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, data);
  }
  const remove = name => rmSync(join(root, name), { recursive: true, force: true });
  write("package.json", JSON.stringify({ dependencies: { react: "1" } }));
  write("package-lock.json");
  write("src/main.tsx");
  write("src-tauri/src/main.rs");
  write("../src/lib.rs");

  // Stand in for platform tools while exercising the actual Tauri frontend hook.
  function build({ fail, compiler = "rustc" } = {}) {
    const commands = [];
    function run(command, env) {
      commands.push(command);
      if (command === fail) throw new Error("build failed");
      if (command === install) {
        remove("node_modules");
        write("node_modules/react/package.json");
        for (const tool of ["tauri", "tsc", "vite"]) {
          write("node_modules/.bin/" + tool + (platform === "win32" ? ".cmd" : ""));
        }
      } else if (command === bundle) {
        write("dist/index.html");
        write("dist/assets/main.js");
      } else {
        assert.equal(command, platform === "win32" ? windows : mac);
        if (platform === "darwin") {
          assert.equal(env.APPLE_SIGNING_IDENTITY, "-");
          write("src-tauri/target/release/bundle/macos/Kicooper.app/Contents/Info.plist");
        }
        buildFrontend(root, run);
        write(app);
      }
    }
    buildDesktop(root, platform, run, () => compiler);
    return commands;
  }
  return { build, write, remove, app };
}

test("the same build command handles first install, no changes and source updates", t => {
  const { build, write, remove } = project(t);
  assert.deepEqual(build(), [install, windows, bundle]);
  assert.deepEqual(build(), []);
  write("../README.md");
  assert.deepEqual(build(), []);
  for (const name of ["../src/lib.rs", "src-tauri/src/main.rs", "src-tauri/tauri.conf.json",
    "../kiro-extension/bridge.js", "../kiro-extension/transcript.js", "../kiro-extension/package.json"]) {
    write(name, "changed");
    assert.deepEqual(build(), [windows]);
  }
  for (const name of ["src/main.tsx", "public/image.png", "tsconfig.json", ".env.production"]) {
    write(name, "changed");
    assert.deepEqual(build(), [windows, bundle]);
  }
  remove("public/image.png");
  assert.deepEqual(build(), [windows, bundle]);
  assert.deepEqual(build({ compiler: "new rustc" }), [windows]);
});

test("macOS reinstalls changed or missing dependencies and repairs damaged outputs", t => {
  const { build, write, remove, app } = project(t, "darwin");
  assert.deepEqual(build(), [install, mac, bundle]);
  assert.deepEqual(build(), []);
  write("package-lock.json", "changed");
  assert.deepEqual(build(), [install, mac, bundle]);
  remove("node_modules/react");
  assert.deepEqual(build(), [install, mac, bundle]);
  remove(app);
  assert.deepEqual(build(), [mac]);
  write("dist/assets/main.js", "bad");
  assert.deepEqual(build(), [mac, bundle]);
  remove("dist");
  assert.deepEqual(build(), [mac, bundle]);
  assert.deepEqual(build(), []);
});

test("failed steps are retried even when previous artifacts still exist", t => {
  const { build, write } = project(t);
  assert.throws(() => build({ fail: install }), /build failed/);
  assert.deepEqual(build(), [install, windows, bundle]);
  write("src/main.tsx", "changed");
  assert.throws(() => build({ fail: bundle }), /build failed/);
  assert.deepEqual(build(), [windows, bundle]);
  write("../src/lib.rs", "changed");
  assert.throws(() => build({ fail: windows }), /build failed/);
  assert.deepEqual(build(), [windows]);
});
