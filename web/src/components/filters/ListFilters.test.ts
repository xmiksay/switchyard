// @vitest-environment jsdom
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia } from "pinia";
import { createMemoryHistory, createRouter } from "vue-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { computed, defineComponent, h } from "vue";
import { tagsApi } from "@/api";
import type { Tag } from "@/api";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { fieldFacet } from "@/lib/facets";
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

function harness(rows: Row[]) {
  return defineComponent({
    setup() {
      const { filter, rows: shown } = useListFilter(computed(() => rows), {
        text: (r: Row) => [r.slug],
        facets: [useTagFacet<Row>(), fieldFacet<Row>("kind", "kind", (r) => r.kind)],
      });
      return () => h(ListFilters, { filter: filter.value }, () => h("ul", shown.value.map((r) => h("li", { class: "row" }, r.slug))));
    },
  });
}

async function mountWith(rows: Row[], url = "/list") {
  vi.spyOn(tagsApi, "list").mockResolvedValue(TAGS);
  const comp = harness(rows);
  const router = createRouter({ history: createMemoryHistory(), routes: [{ path: "/list", component: comp }] });
  await router.push(url);
  const wrapper = mount({ template: "<RouterView />" }, { global: { plugins: [createPinia(), router] } });
  await flushPromises();
  return { wrapper, router };
}

const few: Row[] = [
  { slug: "a", kind: "x", tags: ["crm"] },
  { slug: "b", kind: "y", tags: ["mail", "unknown"] },
  { slug: "c", kind: "x", tags: [] },
];

afterEach(() => vi.restoreAllMocks());

describe("ListFilters", () => {
  it("shows chips for a short list and filters through the URL", async () => {
    const { wrapper, router } = await mountWith(few);
    expect(wrapper.findAll("fieldset")).toHaveLength(0);
    // The unknown tag slug is no filter value.
    expect(wrapper.text()).not.toContain("unknown");
    const crm = wrapper.findAll("button").find((b) => b.text() === "CRM");
    await crm!.trigger("click");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ tag: "crm" });
    expect(wrapper.findAll("li.row").map((l) => l.text())).toEqual(["a"]);
  });

  it("reads the state from the URL and shows the no-match line", async () => {
    const { wrapper } = await mountWith(few, "/list?kind=x&q=zzz");
    expect(wrapper.findAll("li.row")).toHaveLength(0);
    expect(wrapper.text()).toContain("nothing matches the filter");
  });

  it("shows facets with counts for a long list", async () => {
    const many = Array.from({ length: 13 }, (_, i) => ({ slug: `r${i}`, kind: i < 10 ? "x" : "y", tags: i < 4 ? ["crm"] : [] }));
    const { wrapper } = await mountWith(many, "/list?tag=crm");
    const sets = wrapper.findAll("fieldset");
    expect(sets).toHaveLength(2);
    // Kind counts only the rows tagged crm; the tag facet ignores its own selection.
    const counts = (i: number) => sets[i].findAll("label").map((l) => l.text().replace(/\s+/g, ""));
    expect(counts(1)).toEqual(["x4", "y0"]);
    expect(counts(0)).toEqual(["CRM4"]);
    expect(wrapper.findAll("li.row")).toHaveLength(4);
  });
});
