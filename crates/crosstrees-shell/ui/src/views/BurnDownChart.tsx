// Burn-down chart (ADR 0012): a dependency-free SVG step chart of remaining
// estimated hours over time. Honest by construction: every point comes from
// persisted state; unestimated orders are named, not guessed.
import type { BurnDown } from "../api";

export default function BurnDownChart({ burn }: { burn: BurnDown }) {
  const W = 480;
  const H = 120;
  const PAD = 6;
  const pts = burn.points;
  const maxH = Math.max(...pts.map((p) => p.remaining_hours), 1);
  const x = (i: number) =>
    PAD + (pts.length === 1 ? W / 2 - PAD : (i * (W - 2 * PAD)) / (pts.length - 1));
  const y = (h: number) => H - PAD - (h / maxH) * (H - 2 * PAD);
  // Step-after polyline: value holds until the next event moves it.
  const path = pts
    .map((p, i) => `${i === 0 ? "M" : "L"} ${x(i).toFixed(1)} ${y(p.remaining_hours).toFixed(1)}`)
    .join(" ");
  const first = pts[0];
  const last = pts[pts.length - 1];
  return (
    <div className="burn-down" data-testid="burn-down">
      <svg width={W} height={H} role="img" aria-label="Burn-down chart">
        <line x1={PAD} y1={H - PAD} x2={W - PAD} y2={H - PAD} stroke="#999" strokeWidth="1" />
        <path d={path} fill="none" stroke="#2a7" strokeWidth="2" />
      </svg>
      <p>
        burn-down: {first.remaining_hours.toFixed(1)}h → {last.remaining_hours.toFixed(1)}h
        remaining of {burn.total_hours.toFixed(1)}h estimated ({burn.done_hours.toFixed(1)}h
        burned){" "}
        {burn.unestimated_open > 0
          ? `· ${burn.unestimated_open} unestimated open order(s) not charted`
          : ""}
      </p>
    </div>
  );
}