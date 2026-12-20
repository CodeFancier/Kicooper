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

/* ══ dock, distance based magnification ═══════════════════
   Scale falls off with distance from the cursor rather than
   applying only to the hovered item, which is what stops it
   reading as a row of buttons that happen to grow. */

export function MagnifyingDock({
  expanded, onSelect,
  /* what the glyph under the cursor grows to */
  magnify = 1.14,
  /* how many neighbours either side feel it. This is the knob
     that decides whether the dock reads as a row of buttons
     that happen to grow or as a sheet being pushed up from
     underneath — at 0 it is the former, and no amount of
     magnification rescues it. */
  spread = 2,
  /* how far the nearest glyph rises out of the bar */
  lift = 2,
}: {
  expanded: Section | null;
  onSelect: (key: Section, button: HTMLButtonElement) => void;
  magnify?: number;
  spread?: number;
  lift?: number;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const [focus, setFocus] = useState<number | null>(null);
  const nearest = hover ?? focus;

  /* ── THE BAR READS THE POINTER, THE ITEMS DO NOT ─────────
     Each item used to carry its own onMouseEnter, which fails
     on a touch screen twice over. A mouse event is the smaller
     half of it — the real problem is that a touch is captured
     to whatever it started on, so sliding a finger along the
     dock keeps sending every event to the first icon you
     landed on and nothing else ever learns the finger arrived.

     One handler on the bar, and the index comes from where the
     pointer is: the nearest item centre to the pointer's x.
     Measured rather than derived from the index, because the
     items are not all the same width once one of them is
     magnified — the geometry moves as you sweep, which is
     exactly what makes a dock a dock, and an arithmetic guess
     would lag it. */
  const bar = useRef<HTMLElement | null>(null);
  const down = useRef(false);
  /* set when a finger has already chosen on lift, so the click
     the browser sends afterwards — aimed at whichever item the
     touch STARTED on, which is not the one it ended over — does
     not undo the choice. A mouse never sets it. */
  const chose = useRef(false);

  const at = (clientX: number) => {
    const items = bar.current?.querySelectorAll(".gdock-item");
    if (!items?.length || clientX < items[0].getBoundingClientRect().left) return null;
    let best = 0;
    let gap = Infinity;
    items.forEach((el, i) => {
      const b = el.getBoundingClientRect();
      const d = Math.abs(clientX - (b.left + b.width / 2));
      if (d < gap) { gap = d; best = i; }
    });
    return best;
  };

  /* Crossing onto a glyph, not hovering one: a sound on hover
     fires on every pixel of a sweep. Quiet, floored, and
     pitched by position so running along the dock is a scale. */
  const to = (i: number | null) => {
    setHover(i);
  };

  const track = (e: React.PointerEvent) => {
    /* a mouse magnifies on hover, the way it always did; a
       finger has to be down, or the bar would answer a scroll
       passing over it */
    if (e.pointerType !== "mouse" && !down.current) return;
    to(at(e.clientX));
  };

  return (
    <nav
      className="gdock"
      aria-label="Kicooper 工具栏"
      ref={bar}
      /* ── CAPTURE PHASE, and no pointer capture ───────────
         Two different things with confusingly similar names.

         The phase is capture because each item stops
         pointerdown propagating — it has to, or the wall card
         behind it treats a press on the dock as a press on the
         card. Bubbling handlers here never ran: measured, the
         magnification sat on item 0 through a full sweep.
         Capture runs top-down, before the child can stop it.

         What this does NOT do is call setPointerCapture. The
         touch is already captured to the item it began on
         whether we ask or not, and those events reach here
         with their real coordinates, which is all this needs.
         Capturing on the bar as well would retarget the click
         and take it from the item — breaking the mouse to fix
         the finger. */
      onPointerDownCapture={(e) => {
        down.current = true;
        /* ── disarmed HERE, not by the click ────────────────
           `chose` used to be cleared by the click it was meant
           to swallow, which assumes a click always follows a
           touch. It does not: a finger that lands on one item
           and lifts over another is a drag, and a browser is
           entitled to send no click at all. Measured — the flag
           stayed armed and ate the next real mouse click, so
           the dock ignored the first thing you pressed after
           any touch sweep. Cleared at the start of the next
           gesture instead, which is true whatever the browser
           decided to do with the last one. */
        chose.current = false;
        to(at(e.clientX));
      }}
      onPointerMoveCapture={track}
      /* ── and the touch has to CHOOSE something ────────────
         With the bar holding the capture the button underneath
         never gets its click, so the lift is where a finger
         picks: whichever item it came to rest over. A mouse is
         untouched by this — it still clicks the button. */
      onPointerUpCapture={(e) => {
        if (down.current && e.pointerType !== "mouse") {
          const i = at(e.clientX);
          if (i !== null) {
            chose.current = true;
            const button = bar.current?.querySelectorAll<HTMLButtonElement>(".gdock-item")[i];
            if (button) {
              onSelect(DOCK[i].key, button);
            }
          }
        }
        down.current = false;
        if (e.pointerType !== "mouse") to(null);
      }}
      onPointerCancelCapture={() => { down.current = false; to(null); }}
      onPointerLeave={() => { if (!down.current) to(null); }}
    >
      <span className="dock-grip">
        {expanded ? <GripVertical size={17} /> : <img src={brandLogo} alt="KiCooper" draggable={false} />}
      </span>
      {DOCK.map(({ key, label, Icon }, i) => {
        const d = nearest === null ? 99 : Math.abs(i - nearest);
        /* A raised cosine over the reach, rather than the three
           hand-picked steps this used to carry. Those could not
           be made adjustable without also picking every
           intermediate value by hand, and a curve is what the
           effect was always imitating: 1 under the cursor,
           easing to 0 at the edge of the reach, and flat zero
           past it. */
        const f =
          d > spread ? 0 : (1 + Math.cos((Math.PI * d) / (spread + 1))) / 2;
        const scale = 1 + (magnify - 1) * f;
        return (
          <button
            key={key}
            className="gdock-item"
            aria-label={label}
            aria-keyshortcuts={"Meta+" + (i + 1) + " Control+" + (i + 1)}
            aria-current={expanded === key ? "true" : undefined}
            aria-expanded={expanded === key}
            aria-controls={expanded === key ? "dock-panel" : undefined}
            data-near={d <= 1 ? d : undefined}
            data-active={expanded === key}
            /* Crossing onto a glyph, not hovering one: a sound
               on hover fires on every pixel of a mouse sweep.
               Quiet, floored, and pitched by position so
               running along the dock is a scale. */
            onFocus={(e) => { if (e.currentTarget.matches(":focus-visible")) setFocus(i); }}
            onBlur={() => setFocus(null)}
            onClick={(e) => {
              /* the lift already chose — see `chose` */
              if (chose.current && e.detail !== 0) return;
              onSelect(key, e.currentTarget);
            }}
            onPointerDown={(e) => e.stopPropagation()}
          >
            {expanded === key && <motion.span className="dock-selection" layoutId="dock-selection"
              transition={{ type: "spring", stiffness: 520, damping: 37 }} />}
            <span
              className="gdock-glyph"
              style={{ transform: `translateY(${-lift * f}px) scale(${scale})` }}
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
