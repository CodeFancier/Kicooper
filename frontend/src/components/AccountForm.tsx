import { useState, type FormEvent } from "react";
import { Button, FieldError, Form, Input, Label, Radio, RadioGroup, TextField } from "@heroui/react";
import { ArrowLeft } from "@phosphor-icons/react";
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
      if (!startUrl) return;
      account.organization = { startUrl, region: String(data.get("region")).trim() };
    }
    onSave(account);
  }

  if (!provider) return <>
    <ImageAccordion onChoose={setProvider} />
    <div className="hdl-keys"><Button variant="secondary" onPress={onCancel}>取消</Button></div>
  </>;

  return <Form key={provider} className="hdl-form" aria-label={sources[provider].label} onSubmit={save}>
    <Button size="sm" variant="tertiary" className="justify-self-start" aria-label="重新选择账户类型" onPress={() => {
      clearError(); setProvider(null);
    }}><ArrowLeft size={14} />{sources[provider].label}</Button>
    <TextField autoFocus isRequired type="email" name="email" autoComplete="off" maxLength={254}>
      <Label>账户邮箱</Label><Input /><FieldError />
    </TextField>
    <TextField name="name" autoComplete="off" maxLength={40}>
      <Label>昵称</Label><Input />
    </TextField>
    {social && <RadioGroup name="mode" defaultValue="browser" orientation="horizontal">
      <Label>授权方式</Label>
      <div className="flex flex-wrap gap-4">
        <Radio value="browser"><Radio.Content><Radio.Control><Radio.Indicator /></Radio.Control>浏览器授权</Radio.Content></Radio>
        <Radio value="device"><Radio.Content><Radio.Control><Radio.Indicator /></Radio.Control>设备码</Radio.Content></Radio>
      </div>
    </RadioGroup>}
    {provider === "idc" && <>
      <TextField type="url" name="startUrl" isRequired maxLength={2048} autoComplete="off"
        validate={value => organizationUrl(value.trim()) ? null : "请输入组织的 HTTPS 起始地址，不含账号、查询参数或片段。"}>
        <Label>组织起始地址</Label><Input spellCheck={false} placeholder="https://…" /><FieldError />
      </TextField>
      <TextField name="region" isRequired maxLength={63} autoComplete="off" pattern="[a-z]{2,}(-[a-z0-9]+)+-[1-9][0-9]*">
        <Label>SSO 区域</Label><Input spellCheck={false} placeholder="us-east-1" /><FieldError />
      </TextField>
    </>}
    <div className="hdl-keys">
      <Button type="button" variant="secondary" isDisabled={pending} onPress={onCancel}>取消</Button>
      <Button type="submit" isDisabled={pending}>保存资料</Button>
    </div>
  </Form>;
}
