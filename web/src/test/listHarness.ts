// A `useListFilter` list over an in-memory server, mounted under a router at `/list` — the
// filter bar's and `ListFilters`' tests share it.
import { flushPromises, mount, type DOMWrapper } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { vi } from "vitest";
import { defineComponent, h } from "vue";
import { tagsApi } from "@/api";
import type { FacetRead, ListParams, Page, ReadOpts, Tag } from "@/api";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { enumFacet } from "@/lib/facets";
import ListFilters from "@/components/filters/ListFilters.vue";

export interface Row {
  slug: string;
  kind: string;
  tags: string[];
}

export const TAGS: Tag[] = [
  { slug: "crm", name: "CRM", description: "", color: "#000000" },
  { slug: "mail", name: "Mail", description: "", color: null },
];

export type Read = (params: ListParams, opts: ReadOpts) => Promise<Page<Row>>;

/** A server over `rows`: tag (any/all), kind and q, then the window. */
export function server(rows: Row[]): Read {
  return async (p) => {
    const tags = ([] as string[]).concat(p.tag ?? []);
    const kinds = ([] as string[]).concat(p.kind ?? []);
    const hit = rows.filter(
      (r) =>
        (!tags.length || (p.tag_mode === "all" ? tags.every((t) => r.tags.includes(t)) : tags.some((t) => r.tags.includes(t)))) &&
        (!kinds.length || kinds.includes(r.kind)) &&
        (!p.q || r.slug.includes(p.q as string)),
    );
    const offset = Number(p.offset ?? 0);
    const limit = Number(p.limit ?? 50);
    return { items: hit.slice(offset, offset + limit), total: hit.length, offset, limit };
  };
}

/** The list's facets: `tag`, `kind` (`x`|`y`) and, with `facetRead`, the open facet `model`. */
function harness(read: Read, prefix?: string, facetRead?: FacetRead) {
  return defineComponent({
    setup() {
      const model = { key: "model", label: "model", open: true };
      const { filter, rows } = useListFilter(read, {
        facets: [useTagFacet<Row>(), enumFacet<Row>("kind", "kind", ["x", "y"]), ...(facetRead ? [model] : [])],
        prefix,
        facetRead,
      });
      return () =>
        h(
          ListFilters,
          { filter: filter.value },
          {
            default: () => h("ul", rows.value.map((r) => h("li", { class: "row" }, r.slug))),
            empty: () => h("p", { class: "empty" }, "no rows at all"),
          },
        );
    },
  });
}

export async function mountWith(read: Read, url = "/list", prefix?: string, facetRead?: FacetRead) {
  vi.spyOn(tagsApi, "list").mockResolvedValue(TAGS);
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/list", component: harness(read, prefix, facetRead) }] });
  await router.push(url);
  // Attached, so focusing the box (a token opened for editing) fires its events.
  const wrapper = mount({ template: "<RouterView />" }, { global: { plugins: [createPinia(), router] }, attachTo: document.body });
  await flushPromises();
  return { wrapper, router };
}

export type Mounted = Awaited<ReturnType<typeof mountWith>>["wrapper"];

export const shown = (w: Mounted) => w.findAll("li.row").map((l) => l.text());
export const button = (w: Mounted, text: string) => w.findAll("button").find((b) => b.text() === text)!;
export const box = (w: Mounted) => w.find("input[role=combobox]");
/** An element's text with its parts (spans) apart, as they read on screen. */
export const words = (el: Pick<DOMWrapper<Element>, "findAll">) => el.findAll("span").map((s) => s.text()).join(" ");
export const options = (w: Mounted) => w.findAll("[role=option]").map(words);
export const tokens = (w: Mounted) => w.findAll(".token-edit").map(words);

/** Types `text` into the bar as one input event. */
export async function type(w: Mounted, text: string): Promise<void> {
  await box(w).trigger("focus");
  await box(w).setValue(text);
}

export async function key(w: Mounted, k: string): Promise<void> {
  await box(w).trigger("keydown", { key: k });
  await flushPromises();
}
