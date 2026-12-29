// Pure helpers behind the endpoint and script forms: the explicit item list (`{instance}` /
// `{script}` / `{endpoint}`), the flat key an alias row selects its target by
// (`method:<instance>:<method>` / `script:<slug>` / `endpoint_tool:<endpoint>:<tool>`), and which
// endpoints an object may reach (2d: its own scope, and a personal one also the space).
import type { Access, PackAliasTarget, PackEndpointItem, ScopeKind } from "@/api";
import { declaredAccess } from "@/lib/tone";

export type ItemKind = "instance" | "script" | "endpoint" | "command";

function itemSlug(item: PackEndpointItem, kind: ItemKind): string | null {
  if (kind === "instance") return "instance" in item ? item.instance : null;
  if (kind === "endpoint") return "endpoint" in item ? item.endpoint : null;
  if (kind === "command") return "command" in item ? item.command : null;
  return "script" in item ? item.script : null;
}

export function hasItem(items: PackEndpointItem[], kind: ItemKind, slug: string): boolean {
  return items.some((it) => itemSlug(it, kind) === slug);
}

function makeItem(kind: ItemKind, slug: string): PackEndpointItem {
  if (kind === "instance") return { instance: slug };
  if (kind === "endpoint") return { endpoint: slug };
  if (kind === "command") return { command: slug };
  return { script: slug };
}

/** Adds or removes one item, keeping every other item in its order. */
export function toggleItem(items: PackEndpointItem[], kind: ItemKind, slug: string, on: boolean): PackEndpointItem[] {
  const rest = items.filter((it) => itemSlug(it, kind) !== slug);
  if (!on) return rest;
  return [...rest, makeItem(kind, slug)];
}

/** The endpoints an object in `scope` may nest or call: its own scope's, and from a personal
 * scope the space's too — never itself. */
export function reachableEndpoints<T extends { slug: string; scope: ScopeKind }>(
  all: T[],
  scope: ScopeKind,
  self?: string,
): T[] {
  return all.filter((e) => e.slug !== self && (e.scope === scope || (scope === "personal" && e.scope === "space")));
}

export function aliasKey(t: PackAliasTarget): string {
  if ("method" in t) return `method:${t.method.instance}:${t.method.method}`;
  if ("endpoint_tool" in t) return `endpoint_tool:${t.endpoint_tool.endpoint}:${t.endpoint_tool.tool}`;
  if ("command" in t) return `command:${t.command}`;
  return `script:${t.script}`;
}

export function aliasTarget(key: string): PackAliasTarget | null {
  const [kind, a, b, ...rest] = key.split(":");
  if (rest.length > 0) return null;
  if (kind === "method" && a && b) return { method: { instance: a, method: b } };
  if (kind === "endpoint_tool" && a && b) return { endpoint_tool: { endpoint: a, tool: b } };
  if (kind === "script" && a && b === undefined) return { script: a };
  if (kind === "command" && a && b === undefined) return { command: a };
  return null;
}

/**
 * The listed scripts and commands declared above a `read` ceiling (#52), as the save would refuse
 * them. An instance's write methods are filtered instead, and a nested endpoint keeps its own
 * ceiling, so neither is named. A slug missing from `defs` is not judged here.
 */
export function itemsAboveCeiling(
  items: PackEndpointItem[],
  ceiling: Access,
  defs: { scripts: { slug: string; access?: Access }[]; commands: { slug: string; access?: Access }[] },
): string[] {
  if (ceiling === "write") return [];
  const above = (kind: "script" | "command", list: { slug: string; access?: Access }[]) =>
    list.filter((d) => declaredAccess(d) === "write" && hasItem(items, kind, d.slug)).map((d) => `${kind} ${d.slug}`);
  return [...above("script", defs.scripts), ...above("command", defs.commands)];
}
