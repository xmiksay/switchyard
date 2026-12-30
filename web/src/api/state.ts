// `/api/state` (#81) — mirrors `src/server/api/script_state*.rs`. Script state per partition
// (`space`, the caller's own `personal`, a pending version's `draft:<id>` layer — its author's and
// `admin`'s only): a listing never
// carries a value, an entry read carries one only in mode `value` — a `hash` entry is replaced or
// deleted, never shown. An entry is named by query parameters (free text, never path segments).
import { api } from "./client";
import type { ReadOpts } from "./client";
import { readPage } from "./pages";
import type { ListParams, Page } from "./pages";
import type { ObjectKind } from "./changes";

export type StateMode = "value" | "hash";
export type PartitionKind = "space" | "personal" | "draft";

export interface StatePartitionView {
  /** What `partition=` names: `space`, `personal` or `draft:<version id>`. */
  partition: string;
  kind: PartitionKind;
  /** The live keys it holds itself (a draft layer: not those it reads through). */
  keys: number;
  /** The caller may change it (presentation only: the server decides). */
  writable: boolean;
  version_id?: string;
  object_kind?: ObjectKind;
  slug?: string;
  author?: string;
}

export interface StatePartitions {
  /** `SY_STATE_MAX_KEYS`: the most keys one partition holds. */
  max_keys: number;
  partitions: StatePartitionView[];
}

export interface StateKeyView {
  namespace: string;
  key: string;
  mode: StateMode;
  version: number;
  expires_at: string | null;
  updated_at: string;
  /** In a draft layer: the space's entry, read through. */
  inherited: boolean;
}

export interface StateEntry extends StateKeyView {
  partition: string;
  /** The caller may change it (presentation only: the server decides). */
  writable: boolean;
  /** Only in mode `value` (a JSON `null` is a value); a `hash` entry never has one. */
  value?: unknown;
}

export interface StateAddr {
  partition: string;
  namespace: string;
  key: string;
}

/** `PUT`'s body: exactly one of `value` / `hash`. `ttl_ms` absent keeps the expiry, `null` drops it;
 * `expected_version` is the version the editor loaded (`0`: only if absent). */
export type StateSetBody = ({ value: unknown } | { hash: string }) & {
  ttl_ms?: number | null;
  expected_version?: number;
};

export function entryPath(a: StateAddr): string {
  const sp = new URLSearchParams({ partition: a.partition, namespace: a.namespace, key: a.key });
  return `/api/state/entry?${sp.toString()}`;
}

export const stateApi = {
  partitions: (opts?: ReadOpts): Promise<StatePartitions> => api.get("/api/state/partitions", opts),
  page: (partition: string, params: ListParams, opts?: ReadOpts): Promise<Page<StateKeyView>> =>
    readPage<StateKeyView>("/api/state", { ...params, partition }, opts),
  get: (a: StateAddr, opts?: ReadOpts): Promise<StateEntry> => api.get(entryPath(a), opts),
  set: (a: StateAddr, body: StateSetBody): Promise<StateEntry> => api.put(entryPath(a), body),
  /** `PATCH`: `ttl_ms` is required (`null`: no expiry), so it is always sent. */
  retime: (a: StateAddr, ttl_ms: number | null, expected_version?: number): Promise<StateEntry> =>
    api.patch(entryPath(a), { ttl_ms, expected_version }),
  /** `DELETE`: `expected_version` (a query parameter) makes it a compare-and-delete. */
  remove: (a: StateAddr, expected_version?: number): Promise<void> =>
    api.delete(expected_version === undefined ? entryPath(a) : `${entryPath(a)}&expected_version=${expected_version}`),
};
