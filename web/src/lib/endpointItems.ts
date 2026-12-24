// Pure helpers behind the endpoint form: the explicit item list (`{instance}` / `{script}`) and
// the flat key an alias row selects its target by (`method:<instance>:<method>` /
// `script:<slug>`).
import type { PackAliasTarget, PackEndpointItem } from "@/api";

export type ItemKind = "instance" | "script";

function itemSlug(item: PackEndpointItem, kind: ItemKind): string | null {
  if (kind === "instance") return "instance" in item ? item.instance : null;
  return "script" in item ? item.script : null;
}

export function hasItem(items: PackEndpointItem[], kind: ItemKind, slug: string): boolean {
  return items.some((it) => itemSlug(it, kind) === slug);
}

/** Adds or removes one item, keeping every other item in its order. */
export function toggleItem(items: PackEndpointItem[], kind: ItemKind, slug: string, on: boolean): PackEndpointItem[] {
  const rest = items.filter((it) => itemSlug(it, kind) !== slug);
  if (!on) return rest;
  return [...rest, kind === "instance" ? { instance: slug } : { script: slug }];
}

export function aliasKey(t: PackAliasTarget): string {
  return "method" in t ? `method:${t.method.instance}:${t.method.method}` : `script:${t.script}`;
}

export function aliasTarget(key: string): PackAliasTarget | null {
  const [kind, a, b] = key.split(":");
  if (kind === "method" && a && b) return { method: { instance: a, method: b } };
  if (kind === "script" && a && b === undefined) return { script: a };
  return null;
}
