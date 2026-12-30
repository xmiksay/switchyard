// Presentation helpers for the approval screen.
import type { Access, ChangeEntry, ChangeSetView } from "@/api";
import { declaredAccess } from "@/lib/tone";
import type { FacetDef } from "@/lib/listFilter";

/** The entries with a change of their own, and the ones only re-pinned by the cascade (T14). */
export function splitEntries(entries: ChangeEntry[]): { changed: ChangeEntry[]; repinned: ChangeEntry[] } {
  return {
    changed: entries.filter((e) => e.change !== "repinned"),
    repinned: entries.filter((e) => e.change === "repinned"),
  };
}

/** Which tools an endpoint gains and loses. */
export function toolsDelta(before: string[] | null, after: string[]): { added: string[]; removed: string[] } {
  const was = new Set(before ?? []);
  const now = new Set(after);
  return {
    added: after.filter((t) => !was.has(t)),
    removed: (before ?? []).filter((t) => !now.has(t)),
  };
}

/** The UI route of a space object, if it has one. */
export function objectRoute(kind: ChangeEntry["kind"], slug: string): string {
  const s = encodeURIComponent(slug);
  switch (kind) {
    case "service":
      return `/services/${s}`;
    case "script":
      return `/scripts/${s}`;
    case "endpoint":
      return `/endpoints/${s}`;
    case "instance":
      return `/instances/${s}/edit`;
    case "authorization":
      return `/authorizations/${s}/edit`;
    case "external_app":
      return `/external-apps/${s}/edit`;
    case "command":
      return `/commands/${s}`;
    case "skill":
      return `/skills/${s}/edit`;
    case "agent":
      return `/agents/${s}`;
  }
}

/**
 * Approving a command lets a shell script run on runners (Fáze 6) — the approval screen says so,
 * naming the labels, or the image of its k8s Job (Fáze 9: approving it is consenting to the image).
 * An agent says so only for its k8s image: its runner labels are no new consent.
 * `null`: neither (or a deleted one).
 */
export function runnerLabel(e: Pick<ChangeEntry, "kind" | "pending">): string | null {
  if (e.kind !== "command" && e.kind !== "agent") return null;
  const runner = (e.pending as { runner?: { labels?: string[]; image?: string } } | null | undefined)?.runner;
  if (e.kind === "agent") return runner?.image ? `runs an agent in a k8s Job of image ${runner.image}` : null;
  if (runner?.image) return `runs a process in a k8s Job of image ${runner.image}`;
  const labels = runner?.labels;
  if (!labels) return null;
  return labels.length
    ? `runs a process on a runner with labels ${labels.join(", ")}`
    : "runs a process on any space runner";
}

/**
 * A script's or command's declared access as this version changes it (#52) — the approver vouches
 * for a `read` claim by reading the code. The pack shape omits `access` unless it is `read`, so a
 * flip shows in the raw diff only as one key appearing or vanishing. `from` is `null` for a new
 * object, which is worth naming only when it claims `read`. `null`: nothing to say.
 */
export function accessChange(
  e: Pick<ChangeEntry, "kind" | "approved" | "pending">,
): { from: Access | null; to: Access } | null {
  if ((e.kind !== "script" && e.kind !== "command") || !isObject(e.pending)) return null;
  const to = declaredAccess(e.pending);
  const from = isObject(e.approved) ? declaredAccess(e.approved) : null;
  if (from === null) return to === "read" ? { from, to } : null;
  return from === to ? null : { from, to };
}

function isObject(v: unknown): v is { access?: Access } {
  return typeof v === "object" && v !== null;
}

const uniq = (xs: readonly string[]): string[] => [...new Set(xs)];

/** The object kinds a change set may hold. */
export const OBJECT_KINDS: readonly ChangeEntry["kind"][] = [
  "service",
  "instance",
  "authorization",
  "external_app",
  "script",
  "command",
  "endpoint",
  "agent",
  "skill",
];

/**
 * The Changes list's facets (#53), over whole sets — the server matches a set when any of its
 * entries carries a value. `kind` and `change` are fixed; `author` (a user id; `authorLabel`
 * reads it: "you", a short id) and `plugin` are offered from the shown sets.
 */
export function changeSetFacets(authorLabel: (id: string) => string): FacetDef<ChangeSetView>[] {
  return [
    { key: "kind", label: "kind", options: () => OBJECT_KINDS },
    { key: "change", label: "change", options: () => ["created", "modified", "deleted", "repinned"] },
    {
      key: "author",
      label: "author",
      values: (s) => uniq(s.entries.map((e) => e.author ?? "none")),
      valueLabel: (a) => (a === "none" ? a : authorLabel(a)),
    },
    { key: "plugin", label: "plugin", values: (s) => uniq(s.entries.map((e) => e.plugin?.slug ?? "none")) },
  ];
}
