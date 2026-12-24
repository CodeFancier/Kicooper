<p align="center">
  <img src="docs/kicooper-logo-transparent.png" width="100" alt="Kicooper logo">
</p>
<h1 align="center">Kicooper</h1>
<p align="center">A desktop bridge from Kiro to local AI applications.</p>
<p align="center">
  <a href="#features">Features</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#local-api">Local API</a>
</p>

Kicooper runs in the system tray on Windows and the menu bar on macOS. It exposes OpenAI Responses and Anthropic Messages on loopback. Choose the default Kiro CLI backend or [pair an existing Kiro IDE window](#use-the-kiro-app-account-experimental) for supervised requests without a CLI login.

```text
Local application  →  Kicooper proxy  →  Kiro CLI (ACP V3)
                                    or  Kiro IDE (paired extension)
```

## Features

- **Local proxy** — start and stop the service from the desktop app; no terminal needs to remain open.
- **Model management** — discover, search, select, and copy available model IDs, or follow the CLI default (`kiro-default`).
- **Kiro accounts** — view the CLI login and local IDE record side by side. Compare profiles or emails when available, even with the proxy stopped.
- **Kiro account usage** — check your plan, credits used and remaining, and billing reset date even when the proxy is stopped.
- **Request statistics** — compare request counts and percentages by model across both APIs or for one endpoint.
- **Runtime logs** — review proxy events and request outcomes, filter by severity, and copy the visible entries.
- **Developer-friendly API** — JSON and SSE streaming responses, ready-to-copy request examples, and a built-in single-turn chat.
- **Local access** — listens on loopback by default and uses a temporary API key.

<p align="center">
  <img src="docs/kiro-proxy.png" width="46%" alt="Proxy dashboard with the local address, masked API key and quick connect options">
  <img src="docs/kicooper-models.png" width="46%" alt="Model search and selection with the Kiro CLI default selected">
</p>
<p align="center">
  <img src="docs/kicooper-usage.png" width="46%" alt="Kiro account credits, reset date and local request counts by model">
  <img src="docs/kicooper-logs.png" width="46%" alt="Runtime logs showing request status and duration for Responses and Messages">
</p>
<p align="center"><sub>Screenshots use demo data. Available models depend on your Kiro CLI account.</sub></p>

## Quick Start

### Prerequisites

To build from source, install [Git](https://git-scm.com/downloads), [Node.js](https://nodejs.org/en/download) (24.x recommended, with npm) and [stable Rust](https://rustup.rs/). The desktop build packages the IDE extension locally. Node is also used by the Rust integration tests.

- **CLI mode** requires [Kiro CLI](https://kiro.dev/cli/) 3.9.0 or later for [ACP V3 workspace trust](https://kiro.dev/docs/cli/v3/acp-migration/). Run `kiro-cli login` if you’re signed out.
- **APP mode** requires a signed-in local Kiro IDE with the session commands and v2 transcript format described below.

- **Windows 11** — Use Rust MSVC and, for CLI mode, the [native Kiro CLI](https://kiro.dev/docs/getting-started/installation/). Install the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/#windows) including C++ Build Tools with the **Desktop development with C++** workload, Windows SDK, and WebView2.
- **macOS** — Install the Xcode command line tools with `xcode-select --install`.

### First build

Clone the repository in PowerShell on Windows or Terminal on macOS.

```sh
git clone https://github.com/CodeFancier/Kicooper.git
cd Kicooper
```

Run the command for your platform from the **Kicooper repository root**. The script installs dependencies, builds the desktop app and prints its location. The first build can take several minutes.

| Platform | Build command |
| --- | --- |
| Windows 11 (PowerShell) | `.\build.ps1` |
| macOS (Terminal) | `./build.sh` |

The macOS script uses [ad-hoc signing](https://v2.tauri.app/distribute/sign/macos/#ad-hoc-signing) for local use without an Apple Developer account.

### Update an existing build

1. Choose **退出 Kicooper** from the tray or menu bar. Closing the window leaves the app running.
2. In the existing `Kicooper` folder on `main`, run `git pull --ff-only`.
3. Run the same build command as before (`.\build.ps1` or `./build.sh`), then reopen the app.

The script reinstalls frontend dependencies when the package manifest or lockfile changes. If only Rust code changed, it reuses the existing frontend. If the build inputs and outputs are unchanged, it prints the app location without rebuilding.

### Everyday use

Double-click the app, then click the Kicooper icon in the tray or menu bar.

- **Windows** — `frontend\src-tauri\target\release\kicooper-desktop.exe`
- **macOS** — `frontend/src-tauri/target/release/bundle/macos/Kicooper.app`

Create a shortcut or alias to the app for quick access. You can launch it without a terminal or another build.

### Run in development (optional)

For live development, run these commands from the repository root. Skip `npm ci` if the build script already installed the current dependencies.

```sh
cd frontend
npm ci
npx tauri dev
```

Keep the terminal open while developing.

## Usage

1. Open Kicooper from the tray or menu bar, then start the CLI proxy with the switch or [pair Kiro APP](#use-the-kiro-app-account-experimental).
2. Copy the address and API key from the dashboard. The default address is `http://127.0.0.1:8337`. The eye button reveals the key, and the copy button works even when the key is masked.
3. In CLI mode, click **模型** to choose a model or follow the CLI default. APP mode follows the IDE model. Open **快速接入** and select **Responses** or **Messages** for curl examples. Set `KICOOPER_API_KEY` in your shell to the copied key before running an example.

The bottom shortcuts open single-turn chat (**单轮对话**), usage (**用量查询**) and runtime logs (**运行日志**). Logs remain available when the proxy is stopped.

Closing the window or clicking **−** keeps the proxy running. Click **退出** in the top right to quit Kicooper and stop the proxy. To stop only the proxy, use the dashboard switch. Stopping the proxy invalidates the key. Each start generates a new key, so update your client after restarting.

You can enable automatic CLI startup or change the port in Preferences. Startup checks the login and model list without generating a response. Inference requests may consume your Kiro quota.

### Use the Kiro APP account (experimental)

1. Stop any running proxy. Click the account row on the dashboard, open **Kiro APP → 使用 APP 启动代理** and click **保存 Kiro 扩展**. In Kiro, use **Extensions → Install from VSIX…** to install the saved `Kicooper-Bridge-*.vsix` from Downloads.
2. Check your active login and model in Kiro. Disable auto-approval, MCP and hooks. Use a dedicated local window with no open files and either no folder or one empty folder. Remote windows are unsupported.
3. Run **Kicooper: 连接本机代理** from the Kiro command palette. Review the warning and copy the single-use code. Within two minutes, paste it into Kicooper and choose **配对并启动**. Pair only with an extension you installed yourself. Keep the code private.
4. Try **单轮对话** with a short text question. Inspect and approve each prompt in Kiro. Reject any tool requests. Once Kiro finishes, the proxy returns the final text. Approved requests can consume IDE credits and be saved in Kiro history.
5. Stop the proxy or run **Kicooper: 断开连接**. Closing the connection discards outstanding replies. Manually stop any already submitted turn in the IDE if necessary. A new session requires a new pairing code.

**Security and compatibility.** Use only trusted local clients. Kiro runs with its existing permissions and may read files or execute tools. The extension cannot sandbox or reverse those actions. It rejects replies containing tool activity. Keep the CLI backend for unattended use.

The paired window runs the model using its own Kiro login. The local account record is a change detector and can lag behind the actual login. Kicooper requires an identifiable record and checks it before forwarding a prompt, again after approval and before returning text. A change or unreadable record closes the bridge. There is no automatic fallback to the CLI. If needed, sync usage in Kiro and refresh **Kiro 账户** before pairing.

The extension uses version-dependent [IDE session commands](https://github.com/kirodotdev/Kiro/issues/12806) to create one fresh session per request. It reads only the new session's `~/.kiro/sessions/<workspace>/sess_<id>/messages.jsonl` for a matching completed turn. Unknown formats, missing records, multiple turns and transcripts over 4 MiB fail closed. The connection stays on loopback. Kiro handles the network request and its own credentials.

APP mode advertises only `kiro-default`, accepts one plain-text prompt at a time (up to 64 KiB including history) and waits up to 270 seconds for confirmation and completion. SSE returns the completed answer in one text event. **用量查询** shows local statistics only. Check IDE credits in Kiro.

### Check your Kiro accounts

Click the account below the proxy status or **查看 Kiro 账户** to open **Kiro 账户**. In CLI mode the proxy and **用量查询** use the **Kiro CLI** login. **Kiro APP** shows the last local IDE record, even if the CLI is missing or signed out. Changing the IDE login alone does not switch or stop a CLI proxy.

Kicooper checks the default IDE profile at startup, on window focus, when opening the account page and on manual refresh. **用量同步于** shows the IDE usage snapshot time. Local records can outlast a sign-out or account change. Confirm the active login in Kiro if a record looks stale.

Kicooper reads `state.vscdb` and `profile.json` under `Kiro/User/globalStorage` in `%APPDATA%` on Windows or `~/Library/Application Support` on macOS.

- **Email** comes only from the IDE database. Kiro 1.7.76 can omit the account field and redact emails in logs. Kicooper never copies the CLI email into the APP record.
- **本次运行 · 账户** is a temporary label for distinguishing IDE accounts until Kicooper quits. When the database has only a usage snapshot, Kicooper checks the last 512 KiB of each window's `exthost/kiro.kiroAgent/q-client.log` in the latest session under `Kiro/logs`. The newest successful usage response must be within five seconds of the snapshot, with an unambiguous user ID across windows. Otherwise the panel shows **仅有本地用量记录**.
- **与 CLI 使用相同 Profile** means the full profile ARN in the IDE configuration matches the one reported by `kiro-cli whoami`. On versions that save only usage, the corresponding IDE request must also agree with the configuration. A shared profile can have multiple users. The comparison cannot establish whether the same person is signed in.

The IDE check makes no network requests and needs no IDE credentials. Kicooper does not persist the account record, write it to runtime logs or serve it over HTTP. Raw IDE log entries, user IDs, team names and profile ARNs stay out of the WebView.

### Import into CC Switch

Install [CC Switch](https://github.com/farion1231/cc-switch) on the same computer. Start the proxy in the Kicooper desktop app and open **快速接入**. Under **CC Switch**, select **Claude Code** or **Codex**, then click **导入到 CC Switch**. Review the local address and confirm the import in CC Switch. Activate the new provider and restart the client.

- **Claude Code** uses the proxy root. Leave **在 Claude Code 中选择** selected to enable gateway discovery without pinning a model. Run `/model` and pick a Kiro model marked **From gateway**, or use `claude --model <Kiro ID>`. An optional selection during import sets just the initial model. It leaves the Haiku, Sonnet, Opus and Fable aliases unset.
- **Codex** uses the `/v1` base and the selected model. Choose `kiro-default` to follow the active backend.

If you used an older import that pinned every Claude tier, import again and activate the new entry. The desktop app sends the temporary key via the registered `ccswitch://` handler. Update the key after restarting the proxy.

CC Switch 4.0.10 or later downloads the Kicooper logo from GitHub during import and saves it as the provider icon. If the download fails, CC Switch displays the initial **K**.

In CLI mode the gateway lists the models available to the signed-in Kiro CLI. On Anthropic discovery requests, a model ID without `claude` gets a `claude-kicooper-` prefix so the picker can display it under its original name. Messages requests resolve the ID back to the advertised Kiro model. Built-in Claude names are matched by family and version, allowing dots, hyphens and date suffixes. If a built-in name has no unique match, the proxy uses the Kiro CLI default. Check **用量查询** for the resolved model.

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

Both generation endpoints support JSON and SSE. Each request opens a fresh CLI ACP session or IDE conversation. Text history, system messages and developer instructions supplied by the client are included as labeled text in one prompt. The proxy keeps no conversation state between requests. Share the API key only with trusted local applications.

The bridge supports text conversations. It accepts the clients’ optional tool declarations and generation hints but does not pass tool schemas or reasoning settings to Kiro. Requests requiring tool execution, tool results, attachments, stored responses or server-side continuation are unsupported. Use a new text conversation if an existing thread contains tool calls.

### Query usage

Open **用量查询** with a confirmed Kiro CLI login. The **Kiro CLI 账户用量** section shows your account's credit usage across clients, including the plan limit and reset date when available. Bonus and add-on credits appear separately. Click the refresh icon to check again.

The desktop app calls the Kiro CLI V3 ACP extension `_kiro/account/getUsage` when you open the page or refresh it. This works with the proxy stopped and sends no prompt. If your CLI or account does not provide usage data, you can still view local statistics while the proxy is running.

Under **本次代理启动以来**, choose all endpoints, Responses, or Messages to filter local statistics. The **模型请求量** chart ranks models by request count and shows each model's share of the selected traffic. The copy button provides the matching curl command. The local HTTP API returns only proxy statistics.

```sh
curl http://127.0.0.1:8337/v1/usage -H "Authorization: Bearer $KICOOPER_API_KEY"
curl http://127.0.0.1:8337/v1/usage/messages -H "x-api-key: $KICOOPER_API_KEY"
```

The combined response contains `total` and `endpoints` keyed by `/v1/messages` and `/v1/responses`. Each single-endpoint route returns one counter object like this one.

```json
{"requests":4,"model_requests":{"auto":3,"claude-sonnet-4.5":1},"active":1,"completed":2,"failed":1,"cancelled":0,"reported":2,"credits":0.75}
```

Counters start at proxy startup and reset on restart. They include JSON and streaming generation requests after initial validation. Authentication failures, rate-limit rejections, model listings and usage queries are excluded. Only the latest 30 activity details are retained across both endpoints. This limit does not affect totals.

`model_requests` groups requests by resolved Kiro model ID. An in-flight request using the CLI default counts under `kiro-default` until Kiro reports its selection. If no selection is available, it stays under `kiro-default`.

`reported` counts requests with credit data from Kiro CLI. `credits` sums those reports and is `null` when none are available. These requests may already be included in the account total. Kicooper keeps the two figures separate.

### Runtime logs

Open **运行日志** from the dashboard, even when the proxy is stopped. The newest entries appear first. Use the severity selector to filter by information, warnings or errors. You can pause automatic refresh and copy the filtered entries.

The desktop app keeps the latest 200 events in memory across proxy restarts and clears them on exit. Events include CLI login checks, proxy starts and stops, rejected requests, and generation results with model, protocol and duration. Logs exclude API keys, account details, prompts, replies and raw CLI output. Only the desktop app can read the log buffer.

## Troubleshooting

- **Kiro CLI not found** — Check `Get-Command kiro-cli.exe` on Windows or `command -v kiro-cli` on macOS. Restart Kicooper after updating PATH.
- **Windows build cannot find `link.exe`** — Check C++ Build Tools, Windows SDK, and Rust MSVC, then reopen PowerShell.
- **PowerShell blocks scripts** — Run `node .\frontend\scripts\desktop.mjs` from the repository root. For development, use `npm.cmd` and `npx.cmd` in place of `npm` and `npx`.
- **Web preview only** — `npm run dev` starts the frontend preview. Use `npx tauri dev` from `frontend` to launch the desktop app.
- **Slow rebuilds** — Keep `frontend/node_modules`, `frontend/dist`, `frontend/src-tauri/target` and `frontend/src-tauri/capabilities` between builds so the scripts, Cargo and Tauri can reuse unchanged files.
- **Account or port issues** — Check `kiro-cli --version` and `kiro-cli whoami` for login issues. If the port is busy, choose another in Preferences.

## License

[Apache License 2.0](LICENSE)
