// @vitest-environment jsdom
// A cached value read after an `await` is held only through `useHeldReads` (#59); a read that
// leaves it unheld warns in dev.
import { createPinia, setActivePinia } from "pinia";
import { mount } from "@vue/test-utils";
import { defineComponent, h, onMounted } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { endpointsApi, type EndpointView } from "@/api";
import { invalidateLists, resetFreshness } from "@/lib/freshness";
import { useEndpointsStore } from "@/stores/endpoints";
import { useHeldReads } from "./useHeldReads";

const settle = () => new Promise((r) => setTimeout(r, 0));

/** A view that reads the endpoint list only after an `await`, wrapped or not. */
function lateReader(wrapped: boolean) {
  return defineComponent({
    setup() {
      const store = useEndpointsStore();
      const held = useHeldReads();
      onMounted(async () => {
        await settle();
        await (wrapped ? held(() => store.fetchList()) : store.fetchList());
      });
      return () => h("div");
    },
  });
}

describe("useHeldReads (#59)", () => {
  beforeEach(() => {
    resetFreshness();
    setActivePinia(createPinia());
  });
  afterEach(() => vi.restoreAllMocks());

  it("holds a value read after an await while the view is mounted, and skips it once unmounted", async () => {
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValue([{ slug: "a" } as EndpointView]);
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const view = mount(lateReader(true));
    await settle();
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
    invalidateLists(); // held: refreshed in the background
    await settle();
    expect(list).toHaveBeenCalledTimes(2);
    view.unmount();
    invalidateLists(); // nobody holds it now: only marked stale
    await settle();
    expect(list).toHaveBeenCalledTimes(2);
    expect(warn).not.toHaveBeenCalled();

    const held = mount(defineComponent({ setup: () => ({ held: useHeldReads() }), render: () => h("div") }));
    const read = vi.fn(() => Promise.resolve());
    const reads = (held.vm as unknown as { held: (r: () => Promise<void>) => Promise<void> }).held;
    held.unmount();
    await reads(read);
    expect(read).not.toHaveBeenCalled();
  });

  it("warns in dev when a read after an await leaves the value unheld", async () => {
    const list = vi.spyOn(endpointsApi, "list").mockResolvedValue([]);
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    mount(lateReader(false));
    await settle();
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
    expect(warn).toHaveBeenCalledWith(expect.stringContaining("useHeldReads"));
    invalidateLists(); // the trap: the view that asked never sees a refresh
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
  });
});
