// `/api/changes` and `/api/versions` — mirrors `src/server/api/changes.rs` (roadmap 2c). Deciding
// a change set happens only here, in a signed-in session; the set hash the screen showed travels
// with the decision so a set that moved meanwhile is refused (409).
import { api } from "./client";
import type { ReadOpts } from "./client";

export type ObjectKind =
  | "external_app"
  | "authorization"
  | "service"
  | "instance"
  | "skill"
  | "command"
  | "agent"
  | "script"
  | "endpoint";
export type ChangeKind = "created" | "modified" | "deleted" | "repinned";
export type Decision = "approve" | "reject" | "discard";

export interface ChangeEntry {
  kind: ObjectKind;
  slug: string;
  version_id: string;
  approved_version_id: string | null;
  hash: string;
  change: ChangeKind;
  author: string | null;
  updated_at: string;
  /** Detail only: the approved and the pending content (never a secret). */
  approved?: unknown;
  pending?: unknown;
  /** The plugin the version came from (Fáze 5). */
  plugin?: { slug: string; version: string } | null;
}

export interface ChangeSetView {
  set_hash: string;
  entries: ChangeEntry[];
}

export interface ToolsDiff {
  endpoint: string;
  /** `null` for a new endpoint. */
  before: string[] | null;
  after: string[];
  error: string | null;
}

export interface ChangeSetDetail extends ChangeSetView {
  tools: ToolsDiff[];
  /** Why the set does not materialize, if it does not. */
  error: string | null;
  four_eyes: boolean;
}

export interface VersionHistoryEntry {
  version_id: string;
  status: "pending" | "approved" | "superseded" | "rejected" | "discarded";
  deleted: boolean;
  hash: string;
  author: string | null;
  change_set_id: string | null;
  created_at: string;
  updated_at: string;
  content: unknown;
}

export const changesApi = {
  list: (opts?: ReadOpts): Promise<ChangeSetView[]> => api.get("/api/changes", opts),
  get: (versionId: string): Promise<ChangeSetDetail> =>
    api.get(`/api/changes/${encodeURIComponent(versionId)}`),
  decide: (versionId: string, decision: Decision, setHash: string): Promise<unknown> =>
    api.post(`/api/changes/${encodeURIComponent(versionId)}/${decision}`, { set_hash: setHash }),
  history: (kind: ObjectKind, slug: string): Promise<VersionHistoryEntry[]> =>
    api.get(`/api/versions/${kind}/${encodeURIComponent(slug)}`),
};
