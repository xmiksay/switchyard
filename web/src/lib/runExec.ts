// What a run's `exec` says about where it ran (Fáze 6, 9): the runner, and the k8s Job when the
// runner was the k8s pool.

/** `runner name`, or `k8s pool · Job sy-…`; `null` when no runner took it. */
export function runnerLine(exec: Record<string, unknown> | null): string | null {
  const runner = exec?.runner as { name?: unknown; job?: unknown } | undefined;
  if (!runner || typeof runner.name !== "string") return null;
  if (typeof runner.job === "string") return `k8s pool · Job ${runner.job}`;
  return runner.name;
}
