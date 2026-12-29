import { afterEach, describe, expect, it, vi } from "vitest";
import { api, ApiError } from "./client";

describe("api client", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("a 401 on a background read fails quietly; a user's read goes to /login", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => new Response("no session", { status: 401 })));
    const loc = { pathname: "/endpoints", search: "", href: "/endpoints" };
    vi.stubGlobal("location", loc);

    await expect(api.get("/api/endpoints", { background: true })).rejects.toBeInstanceOf(ApiError);
    expect(loc.href).toBe("/endpoints");

    await expect(api.get("/api/endpoints")).rejects.toBeInstanceOf(ApiError);
    expect(loc.href).toBe("/login?next=%2Fendpoints");
  });

  it("the flag is per request: a user's read started beside a background one still redirects", async () => {
    const answers: Array<() => void> = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(() => new Promise<Response>((resolve) => answers.push(() => resolve(new Response("", { status: 401 }))))),
    );
    const loc = { pathname: "/scripts", search: "", href: "/scripts" };
    vi.stubGlobal("location", loc);

    const quiet = api.get("/api/scripts", { background: true });
    const loud = api.get("/api/scripts");
    answers[0]!();
    await expect(quiet).rejects.toBeInstanceOf(ApiError);
    expect(loc.href).toBe("/scripts");
    answers[1]!();
    await expect(loud).rejects.toBeInstanceOf(ApiError);
    expect(loc.href).toBe("/login?next=%2Fscripts");
  });
});
