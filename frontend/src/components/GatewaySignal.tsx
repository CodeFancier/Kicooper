import { useEffect, useRef } from "react";
import { useReducedMotion } from "framer-motion";

// Two ribbons converge as the gateway comes online. All coordinates use the
// same drawing space so the joins stay aligned as the window changes size.
function paint(ctx: CanvasRenderingContext2D, phase: number, amplitude: number) {
  ctx.clearRect(0, 0, 440, 166);
  const sway = Math.sin(phase) * 14;
  const rise = Math.cos(phase * .73) * 16;
  for (let band = 0; band < 2; band++) {
    const flow = ctx.createLinearGradient(0, 0, 440, 0);
    flow.addColorStop(0, "#94cb5400");
    flow.addColorStop(.28, band ? "#76bf6a77" : "#a1ed41aa");
    flow.addColorStop(.55, band ? "#3c9c63" : "#9ee521");
    flow.addColorStop(.82, band ? "#68c444" : "#b0f137");
    flow.addColorStop(1, band ? "#82d337" : "#67aa20");
    ctx.strokeStyle = flow;
    const direction = band ? -1 : 1;
    for (let i = 0; i < 48; i++) {
      const strand = i / 47;
      const y = (value: number) => 83 + amplitude * direction * value;
      ctx.lineWidth = i % 8 === 0 ? 1.45 : .85;
      ctx.globalAlpha = .32 + .48 * strand;
      ctx.beginPath();
      ctx.moveTo(0, y(22 - strand * 66));
      ctx.bezierCurveTo(82, y(110 - strand * 65), 96 + sway, y(-90 + 88 * strand),
        194, y(-10 + strand * 31));
      ctx.bezierCurveTo(290 + rise, y(94 - strand * 45 + sway), 293 + 105 * strand,
        y(-156 + strand * 112 + rise), 444, y(-33 + strand * 102 + sway));
      ctx.stroke();
    }
  }
}

export function GatewaySignal({ active, busy }: { active: boolean; busy: boolean }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const reduced = useReducedMotion();
  const phase = useRef(0);
  const strength = useRef(active ? 1 : .42);

  useEffect(() => {
    const element = canvas.current;
    const ctx = element?.getContext("2d");
    if (!ctx || !element) return;
    ctx.setTransform(2, 0, 0, 2, 0, 0);
    const target = active ? 1 : .42;
    let frame: number;
    let lastTime = 0;
    function tick(now: number) {
      const dt = Math.min(64, now - lastTime);
      if (dt >= 32 || !lastTime) {
        lastTime = now;
        phase.current += dt * (busy ? .0015 : .00065);
        strength.current += (target - strength.current) * (1 - Math.exp(-dt / 130));
        paint(ctx!, phase.current, strength.current);
      }
      if (active || Math.abs(strength.current - target) > .001) frame = requestAnimationFrame(tick);
    }
    if (reduced) {
      strength.current = target;
      paint(ctx, 0, target);
      return;
    }
    const observer = new IntersectionObserver(([entry]) => {
      cancelAnimationFrame(frame);
      if (entry.isIntersecting) frame = requestAnimationFrame(tick);
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
    };
  }, [active, busy, reduced]);

  return <canvas className="gateway-signal" aria-hidden="true" ref={canvas} width="880" height="332" />;
}
