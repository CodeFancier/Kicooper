import { isTauri } from "@tauri-apps/api/core";

export const preview = !isTauri();
const demo = new URLSearchParams(location.search).get("demo");
let running = demo === null || demo === "running";
const sampleModel = "claude-sonnet-4.5";
const modelMappings: Record<string, string> = {
  [sampleModel]: sampleModel,
  "claude-haiku-4.5": "claude-haiku-4.5",
  "deep-review": "claude-opus-4.5",
};

export function savePreviewModel(alias: string, target: string) {
  if (alias === sampleModel && target !== sampleModel) throw new Error("默认模型不能重映射");
  Object.defineProperty(modelMappings, alias, { value: target, enumerable: true, configurable: true });
}

const samples = [286, 413, 352, 1027, 637, 982, 473, 221, 485, 901, 431, 257].map((duration, index) => ({
  id: "req_demo_" + index,
  protocol: index % 3 ? "messages" : "responses",
  duration_ms: duration,
  outcome: index === 2 ? "failed" : index === 6 ? "cancelled" : "completed",
  model: Object.keys(modelMappings)[index % 3],
  upstream_model: Object.values(modelMappings)[index % 3],
  finished_at_ms: Date.now() - index * 26000,
}));

export function setPreviewRunning(value: boolean) { running = value; }

export function previewResource(resource: "status" | "logs" | "usage" | "models") {
  if (resource === "status") {
    if (running) return {
      state: "ready", owned: true, instance_id: "demo", data_url: "http://127.0.0.1:8317",
      active_requests: 2, model: sampleModel, model_mappings: { ...modelMappings },
    };
    return { state: "stopped", model: sampleModel, port: "8317",
      needs: { model: false, upstreamUrl: false, upstreamToken: false, apiKey: false } };
  }
  if (!running) throw new Error("启动模拟网关后可查看本次会话的数据。");
  if (resource === "models") return {
    mappings: { ...modelMappings },
    details: [
      { modelId: sampleModel, modelName: "Claude Sonnet 4.5", tokenLimits: { maxInputTokens: 200000 },
        rateMultiplier: 1.3, description: "跨文件重构、代码审查和多步骤调试。" },
      { modelId: "claude-haiku-4.5", modelName: "Claude Haiku 4.5", tokenLimits: { maxInputTokens: 200000 },
        rateMultiplier: 0.4, description: "快速问答、生成测试用例和小范围代码修改。" },
      { modelId: "claude-opus-4.5", modelName: "Claude Opus 4.5", tokenLimits: { maxInputTokens: 200000 },
        rateMultiplier: 2.2, description: "复杂任务规划、架构分析与多轮推理。" },
    ],
  };
  if (resource === "logs") return { requests: samples };
  return { requests: 12, completed: 10, failed: 1, cancelled: 1,
    input_tokens: 48216, output_tokens: 12505, input_reports: 10, output_reports: 10 };
}
