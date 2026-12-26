// `runner.image` (Fáze 9, Rozhodnutí 9) — a mirror of `model::runner::check_image` and the image
// rules of `command::check` / `agent::check`, so a problem shows while typing. The server is the
// authority: it checks again on every write, approval and start.
import type { ScopeKind } from "@/api";

const COMP = "[a-z0-9]+(?:(?:[._]|__|-+)[a-z0-9]+)*";
const HOST = "[a-zA-Z0-9](?:[a-zA-Z0-9-]*[a-zA-Z0-9])?(?:\\.[a-zA-Z0-9](?:[a-zA-Z0-9-]*[a-zA-Z0-9])?)*(?::[0-9]+)?";
const IMAGE = new RegExp(
  `^(?:${HOST}/)?${COMP}(?:/${COMP})*(?::[A-Za-z0-9_][A-Za-z0-9_.-]{0,127})?` +
    "(?:@[A-Za-z][A-Za-z0-9]*(?:[-_+.][A-Za-z][A-Za-z0-9]*)*:[0-9a-fA-F]{32,})?$",
);

/** A runner selector from the form's fields: an empty image is none. */
export function runnerOf(labels: string, image: string): { labels: string[]; image?: string } {
  const list = labels
    .split(",")
    .map((l) => l.trim())
    .filter(Boolean);
  const img = image.trim();
  return img ? { labels: list, image: img } : { labels: list };
}

/** Every problem the server would refuse the selector's image for (none without an image). */
export function imageProblems(runner: { labels: string[]; image?: string }, scope: ScopeKind): string[] {
  const image = runner.image;
  if (!image) return [];
  const problems: string[] = [];
  if (image.length > 512 || !IMAGE.test(image)) problems.push(`image ${image} is not an image reference`);
  if (runner.labels.length) problems.push("runner labels must be empty with an image (the k8s pool has no labels)");
  if (scope !== "space") problems.push("an image runs on the space's k8s pool only: not on a personal definition");
  return problems;
}
