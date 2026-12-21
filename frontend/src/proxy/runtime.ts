import { invoke, isTauri } from "@tauri-apps/api/core";

export const demo = !isTauri();
export type Activity = {
  outcome: "completed" | "failed" | "cancelled"; reason?: string;
  protocol: "Responses" | "Messages"; model: string; duration_ms: number; at: number;
  credits?: number | null;
};
type Usage = {
  requests: number; active: number; completed: number; failed: number; cancelled: number;
  credits: number | null; reported: number;
};
type Running = {
  usage: { total: Usage; endpoints: Record<string, Usage> };
  url: string; key_suffix: string; model: string | null; models: string[]; sandbox: boolean;
  active: number; completed: number; failed: number; cancelled: number; recent: Activity[];
};
export type Snapshot = {
  state: "missing" | "signed_out" | "unknown" | "ready" | "changed" | "running";
  notice?: string | null; identity: { email: string | null; provider: string } | null;
  service: Running | null; revision: string; checked_ms: number | null;
};
export type Command = "scan" | "status" | "start" | "stop" | "check";
const models = ["kiro-default", "auto", "claude-sonnet-4.5", "claude-haiku-4.5"];
const params = new URLSearchParams(location.search);
const account = { email: "dev@example.com", provider: "Google" };
let demoKey: string | null = null;
function sample(port: number, populated = true): Running {
  function counts(requests: number, credits: number): Usage {
    const count = populated ? requests : 0;
    return { requests: count, completed: count, failed: 0, active: 0, cancelled: 0,
      reported: count, credits: populated ? credits : null };
  }
  demoKey = "kp_" + crypto.randomUUID().replaceAll("-", "");
  return { url: "http://127.0.0.1:" + port, key_suffix: demoKey.slice(-4), model: "auto", models, sandbox: true,
    usage: { total: counts(2, 0.75), endpoints: {
      "/v1/responses": counts(1, 0.5), "/v1/messages": counts(1, 0.25),
    } },
    completed: populated ? 2 : 0, failed: 0, cancelled: 0, active: 0, recent: !populated ? [] : [
      { outcome: "completed", model: "auto", protocol: "Responses", credits: 0.5, duration_ms: 1755, at: Date.now()-23000 },
      { outcome: "completed", model: "auto", protocol: "Messages", credits: 0.25, duration_ms: 2145, at: Date.now()-94000 },
    ] };
}
function initial(): Snapshot {
  const mode = params.get("cli");
  const base: Snapshot = { state: "ready", identity: account, service: null, checked_ms: null, revision: "demo" };
  if (!demo) return base;
  if (mode === "ready" || mode === "changed") return { ...base, state: mode };
  if (mode === "signed_out" || mode === "missing") return { ...base, state: mode, identity: null };
  const service = sample(8337);
  if (mode === "default") {
    service.model = null;
    service.models = ["kiro-default"];
  }
  return { ...base, state: "running", service, checked_ms: 2 };
}
let simulated = initial();

export async function command(action: Command, port?: number, revision?: string): Promise<Snapshot> {
  if (!demo) return invoke("proxy_action", { action, port, revision });
  if (action === "scan") {
    await new Promise(resolve => setTimeout(resolve, 260));
    if (!simulated.identity) simulated = { ...simulated, identity: account, state: "ready" };
  } else if (action === "start") {
    await new Promise(resolve => setTimeout(resolve, 560));
    simulated = { ...simulated, service: sample(port ?? 8337, false),
      state: "running", checked_ms: 2, revision: crypto.randomUUID() };
  } else if (action === "stop") {
    demoKey = null;
    simulated = { ...simulated, service: null, state: "ready", checked_ms: null, revision: crypto.randomUUID() };
  } else if (action === "check") {
    await new Promise(resolve => setTimeout(resolve, 300));
  }
  return structuredClone(simulated);
}

export async function sendText(text: string, model: string, revision: string): Promise<string> {
  if (!demo) return invoke("proxy_text", { revision, model, text });
  await new Promise(resolve => setTimeout(resolve, 640));
  if (simulated.service && simulated.revision === revision) {
    simulated.service.completed++;
    const usage = simulated.service.usage;
    for (const counts of [usage.total, usage.endpoints["/v1/responses"]]) {
      counts.requests++;
      counts.completed++;
    }
    simulated.service.recent.unshift({ outcome: "completed", model, protocol: "Responses", duration_ms: 640, at: Date.now() });
    simulated.service.recent.length = Math.min(30, simulated.service.recent.length);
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
