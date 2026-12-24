# Building and developing Kicooper

For a standalone app, follow the [first build](../README.md#build-for-the-first-time) or [update instructions](../README.md#update-kicooper). The paths below start at the repository root.

## Find the app

| Platform | Default output |
| --- | --- |
| Windows | `frontend\src-tauri\target\release\kicooper-desktop.exe` |
| macOS | `frontend/src-tauri/target/release/bundle/macos/Kicooper.app` |

Windows builds a standalone executable. macOS uses [ad-hoc signing](https://v2.tauri.app/distribute/sign/macos/#ad-hoc-signing) for local use without an Apple Developer account. The build also packages the Kiro extension locally. [Installing it in the IDE](kiro-app.md#install-the-extension-once) is optional.

## Run in development

Run these commands from the repository root. Skip `npm ci` if the desktop build already installed the current dependencies.

```sh
cd frontend
npm ci
npx tauri dev
```

Keep the terminal open. Tauri runs the desktop app with live frontend updates. For a browser preview with demo data, use `npm run dev` in `frontend`. The preview cannot start a real proxy or import settings into CC Switch.

## Run tests

From the repository root, run the suites you need. The frontend suite requires the npm dependencies above and Chrome. Set `CHROME_BIN` to your browser executable to use another Chromium installation.

```sh
cargo test --locked
npm --prefix kiro-extension test
npm --prefix frontend test
```

The Rust integration tests also use Node.js. See the [extension notes](../kiro-extension/README.md) for standalone VSIX packaging.

## How the build cache works

The [desktop build script](../frontend/scripts/desktop.mjs) checks inputs and outputs before each step. It records a successful step under `frontend/node_modules/.cache` only after the expected output exists.

| Step | When it runs |
| --- | --- |
| Install dependencies | The package manifest, lockfile, npm settings, Node version or platform changed, or required packages or commands are missing. |
| Type-check and bundle the frontend | The frontend source, configuration, assets or build scripts changed, or the files in `frontend/dist` are missing or different. |
| Build the desktop app | The frontend, Rust, Tauri or bundled extension inputs changed, the compiler changed, or the existing app or frontend output fails validation. |

A Rust-only edit can reuse the frontend. When Vite runs, the [asset publisher](../frontend/scripts/build.mjs) preserves the timestamps of unchanged files so Cargo can reuse prior work.

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| PowerShell blocks `build.ps1` | Run `node .\frontend\scripts\desktop.mjs` from the repository root. For development, use `npm.cmd` and `npx.cmd`. |
| Windows cannot find `link.exe` | Check the [Windows prerequisites](../README.md#build-for-the-first-time), especially the MSVC toolchain and Windows SDK. Reopen PowerShell after installation. |
| Kicooper cannot find the CLI | Run `Get-Command kiro-cli.exe` in PowerShell or `command -v kiro-cli` on macOS. Restart Kicooper after updating PATH. |
| CLI login fails | Check `kiro-cli --version` and `kiro-cli whoami`. CLI mode needs [ACP V3 workspace trust](https://kiro.dev/docs/cli/v3/acp-migration/). |
| Every build is slow | Keep `frontend/node_modules`, `frontend/dist`, `frontend/src-tauri/target` and `frontend/src-tauri/capabilities` between builds. Running `npm ci` manually clears the script's cache. |
