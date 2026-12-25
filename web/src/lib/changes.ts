// Presentation helpers for the approval screen.
import type { ChangeEntry } from "@/api";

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
  }
}

/** Approving this kind lets a program run on the server (Fáze 4) — the approval screen says so. */
export function runsOnServer(kind: ChangeEntry["kind"]): boolean {
  return kind === "command";
}
