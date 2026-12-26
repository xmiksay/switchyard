// The agent and command forms' JSON fields (Fáze 7): an output schema, setup steps, subagents and
// skill files are edited as JSON text; these parse them back with a message per field instead of
// sending something the server would only refuse. The server is the authority.
import type { AgentSpec } from "@/api";

/** `text` as JSON of the wanted shape, or the problem. A `schema` is a JSON Schema: an object or a
 * boolean (`true` accepts anything, `false` nothing). */
export function parseJsonField<T>(
  label: string,
  text: string,
  shape: "object" | "array" | "schema",
): { value: T } | { error: string } {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch (e) {
    return { error: `${label}: not valid JSON (${e instanceof Error ? e.message : "parse error"})` };
  }
  const isObject = typeof value === "object" && value !== null && !Array.isArray(value);
  const ok = shape === "array" ? Array.isArray(value) : isObject || (shape === "schema" && typeof value === "boolean");
  const wanted = shape === "schema" ? "object or boolean" : shape;
  return ok ? { value: value as T } : { error: `${label}: must be a JSON ${wanted}` };
}

/** A new agent's starting point: valid once a model and runner labels are filled in. */
export function blankAgent(): AgentSpec {
  return {
    model: "",
    max_budget_usd: 1,
    prompt_template: "",
    params: [],
    output_schema: { type: "object" },
    endpoints: [],
    skills: [],
    subagents: {},
    allowed_tools: [],
    disallowed_tools: [],
    permission_mode: "default",
    setup: [],
    runner: { labels: [] },
    max_duration_ms: 600000,
    queue_ttl_ms: 300000,
  };
}

/** `{{name}}` placeholders of a prompt template that name no param. */
export function unknownPlaceholders(template: string, params: string[]): string[] {
  const out: string[] = [];
  for (const m of template.matchAll(/\{\{\s*([^}]*?)\s*\}\}/g)) {
    const name = m[1] ?? "";
    if (!params.includes(name) && !out.includes(name)) out.push(name);
  }
  return out;
}

/** The cost of a run as the UI shows it. */
export function formatCost(usd: unknown): string {
  return typeof usd === "number" ? `$${usd.toFixed(4)}` : "—";
}
