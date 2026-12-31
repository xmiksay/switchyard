// The pure half of an agent's memory (#65): the format rules mirrored for inline hints only (the
// server decides — `agent::memory::{valid_file, parse}`), the merge markers a conflict leaves, who
// wrote what, and the agent form's limits.
import { ApiError, errorMessages } from "@/api";
import type { AgentSpec, MemoryBy, MemoryChangeKind } from "@/api";
import type { Tone } from "./tone";

/** `agent::memory::{DEFAULT_MAX_FILES, DEFAULT_MAX_BYTES}`: what an agent without `memory` gets. */
export const MEMORY_DEFAULTS = { max_files: 10, max_bytes: 131_072 } as const;
/** `agent::memory::MAX_H1_CHARS`. */
export const MAX_H1_CHARS = 150;
/** The line a merge opens its stored half with (`agent::memory::CONFLICT_OPEN`). */
export const CONFLICT_OPEN = "<<<<<<< stored";

const FILE_SLUG = /^[a-z0-9][a-z0-9_-]{0,63}$/;

/** Why a memory's name would be refused (`bad_slug`), or null. */
export function fileError(slug: string): string | null {
  if (slug === "") return "a name is required";
  return FILE_SLUG.test(slug) ? null : "lowercase letters, digits, '-' and '_', at most 64, starting with a letter or digit";
}

/** Line 1 without its `\r`. */
function firstLine(content: string): string {
  const line = content.split("\n", 1)[0] ?? "";
  return line.endsWith("\r") ? line.slice(0, -1) : line;
}

/** The brief (line 1's `# …`, trimmed), or null when line 1 is no `# ` heading. */
export function h1Of(content: string): string | null {
  const line = firstLine(content);
  return line.startsWith("# ") ? line.slice(2).trim() : null;
}

/** Why the content would be refused (`bad_h1`, `not_text`), or null. */
export function contentError(content: string): string | null {
  if (content.includes("\0")) return "a memory is text without NUL bytes";
  const h1 = h1Of(content);
  // eslint-disable-next-line no-control-regex
  if (!h1 || [...h1].length > MAX_H1_CHARS || /[\u0000-\u001f\u007f-\u009f]/.test(h1)) {
    return `line 1 must be '# <brief>': a non-empty brief of at most ${MAX_H1_CHARS} characters`;
  }
  return null;
}

/** The body still holds a merge's opening marker. */
export function hasConflictMarkers(content: string): boolean {
  return content.split("\n").some((l) => l.startsWith(CONFLICT_OPEN));
}

/** A line of a merged memory: outside a conflict, a marker, or one of its two halves. */
export type ConflictPart = "plain" | "marker" | "stored" | "incoming";

export interface ConflictLine {
  text: string;
  part: ConflictPart;
}

/** `content`'s lines, each with the part of a merge it is in — `<<<<<<< stored` opens the stored
 * half, `=======` switches to the run's, `>>>>>>> run …` closes it. */
export function conflictLines(content: string): ConflictLine[] {
  let part: ConflictPart = "plain";
  return content.split("\n").map((text) => {
    if (text.startsWith(CONFLICT_OPEN)) {
      part = "stored";
      return { text, part: "marker" };
    }
    if (part === "stored" && text === "=======") {
      part = "incoming";
      return { text, part: "marker" };
    }
    if (part === "incoming" && text.startsWith(">>>>>>> ")) {
      part = "plain";
      return { text, part: "marker" };
    }
    return { text, part };
  });
}

export const CHANGE_KIND_TONES: Record<MemoryChangeKind, Tone> = {
  create: "ok",
  update: "read",
  delete: "denied",
  conflict: "error",
};

/** Who wrote it: "you", a person's short id, or a run's (linked by the caller). */
export function byLabel(by: MemoryBy, me: string | undefined): string {
  if (by.kind === "run") return `run ${by.run_id.slice(0, 8)}`;
  if (!by.user_id) return "a person";
  return by.user_id === me ? "you" : by.user_id.slice(0, 8);
}

/** A person's id as a list shows it. */
export function userLabel(id: string, me: string | undefined): string {
  return id === me ? "you" : id.slice(0, 8);
}

/** A write refused because the file changed since it was read: the version stored now (`null`:
 * deleted meanwhile). `undefined`: not such a refusal. */
export function staleVersion(e: unknown): number | null | undefined {
  if (!(e instanceof ApiError) || e.status !== 409) return undefined;
  const body = e.body as { error?: unknown; current_version?: unknown } | null;
  if (body?.error !== "memory_conflict") return undefined;
  return typeof body.current_version === "number" ? body.current_version : null;
}

/** A refused write's messages: a `422`'s reason in words (`{error: <reason>, message}`). */
export function writeErrors(e: unknown): string[] {
  if (e instanceof ApiError && e.status === 422) {
    const body = e.body as { message?: unknown } | null;
    if (typeof body?.message === "string") return [body.message];
  }
  return errorMessages(e);
}

/** A number field's value (`v-model.number` leaves an emptied one `""`), or undefined. */
function numberOf(v: number | string | undefined): number | undefined {
  if (v === undefined || v === "") return undefined;
  const n = Number(v);
  return Number.isFinite(n) ? n : undefined;
}

/** The agent form's `memory`: a field left empty or at its default is left out, and so is
 * `memory` when nothing is left — an old version's hash holds. */
export function memoryLimitsOf(maxFiles: number | string | undefined, maxBytes: number | string | undefined): AgentSpec["memory"] {
  const files = numberOf(maxFiles);
  const bytes = numberOf(maxBytes);
  const out: NonNullable<AgentSpec["memory"]> = {};
  if (files !== undefined && files !== MEMORY_DEFAULTS.max_files) out.max_files = files;
  if (bytes !== undefined && bytes !== MEMORY_DEFAULTS.max_bytes) out.max_bytes = bytes;
  return Object.keys(out).length > 0 ? out : undefined;
}
