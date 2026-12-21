import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync,
  statSync, utimesSync, writeFileSync,
} from "node:fs";
import { join } from "node:path";
import test from "node:test";

test("desktop builds preserve unchanged assets and replace stale output", t => {
  const root = mkdtempSync(join(import.meta.dirname, "build-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "scripts"));
  mkdirSync(join(root, "public", "assets"), { recursive: true });
  const script = join(root, "scripts", "build.mjs");
  copyFileSync(join(import.meta.dirname, "../scripts/build.mjs"), script);
  const build = () => execFileSync(process.execPath, [script], { cwd: root });
  const page = join(root, "index.html");
  const asset = join(root, "public", "assets", "logo.bin");
  const output = join(root, "dist", "assets", "logo.bin");
  const html = join(root, "dist", "index.html");
  writeFileSync(page, "<p>one</p>");
  writeFileSync(asset, Buffer.from([0, 255]));
  build();

  // Make rewrites observable even on filesystems with coarse timestamps.
  for (const file of [output, html]) utimesSync(file, 1000000000, 1000000000);
  build();
  for (const file of [output, html]) assert.equal(statSync(file).mtimeMs, 1000000000000);

  writeFileSync(page, "<p>two</p>");
  rmSync(asset);
  build();
  assert.match(readFileSync(html, "utf8"), /two/);
  assert.equal(existsSync(output), false);
});
