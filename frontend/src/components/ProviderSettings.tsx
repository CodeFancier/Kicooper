import { useRef, useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ArrowUpRight, ChevronDown, Plus, X } from "lucide-react";
import { preview, savePreviewModel } from "./gatewayPreview";

type Props = {
  client: "codex" | "claude";
  instanceId: string;
  model: string;
  mappings: Record<string, string>;
  ready: boolean;
  select: (id: string) => void;
  refresh: () => void;
};

export function ModelSettings({ model, mappings, ready, select, refresh, instanceId }: Omit<Props, "client">) {
  const [editing, setEditing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef(false);
  const toggle = useRef<HTMLButtonElement>(null);

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending.current || !ready) return;
    const fields = new FormData(event.currentTarget);
    const target = String(fields.get("target") ?? "").trim();
    const alias = String(fields.get("alias") ?? "").trim() || target;
    if (![alias, target].every(id => /^[A-Za-z0-9._:@/-]{1,256}$/.test(id))) {
      setError("请输入有效的模型 ID，可包含字母、数字和 . - _ : / @");
      return;
    }
    pending.current = true;
    setSaving(true);
    setError("");
    try {
      if (preview) savePreviewModel(alias, target);
      else await invoke("save_model_mapping", { alias, target, instanceId });
      select(alias);
      refresh();
      setEditing(false);
      toggle.current?.focus();
    } catch (err) {
      setError(String(err));
    } finally {
      pending.current = false;
      setSaving(false);
    }
  }

  return <>
    <div className="model-row">
      <label className="model-field">
        <span>客户端模型</span>
        <select aria-label="客户端模型" value={model} disabled={saving}
          onChange={event => select(event.target.value)}>
          {Object.keys(mappings).map(id => <option key={id}>{id}</option>)}
        </select>
        <ChevronDown size={15} />
      </label>
      <button ref={toggle} className="action add-model" disabled={!ready || saving}
        aria-label={editing ? "取消添加" : "添加模型或映射"} aria-expanded={editing}
        title={editing ? "取消添加" : "添加模型或映射"}
        onClick={() => { setEditing(!editing); setError(""); }}>
        {editing ? <X size={18}/> : <Plus size={18}/>}
      </button>
    </div>
    {mappings[model] !== model && <p className="note">上游模型 · {mappings[model]}</p>}
    {editing && <form onSubmit={save} className="model-editor form-grid">
      <label>上游模型 ID<input name="target" autoFocus required list="known-targets" maxLength={256}/></label>
      <datalist id="known-targets">{[...new Set(Object.values(mappings))].map(id => <option key={id} value={id} />)}</datalist>
      <label>客户端别名<input name="alias" placeholder="默认使用上游模型 ID" maxLength={256}/></label>
      <button className="action primary" type="submit" disabled={saving || !ready}>{saving ? "保存中…" : "保存模型"}</button>
      {error && <p role="alert">{error}</p>}
    </form>}
  </>;
}

export function ImportProvider({ client, model, ready, instanceId }: Pick<Props, "client" | "model" | "ready" | "instanceId">) {
  const [opening, setOpening] = useState(false);
  const [message, setMessage] = useState("");
  const pending = useRef(false);

  async function open() {
    if (pending.current || !ready) return;
    if (preview) {
      setMessage("请在桌面端打开 CC Switch 完成导入。");
      return;
    }
    pending.current = true;
    setMessage("");
    setOpening(true);
    try {
      await invoke("import_cc_switch", { client, model, instanceId });
      setMessage("请在 CC Switch 中确认添加供应商。");
    } catch (err) {
      setMessage(String(err));
    } finally {
      pending.current = false;
      setOpening(false);
    }
  }

  return <>
    <button className="action" disabled={opening || !ready} onClick={open}>
      {opening ? "正在打开…" : "添加到 CC Switch"}<ArrowUpRight size={15} />
    </button>
    {message && <p className="note" role="status">{message}</p>}
  </>;
}
