import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { motion, useReducedMotion } from "framer-motion";
import {
  ArrowDownLeft, ArrowUpRight, Check, ChevronDown, CircleAlert, CodeXml, Copy, Layers3, LoaderCircle,
  Power, RefreshCw, Search, Square, SquareTerminal, Sun, X,
} from "lucide-react";
import { preview, setPreviewRunning } from "./gatewayPreview";
import { useGateway, type Connected, type Setup } from "./useGateway";
import { GatewaySignal } from "./GatewaySignal";
import { ModelSettings, ImportProvider } from "./ProviderSettings";
import "./GatewayPanels.css";

function Feedback({ error }: { error?: string }) {
  if (error) return <div className="feedback" role="alert"><CircleAlert size={19}/>{error}</div>;
  return <p className="feedback" role="status"><LoaderCircle className="spin" size={18}/>正在读取…</p>;
}

function Refresh({ label, refresh, refreshing }: { label: string; refresh: () => void; refreshing: boolean }) {
  const [turn, setTurn] = useState(0);
  return <button className="icon" title={label} aria-label={label} disabled={refreshing}
    onClick={() => { setTurn(turn + 1); refresh(); }}>
    <RefreshCw key={turn} size={16} className={refreshing ? "spin" : turn ? "turn" : ""} />
  </button>;
}

function CopyButton({ text, label, compact = false }: { text: string; label: string; compact?: boolean }) {
  const [result, setResult] = useState<"idle" | "copied" | "error">("idle");
  useEffect(() => {
    if (result === "idle") return;
    const timer = window.setTimeout(() => setResult("idle"), 2000);
    return () => window.clearTimeout(timer);
  }, [result]);
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setResult("copied");
    } catch { setResult("error"); }
  }
  const caption = result === "copied" ? "已复制" : result === "error" ? "复制失败" : label;
  return <button type="button" className={compact ? "icon copy" : "action primary"}
    aria-label={caption} aria-live="polite" title={caption} onClick={copy}>
    {result === "copied" ? <Check size={15} /> : result === "error" ? <CircleAlert size={15}/> : <Copy size={15} />}
    {!compact && caption}
  </button>;
}

function ClientConnection({ data, refresh }: { refresh: () => void; data: Connected }) {
  const [client, setClient] = useState<"Codex CLI" | "Claude Code">("Codex CLI");
  const [selected, setSelected] = useState("");
  const [manual, setManual] = useState(!data.model_mappings);
  const configuration = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const scroller = configuration.current?.closest(".panel-content");
    if (manual && scroller) scroller.scrollTop = scroller.scrollHeight;
  }, [manual, client]);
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
      <h2>客户端接入</h2>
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
      ready={ready} select={setSelected} refresh={refresh} />}
    <div className="client-actions">
      <button className="text-action" aria-expanded={manual} onClick={() => setManual(!manual)}>
        <CodeXml size={16}/>手动配置<ChevronDown size={14}/>
      </button>
      {data.model_mappings && <ImportProvider key={snippet} client={client === "Codex CLI" ? "codex" : "claude"}
        model={model} ready={ready} />}
      <CopyButton key={"copy-" + snippet} text={snippet} label="复制配置"/>
    </div>
    {manual && <div className="manual" key={snippet} ref={configuration}>
      <pre><code>{snippet}</code></pre>
      <p className="note">{client === "Codex CLI" ? "合并到 ~/.codex/config.toml。" : "在启动 Claude Code 的终端中运行。"}请先设置 KICOOPER_API_KEY。</p>
    </div>}
  </section>;
}

function SetupFields({ needs, pending, start, model }: {
  needs: Setup; pending: boolean; start: (event: FormEvent<HTMLFormElement>) => void; model?: string;
}) {
  const missing = Object.values(needs).some(Boolean);
  return <form className="setup form-grid" onSubmit={start} autoComplete="off">
    {missing && <h2>网关配置</h2>}
    {needs.model && <label>模型 ID<input name="model" placeholder="输入模型 ID" required /></label>}
    {needs.upstreamUrl && <label>Kiro 生成端点<input name="upstreamUrl" type="url" placeholder="https://…" required /></label>}
    {needs.upstreamToken && <label>上游访问令牌<input name="upstreamToken" type="password" placeholder="Kiro 访问令牌" required /></label>}
    {needs.apiKey && <label>本地 API 密钥<input name="apiKey" type="password" placeholder="为本机客户端设置密钥" required /></label>}
    <div className="setup-actions">
      {model ? <span className="default-model">默认模型 <code>{model}</code></span> : <span className="note">密钥仅用于本次运行</span>}
      <button className="action primary" type="submit" disabled={pending}>
        <Power size={16}/>{pending ? "启动中…" : "启动网关"}
      </button>
    </div>
  </form>;
}

export function StartPanel() {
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
      if (preview) setPreviewRunning(true);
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
      <p>停止接收新请求，最多等待 30 秒让当前请求完成。再次启动时需要重新填写临时配置。</p>
      <div>
        <button className="action" autoFocus disabled={pending} onClick={() => setConfirmId(undefined)}>取消</button>
        <button className="action danger" disabled={pending} onClick={stop}>确认停止</button>
      </div>
    </section>}
    {!data && <Feedback error={error}/>}
    {data?.state === "stopped" && <SetupFields needs={data.needs} start={start} pending={pending} model={data.model}/>}
    {connected && !confirm && <ClientConnection key={connected.instance_id} data={connected} refresh={refresh}/>}
  </>;
}

function Heading({ title, children, ...props }: {
  title: string; children?: ReactNode; refresh: () => void; refreshing: boolean;
}) {
  return <div className="section-heading page-heading"><h2>{title}</h2>
    {children}<Refresh label={"刷新" + title} {...props}/></div>;
}

const outcomes: Record<string, string> = { completed: "已完成", failed: "失败", cancelled: "已取消" };
const protocols: Record<string, string> = { responses: "Responses", messages: "Messages" };

export function LogsPanel() {
  const { data, error, refresh, refreshing } = useGateway("logs");
  const [selectedId, setSelectedId] = useState<string>();
  const [filter, setFilter] = useState("");
  const rows = data?.requests.filter(row => !filter || row.outcome === filter);
  const selected = rows?.find(row => row.id === selectedId) ?? rows?.[0];
  return <>
    <Heading title="请求日志" refresh={refresh} refreshing={refreshing}>
      <select className="filter" aria-label="按结果筛选" value={filter} onChange={event => setFilter(event.target.value)}>
        <option value="">全部结果</option>
        {Object.entries(outcomes).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
      </select>
    </Heading>
    {!data ? <Feedback error={error}/> : !selected ? <p className="feedback">暂无匹配的请求记录</p> :
      <div className="log-split">
        <section>
          <div className="log-row legend"><span>结束时间</span><span>协议</span><span>耗时</span></div>
          <div className="log-rows" role="group" aria-label="请求日志" onKeyDown={event => {
            if (!(event.target instanceof HTMLButtonElement)) return;
            if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
            event.preventDefault();
            const sibling = event.key === "ArrowDown" ? event.target.nextElementSibling : event.target.previousElementSibling;
            if (sibling instanceof HTMLButtonElement) { sibling.focus(); sibling.click(); }
          }}>
            {rows?.map(row => <button key={row.id} className="log-row" aria-pressed={selected.id === row.id}
              tabIndex={selected.id === row.id ? 0 : -1} onClick={() => setSelectedId(row.id)}>
              <span><i data-outcome={row.outcome} aria-label={outcomes[row.outcome]} role="img" />
                {row.finished_at_ms ? new Date(row.finished_at_ms).toLocaleTimeString("zh-CN", {hour12:false}) : "—"}</span>
              <span>{protocols[row.protocol] ?? row.protocol}</span><span>{row.duration_ms} ms</span>
            </button>)}
          </div>
        </section>
        <section className="log-detail" key={selected.id}>
          <h3>请求详情</h3>
          <dl>
            <div><dt>结果</dt><dd data-outcome={selected.outcome}>{outcomes[selected.outcome] ?? selected.outcome}</dd></div>
            <div><dt>协议</dt><dd>{protocols[selected.protocol] ?? selected.protocol}</dd></div>
            <div><dt>模型</dt><dd>{selected.model}</dd></div>
            {selected.upstream_model && selected.upstream_model !== selected.model &&
              <div><dt>上游模型</dt><dd>{selected.upstream_model}</dd></div>}
          </dl>
          <div className="request-id"><code>{selected.id}</code>
            <CopyButton compact text={selected.id} label="复制请求 ID" /></div>
        </section>
      </div>}
  </>;
}

export function UsagePanel() {
  const { data, error, refresh, refreshing } = useGateway("usage");
  const reduced = useReducedMotion();
  const outcomesList = ["completed", "failed", "cancelled"] as const;
  return <>
    <Heading title="请求用量" refresh={refresh} refreshing={refreshing}/>
    {!data ? <Feedback error={error}/> : <div className="usage">
      <div className="usage-total"><span>本次运行累计请求</span><strong>{data.requests.toLocaleString()}</strong></div>
      <div className="usage-bar" aria-hidden="true">{outcomesList.map(key =>
        <motion.i key={key} data-outcome={key} initial={reduced ? false : { width: 0 }}
          animate={{ width: (data.requests ? data[key] / data.requests * 100 : 0) + "%" }}
          transition={{ duration: reduced ? 0 : .45 }} />)}</div>
      <dl className="usage-legend">{outcomesList.map(key => <div key={key}>
        <dt><i data-outcome={key}/>{outcomes[key]}</dt><dd>{data[key].toLocaleString()}</dd>
      </div>)}</dl>
      <div className="token-pair">
        <section>
          <h3><ArrowDownLeft size={17}/>输入 Token</h3>
          <strong>{data.input_reports ? data.input_tokens.toLocaleString() : "—"}</strong>
          <small>上游已报告 {data.input_reports} 笔</small>
        </section>
        <section>
          <h3><ArrowUpRight size={17}/>输出 Token</h3>
          <strong>{data.output_reports ? data.output_tokens.toLocaleString() : "—"}</strong>
          <small>上游已报告 {data.output_reports} 笔</small>
        </section>
      </div>
    </div>}
  </>;
}

export function ModelsPanel() {
  const { data, error, refresh, refreshing } = useGateway("models");
  const [query, setQuery] = useState("");
  const details = new Map(data?.details?.map(model => [model.modelId, model]));
  const entries = Object.entries(data?.mappings ?? {}).filter(([alias, target]) =>
    [alias, target, details.get(target)?.modelName].join(" ").toLowerCase().includes(query.trim().toLowerCase()));
  return <>
    <Heading title="模型" refresh={refresh} refreshing={refreshing}>
      <label className="search"><Search size={15} />
        <input aria-label="搜索模型" placeholder="搜索模型或别名" value={query} onChange={event => setQuery(event.target.value)} />
        {query && <button aria-label="清空搜索" onClick={() => setQuery("")}><X size={15}/></button>}
      </label>
    </Heading>
    {!data ? <Feedback error={error}/> : <>
      {data.details === null && <p className="note" role="status">暂时无法读取上游模型资料。</p>}
      {!entries.length && <p className="feedback">未找到匹配的模型</p>}
      <ul className="models">{entries.map(([alias, target]) => {
        const model = details.get(target);
        const limit = model?.tokenLimits?.maxInputTokens;
        return <li key={alias}>
          <div className="model-icon"><Layers3 size={19}/></div>
          <div className="model-description">
            <h3>{model?.modelName || target}</h3>
            <code>{alias}{alias !== target && <> → {target}</>}</code>
            {model?.description && <p>{model.description}</p>}
          </div>
          <dl>
            <div><dt>最大输入</dt><dd>{limit != null ? limit.toLocaleString("zh-CN") + " tokens" : "—"}</dd></div>
            <div><dt>额度倍率</dt><dd>{model?.rateMultiplier != null ? model.rateMultiplier + "×" : "—"} {model?.rateUnit}</dd></div>
          </dl>
          <CopyButton text={alias} label="复制模型 ID" compact/>
        </li>;
      })}</ul>
    </>}
  </>;
}
