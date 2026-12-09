import { useEffect, useState, type FormEvent } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { Alert, Button, Card, Chip, FieldError, Form, Input, Label, ListBox, Spinner, TextField, ToggleButton, ToggleButtonGroup } from "@heroui/react";
import { Check, Copy, Play, RefreshCw } from "lucide-react";
import brand from "../assets/kicooper-logo-transparent.png";
import { preview, previewResource, startPreview } from "./gatewayPreview";
import { ProviderSettings } from "./ProviderSettings";
import "./GatewayPanels.css";

type Setup = { model: boolean; upstreamUrl: boolean; upstreamToken: boolean; apiKey: boolean };
type GatewayStatus = { state: "stopped"; model?: string; port?: string; needs: Setup } |
  { state: "ready" | "draining"; data_url: string; active_requests: number; model?: string; model_mappings?: Record<string, string> };
type RequestRecord = { upstream_model?: string; id: string; model: string; protocol: string; duration_ms: number; outcome: string; finished_at_ms?: number };
type RequestLog = { requests: RequestRecord[] };
type Usage = { requests: number; completed: number; failed: number; cancelled: number;
  input_tokens: number; output_tokens: number; input_reports: number; output_reports: number };

function useGateway<T>(resource: "status" | "logs" | "usage" | "models") {
  const [revision, setRevision] = useState(0);
  const [result, setResult] = useState<{ data?: T; error?: string }>({});
  useEffect(() => {
    let current = true;
    let timer: number;
    if (!isTauri() && !preview) {
      setResult({ error: "请在 KiCooper 桌面端连接本机网关" });
      return;
    }
    async function read() {
      try {
        const data = preview ? previewResource(resource) as T : await invoke<T>("read_gateway", { resource });
        if (current) setResult({ data });
      } catch (error) {
        if (current) setResult({ error: String(error) });
      } finally {
        if (current && !preview && resource !== "models") timer = window.setTimeout(read, 3000);
      }
    }
    void read();
    return () => { current = false; window.clearTimeout(timer); };
  }, [resource, revision]);
  return { ...result, refresh: () => setRevision(value => value + 1) };
}

function GatewayFeedback({ error, loading }: { error?: string; loading: string }) {
  if (error) return <Alert status="warning" role="alert">
    <Alert.Indicator /><Alert.Content><Alert.Description>{error}</Alert.Description></Alert.Content>
  </Alert>;
  return <p className="gateway-loading" role="status">
    <Spinner size="sm" color="current" aria-hidden="true" />{loading}
  </p>;
}

function StartForm({ needs, onStarted }: { needs: Setup; onStarted: () => void }) {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  async function start(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending) return;
    const fields = new FormData(event.currentTarget);
    const value = (name: keyof Setup) => String(fields.get(name) ?? "").trim();
    setError("");
    setPending(true);
    try {
      if (preview) startPreview();
      else await invoke("start_gateway", { model: value("model"), upstreamUrl: value("upstreamUrl"),
        upstreamToken: value("upstreamToken"), apiKey: value("apiKey") });
      onStarted();
    } catch (cause) {
      setError(String(cause));
    } finally {
      setPending(false);
    }
  }
  return <Form className="gateway-setup" onSubmit={start} autoComplete="off">
    {needs.model && <TextField name="model" isRequired><Label>模型 ID</Label><Input /><FieldError /></TextField>}
    {needs.upstreamUrl && <TextField name="upstreamUrl" type="url" isRequired>
      <Label>Kiro 生成端点</Label><Input placeholder="https://…" /><FieldError />
    </TextField>}
    {needs.upstreamToken && <TextField name="upstreamToken" type="password" isRequired>
      <Label>上游访问令牌</Label><Input /><FieldError />
    </TextField>}
    {needs.apiKey && <TextField name="apiKey" type="password" isRequired>
      <Label>本地 API 密钥</Label><Input placeholder="为本机客户端设置密钥" /><FieldError />
    </TextField>}
    {error && <p role="alert">{error}</p>}
    <Button className="primary-action" type="submit" isDisabled={pending}><Play size={16} fill="currentColor" />{pending ? "启动中…" : "启动网关"}</Button>
  </Form>;
}

function Brand({ small = false }: { small?: boolean }) {
  return <div className={small ? "panel-brand small" : "panel-brand"}>
    <img src={brand} alt="" /><strong>KiCooper</strong>
  </div>;
}

function CopyButton({ text, label }: { text: string; label: string }) {
  const [result, setResult] = useState<"idle" | "copied" | "error">("idle");
  useEffect(() => {
    if (result === "idle") return;
    const timer = window.setTimeout(() => setResult("idle"), 2200);
    return () => window.clearTimeout(timer);
  }, [result]);
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setResult("copied");
    } catch { setResult("error"); }
  }
  return <Button type="button" size="sm" className="copy-action" onPress={copy} aria-live="polite">
    {result === "copied" ? <Check size={15} /> : <Copy size={15} />}
    {result === "copied" ? "已复制" : result === "error" ? "复制失败，重试" : label}
  </Button>;
}

function ClientConnection({ data, refresh }: { refresh: () => void; data: Extract<GatewayStatus, { data_url: string }> }) {
  const [client, setClient] = useState<"Codex CLI" | "Claude Code">("Codex CLI");
  const [selected, setSelected] = useState("");
  const model = selected && data.model_mappings && Object.hasOwn(data.model_mappings, selected) ? selected : data.model ?? "";
  const url = data.data_url.replace(/\/$/, "");
  const snippet = client === "Codex CLI"
    ? [...(model ? [`model = ${JSON.stringify(model)}`] : []), 'model_provider = "kicooper"', '', '[model_providers.kicooper]', 'name = "KiCooper"',
      `base_url = "${url}/v1"`, 'env_key = "KICOOPER_API_KEY"', 'wire_api = "responses"',
      'supports_websockets = false'].join("\n")
    : [`export ANTHROPIC_BASE_URL="${url}"`, 'export ANTHROPIC_AUTH_TOKEN="$KICOOPER_API_KEY"',
      ...(model ? [`export ANTHROPIC_MODEL='${model.replaceAll("'", "'\\''")}'`] : [])].join("\n");
  return <Card className="gateway-card connection">
    <aside className="connection-status">
      <img src={brand} alt="KiCooper" />
      <div><strong><i className="gateway-led" data-ready={data.state === "ready"}/>
        {data.state === "ready" ? "网关运行中" : "网关正在排空"}</strong>
        <code>{url.replace(/^https?:\/\//, "")}</code>
        <small>进行中的请求 · {data.active_requests}</small>
      </div>
    </aside>
    <section className="connection-body">
      <h2>客户端接入</h2>
      <ToggleButtonGroup className="client-picker" aria-label="选择客户端" selectionMode="single"
        disallowEmptySelection selectedKeys={[client]} onSelectionChange={keys => {
          const next = [...keys][0];
          if (next === "Codex CLI" || next === "Claude Code") setClient(next);
        }}>
        {(["Codex CLI", "Claude Code"] as const).map(name =>
          <ToggleButton key={name} id={name} size="sm">{name}</ToggleButton>)}
      </ToggleButtonGroup>
      {data.model_mappings && <ProviderSettings key={client} client={client === "Codex CLI" ? "codex" : "claude"} model={model}
        mappings={data.model_mappings} ready={data.state === "ready"} select={setSelected} refresh={refresh} />}
      <details className="connection-detail" open={data.model_mappings ? undefined : true}>
      <summary>手动配置</summary>
      <pre><code>{snippet}</code></pre>
      <p className="gateway-note">{client === "Codex CLI" ? "合并到 ~/.codex/config.toml。" : "在启动 Claude Code 的终端中运行。"}请先设置 KICOOPER_API_KEY。</p>
      <CopyButton key={snippet} text={snippet} label="复制配置" />
      </details>
    </section>
  </Card>;
}

export function StartPanel() {
  const { data, error, refresh } = useGateway<GatewayStatus>("status");
  if (data && data.state !== "stopped") return <ClientConnection data={data} refresh={refresh} />;
  const needsSetup = data && Object.values(data.needs).some(Boolean);
  return <Card className="gateway-card launch">
    <Brand />
    <div className="launch-title"><span>本机网关</span>
      <h1>{data ? (needsSetup ? "配置网关" : "准备就绪") : "网关状态"}</h1>
    </div>
    {data ? <p className="launch-status" role="status"><i className="gateway-led" />
      {needsSetup ? "补全下方配置后即可启动。" : "配置已就绪，可以启动网关。"}</p>
      : <GatewayFeedback error={error} loading="正在读取网关状态…" />}
    {data && <>
      <dl className="gateway-details">
        {data.model && <div><dt>模型</dt><dd>{data.model}</dd></div>}
        {data.port && <div><dt>监听地址</dt><dd>{data.port === "0" ? "自动分配端口" : `127.0.0.1:${data.port}`}</dd></div>}
      </dl>
      <StartForm needs={data.needs} onStarted={refresh} />
    </>}
    {error && isTauri() && <Button className="copy-action" onPress={refresh}>重新连接</Button>}
  </Card>;
}

const outcomes: Record<string, string> = { completed: "已完成", failed: "失败", cancelled: "已取消" };
const protocols: Record<string, string> = { responses: "Responses", messages: "Messages" };

export function LogsPanel() {
  const { data, error, refresh } = useGateway<RequestLog>("logs");
  const [selectedId, setSelectedId] = useState<string>();
  const selected = data?.requests.find(row => row.id === selectedId) ?? data?.requests[0];
  return <Card className="gateway-card log-card">
    <Card.Header className="log-top"><Brand small />
      {isTauri() && <Button size="sm" isIconOnly variant="ghost" className="gateway-refresh" onPress={refresh} aria-label="刷新请求日志"><RefreshCw size={15}/></Button>}
    </Card.Header>
    {data ? <Card.Content className="log-split"><section className="log-list"><h2>请求日志</h2>
      <div className="log-columns" aria-hidden="true"><span>结束时间</span><span>协议</span><span>耗时</span></div>
      {selected && <ListBox className="log-rows" aria-label="请求日志" items={data?.requests}
        selectionMode="single" selectionBehavior="replace" disallowEmptySelection
        selectedKeys={[selected.id]} onSelectionChange={keys => {
          const [id] = keys;
          if (typeof id === "string") setSelectedId(id);
        }}>
        {row => {
          const time = row.finished_at_ms ? new Date(row.finished_at_ms).toLocaleTimeString("zh-CN", {hour12:false}) : "—";
          const protocol = protocols[row.protocol] ?? row.protocol;
          return <ListBox.Item id={row.id} className="log-row" textValue={`${protocol} ${time}`}
            aria-label={`${time}，${protocol}，${row.duration_ms} 毫秒`}>
            <span>{time}</span><span>{protocol}</span><span>{row.duration_ms} ms</span>
          </ListBox.Item>;
        }}
      </ListBox>}
      {!selected && <p className="gateway-empty" role="status">暂无请求记录</p>}
    </section><section className="log-detail"><h2>请求详情</h2>
      {selected ? <><dl className="gateway-details">
        <div><dt>模型</dt><dd>{selected.model}</dd></div>
        {selected.upstream_model && selected.upstream_model !== selected.model &&
          <div><dt>上游模型</dt><dd>{selected.upstream_model}</dd></div>}
        <div><dt>协议</dt><dd>{protocols[selected.protocol] ?? selected.protocol}</dd></div>
        <div><dt>结果</dt><dd className="request-outcome"><Chip size="sm" variant="soft"
          color={selected.outcome === "completed" ? "success" : selected.outcome === "failed" ? "danger" : "default"}>
          {outcomes[selected.outcome] ?? selected.outcome}
        </Chip></dd></div>
      </dl><CopyButton key={selected.id} text={selected.id} label="复制请求 ID" /></>
        : <p className="gateway-empty">有请求后可在此查看详情。</p>}
    </section></Card.Content> : <Card.Content className="log-list">
      <h2>请求日志</h2><GatewayFeedback error={error} loading="正在读取日志…" />
    </Card.Content>}
  </Card>;
}

export function UsagePanel() {
  const { data, error, refresh } = useGateway<Usage>("usage");
  const metrics = [
    ["请求数", data?.requests], ["已完成", data?.completed], ["失败", data?.failed],
    ["已取消", data?.cancelled],
    ["输入 Token", data?.input_reports ? data.input_tokens : undefined],
    ["输出 Token", data?.output_reports ? data.output_tokens : undefined],
  ] as const;
  return <Card className="gateway-card usage-card">
    <Card.Header>
      <div className="gateway-head">
        <h2>请求用量</h2>
        {isTauri() && <Button size="sm" isIconOnly variant="ghost" onPress={refresh} aria-label="刷新请求用量">
          <RefreshCw size={15} />
        </Button>}
      </div>
      <Card.Description className="gateway-note">本次网关运行期间已结束的推理请求</Card.Description>
    </Card.Header>
    {data ? <>
      <Card.Content>
        <dl className="gateway-metrics">{metrics.map(([label, count]) =>
          <div key={label}><dt>{label}</dt><dd>{count?.toLocaleString() ?? "—"}</dd></div>
        )}</dl>
      </Card.Content>
      <Card.Footer><p className="gateway-foot">上游已报告用量：输入 {data.input_reports} 笔，输出 {data.output_reports} 笔</p></Card.Footer>
    </> : <GatewayFeedback error={error} loading="正在读取用量…" />}
  </Card>;
}

type ModelDetail = {
  modelId: string;
  modelName?: string;
  description?: string;
  tokenLimits?: { maxInputTokens?: number };
  rateMultiplier?: number;
  rateUnit?: string;
};
type ModelCatalog = { mappings: Record<string, string>; details: ModelDetail[] | null };

export function ModelsPanel() {
  const { data, error, refresh } = useGateway<ModelCatalog>("models");
  const details = new Map(data?.details?.map(model => [model.modelId, model]));
  return <Card className="gateway-card models-card">
    <header><h2>模型</h2><Button size="sm" isIconOnly variant="ghost" onPress={refresh} aria-label="刷新模型列表">
      <RefreshCw size={16} />
    </Button></header>
    {data ? <>
      <p className="gateway-note">{preview ? "示例模型与模拟倍率" : "当前网关已配置的模型"} · 额度倍率表示相对消耗，剩余额度以 Kiro 账户为准。</p>
      {data.details === null && <p role="status">暂时无法读取上游模型资料。</p>}
      <ul>{Object.entries(data.mappings).map(([alias, target]) => {
        const model = details.get(target);
        const limit = model?.tokenLimits?.maxInputTokens;
        return <li key={alias}>
          <h3>{model?.modelName || target}</h3>
          <code>{alias}{alias !== target && <> → {target}</>}</code>
          <dl><div><dt>上下文（最大输入）</dt><dd>{limit != null ? limit.toLocaleString("zh-CN") + " tokens" : "上游未提供"}</dd></div>
            <div><dt>Kiro 额度消耗倍率</dt><dd>{model?.rateMultiplier != null ? model.rateMultiplier + "×" : "上游未提供"} {model?.rateUnit}</dd></div></dl>
          <p>{model?.description || "上游未提供使用场景说明。"}</p>
        </li>;
      })}</ul>
    </> : <GatewayFeedback error={error} loading="正在读取模型列表…" />}
  </Card>;
}
