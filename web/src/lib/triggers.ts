// Presentation helpers for hooks and schedules (roadmap Fáze 3). They mirror the server's rules
// (`model::trigger::Verify::normalize`, `authz::can_manage_trigger`) so a form can warn early;
// the server enforces every one of them itself.
import type { DeliveryStatus, FiringStatus, MeView, TriggerHead, Verify } from "@/api";
import type { Tone } from "./tone";

/** Triggers belong to the space and are `admin`'s alone. */
export function canManageTrigger(me: MeView | null): boolean {
  return me?.roles.includes("admin") ?? false;
}

/** One word for a trigger's state, as its list shows it: `broken`, `enabled` or `disabled`. */
/** The `state` facet of hooks and schedules (`triggerState`). */
export const TRIGGER_STATES = ["enabled", "disabled", "broken"] as const;

export function triggerState(t: Pick<TriggerHead, "broken" | "enabled">): string {
  return t.broken ? "broken" : t.enabled ? "enabled" : "disabled";
}

/** The headers that authenticate a delivery — never kept, never shown to a script. */
export function secretHeaders(v: Verify): string[] {
  return [v.header.trim().toLowerCase()];
}

/** What the form would be refused for, before it is sent. */
export function verifyProblems(v: Verify): string[] {
  const problems: string[] = [];
  const secret = secretHeaders(v);
  if (!secret[0]) problems.push("the signature or token header is required");
  const kept = [...v.headers, v.delivery_header ?? "", v.type_header ?? ""]
    .map((h) => h.trim().toLowerCase())
    .filter((h) => h.length > 0);
  for (const h of kept) {
    if (secret.includes(h)) problems.push(`header "${h}" authenticates the delivery and may not be kept`);
  }
  if (v.preset === "hmac" && v.timestamp) {
    const ts = v.timestamp;
    if (!(ts.window_secs >= 1 && ts.window_secs <= 3600)) {
      problems.push("the timestamp window must be between 1 and 3600 seconds");
    }
    const rest = ts.signed.split("{timestamp}").join("").split("{body}").join("");
    if (rest.includes("{") || rest.includes("}")) {
      problems.push("the signed string may only use {timestamp} and {body}");
    }
    if (!ts.signed.includes("{body}")) problems.push("the signed string must contain {body}");
    if (!ts.header.trim()) problems.push("the timestamp header is required");
  }
  if (v.type_pointer && !v.type_pointer.startsWith("/")) {
    problems.push("the type pointer must be a JSON pointer starting with /");
  }
  return problems;
}

/** A human line for what the sender signs (or sends). */
export function signedPreview(v: Verify): string {
  if (v.preset === "token") return `header ${v.header || "?"}: ${v.prefix}<secret>, compared in constant time`;
  const signed = v.timestamp
    ? v.timestamp.signed.split("{timestamp}").join("<timestamp>").split("{body}").join("<raw body>")
    : "<raw body>";
  return `${v.header || "?"}: ${v.prefix}${v.encoding}(hmac-${v.algorithm}(secret, ${signed}))`;
}

export function defaultVerify(preset: Verify["preset"]): Verify {
  if (preset === "token") return { preset: "token", header: "x-gitlab-token", prefix: "", headers: [] };
  return {
    preset: "hmac",
    header: "x-hub-signature-256",
    algorithm: "sha256",
    encoding: "hex",
    prefix: "sha256=",
    timestamp: null,
    delivery_header: "x-github-delivery",
    type_header: "x-github-event",
    headers: [],
  };
}

/** A five-field cron expression, at a glance (the server parses it for real). */
export function cronShapeProblem(expr: string): string | null {
  const fields = expr.trim().split(/\s+/).filter((f) => f.length > 0);
  if (expr.trim().startsWith("@")) return null;
  return fields.length === 5 ? null : `a cron expression has 5 fields, this one has ${fields.length}`;
}

/** The browser's IANA zone — a new schedule's default. */
export function browserZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

export function deliveryTone(status: DeliveryStatus): Tone {
  switch (status) {
    case "succeeded":
      return "ok";
    case "failed":
      return "error";
    case "refused":
      return "denied";
    case "pending":
    case "running":
      return "neutral";
  }
}

export function firingTone(status: FiringStatus): Tone {
  switch (status) {
    case "started":
    case "manual":
      return "ok";
    case "skipped":
      return "partial";
    case "missed":
      return "timeout";
    case "refused":
      return "denied";
  }
}
