import { isTauri } from "@tauri-apps/api/core";

export const preview = !isTauri() && new URLSearchParams(location.search).has("demo");
let running = false;
const sampleModel = "claude-sonnet";
const modelMappings: Record<string, string> = { [sampleModel]: sampleModel, "claude-haiku": "claude-haiku" };
export function savePreviewModel(alias: string, target: string) {
  if (alias === sampleModel && target !== sampleModel) throw new Error("默认模型不能重映射");
  modelMappings[alias] = target;
}
const samples = [
  { id: "req_demo_c848", protocol: "responses", duration_ms: 286, outcome: "completed" },
  { id: "req_demo_e2b1", protocol: "messages", duration_ms: 413, outcome: "failed" },
  { id: "req_demo_9a36", protocol: "responses", duration_ms: 352, outcome: "completed" },
].map((row, i) => ({ ...row, model: sampleModel, finished_at_ms: Date.now() - i * 26000 }));

export function startPreview() { running = true; }

export function previewResource(resource: "status" | "logs" | "usage" | "models") {
  if (resource === "models") return {
    mappings: { ...modelMappings },
    details: [
      { modelId: sampleModel, modelName: "Claude Sonnet", tokenLimits: { maxInputTokens: 200000 },
        rateMultiplier: 1.3, description: "跨文件重构、代码审查和多步骤调试。" },
      { modelId: "claude-haiku", modelName: "Claude Haiku", tokenLimits: { maxInputTokens: 200000 },
        rateMultiplier: 0.4, description: "快速问答、生成测试用例和小范围代码修改。" },
    ],
  };
  if (resource === "status") {
    return running ? { state: "ready", data_url: "http://127.0.0.1:8317", active_requests: 0, model: sampleModel, model_mappings: { ...modelMappings } }
      : { state: "stopped", model: sampleModel, port: "8317",
          needs: { model: false, upstreamUrl: false, upstreamToken: false, apiKey: false } };
  }
  if (!running) throw new Error("启动模拟网关后可查看本次会话的数据。");
  if (resource === "logs") return { requests: samples };
  return { requests: 3, completed: 2, failed: 1, cancelled: 0,
    input_tokens: 1240, output_tokens: 386, input_reports: 2, output_reports: 2 };
}
