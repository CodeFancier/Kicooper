import { useCallback, useEffect, useRef, useState } from "react";
import ExternalLink from "lucide-react/icons/external-link";
import Globe from "lucide-react/icons/globe";
import LoaderCircle from "lucide-react/icons/loader-circle";
import Power from "lucide-react/icons/power";
import X from "lucide-react/icons/x";
import { beginLogin, demo, loginAction, loginProgress, type LoginDevice, type LoginProfile, type Snapshot } from "./runtime";

export function BrowserAccount({ data, disabled, valid, login, start, forget }: {
  data?: Snapshot; disabled: boolean; valid: boolean; login: () => void; start: () => void; forget: () => void;
}) {
  const [confirm, setConfirm] = useState(false);
  const account = data?.browser;
  const problem = data?.browser_error;
  const installed = (data?.cli_state ?? data?.state) !== "missing";
  const active = data?.source === "browser" && !!data.service;
  return <section className="kp-identity kp-browser" aria-label="Kicooper 登录">
    <div className="kp-between">
      <strong><Globe size={16}/>Kicooper 登录</strong>
      {data && !account && !problem && !data.service ?
        <button className="kp-link" onClick={login} disabled={disabled}>在浏览器中登录<ExternalLink size={13}/></button> :
        <small>{active ? "代理使用中" : problem ? "需要处理" : account ? "已保存" : data ? "未登录" : "检测中…"}</small>}
    </div>
    {account && <p>{account.email || account.profile}
      <small>IAM Identity Center · {account.email && account.profile + " · "}{account.region}</small>
    </p>}
    {problem && <small role="alert">{problem} 请重新检测或移除本机记录。</small>}
    {!account && !problem && <small>使用 IAM Identity Center 登录，独立于 CLI 和 APP 账户。</small>}
    {data?.service ? !active && <small>请先在主页停止代理，再登录或切换账户。</small> :
      (account || problem) && <>
        {account && !problem && !installed && <small>启动需要安装 Kiro CLI 3.9 或更高版本，无需登录 CLI。</small>}
        {account && !problem && !valid && <small>请先在偏好设置中填写有效端口。</small>}
        {confirm ? <>
          <small>确认移除此设备上保存的登录信息？下次使用需重新授权。</small>
          <div className="kp-between">
            <button className="kp-link" disabled={disabled} onClick={()=>setConfirm(false)}>取消</button>
            <button className="kp-button" disabled={disabled} onClick={()=>{setConfirm(false);forget();}}>确认移除</button>
          </div>
        </> : <div className="kp-between">
          {account && !problem && <button className="kp-button primary" disabled={disabled || !installed || !valid} onClick={start}>
            <Power size={14}/>使用此账户启动代理
          </button>}
          <button className="kp-link" disabled={disabled} onClick={()=>setConfirm(true)}>移除账户</button>
        </div>}
      </>}
  </section>;
}

function cancelLogin(id: string) {
  void loginAction("cancel", id).catch(() => {});
}

export function BrowserLogin({ close }: { close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const request = useRef<string | null>(null);
  const [startUrl, setStartUrl] = useState(demo ? "https://example.awsapps.com/start" : "");
  const [region, setRegion] = useState(demo ? "us-east-1" : "");
  const [device, setDevice] = useState<LoginDevice>();
  const [profiles, setProfiles] = useState<LoginProfile[]>();
  const [index, setIndex] = useState<number>();
  const [busy, setBusy] = useState(false);
  const [polling, setPolling] = useState(false);
  const [error, setError] = useState("");
  const urlValid = /^https:\/\/[^/?#:@\\\s]+\.[^/?#:@\\\s]+(?:\/[^?#@\\\s]*)?(?:#\/?)?$/i.test(startUrl.trim());
  const regionValid = /^(us|ca|sa|af|eu|ap|me|il|mx)-[a-z]{2,12}-[1-9][0-9]?$/.test(region.trim());

  useEffect(() => {
    const modal = dialog.current!;
    modal.showModal();
    return () => {
      modal.close();
      if (request.current) cancelLogin(request.current);
      request.current = null;
    };
  }, []);

  const fail = useCallback((cause: unknown) => {
    const id = request.current;
    if (id) cancelLogin(id);
    request.current = null;
    setDevice(undefined);
    setProfiles(undefined);
    setIndex(undefined);
    setBusy(false);
    setPolling(false);
    setError(typeof cause === "string" && /[\u4e00-\u9fff]/.test(cause) && !cause.includes("://") &&
      !(id && cause.includes(id)) && !(device && cause.includes(device.code)) ? cause : "登录失败，请重新登录。");
  }, [device]);

  async function begin() {
    if (!urlValid || !regionValid || busy) return;
    // Closing the dialog must also cancel an in-flight request to begin authorization.
    const id = crypto.randomUUID();
    request.current = id;
    setBusy(true);
    setError("");
    try {
      const result = await beginLogin(id, startUrl.trim(), region.trim());
      if (request.current !== id) return;
      if (result.id !== id) return fail("登录请求不匹配，请重新登录。");
      setDevice(result);
      setStartUrl("");
      setBusy(false);
    } catch (cause) { if (request.current === id) fail(cause); }
  }

  const advance = useCallback(async (id: string, selection?: number) => {
    try {
      const result = await loginProgress(id, selection);
      if (request.current !== id) return;
      if (result.state === "pending") return "pending";
      if (result.state === "done") {
        request.current = null;
        close();
      } else {
        if (!result.profiles.length) return fail("此账户没有可用的 Kiro Profile。");
        setDevice(undefined);
        setError("");
        setProfiles(result.profiles);
        setBusy(false);
      }
    } catch (cause) { if (request.current === id) fail(cause); }
  }, [close, fail]);

  // One in-flight poll per challenge. The native client enforces the AWS interval.
  useEffect(() => {
    if (!device) return;
    let active = true;
    async function poll() {
      setPolling(true);
      if (await advance(device!.id) === "pending" && active) {
        setPolling(false);
        timer = window.setTimeout(poll, 2500);
      }
    }
    let timer = window.setTimeout(poll, 2500);
    const expiry = window.setTimeout(() => {
      if (request.current === device.id) fail("设备码已过期，请重新登录。");
    }, device.expires_in * 1000);
    return () => { active = false; clearTimeout(timer); clearTimeout(expiry); };
  }, [device, advance, fail]);

  async function reopen(id: string) {
    setError("");
    setBusy(true);
    try { await loginAction("open", id); }
    catch { if (request.current === id) setError("无法打开浏览器，请检查默认浏览器设置。"); }
    finally { if (request.current === id) setBusy(false); }
  }

  return <dialog ref={dialog} aria-labelledby="kp-login-title" className="kp-login"
    onCancel={event => {event.preventDefault();close();}}>
    <div className="kp-between">
      <h2 id="kp-login-title">Kicooper 登录</h2>
      <button className="kp-icon" aria-label="取消登录" onClick={close}><X size={17}/></button>
    </div>
    {demo && <small>这是登录演示，不会打开浏览器或保存账户。</small>}
    {error && <p role="alert" className="kp-warning">{error}</p>}
    {device ? <>
      <p>{device.opened ? "请在浏览器中完成授权。" : demo ? "示例设备码" : "浏览器未能自动打开，请点击下方按钮。"}</p>
      <code className="kp-device-code">{device.code}</code>
      <small>请核对浏览器中的设备码，完全一致后再批准。不要向他人提供此码。</small>
      <button className="kp-button wide" disabled={busy || polling || demo} onClick={()=>void reopen(device.id)}>
        <ExternalLink size={15}/>{device.opened ? "重新打开浏览器" : "打开浏览器"}
      </button>
      <p role="status" className="kp-wait"><LoaderCircle className="spin" size={15}/>等待授权，设备码有效期 {device.expires_in} 秒</p>
    </> : profiles ? <>
      <p>选择此账户使用的 Kiro Profile</p>
      <fieldset disabled={busy} aria-label="Kiro Profile">
        {profiles.map((profile, i) => <label key={i} className="kp-line">
          <input type="radio" name="profile" checked={index === i} onChange={()=>setIndex(i)}/>
          <span className="kp-info">{profile.name}<small>{profile.region}</small></span>
        </label>)}
      </fieldset>
      <button className="kp-button primary wide" disabled={busy || index == null} onClick={()=>{
        if (!request.current || index == null) return;
        setBusy(true);
        void advance(request.current, index);
      }}>使用此 Profile</button>
    </> : <form onSubmit={event=>{event.preventDefault();void begin();}} autoComplete="off">
      <p>使用组织提供的 AWS IAM Identity Center 信息登录。</p>
      <label>起始网址<input type="url" autoComplete="off" spellCheck={false} maxLength={1024} required value={startUrl}
        placeholder="https://example.awsapps.com/start" readOnly={demo || busy} onChange={e=>setStartUrl(e.target.value)}/></label>
      {startUrl && !urlValid && <small>请使用不含端口、查询参数或用户信息的 HTTPS 网址。</small>}
      <label>SSO 区域<input required autoComplete="off" spellCheck={false} autoCapitalize="none" value={region}
        placeholder="us-east-1" readOnly={demo || busy} onChange={e=>setRegion(e.target.value)}/></label>
      {region && !regionValid && <small>请输入小写区域代码，如 us-east-1。</small>}
      <small>授权后将查询美国和欧洲区域的 Kiro Profile，并在系统凭据库中保存一个账户的刷新令牌。</small>
      <small>启动代理需要 Kiro CLI 3.9 或更高版本，无需登录 CLI。</small>
      <button className="kp-button primary wide" disabled={busy || !urlValid || !regionValid}>
        {busy ? <LoaderCircle size={15} className="spin"/> : <ExternalLink size={15}/>}
        {busy ? "正在打开浏览器…" : "继续到浏览器"}
      </button>
    </form>}
  </dialog>;
}
