import { useState, type FormEvent } from "react";
import { ArrowLeft } from "lucide-react";
import { ImageAccordion, sources, type Source } from "./ImageAccordion";

export type Account = {
  email: string;
  name: string;
  provider?: Source;
  mode?: "browser" | "device";
  organization?: { startUrl: string; region: string };
};

export function accountKey(account: Account) {
  return JSON.stringify([account.email, account.provider, account.organization?.startUrl]);
}

function organizationUrl(raw: string) {
  try {
    const url = new URL(raw);
    if (url.protocol === "https:" && !url.username && !url.password && !/[?#]/.test(url.href)) return url.href;
  } catch { /* Report invalid input on the field. */ }
  return null;
}

export function AccountForm({ pending, onSave, onCancel, clearError }: {
  pending: boolean;
  onSave: (account: Account) => void;
  onCancel: () => void;
  clearError: () => void;
}) {
  const [provider, setProvider] = useState<Source | null>(null);
  const social = provider === "github" || provider === "google";

  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!provider) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    const email = String(data.get("email")).trim().toLowerCase();
    const account: Account = {
      email, name: String(data.get("name")).trim() || email.split("@")[0],
      provider, mode: social && data.get("mode") === "browser" ? "browser" : "device",
    };
    if (provider === "idc") {
      const startUrl = organizationUrl(String(data.get("startUrl")).trim());
      if (!startUrl) {
        const input = form.elements.namedItem("startUrl") as HTMLInputElement;
        input.setCustomValidity("请输入组织的 HTTPS 起始地址，不含账号、查询参数或片段。");
        input.reportValidity();
        return;
      }
      account.organization = { startUrl, region: String(data.get("region")).trim() };
    }
    onSave(account);
  }

  if (!provider) return <>
    <ImageAccordion onChoose={setProvider} open={18} />
    <div className="hdl-keys"><button className="action" onClick={onCancel}>取消</button></div>
  </>;

  return <form key={provider} className="hdl-form form-grid" aria-label={sources[provider].label} onSubmit={save}>
    <button type="button" className="text-action" aria-label="重新选择账户类型" disabled={pending} onClick={() => {
      clearError(); setProvider(null);
    }}><ArrowLeft size={14} />{sources[provider].label}</button>
    <label>账户邮箱<input autoFocus required type="email" name="email" autoComplete="off" maxLength={254} /></label>
    <label>昵称<input name="name" autoComplete="off" maxLength={40} placeholder="可选" /></label>
    {social && <fieldset>
      <legend>授权方式</legend>
      <label><input type="radio" name="mode" value="browser" defaultChecked />浏览器授权</label>
      <label><input type="radio" name="mode" value="device" />设备码</label>
    </fieldset>}
    {provider === "idc" && <>
      <label>组织起始地址<input type="url" name="startUrl" required maxLength={2048} autoComplete="off"
        onInput={event => event.currentTarget.setCustomValidity("")} spellCheck={false} placeholder="https://…" /></label>
      <label>SSO 区域<input name="region" required maxLength={63} autoComplete="off"
        pattern="[a-z]{2,}(-[a-z0-9]+)+-[1-9][0-9]*" spellCheck={false} placeholder="us-east-1" /></label>
    </>}
    <div className="hdl-keys">
      <p>资料仅保存在本机。</p>
      <button type="button" className="action" disabled={pending} onClick={onCancel}>取消</button>
      <button type="submit" className="action primary" disabled={pending}>保存资料</button>
    </div>
  </form>;
}
