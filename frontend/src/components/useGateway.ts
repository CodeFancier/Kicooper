import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { preview, previewResource } from "./gatewayPreview";

export type Setup = { model: boolean; upstreamUrl: boolean; upstreamToken: boolean; apiKey: boolean };
export type Connected = {
  state: "ready" | "draining"; instance_id: string; owned?: boolean;
  data_url: string; active_requests: number; model?: string; model_mappings?: Record<string, string>;
};
export type GatewayStatus = { state: "stopped"; model?: string; port?: string; needs: Setup } | Connected;
export type RequestRecord = {
  upstream_model?: string; id: string; model: string; protocol: string;
  duration_ms: number; outcome: string; finished_at_ms?: number;
};
type Usage = {
  requests: number; completed: number; failed: number; cancelled: number;
  input_tokens: number; output_tokens: number; input_reports: number; output_reports: number;
};
type ModelDetail = {
  modelId: string;
  modelName?: string;
  description?: string;
  tokenLimits?: { maxInputTokens?: number };
  rateMultiplier?: number;
  rateUnit?: string;
};
type Resources = {
  status: GatewayStatus;
  logs: { requests: RequestRecord[] };
  usage: Usage;
  models: { mappings: Record<string, string>; details: ModelDetail[] | null };
};

export function useGateway<K extends keyof Resources>(resource: K) {
  const [revision, setRevision] = useState(0);
  const [result, setResult] = useState<{ data?: Resources[K]; error?: string }>({});
  const [refreshing, setRefreshing] = useState(false);
  const generation = useRef(0);
  const refresh = useCallback(() => {
    // Invalidate the previous read before React schedules the next effect.
    generation.current++;
    setRefreshing(true);
    setRevision(value => value + 1);
  }, []);

  useEffect(() => {
    const id = ++generation.current;
    let timer: number;
    async function read() {
      if (generation.current !== id) return;
      try {
        const data = preview ? previewResource(resource) as Resources[K]
          : await invoke<Resources[K]>("read_gateway", { resource });
        if (id === generation.current) setResult({ data });
      } catch (error) {
        if (id === generation.current) setResult({ error: String(error) });
      } finally {
        if (id === generation.current) {
          setRefreshing(false);
          if (!preview && resource !== "models") timer = window.setTimeout(read, 3000);
        }
      }
    }
    void read();
    return () => {
      generation.current++;
      window.clearTimeout(timer);
    };
  }, [resource, revision]);
  return { ...result, refresh, refreshing };
}
