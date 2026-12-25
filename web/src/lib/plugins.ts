// Presentation and form logic for plugins (roadmap Fáze 5). The server decides everything; these
// keep the screens honest: a token value is write-only (only `has_value` is ever shown), an
// install needs a preview of exactly the input it sends, and a 409 names its collisions.
import type {
  ChangeEntry,
  PluginApplyBody,
  PluginApplyReport,
  PluginConfigView,
  PluginConflict,
  PluginSummary,
  Verify,
} from "@/api";
import { ApiError } from "@/api";
import type { Tone } from "./tone";

export interface Badge {
  label: string;
  tone: Tone;
}

/** The status labels of a plugin card. */
export function pluginBadges(p: PluginSummary): Badge[] {
  const out: Badge[] = [];
  if (!p.installed) {
    out.push({ label: "not installed", tone: "neutral" });
  } else {
    const newer = p.available_version && p.available_version !== p.installed.version;
    out.push({
      label: newer ? `v${p.installed.version} (available v${p.available_version})` : `v${p.installed.version}`,
      tone: newer ? "partial" : "ok",
    });
    if (p.installed.status === "uninstalling") out.push({ label: "uninstall pending", tone: "error" });
    if (!p.available_version) out.push({ label: "not in the catalog", tone: "denied" });
  }
  if (p.pending_changes > 0) out.push({ label: `pending approval ${p.pending_changes}`, tone: "write" });
  if (p.missing_config.length > 0) out.push({ label: "configuration missing", tone: "partial" });
  return out;
}

/** The install form: parameters by key, and the token values typed this time (never loaded). */
export interface PluginForm {
  params: Record<string, string>;
  secrets: Record<string, { value: string; expires_at: string }>;
}

/** An empty form for `config`: parameters prefilled with the value in use, tokens always blank. */
export function emptyForm(config: PluginConfigView[]): PluginForm {
  const form: PluginForm = { params: {}, secrets: {} };
  for (const c of config) {
    if (c.kind === "base_url") form.params[c.key] = c.value ?? "";
    else form.secrets[c.key] = { value: "", expires_at: "" };
  }
  return form;
}

/** The apply body: only parameters that are set and token values that were typed. A blank token
 * keeps the stored one — the UI never had it. */
export function applyBody(form: PluginForm): PluginApplyBody {
  const params: Record<string, string> = {};
  for (const [k, v] of Object.entries(form.params)) {
    if (v.trim()) params[k] = v.trim();
  }
  const secrets: NonNullable<PluginApplyBody["secrets"]> = {};
  for (const [k, s] of Object.entries(form.secrets)) {
    if (s.value) secrets[k] = { value: s.value, expires_at: s.expires_at.trim() || null };
  }
  return { params, secrets };
}

/** What a preview was made for; installing is allowed only for that very input. */
export function previewKey(slug: string, body: PluginApplyBody): string {
  return JSON.stringify([slug, body]);
}

export function canConfirm(
  preview: { key: string; report: PluginApplyReport | null; conflicts: PluginConflict[] } | null,
  key: string,
): boolean {
  return !!preview && preview.key === key && !!preview.report && preview.conflicts.length === 0;
}

/** The collisions a `409 plugin_conflict` names; empty for any other error. */
export function conflictsOf(e: unknown): PluginConflict[] {
  if (!(e instanceof ApiError) || e.status !== 409) return [];
  const body = e.body as { error?: string; conflicts?: PluginConflict[] } | null;
  return body?.error === "plugin_conflict" && Array.isArray(body.conflicts) ? body.conflicts : [];
}

/** The rows of a report worth reading first: what changes before what stays. */
export function sortedChanges(report: PluginApplyReport): PluginApplyReport["objects"] {
  const rank = { created: 0, updated: 1, deleted: 2, unchanged: 3 } as const;
  return [...report.objects, ...report.hooks].sort((a, b) => rank[a.change] - rank[b.change]);
}

/** The approval screen's label of an entry from a plugin. */
export function pluginLabel(e: Pick<ChangeEntry, "plugin">): string | null {
  return e.plugin ? `from plugin ${e.plugin.slug} ${e.plugin.version}` : null;
}

/** A preset copied into a hook's `verify` (a deep copy: editing the form never edits the list). */
export function fromPreset(preset: Verify): Verify {
  return JSON.parse(JSON.stringify(preset)) as Verify;
}

/** A fresh hook secret, generated in the browser: 32 random bytes as hex. */
export function generateSecret(bytes = 32): string {
  const buf = new Uint8Array(bytes);
  crypto.getRandomValues(buf);
  return Array.from(buf, (b) => b.toString(16).padStart(2, "0")).join("");
}
