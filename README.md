<p align="center">
  <img src="docs/kicooper-logo-transparent.png" width="100" alt="">
</p>
<h1 align="center">Kicooper</h1>
<p align="center">用已登录的 Kiro CLI，为本机应用提供 Responses 和 Messages 接口。</p>
<p align="center">
  <a href="#windows-11">Windows 编译启动</a> ·
  <a href="#macos">macOS 编译启动</a> ·
  <a href="#开启本机代理">开启本机代理</a>
</p>

## 开始之前

Kicooper 是一个常驻系统托盘或菜单栏的桌面应用。首次使用需要从源码编译，之后双击生成的应用即可。桌面应用内置本机代理，启动后可以关闭终端。

两个平台都需要 [Git](https://git-scm.com/downloads)、[Node.js](https://nodejs.org/zh-cn/download)（推荐 24.x，含 npm）和 [Kiro CLI](https://kiro.dev/cli/)。请使用 **Kiro CLI 3.9.0 或更高版本**，Kicooper 启动会话时会用到 [ACP V3 的工作区信任选项](https://kiro.dev/docs/cli/v3/acp-migration/)。

用日常运行 Kicooper 的账户打开终端。Windows 请使用原生 PowerShell，macOS 请使用「终端」。先检查 Kiro CLI 的版本和登录状态。

```sh
kiro-cli --version
kiro-cli whoami
```

如果还没登录，运行 `kiro-cli login` 并按提示完成授权。已登录的用户无需重复登录。

> 源码在 `work` 分支。已有该分支源码时，在包含 `Cargo.toml` 和 `frontend` 的仓库根目录打开终端，从对应命令块的第 3 行进入 `frontend` 即可。

## Windows 11

Windows 版 Kicooper 会查找 `kiro-cli.exe`。如果你只在 WSL 中用过 Kiro，请先安装 [Windows 版 Kiro CLI](https://kiro.dev/docs/getting-started/installation/) 并在 PowerShell 中登录。

1. 按 [Tauri 的 Windows 环境说明](https://v2.tauri.app/start/prerequisites/#windows) 安装 Microsoft C++ Build Tools，勾选「使用 C++ 的桌面开发」，保留 MSVC 和 Windows SDK。确认已安装 WebView2 Runtime。
2. 通过 [rustup](https://rustup.rs/) 安装 Rust stable，选择 MSVC 工具链。
3. 重新打开 PowerShell，逐行执行以下命令。编译成功后，最后一行会启动应用。

```powershell
git clone --branch work --single-branch https://github.com/CodeFancier/Kicooper.git
Set-Location .\Kicooper
Set-Location .\frontend
npm.cmd ci
npm.cmd run tauri -- build --no-bundle
Start-Process -FilePath .\src-tauri\target\release\kicooper-desktop.exe
```

[`--no-bundle`](https://v2.tauri.app/reference/cli/#build) 跳过安装包制作，直接生成可运行的程序。下次双击仓库中的 `frontend\src-tauri\target\release\kicooper-desktop.exe`，在任务栏右侧的系统托盘中找到 Kicooper。

## macOS

1. 在「终端」运行 `xcode-select --install`，按提示安装 Xcode 命令行工具。已安装的用户可跳过。
2. 通过 [rustup](https://rustup.rs/) 安装 Rust stable，重新打开终端。
3. 执行以下命令，编译成功后会打开 Kicooper。

```sh
git clone --branch work --single-branch https://github.com/CodeFancier/Kicooper.git
cd Kicooper
cd frontend
npm ci
APPLE_SIGNING_IDENTITY=- npm run tauri -- build --bundles app
open src-tauri/target/release/bundle/macos/Kicooper.app
```

这里使用 [macOS 本地临时签名](https://v2.tauri.app/distribute/sign/macos/#ad-hoc-signing)，在自己的 Mac 上编译运行无需 Apple 开发者账号。下次双击仓库中的 `frontend/src-tauri/target/release/bundle/macos/Kicooper.app`，在屏幕顶部菜单栏找到 Kicooper。

## 开启本机代理

1. 点击 Kicooper 图标。看到「Kiro CLI 已登录」后，核对账户并点击 **开启本机代理**。
2. 等待首页显示 **本机代理已就绪**。默认地址为 `http://127.0.0.1:8337`，仅本机可访问。启动时会检查登录和模型列表，不会发送提问。
3. 点击首页的模型数量（如「3 个模型」）打开模型列表，可以搜索、选择模型或复制模型 ID。选择结果会同步到单轮对话和接入示例。「跟随 CLI」使用默认模型，别名为 `kiro-default`。
4. 想直接提问，打开「单轮对话」。想接入自己的程序，打开「Responses」或「Messages」，复制临时密钥和请求示例。实际提问可能消耗 Kiro 额度。

<p align="center">
  <img src="docs/kiro-proxy.png" width="46%" alt="Kicooper 首页，代理已就绪">
  <img src="docs/kicooper-models.png" width="46%" alt="搜索和选择模型">
</p>
<p align="center"><sub>界面使用演示数据，可用模型由当前 Kiro CLI 账户决定。</sub></p>

收起窗口后代理继续运行。要停止服务，关闭首页开关。**停止后临时密钥失效**，重启代理后请为接入的程序更新密钥。也可以在「偏好设置」中开启「打开应用时自动开启代理」。

## 接入本机程序

| 接口 | 用途 |
| --- | --- |
| `GET /v1/models` | 检查密钥并获取模型列表，不发起推理 |
| `POST /v1/responses` | OpenAI Responses 格式的单轮文本请求 |
| `POST /v1/messages` | Anthropic Messages 格式的单轮文本请求，需带 `anthropic-version: 2023-06-01` |

三个接口都支持 `Authorization: Bearer <临时密钥>`。两个生成接口均支持 JSON 和 SSE 流式输出，每次请求都会创建独立会话。目前不支持多轮历史、系统提示词或客户端工具调用。请只把密钥交给可信的本机程序。

## 常见问题

| 遇到的情况 | 处理方法 |
| --- | --- |
| 找不到 `frontend` 目录 | 运行 `git branch --show-current` 确认当前分支是 `work`，并检查终端是否位于仓库根目录。 |
| Windows 编译时报找不到 `link.exe` | 在 Visual Studio Installer 中检查「使用 C++ 的桌面开发」和 Windows SDK，确认 Rust 使用 MSVC 工具链，再重新打开 PowerShell。 |
| 只看到浏览器里的「模拟预览」 | `npm run dev` 仅启动网页预览。请按上文编译并打开 `.exe` 或 `.app`。 |
| 应用提示「未找到 Kiro CLI」 | Windows 用 `Get-Command kiro-cli.exe`，macOS 用 `command -v kiro-cli` 检查安装位置。更新 PATH 后退出并重新打开 Kicooper。 |
| 在终端登录后，应用仍显示旧账户 | 点击「重新检测」，核对新账户后再启动代理。 |
| 本机端口不可用 | 在「偏好设置」里换一个未占用的端口，再启动代理并更新客户端地址。 |

[Apache License 2.0](LICENSE)
