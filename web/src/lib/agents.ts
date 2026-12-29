// The agent forms' helpers (Fáze 7). Structured fields parse with `parseJsonField` (lib/structured).
import type { AgentSpec } from "@/api";

/** The runtimes an agent may name, value → label. The server's `agent::check` accepts only
 * `claude_code`, which is also what an absent `runtime` means. */
export const AGENT_RUNTIMES: readonly { value: string; label: string }[] = [{ value: "claude_code", label: "Claude Code" }];
export const DEFAULT_RUNTIME = "claude_code";

/** A runtime's label; an unknown one as its own value. */
export function runtimeLabel(runtime: string | undefined): string {
  const value = runtime ?? DEFAULT_RUNTIME;
  return AGENT_RUNTIMES.find((r) => r.value === value)?.label ?? value;
}

/** A new agent's starting point: valid once a model and runner labels are filled in. */
export function blankAgent(): AgentSpec {
  return {
    runtime: DEFAULT_RUNTIME,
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
