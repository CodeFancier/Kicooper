import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { preview, previewResource } from "./gatewayPreview";

export type Setup = { model: boolean; upstreamUrl: boolean; upstreamToken: boolean; apiKey: boolean };
export type Connected = {
  state: "ready" | "draining"; instance_id: string; owned?: boolean;
  model_actions?: boolean;
  data_url: string; active_requests: number; model?: string; model_mappings?: Record<string, string>;
};
export type GatewayStatus = { state: "stopped"; model?: string; port?: string; needs: Setup } | Connected;
export type RequestRecord = {
  upstream_model?: string; id: string; model: string; protocol: string;
  duration_ms: number; outcome: string; finished_at_ms?: number;
  input_tokens?: number | null; output_tokens?: number | null;
  failure_reason?: string | null; credits?: number | null;
  account_name?: string; account_id?: string; key_name?: string; key_id?: string;
};
type Usage = {
  requests: number; completed: number; failed: number; cancelled: number;
  input_tokens: number; output_tokens: number; input_reports: number; output_reports: number;
  credits?: number | null; credit_reports?: number;
};
export type ModelDetail = {
  modelId: string;
  modelName?: string;
  description?: string;
  tokenLimits?: { maxInputTokens?: number };
  rateMultiplier?: number;
  rateUnit?: string;
};
export type PoolAccount = {
  id: string; name: string; initial: boolean; paused: boolean; has_profile: boolean;
  state: "ready" | "paused" | "needs_token" | "cooldown";
  active_requests: number; cooldown_seconds: number;
  completed: number; failed: number; cancelled: number;
};
export type ClientKey = {
  id: string; name: string; primary: boolean; enabled: boolean;
  requests: number; last_used_at_ms: number | null;
};
export type Resources = {
  accounts: { instance_id: string; pinned_id: string | null; accounts: PoolAccount[] };
  keys: { instance_id: string; keys: ClientKey[] };
  status: GatewayStatus;
  logs: { requests: RequestRecord[] };
  usage: Usage;
  models: {
    mappings: Record<string, string>; details: ModelDetail[] | null; default_model?: string;
    instance_id?: string; model_actions?: boolean; catalog_error?: string | null;
  };
};

export function useGateway<K extends keyof Resources>(resource: K) {
  const [revision, setRevision] = useState(0);
  const [result, setResult] = useState<{ data?: Resources[K]; error?: string }>({});
  const [refreshing, setRefreshing] = useState(false);
  const generation = useRef(0);
  const fromMutation = useRef(false);
  const refresh = useCallback(() => {
    // Invalidate the previous read before React schedules the next effect.
    generation.current++;
    fromMutation.current = false;
    setRefreshing(true);
    setRevision(value => value + 1);
  }, []);
  // A completed write returns the new state. Discard earlier in-flight reads
  // and resume polling without immediately requesting the upstream catalogue.
  const accept = useCallback((data: Resources[K]) => {
    generation.current++;
    fromMutation.current = true;
    setRefreshing(false);
    setResult({ data });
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
    if (fromMutation.current) {
      if (!preview && resource !== "models") timer = window.setTimeout(read, 3000);
    } else void read();
    return () => {
      generation.current++;
      window.clearTimeout(timer);
    };
  }, [resource, revision]);
  return { ...result, refresh, refreshing, accept };
}
