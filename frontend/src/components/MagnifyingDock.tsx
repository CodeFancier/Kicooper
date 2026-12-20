// Adapted from Bencho’s Magnifying dock (MIT). https://bencho.dev/licence
import { useRef, useState } from "react";
import { ChartNoAxesColumn, Layers3, Radio, Logs, UsersRound, KeyRound, GripVertical, type LucideIcon } from "lucide-react";
import { motion } from "framer-motion";

import brandLogo from "../assets/kicooper-logo-transparent.png";

export type Section = "start" | "models" | "logs" | "usage" | "you" | "keys";
type Item = { key: Section; label: string; Icon: LucideIcon };

export const DOCK: Item[] = [
  { key: "start", label: "网关", Icon: Radio },
  { key: "models", label: "模型", Icon: Layers3 },
  { key: "logs", label: "日志", Icon: Logs },
  { key: "usage", label: "用量", Icon: ChartNoAxesColumn },
  { key: "you", label: "账户", Icon: UsersRound },
  { key: "keys", label: "密钥", Icon: KeyRound },
];

const maxScale = 1.14;

// Touch events stay targeted at the original button during a swipe.
// Match the live pointer coordinate against the actual item centers.
function itemAt(bar: HTMLElement, x: number) {
  const buttons = bar.querySelectorAll<HTMLButtonElement>(".gdock-item");
  if (!buttons.length || x < buttons[0].getBoundingClientRect().left) return null;
  let index = 0;
  let distance = Infinity;
  buttons.forEach((button, i) => {
    const rect = button.getBoundingClientRect();
    const gap = Math.abs(x - (rect.left + rect.width / 2));
    if (gap < distance) {
      distance = gap;
      index = i;
    }
  });
  return { index, button: buttons[index] };
}

export function MagnifyingDock({ expanded, onSelect }: {
  expanded: Section | null;
  onSelect: (key: Section, button: HTMLButtonElement) => void;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const [focus, setFocus] = useState<number | null>(null);
  const nearest = hover ?? focus;
  const down = useRef(false);
  const choseOnRelease = useRef(false);

  return (
    <nav
      className="gdock"
      aria-label="Kicooper 工具栏"
      /* Capture runs before the buttons stop propagation to the draggable dock. */
      onPointerDownCapture={event => {
        down.current = true;
        // A swipe may never generate a click, so reset on the next gesture.
        choseOnRelease.current = false;
        setHover(itemAt(event.currentTarget, event.clientX)?.index ?? null);
      }}
      onPointerMoveCapture={event => {
        if (event.pointerType === "mouse" || down.current) {
          setHover(itemAt(event.currentTarget, event.clientX)?.index ?? null);
        }
      }}
      onPointerUpCapture={event => {
        if (down.current && event.pointerType !== "mouse") {
          const target = itemAt(event.currentTarget, event.clientX);
          if (target) {
            choseOnRelease.current = true;
            onSelect(DOCK[target.index].key, target.button);
          }
        }
        down.current = false;
        if (event.pointerType !== "mouse") setHover(null);
      }}
      onPointerCancelCapture={() => { down.current = false; setHover(null); }}
      onPointerLeave={() => { if (!down.current) setHover(null); }}
    >
      <span className="dock-grip">
        {expanded ? <GripVertical size={17} /> : <img src={brandLogo} alt="KiCooper" draggable={false} />}
      </span>
      {DOCK.map(({ key, label, Icon }, i) => {
        const distance = nearest === null ? Infinity : Math.abs(i - nearest);
        // A raised cosine eases magnification over the two neighboring buttons.
        const weight = distance > 2 ? 0 : (1 + Math.cos(Math.PI * distance / 3)) / 2;
        const scale = 1 + (maxScale - 1) * weight;
        return (
          <button
            key={key}
            className="gdock-item"
            aria-label={label}
            aria-keyshortcuts={"Meta+" + (i + 1) + " Control+" + (i + 1)}
            aria-current={expanded === key ? "true" : undefined}
            aria-expanded={expanded === key}
            aria-controls={expanded === key ? "dock-panel" : undefined}
            data-active={expanded === key}
            onFocus={(e) => { if (e.currentTarget.matches(":focus-visible")) setFocus(i); }}
            onBlur={() => setFocus(null)}
            onClick={(e) => {
              // Suppress the synthesized click after a swipe but allow keyboard activation.
              if (choseOnRelease.current && e.detail !== 0) return;
              onSelect(key, e.currentTarget);
            }}
            onPointerDown={(e) => e.stopPropagation()}
          >
            {expanded === key && <motion.span className="dock-selection" layoutId="dock-selection"
              transition={{ type: "spring", stiffness: 520, damping: 37 }} />}
            <span
              className="gdock-glyph"
              style={{ transform: `translateY(${-2 * weight}px) scale(${scale})` }}
            >
              <Icon size={18} strokeWidth={1.9} aria-hidden="true" />
            </span>
            <span className="dock-label">{label}</span>
          </button>
        );
      })}
    </nav>
  );
}
