// The grilling coverage checklist: the nine dimensions every project
// description must confirm, recorded by the coordinator (record_coverage)
// as the conversation settles each one. Quiet by design — a collapsed
// count that opens into the list — so the operator watches the interview
// fill in without competing with the conversation itself.
import { useEffect, useState } from "react";
import { fetchSetupCoverage, type SetupCoverageRow } from "../api";

/** The canonical dimensions, in the order the grilling works through them. */
const DIMENSIONS: Array<[string, string]> = [
  ["purpose", "Purpose & success criteria"],
  ["users", "Users"],
  ["capabilities", "Capabilities"],
  ["domain_data", "Domain & data"],
  ["integrations", "Integrations"],
  ["platform_constraints", "Platform & constraints"],
  ["non_functional", "Non-functional requirements"],
  ["risks", "Risks"],
  ["out_of_scope", "Out of scope"],
];

const ICONS: Record<string, string> = {
  covered: "✓",
  skipped: "–",
  open: "○",
};

export default function CoverageChecklist({ refreshKey }: { refreshKey: number }) {
  const [rows, setRows] = useState<SetupCoverageRow[]>([]);

  useEffect(() => {
    let alive = true;
    void fetchSetupCoverage().then((r) => {
      if (alive) setRows(r);
    });
    return () => {
      alive = false;
    };
  }, [refreshKey]);

  const byDim = new Map(rows.map((r) => [r.dimension, r]));
  const settled = DIMENSIONS.filter(([dim]) => {
    const row = byDim.get(dim);
    return row !== undefined && row.status !== "open";
  }).length;

  return (
    <details className="coverage-checklist" data-testid="coverage-checklist">
      <summary data-testid="coverage-summary">
        Grilling coverage — {settled}/{DIMENSIONS.length}
      </summary>
      <ul>
        {DIMENSIONS.map(([dim, label]) => {
          const row = byDim.get(dim);
          const status = row?.status ?? "open";
          return (
            <li
              key={dim}
              data-testid={`coverage-${dim}`}
              data-status={status}
              title={row?.summary !== undefined && row.summary !== "" ? row.summary : undefined}
            >
              <span className="coverage-icon" aria-hidden="true">
                {ICONS[status] ?? "○"}
              </span>
              {label}
              {row !== undefined && row.summary !== "" ? (
                <span className="coverage-note"> — {row.summary}</span>
              ) : null}
            </li>
          );
        })}
      </ul>
    </details>
  );
}