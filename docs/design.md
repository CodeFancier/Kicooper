# Kicooper 历史设计提案与技术调研

本提案写于 2026-12-03，保留了手动网关的协议调研和早期验收计划。文中的终端管理界面、`kicooper ui` 和 `kicooper locate` 属于早期设想。当前应用从菜单栏启动，默认复用 Kiro CLI 登录，终端客户端为 `kp`。请按 [README](../README.md) 中的说明选择 CLI 代理或手动网关。

**首版交付目标**：用户在终端配置一个有权使用的 Kiro 上游，启动本机代理。两个客户端分别通过自己的原生协议完成同一个任务：提问 → 收到流式文本和工具调用 → 客户端执行工具 → 回传结果 → 收到最终答复。关闭管理界面后，正在生成的回答仍然继续。

## 1. 调研结论及选型

本次静态阅读了 `minpeter/kiro-lb` 的提交 `54d662b`，并对照 Codex 配置 schema 和 Anthropic SDK 的 Messages 定义。客户端及真实 Kiro 的联调留到可行性验证阶段。

| 调研对象 | 观察 | Kicooper 的取舍 |
|---|---|---|
| 客户端接入 | 参考项目为 Codex 配置 `wire_api = "responses"`，关闭 WebSocket；Claude Code 使用根地址和独立 bearer token。Codex 官方 schema 把 Responses 列为 provider 的 wire API。[接入实现](https://github.com/minpeter/kiro-lb/blob/54d662b123a02ef085e016e0ea57a1a4f9b1e7b7/src/client_setup.rs) · [Codex schema](https://github.com/openai/codex/blob/main/codex-rs/core/config.schema.json) | 分别实现 Responses 和 Messages。首版传输选 HTTP + SSE，暂缓 Chat Completions。 |
| 请求与流 | 参考项目将 Responses 转成 Chat 请求，再转换到 Kiro；共享流解析器把上游字节解析为文本、工具、停止原因等事件。Responses 转换器还处理同名工具和自定义工具。[请求转换](https://github.com/minpeter/kiro-lb/blob/54d662b123a02ef085e016e0ea57a1a4f9b1e7b7/src/convert_responses.rs) · [流解析](https://github.com/minpeter/kiro-lb/blob/54d662b123a02ef085e016e0ea57a1a4f9b1e7b7/src/stream_core.rs) | 两种入口直接映射到内部的消息与事件类型。显式保留调用 ID、块索引和顺序，避免中转时丢失协议语义。 |
| Anthropic 接口 | 官方 SDK 将生成与 token 计数发往两个独立端点，并定义了工具参数的增量类型。[Messages 源码](https://github.com/anthropics/anthropic-sdk-typescript/blob/main/src/resources/messages/messages.ts) | 分别验证生成、计数与工具参数分片。计数算法及误差需要独立验收。 |
| 运维与分发 | 参考项目提供多账号均衡、Web dashboard 和客户端配置工具，README 的独立二进制表列出 Windows 和 Linux。[项目说明](https://github.com/minpeter/kiro-lb/blob/54d662b123a02ef085e016e0ea57a1a4f9b1e7b7/README.md) | 首版定位单用户、单上游。采用原生终端界面，Windows 和 macOS 都建立自己的打包与真机验收流程。 |
| 回归测试 | 参考项目分别检查 SSE 成功、流中失败，并维护转换样例。[流结果测试](https://github.com/minpeter/kiro-lb/blob/54d662b123a02ef085e016e0ea57a1a4f9b1e7b7/tests/sse_outcome.rs) · [样例目录](https://github.com/minpeter/kiro-lb/tree/54d662b123a02ef085e016e0ea57a1a4f9b1e7b7/tools/golden/corpus) | 创建自己的合成样例，断言完整事件序列与第二轮请求内容。HTTP 200 仅表示流已建立。 |

Kicooper 仓库使用 Apache-2.0，参考项目声明 AGPL-3.0。首版从协议行为独立实现，测试数据也自行构造。参考实现里的 Kiro 字段和事件形状属于待验证的上游适配假设。[本仓库许可证](../LICENSE) · [参考项目许可证](https://github.com/minpeter/kiro-lb/blob/54d662b123a02ef085e016e0ea57a1a4f9b1e7b7/LICENSE)

## 2. 两个进程，一套发行包

```mermaid
flowchart LR
  C[Codex CLI] -->|Responses| D[Kicooper 数据面]
  A[Claude Code] -->|Messages| D
  D -->|经授权的推理请求| K[Kiro]
  T[终端 TUI] -->|本机管理 API| D
  D -->|读取凭据| S[操作系统凭据库]
  D -->|保存配置| F[用户配置目录]
```

建议用一个 Rust workspace、一个发行二进制和两个运行模式。`kicooper serve` 启动常驻数据面；`kicooper ui` 进入控制面。TUI 通过管理 API 查询、修改和排空服务，数据面自行持有连接池、凭据和生效配置。没有前端运行时依赖，也无需在每次推理时经过管理进程。

| 模块 | 职责与选型 |
|---|---|
| 数据面 | Tokio 驱动异步 I/O，axum 接入 HTTP，reqwest + rustls 复用上游 TLS 连接。协议适配层使用 serde 类型，分开组织 Responses、Messages、Kiro 的线缆格式。 |
| 转换核心 | 维护有序消息块、工具声明、调用与结果、可选用量、停止原因。独立于网络和终端，输入合成事件即可验证两个输出编码器。 |
| 控制面 | 选 Ratatui 绘制字符界面、Crossterm 处理键盘和窗口调整。Go + Bubble Tea 也能实现跨平台 TUI，但需要维护第二套构建链和管理 API 类型，首版优先共用 Rust。若“终端 GUI”后续指独立桌面窗口，可复用同一管理 API。[Ratatui](https://ratatui.rs/) · [Crossterm](https://github.com/crossterm-rs/crossterm) |

## 3. 客户端与上游契约

默认数据面地址建议为 `http://127.0.0.1:8317`。Codex 的自定义 provider 使用 `base_url = "http://127.0.0.1:8317/v1"`、`env_key = "KICOOPER_API_KEY"`、`wire_api = "responses"` 和 `supports_websockets = false`，启用该 provider 并选择已配置的模型别名。Claude Code 使用 `ANTHROPIC_BASE_URL=http://127.0.0.1:8317` 和 `ANTHROPIC_AUTH_TOKEN`。这些密钥只用于访问本机网关。TUI 展示对应客户端版本的配置片段，由用户选择应用。

| 对外接口 | 首版目标与边界 |
|---|---|
| `POST /v1/responses` | 处理完整历史的 `input`、`instructions`、流式/非流式输出与工具调用回传。使用无状态模式；对要求持久化或仅提交 `previous_response_id` 的请求给出参数错误。 |
| `POST /v1/messages` | 处理 `system`、有序内容块、`tools`、`tool_use` 和 `tool_result`；校验 `anthropic-version`，为目标 CLI 版本建立 beta 能力清单。影响语义且尚未支持的选项返回具名错误。 |
| `POST /v1/messages/count_tokens` | 与生成共享消息校验。先验证是否有受支持的计数来源；如采用本地估算，在界面标明算法，覆盖长上下文与工具 schema，测量误差后再开启。 |
| `GET /v1/models` | 从同一份已验证的模型映射生成客户端可读的目录。按客户端契约处理模型字段与分页；以两个实际客户端的模型选择结果验收。 |

**一次工具调用如何往返**。以只读工具 `read_file(path)` 为例。入口保留系统指令、有序历史和工具 schema。Kiro 适配器按已验证的上游格式组装历史、当前消息和工具定义；参考实现使用 `conversationState`、`currentMessage` 和 `userInputMessageContext`。将上游工具事件解码为包含调用 ID、名称、参数分片的有序事件。Responses 输出 `function_call`，下一轮用 `function_call_output.call_id` 配对；Messages 输出 `tool_use`，下一轮用 `tool_result.tool_use_id` 配对。客户端负责执行工具，代理只转换消息。历史回放必须能重建 ID 对应关系。若固定版本 Codex 声明命名空间或 custom 工具，需要验证无冲突的可逆名称映射及自由文本参数往返，才可声明该版本兼容。[上游请求结构参考](https://github.com/minpeter/kiro-lb/blob/54d662b123a02ef085e016e0ea57a1a4f9b1e7b7/src/convert_core.rs)

**流式状态机**。将网络分片、完整上游帧、协议事件分层解析；单次读取可能只有半帧，也可能包含多帧。Responses 文本按 `response.created → output_item.added → content_part.added → output_text.delta* → output_text.done → content_part.done → output_item.done → response.completed` 输出（中间事件省略 `response.` 前缀）。Messages 按 `message_start → content_block_start → content_block_delta* → content_block_stop → message_delta → message_stop` 输出。工具参数按调用分别累积并限长，结束时校验 JSON；用量字段区分上游报告与本地估算。异常 EOF、残缺参数和上游错误都进入失败分支；发送响应头后通过对应协议的失败事件结束流。非流式输出复用同一解析器，限制聚合大小。

**故障与能力协商**。未知模型或不支持的图像、服务端搜索等能力在请求进入上游前报错，指出具体字段。鉴权失败、限流、上游超时分别归因；限流时保留可信的重试等待时间。若无法判断上游是否已受理生成，不自动重放；已发出任何生成事件后禁止透明重试。客户端断开时取消该请求、释放并发名额，计入“取消”。首版兼容性按客户端版本与已通过的能力公布。

## 4. 控制面的操作与状态

首屏显示代理状态、监听地址、当前模型、活跃请求和最近一次失败原因。首次使用按“配置上游 → 验证凭据与模型 → 启动代理 → 查看客户端接入片段”操作。运行时可查看仅含请求 ID、协议、模型、耗时和结果的最近记录。配置页可编辑模型别名与并发上限。关闭 TUI 只断开管理连接；“停止服务”展示活跃请求数，确认后停止接单，等待现有请求结束或排空超时。Windows Terminal、macOS Terminal 均以方向键、Tab、Enter、Esc 操作，调整窗口后保留选中项，退出恢复终端模式。

管理面建议使用独立的 loopback HTTP 监听与独立随机令牌，端口由数据面分配并通过当前用户私有的运行信息文件发布。TUI 打开时先探测实例并握手确认 API 版本和实例 ID；离线时可启动同一可执行文件的 `serve` 子进程，脱离 TUI 生命周期。并发启动通过用户级实例锁互斥；陈旧记录以锁和握手判定。首配可先进入“仅管理可用”状态，验证成功后开放推理。启动失败在 TUI 保留原因，提供重试。

### 4.1 数据面交付给桌面端的 Admin API v1（提案）

数据面维护接口版本、配置校验、凭据引用解析、运行状态和排空逻辑。桌面 GUI 和终端 TUI 都作为客户端，通过同一套接口操作。模型请求始终直达数据端口的 `/v1/*`。管理请求使用独立的本机端口、JSON 和管理令牌；数据端口不挂载管理路由。首版状态更新采用轮询，例如窗口可见时每两秒读取一次，详情页按需读取请求摘要。状态取自内存快照，轮询不触发上游探测。

**发现与启动**。建议提供 `kicooper locate --json`，让桌面端通过随包分发的本地程序发现实例，避免依赖平台目录结构。成功时返回 `api_version`、`instance_id`、`admin_port` 和当前实例的 `admin_token`，桌面原生进程通过私有子进程管道读取，令牌仅存内存。若没有运行实例，返回具名结果 `not_running`；桌面端可启动独立的 `kicooper serve`，在有限等待时间内重新发现并读取状态。令牌随实例重启轮换。所有管理请求都带 `Authorization: Bearer <admin_token>`。使用 WebView 的桌面端由原生后台代发请求，凭据不进入页面。主版本不兼容时显示版本并暂停写操作。

| 接口（相对 `/admin/v1`） | 首版交互契约 |
|---|---|
| `GET /status` | 200，返回 `api_version`、`instance_id`、`state`（`setup_required / ready / draining`）、`active_requests`、`config_revision`、实际监听的 `data_url`（尚未监听时为 null）及最近一次上游探测状态和时间。离线由桌面端通过发现流程判定。 |
| `GET /config`、`PUT /config` | GET 返回 `revision` 和完整公开配置。PUT 提交 `expected_revision` 与完整配置，200 返回新版本和 `restart_required`。模型别名及并发上限热更新；降低上限时在途请求继续执行。端口变更先保存，重启后生效，当前地址以 status 为准。配置仅包含凭据引用。 |
| `POST /upstream/check` | 对当前已保存的配置做一次有时限的身份与模型访问探测，返回 `checked_revision`、`outcome` 和 `checked_at`。仅当探测成功且版本仍匹配时，允许处于首配状态的实例开放推理。上游账户授权方式在真实联调后另定。 |
| `GET /requests?limit=20` | 200，返回最近完成的请求摘要，按完成时间倒序，建议最多 100 条；每条含请求 ID、协议、模型、耗时和结果。正文、工具参数和密钥均不进入此列表。 |
| `POST /drain` | 202，返回 `state=draining` 和当前活跃数。停止接收新的推理请求，重复调用沿用同一次排空及其截止时间。现有流完成或排空超时后退出。关闭窗口只停止轮询；用户明确选择“停止服务”才发送此调用。 |

**并发编辑示例**。两个窗口都读到 revision 7。窗口 A 保存成功获得 8；窗口 B 带 7 保存时收到 HTTP 409，形如 `{"error":{"code":"revision_conflict","current_revision":8}}`。B 重新读取配置并让用户核对修改。保存响应丢失时也先回读配置与版本。配置校验失败返回 422 并标明字段路径；落盘失败返回 500 并保留原生效版本。缺少或无效管理令牌返回 401。桌面端按稳定的错误码处理，展示文案可独立本地化。

**双方联调门槛**。数据面负责提供契约样例与处理器测试，桌面端可先用相同样例模拟首配、就绪、配置冲突和排空。连上真实进程后，验证两个窗口只能成功提交同一版本一次、数据端口无法访问管理路由、重启后旧管理令牌失效，以及关窗重连前后同一条生成流正常完成。桌面框架的选择独立于这些验收条件。

配置文件存于平台用户配置目录，只保存模型映射、端口、限制及凭据引用。上游凭据交给 macOS Keychain 或 Windows Credential Manager；认证方式、刷新机制、适用账号和区域以获准使用的真实接入路径为准。本地数据令牌与管理令牌分开授权。保护运行文件须分别验证 Windows 用户 ACL 和 macOS 用户权限。默认日志省略提示词、工具参数、结果和认证头。

## 5. 性能预算与验收

首版最大的未知是上游能力及流事件语义。先用可控制首帧延迟、分片节奏和错误的模拟上游建立基线，再以获授权账户验证真实差异。Rust 的选型不等于性能结论。

| 场景 | 如何判定通过 |
|---|---|
| 转换与工具闭环 | 固定两个 CLI 的实际版本并记录配置。各跑两轮“读取临时文件并返回内容”，第二轮须携带同一调用 ID 和实际结果。对并行工具、重名工具、中文跨字节分片、流中失败做确定性回放。 |
| 并发、背压与取消 | 为连接池设置并发上限，为请求体、帧、队列和排队时间设置上限。模拟上游分别在 1、32 路并发下运行 5 分钟；加入慢读者与取消请求，验证内存趋稳、名额归还、其他流继续前进。 |
| 代理开销 | 同机 release 构建，用相同事件脚本比较直连模拟上游与经过代理的首个文本增量到达时间。记录负载、硬件、p50/p95、吞吐和峰值 RSS；初拟目标为 32 路并发下 p95 首文本延迟增量 ≤20 ms，真实 Kiro 网络延迟单独报告。 |
| 平台与管理 | Windows x64、macOS arm64 分别运行发行包，测试首次配置、密钥存取、关闭 TUI 后持续生成、重连、端口占用、排空和重启。macOS Intel、Windows ARM64 待取得对应机器后扩展。 |

## 6. 实施顺序与决策门槛

1. **可行性验证**。记录候选客户端版本、实际使用的输入项与请求头；确认 Kiro 的授权接入方式、模型清单、请求结构、工具和终止帧。在获授权的测试环境执行一轮文本与一轮工具调用。若接入方式或权限未确认，模拟上游可继续用于开发，真实兼容性保持待验证。
2. **数据面纵向切片**。先打通 Messages 的文本、工具和取消，再加 Responses 编码器、模型发现和计数验证。交付两种协议的合成样例、异常流测试以及固定版本 CLI 的端到端记录。
3. **本机控制面**。实现凭据库、配置版本、TUI 生命周期和排空。以两个平台上“全新配置到第一次成功回答”为交付检查。
4. **性能与发布**。运行上述对照基准，记录已验证的 OS/架构、CLI 版本、模型、功能限制和发行包校验和。多账号路由、远程管理、持久会话、自动写入客户端配置均延后，待首版有实际需求再设计。

## 7. 协议层方案复核

**首版建议采用进程内的 Rust 类型化转换，保留点对点直译作为性能对照。** 客户端继续使用各自支持的 HTTP/SSE；内部事件直接作为 Rust 值传给输出编码器。这样可以分别优化上游拆帧、语义转换和客户端编码。TUI 的管理连接不参与逐事件转发。这个选择依据是当前只有一个上游、两个客户端，以及两者必须共享的可靠性约束；吞吐排名仍需原型测量。

### 7.1 四个额外仓库给出的证据

| 仓库与固定版本 | 阅读结果 | 影响的设计决定 |
|---|---|---|
| jwadow/kiro-gateway · `a5292ca` | 请求侧定义了 UnifiedMessage、UnifiedTool；流侧区分读取分片、产生事件和聚合结果。解析器会对每个网络分片单独 UTF-8 解码并忽略错误，再搜索 JSON 模式。[请求类型](https://github.com/jwadow/kiro-gateway/blob/a5292ca04c7c6231e0b47673ac3f981f5a706e1e/kiro/converters_core.py) · [解析器](https://github.com/jwadow/kiro-gateway/blob/a5292ca04c7c6231e0b47673ac3f981f5a706e1e/kiro/parsers.py) · [流处理](https://github.com/jwadow/kiro-gateway/blob/a5292ca04c7c6231e0b47673ac3f981f5a706e1e/kiro/streaming_core.py) | 可复用“统一消息 + 增量事件”的分层思想。字节分片一直保存到完整帧，再严格解码载荷。该项目与 kiro-lb 有继承关系，两份代码不能独立证明上游契约。 |
| router-for-me/CLIProxyAPI · `1c0d1cd` | 按协议对注册请求、流式响应、非流式响应和计数转换；并行工具测试按内容块索引检查开始、增量、结束顺序。其大历史基准覆盖 16/64 轮、32 个工具并统计分配。[注册点](https://github.com/router-for-me/CLIProxyAPI/blob/1c0d1cd5fea1cb2aeda5a06358bf74ae9277a3cd/internal/translator/codex/claude/init.go) · [工具流测试](https://github.com/router-for-me/CLIProxyAPI/blob/1c0d1cd5fea1cb2aeda5a06358bf74ae9277a3cd/internal/translator/codex/claude/codex_claude_parallel_function_calls_test.go) · [请求基准](https://github.com/router-for-me/CLIProxyAPI/blob/1c0d1cd5fea1cb2aeda5a06358bf74ae9277a3cd/internal/translator/codex/claude/codex_claude_request_benchmark_test.go) | 点对点直译有可操作的参照。分别测长历史请求转换和逐事件输出，避免流很快却在请求解析阶段花掉首字延迟预算。 |
| maximhq/bifrost · `d8fd123` | Anthropic 适配器借助请求级状态将一个流事件映射成零到多个 Responses 事件；其截断测试用 HTTP 测试服务器制造流结束前的断连。[事件映射](https://github.com/maximhq/bifrost/blob/d8fd1232ded208ccc75aa7f4df84e861c2f82c4b/core/providers/anthropic/responses.go) · [截断测试](https://github.com/maximhq/bifrost/blob/d8fd1232ded208ccc75aa7f4df84e861c2f82c4b/core/providers/anthropic/streamtruncation_test.go) | 输出编码器需要独立状态机。即使连接在完整帧边界关闭，也要按该上游的完成契约判定整轮结果。 |
| smithy-lang/smithy-rs · `dddf8d3` | aws-smithy-eventstream 的帧实现检查长度、前导 CRC 和消息 CRC，测试数据包含错误校验和与非法头长度。[帧实现和测试](https://github.com/smithy-lang/smithy-rs/blob/dddf8d3f18c8dad84fb10f32b882af1f990d4665/rust-runtime/aws-smithy-eventstream/src/frame.rs) | 若授权接入的 Kiro 返回标准 AWS EventStream，优先验证这个 Rust 库。网关另设帧大小和累计缓冲上限；Kiro 的事件名、工具语义和成功结束条件仍由上游适配器解释。 |

**一个可复核的小实验。** 对 UTF-8 载荷 `{"content":"读A🙂"}` 的 22 个字节遍历全部 21 个双分片切点。分别解码两段、忽略错误再拼接，有 5 个切点丢字，且得到的 JSON 仍可解析。先拼接字节再严格解码，21 个切点均还原原文。这是对解码策略的本地实验，未运行上述网关。回归用例应比较最终文本和工具参数值，仅验证 JSON 合法会漏掉这类错误。

### 7.2 三条可实现的转换路径

| 路径 | 每次生成经过什么 | 性能与可靠性取舍 | 采用条件 |
|---|---|---|---|
| A · 协议对直译 | Messages ↔ Kiro、Responses ↔ Kiro 各一套，底层共用帧解码 | 可直接写目标字段，减少中间对象。工具顺序、错误归因和取消行为容易在两条路径间出现差异。 | 作为基准对照；某一热点路径有可重复的端到端收益且通过同一套回放时，引入局部特化。 |
| B · 类型化消息与事件 | 请求转为有序消息块再构造 Kiro 请求；响应方向为 Kiro 帧 → 事件 → 客户端编码器 | 工具关联、终止判定、计量可共用；类型要保留两个客户端的特有信息。多一层枚举分派，长历史若深拷贝仍会很贵。 | 首版主线。按生命周期移动或借用载荷，只在最终输出边界序列化。 |
| C · 以 Chat Completions 作中间协议 | Responses 或 Messages → Chat 模型 → Kiro，响应沿相反方向转换 | 可以复用现有 Chat 适配器；Responses 的 item/call ID、custom 工具与 Messages 的块边界需额外状态还原。若中间还生成 JSON/SSE 字节，会增加编码与解析。 | 已有经过验证的 Chat 组件且覆盖目标 CLI 的工具语义时再评估。kiro-lb 的 Responses 路径可用作行为对照。 |

**将传输选型和语义选型分开。** HTTP/1.1 长连接 + SSE 足以作为两种客户端的共同基线，后续可在支持的链路测试 HTTP/2 多路复用。升级到 WebSocket 需要另行验证 Codex 的续轮、取消与断线语义，对 Claude Code 的 Messages 入口仍需保留 SSE。在同进程数据面引入 gRPC/Protobuf 会增加一次协议边界，等出现多进程或远端适配器需求时再评估。

### 7.3 实现路径 B 时需要守住的约束

- **读取有界。** 每请求只维护帧解码状态、活跃工具及其索引、当前编码状态。按字节限制单帧、待发数据和工具参数总量；先检查声明长度再扩大缓冲区。优先让下游写入驱动上游读取。若必须解耦，使用有界队列，慢读者超过写入超时后取消并归还名额。
- **工具可以交错。** 以轮次内稳定的调用标识归属参数分片，分别保存上游 ID、Responses 的 item ID 和 call ID、Messages 的块索引。若上游并行交错而目标客户端要求顺序闭块，短暂缓冲后续块并计入同一字节预算；超限显式失败。相同文本可以连续合法出现，避免按内容去重。
- **时间与结果分别记录。** 至少记录上游响应头、首个有效文本或工具增量、协议终态、下游关闭四个时间点。心跳只影响连接活性判断。头后断连、校验失败、工具 JSON 未闭合、取消分别记录；每轮只能有一个终态。上游正常完成的证据须由真实接入的样例确认。

### 7.4 用什么结果决定是否改选

先做 A、B 两个最小原型，共享同一个模拟 Kiro、帧解码器、HTTP 栈和回放集。每个原型都实现文本、一次工具往返与中途失败。若使用 C 做对照，也须通过相同用例后再比较快慢。

1. **先验语义。** 同一载荷分别逐字节、随机拆分、合并多帧；包含连续相同文本、两个交错工具、校验和错误和半帧 EOF。比较两个入口的规范化事件轨迹、最终文本、第二轮工具结果与终态。固定随机种子，忽略运行时生成的随机 ID 值，校验其唯一性与前后关联。
2. **分开测 CPU 与等待。** 在 release 构建中单独测 16/64 轮历史与 32 个工具的请求转换，报告耗时、处理字节数与分配量；再回放短文本分片和较大工具参数，报告事件吞吐及峰值缓冲。端到端沿用第 5 节的 1/32 路、5 分钟基线，在同机同负载下交替运行多次，记录 p95/p99 首有效增量延迟、CPU、峰值 RSS、取消后的名额释放时间及波动范围。
3. **按门槛取舍。** 丢字、错配调用、虚报成功或缓冲无界的实现直接淘汰。B 若通过语义测试和第 5 节的延迟预算，保留 B。若超预算，先定位请求复制、帧解码或输出排队的占比；只有 A 在相同正确性约束下稳定改善对应热点、且改善超过重复运行的波动，才替换该段。当前没有 A/B 吞吐或尾延迟的实测排名。
