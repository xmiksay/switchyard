import { held } from "@/test/held";
import { createPinia, setActivePinia } from "pinia";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { endpointsApi, tokensApi, type EndpointView, type TokenCreateResponse } from "@/api";
import { addListRefresh, resetFreshness } from "@/lib/freshness";
import { useEndpointsStore } from "./endpoints";
import { useTokensStore } from "./tokens";

const settle = () => new Promise((r) => setTimeout(r, 0));

describe("tokens store", () => {
  beforeEach(() => {
    resetFreshness();
    setActivePinia(createPinia());
  });
  afterEach(() => vi.restoreAllMocks());

  it("minting and revoking a token refresh the loaded lists like every other write", async () => {
    const endpoints = vi.spyOn(endpointsApi, "list").mockResolvedValue([{ slug: "a" } as EndpointView]);
    vi.spyOn(tokensApi, "create").mockResolvedValue({ id: "t1" } as TokenCreateResponse);
    vi.spyOn(tokensApi, "revoke").mockResolvedValue(undefined);
    await held(() => useEndpointsStore().fetchList());
    // A mounted paged token list registers like this (`useListFilter`).
    const view = vi.fn();
    addListRefresh(view);
    const store = useTokensStore();

    await store.create({ label: "x", endpoints: [], control_plane: false, expires_in_days: null });
    await settle();
    expect(endpoints).toHaveBeenCalledTimes(2);
    expect(view).toHaveBeenLastCalledWith("write");

    await store.revoke("t1");
    await settle();
    expect(endpoints).toHaveBeenCalledTimes(3);
    expect(view).toHaveBeenCalledTimes(2);
  });
});
