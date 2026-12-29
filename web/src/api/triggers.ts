// Hooks and schedules (roadmap Fáze 3) — mirrors `src/server/api/{hooks,hook_deliveries,replay,
// schedules}.rs`. A hook's secret is write-only: it goes out in a body and never comes back.
import { api } from "./client";
import type { ReadOpts } from "./client";
import type { RunOutcome, RunStatus } from "./types_runs";
import type { ScriptTestResult } from "./types_runs_tokens";

export type HmacAlgorithm = "sha256" | "sha512";
export type SignatureEncoding = "hex" | "base64";

export interface TimestampSpec {
  header: string;
  window_secs: number;
  /** The signed string, e.g. `v0:{timestamp}:{body}` — only `{timestamp}` and `{body}`. */
  signed: string;
}

/** A verified URL handshake answered with the challenge (Slack's `url_verification`). */
export interface Challenge {
  type: string;
  type_pointer?: string;
  pointer: string;
}

interface VerifyCommon {
  delivery_header?: string | null;
  type_header?: string | null;
  type_pointer?: string | null;
  /** Extra headers kept with a delivery (never the signature or token header). */
  headers: string[];
  challenge?: Challenge | null;
}

export interface HmacVerify extends VerifyCommon {
  preset: "hmac";
  header: string;
  algorithm: HmacAlgorithm;
  encoding: SignatureEncoding;
  prefix: string;
  timestamp?: TimestampSpec | null;
}

export interface TokenVerify extends VerifyCommon {
  preset: "token";
  header: string;
  prefix: string;
}

export type Verify = HmacVerify | TokenVerify;

export interface HookLimits {
  max_payload_bytes: number;
  max_concurrent: number;
  max_pending: number;
  max_attempts: number;
}

/** What every trigger view shares. */
export interface TriggerHead {
  slug: string;
  description: string | null;
  script: string | null;
  enabled: boolean;
  /** Why it may not fire; empty when it may. */
  problems: string[];
  broken: boolean;
  /** Tag slugs (#53). */
  tags: string[];
  created_at: string;
  updated_at: string;
}

export interface HookView extends TriggerHead {
  verify: Verify;
  limits: HookLimits;
  has_secret: boolean;
  url: string;
}

export interface HookWrite {
  slug?: string;
  description: string | null;
  script: string | null;
  verify: Verify;
  limits: HookLimits;
  enabled: boolean;
  /** Write-only; omitted keeps the stored one. */
  secret?: string;
}

export type DeliveryStatus = "pending" | "running" | "succeeded" | "failed" | "refused";

export interface DeliveryView {
  id: string;
  delivery_id: string;
  event_type: string | null;
  received_at: string;
  status: DeliveryStatus;
  attempts: number;
  next_attempt_at: string | null;
  run_id: string | null;
  /** The started run's state; null without a run. */
  run_status: RunStatus | null;
  /** The started run's outcome; null without a run or until it finished. */
  run_outcome: RunOutcome | null;
  error: string | null;
  finished_at: string | null;
  headers?: Record<string, string>;
  body?: unknown;
}

export interface ReplayRequest {
  delivery?: string;
  payload?: { headers: Record<string, string>; body: unknown };
  include_raw?: boolean;
}

export interface ScheduleView extends TriggerHead {
  args: Record<string, unknown>;
  cron: string;
  timezone: string;
  next_run_at: string | null;
}

export interface ScheduleWrite {
  slug?: string;
  description: string | null;
  script: string | null;
  args: Record<string, unknown>;
  cron: string;
  timezone: string;
  enabled: boolean;
}

export type FiringStatus = "started" | "skipped" | "missed" | "refused" | "manual";

export interface FiringView {
  id: string;
  scheduled_for: string;
  fired_at: string;
  status: FiringStatus;
  run_id: string | null;
  /** The started run's state; null without a run. */
  run_status: RunStatus | null;
  /** The started run's outcome; null without a run or until it finished. */
  run_outcome: RunOutcome | null;
  error: string | null;
}

const enc = encodeURIComponent;

export const hooksApi = {
  list: (opts?: ReadOpts): Promise<HookView[]> => api.get("/api/hooks", opts),
  get: (slug: string): Promise<HookView> => api.get(`/api/hooks/${enc(slug)}`),
  create: (body: HookWrite): Promise<HookView> => api.post("/api/hooks", body),
  update: (slug: string, body: HookWrite): Promise<HookView> => api.put(`/api/hooks/${enc(slug)}`, body),
  remove: (slug: string): Promise<void> => api.delete(`/api/hooks/${enc(slug)}`),
  setSecret: (slug: string, secret: string): Promise<void> =>
    api.put(`/api/hooks/${enc(slug)}/secret`, { secret }),
  deliveries: (slug: string): Promise<DeliveryView[]> => api.get(`/api/hooks/${enc(slug)}/deliveries`),
  delivery: (slug: string, id: string): Promise<DeliveryView> =>
    api.get(`/api/hooks/${enc(slug)}/deliveries/${enc(id)}`),
  redeliver: (slug: string, id: string): Promise<void> =>
    api.post(`/api/hooks/${enc(slug)}/deliveries/${enc(id)}/redeliver`),
  replay: (slug: string, body: ReplayRequest): Promise<ScriptTestResult> =>
    api.post(`/api/hooks/${enc(slug)}/replay`, body),
};

export const schedulesApi = {
  list: (opts?: ReadOpts): Promise<ScheduleView[]> => api.get("/api/schedules", opts),
  get: (slug: string): Promise<ScheduleView> => api.get(`/api/schedules/${enc(slug)}`),
  create: (body: ScheduleWrite): Promise<ScheduleView> => api.post("/api/schedules", body),
  update: (slug: string, body: ScheduleWrite): Promise<ScheduleView> =>
    api.put(`/api/schedules/${enc(slug)}`, body),
  remove: (slug: string): Promise<void> => api.delete(`/api/schedules/${enc(slug)}`),
  firings: (slug: string): Promise<FiringView[]> => api.get(`/api/schedules/${enc(slug)}/firings`),
  runNow: (slug: string): Promise<{ firing_id: string; run_id: string }> =>
    api.post(`/api/schedules/${enc(slug)}/run`),
  preview: (cron: string, tz: string): Promise<string[]> =>
    api.get(`/api/schedules/preview?cron=${enc(cron)}&tz=${enc(tz)}`),
};
