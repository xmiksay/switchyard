// What a run's `exec` says about where it ran (Fáze 6, 9): the runner, and the k8s Job when the
// runner was the k8s pool.

/** `runner name`, or `k8s pool · Job sy-…`; `null` when no runner took it. */
export function runnerLine(exec: Record<string, unknown> | null): string | null {
  const runner = exec?.runner as { name?: unknown; job?: unknown } | undefined;
  if (!runner || typeof runner.name !== "string") return null;
  if (typeof runner.job === "string") return `k8s pool · Job ${runner.job}`;
  return runner.name;
}

/** A run's `exec` split for display (#50): its long text fields as text, the rest as data. */
export interface ExecParts {
  stdout: string | null;
  stderr: string | null;
  /** An agent's final text: its JSON when it parses as an object or array, else the text. */
  agentText: { json: unknown } | { text: string } | null;
  rest: Record<string, unknown>;
}

export function splitExec(exec: Record<string, unknown>): ExecParts {
  const { stdout, stderr, ...rest } = exec;
  let agentText: ExecParts["agentText"] = null;
  const agent = rest.agent;
  if (agent && typeof agent === "object" && !Array.isArray(agent)) {
    const { text, ...agentRest } = agent as Record<string, unknown>;
    if (typeof text === "string" && text.length > 0) {
      agentText = asJson(text) ?? { text };
      rest.agent = agentRest;
    }
  }
  return { stdout: nonEmpty(stdout), stderr: nonEmpty(stderr), agentText, rest };
}

function nonEmpty(v: unknown): string | null {
  return typeof v === "string" && v.length > 0 ? v : null;
}

function asJson(text: string): { json: unknown } | null {
  const t = text.trim();
  if (!t.startsWith("{") && !t.startsWith("[")) return null;
  try {
    return { json: JSON.parse(t) };
  } catch {
    return null;
  }
}
