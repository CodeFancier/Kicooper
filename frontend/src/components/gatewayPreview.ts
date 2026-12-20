import { isTauri } from "@tauri-apps/api/core";
import type { ModelDetail, PoolAccount, Resources } from "./useGateway";

export const preview = !isTauri();
const demo = new URLSearchParams(location.search).get("demo");
const setup = demo === "setup";
let running = demo === null || demo === "running";
let defaultModel = "claude-sonnet-4.5";
const modelMappings: Record<string, string> = {
  [defaultModel]: defaultModel,
  "claude-haiku-4.5": "claude-haiku-4.5",
  "deep-review": "claude-opus-4.5",
};

export const previewModels: ModelDetail[] = [
  { modelId: defaultModel, modelName: "Claude Sonnet 4.5", tokenLimits: { maxInputTokens: 200000 },
    rateMultiplier: 1.3, description: "跨文件重构、代码审查和多步骤调试。" },
  { modelId: "claude-haiku-4.5", modelName: "Claude Haiku 4.5", tokenLimits: { maxInputTokens: 200000 },
    rateMultiplier: 0.4, description: "快速问答、生成测试用例和小范围代码修改。" },
  { modelId: "claude-opus-4.5", modelName: "Claude Opus 4.5", tokenLimits: { maxInputTokens: 200000 },
    rateMultiplier: 2.2, description: "复杂任务规划、架构分析与多轮推理。" },
  { modelId: "claude-sonnet-4", modelName: "Claude Sonnet 4", tokenLimits: { maxInputTokens: 200000 },
    rateMultiplier: 1, description: "日常开发、文档生成和代码迁移。" },
];

export function savePreviewModel(alias: string, target: string, action: "save" | "enable" | "disable" = "save") {
  if (alias === defaultModel && (action === "disable" || target !== defaultModel)) throw new Error("默认模型不能修改");
  if (action === "disable") {
    if (modelMappings[alias] !== target) throw new Error("模型映射已更改，请刷新");
    delete modelMappings[alias];
    return;
  }
  if (action === "enable" && Object.hasOwn(modelMappings, alias) && modelMappings[alias] !== target) {
    throw new Error("模型别名已存在，请使用其他别名");
  }
  Object.defineProperty(modelMappings, alias, { value: target, enumerable: true, configurable: true });
}

function sampleAccount(id: string, name: string): PoolAccount {
  return { id, name, initial: false, paused: false, has_profile: false, state: "ready",
    active_requests: 0, cooldown_seconds: 0, completed: 0, failed: 0, cancelled: 0 };
}

function previewPool(): Resources["accounts"] {
  return { instance_id: "demo", pinned_id: null, accounts: [
    { ...sampleAccount("default", "默认账户"), initial: true, active_requests: 1, completed: 4, failed: 1, cancelled: 1 },
    { ...sampleAccount("secondary", "开发账户"), active_requests: 1, completed: 6 },
  ] };
}

function previewKeys(): Resources["keys"] {
  return { instance_id: "demo", keys: [
    { id: "default", name: "默认密钥", primary: true, enabled: true, requests: 4, last_used_at_ms: Date.now() },
    { id: "team", name: "Claude Code", primary: false, enabled: true, requests: 8, last_used_at_ms: Date.now() - 26000 },
  ] };
}
let pool = previewPool();
let keys = previewKeys();

export function managePreview(resource: "accounts" | "keys", operation: Record<string, string>): { token?: string } {
  const { id, action, name, profile_arn } = operation;
  if (resource === "keys") {
    if (action === "create") {
      if (!name || name.length > 40) throw new Error("请填写有效的密钥名称");
      if (keys.keys.some(item => item.name.toLowerCase() === name.toLowerCase())) throw new Error("密钥名称已存在");
      const keyId = crypto.randomUUID();
      keys.keys.push({ id: keyId, name, primary: false, enabled: true, requests: 0, last_used_at_ms: null });
      return { token: "demo-" + keyId };
    }
    const key = keys.keys.find(item => item.id === id);
    if (!key || key.primary) throw new Error("请选择附加密钥");
    if (action === "revoke") keys.keys = keys.keys.filter(item => item !== key);
    else key.enabled = action === "enable";
  } else if (action === "auto") {
    pool.pinned_id = null;
  } else if (action === "add") {
    if (!name || !operation.token) throw new Error("请填写账户名称和上游令牌");
    if (pool.accounts.some(item => item.name === name)) throw new Error("账户名称已存在");
    pool.accounts.push({ ...sampleAccount(crypto.randomUUID(), name), has_profile: !!profile_arn });
  } else {
    const account = pool.accounts.find(item => item.id === id);
    if (!account) throw new Error("请重新选择账户");
    if (action === "pin") pool.pinned_id = id;
    if (action === "update") account.state = account.paused ? "paused" : "ready";
    if (action === "remove" || action === "pause") {
      if (pool.pinned_id === id) pool.pinned_id = null;
      if (action === "remove") pool.accounts = pool.accounts.filter(item => item !== account);
    }
    if (action === "pause" || action === "resume") {
      account.paused = action === "pause";
      account.state = account.paused ? "paused" : "ready";
    }
  }
  return {};
}

const samples = [286, 413, 352, 1027, 637, 982, 473, 221, 485, 901, 431, 257].map((duration, index) => {
  const completed = index !== 2 && index !== 6;
  return {
    id: "req_demo_" + index,
    protocol: index % 3 ? "messages" : "responses",
    duration_ms: duration,
    outcome: index === 2 ? "failed" : index === 6 ? "cancelled" : "completed",
    failure_reason: index === 2 ? "rate_limited" : null,
    account_name: pool.accounts[index % 2].name, account_id: pool.accounts[index % 2].id,
    key_name: keys.keys[index % 3 ? 1 : 0].name, key_id: keys.keys[index % 3 ? 1 : 0].id,
    model: Object.keys(modelMappings)[index % 3],
    upstream_model: Object.values(modelMappings)[index % 3],
    input_tokens: completed ? duration * 8 : null,
    output_tokens: completed ? duration * 2 : null,
    credits: completed ? duration / 1000 : null,
    finished_at_ms: Date.now() - index * 26000,
  };
});

export function setPreviewRunning(value: boolean, model?: string) {
  if (value && model) {
    defaultModel = model;
    savePreviewModel(model, model);
  }
  running = value;
  if (!running) { pool = previewPool(); keys = previewKeys(); }
}

export function previewResource(resource: keyof Resources) {
  const instance = { instance_id: "demo", model_actions: true };
  if (resource === "status") {
    if (running) return {
      ...instance, state: "ready", owned: true, data_url: "http://127.0.0.1:8317",
      active_requests: 2, model: defaultModel, model_mappings: { ...modelMappings },
    };
    return { state: "stopped", model: setup ? "" : defaultModel, port: "8317",
      needs: { model: setup, upstreamUrl: setup, upstreamToken: setup, apiKey: setup } };
  }
  if (!running) throw new Error("启动模拟网关后可查看本次会话的数据。");
  if (resource === "accounts") return structuredClone(pool);
  if (resource === "keys") return structuredClone(keys);
  if (resource === "models") return {
    ...instance, default_model: defaultModel, mappings: { ...modelMappings }, details: previewModels,
  };
  if (resource === "logs") return { requests: samples };
  const sum = (field: "input_tokens" | "output_tokens" | "credits") =>
    samples.reduce((total, sample) => total + (sample[field] ?? 0), 0);
  return { requests: samples.length, completed: 10, failed: 1, cancelled: 1,
    credits: sum("credits"), credit_reports: 10,
    input_tokens: sum("input_tokens"), output_tokens: sum("output_tokens"), input_reports: 10, output_reports: 10 };
}
