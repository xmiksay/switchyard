// @vitest-environment jsdom
import { enableAutoUnmount, flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FacetRead, Page } from "@/api";
import { TYPING_DEBOUNCE_MS } from "@/composables/useListFilter";
import { invalidateLists, MIN_RETURN_AGE_MS, resetFreshness } from "@/lib/freshness";
import { box, button, key, mountWith, options, server, shown, tokens, type, type Read, type Row } from "@/test/listHarness";

const few: Row[] = [
  { slug: "a", kind: "x", tags: ["crm"] },
  { slug: "b", kind: "y", tags: ["mail", "unknown"] },
  { slug: "c", kind: "x", tags: ["crm", "mail"] },
];

enableAutoUnmount(afterEach);
beforeEach(() => resetFreshness());
afterEach(() => vi.restoreAllMocks());

describe("ListFilters", () => {
  it("reads the page the URL asks for and filters through the URL", async () => {
    const read = vi.fn(server(few));
    const { wrapper, router } = await mountWith(read);
    expect(read).toHaveBeenCalledWith({}, { background: false });
    expect(wrapper.find(".list-total").text()).toBe("3 total");
    await type(wrapper, "tag:");
    // Tag values come from the tag store; the unknown slug is no filter value.
    expect(options(wrapper)).toEqual(["CRM crm", "Mail mail"]);
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ tag: "crm" });
    expect(read).toHaveBeenLastCalledWith({ tag: ["crm"] }, { background: false });
    expect(shown(wrapper)).toEqual(["a", "c"]);
    expect(wrapper.find(".list-total").text()).toBe("2 matching");
    expect(tokens(wrapper)).toEqual(["tag: CRM"]);
  });

  it("shows the no-match line, and the empty slot only for a list with no row at all", async () => {
    const { wrapper } = await mountWith(server(few), "/list?kind=x&q=zzz");
    expect(shown(wrapper)).toHaveLength(0);
    expect(wrapper.text()).toContain("nothing matches the filter");
    const empty = await mountWith(server([]));
    expect(empty.wrapper.find("p.empty").exists()).toBe(true);
  });

  it("switches the tag mode through its token once a tag is picked", async () => {
    const read = vi.fn(server(few));
    const { wrapper, router } = await mountWith(read, "/list?tag=crm&tag=mail");
    expect(shown(wrapper)).toEqual(["a", "b", "c"]);
    await type(wrapper, "tag_mode:");
    expect(options(wrapper)).toEqual(["any tag any", "every tag all"]);
    await key(wrapper, "ArrowDown");
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ tag: ["crm", "mail"], tag_mode: "all" });
    expect(read).toHaveBeenLastCalledWith({ tag: ["crm", "mail"], tag_mode: "all" }, { background: false });
    expect(shown(wrapper)).toEqual(["c"]);
  });

  it("pages by the total, and a filter change goes back to the first page", async () => {
    const many = Array.from({ length: 120 }, (_, i) => ({ slug: `r${i}`, kind: i < 60 ? "x" : "y", tags: [] }));
    const read = vi.fn(server(many));
    const { wrapper, router } = await mountWith(read);
    expect(wrapper.text()).toContain("1–50 of 120");
    await button(wrapper, "next").trigger("click");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ offset: "50" });
    expect(read).toHaveBeenLastCalledWith({ offset: "50" }, { background: false });
    expect(wrapper.text()).toContain("51–100 of 120");
    await type(wrapper, "kind:x");
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ kind: "x" });
    expect(wrapper.text()).toContain("1–50 of 60");
  });

  it("starting a token on a later page keeps the page until a filter is set", async () => {
    const many = Array.from({ length: 120 }, (_, i) => ({ slug: `r${i}`, kind: i < 60 ? "x" : "y", tags: [] }));
    const { wrapper, router } = await mountWith(vi.fn(server(many)), "/list?offset=50");
    await type(wrapper, "kind:");
    expect(router.currentRoute.value.query).toEqual({ offset: "50" });
  });

  it("keeps the dropdown open when its own area is pressed", async () => {
    const { wrapper } = await mountWith(vi.fn(server(few)));
    await type(wrapper, "kind:");
    const list = wrapper.find("[role=listbox]").element.parentElement!;
    const down = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    list.dispatchEvent(down);
    expect(down.defaultPrevented).toBe(true);
  });

  it("sends typing once it pauses", async () => {
    const read = vi.fn(server(few));
    const { wrapper, router } = await mountWith(read);
    await type(wrapper, "a");
    await box(wrapper).setValue("ab");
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
    expect(read).toHaveBeenCalledTimes(5);
    expect(read).toHaveBeenLastCalledWith({ kind: ["x"] }, { background: true });
  });
});

describe("ListFilters (#80)", () => {
  const many = (n: number, x: number) => Array.from({ length: n }, (_, i) => ({ slug: `r${i}`, kind: i < x ? "x" : "y", tags: [] }));
  const facetRead = (truncated = false) => vi.fn<FacetRead>(async (field) => ({ field, values: [{ value: "opus", count: 7 }], truncated }));

  it("offers an open facet's values from the facet route, asking again only when its request moves", async () => {
    const values = facetRead();
    const { wrapper, router } = await mountWith(vi.fn(server(many(120, 60))), "/list", undefined, values);
    expect(values).toHaveBeenCalledTimes(1);
    expect(values).toHaveBeenLastCalledWith("model", {}, { background: false });
    await type(wrapper, "model:");
    expect(options(wrapper)).toEqual(["opus 7"]);
    expect(wrapper.find(".facet-truncated").exists()).toBe(false);

    // Paging and picking the facet's own value leave its request as it was.
    await button(wrapper, "next").trigger("click");
    await flushPromises();
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ model: "opus" });
    expect(values).toHaveBeenCalledTimes(1);

    // Another facet narrows it: asked again, without its own filter.
    await type(wrapper, "kind:x");
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ model: "opus", kind: "x" });
    expect(values).toHaveBeenLastCalledWith("model", { kind: ["x"] }, { background: false });

    // A write may have moved the counts: asked again in the background.
    invalidateLists();
    await flushPromises();
    expect(values).toHaveBeenLastCalledWith("model", { kind: ["x"] }, { background: true });
  });

  it("hints at more values when the answer is truncated, and takes a typed one", async () => {
    const { wrapper, router } = await mountWith(vi.fn(server(few)), "/list", undefined, facetRead(true));
    await type(wrapper, "model:hai");
    expect(wrapper.find(".facet-truncated").text()).toContain("type the full value and pick “use …”");
    expect(options(wrapper)).toEqual(["use hai"]);
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ model: "hai" });
  });

  it("picks the first matching value with Enter, the typed prefix offered last", async () => {
    const { wrapper, router } = await mountWith(vi.fn(server(few)), "/list", undefined, facetRead());
    await type(wrapper, "model:op");
    expect(options(wrapper)).toEqual(["opus 7", "use op"]);
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ model: "opus" });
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
    expect(read).toHaveBeenCalledTimes(calls + 1);
    expect(read).toHaveBeenLastCalledWith({ kind: ["y"], offset: "50" }, { background: true });
  });

  it("waits for the typing to pause on page 2+ too, and a new search starts at the first page", async () => {
    const read = vi.fn(server(many(120, 60)));
    const { wrapper, router } = await mountWith(read, "/list?offset=50");
    expect(read).toHaveBeenCalledTimes(1);
    await type(wrapper, "r1");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ q: "r1" });
    expect(read).toHaveBeenCalledTimes(1);
    await new Promise((r) => setTimeout(r, TYPING_DEBOUNCE_MS + 50));
    await flushPromises();
    expect(read).toHaveBeenCalledTimes(2);
    expect(read).toHaveBeenLastCalledWith({ q: "r1" }, { background: false });
  });

  it("drops an open facet's values when the read for a moved request fails, keeping the page", async () => {
    const values = facetRead();
    const { wrapper, router } = await mountWith(vi.fn(server(many(120, 60))), "/list", undefined, values);
    const offered = async () => {
      await type(wrapper, "model:");
      const o = options(wrapper);
      await key(wrapper, "Escape");
      await box(wrapper).setValue("");
      return o;
    };
    expect(await offered()).toEqual(["opus 7"]);
    values.mockRejectedValueOnce(new Error("offline"));
    await router.push({ query: { kind: "x" } });
    await flushPromises();
    expect(values).toHaveBeenLastCalledWith("model", { kind: ["x"] }, { background: false });
    expect(await offered()).toEqual([]);
    expect(wrapper.text()).toContain("1–50 of 60");
    // A failed refresh of the same request keeps what it shows.
    values.mockResolvedValueOnce({ field: "model", values: [{ value: "opus", count: 2 }], truncated: false });
    invalidateLists();
    await flushPromises();
    expect(await offered()).toEqual(["opus 2"]);
    values.mockRejectedValueOnce(new Error("offline"));
    invalidateLists();
    await flushPromises();
    expect(await offered()).toEqual(["opus 2"]);
  });
});
