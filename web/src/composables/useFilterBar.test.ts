import { describe, expect, it, vi } from "vitest";
import { nextTick, reactive } from "vue";
import type { FacetView } from "@/lib/listFilter";
import type { ListFilter } from "./useListFilter";
import { useFilterBar } from "./useFilterBar";

const model = (values: string[]): FacetView => ({
  key: "model",
  label: "model",
  tags: false,
  open: true,
  truncated: false,
  options: values.map((value) => ({ value, label: value, selected: false })),
});

/** A filter the test drives by hand: its facets change as a load would change them. */
function fake(values: string[] = []) {
  const f = reactive({
    q: "",
    text: true,
    facets: [model(values)],
    tokens: [],
    setQ: vi.fn(),
    apply: vi.fn(),
  });
  return { f, bar: useFilterBar(() => f as unknown as ListFilter) };
}

const press = (key: string) => {
  const e = { key, preventDefault: vi.fn() };
  return { e, event: e as unknown as KeyboardEvent };
};

describe("useFilterBar", () => {
  it("starts a value list that arrives late on its first option, so Enter picks it", async () => {
    const { f, bar } = fake();
    bar.focus();
    bar.input("model:");
    expect(bar.options.value).toEqual([]);
    expect(bar.active.value).toBe(-1);
    f.facets = [model(["opus", "sonnet"])];
    await nextTick();
    expect(bar.active.value).toBe(0);
    bar.keydown(press("Enter").event);
    expect(f.apply).toHaveBeenCalledWith([{ key: "model", value: "opus" }], "");
  });

  it("keeps the active option inside a list that shrinks", async () => {
    const { f, bar } = fake(["a1", "a2", "a3"]);
    bar.focus();
    bar.input("model:a");
    bar.keydown(press("ArrowUp").event);
    // a1, a2, a3, then "use a".
    expect(bar.active.value).toBe(3);
    f.facets = [model(["a1"])];
    await nextTick();
    expect(bar.active.value).toBe(0);
  });

  it("drops the half-typed word from the search when a key completes it", () => {
    const { f, bar } = fake(["opus"]);
    bar.focus();
    bar.input("ab mo");
    expect(f.setQ).toHaveBeenLastCalledWith("ab mo");
    bar.keydown(press("ArrowDown").event);
    bar.keydown(press("Enter").event);
    expect(bar.text.value).toBe("ab model:");
    expect(f.setQ).toHaveBeenLastCalledWith("ab ");
  });

  it("lets Escape through when no list is shown", () => {
    const { bar } = fake(["opus"]);
    bar.focus();
    bar.input("zzz");
    expect(bar.open.value).toBe(false);
    const { e, event } = press("Escape");
    bar.keydown(event);
    expect(e.preventDefault).not.toHaveBeenCalled();
    bar.input("model:");
    const shown = press("Escape");
    bar.keydown(shown.event);
    expect(shown.e.preventDefault).toHaveBeenCalled();
    expect(bar.open.value).toBe(false);
  });
});
