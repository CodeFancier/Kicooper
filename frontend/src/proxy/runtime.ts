import { invoke, isTauri } from "@tauri-apps/api/core";

export const demo = !isTauri();
export type Activity = {
  outcome: "completed" | "failed" | "cancelled"; reason?: string | null;
  protocol: "Responses" | "Messages"; model: string; duration_ms: number; at: number;
  stream: boolean; credits?: number | null;
};
export type LogEntry = { level: "info" | "warn" | "error" } & (Activity | { at: number; message: string });
export type Usage = {
  requests: number; active: number; completed: number; failed: number; cancelled: number;
  credits: number | null; reported: number; model_requests: Record<string, number>;
};
export type AccountUsage = {
  plan: string | null; reset: string | null;
  pools: { kind: "plan" | "bonus" | "addon"; used: number; limit: number | null; expires_in_days: number | null }[];
};
export type AppIdentity = {
  profile_name?: string | null;
  synced_ms?: number | null;
  profile_match?: boolean | null;
  cli_revision?: string | null;
} & (
  | { state: "identified"; account_label: string; email: null }
  | { state: "cached"; email: string | null }
  | { state: "missing" | "signed_out" | "unknown" | "usage_only"; email: null }
);
type Running = {
  usage: { total: Usage; endpoints: Record<string, Usage> };
  url: string; key_suffix: string; model: string | null; models: string[]; sandbox: boolean;
  active: number; completed: number; failed: number; cancelled: number; recent: Activity[];
};
type ProxyState = "missing" | "signed_out" | "unknown" | "ready" | "changed" | "running";
type BrowserAccount = { profile: string; region: string; email: string | null };
export type LoginDevice = { id: string; code: string; expires_in: number; opened: boolean };
export type LoginProfile = { name: string; region: string };
type LoginResult = { state: "pending" } | { state: "profiles"; profiles: LoginProfile[] } | { state: "done" };
export type Snapshot = {
  state: ProxyState; source?: "cli" | "app" | "browser"; cli_state?: ProxyState;
  browser?: BrowserAccount | null; browser_error?: string | null;
  notice?: string | null; identity: { email: string | null; provider: string } | null;
  service: Running | null; revision: string; checked_ms: number | null;
};
export type Command = "scan" | "status" | "start" | "start_app" | "start_browser" | "forget_browser" | "stop" | "check";
const models = ["kiro-default", "auto", "claude-sonnet-4.5", "claude-haiku-4.5"];
const params = new URLSearchParams(location.search);
const account = { email: "dev@example.com", provider: "Google" };
let demoKey: string | null = null;
const demoLogs: LogEntry[] = [];

function appendLog(entry: LogEntry) {
  demoLogs.unshift(entry);
  if (demoLogs.length > 200) demoLogs.pop();
}

function record(service: Running, row: Activity) {
  const usage = service.usage;
  const endpoint = "/v1/" + row.protocol.toLowerCase();
  for (const counts of [usage.total, usage.endpoints[endpoint]]) {
    counts.requests++;
    counts[row.outcome]++;
    counts.model_requests[row.model] = (counts.model_requests[row.model] ?? 0) + 1;
    if (row.credits != null) {
      counts.reported++;
      counts.credits = (counts.credits ?? 0) + row.credits;
    }
  }
  service[row.outcome]++;
  service.recent.unshift(row);
  if (service.recent.length > 30) service.recent.pop();
  appendLog({ ...row, level: row.outcome === "completed" ? "info" : row.outcome === "failed" ? "error" : "warn" });
}

function sample(port: number, populated = true, app = false): Running {
  function counts(): Usage {
    return { requests: 0, completed: 0, failed: 0, active: 0, cancelled: 0,
      reported: 0, credits: null, model_requests: {} };
  }
  demoKey = "kp_" + crypto.randomUUID().replaceAll("-", "");
  const onlyDefault = app || params.get("cli") === "default";
  const service: Running = { url: "http://127.0.0.1:" + port, key_suffix: demoKey.slice(-4),
    model: onlyDefault ? null : "auto", models: onlyDefault ? ["kiro-default"] : models, sandbox: !app,
    usage: { total: counts(), endpoints: { "/v1/responses": counts(), "/v1/messages": counts() } },
    completed: 0, failed: 0, cancelled: 0, active: 0, recent: [] };
  const now = Date.now();
  appendLog({ at: now - (populated ? 360000 : 0), level: "info", message: "代理已启动 · 127.0.0.1:" + port });
  if (populated) {
    const rows: Activity[] = [
      { outcome: "failed", reason: "interrupted", model: models[2], protocol: "Responses", stream: true, duration_ms: 811, at: now-280000 },
      { outcome: "completed", model: models[3], protocol: "Messages", stream: false, duration_ms: 924, at: now-210000 },
      { outcome: "completed", model: models[2], protocol: "Messages", stream: true, duration_ms: 1830, at: now-145000 },
      { outcome: "completed", model: models[2], protocol: "Responses", stream: true, duration_ms: 1214, at: now-106000 },
      { outcome: "completed", model: "auto", protocol: "Messages", stream: true, credits: 0.25, duration_ms: 2145, at: now-94000 },
      { outcome: "completed", model: "auto", protocol: "Responses", stream: false, credits: 0.5, duration_ms: 1755, at: now-23000 },
    ];
    for (const row of rows) record(service, onlyDefault ? { ...row, model: "kiro-default" } : row);
  }
  return service;
}
function alternateSample(base: Snapshot, port: number, source: "app" | "browser"): Snapshot {
  return { ...base, state: "running", source, cli_state: base.state, service: sample(port, false, source === "app"),
    checked_ms: 2, revision: crypto.randomUUID() };
}

const demoBrowser = { email: null, profile: "Engineering", region: "us-east-1" };

function initial(): Snapshot {
  const mode = params.get("cli");
  const base: Snapshot = { state: "ready", identity: account, service: null, checked_ms: null, revision: "demo" };
  if (!demo) return base;
  if (mode === "changed") base.state = mode;
  if (mode === "signed_out" || mode === "missing") { base.state = mode; base.identity = null; }
  const source = params.get("source");
  if (source === "browser" || params.get("browser") === "saved") base.browser = demoBrowser;
  if (source === "app" || source === "browser") return alternateSample(base, 8337, source);
  if (mode === "ready" || base.state !== "ready") return base;
  return { ...base, state: "running", service: sample(8337), checked_ms: 2 };
}
let simulated = initial();

export async function beginLogin(id: string, startUrl: string, region: string): Promise<LoginDevice> {
  if (!demo) return invoke("browser_login", { action: "begin", id, startUrl, region });
  return { id, code: "DEMO-1234", expires_in: 300, opened: false };
}

export async function loginAction(action: "open" | "cancel", id: string): Promise<void> {
  if (!demo) await invoke("browser_login", { action, id });
}

export async function loginProgress(id: string, index?: number): Promise<LoginResult> {
  if (!demo) return invoke("browser_login", index == null ? { action: "poll", id } : { action: "select", id, index });
  const profiles = [{ name: demoBrowser.profile, region: demoBrowser.region }, { name: "Design", region: "eu-west-1" }];
  if (index == null) return { state: "profiles", profiles };
  const { name, region } = profiles[index];
  simulated = { ...simulated, browser: { ...demoBrowser, profile: name, region }, revision: crypto.randomUUID() };
  return { state: "done" };
}

export async function readAppIdentity(): Promise<AppIdentity> {
  if (!demo) {
    const app = await invoke<AppIdentity>("proxy_app_identity");
    // Only a short, per-run label may be rendered in place of an email.
    if (app.state === "identified" && !/^[0-9a-f]{8}$/i.test(app.account_label))
      return { state: "unknown", email: null };
    return app;
  }
  const mode = params.get("app");
  if (mode === "missing" || mode === "signed_out" || mode === "unknown")
    return { state: mode, email: null, profile_name: null };
  if (mode === "partial") return { state: "cached", email: null, profile_name: "Google" };
  const synced_ms = Date.now() - 3600000;
  if (mode === "usage_only") return { state: "usage_only", email: null, profile_name: null, synced_ms };
  if (mode === "identified") return { state: "identified", account_label: "23AB1234", email: null, synced_ms,
    cli_revision: simulated.revision, profile_match: true };
  const other = mode === "other";
  return { state: "cached", email: other ? "work@example.com" : account.email,
    profile_name: other ? "GitHub" : "Google", synced_ms,
    cli_revision: simulated.revision, profile_match: other ? false : null };
}

// Reopening the page during a slow CLI startup can reuse the in-flight query.
let pendingUsage: { revision: string; result: Promise<AccountUsage> } | undefined;

export async function readAccountUsage(revision: string): Promise<AccountUsage> {
  if (!demo) {
    if (pendingUsage?.revision === revision) return pendingUsage.result;
    const result = invoke<AccountUsage>("proxy_account_usage", { revision });
    pendingUsage = { revision, result };
    try { return await result; }
    finally { if (pendingUsage?.result === result) pendingUsage = undefined; }
  }
  const now = new Date();
  const reset = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + 1, 1)).toISOString().slice(0, 10);
  return { plan: "KIRO PRO", reset, pools: [
    { kind: "plan", used: 326.75, limit: 1000, expires_in_days: null },
  ] };
}

export async function readLogs(): Promise<LogEntry[]> {
  return demo ? structuredClone(demoLogs) : invoke("proxy_logs");
}

export async function command(action: Command, port?: number, revision?: string, pairing?: string): Promise<Snapshot> {
  if (!demo) return invoke("proxy_action", { action, port, revision, ...(action === "start_app" && { pairing }) });
  if (action === "scan") {
    await new Promise(resolve => setTimeout(resolve, 260));
  } else if (action === "start_app") {
    if (simulated.service || simulated.revision !== revision || !pairing) throw new Error("代理状态已变化");
    await new Promise(resolve => setTimeout(resolve, 560));
    simulated = alternateSample(simulated, port ?? 8337, "app");
  } else if (action === "start_browser" || action === "forget_browser") {
    if (simulated.service || simulated.revision !== revision || !simulated.browser) throw new Error("代理状态已变化");
    simulated = action === "forget_browser" ? { ...simulated, browser: null, revision: crypto.randomUUID() }
      : alternateSample(simulated, port ?? 8337, "browser");
  } else if (action === "start") {
    await new Promise(resolve => setTimeout(resolve, 560));
    simulated = { ...simulated, service: sample(port ?? 8337, false),
      state: "running", checked_ms: 2, revision: crypto.randomUUID() };
  } else if (action === "stop") {
    demoKey = null;
    appendLog({ at: Date.now(), level: "info", message: "代理已停止" });
    simulated = { ...simulated, service: null, source: "cli", state: simulated.cli_state ?? "ready",
      cli_state: undefined, checked_ms: null, revision: crypto.randomUUID() };
  } else if (action === "check") {
    await new Promise(resolve => setTimeout(resolve, 300));
    appendLog({ at: Date.now(), level: "info", message: "本机代理鉴权通过，模型列表可用" });
  }
  return structuredClone(simulated);
}

export async function sendText(text: string, model: string, revision: string): Promise<string> {
  if (!demo) return invoke("proxy_text", { revision, model, text });
  await new Promise(resolve => setTimeout(resolve, 640));
  if (simulated.service && simulated.revision === revision) {
    const resolved = model === "kiro-default" ? simulated.service.model ?? model : model;
    record(simulated.service, { outcome: "completed", model: resolved, protocol: "Responses", stream: false, duration_ms: 640, at: Date.now() });
  }
  return "这是模拟回复。浏览器预览没有向 Kiro 发送内容。";
}

export async function readSecret(revision: string): Promise<string> {
  if (!demo) return invoke("proxy_secret", { revision });
  if (!demoKey || simulated.revision !== revision) throw new Error("当前接入密钥已失效");
  return demoKey;
}

// Keep the clipboard write within the original WebKit user gesture.
export async function copySecret(revision: string) {
  if (typeof ClipboardItem !== "undefined" && navigator.clipboard?.write) {
    await navigator.clipboard.write([new ClipboardItem({
      "text/plain": readSecret(revision).then(text => new Blob([text], { type: "text/plain" })),
    })]);
  } else await navigator.clipboard.writeText(await readSecret(revision));
}
