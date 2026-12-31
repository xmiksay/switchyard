// Presentation helpers for the State page (#81). The server enforces every right itself; hiding a
// control is a convenience, never a control.
import { ApiError } from "@/api";
import type { MeView, StateAddr, StateEntry, StatePartitionView } from "@/api";
import { parse } from "yaml";
import { hasUnsafeInteger, integerBeyond64, prettyJsonSource } from "./rawJson";
import { formatStructured, parseStructured, structuredError } from "./structured";

/** The server's TTL ceiling (`script::state::MAX_TTL_MS`, 100 years). */
export const MAX_TTL_MS = 100 * 365 * 24 * 60 * 60 * 1000;

export const TTL_UNITS = [
  { unit: "s", label: "seconds", ms: 1_000 },
  { unit: "min", label: "minutes", ms: 60_000 },
  { unit: "h", label: "hours", ms: 3_600_000 },
  { unit: "d", label: "days", ms: 86_400_000 },
] as const;
export type TtlUnit = (typeof TTL_UNITS)[number]["unit"];

/** A TTL typed as an amount of a unit: the milliseconds, or why it is not one. */
export function ttlMs(amount: string, unit: TtlUnit): { ms: number } | { error: string } {
  const n = Number(amount.trim());
  const per = TTL_UNITS.find((u) => u.unit === unit)?.ms ?? 1_000;
  if (amount.trim() === "" || !Number.isFinite(n) || n <= 0) return { error: "TTL must be a positive number" };
  const ms = Math.round(n * per);
  if (ms < 1) return { error: "TTL must be at least 1 millisecond" };
  if (ms > MAX_TTL_MS) return { error: "TTL must be at most 100 years" };
  return { ms };
}

/** Who drafted a layer: "you", a shortened user id, or nobody known. */
function authorLabel(me: MeView | null, author: string | undefined): string {
  if (!author) return "";
  return me && author === me.id ? " · by you" : ` · by ${author.slice(0, 8)}`;
}

/** How a partition reads in the picker: a draft layer by the object it drafts and its author. */
export function partitionLabel(p: StatePartitionView, me: MeView | null): string {
  switch (p.kind) {
    case "space":
      return "space";
    case "personal":
      return "personal (yours)";
    case "draft":
      return `draft · ${p.object_kind ?? "object"} ${p.slug ?? p.version_id ?? ""}${authorLabel(me, p.author)}`;
  }
}

/** The entry page of an address (a path, so a table row can open it like a link). */
export function entryRoute(a: StateAddr): string {
  return `/state/entry?${new URLSearchParams({ partition: a.partition, namespace: a.namespace, key: a.key }).toString()}`;
}

/** A write refused because the entry moved since it was loaded (`expected_version`). */
export function isStale(e: unknown): boolean {
  return e instanceof ApiError && e.status === 409;
}

export const STALE_MESSAGE = "This entry changed meanwhile (a script or another person wrote it). Reload it and apply your change again.";

/** A route query value as one string ("" when missing). */
export function queryString(v: unknown): string {
  const first = Array.isArray(v) ? v[0] : v;
  return typeof first === "string" ? first : "";
}

/** A TTL as a form holds it: no expiry, or an amount of a unit from now. */
export interface TtlChoice {
  expires: boolean;
  amount: string;
  unit: TtlUnit;
}

export const noTtl = (): TtlChoice => ({ expires: false, amount: "1", unit: "h" });

/** The form of an entry's current expiry: what remains of it in the largest unit that holds it
 * closely (within 2 %), so applying it unchanged keeps the expiry roughly where it is — never 0. */
export function ttlFromExpiry(expiresAt: string | null, now: number): TtlChoice {
  if (expiresAt === null) return noTtl();
  const left = Math.max(1_000, Date.parse(expiresAt) - now);
  const units = [...TTL_UNITS].reverse();
  const fit =
    units.find((u) => left >= u.ms && Math.abs(Math.round(left / u.ms) * u.ms - left) <= left * 0.02) ?? TTL_UNITS[0];
  return { expires: true, amount: String(Math.max(1, Math.round(left / fit.ms))), unit: fit.unit };
}

export const sameTtl = (a: TtlChoice, b: TtlChoice): boolean =>
  a.expires === b.expires && (!a.expires || (a.amount.trim() === b.amount.trim() && a.unit === b.unit));

/** A partition named by an entry (`space`, `personal`, `draft:<version id>`) as the page shows it. */
export function partitionName(partition: string): string {
  if (partition === "personal") return "personal (yours)";
  return partition.startsWith("draft:") ? `draft layer · ${partition.slice(6, 14)}` : partition;
}

/** A refusal because the entry, or its whole draft layer (decided meanwhile), is gone. */
export function isGone(e: unknown): boolean {
  return e instanceof ApiError && e.status === 404;
}

/** The `ttl_ms` a choice sends (`null`: no expiry), or why it cannot. */
export function choiceTtl(c: TtlChoice): { ttl: number | null } | { error: string } {
  if (!c.expires) return { ttl: null };
  const r = ttlMs(c.amount, c.unit);
  return "error" in r ? r : { ttl: r.ms };
}

/** The listing's sort fields (`docs/lists.md`); `namespace` (then key) ascending is the default. */
export const STATE_SORTS = ["namespace", "key", "updated_at", "expires_at", "version"] as const;
export type StateSort = (typeof STATE_SORTS)[number];

/** The sort a route query asks for — `sort` and `order`, a malformed value read as the default —
 * and the parameters it sends (defaults left out). */
export function sortFromQuery(query: Record<string, unknown>): { sort: StateSort; order: "asc" | "desc"; params: Record<string, string> } {
  const raw = queryString(query.sort);
  const sort = (STATE_SORTS as readonly string[]).includes(raw) ? (raw as StateSort) : "namespace";
  const order = queryString(query.order) === "desc" ? "desc" : "asc";
  const params: Record<string, string> = {};
  if (sort !== "namespace") params.sort = sort;
  if (order === "desc") params.order = "desc";
  return { sort, order, params };
}

/** A value entry's value as exact JSON text when a JS number would round it (an integer beyond
 * 2^53), else null: the value reads and edits as usual. */
export function exactValueText(e: StateEntry): string | null {
  return e.value_json !== undefined && hasUnsafeInteger(e.value_json) ? prettyJsonSource(e.value_json) : null;
}

/** The text a value editor starts from: the exact JSON where it must be, else the usual format. */
export function valueEditText(e: StateEntry): string {
  return exactValueText(e) ?? formatStructured(e.value ?? null);
}

/** Whether a parsed YAML value (integers as bigint) holds one a JS number would round. */
function hasUnsafeBigInt(v: unknown): boolean {
  if (typeof v === "bigint") return !Number.isSafeInteger(Number(v));
  if (Array.isArray(v)) return v.some(hasUnsafeBigInt);
  return typeof v === "object" && v !== null && Object.values(v).some(hasUnsafeBigInt);
}

/** What a value editor sends: JSON text verbatim (nothing rounded), YAML as its parsed value. An
 * integer the server cannot keep exact (outside i64..=u64), or one YAML would round (beyond 2^53),
 * is refused rather than silently changed. */
export function valueContent(text: string): { value_json: string } | { value: unknown } | { error: string } {
  const parsed = parseStructured(text);
  if ("error" in parsed) return { error: structuredError("value", parsed.error) };
  try {
    JSON.parse(text);
  } catch {
    // Valid YAML (parsed above), so this parse succeeds; it only re-reads integers exactly.
    if (hasUnsafeBigInt(parse(text, { schema: "core", intAsBigInt: true })))
      return { error: "value: an integer beyond 2^53 would be rounded in YAML; enter the value as JSON" };
    return { value: parsed.value };
  }
  const beyond = integerBeyond64(text);
  if (beyond !== undefined)
    return { error: `value: ${beyond} is outside the 64-bit integer range and would not be stored exactly` };
  return { value_json: text.trim() };
}
