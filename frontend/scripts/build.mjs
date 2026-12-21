import { lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync } from "node:fs";
import { join } from "node:path";
import { build } from "vite";

// Cargo tracks the timestamps of files embedded by tauri::generate_context!().
// Publish only changed files, including assets copied from Vite's public directory.
function publish(source, dest) {
  if (lstatSync(dest, { throwIfNoEntry: false })?.isSymbolicLink()) {
    throw new Error(`Refusing to replace files through symlink ${dest}`);
  }
  mkdirSync(dest, { recursive: true });
  const entries = readdirSync(source, { withFileTypes: true });
  const names = new Set(entries.map(entry => entry.name));
  for (const name of readdirSync(dest)) {
    if (name !== ".git" && !names.has(name)) rmSync(join(dest, name), { recursive: true });
  }
  for (const entry of entries) {
    const from = join(source, entry.name);
    const to = join(dest, entry.name);
    const current = lstatSync(to, { throwIfNoEntry: false });
    if (current && current.isDirectory() !== entry.isDirectory()) rmSync(to, { recursive: true });
    if (entry.isDirectory()) {
      publish(from, to);
    } else if (!current?.isFile() || !readFileSync(from).equals(readFileSync(to))) {
      renameSync(from, to);
    }
  }
}

const root = join(import.meta.dirname, "..");
const staging = mkdtempSync(join(root, ".dist-"));
try {
  await build({ root, build: { outDir: staging } });
  publish(staging, join(root, "dist"));
} finally {
  rmSync(staging, { recursive: true, force: true });
}
