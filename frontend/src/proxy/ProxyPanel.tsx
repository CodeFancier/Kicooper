import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import AppWindow from "lucide-react/icons/app-window";
import ArrowLeft from "lucide-react/icons/arrow-left";
import ArrowUp from "lucide-react/icons/arrow-up";
import ChartColumn from "lucide-react/icons/chart-column";
import Check from "lucide-react/icons/check";
import ChevronRight from "lucide-react/icons/chevron-right";
import CircleAlert from "lucide-react/icons/circle-alert";
import Copy from "lucide-react/icons/copy";
import ExternalLink from "lucide-react/icons/external-link";
import Eye from "lucide-react/icons/eye";
import EyeOff from "lucide-react/icons/eye-off";
import KeyRound from "lucide-react/icons/key-round";
import Layers from "lucide-react/icons/layers";
import Link2 from "lucide-react/icons/link-2";
import LoaderCircle from "lucide-react/icons/loader-circle";
import MessageCircleMore from "lucide-react/icons/message-circle-more";
import Minus from "lucide-react/icons/minus";
import Pause from "lucide-react/icons/pause";
import Play from "lucide-react/icons/play";
import Plug from "lucide-react/icons/plug";
import Power from "lucide-react/icons/power";
import RefreshCw from "lucide-react/icons/refresh-cw";
import ScrollText from "lucide-react/icons/scroll-text";
import Search from "lucide-react/icons/search";
import Settings2 from "lucide-react/icons/settings-2";
import Terminal from "lucide-react/icons/terminal";
import X from "lucide-react/icons/x";
import { command, copySecret, demo, readAccountUsage, readAppIdentity, readLogs, readSecret, sendText,
  type AccountUsage, type AppIdentity, type Command, type LogEntry, type Snapshot, type Usage } from "./runtime";
import { AppPairing, appStartError } from "./AppPairing";
import { BrowserAccount, BrowserLogin } from "./BrowserLogin";
import brand from "../assets/kicooper-logo-transparent.png";
import "./proxy.css";

const titles = { home: "Kicooper", settings: "偏好设置", identity: "Kiro 账户", pairing: "APP 代理", models: "模型列表",
  responses: "Responses", messages: "Messages", activity: "用量查询", logs: "运行日志", connect: "CC Switch", test: "单轮对话" };
const connectionViews = ["connect", "responses", "messages"] as const;
const followDefault = "kiro-default";
const appModel = "Kiro APP 当前模型";
type View = keyof typeof titles;
const labels = { running: "本机代理已就绪", ready: "本机代理未启动", missing: "未找到 Kiro CLI",
  signed_out: "等待 CLI 登录", unknown: "需要确认身份", changed: "请确认当前账户" };
const signal = <svg className="kp-signal" viewBox="0 0 230 140" preserveAspectRatio="none"
  fill="none" stroke="currentColor" strokeWidth=".8" aria-hidden="true">
  {Array.from({ length: 12 }, (_, i) =>
    <path key={i} d={`M-8 ${69 + 5*i} C78 ${37 + 7*i} 100 ${155 - 10*i} 158 ${102 - 5*i} S247 ${34 + 5*i} 269 52`}/>)}
</svg>;
const outcomes = { completed: "完成", failed: "失败", cancelled: "中断" };
const reasons: Record<string, string> = {
  connection: "无法建立会话", identity: "登录状态变化", model: "模型不可用", protocol: "回复格式异常",
  timeout: "响应超时", unsupported_input: "仅支持文本对话", interrupted: "连接中断",
  upstream_auth: "请重新登录", rate_limit: "上游限流", tool_denied: "已拦截工具调用",
  declined: "已在 Kiro 中拒绝", app_tool_output: "工具会话回复已丢弃",
};

type CopyProps = { name: string } & ({ value: string } | { revision: string });

function CopyAction(props: CopyProps) {
  const [result, setResult] = useState("");
  useEffect(() => {
    if (!result) return;
    const timer = window.setTimeout(() => setResult(""), 2100);
    return () => window.clearTimeout(timer);
  }, [result]);
  async function copy() {
    try {
      if ("revision" in props) await copySecret(props.revision);
      else await navigator.clipboard.writeText(props.value);
      setResult("已复制");
    } catch { setResult("复制失败"); }
  }
  return <button className="kp-icon kp-copy" onClick={copy} aria-label={props.name} title={result || props.name} type="button">
    {result === "已复制" ? <Check size={16} className="kp-copied"/> :
      result ? <CircleAlert size={16} className="kp-failed"/> : <Copy size={15}/>}
    <span className="kp-sr" role="status">{result}</span>
  </button>;
}

function SecretRow({ revision, suffix }: { revision: string; suffix: string }) {
  const [visible, setVisible] = useState(false);
  const [secret, setSecret] = useState("");
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (!visible) return;
    let active = true;
    function hide() {
      active = false;
      setVisible(false);
      setSecret("");
    }
    window.addEventListener("blur", hide);
    document.addEventListener("visibilitychange", hide);
    readSecret(revision).then(value => {
      if (active) setSecret(value);
    }, () => {
      if (active) {
        setFailed(true);
        hide();
      }
    });
    return () => {
      active = false;
      window.removeEventListener("blur", hide);
      document.removeEventListener("visibilitychange", hide);
    };
  }, [revision, visible]);
  const action = visible ? "隐藏密钥" : "显示密钥";
  return <div className="kp-access-row">
    <span className="kp-access-label"><KeyRound size={16}/>密钥</span>
    {failed ? <span className="kp-failed" role="alert">密钥读取失败</span> :
      <code aria-label="API 密钥" data-masked={!secret}>{secret || "kp_••••••••" + suffix}</code>}
    <button className="kp-icon" type="button" aria-label={action} title={action} onClick={() => {
      setFailed(false);
      setSecret("");
      setVisible(!visible);
    }}>{visible ? <EyeOff size={16}/> : <Eye size={16}/>}</button>
    <CopyAction name="复制密钥" revision={revision}/>
  </div>;
}

function AccessFields({ data, path = "", children }: { data: Snapshot; path?: string; children?: ReactNode }) {
  if (!data.service) return null;
  const url = data.service.url + path;
  return <div className="kp-access">
    <div className="kp-access-row">
      <span className="kp-access-label"><Link2 size={16}/>地址</span>
      <code>{data.service.url}<wbr/>{path}</code><CopyAction name="复制地址" value={url}/>
    </div>
    <SecretRow key={data.revision} revision={data.revision} suffix={data.service.key_suffix}/>
    {children}
  </div>;
}

function Connection({ data, messages, model, onModel, onCheck, checking }: {
  data: Snapshot; messages: boolean; model: string; onModel: (model: string) => void;
  onCheck: () => void; checking: boolean;
}) {
  const s = data.service;
  if (!s) return null;
  const path = messages ? "/v1/messages" : "/v1/responses";
  const stream = data.source !== "app";
  const body = messages ? { model, max_tokens: 256, messages: [{ role: "user", content: "Hello" }], stream }
    : { model, input: "Hello", store: false, stream };
  const quoted = JSON.stringify(body).replaceAll("'", "'\\''");
  const request = [(stream ? "curl -N " : "curl ") + s.url + path,'-H "Authorization: Bearer $KICOOPER_API_KEY"',
    "-H 'Content-Type: application/json'", ...(messages ? ["-H 'anthropic-version: 2023-06-01'"] : []),
    "-d '" + quoted + "'"].join(" " + String.fromCharCode(92, 10) + "  ");
  return <>
    <AccessFields data={data} path={path}/>
    <ModelChoice data={data} value={model} change={onModel}/>
    {!stream && <small>请在 Kiro 中确认请求。每次仅处理一条请求，完成后一次返回。</small>}
    <div className="kp-line">
      <button className="kp-link" disabled={checking} onClick={onCheck}><RefreshCw size={14} className={checking ? "spin" : ""}/>检测鉴权</button>
      {data.checked_ms != null && <span>{data.checked_ms} ms</span>}
    </div>
    <div className="kp-example">
      <div className="kp-between"><strong>cURL 示例</strong><CopyAction name="复制示例" value={request}/></div>
      <pre className="kp-code">{request}</pre>
    </div>
  </>;
}

function modelLabel(data?: Snapshot) {
  if (data?.source === "app") return appModel;
  const follow = data?.source === "browser" ? "跟随 Kiro" : "跟随 CLI";
  return data?.service?.model ? follow + " · " + data.service.model : follow;
}

function ModelChoice({ data, value, change, defaultLabel }: {
  data: Snapshot; value: string; change: (model: string) => void; defaultLabel?: string;
}) {
  const label = defaultLabel ?? modelLabel(data);
  return <label className="kp-line">模型<select aria-label="选择模型" value={value} onChange={e => change(e.target.value)}>
    {data.service?.models.map(id => <option value={id} key={id}>{id === followDefault ? label : id}</option>)}
  </select></label>;
}

function ModelList({ ids, current, selected, select, source }: {
  ids: string[]; current: string | null; selected: string; select: (id: string) => void; source: Snapshot["source"];
}) {
  const [query, setQuery] = useState("");
  const search = useRef<HTMLInputElement>(null);
  const needle = query.trim().toLowerCase();
  const matches = ids.filter(id => id.toLowerCase().includes(needle));
  const defaultName = source === "app" ? appModel : source === "browser" ? "跟随 Kiro" : "跟随 CLI";

  function option(id: string) {
    const follow = id === followDefault;
    return <div className="kp-model-option" data-selected={selected === id}>
      <label>
        <input type="radio" name="model" value={id} checked={selected === id}
          onChange={() => select(id)} aria-label={follow ? defaultName : id}/>
        {follow ? <><strong>{defaultName}</strong>{current && <small>{current}</small>}</> : <code>{id}</code>}
      </label>
      <CopyAction name={"复制模型 ID " + id} value={id}/>
    </div>;
  }

  return <section className="kp-model-list" aria-label="模型选择">
    {ids.length > 0 && <div className="kp-model-search">
      <Search size={15}/>
      <input aria-label="搜索模型" placeholder="搜索模型 ID" autoFocus ref={search}
        type="search" value={query} onChange={event => setQuery(event.target.value)}
        onKeyDown={event => {
          if (event.key === "Escape" && query && !event.nativeEvent.isComposing) {
            event.preventDefault();
            setQuery("");
          }
        }}/>
      {query && <button aria-label="清空搜索" className="kp-icon" onClick={() => {
        setQuery("");
        search.current?.focus();
      }}><X size={15}/></button>}
    </div>}
    {!needle && option(followDefault)}
    {source === "app" && <small>请在 Kiro 中切换模型。每次请求都需要在 Kiro 中确认。</small>}
    {ids.length > 0 && <>
      <ul aria-label="可用模型">
        {matches.map(id => <li key={id}>{option(id)}</li>)}
      </ul>
      {!matches.length && <p className="kp-empty" role="status">没有匹配的模型</p>}
    </>}
  </section>;
}

function SwitchImport({ data, model, onModel }: {
  data: Snapshot; model: string; onModel: (model: string) => void;
}) {
  const [application, setApplication] = useState("claude");
  const [claudeModel, setClaudeModel] = useState(followDefault);
  const claude = application === "claude";
  const [status, setStatus] = useState<"idle" | "opening" | "sent">("idle");
  const [error, setError] = useState("");
  const service = data.service;
  if (!service) return null;
  const busy = status === "opening";
  async function send() {
    if (busy || demo) return;
    setStatus("opening");
    setError("");
    try {
      await invoke("import_cc_switch", { application, model: claude ? claudeModel : model, revision: data.revision });
      setStatus("sent");
    } catch (cause) {
      setError(String(cause));
      setStatus("idle");
    }
  }
  return <>
    <fieldset disabled={busy} className="kp-import" onChange={()=>{setStatus("idle");setError("");}}>
      <legend>应用类型</legend>
      <div className="kp-apps">
        {([["claude","Claude Code","Messages"],["codex","Codex","Responses"]] as const).map(([id,name,api])=>
          <label key={id}>
            <input type="radio" name="application" aria-label={name} checked={application===id}
              onChange={()=>setApplication(id)}/>
            <span><strong>{name}</strong><small>{api}</small></span>
          </label>)}
      </div>
      {claude && data.source !== "app" ? <>
        <ModelChoice data={data} value={claudeModel} change={setClaudeModel} defaultLabel="在 Claude Code 中选择"/>
        <small>在 Claude Code 输入 /model 选择 Kiro 提供的模型。内置型号无法匹配时使用 Kiro 默认模型。</small>
      </> : <ModelChoice data={data} value={model} change={onModel}/>}
      <div className="kp-line">接入地址<code>{service.url}{claude ? "" : "/v1"}</code></div>
    </fieldset>
    <small className="kp-import-note">将临时密钥发送给本机 CC Switch，代理重启后需更新密钥。
      {data.source === "app" ? "每次请求都需在 Kiro 中确认。IDE 可能执行工具并保留会话。" : "支持文本对话，暂不支持工具调用和附件。"}</small>
    <button className="kp-button primary wide" disabled={busy || demo} onClick={send}>
      {busy ? <LoaderCircle className="spin" size={16}/> : <ExternalLink size={16}/>}
      {busy ? "正在打开" : "导入到 CC Switch"}
    </button>
    {demo && <p className="kp-empty">请在 Kicooper 桌面应用中导入</p>}
    {status==="sent" && <p className="kp-empty" role="status">请在 CC Switch 中确认导入</p>}
    {error && <p className="kp-warning" role="alert">{error}</p>}
  </>;
}

function Chat({data,model,onModel}:{data: Snapshot; model:string;onModel:(model:string)=>void}) {
  const [text,setText]=useState("");
  const [reply,setReply]=useState("");
  const [error,setError]=useState("");
  const [waiting,setWaiting]=useState(false);
  const lock = useRef(false);
  async function send() {
    if (!text.trim() || lock.current || !data.service) return;
    lock.current = true;
    setWaiting(true); setError(""); setReply("");
    try { setReply(await sendText(text.trim(),model,data.revision)); }
    catch (cause) { setError(String(cause)); }
    finally { setWaiting(false); lock.current = false; }
  }
  return <form onSubmit={e=>{ e.preventDefault(); void send(); }}>
    <fieldset disabled={waiting}>
      <ModelChoice data={data} value={model} change={onModel}/>
      {data.source === "app" && <small>请在 Kiro 中确认请求。IDE 可能执行工具并保留会话，完成后一次返回回复。</small>}
      <textarea aria-label="发送给 Kiro 的消息" autoFocus rows={4} value={text} placeholder="输入一条文本消息"
        onChange={e=>setText(e.target.value)} maxLength={16000}/>
      <div className="kp-send">
        <button className="kp-button primary" type="submit" disabled={!text.trim() || waiting}>
          {waiting ? <LoaderCircle size={16} className="spin"/> : <ArrowUp size={16}/>}{waiting ? data.source === "app" ? "等待 Kiro 确认并回复" : "等待回复" : "发送"}
        </button></div>
    </fieldset>
    <div aria-live="polite">{reply && <><div className="kp-between"><b>Kiro</b><CopyAction name="复制回复" value={reply}/></div>
      <div className="kp-reply">{reply}</div></>}
      {error && <p className="kp-warning" role="alert">{error}</p>}</div>
  </form>;
}

const levels = { info: "信息", warn: "警告", error: "错误" };
const logTime = new Intl.DateTimeFormat("zh-CN", {
  month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false,
});

function RuntimeLogs() {
  const [entries, setEntries] = useState<LogEntry[]>();
  const [level, setLevel] = useState("");
  const [paused, setPaused] = useState(false);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (paused) return;
    let active = true;
    let timer: number;
    async function refresh() {
      try {
        const next = await readLogs();
        if (active) { setEntries(next); setFailed(false); }
      } catch {
        if (active) setFailed(true);
      }
      if (active) timer = window.setTimeout(refresh, 3500);
    }
    void refresh();
    return () => { active = false; window.clearTimeout(timer); };
  }, [paused]);

  const rows = (entries ?? []).filter(row => !level || row.level === level).map(row => {
    const time = logTime.format(row.at);
    if ("message" in row) return { time, level: row.level, message: row.message, detail: "" };
    const result = reasons[row.reason ?? ""] ?? outcomes[row.outcome];
    return { time, level: row.level, message: row.protocol + " · " + row.model,
      detail: [row.stream ? "SSE" : "JSON", result, row.duration_ms + " ms"].join(" · ") };
  });
  const lines = rows.map(row => [row.time, levels[row.level], row.message, row.detail].filter(Boolean).join("  "));
  return <>
    <div className="kp-line kp-log-tools">
      <select aria-label="日志级别" value={level} onChange={e => setLevel(e.target.value)}>
        <option value="">全部级别</option>
        {Object.entries(levels).map(([value, name]) => <option key={value} value={value}>{name}</option>)}
      </select>
      <button className="kp-link" disabled={!entries} onClick={() => setPaused(!paused)}>
        {paused ? <><Play size={14}/>继续刷新</> : <><Pause size={14}/>暂停刷新</>}
      </button>
      {rows.length > 0 && <CopyAction key={level} name="复制当前日志" value={lines.join("\n")}/>}
    </div>
    <small className="kp-log-note">仅保留最近 200 条，退出应用后清除</small>
    {failed ? <p className="kp-warning" role="alert">{paused ? "日志读取失败，已暂停刷新" : "日志读取失败，将自动重试"}</p> :
      !entries ? <p className="kp-empty" role="status">正在读取日志</p> :
      !rows.length && <p className="kp-empty" role="status">{level ? "没有该级别的日志" : "暂无运行日志"}</p>}
    <ul className="kp-logs" aria-label="日志记录">
      {rows.map((row, i) => <li key={row.time + "-" + i}>
        <div className="kp-log-meta"><span data-level={row.level}>{levels[row.level]}</span><time>{row.time}</time></div>
        <div>{row.message}</div>
        {row.detail && <small>{row.detail}</small>}
      </li>)}
    </ul>
  </>;
}

function ModelChart({usage}: {usage: Usage}) {
  const models = Object.entries(usage.model_requests).sort(([a, x], [b, y]) => y - x || a.localeCompare(b));
  return <section className="kp-chart" aria-label="各模型请求量">
    <div className="kp-between"><strong>模型请求量</strong><small>{models.length} 个模型</small></div>
    {!models.length && <p className="kp-empty">暂无模型请求</p>}
    <ul>
      {models.map(([model, count]) => {
        const share = count / usage.requests;
        const percent = share < 0.001 ? "<0.1%" : share.toLocaleString("zh-CN", { style: "percent", maximumFractionDigits: 1 });
        return <li key={model}>
          <div className="kp-between"><code>{model}</code><span>{count} 次 <small>{percent}</small></span></div>
          <div className="kp-bar" aria-hidden="true"><div style={{ width: share * 100 + "%" }}/></div>
        </li>;
      })}
    </ul>
  </section>;
}

const formatCredits = (value: number) => value.toLocaleString("zh-CN", {maximumSignificantDigits: 10});
const poolLabels = { plan: "套餐", bonus: "赠送额度", addon: "加购额度" };

function AccountCredits({ revision, browser }: { revision: string; browser: boolean }) {
  const [request, setRequest] = useState(0);
  const [result, setResult] = useState<(AccountUsage & { updated: string }) | string>();
  useEffect(() => {
    let active = true;
    readAccountUsage(revision).then(
      value => { if (active) setResult({ ...value, updated: logTime.format(Date.now()) }); },
      cause => { if (active) setResult(String(cause)); },
    );
    return () => { active = false; };
  }, [revision, request]);

  const loading = result === undefined;
  const usage = typeof result === "object" ? result : undefined;
  const title = browser ? "Kicooper 登录账户用量" : "Kiro CLI 账户用量";
  return <section className="kp-quota" aria-label={title} aria-busy={loading}>
    <div className="kp-between">
      <strong>{title}{demo && " · 示例"}</strong>
      {usage?.plan && <span className="kp-plan">{usage.plan}</span>}
      <button className="kp-icon" aria-label="刷新账户用量" title="刷新账户用量" disabled={loading}
        onClick={() => { setResult(undefined); setRequest(request + 1); }}>
        <RefreshCw size={15} className={loading ? "spin" : ""}/>
      </button>
    </div>
    {loading && <small role="status">正在查询账户用量…</small>}
    {typeof result === "string" && <p className="kp-failed" role="alert">{result}</p>}
    {usage?.pools.map(({ kind, used, limit, expires_in_days: days }, i) =>
      <div className="kp-pool" key={i} data-exceeded={limit != null && used > limit}>
        <div className="kp-between">
          <span>{poolLabels[kind]}已用 <strong>{formatCredits(used)}{limit != null && " / " + formatCredits(limit)}</strong> credits</span>
          {limit != null && <span>{used > limit ? "超出 " : "剩余 "}{formatCredits(Math.abs(limit - used))}</span>}
        </div>
        {limit != null && limit > 0 && <div className="kp-bar" aria-hidden="true">
          <div style={{ width: Math.min(100, used / limit * 100) + "%" }}/>
        </div>}
        {days != null && <small>{days === 0 ? "今天到期" : days + " 天后到期"}</small>}
      </div>)}
    {usage && <div className="kp-between">
      {usage.reset && <small>套餐 {usage.reset} 重置</small>}
      <small>更新于 {usage.updated}</small>
    </div>}
  </section>;
}

function Events({data}:{data:Snapshot}) {
  const [path,setPath] = useState("");
  const s = data.service;
  if (!s) return <p className="kp-empty">启动代理后可查看本机请求统计</p>;
  const usage = path ? s.usage.endpoints[path] : s.usage.total;
  const rows = s.recent.filter(row => !path || path === "/v1/" + row.protocol.toLowerCase());
  const url = s.url + "/v1/usage" + path.replace("/v1/", "/");
  return <>
    <label className="kp-line">本次代理启动以来
      <select aria-label="查询接口" value={path} onChange={e=>setPath(e.target.value)}>
        <option value="">全部接口</option>
        {Object.keys(s.usage.endpoints).map(endpoint=><option key={endpoint}>{endpoint}</option>)}
      </select>
    </label>
    <div className="kp-line">
      <span>累计 {usage.requests} 次请求<small>其中 {usage.reported} 次上报额度</small></span>
      <strong>{usage.credits == null ? (usage.requests ? "未上报" : "—") : formatCredits(usage.credits)+" credits"}</strong>
    </div>
    <div className="kp-totals">
      {([["完成", usage.completed], ["失败", usage.failed], ["中断",usage.cancelled], ["进行中",usage.active]] as const).map(([name,value]) =>
        <div key={name}><small>{name}</small><strong>{value}</strong></div>)}
    </div>
    <ModelChart usage={usage}/>
    <div className="kp-line"><span>查询命令<small>GET {url.slice(s.url.length)}</small></span>
      <CopyAction key={path} name="复制用量查询命令" value={'curl "'+url+'" -H "Authorization: Bearer $KICOOPER_API_KEY"'}/>
    </div>
    <div className="kp-line">最近活动<small>仅保留全部接口最近 30 条明细</small></div>
    {rows.length===0 && <p className="kp-empty">暂无请求明细</p>}
    {rows.map((row,i)=><div className="kp-line" key={row.at+"-"+i}>
      <span className="kp-info"><strong>{row.protocol} · {row.model}</strong>
        <small>{new Date(row.at).toLocaleTimeString("zh-CN",{hour12:false})} · {row.duration_ms} ms · {row.credits == null ? "未上报" : formatCredits(row.credits)+" credits"}</small></span>
      <span className={row.outcome==="failed"?"kp-failed":""}>{reasons[row.reason??""]??outcomes[row.outcome]}</span>
    </div>)}
  </>;
}

const appLabels = { cached: "本地记录", identified: "本地记录", usage_only: "仅有本地用量记录", missing: "未找到本地记录",
  signed_out: "无登录信息", unknown: "无法读取" };
const cliLabels = { running: "代理使用中", ready: "已登录", missing: "未找到", signed_out: "等待登录",
  unknown: "无法确认", changed: "待确认" };

function appIdentityLabel(app?: AppIdentity) {
  if (app?.state === "identified") return "本次运行 · 账户 " + app.account_label;
  return app?.state === "cached" ? app.email : null;
}

function AccountDetails({ data, app, scanning, pair }: {
  data?: Snapshot; app?: AppIdentity; scanning: boolean; pair: () => void;
}) {
  const cli = data?.identity;
  const appActive = data?.source === "app" && !!data.service;
  const browserActive = data?.source === "browser" && !!data.service;
  const usingCli = !appActive && !browserActive;
  const cliState = data?.cli_state ?? data?.state;
  const cached = app?.state === "cached";
  const identified = app?.state === "identified";
  const usageOnly = app?.state === "usage_only";
  const profileMatch = usingCli && cli && !scanning && (cached || identified)
    && typeof app.cli_revision === "string" && app.cli_revision === data.revision ? app.profile_match : null;
  let comparison = "";
  if (usingCli && cli && cached && !scanning) {
    if (!cli.email || !app.email) comparison = "邮箱信息不完整，无法核对。";
    else if (cli.email.toLowerCase() !== app.email.toLowerCase()) comparison = "APP 记录与 CLI 的邮箱不同。";
    else comparison = "APP 记录与 CLI 的邮箱相同。";
  }
  return <>
    <section className="kp-identity" aria-label="Kiro CLI">
      <div className="kp-between">
        <strong><Terminal size={16}/>Kiro CLI</strong>
        <small>{!usingCli ? "上次检测" : cliState && !scanning ? cliLabels[cliState] : "检测中…"}</small>
      </div>
      {cli && (!scanning || !usingCli) && <p>{cli.email || "未提供邮箱"}<small>{cli.provider}</small></p>}
      {data?.notice && usingCli && !scanning && <small>{cliState==="missing" ? "使用 CLI 代理需先安装 Kiro CLI。" : data.notice}</small>}
    </section>
    <section className="kp-identity" aria-label="Kiro APP" aria-live="polite">
      <div className="kp-between">
        <strong><AppWindow size={16}/>Kiro APP</strong>
        <small>{appActive ? "代理使用中" : app ? appLabels[app.state] : "检测中…"}</small>
      </div>
      {(cached || usageOnly || identified) && <p>
        {usageOnly ? "未找到账户邮箱" : appIdentityLabel(app) || "未提供邮箱"}
        <span className="kp-between">
          {app.profile_name && <small>本地配置 · {app.profile_name}</small>}
          {app.synced_ms != null && <small>用量同步于 {new Date(app.synced_ms).toLocaleString("zh-CN", {
            dateStyle: "short", timeStyle: "short", hour12: false })}</small>}
        </span>
      </p>}
      {identified && <small>本地记录未提供邮箱。重启 Kicooper 后，账户编号会重置。</small>}
      {data?.service ? <small>{appActive ? "每次请求需在 Kiro 中确认，停止后需重新配对。" :
        browserActive ? "请先在主页停止代理，再使用 APP。" : "请先在主页停止 CLI 代理，再使用 APP。"}</small> :
        <button className="kp-connect" onClick={pair} disabled={!data}>
          <Plug size={15}/>使用 APP 启动代理<small>实验功能</small><ChevronRight size={14}/>
        </button>}
    </section>
    <div className="kp-identity-note">
      {comparison && <p>{comparison}</p>}
      {typeof profileMatch === "boolean" && <>
        <p>{cached && "APP 本地配置"}{profileMatch ? "与 CLI 使用相同 Profile" : "与 CLI 使用不同 Profile"}</p>
        <small>仅凭 Profile 无法确认是否登录了同一账户。</small>
      </>}
      <small>{browserActive ? "代理和用量查询使用 Kicooper 登录账户。" : appActive ? "代理使用 Kiro APP，用量查询仅显示本机统计。" :
        data?.service ? "代理和用量查询使用 CLI 账户。" : "APP 代理需在 Kiro 中配对，无需安装 CLI。"}</small>
      {(cached || identified) && <small>APP 记录可能滞后，请在 Kiro 中确认登录状态。</small>}
    </div>
    {usingCli && data && cliState !== "missing" &&
      <div className="kp-field"><code>kiro-cli login</code><CopyAction name="复制命令" value="kiro-cli login"/></div>}
    {!appActive && data?.service && <div className="kp-line">命令沙盒<strong>{data.service.sandbox ? "已请求开启" : "CLI 未声明支持"}</strong></div>}
  </>;
}

// APP scans run independently of CLI actions and never change the proxy's revision.
function useAppIdentity(cliRevision?: string) {
  const [app, setApp] = useState<AppIdentity>();
  const seq = useRef(0);
  const retried = useRef<string | undefined>(undefined);
  const load = useCallback(async (retryFor?: string) => {
    const ticket = ++seq.current;
    retried.current = retryFor;
    if (!retryFor) setApp(undefined);
    try {
      const next = await readAppIdentity();
      if (ticket === seq.current) setApp(next);
    } catch {
      if (ticket === seq.current) setApp({ state: "unknown", email: null, profile_name: null });
    }
  }, []);
  const refreshApp = useCallback(() => load(), [load]);
  // A busy CLI scan never delays APP details. If there is a profile to
  // compare, refresh it once after the current CLI snapshot becomes available.
  useEffect(() => {
    if (cliRevision && app?.cli_revision !== undefined &&
        app.cli_revision !== cliRevision && retried.current !== cliRevision)
      void load(cliRevision);
  }, [app, cliRevision, load]);
  useEffect(() => {
    void refreshApp();
    window.addEventListener("focus", refreshApp);
    return () => { window.removeEventListener("focus", refreshApp); };
  }, [refreshApp]);
  return { app, refreshApp };
}

export function ProxyPanel() {
  const [view,setView]=useState<View>("home");
  const [data,setData]=useState<Snapshot>();
  const [login,setLogin]=useState(false);
  const closeLogin=useCallback(()=>setLogin(false),[]);
  // Background status checks also hold the native CLI lock. Only foreground
  // actions should disable controls or display a spinner.
  const [inFlight,setInFlight]=useState<Command>();
  const pending=inFlight==="status" ? undefined : inFlight;
  const {app,refreshApp}=useAppIdentity(
    view==="identity" && data?.source!=="app" && data?.source!=="browser" && data?.identity && !inFlight ? data.revision : undefined);
  const [error,setError]=useState("");
  const [statusFailed,setStatusFailed]=useState(false);
  const [model,setModel]=useState(followDefault);
  const [port,setPort]=useState(()=>localStorage.getItem("kp.port") || "8337");
  const [auto,setAuto]=useState(()=>localStorage.getItem("kp.auto")==="on");
  const current=useRef<Snapshot | undefined>(undefined);
  const seq=useRef(0);
  const lock=useRef(false);
  // Only try auto-start on the first status check, never after an explicit stop.
  const attempted=useRef(false);
  const valid=/^\d{4,5}$/.test(port)&&Number(port)>=1024&&Number(port)<=65535;
  const execute=useCallback(async (action:Command, pairing?:string)=>{
    const quiet=action==="status";
    if(lock.current)return;
    if(action==="start_app" && (!pairing || !valid || !current.current || current.current.service))return;
    if((action==="start_browser" || action==="forget_browser") && current.current?.service)return;
    if(action==="start_browser" && (!valid || !current.current?.browser || current.current.browser_error))return;
    if(!quiet){lock.current=true;setError("");}
    setInFlight(action);
    const ticket=++seq.current;
    try {
      const next=await command(action,valid?Number(port):8337,current.current?.revision,pairing);
      if(ticket!==seq.current)return;
      setStatusFailed(false);
      if(current.current?.revision!==next.revision){
        setModel(followDefault);
        if(current.current?.service && !next.service)setView(page => page === "logs" || page === "identity" ? page : "home");
        else if(!next.service && next.state !== "ready")setView(page => page === "activity" ? "home" : page);
      }
      current.current=next;setData(next);
      if(action==="start_app" && (next.source!=="app" || !next.service))
        setError("未启动 APP 代理，请核对当前状态后重新配对。");
      if(action==="start_browser"){
        if(next.source==="browser" && next.service)setView("home");
        else setError("未启动 Kicooper 账户代理，请重新核对账户。");
      }
      if(next.service)setView(page=>page==="pairing"?"home":page);
    } catch(cause) {
      if(ticket!==seq.current)return;
      if(quiet || action==="scan")setStatusFailed(true);
      else setError(action==="start_app"?appStartError(cause):String(cause));
    } finally {
      if(!quiet)lock.current=false;
      if(ticket===seq.current)setInFlight(undefined);
    }
  },[port,valid]);

  useEffect(()=>{
    // Opening the system browser can blur the tray. Refresh once the dialog closes.
    if(login)return;
    void execute("status");
    const poll=window.setInterval(()=>void execute("status"),3500);
    function focus(){if(current.current)void execute("scan");}
    window.addEventListener("focus",focus);
    return ()=>{clearInterval(poll);window.removeEventListener("focus",focus);};
  },[execute,login]);
  useEffect(()=>{
    if(!data || attempted.current)return;
    attempted.current=true;
    if(data.state==="ready" && auto && valid && !demo)void execute("start");
  },[data,auto,execute,valid]);
  useEffect(()=>{
    if(login)return;
    const onKey=(e:KeyboardEvent)=>{
      if(e.defaultPrevented||e.isComposing||e.key!=="Escape")return;
      if(view!=="home")setView(view==="pairing"?"identity":"home");
      else if(!demo)void invoke("hide_proxy");
    };
    window.addEventListener("keydown",onKey);
    return ()=>window.removeEventListener("keydown",onKey);
  },[view,login]);

  const service=data?.service;
  const appActive=data?.source==="app" && !!service;
  const browserActive=data?.source==="browser" && !!service;
  const browserSaved=!!data?.browser && !data.browser_error;
  const browserReady=browserSaved && !service && data?.state==="signed_out";
  const showBrowser=browserActive || (browserSaved && !service && !data?.identity);
  // The alias follows the active provider's setting.
  const modelIds = service?.models.filter(id => id !== followDefault) ?? [];
  const modelCount = appActive ? appModel : modelIds.length ? modelIds.length + " 个模型" : browserActive ? "Kiro 默认模型" : "CLI 默认模型";
  const selectedModel = model === followDefault ? modelLabel(data) : model;
  const isQuickConnect = connectionViews.some(id => id === view);
  const identityLabel=showBrowser ? data?.browser?.email || data?.browser?.profile || "Kicooper 登录" :
    appActive ? "已配对 Kiro 扩展" : data?.identity ? data.identity.email || data.identity.provider : data && appIdentityLabel(app);
  const connected=!!service;
  const canStart=browserReady||data?.state==="ready"||data?.state==="changed";
  const toggleLabel=connected?"停止代理":"启动代理";
  const blocked=!!data&&!canStart&&!connected;
  const starting=pending==="start" || pending==="start_app" || pending==="start_browser";
  const title=starting?"正在建立会话":pending==="stop"?"正在停止代理":browserReady?labels.ready:data?labels[data.state]:"正在检查 Kiro CLI";
  const disabled=!!pending;
  function nav(page:View){
    setView(page);setError("");
    if(page==="activity")void execute("status");
    if(page==="identity")void refreshApp();
    if(page==="pairing")attempted.current=true;
  }
  const rescan=<button className="kp-icon" aria-label="重新检测" title="重新检测"
    onClick={()=>{void refreshApp();void execute("scan");}} disabled={disabled}>
    <RefreshCw size={16} className={pending==="scan"?"spin":""}/></button>;

  return <div className="kp-stage" data-demo={demo}>
    <main className="kp-panel" aria-label="Kicooper" data-home={view === "home"}>
      {view==="home" && connected && signal}
      <header>
        {view==="home"?<img className="kp-logo" src={brand} alt="" draggable={false}/>:
          <button className="kp-icon" aria-label={view==="pairing"?"返回账户":"返回主页"}
            onClick={()=>nav(view==="pairing"?"identity":"home")}><ArrowLeft size={18}/></button>}
        <h1>{isQuickConnect ? "快速接入" : titles[view]}</h1>
        <div className="kp-actions">
          {((view==="home" && (!connected || statusFailed)) || view==="identity" || view==="pairing") && rescan}
          {view!=="settings"&&<button className="kp-icon" aria-label="偏好设置" title="偏好设置" onClick={()=>nav("settings")}><Settings2 size={18}/></button>}
          {!demo && <>
            <button className="kp-icon" aria-label="收起窗口" title="收起窗口" onClick={()=>void invoke("hide_proxy")}><Minus size={17}/></button>
            <button className="kp-quit" aria-label="退出 Kicooper" title={connected ? "退出 Kicooper 并停止代理" : "退出 Kicooper"}
              onClick={()=>void invoke("quit_proxy")}><Power size={15}/>退出</button>
          </>}
        </div>
      </header>
      <div className="kp-body" key={isQuickConnect ? "connect" : view}>
        {statusFailed && <p role="alert" className="kp-warning">无法刷新代理状态，请重新检测。</p>}
        {error&&<div role="alert" className="kp-warning">{error}<button aria-label="关闭提示" onClick={()=>setError("")}><X size={14}/></button></div>}
        {view==="home"&&<>
          <div className="kp-state" data-running={connected} data-warn={blocked||data?.state==="changed"}>
            <div className="kp-info">
              <h2 aria-live="polite">
                {starting||pending==="stop"||!data ? <LoaderCircle className="spin" size={18}/> : <i/>}
                {title}
              </h2>
              <button className="kp-account" title="Kiro 账户" onClick={()=>nav("identity")}>
                <span>{identityLabel || "查看 Kiro 账户"}</span>
                {identityLabel && <b>{showBrowser ? "Kicooper" : appActive ? "APP" : data?.identity ? "CLI" : "APP 记录"}</b>}<ChevronRight size={14}/>
              </button>
            </div>
            {(connected || data?.state==="ready") && <button className="kp-switch" role="switch" aria-checked={connected}
              aria-label={toggleLabel} title={connected?toggleLabel:"启动 CLI 代理"} disabled={disabled || (!connected && !valid)}
              onClick={()=>void execute(connected?"stop":"start")}><span/></button>}
          </div>
          {browserReady && <button className="kp-button primary wide" disabled={disabled || statusFailed || !valid}
            onClick={()=>void execute("start_browser")}><Power size={16}/>使用此账户启动代理</button>}
          {blocked && <>
            {!browserSaved && <button className="kp-link" onClick={()=>nav("identity")}>Kicooper 登录<ChevronRight size={14}/></button>}
            {browserSaved && data.state==="missing" && <small>使用已保存账户需安装 Kiro CLI 3.9 或更高版本，无需登录 CLI。</small>}
            {appIdentityLabel(app) ?
              <div><button className="kp-link" onClick={()=>nav("pairing")}>通过 Kiro APP 配对，无需 CLI<ChevronRight size={14}/></button></div> :
              data.notice && data.state!=="signed_out" && !browserSaved && <p className="kp-failed" role="alert">{data.notice}</p>}
            {data.state!=="missing" &&
            <div className="kp-field"><code>kiro-cli login</code><CopyAction name="复制命令" value="kiro-cli login"/></div>
            }
          </>}
          {data?.state==="changed" && <button className="kp-button primary wide" disabled={disabled||!valid} onClick={()=>void execute("start")}>
            <Power size={16}/>确认账户并启动</button>}
          {canStart && !valid && <p className="kp-failed">请先在偏好设置中填写有效端口。</p>}
          {data && service && pending!=="stop" && <>
            <AccessFields data={data}>
              <button className="kp-access-row kp-model-link" aria-label={modelCount} aria-description={selectedModel}
                title={selectedModel} onClick={()=>nav("models")}>
                <span className="kp-access-label"><Layers size={16}/>模型</span>
                <span className="kp-selection">{modelIds.length ? selectedModel : modelCount}</span>
                {modelIds.length > 0 && <small>{modelCount}</small>}<ChevronRight size={16}/>
              </button>
            </AccessFields>
            <button className="kp-connect" onClick={()=>nav("connect")}>
              <Plug size={17}/>快速接入<small>CC Switch / API 示例</small><ChevronRight size={16}/>
            </button>
          </>}
          <nav className="kp-shortcuts" aria-label="工具">
            {connected && <button onClick={()=>nav("test")}><MessageCircleMore size={16}/>单轮对话</button>}
            {(connected || data?.state==="ready") && <button onClick={()=>nav("activity")}><ChartColumn size={16}/>用量查询</button>}
            <button onClick={()=>nav("logs")}><ScrollText size={16}/>运行日志</button>
          </nav>
        </>}
        {isQuickConnect && <div className="kp-methods" role="group" aria-label="接入方式">
          {connectionViews.map(id => <button key={id} aria-pressed={view===id} onClick={()=>nav(id)}>
            {titles[id]}
          </button>)}
        </div>}
        {view==="connect" && data && service && <SwitchImport key={data.revision} data={data} model={model} onModel={setModel}/>}
        {view==="models" && service && <ModelList ids={modelIds} current={service.model} source={data.source}
          selected={model} select={setModel}/>}
        {view==="identity"&&<>
          <BrowserAccount key={data?.revision} data={data} valid={valid} disabled={disabled || statusFailed}
            login={()=>{attempted.current=true;setError("");setLogin(true);}}
            start={()=>void execute("start_browser")} forget={()=>void execute("forget_browser")}/>
          <AccountDetails data={data} app={app} scanning={pending==="scan"} pair={()=>nav("pairing")}/>
        </>}
        {view==="pairing"&&data&&!service&&<AppPairing key={data.revision} account={appIdentityLabel(app)} auto={auto}
          disabled={disabled || statusFailed} starting={pending==="start_app"} portValid={valid}
          start={pairing=>void execute("start_app",pairing)}/>}
        {view==="settings"&&<>
          <label className="kp-line">本机端口<input type="number" aria-label="本机端口" min={1024} max={65535} value={port}
            disabled={connected||disabled} onChange={e=>{setPort(e.target.value);
              if(e.target.validity.valid&&e.target.value)localStorage.setItem("kp.port",e.target.value);}}/></label>
          {!valid&&<p className="kp-failed">端口范围为 1024 至 65535</p>}
          <label className="kp-line">打开应用时自动开启代理（仅 CLI）<input type="checkbox" checked={auto}
            onChange={e=>{setAuto(e.target.checked);localStorage.setItem("kp.auto",e.target.checked?"on":"off");}}/></label>
        </>}
        {data&&(view==="responses"||view==="messages")&&<Connection key={view} data={data} messages={view==="messages"} model={model} onModel={setModel}
          checking={disabled} onCheck={()=>void execute("check")}/>}
        {data&&view==="activity"&&<>
          {appActive ? <p className="kp-empty">仅显示本机统计。账户用量请在 Kiro APP 中查看。</p> :
            <AccountCredits key={data.revision} revision={data.revision} browser={browserActive}/>}
          <Events data={data}/>
        </>}
        {view==="logs"&&<RuntimeLogs/>}
        {data&&service&&view==="test"&&<Chat key={data.revision} data={data} model={model} onModel={setModel}/>}
      </div>
      {login && <BrowserLogin close={closeLogin}/>}
    </main>
  </div>;
}
