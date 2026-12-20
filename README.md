# Kicooper
kiro-cooper(Kicooper) is a small proxy that connects Claude and Codex to Kiro’s backend API. Imagine a cooper in the middle, tending the staves and keeping the hoops snug, so every request can flow through.

## 运行 Rust 后端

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
| `KICOOPER_UPSTREAM_TOKEN` | 发往上游的 bearer token。配置临时令牌时，到期后须更新并重启。 |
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

管理端口使用独立的 bearer token。管理接口包含 `GET /admin/v1/status`、`GET /admin/v1/requests?limit=100`、`GET /admin/v1/usage` 和 `POST /admin/v1/drain`。状态中的 `ready` 表示本机可以接单，`upstream_check.outcome` 当前为 `unchecked`。排空期间服务拒绝新推理请求并给在途请求最多 30 秒完成。配置来自启动环境；实例发现、配置热更新和凭据库属于设计中的后续接口。

真实 Kiro 的身份验证、结束帧和两款 CLI 的版本兼容性仍需授权环境验证。当前适配器要求成功流携带明确的停止原因，缺失终态会向客户端报告失败。设计及验收目标见[后端设计文档](docs/design.md)。

## 悬浮工具栏

![Kicooper 悬浮工具栏交互演示：启动模拟网关，浏览模型、请求日志和用量，再切换到账户面板](docs/dock-demo.gif)

进入 `frontend` 目录运行 `npm ci` 和 `npm run dev`，打开终端打印的本机地址。`npm run build` 执行类型检查并生成静态文件。

点击层叠图标打开「模型」。桌面端列出网关配置的客户端模型 ID，按映射的上游 ID 匹配模型名称、最大输入 token 数、额度消耗倍率和使用场景。资料来自上游的 `ListAvailableModels`，缺失数值显示「—」。倍率表示相对消耗，账户的月度额度和余额取决于订阅。浏览器默认展示运行中的模拟网关，打开 `/?demo` 可从模拟启动开始体验。[AWS 模型字段定义](https://github.com/aws/amazon-q-developer-cli/blob/15cc8f3cd18c4272925ce1c7053268eedff1ea0a/crates/amzn-codewhisperer-client/src/types/_model.rs) · [Kiro 套餐与额度](https://kiro.dev/pricing/)

### 设计思路

- **快速切换。** 拖动工具栏空白处或面板标题栏可移动窗口。用 ⌘ / Ctrl 加数字 1 到 5 切换面板，按 Esc 收起。图钉可让面板在切换应用时保持展开。
- **让状态一眼可见。** 网关启动后，状态区的线束开始流动，有活跃请求时加快。展开手动配置时，状态区收成一行。界面跟随系统外观和减少动态效果设置。
- **快速定位请求。** 可按结果筛选日志，用上下方向键切换请求并查看详情。模型面板支持按名称、ID 或别名搜索。

桌面「账户」面板自动关联当前系统用户已登录的 Kiro CLI，显示登录方式和可用的邮箱。重新打开面板或点击刷新会同步 CLI 的当前身份；取消关联只影响本应用。macOS 支持 Homebrew、用户安装目录和 PATH，Windows 支持原生 `kiro-cli.exe` 的用户安装目录、系统安装目录和 PATH。身份读取使用 `kiro-cli whoami --format json`。此关联用于账户面板，HTTP 网关使用网关面板单独配置的上游访问令牌。手动添加的账户资料保存在本机。Dock、账户列表和类型选择器分别改编自 Bencho 的 Magnifying dock、Huddle 和 Image accordion。[组件许可](frontend/public/licenses/)

### 本地 macOS 桌面预览

安装 Rust stable 和 Xcode Command Line Tools 后，在 `frontend` 目录运行 `npm ci`，然后执行：

```sh
npm run tauri -- build --bundles app
open src-tauri/target/release/bundle/macos/Kicooper.app
```

预览窗口加载随应用打包的悬浮工具栏，可独立于 Vite 开发服务运行。点击 Dock 的「网关」并填写模型 ID、Kiro 生成端点、上游访问令牌和供本机客户端使用的 API 密钥，再点「启动网关」。已由应用进程环境提供的字段会自动使用。点击「停止网关」可让当前应用启动的网关停止接单并等待在途请求结束。重启时需重新填写临时配置。若单独运行命令行网关，可为桌面进程设置同一管理端口和管理令牌以读取该实例。

「日志」显示最近 100 条已结束的上游推理请求。「用量」累计本次实例运行期间的完成、失败、取消数以及上游实际报告的输入和输出 Token。输入总数包含缓存读取和写入。Messages 分列未缓存输入与缓存计数，Responses 在输入总数中包含缓存，并在 `input_tokens_details.cached_tokens` 中列出已报告的读取量。面板打开时每三秒刷新，也可手动刷新。

### CC Switch 与模型映射

在桌面网关运行时，打开「网关 → 客户端接入」，选择 Codex CLI 或 Claude Code 和客户端模型，点击「添加到 CC Switch」。在 CC Switch 的确认窗口保存 KiCooper 供应商，也可以选择立即启用。导入使用当前监听地址和本地 API 密钥。连接独立运行的网关时，桌面进程还需设置对应的 `KICOOPER_API_KEY`。[CC Switch 导入协议](https://github.com/farion1231/cc-switch/blob/main/docs/guides/deeplink-site-integration-guide-en.md)

点击客户端模型右侧的「＋」展开「添加模型或映射」，填写上游支持的模型 ID。别名留空会添加同名模型，填写别名后客户端就可以用它发起请求。再次保存同一别名会更新目标。映射立即生效，桌面端会将其保存在应用配置目录的 `models.json`。独立运行网关时，可用 `KICOOPER_MODELS_FILE` 指定持久化文件，否则映射仅在本次运行中有效。数据接口 `GET /v1/models` 返回可选模型，请求日志记录客户端模型和上游模型。
