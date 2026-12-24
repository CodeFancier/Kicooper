<p align="center">
  <img src="docs/kicooper-logo-transparent.png" width="100" alt="Kicooper logo">
</p>
<h1 align="center">Kicooper</h1>
<p align="center">Use Kiro for text conversations in Claude Code, Codex and other local apps on Windows and macOS.</p>
<p align="center">
  <a href="#quick-start">Quick Start</a> ·
  <a href="#usage">Usage</a> ·
  <a href="#local-api">Local API</a> ·
  <a href="#faq">FAQ</a>
</p>

<p align="center">
  <img src="docs/kiro-proxy.png" width="46%" alt="Proxy dashboard with the local address, masked API key and connection options">
  <img src="docs/kicooper-models.png" width="46%" alt="Model picker with the Kiro CLI default selected">
</p>
<p align="center">
  <img src="docs/kicooper-usage.png" width="46%" alt="Kiro credits, reset date and local requests by model">
  <img src="docs/kicooper-logs.png" width="46%" alt="Runtime logs with request status and duration">
</p>
<p align="center"><sub>These screenshots use demo data. Your model list depends on your Kiro account.</sub></p>

## Quick Start

### Build for the first time

Install [Git](https://git-scm.com/downloads), [Node.js](https://nodejs.org/en/download) (24.x recommended, with npm) and [stable Rust](https://rustup.rs/).

- **Windows 11** — Choose Rust MSVC. Follow the [Tauri setup guide](https://v2.tauri.app/start/prerequisites/#windows) to install the C++ Build Tools with **Desktop development with C++**, the Windows SDK and WebView2.
- **macOS** — Run `xcode-select --install` to install the command line tools.

Open PowerShell on Windows or Terminal on macOS and run these commands once.

```sh
git clone https://github.com/CodeFancier/Kicooper.git
cd Kicooper
```

### Build command

Run the command for your platform in the `Kicooper` folder. The script installs dependencies, builds the app and prints the path to open. The first build can take several minutes.

| Platform | Command | App |
| --- | --- | --- |
| Windows | `.\build.ps1` | `kicooper-desktop.exe` |
| macOS | `./build.sh` | `Kicooper.app` |

### Open Kicooper

Double-click the [built app](docs/development.md#find-the-app), then click its icon in the Windows system tray or macOS menu bar. For everyday use, create a shortcut or alias. You can leave the terminal closed.

### Update Kicooper

1. Click **退出** to quit. Closing the window leaves the proxy running.
2. In your existing `Kicooper` folder on `main`, run `git pull --ff-only`.
3. Run the [build command](#build-command) again and reopen the app. The script reuses unchanged files.

## Usage

### Choose how to connect to Kiro

| | Kiro CLI (recommended) | Kicooper login (experimental) | Kiro APP (experimental) |
| --- | --- | --- | --- |
| What you need | [Kiro CLI](https://kiro.dev/cli/) 3.9.0 or later, signed in | IAM Identity Center and Kiro CLI 3.9.0 or later, even if signed out | A signed-in Kiro IDE window. No CLI required. |
| Requests | Run automatically | Run automatically | Review each prompt in Kiro |
| Choose a model | Click **模型** | Click **模型** | Change the model in Kiro |
| Check remaining credits | Open **用量查询** | Open **用量查询** while running | Check the IDE |

**Kiro CLI** — On Windows, install the [native CLI](https://kiro.dev/docs/getting-started/installation/). Run `kiro-cli login` if signed out. Check the account on the dashboard and turn on the proxy switch.

**Kicooper login** — Open **Kiro 账户 → Kicooper 登录** and [authorize in your browser](docs/accounts.md#sign-in-from-kicooper-experimental). Confirm your Profile, then click **使用此账户启动代理**.

**Kiro APP** — [Follow the pairing guide](docs/kiro-app.md) in a dedicated empty window. Kiro can read files, run tools and save conversations. Disable auto-approval, MCP and hooks before pairing. Reject tool requests.

When you see **本机代理已就绪**, try a short question in **单轮对话**. Sending a prompt can use Kiro credits.

### Connect a client

**With [CC Switch](https://github.com/farion1231/cc-switch)** on the same computer, open **快速接入 → CC Switch** in Kicooper. Choose **Claude Code** or **Codex** and click **导入到 CC Switch**. In CC Switch, check the address, confirm the import and activate the provider. Restart your client.

**For manual setup**, copy the key from the dashboard while it is hidden. Use the base URL for your client, adjusting the port if needed.

| Client | API format | Base URL with the default port |
| --- | --- | --- |
| Claude Code | Anthropic Messages | `http://127.0.0.1:8337` |
| Codex | OpenAI Responses | `http://127.0.0.1:8337/v1` |

Share the key only with trusted local apps. [Update your client key](#faq) after restarting the proxy.

### Dashboard shortcuts

| Open | What you can do |
| --- | --- |
| **Kiro 账户** | Click the account under the status to [sign in or review your accounts](docs/accounts.md). |
| **用量查询** | Filter requests by API and see which models you used most. |
| **运行日志** | Filter by severity, pause refresh or copy the visible entries, even with the proxy stopped. |
| **偏好设置** | Start the CLI proxy automatically when Kicooper opens. |

## Local API

Every endpoint requires `Authorization: Bearer <key>` or `x-api-key: <key>`. Use a terminal or a local app. Kicooper rejects requests from browser pages.

| Method and path | Purpose |
| --- | --- |
| `GET /v1/models` | List available model IDs without sending a prompt. |
| `POST /v1/responses` | Send an OpenAI Responses request. |
| `POST /v1/messages` | Send an Anthropic Messages request with `anthropic-version: 2023-06-01`. |
| `GET /v1/usage` | Read local totals and a breakdown by API. Append `/responses` or `/messages` for one API. |
| `GET /llms.txt` · `GET /.well-known/agent.json` | Read the API guide in Markdown or JSON. |

To test your key in Bash or Zsh, run this command, paste the key (it stays hidden) and press Enter. [Using PowerShell?](docs/api.md#powershell)

```sh
read -rs KICOOPER_API_KEY &&
  curl -fsS http://127.0.0.1:8337/v1/models -H "Authorization: Bearer $KICOOPER_API_KEY"
```

Each prompt starts a fresh conversation. Include any text history you need. The API supports JSON and streaming responses, but cannot run client tools, process attachments or resume a stored response. See the [API guide](docs/api.md) for examples, model selection and usage fields.

## FAQ

- **Why did my key stop working?** Stopping the proxy invalidates its key. Copy the new key into your client or repeat the CC Switch import and activate the new entry.
- **How do I change the port?** Turn off the dashboard switch, open **偏好设置 → 本机端口** and choose an available port from 1024 to 65535. Restart the proxy and update your client.
- **Which account is active?** Kicooper, the CLI and the IDE have separate logins. [Check the account labels](docs/accounts.md#which-account-is-active).
- **Do I need to rebuild each time?** No. [Open the existing app](#open-kicooper) between updates.
- **What if the build fails?** See [build troubleshooting](docs/development.md#troubleshooting).
- **How do I run the app from source while editing it?** Follow the [development guide](docs/development.md#run-in-development).

## License

[Apache License 2.0](LICENSE)
