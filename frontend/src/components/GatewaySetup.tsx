import { useRef, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ChevronDown, LoaderCircle, Power, RefreshCw } from "lucide-react";
import { preview, previewModels } from "./gatewayPreview";
import { CopyButton } from "./GatewayControls";
import type { ModelDetail, Setup } from "./useGateway";
import "./GatewaySetup.css";

const demo = preview && new URLSearchParams(location.search).get("demo") === "setup";

function LocalKey({ pending }: { pending: boolean }) {
  const [key, setKey] = useState(demo ? "preview-local" : "");
  return <div className="setup-model">
    <div>
      <label htmlFor="setup-api-key">本地 API 密钥</label>
      {!key && <button type="button" disabled={pending} onClick={() =>
        setKey((preview ? "demo-" : "kc_") + crypto.randomUUID().replaceAll("-", ""))}>生成密钥</button>}
    </div>
    <div className="setup-secret">
      <input required type="password" id="setup-api-key" value={key} name="apiKey"
        placeholder="为本机客户端设置密钥" disabled={pending} onChange={event => setKey(event.target.value)}/>
      {key && <CopyButton key={key} text={key} label="复制本地密钥" compact/>}
    </div>
  </div>;
}

export function SetupFields({ needs, pending, start, model }: {
  needs: Setup; pending: boolean; start: (event: FormEvent<HTMLFormElement>) => void; model?: string;
}) {
  const endpoint = useRef<HTMLInputElement>(null);
  const token = useRef<HTMLInputElement>(null);
  const revision = useRef(0);
  const [ids, setIds] = useState<string[]>([]);
  const [selected, setSelected] = useState("");
  const [manual, setManual] = useState("");
  const [loading, setLoading] = useState(false);
  const [failure, setFailure] = useState("");

  function resetModels() {
    // A changed destination or token invalidates both the list and any in-flight response.
    revision.current++;
    setIds([]);
    setSelected("");
    setLoading(false);
    setFailure("");
  }

  async function discover() {
    if (loading || pending) return;
    for (const field of [endpoint.current, token.current]) {
      if (field && !field.reportValidity()) return;
    }
    const upstreamUrl = endpoint.current?.value.trim() ?? "";
    const upstreamToken = token.current?.value.trim() ?? "";
    if (needs.upstreamToken && !upstreamToken) {
      token.current?.focus();
      setFailure("请填写上游访问令牌");
      return;
    }
    const request = ++revision.current;
    setFailure("");
    setLoading(true);
    try {
      const models = preview
        ? await new Promise<ModelDetail[]>(resolve => window.setTimeout(() => resolve(previewModels), 250))
        : await invoke<ModelDetail[]>("discover_models", { upstreamUrl, upstreamToken });
      if (request !== revision.current) return;
      const choices = models.map(item => item.modelId);
      if (!choices.length) throw "上游未返回可用模型";
      setIds(choices);
      const previous = selected || manual.trim();
      setSelected(choices.includes(previous) ? previous : choices[0]);
    } catch (error) {
      if (request === revision.current) setFailure(String(error));
    } finally {
      if (request === revision.current) setLoading(false);
    }
  }

  return <form className="setup form-grid" onSubmit={start} autoComplete="off">
    {Object.values(needs).some(Boolean) && <div className="setup-heading">
      <h2>网关配置</h2>
      {needs.model && <button type="button" className="setup-discover" onClick={discover}
        aria-live="polite" disabled={pending || loading}>
        {loading ? <LoaderCircle size={14} className="spin"/> : <RefreshCw size={14}/>}
        {loading ? "获取中…" : ids.length ? `刷新模型（${ids.length}）` : "获取模型"}
      </button>}
    </div>}
    {needs.upstreamUrl && <label>Kiro 生成端点
      <input ref={endpoint} name="upstreamUrl" type="url" placeholder="https://…" required
        defaultValue={demo ? "https://kiro.example.invalid/generate" : ""} spellCheck={false}
        onChange={resetModels} disabled={pending}/>
    </label>}
    {needs.upstreamToken && <label>上游访问令牌
      <input ref={token} name="upstreamToken" type="password" placeholder="Kiro 访问令牌" required
        defaultValue={demo ? "preview-token" : ""} onChange={resetModels} disabled={pending}/>
    </label>}
    {needs.model && <div className="setup-model">
      <div>
        <label htmlFor="setup-model-id">模型 ID</label>
        {!!ids.length && <button type="button" disabled={pending || loading}
          onClick={() => setSelected(selected ? "" : ids[0])}>
          {selected ? "手动输入" : "从列表选择"}
        </button>}
      </div>
      {selected ? <div className="setup-select">
        <select id="setup-model-id" name="model" value={selected} disabled={pending || loading}
          onChange={event => setSelected(event.target.value)}>
          {ids.map(id => <option key={id} value={id}>{id}</option>)}
        </select>
        <ChevronDown size={15}/>
      </div> : <input id="setup-model-id" name="model" required placeholder="输入模型 ID"
        spellCheck={false} disabled={pending || loading} value={manual}
        onChange={event => setManual(event.target.value)}/>}
    </div>}
    {needs.apiKey && <LocalKey pending={pending}/>}
    {failure && <p className="failure" role="alert">{failure}。也可手动输入模型 ID。</p>}
    <div className="setup-actions">
      {needs.apiKey ? <span className="note">请在启动前保存本地密钥，仅本次运行有效</span> :
        <span className="default-model">默认模型 <code>{model || selected || manual || "待设置"}</code></span>}
      <button className="action primary" type="submit" disabled={pending || loading}>
        <Power size={16}/>{pending ? "启动中…" : "启动网关"}
      </button>
    </div>
  </form>;
}
