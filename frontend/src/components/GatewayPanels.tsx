import { useEffect, useRef, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { motion } from "framer-motion";
import {
  ArrowLeft, CheckCircle2, ChevronDown, ChevronRight, CircleAlert, CodeXml,
  Square, SquareTerminal, Sun,
} from "lucide-react";
import { preview, setPreviewRunning } from "./gatewayPreview";
import { useGateway, type Connected, type Setup } from "./useGateway";
import { GatewaySignal } from "./GatewaySignal";
import { ModelSettings, ImportProvider } from "./ProviderSettings";
import { CopyButton, Feedback, Refresh, credits, type PanelProps } from "./GatewayControls";
import { SetupFields } from "./GatewaySetup";
import "./GatewayPanels.css";

type Client = "Codex CLI" | "Claude Code";
type Connection = PanelProps & { data: Connected };

function Overview({ data, navigate, connect }: Connection & { connect: (name: Client) => void }) {
  const { data: usage, error } = useGateway("usage");
  const metrics = [
    ["请求总数", usage?.requests, "logs"],
    ["失败请求", usage?.failed, "logs", { outcome: "failed" }],
    ["启用模型", data.model_mappings && Object.keys(data.model_mappings).length, "models"],
    ["已用额度", credits(usage?.credits), "usage"],
  ] as const;

  return <div className="overview">
    <div className="summary-row">{metrics.map(([label, value, page, target]) =>
      <button key={label} onClick={() => navigate(page, target)}><span>{label}</span>
        <b key={value} data-error={!!target && !!value}>{value ?? "—"}</b>
      </button>)}</div>
    {error && <p className="failure" role="alert">{error}</p>}
    <h2>客户端接入</h2>
    <div className="client-options">
      {(["Codex CLI", "Claude Code"] as const).map(name => <button key={name}
        disabled={data.state !== "ready"} onClick={() => connect(name)}>
        {name === "Codex CLI" ? <SquareTerminal size={22}/> : <Sun size={23}/>}
        <span>{name}<small>{name === "Codex CLI" ? "Responses" : "Messages"}</small>
        </span><ChevronRight size={17}/>
      </button>)}
    </div>
  </div>;
}

type Diagnostic = { model_count: number; latency_ms: number };

function Diagnostics({ data, model }: { data: Connected; model: string }) {
  const [revision, setRevision] = useState(0);
  const [result, setResult] = useState<Diagnostic>();
  const [failure, setFailure] = useState("");
  const count = Object.keys(data.model_mappings ?? {}).length;
  const instanceId = data.instance_id;
  useEffect(() => {
    let valid = true;
    setFailure("");
    setResult(undefined);
    const check = preview ? Promise.resolve({ model_count: count, latency_ms: 4 }) :
      invoke<Diagnostic>("diagnose_gateway", { instanceId, model });
    void check.then(value => { if (valid) setResult(value); }, error => { if (valid) setFailure(String(error)); });
    return () => { valid = false; };
  }, [revision, count, instanceId, model]);
  return <div className="diagnostic" role="status">
    {failure ? <><CircleAlert size={16}/><span className="failure">{failure}</span></> :
      result ? <><CheckCircle2 size={16}/><span>本机鉴权通过 · {result.model_count} 个模型 · {result.latency_ms} ms</span></> :
      <span>正在检查本机密钥和模型…</span>}
    <Refresh label="重新检查连接" refreshing={!failure && !result} refresh={() => setRevision(n => n + 1)}/>
  </div>;
}

function ClientConnection({ data, refresh, navigate, initial, clientModel, onBack }: Connection & {
  initial: Client; refresh: () => void; onBack: () => void;
}) {
  const [client, setClient] = useState<Client>(initial);
  const [selected, setSelected] = useState(clientModel ?? "");
  const [manual, setManual] = useState(true);
  const model = selected && data.model_mappings && Object.hasOwn(data.model_mappings, selected)
    ? selected : data.model ?? "";
  const url = data.data_url.replace(/\/$/, "");
  const snippet = client === "Codex CLI"
    ? [...(model ? [`model = ${JSON.stringify(model)}`] : []), 'model_provider = "kicooper"', '', '[model_providers.kicooper]', 'name = "KiCooper"',
      `base_url = "${url}/v1"`, 'env_key = "KICOOPER_API_KEY"', 'wire_api = "responses"',
      'supports_websockets = false'].join("\n")
    : [`export ANTHROPIC_BASE_URL="${url}"`, 'export ANTHROPIC_AUTH_TOKEN="$KICOOPER_API_KEY"',
      ...(model ? [`export ANTHROPIC_MODEL='${model.replaceAll("'", "'\\''")}'`] : [])].join("\n");
  const ready = data.state === "ready";
  return <section className="connection">
    <div className="section-heading">
      <h2><button className="text-action" onClick={onBack}><ArrowLeft size={16}/>网关概览</button></h2>
      <div className="switcher" role="group" aria-label="选择客户端">
        {(["Codex CLI", "Claude Code"] as const).map(name =>
          <button key={name} aria-pressed={client === name} onClick={() => setClient(name)}>
            {client === name && <motion.span layoutId="client" className="switch-selection"
              transition={{ type: "spring", stiffness: 560, damping: 40 }} />}
            {name === "Codex CLI" ? <SquareTerminal size={15}/> : <Sun size={16} />}
            {name}
          </button>)}
      </div>
    </div>
    {data.model_mappings && <ModelSettings model={model} mappings={data.model_mappings}
      instanceId={data.instance_id} ready={ready} select={setSelected} refresh={refresh} />}
    {ready && model && <Diagnostics key={JSON.stringify([model, data.model_mappings?.[model]])}
      model={model} data={data}/>}
    <div className="client-actions">
      <button className="text-action" aria-expanded={manual} onClick={() => setManual(!manual)}>
        <CodeXml size={16}/>手动配置<ChevronDown size={14}/>
      </button>
      {data.model_mappings && <ImportProvider key={snippet} client={client === "Codex CLI" ? "codex" : "claude"}
        model={model} ready={ready} instanceId={data.instance_id} />}
      <CopyButton key={"copy-" + snippet} text={snippet} label="复制配置"/>
    </div>
    {manual && <div className="manual" key={snippet} >
      <pre><code>{snippet}</code></pre>
      <p className="note">{client === "Codex CLI" ? "合并到 ~/.codex/config.toml。" : "在启动 Claude Code 的终端中运行。"}请先设置 KICOOPER_API_KEY。
        <button className="link-button" onClick={() => navigate("keys")}>管理密钥</button></p>
    </div>}
  </section>;
}

export function StartPanel({ navigate, clientModel }: PanelProps) {
  const [client, setClient] = useState<Client | undefined>(clientModel ? "Codex CLI" : undefined);
  const { data, error, refresh, refreshing } = useGateway("status");
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState("");
  const [confirmId, setConfirmId] = useState<string>();
  const mutation = useRef(false);
  const connected = data && data.state !== "stopped" ? data : null;
  const ready = connected?.state === "ready";
  const confirm = ready && connected.owned && confirmId === connected.instance_id;
  const address = connected?.data_url ?? (data?.state === "stopped" && data.port && data.port !== "0"
    ? "http://127.0.0.1:" + data.port : "");
  let title = "本机网关";
  if (data?.state === "stopped") title = Object.values(data.needs).some(Boolean) ? "等待配置" : "准备就绪";
  if (connected) title = ready ? "网关运行中" : "正在停止网关";

  async function update(action: () => Promise<void>) {
    if (mutation.current) return;
    mutation.current = true;
    setPending(true);
    setFailure("");
    try {
      await action();
      setConfirmId(undefined);
      refresh();
    } catch (cause) {
      setFailure(String(cause));
    } finally {
      mutation.current = false;
      setPending(false);
    }
  }
  function start(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const value = (name: keyof Setup) => String(fields.get(name) ?? "").trim();
    void update(async () => {
      if (preview) setPreviewRunning(true, value("model"));
      else await invoke("start_gateway", { model: value("model"), upstreamUrl: value("upstreamUrl"),
        upstreamToken: value("upstreamToken"), apiKey: value("apiKey") });
    });
  }
  function stop() {
    if (!confirm) return;
    void update(async () => {
      if (preview) setPreviewRunning(false);
      else await invoke("stop_gateway", { instanceId: confirmId });
    });
  }

  if (connected && client) return <ClientConnection key={connected.instance_id} data={connected}
    initial={client} clientModel={clientModel} navigate={navigate} refresh={refresh} onBack={() => setClient(undefined)}/>;

  return <>
    <section className="signal" data-active={ready}>
      <GatewaySignal active={ready} busy={!!connected?.active_requests} />
      <div className="signal-heading">
        <h1 role="status"><i/>{title}</h1>
        {!connected && <Refresh label="刷新网关状态" refresh={refresh} refreshing={refreshing}/>}
      </div>
      {data && <div className="address">
        <code>{address.replace(/^https?:\/\//, "") || "自动分配端口"}</code>
        {address && <CopyButton compact key={address} text={address} label="复制网关地址"/>}
      </div>}
      {connected && <div className="signal-controls">
        <span>活跃请求 <b>{connected.active_requests}</b></span>
        {ready && connected.owned && <button className="stop" onClick={() => setConfirmId(connected.instance_id)}
          disabled={pending || confirm}><Square size={10} fill="currentColor"/>停止网关</button>}
      </div>}
    </section>
    {failure && <p className="failure" role="alert">{failure}</p>}
    {confirm && <section className="confirm" role="alertdialog" aria-labelledby="stop-title"
      onKeyDown={event => {
        if (event.key === "Escape" && !pending) { event.preventDefault(); setConfirmId(undefined); }
      }}>
      <h2 id="stop-title">停止本机网关？</h2>
      <p>最多等待 30 秒让当前请求完成。停止后会清除本次添加的账户、临时凭据和附加密钥。</p>
      <div>
        <button className="action" autoFocus disabled={pending} onClick={() => setConfirmId(undefined)}>取消</button>
        <button className="action danger" disabled={pending} onClick={stop}>确认停止</button>
      </div>
    </section>}
    {!data && <Feedback error={error}/>}
    {data?.state === "stopped" && <SetupFields needs={data.needs} start={start} pending={pending} model={data.model}/>}
    {connected && !confirm && <Overview key={connected.instance_id} data={connected} navigate={navigate} connect={setClient}/>}
  </>;
}
