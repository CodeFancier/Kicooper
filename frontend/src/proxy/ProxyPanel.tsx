import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Activity, ArrowLeft, ArrowUp, ChevronRight, CircleAlert, Copy,
  History, Layers, LoaderCircle, Minus, Power, RefreshCw, Search, Settings2,
  SquareTerminal, Sun, Terminal, TextCursorInput, X,
} from "lucide-react";
import { command, copySecret, demo, sendText, type Command, type Snapshot } from "./runtime";
import brand from "../assets/kicooper-logo-transparent.png";
import "./proxy.css";

const titles = { home: "Kicooper", settings: "偏好设置", identity: "Kiro CLI 登录", models: "模型列表",
  responses: "Responses", messages: "Messages", activity: "最近活动", test: "单轮对话" };
const followCli = "kiro-default";
type View = keyof typeof titles;
const labels = { running: "本机代理已就绪", ready: "Kiro CLI 已登录", missing: "未找到 Kiro CLI",
  signed_out: "等待 CLI 登录", unknown: "需要确认身份", changed: "请确认当前账户" };
const outcomes = { completed: "完成", failed: "失败", cancelled: "中断" };
const reasons: Record<string, string> = {
  connection: "无法建立会话", identity: "登录状态变化", model: "模型不可用", protocol: "回复格式异常",
  timeout: "响应超时", unsupported_input: "仅支持单轮文本", interrupted: "连接中断",
  upstream_auth: "请重新登录", tool_denied: "已拦截工具调用",
};

function CopyAction({ name, value, secret, compact }: {
  name: string; value?: string; secret?: string; compact?: boolean;
}) {
  const [result, setResult] = useState("");
  useEffect(() => {
    if (!result) return;
    const timer = window.setTimeout(() => setResult(""), 2100);
    return () => window.clearTimeout(timer);
  }, [result]);
  async function copy() {
    try {
      if (secret) await copySecret(secret);
      else await navigator.clipboard.writeText(value ?? "");
      setResult("已复制");
    } catch { setResult("复制失败"); }
  }
  return <button className="kp-copy" onClick={copy} aria-label={name} title={name} type="button">
    {result ? <span role="status">{result}</span> : <><Copy size={14}/>{!compact && name}</>}
  </button>;
}

function Row({ icon, label, note, onClick, end }: {
  icon: ReactNode; label: string; note: string; onClick: () => void; end: string;
}) {
  return <button className="kp-row" onClick={onClick}>
    <span className="kp-symbol">{icon}</span>
    <span className="kp-info"><strong>{label}</strong><small>{note}</small></span>
    <span className="kp-end">{end}</span><ChevronRight size={16}/>
  </button>;
}

function Connection({ data, messages, model, onModel, onCheck, checking }: {
  data: Snapshot; messages: boolean; model: string; onModel: (model: string) => void;
  onCheck: () => void; checking: boolean;
}) {
  const s = data.service;
  if (!s) return <p className="kp-note">请先返回首页启动代理。</p>;
  const path = messages ? "/v1/messages" : "/v1/responses";
  const body = messages ? { model, max_tokens: 256, messages: [{ role: "user", content: "Hello" }], stream: true }
    : { model, input: "Hello", store: false, stream: true };
  const quoted = JSON.stringify(body).replaceAll("'", "'\\''");
  const request = ["curl -N " + s.url + path,'-H "Authorization: Bearer $KICOOPER_API_KEY"',
    "-H 'Content-Type: application/json'", ...(messages ? ["-H 'anthropic-version: 2023-06-01'"] : []),
    "-d '" + quoted + "'"].join(" " + String.fromCharCode(92, 10) + "  ");
  return <>
    <div className="kp-field">
      <code>{s.url + path}</code><CopyAction name="复制" value={s.url+path}/>
    </div>
    <div className="kp-line"><span>本地 API 密钥</span><CopyAction secret={data.revision} name="复制密钥"/></div>
    <ModelChoice data={data} value={model} change={onModel}/>
    <div className="kp-line">
      <span>本机鉴权 {data.checked_ms == null ? "待验证" : "通过 · "+ data.checked_ms +" ms"}</span>
      <button className="kp-link" disabled={checking} onClick={onCheck}><RefreshCw size={14} className={checking ? "spin" : ""}/>重新检测</button>
    </div>
    <p className="kp-note">密钥在代理停止后失效。先将它设为终端环境变量 KICOOPER_API_KEY，再运行示例。请求会消耗 Kiro 额度。</p>
    <div className="kp-between"><b>单轮文本示例</b><CopyAction name="复制示例" value={request}/></div>
    <pre className="kp-code">{request}</pre>
    <p className="kp-note">{messages ? "Claude Code" : "Codex CLI"} 的完整工具流程尚未支持。{messages && "max_tokens 用于格式校验，CLI 不保证按此截断。"}</p>
  </>;
}

function ModelChoice({ data, value, change }: {data: Snapshot; value: string; change: (model: string) => void}) {
  return <label className="kp-line">模型<select aria-label="选择模型" value={value} onChange={e => change(e.target.value)}>
    {data.service?.models.map(id => <option value={id} key={id}>{id === followCli ?
      "跟随 CLI" + (data.service?.model ? " · " + data.service.model : "") : id}</option>)}
  </select></label>;
}

function ModelList({ ids, current, selected, select }: {
  ids: string[]; current: string | null; selected: string; select: (id: string) => void;
}) {
  const [query, setQuery] = useState("");
  const search = useRef<HTMLInputElement>(null);
  const needle = query.trim().toLowerCase();
  const matches = ids.filter(id => id.toLowerCase().includes(needle));

  function option(id: string) {
    const follow = id === followCli;
    return <div className="kp-model-option" data-selected={selected === id}>
      <label>
        <input type="radio" name="model" value={id} checked={selected === id}
          onChange={() => select(id)} aria-label={follow ? "跟随 CLI" : id}/>
        {follow ? <><strong>跟随 CLI</strong>{current && <small>{current}</small>}</> : <code>{id}</code>}
      </label>
      <CopyAction name={"复制模型 ID " + id} value={id} compact/>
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
    {!needle && option(followCli)}
    {ids.length ? <>
      <div className="kp-model-count" role="status">
        {needle ? "匹配 " + matches.length + " / " + ids.length : "可用模型 · " + ids.length}
      </div>
      <ul aria-label="可用模型">
        {matches.map(id => <li key={id}>{option(id)}</li>)}
      </ul>
      {!matches.length && <p className="kp-note">没有匹配的模型，请尝试其他关键词。</p>}
    </> : <p className="kp-note">Kiro CLI 未返回可选模型，当前使用 CLI 默认模型。</p>}
    <p className="kp-note">选择用于本次运行的单轮对话和接入示例。</p>
  </section>;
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
      <textarea aria-label="发送给 Kiro 的消息" autoFocus rows={4} value={text} placeholder="输入一条文本消息"
        onChange={e=>setText(e.target.value)} maxLength={16000}/>
      <div className="kp-between"><small>{demo ? "模拟对话，不会发送到 Kiro" : "将发送到 Kiro，可能消耗额度"}</small>
        <button className="kp-button primary" type="submit" disabled={!text.trim() || waiting}>
          {waiting ? <LoaderCircle size={16} className="spin"/> : <ArrowUp size={16}/>}{waiting ? "等待回复" : "发送"}
        </button></div>
    </fieldset>
    <div aria-live="polite">{reply && <><div className="kp-between"><b>Kiro</b><CopyAction name="复制回复" value={reply}/></div>
      <div className="kp-reply">{reply}</div></>}
      {error && <p className="kp-warning" role="alert">{error}</p>}</div>
    <p className="kp-note">每次发送开启独立会话。离开页面将清除显示内容，已发送的请求仍可能完成。停止代理可中断请求。</p>
  </form>;
}

function Events({data}:{data:Snapshot}) {
  const s=data.service;
  if(!s) return <p className="kp-note">启动代理后会显示本次运行中的请求记录。</p>;
  const credits=s.recent.flatMap(row=>row.credits == null?[]:[row.credits]);
  return <>
    <div className="kp-totals">
      {([["完成", s.completed], ["失败", s.failed], ["中断",s.cancelled], ["进行中",s.active]] as const).map(([name,value]) =>
        <div key={name}><small>{name}</small><strong>{value}</strong></div>)}
    </div>
    <div className="kp-between"><b>最近 {s.recent.length} 笔</b><small>已报告额度 {credits.length ?
      credits.reduce((a,b)=>a+b,0).toLocaleString("zh-CN",{maximumFractionDigits:6}) : "—"}</small></div>
    {s.recent.length===0 && <p className="kp-note">暂无请求。接入检测不会触发推理。</p>}
    {s.recent.map((row,i)=><div className="kp-line" key={row.at+"-"+i}>
      <span className="kp-info"><strong>{row.protocol} · {row.model}</strong>
        <small>{new Date(row.at).toLocaleTimeString("zh-CN",{hour12:false})} · {row.duration_ms} ms</small></span>
      <span className={row.outcome==="failed"?"kp-failed":""}>{reasons[row.reason??""]??outcomes[row.outcome]}</span>
    </div>)}
    <p className="kp-note">代理仅在内存中保留最近 30 笔请求的元数据，不记录正文。Kiro CLI 自身的会话记录由 CLI 管理。</p>
  </>;
}

export function ProxyPanel() {
  const [view,setView]=useState<View>("home");
  const [data,setData]=useState<Snapshot>();
  const [pending,setPending]=useState<Command>();
  const [error,setError]=useState("");
  const [model,setModel]=useState(followCli);
  const [port,setPort]=useState(()=>localStorage.getItem("kp.port") || "8337");
  const [auto,setAuto]=useState(()=>localStorage.getItem("kp.auto")==="on");
  const current=useRef<Snapshot | undefined>(undefined);
  const seq=useRef(0);
  const lock=useRef(false);
  // Only try auto-start on the first status check, never after an explicit stop.
  const attempted=useRef(false);
  const valid=/^\d{4,5}$/.test(port)&&Number(port)>=1024&&Number(port)<=65535;
  const execute=useCallback(async (action:Command)=>{
    const quiet=action==="status";
    if(lock.current)return;
    if(!quiet){lock.current=true;setPending(action);setError("");}
    const ticket=++seq.current;
    try {
      const next=await command(action,valid?Number(port):8337,current.current?.revision);
      if(ticket!==seq.current)return;
      if(current.current?.revision!==next.revision){
        setModel(followCli);
        if(current.current?.service && !next.service)setView("home");
      }
      current.current=next;setData(next);
    } catch(cause) {
      if(ticket===seq.current)setError(String(cause));
    } finally {if(!quiet){lock.current=false;setPending(undefined);}}
  },[port,valid]);

  useEffect(()=>{
    void execute("status");
    const poll=window.setInterval(()=>void execute("status"),3500);
    function focus(){if(current.current)void execute("scan");}
    window.addEventListener("focus",focus);
    return ()=>{clearInterval(poll);window.removeEventListener("focus",focus);};
  },[execute]);
  useEffect(()=>{
    if(!data || attempted.current)return;
    attempted.current=true;
    if(data.state==="ready" && auto && valid && !demo)void execute("start");
  },[data,auto,execute,valid]);
  useEffect(()=>{
    const onKey=(e:KeyboardEvent)=>{
      if(e.defaultPrevented||e.isComposing||e.key!=="Escape")return;
      if(view!=="home")setView("home");
      else if(!demo)void invoke("hide_proxy");
    };
    window.addEventListener("keydown",onKey);
    return ()=>window.removeEventListener("keydown",onKey);
  },[view]);

  const service=data?.service;
  // The alias follows the CLI setting and is not another model.
  const modelIds = service?.models.filter(id => id !== followCli) ?? [];
  const identity=data?.identity;
  const connected=!!service;
  const canStart=data?.state==="ready"||data?.state==="changed";
  const blocked=!!data&&!canStart&&!connected;
  const title=pending==="start"?"正在建立会话":pending==="stop"?"正在停止代理":data?labels[data.state]:"正在检查 Kiro CLI";
  const last=service?.recent[0];
  const disabled=!!pending;
  const recent=service?.active ? service.active+" 笔请求进行中" : last ?
    last.protocol+" · "+outcomes[last.outcome]+" · "+last.duration_ms+" ms" :
    connected?"本机鉴权通过 · 等待请求":"最近活动";
  function nav(page:View){setView(page);setError("");}
  const rescan=<button className="kp-link" onClick={()=>void execute("scan")} disabled={disabled}>
    <RefreshCw size={14} className={pending==="scan"?"spin":""}/>重新检测</button>;

  return <div className="kp-stage" data-demo={demo}>
    <main className="kp-panel" aria-label="Kicooper">
      <header>
        {view==="home"?<img className="kp-logo" src={brand} alt="" draggable={false}/>:
          <button className="kp-icon" aria-label="返回主页" onClick={()=>nav("home")}><ArrowLeft size={18}/></button>}
        <h1>{titles[view]}</h1>{demo&&<small>模拟预览</small>}
        <div className="kp-actions">
          {view!=="settings"&&<button className="kp-icon" aria-label="偏好设置" onClick={()=>nav("settings")}><Settings2 size={18}/></button>}
          {!demo&&<button className="kp-icon" aria-label="收起窗口" onClick={()=>void invoke("hide_proxy")}><Minus size={17}/></button>}
        </div>
      </header>
      <div className="kp-body" key={view}>
        {error&&<div role="alert" className="kp-warning">{error}<button aria-label="关闭提示" onClick={()=>setError("")}><X size={14}/></button></div>}
        {view==="home"&&<>
          <div className="kp-hero" data-running={connected} data-warn={blocked||data?.state==="changed"}>
            <div className="kp-state">
              {pending==="start"||pending==="stop"||!data ? <LoaderCircle className="spin" size={19}/> : <i/>}
              <h2 aria-live="polite">{title}</h2>
              <button className="kp-switch" role="switch" aria-checked={connected} aria-label={connected?"停止代理":"启动代理"}
                disabled={disabled||!data||blocked||!valid||data.state==="changed"}
                onClick={()=>void execute(connected?"stop":"start")}><span/></button>
            </div>
            <div className="kp-address">
              <code>{service?.url.replace("http://","") || "127.0.0.1:"+port}</code>
              <span>{connected?"只允许本机访问":blocked?"等待登录":"尚未监听"}</span>
            </div>
            <button className="kp-account" onClick={()=>nav("identity")}>
              <SquareTerminal size={23}/>
              <span className="kp-info"><strong>{identity?.email || identity?.provider || "Kiro CLI"}</strong>
              <small>{identity ? (identity.email?identity.provider+" · ":"")+(connected?"ACP 会话已验证":"使用 CLI 登录") : "查看登录方式"}</small></span>
              <ChevronRight size={16}/>
            </button>
          </div>
          {data?.state==="changed" ? <>
            <p className="kp-note">上次会话已结束。确认后将为当前账户生成新的本机密钥。</p>
            <button className="kp-button primary wide" disabled={disabled||!valid} onClick={()=>void execute("start")}>确认账户并启动</button>
          </> : blocked||!data ? <>
            <p className="kp-note">{data?.notice||"在终端完成登录后，代理将自动检测当前身份。"}</p>
            <div className="kp-field"><code>kiro-cli login</code><CopyAction name="复制命令" value="kiro-cli login"/></div>
            {rescan}
          </> : !connected ? <>
            <h3>使用当前登录</h3>
            <p className="kp-note">由 Kiro CLI 处理登录。开启后生成临时本地密钥，仅接收已授权的单轮文本请求。</p>
            <button className="kp-button primary wide" disabled={disabled||!valid} onClick={()=>void execute("start")}>
              <Power size={16}/>{pending==="start"?"正在连接 Kiro CLI…":"开启本机代理"}</button>
            {!valid&&<p className="kp-failed">请先在偏好设置中填写有效端口。</p>}
          </> : <>
            <div className="kp-between"><b>客户端接入</b><small>单轮文本 · 支持流式</small></div>
            <Row icon={<Terminal size={18}/>} label="Responses" note="OpenAI 格式" end="/v1/responses" onClick={()=>nav("responses")}/>
            <Row icon={<Sun size={18}/>} label="Messages" note="Anthropic 格式" end="/v1/messages" onClick={()=>nav("messages")}/>
            <div className="kp-shortcuts">
              <button onClick={()=>nav("test")}><TextCursorInput size={16}/>单轮对话</button>
              <button onClick={()=>nav("models")} title={model === followCli ? "跟随 CLI" : model}>
                <Layers size={16}/>{modelIds.length ? modelIds.length+" 个模型" : "CLI 默认模型"}
              </button>
            </div>
          </>}
        </>}
        {view==="models" && service && <ModelList ids={modelIds} current={service.model}
          selected={model} select={setModel}/>}
        {view==="identity"&&<>
          <div className="kp-line">登录方式<strong>{identity?.provider??"等待登录"}</strong></div>
          {identity?.email&&<div className="kp-line">当前账户<strong>{identity.email}</strong></div>}
          <div className="kp-line">账户检测{rescan}</div>
          <div className="kp-field"><code>kiro-cli login</code><CopyAction name="复制命令" value="kiro-cli login"/></div>
          <p className="kp-note">在终端登录或切换账户。检测到身份变化后，旧密钥会失效，请返回首页确认。</p>
          {data&&service&&<>
            <div className="kp-line">命令沙盒<strong>{service.sandbox?"已请求开启":"CLI 未声明支持"}</strong></div>
            <p className="kp-note">代理拒绝工具与权限请求，Kiro 自身仍是具备内置工具的 Agent。仅向可信本机应用提供密钥。</p>
          </>}
        </>}
        {view==="settings"&&<>
          <label className="kp-line">本机端口<input type="number" aria-label="本机端口" min={1024} max={65535} value={port}
            disabled={connected||disabled} onChange={e=>{setPort(e.target.value);
              if(e.target.validity.valid&&e.target.value)localStorage.setItem("kp.port",e.target.value);}}/></label>
          {!valid&&<p className="kp-failed">端口范围为 1024 至 65535</p>}
          <label className="kp-line">打开应用时自动开启代理<input type="checkbox" checked={auto}
            onChange={e=>{setAuto(e.target.checked);localStorage.setItem("kp.auto",e.target.checked?"on":"off");}}/></label>
          <p className="kp-note">开启时使用当前 CLI 身份。仅监听 127.0.0.1，停止后密钥即失效。两次运行间只保留偏好设置。</p>
          {!demo&&<button className="kp-link" onClick={()=>void invoke("quit_proxy")}><Power size={15}/>退出 Kicooper</button>}
        </>}
        {data&&(view==="responses"||view==="messages")&&<Connection data={data} messages={view==="messages"} model={model} onModel={setModel}
          checking={disabled} onCheck={()=>void execute("check")}/>}
        {data&&view==="activity"&&<Events data={data}/>}
        {data&&service&&view==="test"&&<Chat key={data.revision} data={data} model={model} onModel={setModel}/>}
      </div>
      {view==="home"&&<footer>
        <button onClick={()=>nav("activity")}>{last?.outcome==="failed"?<CircleAlert size={15}/>:connected?<Activity size={15}/>:<History size={15}/>}
          <span>{recent}</span><ChevronRight size={14}/></button>
        {canStart&&rescan}
      </footer>}
    </main>
  </div>;
}
