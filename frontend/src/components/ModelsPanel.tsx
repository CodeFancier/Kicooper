import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Layers3, Plus, Search, X } from "lucide-react";
import { CopyButton, Feedback, Heading, ViewSwitch, type PanelProps } from "./GatewayControls";
import { preview, previewResource, savePreviewModel } from "./gatewayPreview";
import { useGateway } from "./useGateway";

export function ModelsPanel({ navigate }: PanelProps) {
  const { data, error, refresh, refreshing, accept } = useGateway("models");
  const [query, setQuery] = useState("");
  const [catalog, setCatalog] = useState(false);
  const [removing, setRemoving] = useState<string>();
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState("");
  const details = new Map(data?.details?.map(model => [model.modelId, model]));
  const mappings = data?.mappings ?? {};
  const enabled = Object.entries(mappings);
  const upstream = Array.from(details.keys(), id => [id, id] as const);
  const entries = (catalog ? upstream : enabled).filter(([alias, target]) =>
    [alias, target, details.get(target)?.modelName].join(" ").toLowerCase().includes(query.trim().toLowerCase()));
  const busy = pending || refreshing;
  const editable = data?.model_actions && data.instance_id;

  async function change(alias: string, target: string, remove: boolean) {
    if (!data || !editable || busy) return;
    setPending(true);
    setFailure("");
    try {
      if (preview) savePreviewModel(alias, target, remove ? "disable" : "enable");
      const response = preview ? previewResource("models") : await invoke<{mappings?: Record<string, string>}>("save_model_mapping", {
        alias, target, remove, createOnly: !remove, instanceId: data.instance_id,
      });
      setRemoving(undefined);
      if ("mappings" in response && response.mappings) accept({ ...data, mappings: response.mappings });
      else refresh();
    } catch (cause) {
      setFailure(String(cause));
    } finally { setPending(false); }
  }

  return <>
    <Heading title="模型" refresh={() => {
      setFailure(""); setRemoving(undefined); refresh();
    }} refreshing={busy}>
      <label className="search"><Search size={15} />
        <input aria-label="搜索模型" placeholder="搜索模型或别名" value={query}
          onChange={event => { setQuery(event.target.value); setRemoving(undefined); }}/>
        {query && <button aria-label="清空搜索" onClick={() => setQuery("")}><X size={15}/></button>}
      </label>
    </Heading>
    {!data ? <Feedback error={error} navigate={navigate}/> : <>
      <ViewSwitch label="模型范围" views={["已启用 " + enabled.length, "上游目录 " + (data.details ? details.size : "—")]}
        second={catalog} change={value => { setCatalog(value); setRemoving(undefined); }}/>
      {!editable && <p className="note">更新网关后可在此启用或停用模型。</p>}
      {data.details === null && <p className="note" role="status">{data.catalog_error || "上游目录暂不可用，请检查账户或稍后刷新"}。
        <button className="link-button" onClick={() => navigate("you")}>查看账户</button></p>}
      {failure && <p className="failure" role="alert">{failure}</p>}
      {!entries.length && data.details !== null && <p className="feedback">未找到匹配的模型</p>}
      <ul className="models" key={String(catalog)}>{entries.map(([alias, target]) => {
        const model = details.get(target);
        const limit = model?.tokenLimits?.maxInputTokens;
        const exists = Object.hasOwn(mappings, alias);
        const active = exists && mappings[alias] === target;
        const primary = data.default_model === alias;
        return <li key={alias}>
          <div className="model-icon" data-enabled={active}><Layers3 size={19}/></div>
          <div className="model-description">
            <h3>{model?.modelName || target}{primary && <small>默认</small>}</h3>
            <div className="model-id"><code>{alias}{alias !== target && <> → {target}</>}</code>
              <CopyButton text={alias} label="复制模型 ID" compact/></div>
            {model?.description && <p>{model.description}</p>}
          </div>
          <dl>
            <div><dt>最大输入</dt><dd>{limit != null ? limit.toLocaleString("zh-CN") + " tokens" : "—"}</dd></div>
            <div><dt>额度倍率</dt><dd>{model?.rateMultiplier != null ? model.rateMultiplier + "×" : "—"} {model?.rateUnit}</dd></div>
          </dl>
          <div className="model-actions">
            {active ? removing === alias ? <>
              <button className="action danger" disabled={busy} onClick={() => void change(alias, target, true)}>确认停用</button>
              <button className="text-action" disabled={busy} onClick={() => setRemoving(undefined)}>取消</button>
            </> : <>
              <button className="action" disabled={busy} onClick={() => navigate("start", { clientModel: alias })}>接入</button>
              {!primary && editable && !catalog && <button className="text-action" disabled={busy}
                onClick={() => setRemoving(alias)}>停用</button>}
            </> : exists ? <small>别名已占用</small> :
              <button className="action primary" disabled={busy || !editable} onClick={() => void change(alias, target, false)}>
                <Plus size={14}/>启用
              </button>}
          </div>
        </li>;
      })}</ul>
    </>}
  </>;
}
