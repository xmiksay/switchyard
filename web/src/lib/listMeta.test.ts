import { describe, expect, it } from "vitest";
import { DEFAULT_LIMIT, MAX_LIMIT } from "@/api/pages";
import { listFacet } from "./facets";
import { listEnum, listSort } from "./listMeta";

describe("listMeta (the server's list contracts, #80)", () => {
  it("reads enums, open facets, sorts and the page limits from the generated contract", () => {
    expect(listEnum("agents", "mode")).toEqual(["oneshot", "session"]);
    expect(listEnum("agents", "model")).toBeNull();
    expect(listSort("errors/events")).toEqual({ sorts: ["at"], sort: "at", order: "desc" });
    expect([DEFAULT_LIMIT, MAX_LIMIT]).toEqual([50, 500]);
  });
  it("makes an enum facet offer its values and an open one ask the facet route", () => {
    expect(listFacet("api_calls", "access").options?.()).toEqual(["read", "write"]);
    expect(listFacet("api_calls", "method")).toMatchObject({ key: "method", label: "method", open: true });
  });
});
