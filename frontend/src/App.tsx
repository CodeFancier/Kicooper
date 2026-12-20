import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ComponentType, CSSProperties, PointerEvent } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { MotionConfig, useReducedMotion } from "framer-motion";
import { ArrowUpLeft, Pin, PinOff, X } from "lucide-react";
import { ProxyPanel } from "./proxy/ProxyPanel";
import { AccountsPanel, KeysPanel } from "./components/AccessPanels";
import { DOCK, MagnifyingDock, type Section } from "./components/MagnifyingDock";
import { StartPanel } from "./components/GatewayPanels";
import { ModelsPanel } from "./components/ModelsPanel";
import { LogsPanel, UsagePanel } from "./components/Monitoring";
import type { Destination, PanelProps } from "./components/GatewayControls";
import { preview } from "./components/gatewayPreview";
import brand from "./assets/kicooper-logo-transparent.png";

const panels: Record<Section, ComponentType<PanelProps>> = {
  start: StartPanel, models: ModelsPanel, logs: LogsPanel, usage: UsagePanel, you: AccountsPanel, keys: KeysPanel,
};

export function App() {
  const [mode, setMode] = useState<"initial" | "manual" | "proxy">(
    preview && new URLSearchParams(location.search).has("demo") ? "manual" : "initial"
  );
  async function changeView(next: boolean) {
    if (!preview) await invoke("set_proxy_view", { legacy: next });
    setMode(next ? "manual" : "proxy");
  }
  return mode === "manual" ? <ManualGateway back={() => changeView(false)}/> :
    <ProxyPanel initialOpen={mode === "initial"} manual={() => changeView(true)}/>;
}

function ManualGateway({back}: {back: () => Promise<void>}) {
  const [opened, setOpened] = useState<Section | null>(preview ? "start" : null);
  const [closing, setClosing] = useState(false);
  const [pinned, setPinned] = useState(false);
  const [origin, setOrigin] = useState(0);
  const [destination, setDestination] = useState<Destination>();
  const reduced = useReducedMotion();
  const request = useRef(0);
  const anchor = useRef<HTMLButtonElement | null>(null);
  const panel = useRef<HTMLElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const drag = useRef<{ id: number; x: number; y: number } | null>(null);
  const shell = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState<{ left: number; bottom: number } | null>(null);
  const Panel = opened && panels[opened];

  function beginDrag(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0 || !event.isPrimary || !(event.target instanceof Element) ||
        !event.target.matches(".gdock, .window-bar")) return;
    event.preventDefault();
    event.stopPropagation();
    if (isTauri()) {
      void invoke("drag_dock");
      return;
    }
    const rect = event.currentTarget.getBoundingClientRect();
    drag.current = { id: event.pointerId, x: event.clientX - rect.left - rect.width / 2,
      y: event.clientY - rect.bottom };
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function moveDrag(event: PointerEvent<HTMLDivElement>) {
    const start = drag.current;
    if (!start || start.id !== event.pointerId) return;
    setPosition({ left: event.clientX - start.x, bottom: window.innerHeight - event.clientY + start.y });
  }

  function dismiss() {
    request.current++;
    if (opened) setClosing(true);
    else if (isTauri()) void invoke("fit_dock", { expanded: false });
  }

  function navigate(key: Section, target?: Destination) {
    const button = shell.current?.querySelectorAll<HTMLButtonElement>(".gdock-item")[DOCK.findIndex(item => item.key === key)];
    if (button && opened !== key && !closing) void select(key, button, target);
  }

  async function select(key: Section, button: HTMLButtonElement, target?: Destination) {
    if (opened === key && !closing) return dismiss();
    const id = ++request.current;
    const rect = button.getBoundingClientRect();
    const dock = button.closest("nav")!.getBoundingClientRect();
    if (!opened && isTauri()) await invoke("fit_dock", { expanded: true });
    if (id !== request.current) return;
    anchor.current = button;
    setOrigin(rect.left + rect.width / 2 - dock.left - dock.width / 2);
    setDestination(target);
    setClosing(false);
    setOpened(key);
  }

  useLayoutEffect(() => {
    if (!opened || closing || !panel.current || !content.current) return;
    panel.current.focus({ preventScroll: true });
    content.current.scrollTop = 0;
    const element = content.current;
    // Resize the shell without stretching the text during navigation.
    const resize = () => panel.current?.style.setProperty("--height", element.offsetHeight + "px");
    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(element);
    return () => observer.disconnect();
  }, [opened, closing]);

  useEffect(() => {
    if (!closing) return;
    const timer = window.setTimeout(() => {
      setOpened(null);
      setClosing(false);
      if (isTauri()) void invoke("fit_dock", { expanded: false });
      anchor.current?.focus({ preventScroll: true });
    }, reduced ? 0 : 155);
    return () => window.clearTimeout(timer);
  }, [closing, reduced]);

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing) return;
      if (event.key === "Escape" && opened) dismiss();
      if (event.metaKey || event.ctrlKey) {
        const index = Number(event.key) - 1;
        const item = DOCK[index];
        const button = shell.current?.querySelectorAll<HTMLButtonElement>(".gdock-item")[index];
        if (item && button) {
          event.preventDefault();
          void select(item.key, button);
        }
      }
    }
    function blur() {
      if (isTauri() && opened && !pinned && !panel.current?.querySelector("form, [data-keep-open]")) dismiss();
    }
    window.addEventListener("keydown", onKey);
    window.addEventListener("blur", blur);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", blur);
    };
  });

  const style = position ? {
    "--left": position.left + "px", "--bottom": position.bottom + "px",
  } as CSSProperties : undefined;

  return <MotionConfig reducedMotion="user">
    <main className="dock-stage" data-web={preview} data-section={opened} onPointerDown={event => {
      if (opened && !pinned && event.target === event.currentTarget) dismiss();
    }}>
      <div ref={shell} className="dock-anchor" style={style}
        onPointerDownCapture={beginDrag} onPointerMove={moveDrag}
        onLostPointerCapture={() => { drag.current = null; }}>
        {Panel && <section id="dock-panel" ref={panel} tabIndex={-1}
          className="dock-panel" data-closing={closing}
          aria-label={DOCK.find(item => item.key === opened)?.label}
          style={{ "--source-x": origin + "px" } as CSSProperties}>
          <header className="window-bar">
            <img src={brand} alt="" draggable={false} /><strong>KiCooper</strong>
            {preview && <span className="preview-label">模拟预览</span>}
            <div className="window-actions">
              <button className="icon" aria-label="返回 Kiro Proxy" title="返回 Kiro Proxy" onClick={back}>
                <ArrowUpLeft size={17}/>
              </button>
              <button className="icon" aria-label="固定面板" aria-pressed={pinned}
                title={pinned ? "取消固定" : "切换窗口时保持展开"} onClick={() => setPinned(!pinned)}>
                {pinned ? <PinOff size={16} /> : <Pin size={16} />}
              </button>
              <button className="icon" onClick={dismiss} aria-label="收起面板" title="收起面板 (Esc)"><X size={18} /></button>
            </div>
          </header>
          <div key={opened} className="panel-content" ref={content}>
            <Panel navigate={navigate} {...destination} />
          </div>
        </section>}
        {!opened && <button type="button" className="dock-close"
          onClick={back} aria-label="返回 Kiro Proxy" title="返回 Kiro Proxy"><ArrowUpLeft size={14}/></button>}
        <MagnifyingDock expanded={opened} onSelect={select} />
      </div>
    </main>
  </MotionConfig>;
}
