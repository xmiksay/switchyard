import { afterEach, describe, expect, it, vi } from "vitest";
import { listing, readAll, withParams } from "./pages";

function answer(body: unknown): Response {
  return new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
}

afterEach(() => vi.unstubAllGlobals());

describe("withParams", () => {
  it("repeats a key per value and leaves empty values out", () => {
    expect(withParams("/api/services", { q: "crm", tag: ["a", "b"], scope: "", none: undefined })).toBe("/api/services?q=crm&tag=a&tag=b");
    expect(withParams("/api/grants?kind=mcp", { client: "x y" })).toBe("/api/grants?kind=mcp&client=x+y");
    expect(withParams("/api/tags", {})).toBe("/api/tags");
  });
});

describe("readAll", () => {
  it("pages with the largest page until it holds the total", async () => {
    const urls: string[] = [];
    const rows = Array.from({ length: 1200 }, (_, i) => i);
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        urls.push(url);
        const sp = new URL(url, "http://x").searchParams;
        const offset = Number(sp.get("offset"));
        const limit = Number(sp.get("limit"));
        return answer({ items: rows.slice(offset, offset + limit), total: rows.length, offset, limit });
      }),
    );
    expect(await readAll<number>("/api/tags", { tag: "a" })).toEqual(rows);
    expect(urls).toEqual([
      "/api/tags?tag=a&offset=0&limit=500",
      "/api/tags?tag=a&offset=500&limit=500",
      "/api/tags?tag=a&offset=1000&limit=500",
    ]);
  });

  it("stops at an empty page even when the total says more (rows deleted meanwhile)", async () => {
    const fetch = vi.fn(async () => answer({ items: [], total: 3, offset: 0, limit: 500 }));
    vi.stubGlobal("fetch", fetch);
    expect(await readAll("/api/tags")).toEqual([]);
    expect(fetch).toHaveBeenCalledTimes(1);
  });
});

describe("listing", () => {
  it("adds its fixed parameters to every read", async () => {
    const fetch = vi.fn(async () => answer({ items: [1], total: 1, offset: 0, limit: 50 }));
    vi.stubGlobal("fetch", fetch);
    const tokens = listing<number>("/api/tokens", { scope: "space" });
    expect(await tokens.page({ q: "ci", scope: "personal" })).toMatchObject({ items: [1], total: 1 });
    expect(await tokens.list()).toEqual([1]);
    expect(fetch.mock.calls.map((c) => (c as unknown[])[0])).toEqual([
      "/api/tokens?q=ci&scope=space",
      "/api/tokens?scope=space&offset=0&limit=500",
    ]);
  });
});
