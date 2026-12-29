// @vitest-environment jsdom
import { mount } from "@vue/test-utils";
import { createMemoryHistory, createRouter } from "vue-router";
import { describe, expect, it, vi } from "vitest";
import DataTable from "./DataTable.vue";

interface Row {
  slug: string;
  status: string;
}

const columns = [
  { key: "slug", label: "slug" },
  { key: "status", label: "status" },
];

function makeRouter() {
  return createRouter({ history: createMemoryHistory(), routes: [{ path: "/:any(.*)", component: { template: "<div />" } }] });
}

function mountTable(rowTo?: (r: Row) => string | null, router = makeRouter()) {
  return mount(DataTable<Row>, {
    props: { columns, rows: [{ slug: "a", status: "ok" }], rowKey: (r: Row) => r.slug, rowTo, rowLabel: (r: Row) => `open run ${r.slug}` },
    global: { plugins: [router] },
  });
}

describe("DataTable", () => {
  it("a row that leads somewhere keeps its cells readable and carries a real link", () => {
    const w = mountTable((r) => `/runs/${r.slug}`);
    const tr = w.find("tbody tr");
    // No role/name override: a screen reader reads the row's cells, not one label.
    expect(tr.attributes("role")).toBeUndefined();
    expect(tr.attributes("aria-label")).toBeUndefined();
    expect(tr.attributes("tabindex")).toBe("0");
    expect(tr.text()).toContain("ok");
    const links = tr.findAll("a");
    expect(links).toHaveLength(1);
    expect(links[0]!.attributes("href")).toBe("/runs/a");
    expect(links[0]!.text()).toBe("open run a");
    expect(links[0]!.attributes("tabindex")).toBe("-1");
  });

  it("a row that leads nowhere has no link and no tab stop", () => {
    const tr = mountTable().find("tbody tr");
    expect(tr.findAll("a")).toHaveLength(0);
    expect(tr.attributes("tabindex")).toBeUndefined();
  });

  it("activating the row's link navigates once: the bubbled row click leaves it to the link", async () => {
    const router = makeRouter();
    const push = vi.spyOn(router, "push");
    const winOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    const w = mountTable((r) => `/runs/${r.slug}`, router);
    const link = w.find("tbody tr a");

    await link.trigger("click");
    expect(push).toHaveBeenCalledTimes(1);
    expect(push).toHaveBeenCalledWith("/runs/a");

    // A modifier click is the browser's own new tab on the link; the row opens no second one.
    push.mockClear();
    await link.trigger("click", { ctrlKey: true });
    expect(push).not.toHaveBeenCalled();
    expect(winOpen).not.toHaveBeenCalled();

    // A click elsewhere in the row still opens it, once.
    await w.findAll("tbody td")[1]!.trigger("click");
    expect(push).toHaveBeenCalledTimes(1);
    winOpen.mockRestore();
  });
});
