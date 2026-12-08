import { useState, type FormEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Button, Form, Input, Label, TextField } from "@heroui/react";
import { preview, savePreviewModel } from "./gatewayPreview";

type Props = {
  client: "codex" | "claude";
  model: string;
  mappings: Record<string, string>;
  ready: boolean;
  select: (id: string) => void;
  refresh: () => void;
};

export function ProviderSettings({ client, model, mappings, ready, select, refresh }: Props) {
  const [saving, setSaving] = useState(false);
  const [opening, setOpening] = useState(false);
  const [message, setMessage] = useState("");
  const [saved, setSaved] = useState("");

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const fields = new FormData(form);
    const target = String(fields.get("target") ?? "").trim();
    const alias = String(fields.get("alias") ?? "").trim() || target;
    if (![alias, target].every(id => /^[A-Za-z0-9._:@/-]{1,256}$/.test(id))) {
      setSaved("请输入有效的模型 ID，可包含字母、数字和 . - _ : / @");
      return;
    }
    setSaving(true);
    try {
      if (preview) savePreviewModel(alias, target);
      else await invoke("save_model_mapping", { alias, target });
      select(alias);
      refresh();
      form.reset();
      setMessage("");
      setSaved(`已保存 ${alias}`);
    } catch (err) { setSaved(String(err)); }
    finally { setSaving(false); }
  }

  async function open() {
    setMessage("");
    setOpening(true);
    try {
      await invoke("import_cc_switch", { client, model });
      setMessage("请在 CC Switch 中确认添加供应商。");
    } catch (err) { setMessage(String(err)); }
    finally { setOpening(false); }
  }

  return <>
    <label className="gateway-model">客户端模型
      <select value={model} onChange={e => { select(e.target.value); setMessage(""); }}>
        {Object.keys(mappings).map(id => <option key={id}>{id}</option>)}
      </select>
    </label>
    {mappings[model] !== model && <p className="gateway-note">上游模型 · {mappings[model]}</p>}
    <Button className="primary-action" isDisabled={preview || opening || !ready}
      onPress={open}>{opening ? "正在打开…" : "添加到 CC Switch"}</Button>
    {message && <p className="gateway-note" role="status">{message}</p>}
    <details className="connection-detail">
      <summary>添加模型或映射</summary>
      <Form onSubmit={save} className="gateway-setup model-editor">
        <TextField name="target" isRequired><Label>上游模型 ID</Label><Input list="known-targets" /></TextField>
        <datalist id="known-targets">{[...new Set(Object.values(mappings))].map(id => <option key={id} value={id} />)}</datalist>
        <TextField name="alias"><Label>客户端别名（可选）</Label><Input placeholder="留空则使用上游模型 ID" /></TextField>
        <Button className="copy-action" type="submit" isDisabled={saving || !ready}>{saving ? "保存中…" : "保存模型"}</Button>
      </Form>
      {saved && <p className="gateway-note" role="status">{saved}</p>}
    </details>
  </>;
}
