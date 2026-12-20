import { lazy, Suspense, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ProxyPanel } from "./proxy/ProxyPanel";
import { demo } from "./proxy/runtime";

const ManualGateway = lazy(() => import("./ManualGateway"));

export function App() {
  const [mode, setMode] = useState<"initial" | "manual" | "proxy">(
    demo && new URLSearchParams(location.search).has("demo") ? "manual" : "initial",
  );

  async function changeView(manual: boolean) {
    if (!demo) await invoke("set_proxy_view", { manual });
    setMode(manual ? "manual" : "proxy");
  }

  if (mode === "manual") {
    return <Suspense fallback={<div role="status" className="loading-gateway">正在打开手动网关…</div>}>
      <ManualGateway back={() => changeView(false)}/>
    </Suspense>;
  }
  return <ProxyPanel initialOpen={mode === "initial"} manual={() => changeView(true)}/>;
}
