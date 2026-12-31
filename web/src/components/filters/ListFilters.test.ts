// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defineComponent, h } from "vue";
import { tagsApi } from "@/api";
import type { FacetRead, ListParams, Page, ReadOpts, Tag } from "@/api";
import { TYPING_DEBOUNCE_MS, useListFilter, useTagFacet } from "@/composables/useListFilter";
import { enumFacet } from "@/lib/facets";
import { invalidateLists, MIN_RETURN_AGE_MS, resetFreshness } from "@/lib/freshness";
import ListFilters from "./ListFilters.vue";

interface Row {
  slug: string;
  kind: string;
  tags: string[];
}

const TAGS: Tag[] = [
  { slug: "crm", name: "CRM", description: "", color: "#000000" },
  { slug: "mail", name: "Mail", description: "", color: null },
];

type Read = (params: ListParams, opts: ReadOpts) => Promise<Page<Row>>;

/** A server over `rows`: tag (any/all), kind and q, then the window. */
function server(rows: Row[]): Read {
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

/** With `facetRead`, the list also has the open facet `model`. */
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

async function mountWith(read: Read, url = "/list", prefix?: string, facetRead?: FacetRead) {
  vi.spyOn(tagsApi, "list").mockResolvedValue(TAGS);
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/list", component: harness(read, prefix, facetRead) }] });
  await router.push(url);
  const wrapper = mount({ template: "<RouterView />" }, { global: { plugins: [createPinia(), router] } });
  await flushPromises();
  return { wrapper, router };
}

const few: Row[] = [
  { slug: "a", kind: "x", tags: ["crm"] },
  { slug: "b", kind: "y", tags: ["mail", "unknown"] },
  { slug: "c", kind: "x", tags: ["crm", "mail"] },
];
const shown = (w: Awaited<ReturnType<typeof mountWith>>["wrapper"]) => w.findAll("li.row").map((l) => l.text());
const button = (w: Awaited<ReturnType<typeof mountWith>>["wrapper"], text: string) => w.findAll("button").find((b) => b.text() === text)!;

beforeEach(() => resetFreshness());
afterEach(() => vi.restoreAllMocks());

describe("ListFilters", () => {
  it("reads the page the URL asks for and filters through the URL", async () => {
    const read = vi.fn(server(few));
    const { wrapper, router } = await mountWith(read);
    expect(read).toHaveBeenCalledWith({}, { background: false });
    expect(wrapper.findAll("fieldset")).toHaveLength(0);
    // Tag values come from the tag store; the unknown slug is no filter value.
    expect(wrapper.text()).not.toContain("unknown");
    expect(wrapper.find(".list-total").text()).toBe("3 total");
    await button(wrapper, "CRM").trigger("click");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ tag: "crm" });
    expect(read).toHaveBeenLastCalledWith({ tag: ["crm"] }, { background: false });
    expect(shown(wrapper)).toEqual(["a", "c"]);
    expect(wrapper.find(".list-total").text()).toBe("2 matching");
  });

  it("shows the no-match line, and the empty slot only for a list with no row at all", async () => {
    const { wrapper } = await mountWith(server(few), "/list?kind=x&q=zzz");
    expect(shown(wrapper)).toHaveLength(0);
    expect(wrapper.text()).toContain("nothing matches the filter");
    const empty = await mountWith(server([]));
    expect(empty.wrapper.find("p.empty").exists()).toBe(true);
  });

  it("switches the tag mode once two tags are picked", async () => {
    const read = vi.fn(server(few));
    const { wrapper, router } = await mountWith(read, "/list?tag=crm&tag=mail");
    expect(shown(wrapper)).toEqual(["a", "b", "c"]);
    await button(wrapper, "all").trigger("click");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ tag: ["crm", "mail"], tag_mode: "all" });
    expect(read).toHaveBeenLastCalledWith({ tag: ["crm", "mail"], tag_mode: "all" }, { background: false });
    expect(shown(wrapper)).toEqual(["c"]);
  });

  it("pages by the total, and a filter change goes back to the first page", async () => {
    const many = Array.from({ length: 120 }, (_, i) => ({ slug: `r${i}`, kind: i < 60 ? "x" : "y", tags: [] }));
    const read = vi.fn(server(many));
    const { wrapper, router } = await mountWith(read);
    expect(wrapper.findAll("fieldset")).toHaveLength(2); // a long list: the faceted panel
    expect(wrapper.text()).toContain("1–50 of 120");
    await button(wrapper, "next").trigger("click");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ offset: "50" });
    expect(read).toHaveBeenLastCalledWith({ offset: "50" }, { background: false });
    expect(wrapper.text()).toContain("51–100 of 120");
    await wrapper.findAll("fieldset")[1]!.find("input[type=checkbox]").setValue(true);
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ kind: "x" });
    expect(wrapper.text()).toContain("1–50 of 60");
  });

  it("sends typing once it pauses", async () => {
    const read = vi.fn(server(few));
    const { wrapper, router } = await mountWith(read);
    const box = wrapper.find("input[type=search]");
    await box.setValue("a");
    await box.setValue("ab");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ q: "ab" });
    expect(read).toHaveBeenCalledTimes(1);
    await new Promise((r) => setTimeout(r, TYPING_DEBOUNCE_MS + 50));
    await flushPromises();
    expect(read).toHaveBeenCalledTimes(2);
    expect(read).toHaveBeenLastCalledWith({ q: "ab" }, { background: false });
  });

  it("strips its prefix from the request and leaves other keys alone", async () => {
    const read = vi.fn(server(few));
    const { router } = await mountWith(read, "/list?tag=mail&space_tag=crm&space_offset=0", "space_");
    expect(read).toHaveBeenCalledWith({ tag: ["crm"] }, { background: false });
    expect(router.currentRoute.value.query.tag).toBe("mail");
  });

  it("re-reads quietly on a write, and an older read never overwrites a newer one", async () => {
    const answers: Array<(p: Page<Row>) => void> = [];
    const read = vi.fn<Read>(() => new Promise((r) => answers.push(r)));
    const { wrapper, router } = await mountWith(read);
    answers[0]!({ items: [few[0]!], total: 1, offset: 0, limit: 50 });
    await flushPromises();
    expect(shown(wrapper)).toEqual(["a"]);

    invalidateLists();
    expect(read).toHaveBeenLastCalledWith({}, { background: true });
    // A filter change overtakes the refresh in flight.
    await router.push({ query: { kind: "y" } });
    await flushPromises();
    expect(read).toHaveBeenCalledTimes(3);
    answers[2]!({ items: [few[1]!], total: 1, offset: 0, limit: 50 });
    answers[1]!({ items: [few[0]!, few[2]!], total: 2, offset: 0, limit: 50 });
    await flushPromises();
    expect(shown(wrapper)).toEqual(["b"]);

    // A write while a load is in flight is read again once that load is done.
    await router.push({ query: { kind: "x" } });
    await flushPromises();
    invalidateLists();
    expect(read).toHaveBeenCalledTimes(4);
    answers[3]!({ items: [few[0]!], total: 1, offset: 0, limit: 50 });
    await flushPromises();
    // The page, and (a filter is on) the unfiltered total, which a refresh renews.
    expect(read).toHaveBeenCalledTimes(6);
    expect(read).toHaveBeenNthCalledWith(5, { kind: ["x"] }, { background: true });
    expect(read).toHaveBeenLastCalledWith({ limit: "0" }, { background: true });
  });
});

describe("ListFilters (#80)", () => {
  const many = (n: number, x: number) => Array.from({ length: n }, (_, i) => ({ slug: `r${i}`, kind: i < x ? "x" : "y", tags: [] }));
  const facetRead = () => vi.fn<FacetRead>(async (field) => ({ field, values: [{ value: "opus", count: 7 }], truncated: false }));

  it("offers an open facet's values from the facet route, asking again only when its request moves", async () => {
    const values = facetRead();
    const { wrapper, router } = await mountWith(vi.fn(server(many(120, 60))), "/list", undefined, values);
    expect(values).toHaveBeenCalledTimes(1);
    expect(values).toHaveBeenLastCalledWith("model", {}, { background: false });
    const model = wrapper.findAll("fieldset")[2]!;
    expect(model.text()).toContain("opus");
    expect(model.find(".facet-count").text()).toBe("7");

    // Paging and picking the facet's own value leave its request as it was.
    await button(wrapper, "next").trigger("click");
    await flushPromises();
    await model.find("input[type=checkbox]").setValue(true);
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ model: "opus" });
    expect(values).toHaveBeenCalledTimes(1);

    // Another facet narrows it: asked again, without its own filter.
    await wrapper.findAll("fieldset")[1]!.find("input[type=checkbox]").setValue(true);
    await flushPromises();
    expect(values).toHaveBeenLastCalledWith("model", { kind: ["x"] }, { background: false });

    // A write may have moved the counts: asked again in the background.
    invalidateLists();
    await flushPromises();
    expect(values).toHaveBeenLastCalledWith("model", { kind: ["x"] }, { background: true });
  });

  it("re-reads on the tab's return only when the page is older than MIN_RETURN_AGE_MS, keeping page and filter", async () => {
    const read = vi.fn(server(many(120, 60)));
    await mountWith(read, "/list?kind=y&offset=50");
    const calls = read.mock.calls.length;
    invalidateLists("return");
    expect(read).toHaveBeenCalledTimes(calls);
    const now = Date.now();
    vi.spyOn(Date, "now").mockReturnValue(now + MIN_RETURN_AGE_MS);
    invalidateLists("return");
    await flushPromises();
    expect(read).toHaveBeenCalledTimes(calls + 2); // the page and the unfiltered total
    expect(read).toHaveBeenCalledWith({ kind: ["y"], offset: "50" }, { background: true });
  });

  it("waits for the typing to pause on page 2+ too, and a new search starts at the first page", async () => {
    const read = vi.fn(server(many(120, 60)));
    const { wrapper, router } = await mountWith(read, "/list?offset=50");
    expect(read).toHaveBeenCalledTimes(1);
    await wrapper.find("input[type=search]").setValue("r1");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ q: "r1" });
    expect(read).toHaveBeenCalledTimes(1);
    await new Promise((r) => setTimeout(r, TYPING_DEBOUNCE_MS + 50));
    await flushPromises();
    expect(read).toHaveBeenCalledTimes(2);
    expect(read).toHaveBeenLastCalledWith({ q: "r1" }, { background: false });
  });

  it("shows chips for a small list and the panel for a longer one, by the unfiltered total", async () => {
    // Filtered to 5 of 30: still the panel — the layout follows the list, not the match.
    const long = vi.fn(server(many(30, 5)));
    const a = await mountWith(long, "/list?kind=x");
    expect(long).toHaveBeenCalledWith({ limit: "0" }, { background: false });
    expect(a.wrapper.findAll("fieldset")).toHaveLength(2);
    a.wrapper.unmount();

    const small = vi.fn(server(many(20, 5)));
    const b = await mountWith(small, "/list?kind=x");
    expect(b.wrapper.findAll("fieldset")).toHaveLength(0);
    expect(b.wrapper.find("[role=group][aria-label=kind]").exists()).toBe(true);
  });

  it("drops an open facet's values when the read for a moved request fails, keeping the page", async () => {
    const values = facetRead();
    const { wrapper } = await mountWith(vi.fn(server(many(120, 60))), "/list", undefined, values);
    expect(wrapper.text()).toContain("opus");
    values.mockRejectedValueOnce(new Error("offline"));
    await wrapper.findAll("fieldset")[1]!.find("input[type=checkbox]").setValue(true);
    await flushPromises();
    expect(values).toHaveBeenLastCalledWith("model", { kind: ["x"] }, { background: false });
    expect(wrapper.text()).not.toContain("opus");
    expect(wrapper.text()).toContain("1–50 of 60");
    // A failed refresh of the same request keeps what it shows.
    values.mockResolvedValueOnce({ field: "model", values: [{ value: "opus", count: 2 }], truncated: false });
    invalidateLists();
    await flushPromises();
    expect(wrapper.text()).toContain("opus");
    values.mockRejectedValueOnce(new Error("offline"));
    invalidateLists();
    await flushPromises();
    expect(wrapper.text()).toContain("opus");
  });

  it("re-reads the unfiltered total on a refresh while a filter is on, not on a filter change", async () => {
    const rows = many(15, 5);
    const read = vi.fn(server(rows));
    const { wrapper, router } = await mountWith(read, "/list?kind=x");
    expect(wrapper.findAll("fieldset")).toHaveLength(0); // small: chips
    const base = () => read.mock.calls.filter(([p]) => p.limit === "0").length;
    expect(base()).toBe(1);
    await router.push({ query: { kind: "y" } });
    await flushPromises();
    expect(base()).toBe(1);
    rows.push(...many(30, 0).map((r) => ({ ...r, slug: `n${r.slug}` })));
    invalidateLists();
    await flushPromises();
    expect(read).toHaveBeenLastCalledWith({ limit: "0" }, { background: true });
    expect(base()).toBe(2);
    expect(wrapper.findAll("fieldset")).toHaveLength(2); // grown past SMALL_LIST: the panel
  });
});
