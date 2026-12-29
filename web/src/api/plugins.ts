// `/api/plugins*` — mirrors `src/server/api/plugins{,_views}.rs` (roadmap Fáze 5). A token config
// is write-only: its value goes out in an apply body and only `has_value` ever comes back.
import { api } from "./client";
import type { ReadOpts } from "./client";
import type { ObjectKind } from "./changes";
import type { Verify } from "./triggers";

export type PluginStatus = "installed" | "uninstalling";
export type PluginChange = "created" | "updated" | "unchanged" | "deleted";

export interface PluginSummary {
  slug: string;
  description: string;
  /** `null` when the plugin is no longer in the binary. */
  available_version: string | null;
  installed: { version: string; status: PluginStatus; updated_at: string } | null;
  pending_changes: number;
  missing_config: string[];
  /** Tag slugs (#53), keyed by the plugin's name; `[]` unless installed. */
  tags: string[];
}

export interface PluginConfigView {
  key: string;
  kind: "token" | "base_url";
  description: string | null;
  has_value?: boolean;
  default?: string;
  value?: string;
}

export interface PluginObjectView {
  kind: ObjectKind;
  slug: string;
  state: "live" | "pending" | "deleting";
}

export interface PluginHookView {
  slug: string;
  url: string;
  enabled: boolean;
  has_secret: boolean;
  script: string | null;
}

export interface PluginDetail extends PluginSummary {
  setup: string;
  manifest: string;
  config: PluginConfigView[];
  objects: PluginObjectView[];
  hooks: PluginHookView[];
}

export interface PluginObjectChange {
  kind: string;
  slug: string;
  change: PluginChange;
}

export interface PluginApplyReport {
  plugin: string;
  version: string;
  dry_run: boolean;
  objects: PluginObjectChange[];
  hooks: PluginObjectChange[];
  missing: string[];
}

export interface PluginUninstallReport {
  plugin: string;
  objects: PluginObjectChange[];
  hooks: PluginObjectChange[];
  removed: boolean;
}

export interface PluginConflict {
  kind: string;
  slug: string;
  owner: string;
}

export interface PluginApplyBody {
  params?: Record<string, string>;
  secrets?: Record<string, { value: string; expires_at?: string | null }>;
}

export interface PluginPreset {
  plugin: string;
  name: string;
  verify: Verify;
}

const enc = encodeURIComponent;

export const pluginsApi = {
  list: (opts?: ReadOpts): Promise<PluginSummary[]> => api.get("/api/plugins", opts),
  get: (slug: string): Promise<PluginDetail> => api.get(`/api/plugins/${enc(slug)}`),
  presets: (): Promise<PluginPreset[]> => api.get("/api/plugins/presets"),
  apply: (slug: string, body: PluginApplyBody, dryRun: boolean): Promise<PluginApplyReport> =>
    api.post(`/api/plugins/${enc(slug)}/apply?dry_run=${dryRun}`, body),
  uninstall: (slug: string): Promise<PluginUninstallReport> => api.delete(`/api/plugins/${enc(slug)}`),
};
