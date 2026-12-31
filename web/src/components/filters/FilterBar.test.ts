// @vitest-environment jsdom
import { enableAutoUnmount, flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resetFreshness } from "@/lib/freshness";
import { box, key, mountWith, options, server, tokens, type, words, type Mounted, type Row } from "@/test/listHarness";

const rows: Row[] = [
  { slug: "a", kind: "x", tags: ["crm"] },
  { slug: "b", kind: "y", tags: ["mail"] },
];

enableAutoUnmount(afterEach);
beforeEach(() => resetFreshness());
afterEach(() => vi.restoreAllMocks());

const expanded = (w: Mounted) => box(w).attributes("aria-expanded");
const activeText = (w: Mounted) => {
  const id = box(w).attributes("aria-activedescendant");
  return id ? words(w.find(`#${id}`)) : null;
};

describe("FilterBar keyboard", () => {
  it("offers the keys, moves with the arrows, completes a key and picks a value with Enter", async () => {
    const { wrapper, router } = await mountWith(server(rows));
    await box(wrapper).trigger("focus");
    expect(expanded(wrapper)).toBe("true");
    expect(options(wrapper)).toEqual(["tag:", "kind:"]);
    // A key list starts on no option: Enter in free text picks nothing.
    expect(activeText(wrapper)).toBeNull();
    await key(wrapper, "ArrowDown");
    expect(activeText(wrapper)).toBe("tag:");
    await key(wrapper, "ArrowDown");
    expect(activeText(wrapper)).toBe("kind:");
    await key(wrapper, "ArrowDown");
    expect(activeText(wrapper)).toBe("tag:"); // wraps
    await key(wrapper, "ArrowUp");
    expect(activeText(wrapper)).toBe("kind:");
    await key(wrapper, "Enter");
    expect((box(wrapper).element as HTMLInputElement).value).toBe("kind:");
    expect(options(wrapper)).toEqual(["x", "y"]);
    expect(activeText(wrapper)).toBe("x");
    await key(wrapper, "ArrowDown");
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ kind: "y" });
    expect(tokens(wrapper)).toEqual(["kind: y"]);
    expect((box(wrapper).element as HTMLInputElement).value).toBe("");
  });

  it("keeps free text typed before a token as the search", async () => {
    const { wrapper, router } = await mountWith(server(rows));
    await type(wrapper, "ab kind:x");
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ q: "ab", kind: "x" });
    expect((box(wrapper).element as HTMLInputElement).value).toBe("ab ");
  });

  it("sends the search trimmed while the box keeps what was typed", async () => {
    const { wrapper, router } = await mountWith(server(rows));
    await type(wrapper, "foo ");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ q: "foo" });
    expect((box(wrapper).element as HTMLInputElement).value).toBe("foo ");
    await box(wrapper).setValue("foo b");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ q: "foo b" });
  });

  it("closes with Escape and removes the last token with Backspace in an empty box", async () => {
    const { wrapper, router } = await mountWith(server(rows), "/list?tag=crm&kind=x");
    expect(tokens(wrapper)).toEqual(["tag: CRM", "kind: x"]);
    await box(wrapper).trigger("focus");
    expect(expanded(wrapper)).toBe("true");
    await key(wrapper, "Escape");
    expect(expanded(wrapper)).toBe("false");
    await key(wrapper, "Backspace");
    expect(router.currentRoute.value.query).toEqual({ tag: "crm" });
    // Backspace with text in the box only edits the text.
    await type(wrapper, "z");
    await key(wrapper, "Backspace");
    expect(router.currentRoute.value.query).toMatchObject({ tag: "crm" });
  });

  it("removes a token with its remove button", async () => {
    const { wrapper, router } = await mountWith(server(rows), "/list?tag=crm&kind=x");
    await wrapper.find("button[aria-label='remove filter tag: CRM']").trigger("click");
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ kind: "x" });
  });
});

describe("FilterBar token editing", () => {
  it("opens a clicked token in the box and replaces it in place with the value picked", async () => {
    const { wrapper, router } = await mountWith(server(rows), "/list?tag=crm&kind=x&q=a");
    await wrapper.find("button[aria-label='edit filter kind: x']").trigger("click");
    await flushPromises();
    const input = box(wrapper).element as HTMLInputElement;
    expect(document.activeElement).toBe(input);
    expect(input.value).toBe("kind:x");
    // Its value selected, so typing replaces it; every value offered, the current one active.
    expect(input.value.slice(input.selectionStart ?? 0, input.selectionEnd ?? 0)).toBe("x");
    expect(options(wrapper)).toEqual(["x", "y"]);
    expect(activeText(wrapper)).toBe("x");
    await key(wrapper, "ArrowDown");
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ tag: "crm", kind: "y", q: "a" });
    expect(tokens(wrapper)).toEqual(["tag: CRM", "kind: y"]);
    // The free text comes back once the edit ends.
    expect(input.value).toBe("a");
  });

  it("keeps only the free text of a half-typed token in the box when an edit picks", async () => {
    const { wrapper, router } = await mountWith(server(rows), "/list?kind=x");
    await type(wrapper, "ab tag:cr");
    await wrapper.find("button[aria-label='edit filter kind: x']").trigger("click");
    await flushPromises();
    await key(wrapper, "ArrowDown");
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ kind: "y", q: "ab" });
    expect((box(wrapper).element as HTMLInputElement).value).toBe("ab ");
  });

  it("takes a typed value through the same autocomplete", async () => {
    const { wrapper, router } = await mountWith(server(rows), "/list?tag=crm");
    await wrapper.find("button[aria-label='edit filter tag: CRM']").trigger("click");
    await flushPromises();
    await box(wrapper).setValue("tag:ma");
    expect(options(wrapper)).toEqual(["Mail mail"]);
    await key(wrapper, "Enter");
    expect(router.currentRoute.value.query).toEqual({ tag: "mail" });
  });

  it("restores the token and the text on Escape, and on leaving the box", async () => {
    const { wrapper, router } = await mountWith(server(rows), "/list?kind=x&q=a");
    const edit = () => wrapper.find("button[aria-label='edit filter kind: x']");
    await edit().trigger("click");
    await flushPromises();
    await box(wrapper).setValue("kind:y");
    await key(wrapper, "Escape");
    expect(router.currentRoute.value.query).toEqual({ kind: "x", q: "a" });
    expect((box(wrapper).element as HTMLInputElement).value).toBe("a");
    expect(expanded(wrapper)).toBe("false");
    expect(tokens(wrapper)).toEqual(["kind: x"]);

    await edit().trigger("click");
    await flushPromises();
    await box(wrapper).setValue("kind:y");
    await box(wrapper).trigger("blur");
    expect(router.currentRoute.value.query).toEqual({ kind: "x", q: "a" });
    expect((box(wrapper).element as HTMLInputElement).value).toBe("a");
  });

  it("removes a focused token with Backspace", async () => {
    const { wrapper, router } = await mountWith(server(rows), "/list?kind=x&tag=crm");
    await wrapper.find("button[aria-label='edit filter kind: x']").trigger("keydown", { key: "Backspace" });
    await flushPromises();
    expect(router.currentRoute.value.query).toEqual({ tag: "crm" });
  });
});
