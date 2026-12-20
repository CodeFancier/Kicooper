# KiCooper · Kiro Proxy

桌面端默认使用本机的 Kiro CLI 登录。已有上游端点和令牌，或需要多账户调度时，可从「偏好设置 → 手动网关」进入独立的 HTTP 网关。切换界面会保留各自的运行状态。

## 用 Kiro CLI 启动本机代理

<img src="docs/kiro-proxy.png" alt="Kiro Proxy 运行面板，使用模拟身份和请求数据" width="500">

1. 安装支持 [ACP V3](https://kiro.dev/docs/cli/v3/acp-migration/) 的 Kiro CLI。在终端执行 `kiro-cli login`，已经登录可直接打开桌面应用。构建方法见下文的「macOS 从源码编译并启动」。
2. 在菜单栏点击双向箭头，核对当前账户，点击「开启本机代理」。默认地址为 `127.0.0.1:8337`。启动时建立 CLI 会话并验证本地模型列表，这两步都不提交提示词。
3. 点击「单轮对话」可直接提问。要在本机程序里使用，打开「Responses」或「Messages」，选择模型并复制临时密钥和示例。提交提示词可能消耗 Kiro 额度。
4. 收起窗口后代理继续运行。在首页关闭开关即可停止。每次启动都会生成新密钥。检测到账户变化后，旧密钥失效，需要重新确认账户。

### 终端客户端 kp

在仓库根目录构建客户端。先用 zsh 执行以下两行，在 `read` 等待时粘贴「复制密钥」取得的本地密钥并回车。输入不会回显。

```sh
cargo build --release --locked --bin kp
read -rs KICOOPER_API_KEY
```

在同一终端中执行下列命令。若在偏好设置中更改过端口，请将 `KICOOPER_CLI_PORT` 设为对应端口。以下检查只访问本机的 `GET /v1/models`。

```sh
export KICOOPER_API_KEY
./target/release/kp check
./target/release/kp models
```

以下示例会发送一次真实请求，并将流式回复写入标准输出。使用完毕后可执行 `unset KICOOPER_API_KEY`。

```sh
printf '%s' '解释什么是递归' | ./target/release/kp ask --model kiro-default
```

### CLI 模式的能力与边界

- `POST /v1/responses` 与 `POST /v1/messages` 接收单条用户文本，支持 JSON 和 SSE。Messages 需要 `anthropic-version: 2023-06-01`，其 `max_tokens` 仅做格式校验，CLI 不保证按此截断。默认模型别名 `kiro-default` 跟随 CLI。模型列表取决于当前登录和 CLI 返回的选项。
- 每次请求在空的临时目录中建立独立会话，发送前再次核对 CLI 身份。暂不支持多轮历史、系统提示词、外部工具或完整的 Codex CLI、Claude Code 工作流。
- 代理拒绝客户端权限与工具请求，并在 CLI 声明支持时请求开启命令沙盒。Kiro 自身仍是带内置工具的 Agent，命令沙盒不能隔离整个进程。只把密钥交给可信的本机程序。
- 「最近活动」只在内存中保留最近 30 笔请求的元数据。Kiro CLI 自身的会话记录由 CLI 管理。常规测试使用模拟进程，真实账户的握手与推理测试默认跳过。

## 手动网关 · 运行 Rust 后端

已有 Rust stable 和 Cargo 的机器可在仓库根目录运行：

```sh
cargo test --locked
cargo run --locked -- serve
```

测试命令会自行启动模拟 Kiro 和真实代理进程。启动服务前需在进程环境中设置下列变量。

| 环境变量 | 用途 |
|---|---|
| `KICOOPER_MODEL` | 对两个客户端发布的模型 ID，原样传给上游。 |
| `KICOOPER_UPSTREAM_URL` | 有权访问的完整 Kiro 生成端点。远端使用 HTTPS，本机模拟允许 HTTP。 |
| `KICOOPER_UPSTREAM_TOKEN` | 发往上游的 bearer token。令牌到期后可在「账户 → 调度账户」中更新，本次运行立即生效。 |
| `KICOOPER_API_KEY`、`KICOOPER_ADMIN_TOKEN` | 分别用于本机模型接口和管理接口，设置两个不同的随机值。 |
| `KICOOPER_PROFILE_ARN` | 可选。需要指定 Kiro profile 时设置。 |
| `KICOOPER_PORT`、`KICOOPER_ADMIN_PORT`、`KICOOPER_MAX_CONCURRENCY` | 可选。默认分别为 8317、8318、32。 |

两个监听器均绑定在 127.0.0.1。示例请求使用当前 shell 中的本机模型密钥，模型名换成配置值。

```sh
curl -N http://127.0.0.1:8317/v1/responses \
  -H "Authorization: Bearer $KICOOPER_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model":"YOUR_MODEL_ID","input":"你好","stream":true,"store":false}'
```

数据接口包括 `POST /v1/messages`、`POST /v1/responses` 和 `GET /v1/models`。Messages 请求使用 `anthropic-version: 2023-06-01`，鉴权支持 bearer 或 `x-api-key`；Responses 客户端可提交完整历史与函数结果。已通过本地回放验证的范围为纯文本、顺序工具调用、SSE 与非流式 JSON。交错工具、客户端 beta 功能、token 计数和持久会话仍待实现。Messages 缺少上游用量时使用 0 占位。请求中的输出 token 上限转发为上游 `inferenceConfig.maxTokens`，实际端点对该字段的支持仍待联调确认。

本机数据端口提供两个只读发现入口。`GET /llms.txt` 返回客户端接入说明，`GET /.well-known/agent.json` 返回实际监听地址、接口和鉴权方式。两者可直接读取，当前模型 ID 需通过带密钥的 `GET /v1/models` 获取。

管理端口使用独立的 bearer token。可通过 `GET /admin/v1/status`、`GET /admin/v1/requests?limit=100` 和 `GET /admin/v1/usage` 查询状态、日志和用量。`/admin/v1/models`、`/admin/v1/accounts` 和 `/admin/v1/keys` 分别支持 GET 查询与 POST 管理。账户、密钥和模型启停操作需传入当前状态中的 `instance_id`。`POST /admin/v1/drain` 触发排空。状态中的 `ready` 表示本机可以接单，`upstream_check.outcome` 当前为 `unchecked`。排空期间服务拒绝新推理请求并给在途请求最多 30 秒完成。网关不会将临时令牌、附加密钥或请求日志写入模型配置文件。

真实 Kiro 的身份验证、结束帧和两款 CLI 的版本兼容性仍需授权环境验证。当前适配器要求成功流携带明确的停止原因，缺失终态会向客户端报告失败。设计及验收目标见[后端设计文档](docs/design.md)。

## 手动网关的悬浮工具栏

![KiCooper 模拟演示，启动网关并依次查看客户端接入、模型目录、失败日志、账户池、密钥和用量](docs/dock-demo.gif)

进入 `frontend` 目录运行 `npm ci` 和 `npm run dev`，打开终端打印的本机地址。`npm run build` 执行类型检查并生成静态文件。

浏览器默认预览运行中的 CLI 代理，打开 `/?cli=ready` 可体验登录后的启动操作。`/?demo=running`、`/?demo` 和 `/?demo=setup` 分别展示手动网关的运行、停止与首次配置界面。网页预览使用模拟数据，请勿输入真实凭据。

点击层叠图标打开「模型」。桌面端列出网关配置的客户端模型 ID，按映射的上游 ID 匹配模型名称、最大输入 token 数、额度消耗倍率和使用场景。资料来自上游的 `ListAvailableModels`，缺失数值显示「—」。倍率表示相对消耗，账户的月度额度和余额取决于订阅。[AWS 模型字段定义](https://github.com/aws/amazon-q-developer-cli/blob/15cc8f3cd18c4272925ce1c7053268eedff1ea0a/crates/amzn-codewhisperer-client/src/types/_model.rs) · [Kiro 套餐与额度](https://kiro.dev/pricing/)

### 设计思路

- **快速切换。** 拖动工具栏空白处或面板标题栏可移动窗口。用 ⌘ / Ctrl 加数字 1 到 6 切换面板，按 Esc 收起。图钉可让面板在切换应用时保持展开。
- **让状态一眼可见。** 网关启动后，状态区的线束开始流动，有活跃请求时加快。点击请求数、失败数、模型数或已用额度可进入相应面板。界面跟随系统外观和减少动态效果设置。
- **快速定位请求。** 按结果筛选后，可按账户名、密钥名称、模型或请求 ID 搜索日志，用上下方向键切换请求。模型面板支持按名称、ID 或别名搜索。

### 多账户与客户端密钥

- **调度账户**使用当前网关的上游端点。启动时提供的令牌对应默认账户。额外账户可单独指定 Profile ARN。支持暂停、恢复、更新令牌和移除附加账户。所有变更只在本次运行内生效。
- **自动负载均衡**优先分配给活跃请求最少的可用账户，负载相同时轮流分配。固定模式只用指定账户，暂停或移除它后切回自动。没有可用账户时，新推理请求返回 HTTP 503。
- **故障处理**只影响后续分配。网关不会重放失败请求。HTTP 401 或 403 会让账户等待更新令牌，429 冷却 30 秒，超时、连接失败或服务端错误冷却 10 秒。冷却结束后自动恢复。
- **客户端密钥**支持为不同客户端生成独立的本地 API 密钥，查看请求数及最近使用时间，停用、恢复或吊销。明文只在创建成功时显示一次。附加密钥随网关实例退出而清除。客户端密钥没有管理权限。默认密钥受保护，修改它需要重启网关。
- **用量**的运行概览统计整个实例，分组分析按模型、账户或密钥汇总最近 100 笔已结束请求。只有上游实际报告的 Token 和 Credits 才计入，未报告显示「—」，报告为零时显示 0。

桌面「账户 → 本机资料」会关联当前系统用户已登录的 Kiro CLI，显示登录方式和可用的邮箱。重新打开面板或点击刷新会同步 CLI 的当前身份。取消关联只影响本应用。macOS 支持 Homebrew、用户安装目录和 PATH，Windows 支持原生 `kiro-cli.exe` 的用户安装目录、系统安装目录和 PATH。身份读取使用 `kiro-cli whoami --format json`。此关联用于账户面板，HTTP 网关使用网关面板单独配置的上游访问令牌。手动添加的账户资料保存在本机。Dock、账户列表和类型选择器分别改编自 Bencho 的 Magnifying dock、Huddle 和 Image accordion。[组件许可](frontend/public/licenses/)

## macOS 从源码编译并启动

安装 Rust stable 和 Xcode Command Line Tools 后，在 `frontend` 目录运行 `npm ci`，然后执行：

```sh
npm run tauri -- build --bundles app
open src-tauri/target/release/bundle/macos/Kicooper.app
```

启动后会检测本机 Kiro CLI 身份。默认由用户点击「开启本机代理」后才开始监听回环地址，也可在偏好设置中启用自动开启。点击菜单栏的双向箭头可以显示或收起窗口，右键菜单可以退出应用。

### 桌面端的手动网关

打包后的应用可独立于 Vite 开发服务运行。从「偏好设置 → 手动网关」进入悬浮工具栏。打开「网关」并填写 Kiro 生成端点和上游访问令牌。点击「获取模型」选择默认模型，或手动输入模型 ID。填写或生成本地 API 密钥，保存密钥后点击「启动网关」。已由应用进程环境提供的字段会自动使用。点击「停止网关」可让当前应用启动的网关停止接单并等待在途请求结束。重启时需重新填写临时配置。若单独运行命令行网关，可为桌面进程设置同一管理端口和管理令牌以读取该实例。

「日志」显示最近 100 条已结束的上游推理请求。失败记录会显示脱敏的原因和排查建议。输入总数包含缓存读取和写入。Messages 分列未缓存输入与缓存计数，Responses 在输入总数中包含缓存，并在 `input_tokens_details.cached_tokens` 中列出已报告的读取量。面板打开时每三秒刷新，也可手动刷新。

### CC Switch 与模型映射

在桌面网关运行时，从「模型 → 上游目录」启用模型，或在「已启用」中停用非默认映射。点击「接入」会预选该模型。也可在「网关 → 客户端接入」直接选择 Codex CLI 或 Claude Code。接入检查用默认本地密钥访问本机的 `GET /v1/models`，验证当前实例、鉴权和所选模型，不发送上游推理请求。手动接入时，按面板说明设置 `KICOOPER_API_KEY` 并复制配置。使用 CC Switch 时点击「添加到 CC Switch」。在 CC Switch 的确认窗口保存 KiCooper 供应商，也可以选择立即启用。导入使用当前监听地址和本地 API 密钥。连接独立运行的网关时，桌面进程还需设置对应的 `KICOOPER_API_KEY`。[CC Switch 导入协议](https://github.com/farion1231/cc-switch/blob/main/docs/guides/deeplink-site-integration-guide-en.md)

点击客户端模型右侧的「＋」展开「添加模型或映射」，填写上游支持的模型 ID。别名留空会添加同名模型，填写别名后客户端就可以用它发起请求。再次保存同一别名会更新目标。映射立即生效，桌面端会将其保存在应用配置目录的 `models.json`。独立运行网关时，可用 `KICOOPER_MODELS_FILE` 指定持久化文件，否则映射仅在本次运行中有效。数据接口 `GET /v1/models` 返回可选模型，请求日志记录客户端模型和上游模型。
