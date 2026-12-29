import { afterEach, describe, expect, it, vi } from "vitest";
import { api, ApiError, inBackground } from "./client";

describe("api client", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("a 401 on a background read fails quietly; a user's read goes to /login", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response("no session", { status: 401 })));
    const loc = { pathname: "/endpoints", search: "", href: "/endpoints" };
    vi.stubGlobal("location", loc);

    const quiet = inBackground(() => api.get("/api/endpoints"));
    await expect(quiet).rejects.toBeInstanceOf(ApiError);
    expect(loc.href).toBe("/endpoints");

    await expect(api.get("/api/endpoints")).rejects.toBeInstanceOf(ApiError);
    expect(loc.href).toBe("/login?next=%2Fendpoints");
  });
});
