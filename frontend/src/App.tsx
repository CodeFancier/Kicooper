import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ComponentType, CSSProperties, PointerEvent } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { X } from "lucide-react";
import { Huddle } from "./components/Huddle";
import { DOCK, MagnifyingDock, type Section } from "./components/MagnifyingDock";

import { StartPanel, ModelsPanel, LogsPanel, UsagePanel } from "./components/GatewayPanels";

import { preview } from "./components/gatewayPreview";

type Panels = Partial<Record<Section, ComponentType>>;
const defaultPanels: Panels = { start: StartPanel, models: ModelsPanel, logs: LogsPanel, usage: UsagePanel, you: Huddle };

function fitWindow(expanded: boolean) {
  return isTauri() ? invoke<void>("fit_dock", { expanded }) : Promise.resolve();
}

export function App({ panels = defaultPanels }: { panels?: Panels }) {
  const [opened, setOpened] = useState<Section | null>(preview ? "start" : null);
  const [previewClosed, setPreviewClosed] = useState(false);
  const [closing, setClosing] = useState(false);
  const [origin, setOrigin] = useState(0);
  const request = useRef(0);
  const anchor = useRef<HTMLButtonElement | null>(null);
  const panel = useRef<HTMLElement>(null);
  const drag = useRef<{ id: number; x: number; y: number } | null>(null);
  const shell = useRef<HTMLDivElement>(null);
  const [webPosition, setWebPosition] = useState<{ x: number; bottom: number } | null>(null);
  const Panel = opened ? panels[opened] : undefined;

  // Keep the supplied button gestures intact. Only exposed glass starts a move.
  function beginDrag(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0 || !event.isPrimary ||
        !(event.target instanceof Element) || !event.target.matches(".gdock")) return;
    event.preventDefault();
    event.stopPropagation();
    if (isTauri()) {
      void invoke("drag_dock");
      return;
    }
    const rect = event.target.getBoundingClientRect();
    drag.current = { id: event.pointerId, x: event.clientX - rect.left - rect.width / 2,
      y: event.clientY - rect.bottom };
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function moveDrag(event: PointerEvent<HTMLDivElement>) {
    const start = drag.current;
    const nav = shell.current?.querySelector("nav");
    if (!start || start.id !== event.pointerId || !nav) return;
    const half = nav.offsetWidth / 2;
    setWebPosition({
      x: Math.max(half, Math.min(window.innerWidth - half, event.clientX - start.x)),
      bottom: Math.max(0, Math.min(window.innerHeight - nav.offsetHeight,
        window.innerHeight - event.clientY + start.y)),
    });
  }

  function dismiss() {
    request.current++;
    if (opened) setClosing(true);
    else void fitWindow(false);
  }

  async function closeView() {
    if (opened) {
      dismiss();
    } else if (isTauri()) {
      await getCurrentWindow().close();
    } else {
      setPreviewClosed(true);
    }
  }

  async function select(key: Section, button: HTMLButtonElement) {
    if (!panels[key] || (opened === key && !closing)) {
      dismiss();
      return;
    }
    const id = ++request.current;
    const rect = button.getBoundingClientRect();
    const dock = button.closest("nav")!.getBoundingClientRect();
    const offset = rect.left + rect.width / 2 - dock.left - dock.width / 2;
    await fitWindow(true);
    if (id !== request.current) return;
    anchor.current = button;
    setOrigin(offset);
    setClosing(false);
    setOpened(key);
  }

  useLayoutEffect(() => {
    if (opened && !closing) panel.current?.focus({ preventScroll: true });
  }, [opened, closing]);

  useEffect(() => {
    if (!closing) return;
    const duration = matchMedia("(prefers-reduced-motion: reduce)").matches ? 0 : 185;
    const timer = window.setTimeout(() => {
      setOpened(null);
      setClosing(false);
      void fitWindow(false);
      anchor.current?.focus({ preventScroll: true });
    }, duration);
    return () => window.clearTimeout(timer);
  }, [closing]);

  useEffect(() => {
    if (!opened) return;
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape") setClosing(true);
    }
    const close = () => {
      // Keep the entry form open when the user switches apps to copy an address.
      if (!panel.current?.querySelector("form")) setClosing(true);
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", close);
    };
  }, [opened]);

  if (previewClosed) return null;

  return <main className="dock-stage" data-surface="glass" data-web={!isTauri()} data-section={opened} onPointerDown={event => {
    if (opened && event.target === event.currentTarget) dismiss();
  }}>
    {preview && <span className="preview-label">交互预览 · 模拟数据</span>}
    <div className="dock-anchor" ref={shell}
      style={webPosition ? { left: webPosition.x, bottom: webPosition.bottom } : undefined}
      onPointerDownCapture={beginDrag} onPointerMove={moveDrag}
      onLostPointerCapture={() => { drag.current = null; }}>
    {Panel && <section key={opened} id="dock-panel" ref={panel} tabIndex={-1}
      className="dock-panel" data-closing={closing}
      aria-label={DOCK.find(item => item.key === opened)?.label}
      style={{ "--source-x": `${origin}px` } as CSSProperties}>
      <Panel />
    </section>}
    <button type="button" className="dock-close" onClick={closeView}
      aria-label={opened ? "关闭当前面板" : "关闭工具栏"}>
      <X size={10} strokeWidth={2.2} aria-hidden="true" />
    </button>
    <MagnifyingDock expanded={opened} onSelect={select} labels={false} />
    </div>
  </main>;
}
