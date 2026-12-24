import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import LoaderCircle from "lucide-react/icons/loader-circle";
import Power from "lucide-react/icons/power";
import { demo } from "./runtime";

const startErrors = new Set([
  "无法确认 Kiro APP 账户，请先在 IDE 中同步用量",
  "无法连接 Kiro 扩展，请在 IDE 中重新配对",
  "本机代理端口不可用，请在设置中改用其他端口",
]);

// IPC errors can include the rejected arguments. Never echo an arbitrary error.
export function appStartError(cause: unknown) {
  return typeof cause === "string" && startErrors.has(cause)
    ? cause : "APP 代理未能启动，请检查账户、端口并重新配对。";
}

function validPairing(value: string) {
  const port = /^KCP1:([1-9][0-9]{3,4}):[0-9a-f]{32}:[0-9a-f]{32}$/.exec(value)?.[1];
  return !!port && Number(port) >= 1024 && Number(port) <= 65535;
}

export function AppPairing({ account, auto, portValid, disabled, starting, start }: {
  account: string | null; auto: boolean; portValid: boolean; disabled: boolean;
  starting: boolean; start: (pairing: string) => void;
}) {
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState("");
  const [failed, setFailed] = useState(false);
  // Keep the short-lived code out of React state and the rendered HTML.
  const input = useRef<HTMLInputElement>(null);
  const [valid, setValid] = useState<boolean>();
  const blocked = !account || disabled || !portValid || saving;
  function clear() {
    if (input.current) input.current.value = "";
    setValid(undefined);
  }
  useEffect(() => {
    window.addEventListener("blur", clear);
    document.addEventListener("visibilitychange", clear);
    return () => {
      window.removeEventListener("blur", clear);
      document.removeEventListener("visibilitychange", clear);
    };
  }, []);
  useEffect(clear, [account]);

  async function save() {
    setFailed(false);
    setSaving(true);
    setSaved("");
    try {
      const name = await invoke<string>("save_kiro_extension");
      if (/^[\w.-]+\.vsix$/i.test(name)) setSaved(name);
      else setFailed(true);
    } catch { setFailed(true); }
    finally { setSaving(false); }
  }

  return <form className="kp-pairing" autoComplete="off" onSubmit={event => {
    event.preventDefault();
    const code = input.current?.value.trim() ?? "";
    if (blocked || !validPairing(code)) return;
    clear();
    start(code);
  }}>
    <p className="kp-experimental"><strong>实验功能</strong> 每次请求都需在 Kiro 中确认。IDE 使用当前模型，可能按自身设置执行工具并保留会话。扩展不提供沙盒隔离。</p>
    <ol>
      <li>首次使用请保存扩展，再在 Kiro 扩展菜单中选择「从 VSIX 安装」。
        <button className="kp-link" type="button" onClick={save} disabled={demo || saving || starting}>
          {saving ? "正在保存…" : "保存 Kiro 扩展"}
        </button>
        {saved && <small role="status">已保存到下载文件夹 · {saved}</small>}
        {failed && <small className="kp-failed" role="alert">保存失败，请检查下载文件夹的写入权限。</small>}
      </li>
      <li>在 Kiro 中新建一个专用的本地空窗口，从命令面板运行 <strong>Kicooper: 连接本机代理</strong>。</li>
      <li>核对 Kiro 登录账户，在两分钟内粘贴一次性配对码。请保持 Kiro 窗口打开。</li>
    </ol>
    {demo && <small>仅供演示，请勿输入真实配对码。</small>}
    {auto && <small>已开启 CLI 自动启动。重启 Kicooper 时将尝试启动 CLI 代理。</small>}
    {!account && <small role="status">请先登录 Kiro APP，等待检测到账户。</small>}
    {!portValid && <small role="alert">请先在偏好设置中填写有效端口。</small>}
    <input ref={input} type="password" aria-label="APP 配对码" aria-invalid={valid === false} disabled={blocked}
      autoComplete="off" spellCheck={false} autoCapitalize="none" placeholder="粘贴 APP 配对码"
      onChange={event => {
        const code = event.target.value.trim();
        setValid(code ? validPairing(code) : undefined);
      }}/>
    {valid === false && <small role="alert">配对码格式不正确，请复制完整配对码。</small>}
    <button className="kp-button primary wide" type="submit" disabled={blocked || !valid}>
      {starting ? <LoaderCircle size={16} className="spin"/> : <Power size={16}/>}
      {starting ? "正在配对…" : "配对并启动"}
    </button>
    <small>每次处理一条纯文本请求（最多 64 KiB），完成后一次返回。停止后需重新配对。</small>
  </form>;
}
