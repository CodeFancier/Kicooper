import { useEffect, useId, useState, type ReactNode } from "react";
import { motion } from "framer-motion";
import { Check, CircleAlert, Copy, LoaderCircle, RefreshCw } from "lucide-react";
import type { Section } from "./MagnifyingDock";

export type Destination = {
  clientModel?: string;
  outcome?: "failed";
};
export type PanelProps = Destination & {
  navigate: (key: Section, destination?: Destination) => void;
};

export function credits(value?: number | null) {
  return value == null ? "—" : value.toLocaleString("zh-CN", { maximumFractionDigits: 6 });
}

export function ViewSwitch({ label, views, second, change }: {
  label: string; views: [string, string]; second: boolean; change: (second: boolean) => void;
}) {
  const id = useId();
  return <div className="switcher view-switch" role="group" aria-label={label}>
    {views.map((title, index) => <button key={index} aria-pressed={second === (index === 1)}
      onClick={() => change(index === 1)}>
      {second === (index === 1) && <motion.span layoutId={id} className="switch-selection"
        transition={{ type: "spring", stiffness: 560, damping: 40 }}/>}
      {title}
    </button>)}
  </div>;
}

export function GatewayLink({ navigate }: Pick<PanelProps, "navigate">) {
  return <button className="action" onClick={() => navigate("start")}>前往网关</button>;
}

export function Feedback({ error, navigate }: { error?: string; navigate?: PanelProps["navigate"] }) {
  if (error) return <div className="feedback" role="alert"><CircleAlert size={19}/>{error}
    {navigate && <GatewayLink navigate={navigate}/>}</div>;
  return <p className="feedback" role="status"><LoaderCircle className="spin" size={18}/>正在读取…</p>;
}

export function Refresh({ label, refresh, refreshing }: { label: string; refresh: () => void; refreshing: boolean }) {
  const [turn, setTurn] = useState(0);
  return <button className="icon" title={label} aria-label={label} disabled={refreshing}
    onClick={() => { setTurn(turn + 1); refresh(); }}>
    <RefreshCw key={turn} size={16} className={refreshing ? "spin" : turn ? "turn" : ""} />
  </button>;
}

export function CopyButton({ text, label, compact = false }: { text: string; label: string; compact?: boolean }) {
  const [result, setResult] = useState<"idle" | "copied" | "error">("idle");
  useEffect(() => {
    if (result === "idle") return;
    const timer = window.setTimeout(() => setResult("idle"), 2000);
    return () => window.clearTimeout(timer);
  }, [result]);
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setResult("copied");
    } catch { setResult("error"); }
  }
  const caption = result === "copied" ? "已复制" : result === "error" ? "复制失败" : label;
  return <button type="button" className={compact ? "icon copy" : "action primary"}
    aria-label={caption} aria-live="polite" title={caption} onClick={copy}>
    {result === "copied" ? <Check size={15} /> : result === "error" ? <CircleAlert size={15}/> : <Copy size={15} />}
    {!compact && caption}
  </button>;
}

export function Heading({ title, children, ...props }: {
  title: string; children?: ReactNode; refresh: () => void; refreshing: boolean;
}) {
  return <div className="section-heading page-heading"><h2>{title}</h2>
    {children}<Refresh label={"刷新" + title} {...props}/></div>;
}
