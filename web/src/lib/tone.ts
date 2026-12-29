// Maps domain values to the fixed status palette declared in `style.css`'s `@theme` block, so
// "what color means what" lives in exactly one place instead of being re-decided per component.
import type { Access, RunOutcome, RunStatus } from "@/api";

export type Tone = "read" | "write" | "ok" | "partial" | "error" | "denied" | "budget" | "timeout" | "neutral";

export function accessTone(access: Access): Tone {
  return access === "write" ? "write" : "read";
}

/** A script's or command's declared access: the wire omits it unless it is `read` (#52). */
export function declaredAccess(def: { access?: Access }): Access {
  return def.access === "read" ? "read" : "write";
}

/** An upstream HTTP status: below 400 is fine, no response is neutral. */
export function httpStatusTone(code: number | null): Tone {
  if (code === null) return "neutral";
  return code < 400 ? "ok" : "error";
}

/** A run's tone: its outcome once it has one, else its lifecycle state. */
export function runTone(status: RunStatus, outcome: RunOutcome | null): Tone {
  if (outcome) return runOutcomeTone(outcome);
  switch (status) {
    case "succeeded":
      return "ok";
    case "failed":
      return "error";
    case "timed_out":
      return "timeout";
    case "cancelled":
    case "interrupted":
    case "expired":
      return "denied";
    case "queued":
    case "dispatched":
    case "running":
      return "neutral";
  }
}

/** Whether a run in `status` may still change. */
export function runIsLive(status: RunStatus): boolean {
  return status === "queued" || status === "dispatched" || status === "running";
}

export function runOutcomeTone(outcome: RunOutcome): Tone {
  switch (outcome) {
    case "ok":
      return "ok";
    case "partial":
      return "partial";
    case "error":
      return "error";
    case "denied":
      return "denied";
    case "budget_exceeded":
      return "budget";
    case "timeout":
      return "timeout";
  }
}

export function boolTone(value: boolean, whenTrue: Tone = "ok", whenFalse: Tone = "error"): Tone {
  return value ? whenTrue : whenFalse;
}

export type TokenState = "live" | "expired" | "revoked";

/** Revocation always wins even past expiry — it's the more deliberate of the two facts. */
export function tokenState(revokedAt: string | null, expiresAt: string | null): TokenState {
  if (revokedAt) return "revoked";
  if (expiresAt !== null && new Date(expiresAt).getTime() <= Date.now()) return "expired";
  return "live";
}

export function tokenStateTone(state: TokenState): Tone {
  return state === "live" ? "ok" : state === "expired" ? "timeout" : "error";
}

const CLASSES: Record<Tone, string> = {
  read: "text-read border-read/40 bg-read/10",
  write: "text-write border-write/40 bg-write/10",
  ok: "text-ok border-ok/40 bg-ok/10",
  partial: "text-partial border-partial/40 bg-partial/10",
  error: "text-error border-error/40 bg-error/10",
  denied: "text-denied border-denied/40 bg-denied/10",
  budget: "text-budget border-budget/40 bg-budget/10",
  timeout: "text-timeout border-timeout/40 bg-timeout/10",
  neutral: "text-ink-dim border-border-strong bg-white/5",
};

export function toneClasses(tone: Tone): string {
  return CLASSES[tone];
}
