// A peer's advertised capabilities, as persisted JSON. Unparseable or empty
// advertises render as nothing — the row still shows status and load.
export interface NodeCaps {
  capabilities: string[];
  strengths: string[];
  models: string[];
  locality?: string | null;
}

export function parseCapabilities(json: string): NodeCaps | null {
  try {
    const parsed = JSON.parse(json) as Partial<NodeCaps>;
    if (typeof parsed !== "object" || parsed === null) return null;
    const caps: NodeCaps = {
      capabilities: parsed.capabilities ?? [],
      strengths: parsed.strengths ?? [],
      models: parsed.models ?? [],
      locality: parsed.locality ?? null,
    };
    const empty =
      caps.capabilities.length === 0 &&
      caps.strengths.length === 0 &&
      caps.models.length === 0 &&
      (caps.locality === null || caps.locality === undefined || caps.locality === "");
    return empty ? null : caps;
  } catch {
    return null;
  }
}