import { useEffect, useState } from "react";
import { command, type Snapshot } from "../proxy/runtime";
import { RefreshCw, SquareTerminal } from "lucide-react";

const preference = "kicooper.link-local-cli";

export function CliAccount() {
  const [linked, setLinked] = useState(() => {
    try { return localStorage.getItem(preference) !== "off"; }
    catch { return false; }
  });
  const [revision, setRevision] = useState(0);
  const [identity, setIdentity] = useState<Snapshot["identity"]>();
  const [error, setError] = useState("");
  const [checking, setChecking] = useState(false);

  useEffect(() => {
    if (!linked) return;
    let current = true;
    setChecking(true);
    setError("");
    setIdentity(undefined);
    command("scan").then(
      ({identity, notice}) => {
        if (!current) return;
        setIdentity(identity);
        if (!identity) setError(notice || "请先运行 kiro-cli login");
      },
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
      <SquareTerminal size={18}/><strong>本机 Kiro CLI</strong>
      {linked && <button className="icon" disabled={checking}
        aria-label="刷新 CLI 账户" onClick={() => setRevision(value => value + 1)}><RefreshCw size={14} className={checking ? "spin" : ""} /></button>}
    </div>
    <div role="status" className="hdl-cli-status">
      {error || (identity ? <><b>{identity.email ?? identity.provider}</b>
        <span>{identity.email ? identity.provider + " · " : ""}已关联</span></>
        : checking ? "正在读取当前登录…" : linked ? "正在检测…" : "已取消关联")}
    </div>
    <button className="action" onClick={toggle}>
      {linked ? "取消关联" : "关联当前 CLI 账户"}
    </button>
  </section>;
}
