<p align="center">
  <img src="docs/kicooper-logo-transparent.png" width="100" alt="Kicooper logo">
</p>
<h1 align="center">Kicooper</h1>
<p align="center">A lightweight desktop bridge from Kiro CLI to local AI applications.</p>
<p align="center">
  <a href="#features">Features</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#local-api">Local API</a>
</p>

Kicooper runs in the system tray on Windows and the menu bar on macOS. It uses your existing Kiro CLI login to expose a local API in OpenAI Responses and Anthropic Messages formats.

```text
Local application  →  Kicooper proxy  →  Kiro CLI (ACP V3)
```

## Features

- **Local proxy** — start and stop the service from the desktop app; no terminal needs to remain open.
- **Model management** — discover, search, select, and copy available model IDs, or follow the CLI default (`kiro-default`).
- **Developer-friendly API** — JSON and SSE streaming responses, ready-to-copy request examples, and a built-in single-turn chat.
- **Local access** — listens on loopback by default and uses a temporary API key.

<p align="center">
  <img src="docs/kiro-proxy.png" width="46%" alt="Kicooper proxy dashboard">
  <img src="docs/kicooper-models.png" width="46%" alt="Model search and selection">
</p>
<p align="center"><sub>Screenshots use demo data. Available models depend on your Kiro CLI account.</sub></p>

## Quick Start

Build from source on **Windows 11** or **macOS**.

### Prerequisites

- [Git](https://git-scm.com/downloads)
- [Node.js](https://nodejs.org/en/download) (24.x recommended, with npm)
- [Rust](https://rustup.rs/) (stable)
- [Kiro CLI](https://kiro.dev/cli/) 3.9.0 or later, for [ACP V3 workspace trust](https://kiro.dev/docs/cli/v3/acp-migration/)

Verify your CLI installation and sign in if needed:

```sh
kiro-cli --version
kiro-cli whoami
# If not signed in:
kiro-cli login
```

### Windows 11

Install the native [Windows Kiro CLI](https://kiro.dev/docs/getting-started/installation/) (not WSL), then follow [Tauri's Windows prerequisites](https://v2.tauri.app/start/prerequisites/#windows): Microsoft C++ Build Tools with Desktop development with C++, Windows SDK, and WebView2. Use the Rust MSVC toolchain.

Open PowerShell:

```powershell
git clone --branch main --single-branch https://github.com/CodeFancier/Kicooper.git
Set-Location .\Kicooper\frontend
npm.cmd ci
npm.cmd run tauri -- build --no-bundle
Start-Process -FilePath .\src-tauri\target\release\kicooper-desktop.exe
```

### macOS

Install Xcode command-line tools with `xcode-select --install`. Then open Terminal:

```sh
git clone --branch main --single-branch https://github.com/CodeFancier/Kicooper.git
cd Kicooper/frontend
npm ci
APPLE_SIGNING_IDENTITY=- npm run tauri -- build --bundles app
open src-tauri/target/release/bundle/macos/Kicooper.app
```

The macOS build uses [ad-hoc signing](https://v2.tauri.app/distribute/sign/macos/#ad-hoc-signing); no Apple Developer account is required for local use.

Launch the generated application directly on subsequent runs. For development, run `npm run tauri -- dev` from `frontend` after installing dependencies.

Keep `frontend/dist` and `frontend/src-tauri/target` between builds. The frontend build preserves timestamps on identical assets so Cargo can reuse the desktop executable. Keep the empty `frontend/src-tauri/capabilities` directory as well. Tauri watches it for changes and a missing directory triggers a rebuild.

## Usage

1. Open Kicooper from the tray or menu bar, verify your Kiro CLI account, and start the proxy.
2. Copy the address and API key from the dashboard. The default address is `http://127.0.0.1:8337`. The eye button reveals the key, and the copy button works even when the key is masked.
3. Choose a model or use the CLI default. For the curl examples in Responses and Messages, set `KICOOPER_API_KEY` in your shell to the copied key.

The proxy stays running when its window is closed. Stopping it with the dashboard switch invalidates the key. Each start generates a new key, so update your client after restarting. You can enable automatic startup or change the port in Preferences. Startup checks the login and model list without generating a response. Inference requests may consume your Kiro quota.

### Import into CC Switch

Install [CC Switch](https://github.com/farion1231/cc-switch) on the same computer. Start the proxy in the Kicooper desktop app and choose **快速接入 CC Switch**. Select **Claude Code** or **Codex**, then click **导入到 CC Switch**. Review the local address and confirm the import in CC Switch. Activate the new provider and restart the client.

- **Claude Code** uses the proxy root. Leave **在 Claude Code 中选择** selected to enable gateway discovery without pinning a model. Run `/model` and pick a Kiro model marked **From gateway**, or use `claude --model <Kiro ID>`. An optional selection during import sets just the initial model. It leaves the Haiku, Sonnet, Opus and Fable aliases unset.
- **Codex** uses the `/v1` base and the selected model. Choose `kiro-default` to follow Kiro CLI.

If you used an older import that pinned every Claude tier, import again and activate the new entry. The desktop app sends the temporary key via the registered `ccswitch://` handler. Update the key after restarting the proxy.

CC Switch 4.0.10 or later downloads the Kicooper logo from GitHub during import and saves it as the provider icon. If the download fails, CC Switch displays the initial **K**.

The gateway lists the models available to the signed-in Kiro CLI. On Anthropic discovery requests, a model ID without `claude` gets a `claude-kicooper-` prefix so the picker can display it under its original name. Messages requests resolve the ID back to the advertised Kiro model. Built-in Claude names are matched by family and version, allowing dots, hyphens and date suffixes. If a built-in name has no unique match, the proxy uses the Kiro CLI default. Check **用量查询** for the resolved model.

## Local API

All endpoints require either `Authorization: Bearer <temporary-key>` or `x-api-key: <temporary-key>`.

| Endpoint | Purpose |
| --- | --- |
| `GET /llms.txt` | Read a Markdown guide to the local API. |
| `GET /.well-known/agent.json` | Read Kicooper's endpoint list, required headers and capabilities as JSON. |
| `GET /v1/usage` | Read combined usage and a breakdown by generation endpoint. |
| `GET /v1/usage/responses` | Read usage for Responses only. |
| `GET /v1/usage/messages` | Read usage for Messages only. |
| `GET /v1/models` | List available models without running inference. |
| `POST /v1/responses` | OpenAI Responses-format text requests. |
| `POST /v1/messages` | Anthropic Messages-format text requests; also requires `anthropic-version: 2023-06-01`. |

The two discovery endpoints use the proxy root URL, without `/v1`. Neither opens a CLI session or consumes credits.

```sh
curl http://127.0.0.1:8337/.well-known/agent.json -H "Authorization: Bearer $KICOOPER_API_KEY"
```

Both generation endpoints support JSON and SSE. Each request opens a fresh ACP session. Text history, system messages and developer instructions supplied by the client are included as labeled text in one prompt. The proxy keeps no conversation state between requests. Share the API key only with trusted local applications.

The bridge supports text conversations. It accepts the clients’ optional tool declarations and generation hints but does not pass tool schemas or reasoning settings to Kiro. Requests requiring tool execution, tool results, attachments, stored responses or server-side continuation are unsupported. Use a new text conversation if an existing thread contains tool calls.

### Query usage

Open **用量查询** on the running dashboard and choose all endpoints, Responses, or Messages. The copy button provides the matching curl command.

```sh
curl http://127.0.0.1:8337/v1/usage -H "Authorization: Bearer $KICOOPER_API_KEY"
curl http://127.0.0.1:8337/v1/usage/messages -H "x-api-key: $KICOOPER_API_KEY"
```

The combined response contains `total` and `endpoints` keyed by `/v1/messages` and `/v1/responses`. Each single-endpoint route returns one counter object like this one.

```json
{"requests":4,"active":1,"completed":2,"failed":1,"cancelled":0,"reported":2,"credits":0.75}
```

Counters start at proxy startup and reset on restart. They include JSON and streaming generation requests after initial validation. Authentication failures, rate-limit rejections, model listings and usage queries are excluded. Only the latest 30 activity details are retained across both endpoints. This limit does not affect totals.

`reported` counts requests with credit data from Kiro CLI. `credits` sums those reports and is `null` when none are available. This local view cannot determine the remaining account quota or exact token counts.

## Troubleshooting

- **Kiro CLI not found:** check `Get-Command kiro-cli.exe` on Windows or `command -v kiro-cli` on macOS. Restart Kicooper after updating PATH.
- **Windows build cannot find `link.exe`:** check C++ Build Tools, Windows SDK, and Rust MSVC, then reopen PowerShell.
- **Web preview only** — `npm run dev` opens a frontend preview. Use `npm run tauri -- dev` to run the desktop app during development.
- **Account or port issues:** recheck the CLI account in Kicooper, or choose an available port in Preferences.

## License

[Apache License 2.0](LICENSE)
