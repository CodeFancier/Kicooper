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

管理端口使用独立的 bearer token。桌面端目前可调用 `GET /admin/v1/status`、`GET /admin/v1/requests?limit=20` 和 `POST /admin/v1/drain`。状态中的 `ready` 表示本机可以接单，`upstream_check.outcome` 当前为 `unchecked`。排空期间服务拒绝新推理请求并给在途请求最多 30 秒完成。配置来自启动环境；实例发现、配置热更新和凭据库属于设计中的后续接口。

真实 Kiro 的身份验证、结束帧和两款 CLI 的版本兼容性仍需授权环境验证。当前适配器要求成功流携带明确的停止原因，缺失终态会向客户端报告失败。设计及验收目标见[后端设计文档](docs/design.md)。

## 悬浮工具栏

进入 `frontend` 目录运行 `npm ci` 和 `npm run dev`，打开终端打印的本机地址。`npm run build` 执行类型检查并生成静态文件。

### 设计思路

- **让出桌面空间。** 启动时只显示一条紧凑的 Dock。按住空隙即可拖动，悬停时左上角浮出关闭按钮。功能面板从对应图标向上展开，再次点击或按 Esc 即可收回。
- **用形状识别账户。** 在 You 中添加账户时，云朵、单色 G、猫形和办公楼分别对应 AWS Builder ID、Google、GitHub 和组织账户（IAM Identity Center）。统一的线条和大字让四个入口在窄卡片上也容易辨认。
- **把空间给当前选项。** 手风琴总宽固定。悬停或键盘聚焦时，当前卡片展开为深底白字，名称转为横排，其余卡片仍可选择。点击后才显示该类型的表单。

账户资料保存在本机，真实登录授权尚未接入。Dock、账户列表和类型选择器分别改编自 Bencho 的 Magnifying dock、Huddle 和 Image accordion。[组件许可](frontend/public/licenses/)

### 本地 macOS 桌面预览

安装 Rust stable 和 Xcode Command Line Tools 后，在 `frontend` 目录运行 `npm ci`，然后执行：

```sh
npm run tauri -- build --bundles app
open src-tauri/target/release/bundle/macos/Kicooper.app
```

预览窗口加载随应用打包的悬浮工具栏，可独立于 Vite 开发服务运行。网关服务仍按上方 Rust 后端说明单独启动。
