import { useRef, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Check, ChevronDown, KeyRound, Plus, Route, Trash2, UserRound } from "lucide-react";
import { Huddle } from "./Huddle";
import { CopyButton, Feedback, Heading, ViewSwitch, type PanelProps } from "./GatewayControls";
import { managePreview, preview, previewResource } from "./gatewayPreview";
import { useGateway, type PoolAccount, type Resources } from "./useGateway";
import "./AccessPanels.css";

type Resource = "accounts" | "keys";
type AccessProps<R extends Resource> = {
  data: Resources[R]; refresh: () => void; refreshing: boolean;
  accept: (snapshot: Resources[R]) => void;
};

function useOperation<R extends Resource>(resource: R, instance_id: string, accept: AccessProps<R>["accept"]) {
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const lock = useRef(false);

  async function run(fields: Record<string, string>, done?: (token?: string) => void) {
    if (lock.current) return;
    lock.current = true;
    setPending(true);
    setError("");
    try {
      const operation = { instance_id, ...fields };
      if (preview) {
        const result = managePreview(resource, operation);
        accept(previewResource(resource) as Resources[R]);
        done?.(result.token);
      } else {
        const result = await invoke<Resources[R] & { token?: string; id?: string }>(
          "manage_gateway", { resource, operation });
        // Never put a one-time credential in the polled key list.
        const token = result.token;
        delete result.token;
        delete result.id;
        accept(result);
        done?.(token);
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      lock.current = false;
      setPending(false);
    }
  }
  return { run, error, pending, clearError: () => setError("") };
}

function Remove({ label, name, pending, onRemove }: {
  label: string; name: string; pending: boolean; onRemove: (done: () => void) => void;
}) {
  const [confirm, setConfirm] = useState(false);
  if (confirm) return <div className="access-confirm" role="group" aria-label={label + name}>
    <button className="action" autoFocus disabled={pending} onClick={() => setConfirm(false)}>取消</button>
    <button className="action danger" disabled={pending}
      onClick={() => onRemove(() => setConfirm(false))}>确认{label}</button>
  </div>;
  return <button className="icon" aria-label={label + name} title={label} disabled={pending}
    onClick={() => setConfirm(true)}><Trash2 size={16}/></button>;
}

function stateOf(account: PoolAccount) {
  switch (account.state) {
    case "needs_token": return "需更新令牌";
    case "cooldown": return "冷却 " + account.cooldown_seconds + " 秒";
    case "paused": return "已暂停";
    case "ready": return "可用";
  }
}

function AccountPool({ data, refresh, refreshing, accept }: AccessProps<"accounts">) {
  const { run, pending, error, clearError } = useOperation("accounts", data.instance_id, accept);
  const [editor, setEditor] = useState<string>();
  const target = data.accounts.find(item => item.id === editor);
  const pinned = data.accounts.find(item => item.id === data.pinned_id);
  const available = data.accounts.filter(item => item.state === "ready").length;
  const busy = pending || refreshing;

  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const token = String(fields.get("token")).trim();
    if (target) {
      void run({ action: "update", id: target.id, token }, () => setEditor(undefined));
    } else {
      void run({ action: "add", token, name: String(fields.get("name")).trim(),
        profile_arn: String(fields.get("profile")).trim() }, () => setEditor(undefined));
    }
  }
  if (editor === "new" || target) return <form className="form-grid access-editor"
    autoComplete="off" onSubmit={save}>
    <h2>{target ? "更新令牌 · " + target.name : "添加调度账户"}</h2>
    {!target && <label>账户名称<input name="name" autoFocus placeholder="例如，工作账户" maxLength={64} required/></label>}
    <label>上游访问令牌<input name="token" type="password" autoFocus={!!target} maxLength={16384}
      placeholder={preview ? "输入任意模拟令牌" : "粘贴 Kiro 访问令牌"} required/></label>
    {!target && <label className="full-field">Profile ARN（可选）<input name="profile" maxLength={2048} placeholder="使用此账户对应的 ARN"/></label>}
    <p className="note">所有账户共用当前上游端点。令牌仅用于本次运行。</p>
    {error && <p className="failure" role="alert">{error}</p>}
    <div className="setup-actions">
      <button className="action" type="button" disabled={pending} onClick={() => {
        clearError(); setEditor(undefined);
      }}>取消</button>
      <button className="action primary" disabled={busy}>{target ? "更新令牌" : "加入调度"}</button>
    </div>
  </form>;

  return <>
    <Heading title="账户池" refreshing={refreshing} refresh={refresh}>
      <button className="action primary" disabled={busy} onClick={() => {
        clearError(); setEditor("new");
      }}><Plus size={16}/>添加账户</button>
    </Heading>
    <div className="routing-box">
      <div className="section-heading">
        <h3><Route size={17}/>{available} / {data.accounts.length} 可用</h3>
        <label className="route-picker">
          <select aria-label="调度策略" value={data.pinned_id ?? ""} disabled={busy} onChange={event => {
            const id = event.target.value;
            void run(id ? { action: "pin", id } : { action: "auto" });
          }}>
            <option value="">自动负载均衡</option>
            {data.accounts.map(a => <option key={a.id} value={a.id} disabled={a.state !== "ready"}>固定 · {a.name}</option>)}
          </select>
          <ChevronDown size={15}/>
        </label>
      </div>
      <p className="note">{pinned ? "只用固定账户。暂停或移除该账户会恢复自动调度。" :
        "优先使用活跃请求最少的账户，负载相同时轮流分配。"}</p>
      {(!available || pinned && pinned.state !== "ready") &&
        <p className="failure" role="alert">当前无法接单。请检查账户状态或切换调度策略。</p>}
    </div>
    {error && <p className="failure" role="alert">{error}</p>}
    <ul className="access-list">
      {data.accounts.map(a => <li key={a.id}>
        <span className="access-icon" data-state={a.state}><UserRound size={17}/></span>
        <div className="access-detail">
          <h3>{a.name} <small data-state={a.state}>{stateOf(a)}</small>{a.has_profile && <small>Profile</small>}</h3>
          <p>活跃 {a.active_requests} · 完成 {a.completed} · 失败 {a.failed} · 取消 {a.cancelled}</p>
        </div>
        <div className="access-buttons">
          <button className="action" disabled={busy} onClick={() => {
            clearError(); setEditor(a.id);
          }}>更新令牌</button>
          <button className="action" disabled={busy} onClick={() =>
            void run({ action: a.paused ? "resume" : "pause", id: a.id })}>{a.paused ? "恢复" : "暂停"}</button>
          {!a.initial && <Remove name={a.name} label="移除" pending={busy}
            onRemove={done => void run({ action: "remove", id: a.id }, done)}/>}
        </div>
      </li>)}
    </ul>
  </>;
}

function Routing({ navigate }: PanelProps) {
  const { data, error, ...props } = useGateway("accounts");
  return data ? <AccountPool key={data.instance_id} data={data} {...props}/> :
    <Feedback error={error} navigate={navigate}/>;
}

export function AccountsPanel(props: PanelProps) {
  const [local, setLocal] = useState(false);
  return <>
    <ViewSwitch label="账户类型" views={["调度账户", "本机资料"]} second={local} change={setLocal}/>
    {local ? <><p className="note">本机资料仅用于记录身份，不参与请求调度。</p><Huddle/></> : <Routing {...props}/>}
  </>;
}

function KeyList({ data, refresh, refreshing, accept }: AccessProps<"keys">) {
  const { run, error, pending, clearError } = useOperation("keys", data.instance_id, accept);
  const [creating, setCreating] = useState(false);
  const [secret, setSecret] = useState("");
  const busy = pending || refreshing;

  function create(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const name = String(new FormData(event.currentTarget).get("name")).trim();
    void run({ action: "create", name }, token => {
      setCreating(false);
      setSecret(token ?? "");
    });
  }

  return <>
    <Heading title="客户端密钥" refresh={refresh} refreshing={refreshing}>
      {!creating && !secret && <button className="action primary" disabled={busy} onClick={() => {
        clearError(); setCreating(true);
      }}><Plus size={16}/>新建密钥</button>}
    </Heading>
    {creating ? <form className="form-grid key-editor" onSubmit={create} autoComplete="off">
      <label>密钥名称<input required name="name" maxLength={40} autoFocus placeholder="例如，Codex CLI"/></label>
      <button className="action" type="button" disabled={pending} onClick={() => {
        clearError(); setCreating(false);
      }}>取消</button>
      <button className="action primary" disabled={busy}>{pending ? "生成中…" : "生成密钥"}</button>
    </form> : secret ? <section className="secret-box" data-keep-open role="status">
      <h3>请保存密钥，离开后无法再次查看</h3>
      <code>{secret}</code>
      <div><CopyButton text={secret} label="复制密钥"/>
        <button className="action" onClick={() => setSecret("")}><Check size={16}/>已保存</button></div>
    </section> : <p className="note">可为每个客户端分配独立的 API 密钥。附加密钥只在本次运行中有效。</p>}
    {error && <p className="failure" role="alert">{error}</p>}
    {!secret && <ul className="access-list">
      {data.keys.map(key => <li key={key.id}>
        <span className="access-icon" data-state={key.enabled ? "ready" : "paused"}><KeyRound size={17}/></span>
        <div className="access-detail">
          <h3>{key.name} <small data-state={key.enabled ? "ready" : "paused"}>
            {key.primary ? "默认" : key.enabled ? "已启用" : "已停用"}</small></h3>
          <p>{key.requests} 次请求 · {key.last_used_at_ms ?
            "最近使用 " + new Date(key.last_used_at_ms).toLocaleString("zh-CN", { hour12: false }) : "尚未使用"}</p>
        </div>
        {!key.primary && <div className="access-buttons">
          <button className="action" disabled={busy} onClick={() => void run({
            action: key.enabled ? "disable" : "enable", id: key.id,
          })}>{key.enabled ? "停用" : "启用"}</button>
          <Remove name={key.name} label="吊销" pending={busy}
            onRemove={done => void run({ action: "revoke", id: key.id }, done)}/>
        </div>}
      </li>)}
    </ul>}
  </>;
}

export function KeysPanel({ navigate }: PanelProps) {
  const { data, error, ...props } = useGateway("keys");
  return data ? <KeyList key={data.instance_id} data={data} {...props}/> :
    <Feedback error={error} navigate={navigate}/>;
}
