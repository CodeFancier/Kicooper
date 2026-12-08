import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@heroui/react";
import { RefreshCw } from "lucide-react";

type Identity = { provider: string; email: string | null };
const preference = "kicooper.link-local-cli";

export function CliAccount() {
  const [linked, setLinked] = useState(() => {
    try { return localStorage.getItem(preference) !== "off"; }
    catch { return false; }
  });
  const [revision, setRevision] = useState(0);
  const [identity, setIdentity] = useState<Identity>();
  const [error, setError] = useState("");
  const [checking, setChecking] = useState(false);

  useEffect(() => {
    if (!linked) return;
    let current = true;
    setChecking(true);
    setError("");
    setIdentity(undefined);
    invoke<Identity>("current_cli_account").then(
      account => { if (current) setIdentity(account); },
      cause => { if (current) setError(String(cause)); },
    ).finally(() => { if (current) setChecking(false); });
    return () => { current = false; };
  }, [linked, revision]);

  function toggle() {
    try {
      localStorage.setItem(preference, linked ? "off" : "on");
      setError("");
      setIdentity(undefined);
      setChecking(false);
      setLinked(!linked);
    } catch {
      setError("无法保存关联设置，请检查本机存储。");
    }
  }

  return <section className="hdl-cli" aria-label="本机 Kiro CLI">
    <div className="hdl-cli-head">
      <strong>本机 Kiro CLI</strong>
      {linked && <Button type="button" variant="ghost" size="sm" isIconOnly isDisabled={checking}
        aria-label="刷新 CLI 账户" onPress={() => setRevision(value => value + 1)}><RefreshCw size={13} /></Button>}
    </div>
    <div role="status" className="hdl-cli-status">
      {error || (identity ? <><b>{identity.email ?? identity.provider}</b>
        <span>{identity.email ? identity.provider + " · " : ""}已关联</span></>
        : checking ? "正在读取当前登录…" : linked ? "正在检测…" : "已取消关联")}
    </div>
    <Button type="button" variant="secondary" size="sm" onPress={toggle}>
      {linked ? "取消关联" : "关联当前 CLI 账户"}
    </Button>
  </section>;
}
