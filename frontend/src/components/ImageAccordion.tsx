// Adapted from Bencho's Image accordion (MIT).
import { useEffect, useRef, useState } from "react";
import { Buildings, Cloud, GithubLogo, GoogleLogo } from "@phosphor-icons/react";
import "./ImageAccordion.css";

export const sources = {
  "builder-id": { label: "AWS Builder ID", icon: Cloud },
  google: { label: "Google", icon: GoogleLogo },
  github: { label: "GitHub", icon: GithubLogo },
  idc: { label: "IAM Identity Center", icon: Buildings },
} as const;
export type Source = keyof typeof sources;

const providers = Object.keys(sources) as Source[];
const gap = 8;
const stiffness = 0.096;
const decay = 0.64;
const reducedMotion = typeof window !== "undefined" && window.matchMedia?.("(prefers-reduced-motion: reduce)");

// Use a 0–100 range so the absolute settling threshold is precise enough for flex weights.
function useSpring(target: number, instant: boolean) {
  const [value, setValue] = useState(target);
  const position = useRef(target);
  const velocity = useRef(0);

  useEffect(() => {
    function settle() {
      position.current = target;
      velocity.current = 0;
      setValue(target);
    }
    if (instant) {
      settle();
      return;
    }

    // Measure elapsed time in 60 Hz frames. Exponential damping accounts for dropped frames.
    let previous = 0;
    function tick(time: number) {
      const dt = previous ? Math.min(2.5, Math.max(0, (time - previous) / 16.67)) : 1;
      previous = time;
      velocity.current += (target - position.current) * stiffness * dt;
      velocity.current *= Math.pow(decay, dt);
      position.current += velocity.current * dt;
      if (Math.abs(target - position.current) < 0.02 && Math.abs(velocity.current) < 0.02) {
        settle();
        return;
      }
      setValue(position.current);
      frame = requestAnimationFrame(tick);
    }
    let frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [target, instant]);

  return value;
}

function ProviderButton({ source, distance, growth, activate, choose }: {
  source: Source;
  distance: number;
  growth: number;
  activate: (active: boolean) => void;
  choose: () => void;
}) {
  const { label, icon: Icon } = sources[source];
  // A Gaussian falloff gives adjacent providers a smaller share of the fixed row width.
  const target = Math.exp(-((distance / 0.665) ** 2)) * 100;
  const weight = useSpring(target, !!reducedMotion && reducedMotion.matches) / 100;
  return <button type="button" className="acc-cell" aria-label={label}
    data-open={distance === 0 || undefined}
    style={{ flexGrow: 1 + growth * weight, borderRadius: gap }}
    onClick={choose} onPointerEnter={() => activate(true)}
    onFocus={() => activate(true)} onBlur={() => activate(false)}>
    <span className="acc-face" aria-hidden="true">
      <Icon className="acc-icon" size={28} weight="regular"/>
      <span className="acc-name" lang="en">{label}</span>
    </span>
  </button>;
}

export function ImageAccordion({ onChoose, open = 50 }: {
  onChoose: (source: Source) => void;
  open?: number;
}) {
  const [active, setActive] = useState<number | null>(null);
  const growth = 0.4 + (Math.min(100, Math.max(0, open)) / 100) * 2.8;

  return <div className="acc" role="group" aria-label="选择账户类型" style={{ gap, borderRadius: gap }}
    onPointerOut={event => {
      // Ignore movement within the row and reset when the pointer leaves the window.
      const next = event.relatedTarget;
      if (!(next instanceof Node) || !event.currentTarget.contains(next)) setActive(null);
    }}
    onPointerCancel={() => setActive(null)}>
    {providers.map((source, i) => <ProviderButton key={source} source={source}
      distance={active === null ? Infinity : Math.abs(i - active)} growth={growth}
      activate={selected => setActive(selected ? i : null)} choose={() => onChoose(source)}/>)}
  </div>;
}
